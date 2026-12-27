//! Pairing with another machine (SKEIN-1740, `skein::machine::pair`): the cockpit's four routes,
//! and the machine port, which answers other machines and serves nothing of the cockpit's.

use super::*;
use skein::machine::call::Route;

pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(super) fn refused(status: StatusCode, said: String) -> Response {
    (status, Json(serde_json::json!({ "error": said }))).into_response()
}

#[derive(Deserialize)]
pub(super) struct OfferReq {
    /// Where other machines reach this one; the switch's own (`machine::letin::State::address`)
    /// when it is left out.
    #[serde(default)]
    address: String,
}

/// Make a line for another machine to paste, while the switch lets it in. The code in it is the one
/// value here that leaves its type: the person carries it to the other cockpit, which is the
/// design's channel for it (never a chat or a box).
pub(super) async fn api_pair_offer(Json(req): Json<OfferReq>) -> Response {
    let made = tokio::task::spawn_blocking(move || {
        let here = skein::machine::pair::Here::now()?;
        let port = letin::now(&here.home);
        if !port.open {
            return Err(port.problem.unwrap_or_else(|| {
                "turn on \"Let my other machines reach this skein\" first: until then no other \
                 machine can use a line from here"
                    .to_string()
            }));
        }
        let address = match req.address.trim() {
            "" => port.address.unwrap_or_default(),
            typed => typed.to_string(),
        };
        skein::machine::pair::offer(&here, &address, unix_now())
    })
    .await;
    match made {
        Ok(Ok(offered)) => Json(serde_json::json!({
            "line": offered.line_for_the_page(),
            "code": offered.code_for_the_page(),
            "expires_at": offered.expires_at,
            "address": offered.address,
        }))
        .into_response(),
        Ok(Err(why)) => refused(StatusCode::BAD_REQUEST, why),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// The line another machine shows, or its address and code apart. An `address` beside a line is how
/// this machine reaches the other instead: its SSH destination.
#[derive(Deserialize)]
pub(super) struct JoinReq {
    #[serde(default)]
    line: String,
    #[serde(default)]
    address: String,
    #[serde(default)]
    code: String,
}

impl JoinReq {
    fn read(self) -> Result<(String, String), String> {
        if self.line.trim().is_empty() {
            if self.code.trim().is_empty() {
                return Err(format!(
                    "There is no line here yet. On the other machine, open Settings, Other machines, \
                     and copy the whole line it shows; it starts with {}",
                    skein::machine::pair::LINE
                ));
            }
            return Ok((self.address, self.code));
        }
        let (address, code) = skein::machine::pair::parse_line(&self.line)?;
        Ok(match self.address.trim() {
            "" => (address, code),
            by_ssh => (by_ssh.to_string(), code),
        })
    }
}

/// Pair with the machine a line names, using the code in it.
///
/// The address may be an SSH destination (SKEIN-1752, `machine::tunnel`). Then the tunnel is looked
/// for first; when it is not up the warden is asked to keep it, and with no warden that will, the
/// answer is a 409 carrying `tunnel`: the line for the person to run, which the page shows with a
/// copy button while it asks `POST /api/machine/tunnel/up` until the tunnel answers, and then sends
/// this again. The code stays open on the other machine meanwhile, for its ten minutes.
pub(super) async fn api_pair_join(Json(req): Json<JoinReq>) -> Response {
    let joined = tokio::task::spawn_blocking(move || {
        let here = skein::machine::pair::Here::now().map_err(Joined::No)?;
        let (address, code) = req.read().map_err(Joined::No)?;
        if let skein::machine::pair::Way::Ssh(route) =
            skein::machine::pair::Way::typed(&here.home, &address).map_err(Joined::No)?
        {
            if skein::machine::tunnel::up(&here.home, &route, None).is_err() {
                let host = route
                    .destination
                    .rsplit('@')
                    .next()
                    .unwrap_or("")
                    .to_string();
                match skein::machine::tunnel::open(&here.home, &route, &host, None) {
                    skein::machine::tunnel::Opened::Up => {}
                    skein::machine::tunnel::Opened::Prompt(prompt) => {
                        return Err(Joined::Tunnel(skein::machine::tunnel::prompt_json(&prompt)))
                    }
                    skein::machine::tunnel::Opened::Unsure(why) => return Err(Joined::No(why)),
                }
            }
        }
        skein::machine::pair::join(&here, &address, &code, unix_now()).map_err(Joined::No)
    })
    .await;
    match joined {
        Ok(Ok(peer)) => {
            peers_moved();
            // Say hello now: that is what tells the other machine where this one is reached, so
            // that both ends know which ways work while the person is still looking.
            look_soon();
            Json(serde_json::json!({ "peer": peer })).into_response()
        }
        // A refusal from the other machine and a wrong address read alike to the person: both are
        // theirs to correct, and the sentence says how.
        Ok(Err(Joined::No(why))) => refused(StatusCode::BAD_GATEWAY, why),
        Ok(Err(Joined::Tunnel(tunnel))) => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "the other machine is reached through SSH, and the tunnel to it is not \
                          open yet",
                "tunnel": tunnel,
            })),
        )
            .into_response(),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// Why a join did not pair: a sentence, or a tunnel for the person to open first.
enum Joined {
    No(String),
    Tunnel(serde_json::Value),
}

#[derive(Deserialize)]
pub(super) struct TunnelUpReq {
    address: String,
    /// The near end to look at, when the page knows it: a forgotten machine's tunnel, whose port
    /// was chosen when it was paired and is no longer in any record here (SKEIN-1515).
    #[serde(default)]
    local_port: Option<u16>,
}

/// Is the tunnel to the SSH destination `address` up yet? What the page asks, every couple of
/// seconds, while it shows the person the line to run (SKEIN-1752), and while it waits for a
/// forgotten machine's tunnel to end after showing the line that ends it (SKEIN-1515). It asks
/// nobody to open anything: a TLS handshake at the tunnel's near end, and nothing sent.
pub(super) async fn api_tunnel_up(Json(req): Json<TunnelUpReq>) -> Response {
    let home = skein::config::skein_home();
    let looked = tokio::task::spawn_blocking(move || {
        match skein::machine::pair::Way::typed(&home, &req.address)? {
            skein::machine::pair::Way::Ssh(mut route) => {
                // Only a port a tunnel could have been given, so this looks at nothing else.
                use skein::machine::tunnel::{FIRST_LOCAL, LOCALS};
                if let Some(port) = req
                    .local_port
                    .filter(|p| (FIRST_LOCAL..FIRST_LOCAL + LOCALS).contains(p))
                {
                    route.local_port = port;
                }
                let held = skein::machine::tunnel::held(&route);
                Ok((skein::machine::tunnel::up(&home, &route, None), held))
            }
            skein::machine::pair::Way::Direct(_) => {
                Err("that is an address, not an SSH destination; it needs no tunnel".to_string())
            }
        }
    })
    .await;
    match looked {
        // `held`: whether anything still holds the near end, which is how the page sees a
        // forgotten machine's `ssh` end (SKEIN-1515); `up` is whether the machine answers through it.
        Ok(Ok((Ok(()), held))) => {
            Json(serde_json::json!({ "up": true, "held": held })).into_response()
        }
        Ok(Ok((Err(why), held))) => {
            Json(serde_json::json!({ "up": false, "held": held, "said": why })).into_response()
        }
        Ok(Err(why)) => refused(StatusCode::BAD_REQUEST, why),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// Each machine reached through SSH, and whether its tunnel is up: the tunnel's near end finishes
/// a handshake with the pinned certificate (SKEIN-1752). A tunnel that is down carries the line a
/// person would run, so the page can offer it beside asking the warden. Read-only: nothing is
/// opened here, `POST /api/machine/tunnels/:fleet_id` does that.
pub(super) async fn api_machine_tunnels() -> Response {
    let home = skein::config::skein_home();
    let rows = tokio::task::spawn_blocking(move || {
        skein::machine::pair::peers(&home)
            .into_iter()
            .filter_map(|peer| {
                let route = peer.ssh.clone()?;
                let looked =
                    skein::machine::tunnel::up(&home, &route, Some(peer.fingerprint.clone()));
                let prompt = route.act(&peer.name).prompt(None);
                Some(serde_json::json!({
                    "fleet_id": peer.fleet_id,
                    "name": peer.name,
                    "address": route.shown(),
                    "up": looked.is_ok(),
                    "said": looked.err(),
                    "tunnel": skein::machine::tunnel::prompt_json(&prompt),
                }))
            })
            .collect::<Vec<_>>()
    })
    .await;
    match rows {
        Ok(rows) => Json(rows).into_response(),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// Open the tunnel to a paired machine reached through SSH: the warden keeps it if it can, and
/// otherwise the answer carries the line for the person (`docs/decisions/warden-audits-and-observes.md`).
/// What the page asks when it finds a tunnel down, for instance after the warden restarted.
pub(super) async fn api_open_tunnel(Path(fleet_id): Path<String>) -> Response {
    let home = skein::config::skein_home();
    let opened = tokio::task::spawn_blocking(move || {
        let peer = skein::machine::pair::peers(&home)
            .into_iter()
            .find(|p| p.fleet_id == fleet_id)
            .ok_or_else(|| "no machine with that id is paired with this one".to_string())?;
        let route = peer
            .ssh
            .clone()
            .ok_or_else(|| format!("{} is reached at its address, not through SSH", peer.name))?;
        if skein::machine::tunnel::up(&home, &route, Some(peer.fingerprint.clone())).is_ok() {
            return Ok(skein::machine::tunnel::Opened::Up);
        }
        Ok(skein::machine::tunnel::open(
            &home,
            &route,
            &peer.name,
            Some(peer.fingerprint.clone()),
        ))
    })
    .await;
    match opened {
        Ok(Ok(skein::machine::tunnel::Opened::Up)) => {
            Json(serde_json::json!({ "up": true })).into_response()
        }
        Ok(Ok(skein::machine::tunnel::Opened::Prompt(prompt))) => Json(serde_json::json!({
            "up": false,
            "tunnel": skein::machine::tunnel::prompt_json(&prompt),
        }))
        .into_response(),
        Ok(Ok(skein::machine::tunnel::Opened::Unsure(why))) => {
            refused(StatusCode::BAD_GATEWAY, why)
        }
        Ok(Err(why)) => refused(StatusCode::NOT_FOUND, why),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// The machines this one is paired with, each with what was last heard from it and how long ago
/// (SKEIN-1741, `machine::look`), and the machines that forgot this one (SKEIN-1777). No secret is
/// in a record (`machine::pair::Peer`). `ago` is worked out here, against this machine's clock, so
/// the page never compares a time from the sandbox with the browser's.
pub(super) async fn api_machine_peers() -> Result<Json<serde_json::Value>, Died> {
    let home = skein::config::skein_home();
    let (peers, unread, notes) = blocking(move || {
        (
            skein::machine::pair::peers(&home),
            skein::machine::pair::peers_unread(&home),
            skein::machine::pair::forgotten_by(&home),
        )
    })
    .await?;
    let now = unix_now();
    let rows: Vec<serde_json::Value> = peers
        .into_iter()
        .map(|peer| {
            let heard = skein::machine::look::heard(&peer.fleet_id).unwrap_or_default();
            let mut row = serde_json::to_value(&peer).unwrap_or_default();
            row["heard"] = serde_json::json!({
                "at": heard.at,
                "ago": heard.at.map(|at| now.saturating_sub(at)),
                "status": heard.status,
                "missed_at": heard.missed_at,
                "missed": heard.missed,
                "answered_ago": heard.answered_at.map(|at| now.saturating_sub(at)),
                "asked_ago": heard.asked_at.map(|at| now.saturating_sub(at)),
            });
            row
        })
        .collect();
    Ok(Json(serde_json::json!({
        // Unreadable is `null`, with why in `peers_unread`, never an empty list.
        "peers": unread.is_none().then_some(rows),
        "peers_unread": unread,
        "forgotten_by": notes,
        "fresh_for": skein::machine::look::FRESH_FOR.as_secs(),
        "protocol": skein::machine::pair::PROTOCOL,
    })))
}

/// Name `/api/machine/peers` on the cockpit's event stream: what it answers moved (SKEIN-1938).
///
/// Called where that answer is written: a look at the paired machines (each records what it heard,
/// with its time, so a row's "seen 12 s ago" moves at every look), a machine asking this one, a
/// pairing made from either side, and a pairing forgotten from either side. The page asks the
/// route again on it, rather than on a timer.
fn peers_moved() {
    skein::stream::stale("/api/machine/peers");
}

/// Which machine ended a pairing.
enum EndedBy<'a> {
    /// This one, by the person's Forget of the machine with this fleet id: it is told.
    This(&'a str),
    /// The other one, which said so or no longer knows this one: the page here says that it did.
    TheOther(&'a skein::machine::pair::Peer),
}

/// **The one end of a pairing on this machine, whichever machine ended it and however this one
/// learnt of it.** What goes with it: its record, what was last heard from it, and its visiting boxes
/// here. `None` when there was no such pairing any more, and then nothing is done.
///
/// The person who pressed Forget waits for the boxes, and is told what could not be removed. When the
/// other machine ended it, that one waits for the answer or a look does, so the boxes are left to
/// [`VisitingBoxes`], which this wakes, and which also takes up what a stopped skein left. The tunnel of
/// a machine reached through SSH is ended for a Forget only: that takes the person's yes.
fn end_pairing(home: &std::path::Path, by: EndedBy) -> Result<Option<serde_json::Value>, String> {
    use skein::machine::{look, pair, tunnel};
    let said = match by {
        EndedBy::This(fleet_id) => pair::forget(home, fleet_id)?.map(|forgot| {
            look::drop_heard(fleet_id);
            serde_json::json!({
                "forgotten": forgot.peer,
                "told": forgot.told,
                "tunnel": forgot.tunnel.as_ref().map(tunnel::closed_json),
                "visiting_kept": skein::remotejob::forget_visiting(home, fleet_id),
            })
        }),
        EndedBy::TheOther(peer) => pair::was_forgotten_by(home, peer, unix_now())?.map(|_| {
            look::drop_heard(&peer.fleet_id);
            skein::reconcile::happened(skein::reconcile::Happened::Unpaired);
            serde_json::json!({ "forgotten": true })
        }),
    };
    if said.is_some() {
        peers_moved();
    }
    Ok(said)
}

/// What a look does with a machine that no longer knows this one.
fn it_forgot_this_one(
    home: &std::path::Path,
    peer: &skein::machine::pair::Peer,
) -> Result<(), String> {
    end_pairing(home, EndedBy::TheOther(peer)).map(drop)
}

/// **No visiting box here of a machine that is not paired** (`remotejob::remove_unpaired`).
pub(super) struct VisitingBoxes(pub std::path::PathBuf);

impl skein::reconcile::Reconciler for VisitingBoxes {
    fn name(&self) -> &'static str {
        "visiting-boxes"
    }
    fn keeps(&self) -> &'static str {
        "no box here for the jobs of a machine that is no longer paired with this one"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(60)
    }
    fn on(&self) -> &'static [skein::reconcile::Happened] {
        &[skein::reconcile::Happened::Unpaired]
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        skein::remotejob::remove_unpaired(&self.0)
    }
}

/// Forget a paired machine (SKEIN-1767), and tell it (SKEIN-1777): its record
/// goes from this machine whether or not it could be told, and the answer says which
/// (`machine::pair::Told`). The same route dismisses a note that a machine forgot this one, since
/// that note is all that is left of it here. No answer carries a secret.
pub(super) async fn api_forget_peer(Path(fleet_id): Path<String>) -> Response {
    let home = skein::config::skein_home();
    let gone = tokio::task::spawn_blocking(move || -> Result<Option<serde_json::Value>, String> {
        if let Some(said) = end_pairing(&home, EndedBy::This(&fleet_id))? {
            return Ok(Some(said));
        }
        Ok(skein::machine::pair::dismiss(&home, &fleet_id)?
            .map(|note| serde_json::json!({ "dismissed": note })))
    })
    .await;
    match gone {
        // Forgotten, or a note dismissed: either way a row left the answer.
        Ok(Ok(Some(said))) => {
            peers_moved();
            Json(said).into_response()
        }
        Ok(Ok(None)) => refused(
            StatusCode::NOT_FOUND,
            "no machine with that id is paired with this one".to_string(),
        ),
        Ok(Err(why)) => refused(StatusCode::INTERNAL_SERVER_ERROR, why),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// The two certificates a machine-port connection's handshake showed: this machine's own and the
/// caller's, by fingerprint. Put on every request the connection carries, so a route judges the
/// caller by the certificate whose key it proved, never by anything the request says.
#[derive(Clone)]
struct Caller(skein::machine::pair::Fingerprints);

/// The machine port's pairing route: a joining machine's proof, answered with this one's. The
/// proof is checked against the certificates this connection's handshake showed (SKEIN-1766).
async fn machine_pair(
    axum::Extension(Caller(seen)): axum::Extension<Caller>,
    Json(asked): Json<skein::machine::pair::Asked>,
) -> Response {
    let answered = tokio::task::spawn_blocking(move || {
        let here =
            skein::machine::pair::Here::now().map_err(skein::machine::pair::Refusal::Failed)?;
        skein::machine::pair::answer(&here, &asked, &seen, unix_now())
    })
    .await;
    match answered {
        Ok(Ok(answer)) => {
            peers_moved();
            Json(answer).into_response()
        }
        Ok(Err(refusal)) => refused(
            StatusCode::from_u16(refusal.status()).unwrap_or(StatusCode::FORBIDDEN),
            refusal.said(),
        ),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// Ask of a caller what `route` does ([`Route::refusal`]), before the route runs. The peer it is goes
/// on the request, and the answer says this machine's protocol. While which machines are paired cannot
/// be read, or the look at them did not end, nobody is told that it is not paired.
async fn admitted(
    axum::extract::State(route): axum::extract::State<&'static Route>,
    axum::Extension(Caller(seen)): axum::Extension<Caller>,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    use skein::machine::pair::{PROTOCOL, PROTOCOL_HEADER};
    let home = skein::config::skein_home();
    let peer = tokio::task::spawn_blocking(move || {
        skein::machine::pair::peer_with_fingerprint(&home, &seen.joiner)
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|read| read);
    let speaks = req
        .headers()
        .get(PROTOCOL_HEADER)
        .and_then(|v| v.to_str().ok()?.trim().parse().ok());
    let paired = peer.as_ref().ok().map(Option::is_some);
    let mut answer = match route.refusal(paired, speaks) {
        Some((status, said)) => refused(
            StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN),
            said,
        ),
        None => {
            if let Ok(Some(peer)) = peer {
                req.extensions_mut().insert(peer);
            }
            next.run(req).await
        }
    };
    answer
        .headers_mut()
        .insert(PROTOCOL_HEADER, axum::http::HeaderValue::from(PROTOCOL));
    answer
}

/// What this machine says about itself to a paired machine (SKEIN-1741): who it is, the protocol,
/// its architecture and switches (`machine::status`), its cores (`jobs::limits`) and those free
/// now, from the heavy-work queue's last tick when that tick is recent.
fn our_hello() -> Result<skein::machine::pair::Hello, String> {
    let here = skein::machine::pair::Here::now()?;
    let port = letin::now(&here.home);
    let status = skein::machine::status();
    let (view, fresh) = skein::jobs::read_fleet_view(chrono::Utc::now());
    Ok(skein::machine::pair::Hello {
        fleet_id: here.fleet_id,
        machine: here.machine,
        protocol: skein::machine::pair::PROTOCOL,
        arch: status.arch.to_string(),
        cores: skein::jobs::limits().cores,
        cores_free: fresh.then_some(view.free),
        holds_repos: status.holds_repos,
        takes_jobs: status.takes_jobs,
        lets_in: port.on,
        reached_at: skein::machine::letin::reached_at(&port),
    })
}

/// Look at every paired machine now rather than at the next pass: something they are told changed.
pub(super) fn look_soon() {
    tokio::task::spawn_blocking(|| {
        let home = skein::config::skein_home();
        if skein::machine::pair::peers(&home).is_empty() {
            return;
        }
        match our_hello() {
            Ok(ours) => skein::machine::look::look_once(&home, &ours, unix_now, it_forgot_this_one),
            Err(e) => eprintln!("skein-server: paired machines were not told of a change: {e}"),
        }
        peers_moved();
    });
}

/// The machine port's first pinned route: a paired machine says its status and is answered with
/// this one's. What it said is what this machine's own page shows of it, which is how a peer this
/// machine has no address for is still heard from (`machine::look`).
async fn machine_hello(
    axum::Extension(peer): axum::Extension<skein::machine::pair::Peer>,
    Json(theirs): Json<skein::machine::pair::Hello>,
) -> Response {
    // Addresses it had not said before, from a machine this one has no way to: try them now.
    let before = skein::machine::look::heard(&peer.fleet_id).and_then(|h| h.status);
    let news = peer.address.is_none()
        && before.map(|s| s.reached_at).unwrap_or_default() != theirs.reached_at;
    let answered = tokio::task::spawn_blocking(move || {
        skein::machine::look::heard_from(
            &skein::machine::pair::Here::now()?.home,
            &peer.fleet_id,
            theirs,
            skein::machine::look::Came::Asked,
            unix_now(),
        );
        our_hello()
    })
    .await;
    peers_moved();
    if news {
        look_soon();
    }
    match answered {
        Ok(Ok(ours)) => Json(ours).into_response(),
        Ok(Err(why)) => refused(StatusCode::INTERNAL_SERVER_ERROR, why),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// The machine port's notice that the calling peer forgot this machine (SKEIN-1777). The caller is
/// the certificate the pinned layer found, never a fleet the request names, so only the machine
/// that paired can end its own pairing here. Its record goes, and a note says so on this
/// machine's Settings, Other machines.
async fn machine_forget(
    axum::Extension(peer): axum::Extension<skein::machine::pair::Peer>,
) -> Response {
    let home = skein::config::skein_home();
    let gone = tokio::task::spawn_blocking(move || it_forgot_this_one(&home, &peer)).await;
    match gone {
        Ok(Ok(())) => Json(serde_json::json!({ "forgotten": true })).into_response(),
        Ok(Err(why)) => refused(StatusCode::INTERNAL_SERVER_ERROR, why),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// **Look at every paired machine every `machine::look::look_every()`** (SKEIN-1741): tell each
/// this machine's status and hear its own. Whether or not this machine answers other machines
/// itself: a machine that only ever joined has no machine port and still looks at the ones it
/// joined. On the reconciler registry (SKEIN-1523), whose passes run on the blocking pool, so a
/// stalled peer holds no runtime worker.
pub(super) struct MachineLook(pub std::path::PathBuf);

impl skein::reconcile::Reconciler for MachineLook {
    fn name(&self) -> &'static str {
        "paired-machines"
    }
    fn keeps(&self) -> &'static str {
        "the machine port as its switch says, each paired machine told this one's status, and its \
         own heard"
    }
    fn every(&self) -> Duration {
        skein::machine::look::look_every()
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        let home = &self.0;
        // A port that could not be opened is tried again. A pass runs on the blocking pool, where
        // waiting for it holds no runtime worker.
        tokio::runtime::Handle::current().block_on(letin::settle(home));
        // The port, or an address the computer is reached at, may have moved since a page asked.
        let mut mark = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(&format!("{:?}", letin::now(home)), &mut mark);
        skein::stream::stale_when_moved("/api/machine/let-in", std::hash::Hasher::finish(&mark));
        let mut failed = None;
        if !skein::machine::pair::peers(home).is_empty() {
            match our_hello() {
                Ok(ours) => {
                    skein::machine::look::look_once(home, &ours, unix_now, it_forgot_this_one);
                    peers_moved();
                }
                Err(e) => {
                    failed = Some(format!(
                        "paired machines were not looked at: this machine cannot say who it is \
                         ({e})"
                    ))
                }
            }
        }
        // What each box's waiting jobs may offer (SKEIN-1744): the machines just heard from.
        let machines = skein::remotejob::offerable(home, unix_now());
        skein::remotejob::write_offers(&skein::jobs::Places::live(), &machines, chrono::Utc::now());
        failed.map_or(Ok(Vec::new()), Err)
    }
}

/// A route of the machine port, and what answers it.
pub(super) type Served = (&'static Route, axum::routing::MethodRouter);

/// The machine port's routes, and nothing else: no cockpit page, no API, no token. Its own
/// listener, so the cockpit's port and its token stay out of reach of other machines
/// (`docs/designs/jobs-on-another-machine.md`, "Finding and trusting each other"). A new one is a
/// line here, and who may call it is in its [`Route`].
pub(super) fn served() -> Vec<Served> {
    use super::{remotejob as job, repomove as repo};
    use skein::machine::{pair, repo as moved};
    vec![
        (&pair::PAIR, post(machine_pair)),
        (&pair::HELLO, post(machine_hello)),
        (&pair::FORGET, post(machine_forget)),
        (&skein::remotejob::OFFER, post(job::machine_jobs_offer)),
        (&skein::remotejob::SEND, post(job::machine_jobs_send)),
        (&skein::remotejob::OUTPUT, post(job::machine_jobs_output)),
        (&skein::remotejob::STOP, post(job::machine_jobs_stop)),
        (&moved::ROOM, post(repo::machine_repo_room)),
        (&moved::SEND, post(repo::machine_repo_send)),
        (&moved::IMPORTING, post(repo::machine_repo_importing)),
        (&moved::START, post(repo::machine_repo_start)),
    ]
}

/// A request's body, ended with an error once nothing of it has come for `quiet`: a machine that lost
/// its power says no goodbye, and what waits for the rest would wait for ever (SKEIN-2159).
struct Heard {
    body: axum::body::BodyDataStream,
    quiet: Duration,
    /// Runs only while more is waited for.
    until: Option<std::pin::Pin<Box<tokio::time::Sleep>>>,
}

impl tokio_stream::Stream for Heard {
    type Item = Result<axum::body::Bytes, axum::BoxError>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        use std::task::Poll;
        if let Poll::Ready(more) = std::pin::Pin::new(&mut self.body).poll_next(cx) {
            self.until = None;
            return Poll::Ready(more.map(|part| part.map_err(Into::into)));
        }
        let quiet = self.quiet;
        let until = (self.until).get_or_insert_with(|| Box::pin(tokio::time::sleep(quiet)));
        std::future::Future::poll(until.as_mut(), cx).map(|()| {
            let why = format!("nothing more came for {} seconds", quiet.as_secs());
            Some(Err(why.into()))
        })
    }
}

/// The routes `served`, each asking of its caller what it says, and each request's body [`Heard`].
fn machine_routes(served: Vec<Served>, quiet: Duration) -> Router {
    let heard = axum::middleware::map_request(move |asked: axum::extract::Request| async move {
        asked.map(|body| {
            axum::body::Body::from_stream(Heard {
                body: body.into_data_stream(),
                quiet,
                until: None,
            })
        })
    });
    let routes = served.into_iter().fold(Router::new(), |all, (route, by)| {
        let most = route.asks.map_or_else(
            axum::extract::DefaultBodyLimit::disable,
            axum::extract::DefaultBodyLimit::max,
        );
        let asks = axum::middleware::from_fn_with_state(route, admitted);
        all.route(route.path, by.layer(most).route_layer(asks))
    });
    routes.layer(heard)
}

/// How many connections may be waiting on the machine port's doorstep at once (SKEIN-1780): TLS
/// handshakes in flight, and connections from a certificate no peer paired with. Its own doorstep,
/// not the cockpit's (`skein::knock::doorstep`): a flood at one port must not evict the other's
/// arrivals, and this one is reachable from other machines. Smaller than the cockpit's
/// `knock::ROOM`, because a machine has a handful of peers, each opening a connection or two at a
/// time, where a browser opens six per tab; a chosen figure, not a measured one.
pub(super) const MACHINE_ROOM: usize = 16;

/// The machine port's one doorstep, process-wide as the cockpit's is (`skein::knock::doorstep`),
/// so `/api/machine/doorstep` can serve its count beside the cockpit's (SKEIN-1793): a flood from
/// another machine is bounded by it, and would be invisible if its evictions reached nothing.
pub(super) fn machine_doorstep() -> &'static std::sync::Arc<skein::knock::Doorstep> {
    static ONE: std::sync::OnceLock<std::sync::Arc<skein::knock::Doorstep>> =
        std::sync::OnceLock::new();
    ONE.get_or_init(|| skein::knock::Doorstep::with_room(MACHINE_ROOM))
}

/// How long a connection may be open with no request on its way, and a request go on with nothing
/// more of it coming.
pub(super) const IDLE: Duration = Duration::from_secs(60);

/// The machine port's accept loop: TLS first, then the routes, with the handshake's two
/// fingerprints on every request the connection carries. `axum::serve` cannot do the first, so the
/// connection is served by hand, as the cockpit's is (`main.rs`).
///
/// **Through a doorstep, as the cockpit's port is** (`skein::knock`, SKEIN-1780). Every arrival is
/// admitted, and over [`MACHINE_ROOM`] the oldest connection that has not proved itself is closed,
/// so a flood of connections that never finish their handshake displaces itself and not the next
/// paired machine. A connection proves itself by finishing the handshake with a certificate one of
/// this machine's peers paired with, and leaves the doorstep then; anything else (a handshake
/// still going, or a certificate nobody pinned, which may only pair) stays evictable and is closed
/// at `knock::grace()` whatever it is doing.
///
/// **`stopped` ends all of it at once**: the listener, and every connection however far it is, so
/// that turning the switch off is not something a transfer under way can outlast.
pub(super) async fn serve_machine_port(
    listener: tokio::net::TcpListener,
    config: std::sync::Arc<rustls::ServerConfig>,
    ours: String,
    mut stopped: tokio::sync::watch::Receiver<bool>,
    served: Vec<Served>,
    idle: Duration,
) {
    use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
    use hyper_util::server::conn::auto::Builder as ConnBuilder;
    use hyper_util::service::TowerToHyperService;
    let acceptor = tokio_rustls::TlsAcceptor::from(config);
    let door = machine_doorstep();
    let grace = skein::knock::grace();
    let mut failing = 0u32;
    let routes =
        machine_routes(served, idle).layer(axum::middleware::from_fn(super::starting::hold));
    loop {
        let arrived = tokio::select! {
            arrived = listener.accept() => arrived,
            _ = stopped.wait_for(|s| *s) => return,
        };
        let (stream, _) = match arrived {
            Ok(v) => {
                failing = 0;
                v
            }
            Err(e) => {
                failing = failing.saturating_add(1);
                if failing == 1 {
                    eprintln!("skein-server: the machine port cannot accept connections: {e}");
                }
                tokio::time::sleep(Duration::from_millis(100 * u64::from(failing.min(50)))).await;
                continue;
            }
        };
        let knock = door.admit();
        let acceptor = acceptor.clone();
        let ours = ours.clone();
        let routes = routes.clone();
        let mut stopped = stopped.clone();
        tokio::spawn(async move {
            let deadline = tokio::time::sleep(grace);
            tokio::pin!(deadline);
            // A caller that never finishes its handshake, or presents no certificate, is dropped
            // without an answer: nothing on this port is served to an unproved key.
            let tls = tokio::select! {
                done = acceptor.accept(stream) => match done {
                    Ok(tls) => tls,
                    Err(_) => return,
                },
                _ = knock.ousted() => return,
                _ = &mut deadline => return,
                _ = stopped.wait_for(|s| *s) => return,
            };
            let Some(theirs) = skein::machine::tls::peer_fingerprint(tls.get_ref().1) else {
                return;
            };
            let pinned = {
                let home = skein::config::skein_home();
                let fp = theirs.clone();
                tokio::task::spawn_blocking(move || {
                    skein::machine::pair::peer_with_fingerprint(&home, &fp)
                })
                .await
                .is_ok_and(|read| matches!(read, Ok(Some(_))))
            };
            if pinned {
                knock.prove();
            }
            let routes = routes.layer(axum::Extension(Caller(
                skein::machine::pair::Fingerprints {
                    offerer: ours,
                    joiner: theirs,
                },
            )));
            let mut builder = ConnBuilder::new(TokioExecutor::new());
            // A connection is kept between two asks, and one whose machine went to sleep says
            // nothing: it ends once no request came for this long.
            builder
                .http1()
                .timer(TokioTimer::new())
                .header_read_timeout(idle);
            let conn =
                builder.serve_connection(TokioIo::new(tls), TowerToHyperService::new(routes));
            tokio::pin!(conn);
            // As the cockpit's loop: the deadline is disarmed rather than obeyed once it fires on a
            // proven connection, and an unproven one is closed by it or by eviction.
            let mut watching = true;
            loop {
                tokio::select! {
                    _ = &mut conn => break,
                    _ = knock.ousted() => break,
                    _ = stopped.wait_for(|s| *s) => break,
                    _ = &mut deadline, if watching => {
                        watching = false;
                        if !knock.proven() {
                            break;
                        }
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skein::machine::{call, pair, tls};

    /// **Pair pressed with nothing pasted asks for the line**, and an address and a code with no line
    /// are taken as they are (SKEIN-2140).
    ///
    /// What would make it fail: `JoinReq::read` handing on an empty address, which is then refused
    /// with a sentence about a field the page does not show.
    #[test]
    fn pairing_with_no_line_asks_for_the_line() {
        let ask = |address: &str, code: &str| {
            JoinReq {
                line: " ".into(),
                address: address.into(),
                code: code.into(),
            }
            .read()
        };
        for address in ["", "me@mini"] {
            let why = ask(address, "").unwrap_err();
            assert!(why.contains("copy the whole line it shows"), "{why}");
        }
        assert_eq!(
            ask("mini", "c0de").unwrap(),
            ("mini".to_string(), "c0de".to_string())
        );
    }

    /// **Whom each route of the machine port serves is written here a second time**, so that a new
    /// one, or one that asks less of its caller than it did, is looked at. What a real server
    /// answers each kind of caller is `tests/server/callers.rs`, which has the same list.
    ///
    /// What would make it fail: a route added to `served`, or its `who` loosened, and not here.
    #[test]
    fn who_may_call_each_machine_route() {
        use call::Who::{Anyone, Paired, SameSkein};
        let served: Vec<_> = served().iter().map(|(r, _)| (r.path, r.who)).collect();
        assert_eq!(
            served,
            [
                ("/machine/pair", Anyone),
                ("/machine/hello", Paired),
                ("/machine/forget", Paired),
                ("/machine/jobs/offer", SameSkein),
                ("/machine/jobs/send", SameSkein),
                ("/machine/jobs/output", SameSkein),
                ("/machine/jobs/stop", SameSkein),
                ("/machine/repos/room", SameSkein),
                ("/machine/repos/send", SameSkein),
                ("/machine/repos/importing", SameSkein),
                ("/machine/repos/start", SameSkein),
            ],
            "write the new route in tests/server/callers.rs as well"
        );
    }

    /// **A route made up here is asked and answered by its [`Route`] and one line of what is
    /// served**, only its own caller reaches it, and a connection nobody asks over ends.
    ///
    /// What would make it fail: a route that needs anything else written down for it; the peer not
    /// told to what answers it; `who` not asked of the caller; an idle connection kept for ever.
    #[test]
    fn a_made_up_route_is_one_line_here() {
        static MADE_UP: Route = Route {
            path: "/machine/made-up",
            who: call::Who::SameSkein,
            asks: Some(1 << 10),
            wait: Duration::from_secs(20),
            answers: 1 << 10,
        };
        async fn made_up(
            axum::Extension(peer): axum::Extension<pair::Peer>,
            Json(asked): Json<String>,
        ) -> String {
            format!("\"{asked}, {}\"", peer.name)
        }

        let _env = super::super::env_lock();
        let dir = super::super::scratch_dir("made-up");
        let mut pins = super::super::env_pins();
        pins.set("SKEIN_HOME", dir.join("here"))
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        // Each home's certificate, and its record of the machine whose certificate is `theirs`.
        let id = |home: &str| {
            std::fs::create_dir_all(skein::state::home::machine(&dir.join(home))).unwrap();
            pair::identity(&dir.join(home)).unwrap()
        };
        let paired = |home: &str, name: &str, theirs: &tls::Identity, at: Option<String>| {
            let peer = serde_json::json!({ "fleet_id": name, "name": name, "address": at,
                "paired_at": 0, "fingerprint": theirs.fingerprint });
            let record = skein::state::home::machine(&dir.join(home)).join("peers.json");
            std::fs::write(record, serde_json::json!([peer]).to_string()).unwrap();
            serde_json::from_value::<pair::Peer>(peer).unwrap()
        };
        let (here, there, stranger) = (id("here"), id("there"), id("stranger"));
        paired("here", "m3-max", &there, None);

        let rt = tokio::runtime::Runtime::new().unwrap();
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let at = listener.local_addr().unwrap().to_string();
        let (_stop, stopped) = tokio::sync::watch::channel(false);
        rt.spawn(serve_machine_port(
            listener,
            tls::server_config(&here).unwrap(),
            here.fingerprint.clone(),
            stopped,
            vec![(&MADE_UP, post(made_up))],
            Duration::from_secs(1),
        ));

        let peer = paired("there", "mini-01", &here, Some(at));
        let home = dir.join("there");
        let mut link = call::Link::to(&home, &peer);
        let said = link.ask(&MADE_UP, &"hello").unwrap();
        assert_eq!(said.read::<String>().unwrap(), "hello, m3-max");
        std::thread::sleep(Duration::from_secs(2));
        assert!(!link.connected(), "a connection nobody asks over was kept");
        let said = link.ask(&MADE_UP, &"again").unwrap();
        assert_eq!(said.read::<String>().unwrap(), "again, m3-max");
        // While this server starts, its peer is told so, and nothing it asks is done (SKEIN-2120).
        super::super::starting::step("mending the fleet");
        let held = link.ask(&MADE_UP, &"now").unwrap();
        super::super::starting::Front::default().ready(Router::new());
        assert_eq!(held.status, 503);
        assert!(held.said().contains("mending the fleet"), "{}", held.said());
        let home = dir.join("stranger");
        let said = call::Link::to(&home, &peer).ask(&MADE_UP, &"hello");
        assert_eq!(said.unwrap().status, 403, "{}", stranger.fingerprint);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

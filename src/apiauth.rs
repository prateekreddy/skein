//! Who is allowed to drive the cockpit's API.
//!
//! Until this existed, nobody was asked. The server bound loopback and the README named the
//! network as the auth boundary — which is a sound argument right up until you notice who else is
//! on the loopback side of it. **Measured, from inside a box in this fleet:**
//!
//! ```text
//! curl http://host.docker.internal:7878/api/boxes        → 200
//! curl http://host.docker.internal:7878/api/fleet/git-grants → 200
//! ```
//!
//! A box is not a neighbour on a trusted network. It is the party [`crate::gitgate`] exists to
//! constrain, and it had unauthenticated write access to the API that governs the constraint. The
//! whole of gitgate could be undone through it without touching a token:
//!
//! 1. `skein box-request write <self> <any repo> "…"` files a request.
//! 2. `POST /api/fleet/git-grants/<id> {"approve":true,"hours":0}` approves it, permanently.
//! 3. The host mints a write token for that repository and places it in the box.
//!
//! Or more directly: `POST /api/boxes/<name>/settings` with
//! `{"setting":"privileged","value":true}` makes a box the workshop box, which skips every
//! isolation bind, and it takes effect at the box's next start with nobody asked.
//! (`POST /api/boxes/<name>/git-scope` un-scoped a box's GitHub credential the same way, until that
//! scope was removed, SKEIN-1643.)
//!
//! **The shape of the fix, and why this one.** The secret lives at `~/.skein/private/api-token`, 0600. That
//! path is the point: a box has `~/.skein/repos` and `~/.skein/boxes` bind-mounted into it, and
//! *not* `~/.skein` itself — checked, not assumed — so the file is out of reach of exactly the
//! party this is about, while staying trivially available to the host that wrote it.
//!
//! Rejected: filtering by peer address. `host.docker.internal` resolves to a link-local address and
//! the connection still arrives, so what the server sees depends on the container runtime's
//! plumbing rather than on anything skein controls. A rule that has to be re-derived per Docker
//! release is not a boundary. A secret is true regardless of how the packet got here.
//!
//! **A browser holds two values, and neither opens anything alone.** Both are made from the token
//! ([`session_cookie`], [`page_key`]) and neither gives back the token or the other:
//!
//! * a cookie, which the browser sends by itself and page script cannot read. A browser sends a
//!   host's cookies to every port of that host, so another server on this machine may be sent it.
//! * a key the page keeps in its own storage, which is per port, and puts on each request. Script in
//!   the page can read it.
//!
//! `curl` and the CLI send the token itself, as `Authorization: Bearer`. The token is not taken as a
//! cookie.

use axum::http::{HeaderMap, StatusCode};

/// The cookie the browser carries: [`session_cookie`], never the token. `HttpOnly`, so page script
/// cannot read it back out and hand it
/// somewhere; `SameSite=Strict`, which closes the cross-site POSTs the API was open to — the JSON
/// routes were protected only by axum's content-type check and preflight, and the bodyless ones
/// (`/api/fleet/git-probe`, and the repo pull since removed) were not protected at all.
pub const COOKIE: &str = "skein_api";

/// The header the page puts its key in ([`page_key`]).
pub const PAGE_HEADER: &str = "x-skein-page";

/// `$SKEIN_HOME/private/api-token` (SKEIN-1152; at the top of `$SKEIN_HOME` before it).
pub fn token_path() -> std::path::PathBuf {
    token_path_in(&crate::config::skein_home())
}

/// [`token_path`] on the volume at `home`.
pub fn token_path_in(home: &std::path::Path) -> std::path::PathBuf {
    crate::config::private_dir_in(home).join("api-token")
}

/// Is the auth-off switch set in this process's environment?
///
/// The reading on its own, which is not the same answer as [`disabled`] everywhere skein runs.
/// `skein doctor` reports on the switch rather than acting on it, so it wants this one.
pub fn switch_set() -> bool {
    matches!(
        std::env::var("SKEIN_NO_API_AUTH").ok().as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

/// Is this process running under the fleet's doorway — the cockpit, or something it started?
///
/// **Not `SKEIN_IN_FLEET`, which is the obvious answer and a dead one.** skein stands inside the
/// sandbox it manages, so there is no second deployment to tell apart, and nothing in this tree sets
/// that variable (SKEIN-643): `grep -rn SKEIN_IN_FLEET . --exclude-dir=.git` is 11 lines and every one of them
/// is a comment, with `fleet::start_server` passing the doorway `SKEIN_HOME` and nothing else. A
/// fleet created before that commit still carries it, which is exactly the trap: gating on it would
/// look right on such a machine and refuse nothing at all on a fleet created today.
///
/// [`crate::doorway::INHERITED_ONLY`] is the live one. `src/server-doorway.py`'s `spawn` sets it on
/// the server's environment at the exec, beside the listening descriptor, and nothing else in the
/// tree writes it.
///
/// **What it marks: the cockpit, and nothing a box starts.** It used to reach further, because a box
/// session inherited the cockpit's whole environment: `env | grep SKEIN_LISTEN` in a box answered
/// `SKEIN_LISTEN_INHERITED_ONLY=1`, so a `skein-server` started *inside a box* with the switch set
/// was refused too — by a leak rather than by a decision. A box session now inherits only the
/// box's allow-list (`place::INHERITED_ENV`, SKEIN-972), and this variable is not on it. A box started before that still carries it until it restarts, which is why
/// `tests/ui/harness/server.mjs` still strips it. The in-box half of the refusal is kept, on purpose
/// now, by [`inside_a_box`] (SKEIN-1086).
///
/// **Why a box is refused as well as the cockpit.** The switch's justification is "an owner who has
/// some other boundary", and docs/decisions/the-cockpit-port-is-never-free.md's answer to why there is none in-fleet is the shared network
/// namespace — which a box is on. A server a box starts with auth off is reachable from every other
/// box exactly as the cockpit is. What lies outside both is a machine that is not a skein fleet, and
/// there the switch works exactly as it is documented to.
///
/// **A box cannot forge it in either direction, which is the property that matters.** A box setting
/// this in its own shell changes its own processes and nothing about the cockpit: an environment is
/// written only by whoever execs the process, the cockpit is exec'd by the doorway in the sandbox,
/// and no box starts it. Nothing here is read from a file, a setting or a request, so there is
/// nothing a box can create to make the cockpit refuse to start — which would hand it a way to stop
/// the fleet — and nothing it can delete to make the cockpit accept the switch. A signal derived
/// from the fleet root or from a marker file would fail on precisely that point, since
/// `~/.skein/boxes` is bind-mounted into every box. This variable already decides whether skein may
/// be the cockpit at all (docs/decisions/the-cockpit-port-is-never-free.md), so it carries no trust it was not carrying already.
fn under_the_fleets_doorway() -> bool {
    crate::doorway::inherited_only()
}

/// The variable the box launcher exports into every box's session, to say it is one.
pub const IN_BOX: &str = "SKEIN_IN_BOX";

/// Is this process inside a box — started from a box's session, which `fleet::boxstart` marks
/// with [`IN_BOX`] on purpose (SKEIN-1086)?
///
/// **The deliberate replacement for a leak.** Until SKEIN-972 a server a box started carried the
/// doorway's [`crate::doorway::INHERITED_ONLY`] by inheritance, and [`under_the_fleets_doorway`]
/// refused the switch for it by accident. That variable means "exec'd by the doorway, holding its
/// socket", which a box's server is not, and it also made such a server refuse to bind a port of its
/// own. The question the refusal actually asks is "is this on the fleet's network namespace", and a
/// box answers yes for the reason given under [`under_the_fleets_doorway`]. So the launcher says so
/// in a variable of its own, and this reads it.
///
/// **What it can and cannot be made to say.** It cannot reach the cockpit: the doorway execs the
/// cockpit, not a box, so setting it in a box changes that box's processes only. A box CAN unset it
/// in its own shell and then start a server with the switch on. That is not a boundary this check
/// could hold: a box that means to serve something unauthenticated on the shared namespace can do
/// so with any program at all. What the check stops is the accident — an agent or a person running
/// the documented switch inside a box and exposing the API to every other box without knowing it.
fn inside_a_box() -> bool {
    std::env::var(IN_BOX).is_ok_and(|value| value == "1")
}

/// Where the switch is refused: under the fleet's doorway, or inside a box.
fn refused_here() -> bool {
    under_the_fleets_doorway() || inside_a_box()
}

/// Is API auth switched off?
///
/// For a fleet whose owner has some other boundary and does not want this one. Deliberately an env
/// var and not a setting: a setting for it would be reachable through the very API it disarms.
///
/// **Under the fleet's doorway, or inside a box, the answer is no, whatever the variable says**
/// (SKEIN-962 for the cockpit, SKEIN-1086 for a box; and
/// docs/decisions/the-cockpit-port-is-never-free.md, which has said "in-fleet there is no such boundary, so the switch is refused"
/// since it was written). The switch is for an owner who has some other boundary; here there is none to
/// have — every box shares one network namespace with the cockpit's port, and the token is the
/// whole of what stands between a box and `/api/fleet/git-grants`. So there the variable stops
/// meaning "off" and starts meaning "refuse to serve": [`off_switch_refused`] is what the cockpit
/// branches on, and this staying `false` is the belt beside that brace — anything that reached a
/// route despite the refusal is still asked for the token rather than waved through.
pub fn disabled() -> bool {
    switch_set() && !refused_here()
}

/// Is the auth-off switch set where it is refused?
///
/// The cockpit serves [`off_switch_refusal`] and nothing else when this is true, and `skein doctor`
/// reports the same thing. [`under_the_fleets_doorway`] and [`inside_a_box`] are what "where"
/// means; the first is why a box cannot choose the cockpit's answer, the second what a box's own
/// server is told.
pub fn off_switch_refused() -> bool {
    switch_set() && refused_here()
}

/// What the cockpit says, and then serves, instead of starting with the switch on.
///
/// What happened, why it is refused here rather than everywhere, and what to do — in that order,
/// because the second sentence is the one that stops this reading as skein being broken.
pub fn off_switch_refusal() -> &'static str {
    "skein-server: $SKEIN_NO_API_AUTH is set and this server is running under the fleet's doorway \
     ($SKEIN_LISTEN_INHERITED_ONLY=1) or inside a box ($SKEIN_IN_BOX=1), where the switch is refused \
     (architecture §7).\n\
     The switch exists for an owner who has some other boundary. Inside the sandbox there is no \
     other boundary to have: every box shares one network namespace with this port, so the fleet's \
     API token is the only thing standing between a box and /api/fleet/git-grants.\n\
     Nothing but this message is served, on any path. Unset $SKEIN_NO_API_AUTH wherever this server \
     is started and restart it, then open the cockpit from the host with:\n    \
     open \"http://127.0.0.1:7878/?t=$(cat ~/.skein/private/api-token)\"\n"
}

/// **The one way to open the cockpit with its token**, from the host (SKEIN-1185).
///
/// On the documented install nothing prints a URL anywhere a person is looking: `skein-server`
/// runs under the fleet's doorway inside the sandbox, where what it prints is kept in a log and so
/// holds no key. So every place that tells a person how to get
/// in gives this line, which works from the host: this refusal, the off-switch refusal above, the
/// cockpit's own 401 wall and the end of `bootstrap.sh`.
/// `the_way_in_is_one_line_everywhere_it_is_given` names the tests that hold each to it.
pub const OPEN_FROM_THE_HOST: &str =
    "open \"http://127.0.0.1:7878/?t=$(cat ~/.skein/private/api-token)\"";

/// The token already on disk, or `None` — never minting one.
///
/// For anything that wants to *report* on auth rather than perform it: `skein doctor` prints the URL
/// that opens the cockpit, and a diagnostic that created the fleet's credential as a side effect of
/// being run would be a surprising thing for a command whose whole job is to look.
pub fn stored() -> Option<String> {
    crate::secret::read(&token_path())
        .ok()
        .flatten()
        .map(|s| s.expose().to_string())
}

/// Set for the life of a fenced server, which must not write a token to another fleet's volume.
static NEVER_MINT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// From here on this process only reads the token.
pub fn never_mint() {
    NEVER_MINT.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Give the volume at `home` a token if it has none. A restore needs one for its take-over page,
/// because a backup never carries the old one.
pub fn mint_at(home: &std::path::Path) -> Result<(), String> {
    let path = token_path_in(home);
    if std::fs::symlink_metadata(&path).is_err() {
        crate::secret::make_dir(&crate::config::private_dir_in(home))?;
        crate::secret::mint(&path, 32)?;
    }
    Ok(())
}

/// The fleet's API token as a [`crate::secret::Secret`], minting one on first use.
///
/// 32 bytes from the kernel, hex — 256 bits, so guessing is not a threat model anyone has to think
/// about again. Nothing here ever holds it as a `String`: the comparisons below go through
/// [`crate::secret::Secret::same`], and the credential becomes bare characters only where a caller
/// says [`crate::secret::Secret::expose`] and can be seen doing it.
fn minted() -> Result<crate::secret::Secret, String> {
    let path = token_path();
    // An unreadable file falls through to the mint, exactly as it did before this went through
    // `secret::read`. Propagating that error instead would be an improvement — `authorised` already
    // refuses everything when the token cannot be read, and a re-mint silently invalidates every
    // open cockpit session — but it is a change to what a person sees, so it is a decision rather
    // than a refactor.
    if let Ok(Some(existing)) = crate::secret::read(&path) {
        return Ok(existing);
    }
    if NEVER_MINT.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("this fleet does not own the volume, so it mints no token there".to_string());
    }
    crate::secret::make_dir(&crate::config::private_dir())?;
    crate::secret::mint(&path, 32)
}

/// Whether the fleet has its API token yet: until its first start is ready it has none.
pub fn made() -> bool {
    token_path().is_file()
}

/// The fleet's API token, minting one on first use.
///
/// **A [`crate::secret::Secret`], even though its two callers immediately print it.** They print it
/// into the `?t=` URL a browser needs, which is the credential's delivery channel and not a leak —
/// so each says `expose()`, one word, where the decision is visible. What the type buys is the
/// *other* caller, the one nobody has written yet: under a `String`, a `{t}` in a log line or a
/// `{:?}` of a struct holding it is a leak that looks like ordinary code, and under a `Secret` it
/// is `<secret>`.
///
/// The failure that made this worth saying out loud, from `secrets` Rule 2's own notes: converting
/// this without converting the two printers compiles clean and ships a cockpit URL that cannot open
/// the cockpit, because `{t}` becomes `<secret>` silently.
/// `a_cockpit_url_printed_to_a_terminal_carries_a_token_that_opens_the_api` in `tests/server/requests.rs` is the assertion
/// that would have caught it, and it compares the printed value with the bytes on disk rather than
/// with a shape.
pub fn token() -> Result<crate::secret::Secret, String> {
    minted()
}

/// Pull our cookie out of a `Cookie:` header.
///
/// Hand-parsed rather than pulling in a cookie crate for one value. Matches on the whole name so
/// `not_skein_api=…` cannot be read as ours.
fn cookie_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(axum::http::header::COOKIE)?.to_str().ok()?;
    raw.split(';').find_map(|part| {
        let (name, value) = part.split_once('=')?;
        (name.trim() == COOKIE).then(|| value.trim().to_string())
    })
}

/// A value only a holder of `token` can make, one per `label`.
fn derived(token: &crate::secret::Secret, label: &str) -> crate::secret::Secret {
    let out = crate::machine::pair::hmac_sha256(token.expose().as_bytes(), label.as_bytes());
    crate::secret::Secret::new(out.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// What the browser's cookie holds, for a fleet with this token.
pub fn session_cookie(token: &crate::secret::Secret) -> crate::secret::Secret {
    derived(token, "skein cockpit: the browser's cookie")
}

/// What the page keeps in its own storage, for a fleet with this token.
pub fn page_key(token: &crate::secret::Secret) -> crate::secret::Secret {
    derived(token, "skein cockpit: the page's key")
}

/// Trade the fleet's token for a browser's cookie and key, in that order; `None` for anything else.
///
/// The token comes from a `?t=` link, or from the cookie of a browser that opened its link when the
/// cookie held the token. The cookie [`session_cookie`] makes is not the token and gets nothing
/// here: it is the value another local server may have been sent.
pub fn exchange(
    offered: &str,
    headers: &HeaderMap,
) -> Option<(crate::secret::Secret, crate::secret::Secret)> {
    let token = minted().ok()?;
    (token.same(offered.trim()) || cookie_token(headers).is_some_and(|got| token.same(&got)))
        .then(|| (session_cookie(&token), page_key(&token)))
}

/// Does the cookie hold the token itself, so that loading the page again is all it needs
/// ([`exchange`])?
pub fn cookie_from_before(headers: &HeaderMap) -> bool {
    cookie_token(headers).is_some_and(|got| minted().is_ok_and(|token| token.same(&got)))
}

/// The page's key where a request cannot carry a header: `?k=`, on the few `GET`s a browser makes
/// for the page by itself. The board's stream and the terminals' sockets, a file a picture is drawn
/// from, and the sealed file a link downloads.
fn key_in_url(method: &axum::http::Method, uri: &axum::http::Uri) -> Option<String> {
    let parts: Vec<&str> = uri.path().strip_prefix('/')?.split('/').collect();
    let listed = matches!(
        parts.as_slice(),
        ["api", "events"]
            | ["api", "boxes", _, "terminal" | "file"]
            | ["api", "login", _, "terminal"]
            | ["api", "repos", _, "move-file"]
    );
    if method != axum::http::Method::GET || !listed {
        return None;
    }
    uri.query()?
        .split('&')
        .find_map(|pair| pair.strip_prefix("k=").map(str::to_string))
}

/// Does this request carry the fleet's token as `Authorization: Bearer`, or a browser's cookie and
/// page key together?
pub fn authorised(method: &axum::http::Method, uri: &axum::http::Uri, headers: &HeaderMap) -> bool {
    // No token could be read *or* minted: refusing is the only safe answer. The alternative is that
    // an unreadable `~/.skein` silently reopens every route this exists to close.
    disabled() || minted().is_ok_and(|want| carries(&want, method, uri, headers))
}

/// [`authorised`] for a server that is still starting, or that is not there: a token is read and never made, since one made
/// before the old one is in its place would sign every browser out. A cookie that holds the token
/// itself is enough, as it is for the page ([`exchange`]).
pub fn authorised_so_far(
    method: &axum::http::Method,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
) -> bool {
    let holds = |want: crate::secret::Secret| {
        carries(&want, method, uri, headers)
            || cookie_token(headers).is_some_and(|got| want.same(&got))
    };
    let token = crate::secret::read(&token_path()).ok().flatten();
    disabled() || token.is_some_and(holds)
}

/// The verb the doorway runs `skein` with to ask [`asked_by_owner`] while no server does.
pub const VERB: &str = "asked-by-owner";

/// Whether a request is the owner's, by its first line and headers as they came: [`authorised_so_far`],
/// for the doorway, which answers in the server's place when no build starts
/// (`src/server-doorway.py`) and has no rules of its own.
pub fn asked_by_owner(head: &str) -> bool {
    in_head(head, authorised_so_far)
}

/// Whether a change asked of the doorway is the owner's, by its first line and headers. The cookie
/// alone is not enough, though it is to be told why skein is stopped: a browser sends it with a
/// request any page made. The page's key and the token itself go in a header, which a page of
/// another origin cannot set here.
pub fn change_asked_by_owner(head: &str) -> bool {
    in_head(head, |method, uri, headers| {
        let token = crate::secret::read(&token_path()).ok().flatten();
        token.is_some_and(|want| carries(&want, method, uri, headers))
    })
}

/// Ask `ask` of a request given as its first line and headers; false for what is no request.
fn in_head(
    head: &str,
    ask: impl FnOnce(&axum::http::Method, &axum::http::Uri, &HeaderMap) -> bool,
) -> bool {
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(uri)) = (
        first.next().and_then(|m| m.parse().ok()),
        first.next().and_then(|u| u.parse().ok()),
    ) else {
        return false;
    };
    let mut headers = HeaderMap::new();
    for (name, value) in lines.filter_map(|line| line.split_once(':')) {
        if let (Ok(name), Ok(value)) = (
            name.parse::<axum::http::HeaderName>(),
            value.trim().parse::<axum::http::HeaderValue>(),
        ) {
            headers.append(name, value);
        }
    }
    ask(&method, &uri, &headers)
}

/// `skein asked-by-owner`: the request on stdin, `yes` or `no` on stdout. On stdin because a command
/// line is there for other processes to read.
pub fn run() -> ! {
    let mut head = Vec::new();
    let read = std::io::Read::read_to_end(&mut std::io::stdin(), &mut head);
    let owner = read.is_ok() && asked_by_owner(&String::from_utf8_lossy(&head));
    println!("{}", if owner { "yes" } else { "no" });
    std::process::exit(0);
}

fn carries(
    want: &crate::secret::Secret,
    method: &axum::http::Method,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
) -> bool {
    let key = match headers.get(PAGE_HEADER) {
        Some(key) => key.to_str().ok().map(str::to_string),
        None => key_in_url(method, uri),
    };
    if let (Some(cookie), Some(key)) = (cookie_token(headers), key) {
        if session_cookie(want).same(&cookie) & page_key(want).same(&key) {
            return true;
        }
    }
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|got| want.same(got.trim()))
}

/// Where an answer came from, weakest first (SKEIN-1565, TARGET 2c). Read from the credential a
/// call carried and never from its body: a body is whatever the caller chose to write.
///
/// Two surfaces, because two credentials. The owner's cockpit link and the host's command line
/// carry the same `api-token`, so the API cannot tell them apart, and both are [`Surface::Cockpit`]
/// here. The host terminal's own floor (deletes, stored keys, host acts) is therefore not yet held
/// above the cockpit's; what this does hold is that chat reaches none of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Surface {
    /// The chat bridge's credential, [`chat_token`]: answer a question, deny anything, stop a box.
    Chat,
    /// The fleet's API token, as the cockpit and the host's command line hold it.
    Cockpit,
}

/// `$SKEIN_HOME/private/chat-token`, beside [`token_path`] and as far out of a box's reach.
pub fn chat_token_path_in(home: &std::path::Path) -> std::path::PathBuf {
    crate::config::private_dir_in(home).join("chat-token")
}

/// **The chat bridge's credential, minting one the first time it is asked for** (SKEIN-1565).
///
/// How it is minted, plainly: by this function and nothing else, called in a process on the host
/// that can write `$SKEIN_HOME/private/`. No route mints it or returns it, so holding a credential
/// of any kind does not get you this one over the API, and a box, which has no `private/` bound in
/// (the threat model's table), cannot write or read the file. It is 256 bits from the kernel, drawn
/// apart from the API token's. Its one caller to come is the chat bridge (SKEIN-1568), which runs
/// on the host; until then a test is the only thing that mints one.
///
/// It is never a browser session: the `?t=` exchange ([`exchange`]) and the cookie compare with the
/// API token only, so this is honoured as `Authorization: Bearer` and nowhere else.
pub fn chat_token() -> Result<crate::secret::Secret, String> {
    let path = chat_token_path_in(&crate::config::skein_home());
    if let Ok(Some(existing)) = crate::secret::read(&path) {
        return Ok(existing);
    }
    if NEVER_MINT.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("this fleet does not own the volume, so it mints no token there".to_string());
    }
    crate::secret::make_dir(&crate::config::private_dir())?;
    crate::secret::mint(&path, 32)
}

/// The surface a request's credential stands for, or `None` when it carries neither.
///
/// The chat credential is looked for first and wins: a request carrying both is held to chat's
/// floor, and the auth-off switch does not lift it, since the switch is about callers with no
/// credential. It is read, never minted, here: a fleet whose bridge never asked for one has no chat
/// credential at all.
pub fn surface(
    method: &axum::http::Method,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
) -> Option<Surface> {
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim);
    if let Some(offered) = bearer.filter(|b| !b.is_empty()) {
        let chat = crate::secret::read(&chat_token_path_in(&crate::config::skein_home()));
        if let Ok(Some(chat)) = chat {
            if chat.same(offered) {
                return Some(Surface::Chat);
            }
        }
    }
    authorised(method, uri, headers).then_some(Surface::Cockpit)
}

/// What chat may reach: the queue, an answer by ref (held to each kind's floor by the reply route),
/// and stopping a box. Matched on whole path segments and the method, so nothing that merely
/// begins like one of these is let through.
pub fn chat_may_reach(method: &axum::http::Method, path: &str) -> bool {
    let parts: Vec<&str> = path.strip_prefix('/').unwrap_or("").split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return false;
    }
    matches!(
        (method.as_str(), parts.as_slice()),
        ("GET", ["api", "queue"])
            | ("POST", ["api", "queue", _])
            | ("POST", ["api", "boxes", _, "stop"])
    )
}

/// What a chat credential is told on a route above its floor.
pub fn chat_refusal() -> (StatusCode, String) {
    (
        StatusCode::FORBIDDEN,
        "From chat you can answer a box's question, deny a request or stop a box, and nothing \
         else: everything more needs the cockpit. Open the cockpit to do this.\n"
            .to_string(),
    )
}

/// The refusal, phrased so the person reading it in a terminal knows what to do next.
pub fn refusal() -> (StatusCode, String) {
    (
        StatusCode::UNAUTHORIZED,
        format!(
            "this API needs the fleet's token. From the host, open the cockpit with \
             `{OPEN_FROM_THE_HOST}`, or send `Authorization: Bearer $(cat {})`.\n",
            token_path().display()
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(axum::http::HeaderName, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(k.clone(), HeaderValue::from_str(v).unwrap());
        }
        h
    }

    /// [`super::authorised`] and [`super::surface`] for a read no route takes a key in the URL of.
    fn authorised(headers: &HeaderMap) -> bool {
        super::authorised(
            &axum::http::Method::GET,
            &"/api/boxes".parse().unwrap(),
            headers,
        )
    }
    fn surface(headers: &HeaderMap) -> Option<Surface> {
        super::surface(
            &axum::http::Method::GET,
            &"/api/boxes".parse().unwrap(),
            headers,
        )
    }

    /// **What would make this fail:** the same label for both, or either made without the token.
    #[test]
    fn a_browsers_two_values_are_neither_the_token_nor_each_other() {
        let [one, other] = ["skein-test-a", "skein-test-b"].map(crate::secret::Secret::new);
        let made = [
            session_cookie(&one),
            page_key(&one),
            session_cookie(&other),
            page_key(&other),
        ];
        for (i, a) in made.iter().enumerate() {
            assert_eq!(a.expose().len(), 64);
            assert!(!a.is(&one) && !a.is(&other));
            assert!(made[i + 1..].iter().all(|b| !a.is(b)));
        }
    }

    /// **What would make this fail:** `?k=` read on any other route, or on a request that changes
    /// something.
    #[test]
    fn a_key_in_the_url_is_read_only_where_a_page_cannot_send_a_header() {
        use axum::http::Method;
        for (method, uri, read) in [
            (Method::GET, "/api/events?k=x", true),
            (Method::GET, "/api/boxes/web/terminal?shell=1&k=x", true),
            (Method::GET, "/api/login/claude/terminal?k=x", true),
            (Method::GET, "/api/boxes/web/file?path=a&k=x", true),
            (Method::GET, "/api/repos/web/move-file?k=x", true),
            (Method::GET, "/api/events?kk=x", false),
            (Method::GET, "/api/boxes?k=x", false),
            (Method::GET, "/api/boxes/web/files?k=x", false),
            (Method::HEAD, "/api/events?k=x", false),
            (Method::POST, "/api/boxes/web/file?k=x", false),
            (Method::POST, "/api/boxes/web/stop?k=x", false),
        ] {
            let got = key_in_url(&method, &uri.parse().unwrap());
            assert_eq!(got.as_deref(), read.then_some("x"), "{method} {uri}");
        }
    }

    #[test]
    fn a_cookie_is_read_by_its_whole_name() {
        let h = headers(&[(
            axum::http::header::COOKIE,
            "other=1; skein_api=abc; trailing=2",
        )]);
        assert_eq!(cookie_token(&h).as_deref(), Some("abc"));

        // A cookie whose name merely *ends* with ours is not ours. Without a whole-name match this
        // is the shape that lets an unrelated cookie authenticate.
        let h = headers(&[(axum::http::header::COOKIE, "not_skein_api=abc")]);
        assert_eq!(cookie_token(&h), None);
    }

    #[test]
    fn no_cookie_header_is_not_an_error() {
        assert_eq!(cookie_token(&HeaderMap::new()), None);
    }

    /// **Every refusal that tells a person how to open the cockpit gives the same line, and it is
    /// the one that works from the host** (SKEIN-1185): the API's 401 and the off-switch refusal.
    /// The install's last words give it too (`fleet::install`'s
    /// `a_first_install_ends_with_the_way_into_the_cockpit`, which runs a first install), and so
    /// does the cockpit's own 401 wall (`tests/ui/next.mjs`, "a visitor with no token").
    ///
    /// What would make it fail: putting "the URL skein printed" back into [`refusal`] or
    /// [`off_switch_refusal`], or either of them dropping the line.
    #[test]
    fn the_way_in_is_one_line_everywhere_it_is_given() {
        // `refusal` names the token's path, so it resolves `$SKEIN_HOME`: pinned, or run alone this
        // reads whatever home the process was started with (SKEIN-626).
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir);
        let (_, said) = refusal();
        for said in [said.as_str(), off_switch_refusal()] {
            assert!(
                said.contains(OPEN_FROM_THE_HOST),
                "a refusal does not give `{OPEN_FROM_THE_HOST}`: {said}"
            );
            for gone in [
                "URL skein printed",
                "URL skein prints",
                "what the cockpit prints",
            ] {
                assert!(
                    !said.contains(gone),
                    "\"{gone}\" points at output nobody sees on the documented install"
                );
            }
        }
    }

    /// The failure that matters most: not "a wrong token is refused" but "an absent one is". A
    /// missing cookie and a missing header must never fall through to allowed.
    #[test]
    fn nothing_at_all_is_refused() {
        // Point $SKEIN_HOME somewhere writable so `token()` mints rather than failing for its own
        // reasons, and make sure the auth switch is not what is doing the work.
        //
        // The lock is not optional. cargo runs these as threads in one process, so $SKEIN_HOME is
        // shared: without it this test moved the home out from under any other test mid-run — and
        // then deleted the directory. It passed alone and took a neighbour down whenever a second
        // $SKEIN_HOME test existed in this module, which is the shape of a flake nobody can place.
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        // Pinned rather than set: the home this points at is deleted at the end of the test, and
        // a variable naming a deleted directory is worse for the next test than one naming nothing.
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir).unset("SKEIN_NO_API_AUTH");
        assert!(!authorised(&HeaderMap::new()));

        let good = token().unwrap();
        let good = good.expose();
        assert_eq!(good.len(), 64, "256 bits, hex");
        assert!(authorised(&headers(&[(
            axum::http::header::AUTHORIZATION,
            &format!("Bearer {good}"),
        )])));
        // A browser needs both of its values, each in its own place, and the token is neither.
        let token = crate::secret::Secret::new(good);
        let (cookie, key) = (session_cookie(&token), page_key(&token));
        let (cookie, key, none) = (cookie.expose(), key.expose(), "0".repeat(64));
        for (in_cookie, in_header, opens) in [
            (cookie, key, true),
            (cookie, "", false),
            ("", key, false),
            (key, cookie, false),
            (cookie, cookie, false),
            (key, key, false),
            (cookie, good, false),
            (good, key, false),
            (good, good, false),
            (cookie, &none, false),
            (&none, key, false),
        ] {
            let sent = headers(&[
                (axum::http::header::COOKIE, &format!("{COOKIE}={in_cookie}")),
                (axum::http::HeaderName::from_static(PAGE_HEADER), in_header),
            ]);
            assert_eq!(authorised(&sent), opens, "{in_cookie} and {in_header}");
        }
    }

    /// `skein doctor` prints the cockpit URL, so it reads the token — and reading must not create it.
    /// A fleet whose credential was minted by running a diagnostic has one nobody chose to make.
    #[test]
    fn looking_at_the_token_does_not_create_one() {
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir);

        assert_eq!(stored(), None, "nothing on disk is nothing to report");
        assert!(
            !dir.join("private/api-token").exists(),
            "looking must not have written one"
        );

        let minted = token().unwrap();
        assert_eq!(
            stored().as_deref(),
            Some(minted.expose()),
            "and once one exists, it is what doctor prints"
        );

        // Owner-only, asserted here because it was asserted nowhere. `volume.rs` checks that a
        // 0600 `api-token` survives a volume move, but it writes that fixture itself — so the mode
        // the MINTER produces had no test at all, on the credential that authenticates every
        // mutating route.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("private/api-token"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the fleet's API token was {mode:o}");
        }
    }

    /// **The chat credential is its own, minted once, owner-only, and read as chat and nothing
    /// more** (SKEIN-1565). The API token is still the cockpit, and a request carrying both is
    /// held to chat's floor.
    ///
    /// What would make it fail: the chat credential minted at the API token's path or equal to it;
    /// [`surface`] checking the API token first, so a request carrying both is the cockpit; chat
    /// matched by prefix in [`chat_may_reach`].
    #[test]
    fn the_chat_credential_is_its_own_and_reaches_only_chats_routes() {
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir).unset("SKEIN_NO_API_AUTH");
        let api = token().unwrap();
        let chat = chat_token().unwrap();
        assert!(!api.same(chat.expose()), "chat was given the API token");
        assert!(
            chat_token().unwrap().same(chat.expose()),
            "asking again minted another"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("private/chat-token"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the chat credential was {mode:o}");
        }
        let bearer = |t: &str| format!("Bearer {t}");
        let auth = axum::http::header::AUTHORIZATION;
        let cookie = axum::http::header::COOKIE;
        assert_eq!(
            surface(&headers(&[(auth.clone(), &bearer(chat.expose()))])),
            Some(Surface::Chat)
        );
        assert_eq!(
            surface(&headers(&[(auth.clone(), &bearer(api.expose()))])),
            Some(Surface::Cockpit)
        );
        assert_eq!(
            surface(&headers(&[
                (auth.clone(), &bearer(chat.expose())),
                (cookie.clone(), &format!("{COOKIE}={}", api.expose())),
            ])),
            Some(Surface::Chat),
            "a chat call that also carried the cockpit's cookie was let through as the cockpit"
        );
        assert_eq!(
            surface(&headers(&[(
                cookie,
                &format!("{COOKIE}={}", chat.expose())
            )])),
            None,
            "the chat credential worked as a cookie"
        );
        assert!(
            exchange(chat.expose(), &HeaderMap::new()).is_none(),
            "the chat credential became a session"
        );

        use axum::http::Method;
        for (method, path, may) in [
            (Method::GET, "/api/queue", true),
            (Method::POST, "/api/queue/a7k3m", true),
            (Method::POST, "/api/boxes/web-main/stop", true),
            (Method::POST, "/api/queue", false),
            (Method::GET, "/api/queue/a7k3m", false),
            (Method::POST, "/api/boxes/web-main/stop/x", false),
            (Method::POST, "/api/boxes/web-main/destroy", false),
            (Method::GET, "/api/boxes/web-main/settings", false),
            (Method::POST, "/api/boxes/web-main/settings", false),
            (Method::GET, "/api/queuex", false),
            (Method::POST, "/api/boxes//stop", false),
            (Method::POST, "/api/boxes/../stop", false),
            (Method::GET, "/", false),
        ] {
            assert_eq!(chat_may_reach(&method, path), may, "{method} {path}");
        }
    }

    /// **The switch is refused inside a box, and honoured where neither marker is set**
    /// (SKEIN-1086).
    ///
    /// What would make each half fail: dropping [`inside_a_box`] from [`refused_here`] fails the
    /// first (a box's own server takes the switch and serves the API unauthenticated to every other
    /// box); making [`refused_here`] answer `true` unconditionally fails the second (the documented
    /// switch stops working for an owner outside any fleet). The doorway half of the same rule is
    /// the spawned test in `tests/server/door.rs`.
    #[test]
    fn the_switch_is_refused_inside_a_box_and_honoured_where_neither_marker_is_set() {
        let _env = crate::testutil::env_lock();
        std::env::set_var("SKEIN_NO_API_AUTH", "1");
        std::env::remove_var(crate::doorway::INHERITED_ONLY);

        std::env::set_var(IN_BOX, "1");
        assert!(
            off_switch_refused() && !disabled(),
            "a server started inside a box honoured $SKEIN_NO_API_AUTH, so it serves the fleet's \
             API unauthenticated to every box on the shared network namespace"
        );

        std::env::remove_var(IN_BOX);
        assert!(
            !off_switch_refused() && disabled(),
            "with neither the doorway's variable nor the box marker set, the documented off-switch \
             was refused anyway"
        );
    }
}

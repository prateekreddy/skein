//! Pairing with another machine (SKEIN-1740, `skein::machine::pair`): the cockpit's four routes,
//! and the machine port, which answers other machines and serves nothing of the cockpit's.

use super::*;

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn refused(status: StatusCode, said: String) -> Response {
    (status, Json(serde_json::json!({ "error": said }))).into_response()
}

#[derive(Deserialize)]
pub(super) struct OfferReq {
    address: String,
}

/// Open a pairing code on this machine. The code is the one value here that leaves its type: the
/// person reads it off this page to type it into the other cockpit, which is the design's channel
/// for it ("the code is typed in the cockpit only, never in chat or a box"). The pair secret never
/// leaves this machine and is not in any answer.
pub(super) async fn api_pair_offer(Json(req): Json<OfferReq>) -> Response {
    let made = tokio::task::spawn_blocking(move || {
        let here = skein::machine::pair::Here::now()?;
        skein::machine::pair::offer(&here, &req.address, unix_now())
    })
    .await;
    match made {
        Ok(Ok(offered)) => Json(serde_json::json!({
            "code": offered.code_for_the_page(),
            "expires_at": offered.expires_at,
            "address": offered.address,
            "answering_at": skein::machine::pair::answering_at(),
        }))
        .into_response(),
        Ok(Err(why)) => refused(StatusCode::BAD_REQUEST, why),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

#[derive(Deserialize)]
pub(super) struct JoinReq {
    address: String,
    code: String,
}

/// Pair with the machine at `address`, using the code its cockpit shows.
pub(super) async fn api_pair_join(Json(req): Json<JoinReq>) -> Response {
    let joined = tokio::task::spawn_blocking(move || {
        let here = skein::machine::pair::Here::now()?;
        skein::machine::pair::join(&here, &req.address, &req.code, unix_now())
    })
    .await;
    match joined {
        Ok(Ok(peer)) => Json(serde_json::json!({ "peer": peer })).into_response(),
        // A refusal from the other machine and a wrong address read alike to the person: both are
        // theirs to correct, and the sentence says how.
        Ok(Err(why)) => refused(StatusCode::BAD_GATEWAY, why),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// The machines this one is paired with. No secret is in a record (`machine::pair::Peer`).
pub(super) async fn api_machine_peers() -> Json<Vec<skein::machine::pair::Peer>> {
    let home = skein::config::skein_home();
    Json(
        tokio::task::spawn_blocking(move || skein::machine::pair::peers(&home))
            .await
            .unwrap_or_default(),
    )
}

/// Forget a paired machine (SKEIN-1767): its record and its pair secret go from this machine. The
/// other machine keeps its own until it forgets this one too (`machine::pair::forget` says why
/// nothing is sent to it). The answer names the machine forgotten and carries no secret.
pub(super) async fn api_forget_peer(Path(fleet_id): Path<String>) -> Response {
    let home = skein::config::skein_home();
    let gone =
        tokio::task::spawn_blocking(move || skein::machine::pair::forget(&home, &fleet_id)).await;
    match gone {
        Ok(Ok(Some(peer))) => Json(serde_json::json!({ "forgotten": peer })).into_response(),
        Ok(Ok(None)) => refused(
            StatusCode::NOT_FOUND,
            "no machine with that id is paired with this one".to_string(),
        ),
        Ok(Err(why)) => refused(StatusCode::INTERNAL_SERVER_ERROR, why),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// The machine port's pairing route: a joining machine's proof, answered with this one's.
async fn machine_pair(Json(asked): Json<skein::machine::pair::Asked>) -> Response {
    let answered = tokio::task::spawn_blocking(move || {
        let here =
            skein::machine::pair::Here::now().map_err(skein::machine::pair::Refusal::Failed)?;
        skein::machine::pair::answer(&here, &asked, unix_now())
    })
    .await;
    match answered {
        Ok(Ok(answer)) => Json(answer).into_response(),
        Ok(Err(refusal)) => refused(
            StatusCode::from_u16(refusal.status()).unwrap_or(StatusCode::FORBIDDEN),
            refusal.said(),
        ),
        Err(e) => refused(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

/// The machine port's routes, and nothing else: no cockpit page, no API, no token. Its own
/// listener, so the cockpit's port and its token stay out of reach of other machines
/// (`docs/designs/jobs-on-another-machine.md`, "Finding and trusting each other").
fn machine_routes() -> Router {
    Router::new().route(skein::machine::pair::PAIR_PATH, post(machine_pair))
}

/// Answer other machines on `$SKEIN_MACHINE_ADDR`, when it is set.
///
/// Off unless asked for. Which address a Mac publishes to other Macs is a host act, the warden's
/// with the person prompted, and its spike is SKEIN-1738; until that lands nothing opens this port
/// by itself. A set address that cannot be bound is said and the cockpit carries on: pairing is
/// refused, nothing else is.
pub(super) fn start_machine_port(home: std::path::PathBuf) {
    let Some(addr) = std::env::var("SKEIN_MACHINE_ADDR")
        .ok()
        .filter(|a| !a.trim().is_empty())
    else {
        skein::machine::pair::not_answering(&home);
        return;
    };
    tokio::spawn(async move {
        let listener = match tokio::net::TcpListener::bind(addr.trim()).await {
            Ok(l) => l,
            Err(e) => {
                skein::machine::pair::not_answering(&home);
                eprintln!(
                    "skein-server: cannot answer other machines on {addr} ($SKEIN_MACHINE_ADDR): \
                     {e}; pairing is refused until it can"
                );
                return;
            }
        };
        match listener.local_addr() {
            Ok(bound) => {
                if let Err(e) = skein::machine::pair::now_answering_at(&home, &bound) {
                    eprintln!("skein-server: the machine port's number was not recorded: {e}");
                }
                println!("skein-server: answering other machines on {bound}");
            }
            Err(e) => eprintln!("skein-server: the machine port has no address: {e}"),
        }
        if let Err(e) = axum::serve(listener, machine_routes()).await {
            eprintln!("skein-server: the machine port stopped: {e}");
        }
    });
}

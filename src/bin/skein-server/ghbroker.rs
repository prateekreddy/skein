//! The GitHub broker's place in the server (SKEIN-2002): started here when the fleet asks for it,
//! and its egress logs served to the cockpit. What it is lives in `skein::ghbroker`.

use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

/// Start the broker when `SKEIN_GH_BROKER=1`, on this runtime, beside the cockpit, on the listener
/// the doorway handed in when it handed one (`doorway::gh_broker_listener`). Otherwise any listen
/// file an earlier server left is removed, so the fleet stops placing placeholders.
///
/// Not a reason to stop the server when it cannot start: the listen file an earlier server wrote
/// stands, so boxes keep their placeholders and their GitHub requests fail, and the `github reach`
/// health line says the broker is not answering.
pub(super) fn start_gh_broker(home: std::path::PathBuf) {
    if !skein::ghbroker::wanted() {
        let _ = std::fs::remove_file(skein::ghbroker::listen_path(&home));
        return;
    }
    let handed = skein::doorway::gh_broker_listener();
    tokio::spawn(async move {
        let config = skein::ghbroker::proxy::Config::for_fleet(home);
        match skein::ghbroker::start(config, handed).await {
            Ok(addr) => eprintln!("skein: the GitHub broker listens on {addr}"),
            Err(e) => eprintln!(
                "skein: the GitHub broker did not start ({e}); boxes' GitHub requests fail until \
                 it does"
            ),
        }
    });
}

#[derive(serde::Deserialize)]
pub(super) struct EgressQuery {
    #[serde(default)]
    limit: Option<usize>,
}

/// `GET /api/boxes/:name/egress`: the box's last connections through the broker, oldest first,
/// as `skein::ghbroker::log::Entry` objects. 200 entries unless `?limit=` asks for fewer or more,
/// up to 5,000.
pub(super) async fn api_box_egress(
    Path(name): Path<String>,
    Query(q): Query<EgressQuery>,
) -> Response {
    let limit = q.limit.unwrap_or(200).min(5000);
    let home = skein::config::skein_home();
    match tokio::task::spawn_blocking(move || skein::ghbroker::egress(&home, &name, limit)).await {
        Ok(Ok(entries)) => Json(entries).into_response(),
        Ok(Err(why)) => (StatusCode::BAD_REQUEST, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

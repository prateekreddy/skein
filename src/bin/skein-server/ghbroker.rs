//! The GitHub broker's place in the server (SKEIN-2002): started here, each box's switch for it,
//! and its egress logs served to the cockpit. What it is lives in `skein::ghbroker`.

use super::answer::*;
use axum::extract::Query;
use axum::http::StatusCode;
use axum::Json;

/// Start the broker, on this runtime, beside the cockpit, on the listener the doorway handed in
/// when it handed one (`doorway::gh_broker_listener`). Always: it is idle while no box's switch is
/// on.
///
/// Not a reason to stop the server when it cannot start: a box with its switch on keeps its
/// placeholders and its GitHub requests fail, and the `github reach` health line says so.
pub(super) fn start_gh_broker(home: std::path::PathBuf) {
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
pub(super) struct SwitchReq {
    on: bool,
}

/// `POST /api/boxes/:name/gh-broker` `{"on": bool}`: the box's "GitHub through the broker" switch,
/// from its next start. Behind the router's `gate`, as every box setting is: a box turning its own
/// off would put its tokens back in it.
pub(super) async fn api_set_box_gh_broker(
    BoxName(name): BoxName,
    Json(r): Json<SwitchReq>,
) -> Result<StatusCode, Refused> {
    skein::ghbroker::set_for(&skein::config::skein_home(), &name, r.on).map_err(failed)?;
    Ok(StatusCode::NO_CONTENT)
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
    BoxName(name): BoxName,
    Query(q): Query<EgressQuery>,
) -> Answer<Vec<skein::ghbroker::log::Entry>> {
    let limit = q.limit.unwrap_or(200).min(5000);
    let home = skein::config::skein_home();
    answered(bad, move || skein::ghbroker::egress(&home, &name, limit)).await
}

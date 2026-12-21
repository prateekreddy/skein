//! The GitHub broker's place in the server (SKEIN-2002): started here, each box's switch for it,
//! and its egress logs served to the cockpit. What it is lives in `skein::ghbroker`.

use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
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
    Path(name): Path<String>,
    Json(r): Json<SwitchReq>,
) -> Response {
    let Some(name) = skein::util::Name::new(&name) else {
        return (
            StatusCode::BAD_REQUEST,
            skein::util::box_name_refusal(&name),
        )
            .into_response();
    };
    match skein::ghbroker::set_for(&skein::config::skein_home(), &name, r.on) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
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

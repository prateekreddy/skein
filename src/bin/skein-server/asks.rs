//! Every box's questions (`skein::asks`, SKEIN-1061). An answer to one goes to
//! `POST /api/queue/:ref` (`reply.rs`).

use axum::Json;

pub(super) async fn api_asks() -> Result<Json<Vec<skein::asks::Ask>>, super::Died> {
    // Blocking: it execs into the sandbox to read the queue.
    super::blocking(skein::asks::fleet_asks).await.map(Json)
}

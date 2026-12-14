//! The machine port's job routes (SKEIN-1743, `skein::jobs::remote`): a paired machine asks which
//! of its files this one lacks, then sends a job and those files. Both are pinned routes: served
//! only to a certificate a peer paired with, and the peer it is is on the request (`pairing.rs`).

use super::*;

fn refused(status: u16, said: String) -> Response {
    (
        StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
        Json(serde_json::json!({ "error": said })),
    )
        .into_response()
}

/// Which of the sending box's files its visiting box here lacks, with this machine's status.
pub(super) async fn machine_jobs_offer(
    axum::Extension(peer): axum::Extension<skein::machine::pair::Peer>,
    Json(ask): Json<skein::remotejob::OfferAsk>,
) -> Response {
    let home = skein::config::skein_home();
    let answered =
        tokio::task::spawn_blocking(move || skein::remotejob::offer(&home, &peer, &ask)).await;
    match answered {
        Ok(Ok(answer)) => Json(answer).into_response(),
        Ok(Err((status, said))) => refused(status, said),
        Err(e) => refused(500, e.to_string()),
    }
}

/// The request's body, as a blocking reader: each chunk handed over as it arrives, so a job's
/// files are unpacked while they are still crossing and never held whole in memory.
struct ChunkReader {
    rx: tokio::sync::mpsc::Receiver<Result<axum::body::Bytes, String>>,
    at: axum::body::Bytes,
}

impl Read for ChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at.is_empty() {
            match self.rx.blocking_recv() {
                Some(Ok(chunk)) => self.at = chunk,
                Some(Err(e)) => return Err(std::io::Error::other(e)),
                None => return Ok(0),
            }
        }
        let n = buf.len().min(self.at.len());
        buf[..n].copy_from_slice(&self.at[..n]);
        let _ = self.at.split_to(n);
        Ok(n)
    }
}

/// A job and its files: unpacked into the sending box's visiting box, and run there in a window of
/// its own.
pub(super) async fn machine_jobs_send(
    axum::Extension(peer): axum::Extension<skein::machine::pair::Peer>,
    body: axum::body::Body,
) -> Response {
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    let feed = tokio::spawn(async move {
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| e.to_string());
            let failed = chunk.is_err();
            if tx.send(chunk).await.is_err() || failed {
                break;
            }
        }
    });
    let home = skein::config::skein_home();
    let started = tokio::task::spawn_blocking(move || {
        let mut reader = ChunkReader {
            rx,
            at: axum::body::Bytes::new(),
        };
        skein::remotejob::receive(&home, &peer, &mut reader)
    })
    .await;
    feed.abort();
    match started {
        Ok(Ok(started)) => Json(started).into_response(),
        Ok(Err((status, said))) => refused(status, said),
        Err(e) => refused(500, e.to_string()),
    }
}

/// A job's output past the offset asked, and its status once it has ended (SKEIN-1744): the head's
/// length, the head, then the bytes (`skein::remotejob::output_reply`).
pub(super) async fn machine_jobs_output(
    axum::Extension(peer): axum::Extension<skein::machine::pair::Peer>,
    Json(ask): Json<skein::remotejob::Follow>,
) -> Response {
    let home = skein::config::skein_home();
    let read =
        tokio::task::spawn_blocking(move || skein::remotejob::output(&home, &peer, &ask)).await;
    match read {
        Ok(Ok((head, bytes))) => (
            [(axum::http::header::CONTENT_TYPE, "application/octet-stream")],
            skein::remotejob::output_reply(&head, &bytes),
        )
            .into_response(),
        Ok(Err((status, said))) => refused(status, said),
        Err(e) => refused(500, e.to_string()),
    }
}

/// Stop a job a paired machine sent here, as this machine's own Stop does (SKEIN-1744).
pub(super) async fn machine_jobs_stop(
    axum::Extension(peer): axum::Extension<skein::machine::pair::Peer>,
    Json(ask): Json<skein::remotejob::Follow>,
) -> Response {
    let home = skein::config::skein_home();
    let stopped =
        tokio::task::spawn_blocking(move || skein::remotejob::stop(&home, &peer, &ask)).await;
    match stopped {
        Ok(Ok(())) => Json(serde_json::json!({ "stopped": true })).into_response(),
        Ok(Err((status, said))) => refused(status, said),
        Err(e) => refused(500, e.to_string()),
    }
}

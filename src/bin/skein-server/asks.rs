//! The questions panel's two routes: every box's questions, and the owner's answer to one
//! (`skein::asks`, SKEIN-1061), and the answer to a permission prompt (`skein::permask`).

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

pub(super) async fn api_asks() -> Json<Vec<skein::asks::Ask>> {
    // Blocking: it execs into the sandbox to read the queue.
    Json(
        tokio::task::spawn_blocking(skein::asks::fleet_asks)
            .await
            .unwrap_or_default(),
    )
}

#[derive(serde::Deserialize)]
pub(super) struct AnswerReq {
    /// **What the page showed**, echoed back — `api_git_grant_decide`'s reason: the file is the
    /// box's and can change between the render and the press.
    #[serde(rename = "box", default)]
    box_name: String,
    #[serde(default)]
    question: String,
    #[serde(default)]
    options: Vec<String>,
    /// The label pressed, or the line typed. Absent with `dismiss`.
    #[serde(default)]
    answer: Option<String>,
    #[serde(default)]
    dismiss: bool,
}

/// Answer or dismiss one question, once.
pub(super) async fn api_ask_answer(Path(id): Path<String>, Json(r): Json<AnswerReq>) -> Response {
    let reply = match (r.dismiss, r.answer) {
        (true, None) => skein::asks::Reply::Dismiss,
        (false, Some(a)) => skein::asks::Reply::Answer(a),
        _ => return (StatusCode::BAD_REQUEST, "an answer or a dismissal").into_response(),
    };
    let rendered = skein::asks::Ask {
        id,
        box_name: r.box_name,
        question: r.question,
        options: r.options,
        ..Default::default()
    };
    match tokio::task::spawn_blocking(move || skein::asks::answer(&rendered, &reply)).await {
        Ok(Ok(done)) => {
            skein::queue::forget_decisions();
            Json(done).into_response()
        }
        Ok(Err(e)) => {
            // Refused is usually answered already, so the cached queue is stale (SKEIN-1769).
            skein::queue::forget_decisions();
            (StatusCode::BAD_REQUEST, e).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(serde::Deserialize)]
pub(super) struct PermissionAnswerReq {
    /// **What the row showed**, echoed back unchanged from its `permission` field: the ask is the
    /// box's file and can change between the render and the press, and the answer is refused
    /// unless these are what it says now.
    #[serde(rename = "box", default)]
    box_name: String,
    #[serde(default)]
    tool: String,
    #[serde(default)]
    input: serde_json::Value,
    #[serde(default)]
    rules: Vec<serde_json::Value>,
    /// `allow`, `always` or `deny`.
    decision: skein::permask::Decision,
}

/// Answer one permission prompt, once (`skein::permask`, SKEIN-1592). The terminal may have
/// answered it first, and then this is refused with the reason.
pub(super) async fn api_permission_answer(
    Path(id): Path<String>,
    Json(r): Json<PermissionAnswerReq>,
) -> Response {
    let rendered = skein::permask::Prompt {
        id,
        box_name: r.box_name,
        tool: r.tool,
        input: r.input,
        rules: r.rules,
        ..Default::default()
    };
    let decision = r.decision;
    match tokio::task::spawn_blocking(move || skein::permask::answer(&rendered, decision)).await {
        Ok(Ok(done)) => {
            skein::queue::forget_decisions();
            Json(done).into_response()
        }
        Ok(Err(e)) => {
            // Refused is usually answered already, so the cached queue is stale (SKEIN-1769).
            skein::queue::forget_decisions();
            (StatusCode::BAD_REQUEST, e).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

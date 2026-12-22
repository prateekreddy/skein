//! Every box's questions (`skein::asks`, SKEIN-1061), and the owner's answer to one and to a
//! permission prompt (`skein::permask`), which `POST /api/queue/:ref` hands here (`reply.rs`).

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
    /// **What the page showed**, echoed back — `decide_write`'s reason: the file is the
    /// box's and can change between the render and the press.
    #[serde(rename = "box", default)]
    box_name: String,
    #[serde(default)]
    question: String,
    #[serde(default)]
    options: Vec<String>,
    /// The option the page marked as the box's recommendation, and the tracker item it named, as
    /// drawn: the answer is posted on the item the owner saw (SKEIN-1375).
    #[serde(default)]
    recommended: String,
    #[serde(default)]
    item: String,
    /// The label pressed, or the line typed. Absent with `dismiss`.
    #[serde(default)]
    answer: Option<String>,
    #[serde(default)]
    dismiss: bool,
}

/// Answer or dismiss one question, once. Reached through `POST /api/queue/:ref` (`reply.rs`),
/// which names the question and its box.
pub(super) async fn answer_question(id: String, r: AnswerReq) -> Response {
    let reply = match (r.dismiss, r.answer) {
        (true, None) => skein::asks::Reply::Dismiss,
        (false, Some(a)) => skein::asks::Reply::Answer(a),
        _ => return (StatusCode::BAD_REQUEST, "an answer or a dismissal").into_response(),
    };
    let (box_name, asked) = (r.box_name.clone(), id.clone());
    let rendered = skein::asks::Ask {
        id,
        box_name: r.box_name,
        question: r.question,
        options: r.options,
        recommended: r.recommended,
        item: r.item,
        ..Default::default()
    };
    match tokio::task::spawn_blocking(move || {
        let done = skein::asks::answer(&rendered, &reply)?;
        let posted = posted_on_item(&done);
        Ok::<_, String>((done, posted))
    })
    .await
    {
        Ok(Ok((done, posted))) => {
            skein::queue::forget_decisions();
            let mut said = serde_json::to_value(&done).unwrap_or_default();
            if let (Some(posted), Some(obj)) = (posted, said.as_object_mut()) {
                obj.insert("posted".into(), posted);
            }
            Json(said).into_response()
        }
        Ok(Err(e)) => {
            // Refused is usually answered already, so the cached queue is stale (SKEIN-1769).
            skein::queue::forget_decisions();
            // The box withdrew or replaced it first (SKEIN-1517): said as fields, so the card says
            // it in the owner's own time (`inboxStale`, cockpit/src/inbox.mjs).
            if let Some(end) = skein::asks::stale(&box_name, &asked) {
                let said = serde_json::json!({"stale": end.state, "box": box_name, "by": end.by,
                    "at": end.at, "error": e});
                return (StatusCode::CONFLICT, Json(said)).into_response();
            }
            (StatusCode::BAD_REQUEST, e).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// An answer to a question that names a tracker item, posted there as a comment, after it was
/// recorded and sent to the box: `{ item, ok, why }` for the page to say, or `None` when there is
/// nothing to post (a dismissal, or no item). A failure here does not undo the answer, which the
/// box already has.
fn posted_on_item(done: &skein::asks::Ask) -> Option<serde_json::Value> {
    if done.state != "answered" {
        return None;
    }
    let item = skein::asks::tracker_item(&done.item)?;
    let outcome =
        skein::tracking::comment_on_item(&done.box_name, item, &skein::asks::item_comment(done));
    if let Err(why) = &outcome {
        eprintln!(
            "skein: the answer to question {} was not posted on {item}: {why}",
            done.id
        );
    }
    Some(serde_json::json!({
        "item": item,
        "ok": outcome.is_ok(),
        "why": outcome.err().unwrap_or_default(),
    }))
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
    /// `allow`, `always` or `deny`; `answer` or `deny` for the agent's own question dialog.
    decision: skein::permask::Decision,
    /// For `answer`: each question's text, and the words chosen for it (SKEIN-1369).
    #[serde(default)]
    answers: std::collections::BTreeMap<String, String>,
    /// For `deny` of a plan: the owner's words sending it back, which the agent is told (SKEIN-2028).
    #[serde(default)]
    said: String,
}

/// Answer one permission prompt, once (`skein::permask`, SKEIN-1592). The terminal may have
/// answered it first, and then this is refused with the reason. Reached through
/// `POST /api/queue/:ref` (`reply.rs`).
pub(super) async fn answer_permission(id: String, r: PermissionAnswerReq) -> Response {
    let rendered = skein::permask::Prompt {
        id,
        box_name: r.box_name,
        tool: r.tool,
        input: r.input,
        rules: r.rules,
        ..Default::default()
    };
    let (decision, answers, said) = (r.decision, r.answers, r.said);
    match tokio::task::spawn_blocking(move || {
        skein::permask::answer_with(&rendered, decision, answers, said)
    })
    .await
    {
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

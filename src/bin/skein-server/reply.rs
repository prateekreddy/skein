//! The one reply path: `POST /api/queue/:ref` answers any row of the queue a person answers
//! (`skein::reply`, SKEIN-1563).
//!
//! The ref says which kind of decision it is, for which box and which request; the body is that
//! kind's answer, with the fields its card showed, and goes to the kind's own judge unchanged. The
//! box and the request's id come from the ref and nowhere else: a body that names another box is
//! refused, so an answer cannot be pointed at a request the ref does not name.

use super::*;

/// The rule-ask answers a ref can carry. The rules route's other actions (add, edit, retract,
/// merge) are the owner's own edits, not answers to anything.
const RULE_ANSWERS: &[&str] = &["accept", "decline"];

/// Answer the row `r` names, with `body` as its kind takes it.
///
/// The answer is held to its kind's floor (`skein::reply::floor`, SKEIN-1565) against the surface
/// the gate read off the credential. A request the gate did not mark is held as chat, the lowest.
pub(super) async fn api_queue_answer(
    Path(r): Path<String>,
    surface: Option<axum::Extension<skein::apiauth::Surface>>,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let surface = surface
        .map(|axum::Extension(s)| s)
        .unwrap_or(skein::apiauth::Surface::Chat);
    let looked = {
        let r = r.clone();
        tokio::task::spawn_blocking(move || skein::reply::find(&r)).await
    };
    let entry = match looked {
        Ok(Ok(Some(entry))) => entry,
        Ok(Ok(None)) => {
            return (
                StatusCode::NOT_FOUND,
                format!(
                    "Nothing in the queue has the ref {}. Read the queue again for the refs it has now.",
                    r.trim()
                ),
            )
                .into_response()
        }
        Ok(Err(why)) => return (StatusCode::INTERNAL_SERVER_ERROR, why).into_response(),
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let mut body = match body {
        serde_json::Value::Object(fields) => fields,
        _ => {
            return (StatusCode::BAD_REQUEST, "An answer is a JSON object.").into_response();
        }
    };
    if surface < skein::reply::floor(&entry.kind, &body) {
        return (
            StatusCode::FORBIDDEN,
            skein::reply::above_chat(&entry.kind, r.trim()),
        )
            .into_response();
    }
    if let Some(named) = body.get("box").and_then(|b| b.as_str()) {
        if named != entry.box_name {
            return (
                StatusCode::BAD_REQUEST,
                format!(
                    "Ref {} is {}'s, and this answer names {named}. Nothing was recorded.",
                    r.trim(),
                    entry.box_name
                ),
            )
                .into_response();
        }
    }
    body.insert("box".into(), entry.box_name.clone().into());
    let row = entry.clone();
    let answered = match entry.kind.as_str() {
        "question" => match parsed(body) {
            Ok(req) => answer_question(entry.id, req).await,
            Err(refused) => *refused,
        },
        "package" => match parsed(body) {
            Ok(req) => decide_package(entry.id, req).await,
            Err(refused) => *refused,
        },
        "git-write" => match parsed(body) {
            Ok(req) => decide_write(entry.id, req).await,
            Err(refused) => *refused,
        },
        "disk" => {
            body.insert("id".into(), entry.id.into());
            match parsed(body) {
                Ok(req) => decide_disk(entry.box_name, req).await,
                Err(refused) => *refused,
            }
        }
        "permission" => match parsed(body) {
            Ok(req) => answer_permission(entry.id, req).await,
            Err(refused) => *refused,
        },
        "rule" => {
            let action = body.get("action").and_then(|a| a.as_str()).unwrap_or("");
            if !RULE_ANSWERS.contains(&action) {
                return (
                    StatusCode::BAD_REQUEST,
                    "A rule ask is answered with accept or decline.",
                )
                    .into_response();
            }
            body.insert("id".into(), entry.id.into());
            match parsed(body) {
                Ok(change) => match skein::util::Name::checked(&entry.box_name) {
                    Ok(name) => api_change_box_rules(BoxName(name), Json(change))
                        .await
                        .into_response(),
                    Err(why) => bad(why).into_response(),
                },
                Err(refused) => *refused,
            }
        }
        other => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!(
                    "Ref {} names a kind skein does not answer: {other}.",
                    r.trim()
                ),
            )
                .into_response()
        }
    };
    if answered.status().is_success() {
        let r = r.clone();
        let _ = tokio::task::spawn_blocking(move || skein::reply::mark_answered(&r)).await;
        return answered;
    }
    // **Two answers cannot both count** (SKEIN-1564): each kind commits its answer once, so a
    // refused answer to a row that has one now came second, whatever the judge's own refusal
    // said. It is told so as a conflict, with what the first said, so whoever sent it learns what
    // the box was told rather than that something failed.
    let first = tokio::task::spawn_blocking(move || first_answer(&row)).await;
    match first {
        Ok(Some(said)) => (StatusCode::CONFLICT, said).into_response(),
        _ => answered,
    }
}

/// What a second answer to the row `e` names is told: what the first said, and when, from that
/// kind's record of it (`mailbox::answered_first`). `None` while it has no answer.
fn first_answer(e: &skein::reply::Entry) -> Option<String> {
    let (b, id) = (e.box_name.as_str(), e.id.as_str());
    match e.kind.as_str() {
        "question" => skein::asks::first_answer(b, id),
        "package" => skein::substrate::first_answer(b, id),
        "git-write" => skein::gitgate::first_answer(b, id),
        "disk" => skein::diskask::first_answer(b, id),
        "permission" => skein::permask::first_answer(b, id),
        "rule" => skein::box_rules::first_answer(b, id),
        _ => None,
    }
}

/// The body as the kind's own request, or the refusal that says why it is not one.
fn parsed<T: serde::de::DeserializeOwned>(
    body: serde_json::Map<String, serde_json::Value>,
) -> Result<T, Box<Response>> {
    serde_json::from_value(serde_json::Value::Object(body)).map_err(|e| {
        let said = format!("This answer is not one its kind takes: {e}.");
        Box::new((StatusCode::BAD_REQUEST, said).into_response())
    })
}

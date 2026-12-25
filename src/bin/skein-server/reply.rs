//! The one reply path: `POST /api/queue/:ref` answers any row of the queue a person answers
//! (`skein::reply`, SKEIN-1563).
//!
//! The ref says which kind of decision it is, for which box and which request; the body is that
//! kind's answer, with the fields its card showed, and goes to the kind's own judge unchanged
//! (`request::Owner::answer`). The box and the request's id come from the ref and nowhere else: a
//! body that names another box is refused, so an answer cannot be pointed at a request the ref does
//! not name.

use super::*;
use skein::request::Unanswered;

/// Answer the row `r` names, with `body` as its kind takes it.
///
/// The answer is held to its kind's floor (`skein::request::floor`, SKEIN-1565) against the surface
/// the gate read off the credential. A request the gate did not mark is held as chat, the lowest.
pub(super) async fn api_queue_answer(
    Path(r): Path<String>,
    surface: Option<axum::Extension<skein::apiauth::Surface>>,
    Json(body): Json<serde_json::Value>,
) -> Answer<serde_json::Value> {
    let surface = surface
        .map(|axum::Extension(s)| s)
        .unwrap_or(skein::apiauth::Surface::Chat);
    let find = r.clone();
    let entry = blocking(move || skein::reply::find(&find))
        .await?
        .map_err(failed)?
        .ok_or_else(|| {
            missing(format!(
                "Nothing in the queue has the ref {}. Read the queue again for the refs it has now.",
                r.trim()
            ))
        })?;
    let serde_json::Value::Object(body) = body else {
        return Err(bad("An answer is a JSON object."));
    };
    let kind = skein::request::owner(&entry.kind);
    if surface < skein::request::floor(kind, &body) {
        let why = skein::request::above_chat(kind, r.trim());
        return Err(Refused::new(StatusCode::FORBIDDEN, why));
    }
    if let Some(named) = body.get("box").and_then(|b| b.as_str()) {
        if named != entry.box_name {
            return Err(bad(format!(
                "Ref {} is {}'s, and this answer names {named}. Nothing was recorded.",
                r.trim(),
                entry.box_name
            )));
        }
    }
    let Some(kind) = kind else {
        return Err(failed(format!(
            "Ref {} names a kind skein does not answer: {}.",
            r.trim(),
            entry.kind
        )));
    };
    let row = entry.clone();
    // Blocking: a judge reads and writes the request's records, and can ask GitHub or a tracker.
    let answered = blocking(move || {
        let answered = (kind.answer)(&row.box_name, &row.id, body);
        // Refused is usually answered already, so the cached queue is stale then too (SKEIN-1769).
        skein::queue::forget_decisions();
        answered
    })
    .await;
    let refused = match answered {
        Ok(Ok(done)) => {
            // Detached deliberately: nothing here reads the result, because the record is where the
            // result goes and that is what the cockpit is already watching.
            if let Some(then) = done.then {
                tokio::task::spawn_blocking(then);
            }
            let _ = blocking(move || skein::reply::mark_answered(&r)).await;
            return Ok(Json(done.said));
        }
        Ok(Err(Unanswered::NotAnAnswer(why))) => return Err(bad(why)),
        Ok(Err(Unanswered::Refused(why))) => bad(why),
        Ok(Err(Unanswered::Conflict(why))) => conflict(why),
        Ok(Err(Unanswered::Stale(end))) => (end.as_object().into_iter().flatten())
            .fold(conflict(""), |refused, (key, fact)| {
                refused.with(key, fact.clone())
            }),
        Err(died) => died,
    };
    // **Two answers cannot both count** (SKEIN-1564): each kind commits its answer once, so a
    // refused answer to a row that has one now came second, whatever the judge's own refusal
    // said. It is told so as a conflict, with what the first said, so whoever sent it learns what
    // the box was told rather than that something failed.
    Err(
        match blocking(move || (kind.first_answer)(&entry.box_name, &entry.id)).await {
            Ok(Some(said)) => conflict(said),
            _ => refused,
        },
    )
}

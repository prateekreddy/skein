//! What an answer to each kind of request does, given the box and the id its ref names
//! (`POST /api/queue/:ref`, `crate::reply`) and the body it was sent with.
//!
//! **The body is what the card showed, echoed back with what was chosen**, and the kind's own judge
//! decides on it rather than on a second read: a box can change what it asks between the render and
//! the press, and what is approved must be what was seen. The box and the id are the ref's, whatever
//! the body says of either.

use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;

pub type Body = serde_json::Map<String, Value>;

/// An answer its kind's judge recorded.
pub struct Answered {
    /// What whoever answered is told.
    pub said: Value,
    /// What the answer sets off, run once it was said: it can take minutes, and its result is in
    /// the request's own record.
    pub then: Option<Box<dyn FnOnce() + Send>>,
}

/// An answer that was not recorded.
#[derive(Debug, PartialEq)]
pub enum Unanswered {
    /// The body is no answer this kind has, whatever became of the request.
    NotAnAnswer(String),
    Refused(String),
    /// Something else came first.
    Conflict(String),
    /// The box withdrew or replaced the request first, as fields for the card to say in the owner's
    /// own time (`inboxStale`, cockpit/src/inbox.mjs).
    Stale(Value),
}

fn parsed<T: DeserializeOwned>(body: Body) -> Result<T, Unanswered> {
    serde_json::from_value(Value::Object(body))
        .map_err(|e| Unanswered::Refused(format!("This answer is not one its kind takes: {e}.")))
}

fn answered(done: impl serde::Serialize) -> Answered {
    Answered {
        said: serde_json::to_value(done).unwrap_or_default(),
        then: None,
    }
}

/// Answer or dismiss a question.
pub(super) fn question(box_name: &str, id: &str, body: Body) -> Result<Answered, Unanswered> {
    use crate::asks::{Ask, Reply};
    #[derive(Deserialize)]
    struct Sent {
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
    let sent: Sent = parsed(body)?;
    let reply = match (sent.dismiss, sent.answer) {
        (true, None) => Reply::Dismiss,
        (false, Some(a)) => Reply::Answer(a),
        _ => return Err(Unanswered::Refused("an answer or a dismissal".into())),
    };
    let rendered = Ask {
        id: id.into(),
        box_name: box_name.into(),
        question: sent.question,
        options: sent.options,
        recommended: sent.recommended,
        item: sent.item,
        ..Default::default()
    };
    match crate::asks::answer(&rendered, &reply) {
        Ok(done) => {
            let posted = posted_on_item(&done);
            let mut answered = answered(&done);
            if let (Some(posted), Some(said)) = (posted, answered.said.as_object_mut()) {
                said.insert("posted".into(), posted);
            }
            Ok(answered)
        }
        // The box withdrew or replaced it first (SKEIN-1517).
        Err(e) => Err(match crate::asks::stale(box_name, id) {
            Some(end) => Unanswered::Stale(serde_json::json!({"stale": end.state, "box": box_name,
                "by": end.by, "at": end.at, "error": e})),
            None => Unanswered::Refused(e),
        }),
    }
}

/// An answer to a question that names a tracker item, posted there as a comment, after it was
/// recorded and sent to the box: `{ item, ok, why }` for the page to say, or `None` when there is
/// nothing to post (a dismissal, or no item). A failure here does not undo the answer, which the
/// box already has.
fn posted_on_item(done: &crate::asks::Ask) -> Option<Value> {
    if done.state != "answered" {
        return None;
    }
    let item = crate::asks::tracker_item(&done.item)?;
    let outcome =
        crate::tracking::comment_on_item(&done.box_name, item, &crate::asks::item_comment(done));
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

/// Approve or deny one card: the request it was drawn from, and every other box's request for the
/// same packages that still waits (`substrate::merged_cards`).
///
/// The install is not awaited: apt on a cold index is minutes, and a button that hangs for minutes is
/// one its owner clicks again. The request's own state is the progress, `approved` while it runs and
/// then `installed` or `failed`.
pub(super) fn package(box_name: &str, id: &str, body: Body) -> Result<Answered, Unanswered> {
    fn yes() -> bool {
        true
    }
    #[derive(Deserialize)]
    struct Sent {
        approve: bool,
        /// Whether an approval is also recorded, so a rebuilt sandbox reinstalls it unprompted.
        #[serde(default = "yes")]
        remember: bool,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        packages: Vec<String>,
    }
    let sent: Sent = parsed(body)?;
    let rendered = crate::substrate::Request {
        id: id.into(),
        box_name: box_name.into(),
        kind: sent.kind,
        packages: sent.packages,
        state: "pending".into(),
        ..Default::default()
    };
    let decided = crate::substrate::fleet_decide(&rendered, sent.approve, sent.remember)
        .map_err(Unanswered::Refused)?;
    // By box as well as id: an id is chosen by the box that filed it, so another box can file the
    // same one, and only the pair names this decision (ISO-7). One after the other, for every box the
    // card named: two package installs at once would wait on each other's lock, and the second is
    // quick once the first has run.
    let asked: Vec<(String, String)> = decided
        .iter()
        .map(|r| (r.box_name.clone(), r.id.clone()))
        .collect();
    Ok(Answered {
        then: sent.approve.then(|| -> Box<dyn FnOnce() + Send> {
            Box::new(move || {
                for (asker, id) in asked {
                    let _ = crate::substrate::fleet_install(&asker, &id);
                }
            })
        }),
        ..answered(decided.into_iter().next())
    })
}

/// The longest access to another repo is given for, short of no expiry: 365 days, which the page's
/// field of days takes as well (`INBOX_MAX_DAYS`, cockpit/src/inbox.mjs).
const MAX_GRANT_HOURS: i64 = 365 * 24;

/// Approve or deny one write request, in full or for reading only. The token that makes a grant usable is minted once the answer
/// was said, because it is two round trips to GitHub; the box picks it up the moment it lands.
pub(super) fn write(box_name: &str, id: &str, body: Body) -> Result<Answered, Unanswered> {
    use crate::gitgate;
    #[derive(Deserialize)]
    struct Sent {
        approve: bool,
        /// How long the grant lasts. Absent ⇒ the 24-hour default; `0` ⇒ never expires.
        ///
        /// Unlike a package approval, which is permanent by design, write access to someone else's
        /// repository is usually wanted for one change — so the default expires and "keep it" is the
        /// deliberate choice rather than the accidental one.
        #[serde(default)]
        hours: Option<i64>,
        #[serde(default)]
        repo: String,
        /// With `approve`: `true` grants it for reading only, `false` to push as well. Absent ⇒ what
        /// the box asked for, so a request for reading is not granted in full by leaving this out.
        #[serde(default)]
        reads_only: Option<bool>,
        /// With `approve`: grant it for every box of this box's repository that asks for the same
        /// one, as well as this box, with no expiry (`gitgate::decide_for_pair`). `hours` is not
        /// read.
        #[serde(default)]
        pair: bool,
    }
    let sent: Sent = parsed(body)?;
    let hours = match sent.hours {
        None => Some(gitgate::DEFAULT_GRANT_HOURS),
        Some(0) => None,
        Some(h) if (1..=MAX_GRANT_HOURS).contains(&h) => Some(h),
        Some(h) => {
            return Err(Unanswered::Refused(format!(
                "access cannot be given for {h} hours: give it for 1 hour to 365 days, or with no expiry"
            )))
        }
    };
    let rendered = gitgate::Request {
        id: id.into(),
        box_name: box_name.into(),
        repo: sent.repo,
        state: "pending".into(),
        ..Default::default()
    };
    let done = match sent.approve && sent.pair {
        true => gitgate::fleet_decide_for_pair(&rendered),
        false => gitgate::fleet_decide(&rendered, sent.approve, hours, sent.reads_only),
    }
    .map_err(Unanswered::Refused)?;
    let granted = done.box_name.clone();
    Ok(Answered {
        then: sent.approve.then(|| -> Box<dyn FnOnce() + Send> {
            Box::new(move || {
                gitgate::refresh_tokens(&granted);
            })
        }),
        ..answered(done)
    })
}

/// Approve or deny a disk ask. Approve is the box's own disk setting (`fleet::set_box_disk_limit`),
/// so it is live at once.
pub(super) fn disk(box_name: &str, id: &str, body: Body) -> Result<Answered, Unanswered> {
    #[derive(Deserialize)]
    struct Sent {
        #[serde(default)]
        mb: u64,
        #[serde(default)]
        approve: bool,
    }
    let sent: Sent = parsed(body)?;
    let rendered = crate::diskask::Ask {
        id: id.into(),
        box_name: box_name.into(),
        mb: sent.mb,
        ..Default::default()
    };
    crate::diskask::decide(&rendered, sent.approve)
        .map(answered)
        .map_err(Unanswered::Refused)
}

/// Answer one permission prompt (SKEIN-1592). The terminal may have answered it first, and then this
/// is refused with the reason.
pub(super) fn permission(box_name: &str, id: &str, body: Body) -> Result<Answered, Unanswered> {
    #[derive(Deserialize)]
    struct Sent {
        #[serde(default)]
        tool: String,
        #[serde(default)]
        input: Value,
        #[serde(default)]
        rules: Vec<Value>,
        /// `allow`, `always` or `deny`; `answer` or `deny` for the agent's own question dialog.
        decision: crate::permask::Decision,
        /// For `answer`: each question's text, and the words chosen for it (SKEIN-1369).
        #[serde(default)]
        answers: std::collections::BTreeMap<String, String>,
        /// For `deny` of a plan: the owner's words sending it back, which the agent is told
        /// (SKEIN-2028).
        #[serde(default)]
        said: String,
    }
    let sent: Sent = parsed(body)?;
    let rendered = crate::permask::Prompt {
        id: id.into(),
        box_name: box_name.into(),
        tool: sent.tool,
        input: sent.input,
        rules: sent.rules,
        ..Default::default()
    };
    crate::permask::answer_with(&rendered, sent.decision, sent.answers, sent.said)
        .map(answered)
        .map_err(Unanswered::Refused)
}

/// Accept or decline a rule ask. The other changes to a box's rules (add, edit, retract, merge) are
/// the owner's own edits, not answers to anything.
pub(super) fn rule(box_name: &str, id: &str, mut body: Body) -> Result<Answered, Unanswered> {
    let action = body.get("action").and_then(Value::as_str);
    if !matches!(action, Some("accept" | "decline")) {
        return Err(Unanswered::NotAnAnswer(
            "A rule ask is answered with accept or decline.".into(),
        ));
    }
    body.insert("id".into(), id.into());
    let change: crate::box_rules::Change = parsed(body)?;
    let name = crate::util::Name::new(box_name)
        .ok_or_else(|| Unanswered::Refused(crate::util::box_name_refusal(box_name)))?;
    crate::box_rules::change_box_rules(&name, &change)
        .map(answered)
        .map_err(Unanswered::Conflict)
}

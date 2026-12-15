//! **Each box's outbox: what a box asks of skein, one envelope per request** (SKEIN-1517, slice 3 of
//! `docs/designs/one-outbox.md`).
//!
//! A box files a request as one file, `<id>.json`, in `<fleet root>/.skein/outbox/<box>/`. The
//! launcher makes that directory at fleet scope, covers every outbox in the box with a read-only
//! tmpfs and binds this one back writable (`src/box-session.sh`, §2.3 of the design), so **the
//! directory is who asked**, and no box sees or writes another's. Questions are the first kind to
//! come this way; the others keep their drop-boxes until their slice moves them.
//!
//! skein reads each envelope **once**, by [`crate::boxfile`]'s rules, and copies the bytes it read
//! into its own record on the host, [`copies_dir`]. The copy is what the cockpit draws and what an
//! answer acts on (architecture §8.4: the approving side keeps the bytes it rendered). After the
//! copy, rewriting or deleting the box's file changes nothing. The verdict is taken at the copy too:
//! an envelope skein cannot read, or will not take, is `refused` with a reason, kept beside the
//! copy as `<id>.refused`, and every other copy is `received` until its kind's decision answers it.
//! [`recorded_answers`] turns both into answers, so `crate::inbox`'s pass keeps them in the box's
//! inbox as it keeps every other answer.
//!
//! Until every box has started since the outbox existed, a running box files its questions into
//! its old drop-box, `asks/requests/<box>/`, because its mounts are the ones it started with. Each
//! pass moves those into the box's outbox as envelopes ([`carry_old_questions`]), so they reach the
//! owner by the one path.

use crate::util::Name;
use std::path::{Path, PathBuf};

/// The version of the envelope a box writes.
pub const SCHEMA: u64 = 1;

/// Every kind an envelope may name (the design's §2.2). Only [`MOVED`] are read so far; the rest are
/// refused with a reason that says so, and the others' slices add them.
pub const KINDS: &[&str] = &[
    "question",
    "permission",
    "rule",
    "package",
    "write",
    "disk",
    "restart",
    "measure",
    "withdraw",
];

/// The kinds skein reads from the outbox today.
pub const MOVED: &[&str] = &["question"];

/// How often the outboxes are read: the job queue's tick, so a new request is `received` within it.
pub const COPY_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// Every box's outbox, under the fleet root: the parent the launcher covers.
pub fn outbox_dir() -> String {
    format!("{}/.skein/outbox", crate::fleet::fleet_root())
}

/// One box's outbox, the one directory the launcher binds writable into that box.
pub fn box_outbox_dir(box_name: &str) -> String {
    format!("{}/{box_name}", outbox_dir())
}

/// Where skein keeps its copy of every envelope one box has filed: on the **host**, under skein's
/// home, which no box can reach.
pub fn copies_dir(box_name: &str) -> PathBuf {
    crate::config::skein_home().join("outbox").join(box_name)
}

/// The lock one box's copying is done under, beside the inbox locks and for their reason: where no
/// box can reach it.
fn copy_lock(box_name: &Name) -> PathBuf {
    crate::config::skein_home()
        .join("locks")
        .join("outbox")
        .join(format!("{}.lock", box_name.as_str()))
}

/// One envelope, as far as skein reads it before its kind does.
#[derive(Debug, Clone, PartialEq)]
pub struct Envelope {
    pub id: String,
    pub kind: String,
    /// The box's own clock, shown to people and trusted for nothing.
    pub at: String,
    pub body: serde_json::Value,
}

/// Read the envelope in the file `<stem>.json`, or say why it is not one.
///
/// The reason goes back to the box in its inbox, so it says what to change.
pub fn read_envelope(stem: &str, text: &str) -> Result<Envelope, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|_| "it is not one JSON object".to_string())?;
    let o = value
        .as_object()
        .ok_or_else(|| "it is not one JSON object".to_string())?;
    if o.get("schema").and_then(serde_json::Value::as_u64) != Some(SCHEMA) {
        return Err(format!("its schema is not {SCHEMA}"));
    }
    let id = o
        .get("id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if id != stem {
        return Err(format!("its id is not its file's name, {stem}"));
    }
    let kind = o
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if !KINDS.contains(&kind) {
        return Err(match kind.len() {
            0 => "it names no kind".to_string(),
            1..=40 => format!("{kind:?} is not a kind of request"),
            _ => "its kind is not a kind of request".to_string(),
        });
    }
    let at = match o.get("at") {
        None => "",
        Some(serde_json::Value::String(at)) => at.as_str(),
        Some(_) => return Err("its at is not text".into()),
    };
    if let Some(old) = o.get("supersedes") {
        if !old.as_str().is_some_and(crate::asks::id_is_nameable) {
            return Err("its supersedes is not a request id".into());
        }
    }
    Ok(Envelope {
        id: id.to_string(),
        kind: kind.to_string(),
        at: at.to_string(),
        body: o.get("body").cloned().unwrap_or_default(),
    })
}

/// The question an envelope asks, or why skein will not show it.
pub fn question_of(box_name: &str, env: &Envelope) -> Result<crate::asks::Ask, String> {
    if !MOVED.contains(&env.kind.as_str()) {
        return Err(format!(
            "skein does not read a {} from the outbox yet; ask for it with its own tool",
            env.kind
        ));
    }
    #[derive(serde::Deserialize)]
    struct Body {
        question: String,
        #[serde(default)]
        options: Vec<String>,
        #[serde(default)]
        recommended: String,
        #[serde(default)]
        item: String,
    }
    let body: Body = serde_json::from_value(env.body.clone())
        .map_err(|e| format!("its body is not a question ({e})"))?;
    let ask = crate::asks::Ask {
        id: env.id.clone(),
        box_name: box_name.to_string(),
        question: body.question,
        options: body.options,
        recommended: body.recommended,
        item: body.item,
        asked: env.at.clone(),
        ..Default::default()
    };
    if let Some(why) = ask.problem() {
        return Err(why);
    }
    if !ask.recommended.is_empty() && !ask.options.contains(&ask.recommended) {
        return Err("its recommended answer is not one of its options".into());
    }
    if !ask.item.is_empty() && crate::asks::tracker_item(&ask.item).is_none() {
        return Err("its item is not a tracker item's id, such as SKEIN-12".into());
    }
    Ok(ask)
}

/// Why skein refused an envelope, kept beside its copy as `<id>.refused`. `queue` is the queue the
/// answer is told in: the envelope's kind when skein read that far, else `envelope`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Refusal {
    queue: String,
    why: String,
}

/// One of skein's copies: the bytes it read, and its refusal if it refused them.
struct Copy {
    id: String,
    text: Option<String>,
    refused: Option<Refusal>,
    /// When skein made the copy, which is when the box's request was received.
    at: Option<std::time::SystemTime>,
}

/// Every copy skein holds for one box, by id.
fn copies(box_name: &str) -> Vec<Copy> {
    let dir = copies_dir(box_name);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|n| {
            n.strip_suffix(".json")
                .or_else(|| n.strip_suffix(".refused"))
                .map(str::to_string)
        })
        .filter(|id| crate::asks::id_is_nameable(id))
        .collect();
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .map(|id| {
            let json = dir.join(format!("{id}.json"));
            let refused = dir.join(format!("{id}.refused"));
            Copy {
                text: std::fs::read_to_string(&json).ok(),
                refused: std::fs::read(&refused)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok()),
                at: std::fs::metadata(&refused)
                    .or_else(|_| std::fs::metadata(&json))
                    .and_then(|m| m.modified())
                    .ok(),
                id,
            }
        })
        .collect()
}

/// The question in one copy, when skein took it.
fn copied_question(box_name: &str, c: &Copy) -> Option<crate::asks::Ask> {
    if c.refused.is_some() {
        return None;
    }
    let env = read_envelope(&c.id, c.text.as_deref()?).ok()?;
    question_of(box_name, &env).ok()
}

/// Whether the owner has answered or dismissed question `id` of this box.
fn decided(box_name: &str, id: &str) -> bool {
    crate::asks::decision_path(box_name, id).is_some_and(|p| p.exists())
}

/// Every question skein has received from every box, from its copies and never from a box's file.
pub fn questions() -> Vec<crate::asks::Ask> {
    let root = crate::config::skein_home().join("outbox");
    let mut out = Vec::new();
    for name in box_dirs(&root) {
        out.extend(
            copies(name.as_str())
                .iter()
                .filter_map(|c| copied_question(name.as_str(), c)),
        );
    }
    out
}

/// One question as skein copied it, when skein received it.
pub fn question(box_name: &str, id: &str) -> Option<crate::asks::Ask> {
    if !crate::util::valid_name(box_name) || !crate::asks::id_is_nameable(id) {
        return None;
    }
    copies(box_name)
        .iter()
        .find(|c| c.id == id)
        .and_then(|c| copied_question(box_name, c))
}

/// The directories directly in `root` that are boxes' names, by their own entries (a link is not
/// followed).
fn box_dirs(root: &Path) -> Vec<Name> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out: Vec<Name> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().to_str().and_then(Name::new))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// **Copy what is new in one box's outbox**, first moving any question it filed the old way.
/// Returns how many envelopes were copied, taken or refused.
pub fn copy_box(box_name: &Name) -> Result<usize, String> {
    crate::util::with_lock(&copy_lock(box_name), || {
        carry_old_questions(box_name);
        copy_locked(box_name)
    })
}

/// [`copy_box`], with the box's copy lock held.
fn copy_locked(box_name: &Name) -> Result<usize, String> {
    let name = box_name.as_str();
    let (read, unread) = crate::boxfile::drop_box_dir(
        Path::new(&box_outbox_dir(name)),
        crate::boxfile::DROP_BOX_CAP,
    );
    let dir = copies_dir(name);
    let held = |id: &str| {
        dir.join(format!("{id}.json")).exists() || dir.join(format!("{id}.refused")).exists()
    };
    let stem = |file: &str| file.strip_suffix(".json").unwrap_or(file).to_string();
    let mut fresh: Vec<(String, Option<String>)> = read
        .into_iter()
        .map(|(file, text)| (stem(&file), Some(text)))
        .chain(unread.into_iter().map(|file| (stem(&file), None)))
        // An id that cannot name an answer cannot be told anything, so it is not read.
        .filter(|(id, _)| crate::asks::id_is_nameable(id) && !held(id))
        .collect();
    if fresh.is_empty() {
        return Ok(0);
    }
    // Oldest first by the box's own clock, so the cap takes the questions it asked first.
    let at = |text: &Option<String>| {
        text.as_deref()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
            .and_then(|v| v["at"].as_str().map(str::to_string))
            .unwrap_or_default()
    };
    fresh.sort_by_cached_key(|(id, text)| (at(text), id.clone()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let mut waiting = copies(name)
        .iter()
        .filter_map(|c| copied_question(name, c))
        .filter(|a| !decided(name, &a.id))
        .count();
    let mut copied = 0;
    for (id, text) in fresh {
        let verdict = match &text {
            None => Err(Refusal {
                queue: "envelope".into(),
                why: format!(
                    "skein could not read it: an envelope is a regular file of at most {} KB",
                    crate::boxfile::DROP_BOX_CAP >> 10
                ),
            }),
            Some(text) => match read_envelope(&id, text) {
                Err(why) => Err(Refusal {
                    queue: "envelope".into(),
                    why,
                }),
                Ok(env) => match question_of(name, &env) {
                    Err(why) => Err(Refusal {
                        queue: match MOVED.contains(&env.kind.as_str()) {
                            true => env.kind.clone(),
                            false => "envelope".into(),
                        },
                        why,
                    }),
                    Ok(_) if decided(name, &id) => Ok(()),
                    Ok(_) if waiting >= crate::asks::CAP => Err(Refusal {
                        queue: "question".into(),
                        why: format!(
                            "you already have {} questions waiting; ask again once one is \
                             answered or dismissed",
                            crate::asks::CAP
                        ),
                    }),
                    Ok(_) => {
                        waiting += 1;
                        Ok(())
                    }
                },
            },
        };
        // The refusal first: a copy with no refusal beside it reads as received, so a stop between
        // the two writes must leave the refusal, never the copy alone.
        if let Err(refusal) = &verdict {
            let bytes = serde_json::to_vec(refusal).map_err(|e| e.to_string())?;
            crate::util::write_atomic(&dir.join(format!("{id}.refused")), &dir, &bytes)?;
        }
        if let Some(text) = &text {
            crate::util::write_atomic(&dir.join(format!("{id}.json")), &dir, text.as_bytes())?;
        }
        copied += 1;
    }
    Ok(copied)
}

/// **The one-time move of a box's questions from its old drop-box into its outbox** (SKEIN-1517).
///
/// A box that was running when the outbox arrived has the mounts it started with, so it can still
/// write only `asks/requests/<box>/`, and its tool writes there when its outbox is not writable.
/// Each question found there is written into the box's outbox as the envelope the tool would now
/// write, and the old file is removed, so the copy step reads it like any other. Answered ones
/// move too: the owner's answer is kept on the host by id and still answers it. The `permission/`
/// and `rule/` directories beside them are not this slice's and stay.
fn carry_old_questions(box_name: &Name) {
    let name = box_name.as_str();
    let old = PathBuf::from(crate::asks::box_requests_dir(name));
    let (read, _) = crate::boxfile::drop_box_dir(&old, crate::boxfile::DROP_BOX_CAP);
    if read.is_empty() {
        return;
    }
    let outbox = PathBuf::from(box_outbox_dir(name));
    let _ = std::fs::create_dir_all(&outbox);
    // Only into a directory that is one: a link here would have skein write where it points.
    if !std::fs::symlink_metadata(&outbox).is_ok_and(|m| m.is_dir()) {
        return;
    }
    for (file, text) in read {
        let stem = file.strip_suffix(".json").unwrap_or(&file).to_string();
        if let Some((id, bytes)) = envelope_of_old(&stem, &text) {
            let into = outbox.join(format!("{id}.json"));
            if std::fs::symlink_metadata(&into).is_err() {
                if let Err(e) = crate::util::write_atomic(&into, &outbox, &bytes) {
                    eprintln!("skein: question {id} of {name} stays in its old queue: {e}");
                    continue;
                }
            }
        }
        let _ = std::fs::remove_file(old.join(&file));
    }
}

/// The envelope a question in the old drop-box's shape is, with the id it goes by: its own `id`
/// field, which is the id the old reader and the owner's answer used, or the file's name.
fn envelope_of_old(stem: &str, text: &str) -> Option<(String, Vec<u8>)> {
    let old: serde_json::Map<String, serde_json::Value> = serde_json::from_str(text).ok()?;
    let id = old
        .get("id")
        .and_then(serde_json::Value::as_str)
        .filter(|id| crate::asks::id_is_nameable(id))
        .unwrap_or(stem)
        .to_string();
    if !crate::asks::id_is_nameable(&id) {
        return None;
    }
    let field = |k: &str| old.get(k).cloned().unwrap_or_default();
    let mut body = serde_json::Map::new();
    for k in ["question", "options", "recommended", "item"] {
        if old.contains_key(k) {
            body.insert(k.into(), field(k));
        }
    }
    let envelope = serde_json::json!({
        "schema": SCHEMA,
        "id": id,
        "kind": "question",
        "at": old.get("asked").and_then(serde_json::Value::as_str).unwrap_or(""),
        "body": body,
    });
    Some((id, serde_json::to_vec(&envelope).ok()?))
}

/// Every box with an outbox, or a question still in its old drop-box, copied once. Each with how
/// many envelopes were new, or why it could not be read.
pub fn copy_every_box() -> Vec<(Name, Result<usize, String>)> {
    let mut boxes = box_dirs(Path::new(&outbox_dir()));
    boxes.extend(box_dirs(&PathBuf::from(crate::asks::box_requests_dir(""))));
    boxes.sort();
    boxes.dedup();
    boxes
        .into_iter()
        .map(|name| {
            let copied = copy_box(&name);
            (name, copied)
        })
        .collect()
}

/// The answer this box's inbox should hold for each envelope skein copied and no decision has
/// answered yet: `received`, or `refused` with the reason. `crate::inbox` keeps the inbox equal to
/// these and to every kind's decisions, and an answered question is `asks`'s to tell.
pub fn recorded_answers(box_name: &Name) -> Vec<(crate::mailbox::Answers, String)> {
    let name = box_name.as_str();
    copies(name)
        .into_iter()
        .filter_map(|c| {
            let at =
                c.at.map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339())
                    .unwrap_or_default();
            let fields = match &c.refused {
                Some(r) => crate::mailbox::Answers {
                    why: Some(crate::mailbox::one_line_cut(&r.why)),
                    ..crate::mailbox::answers_to(&r.queue, &c.id, "refused")
                },
                None => {
                    let ask = copied_question(name, &c)?;
                    if decided(name, &ask.id) {
                        return None;
                    }
                    crate::mailbox::Answers {
                        question: Some(crate::mailbox::one_line_cut(&ask.question)),
                        ..crate::mailbox::answers_to("question", &c.id, "received")
                    }
                }
            };
            Some((fields, crate::mailbox::stamp_of(&at)))
        })
        .collect()
}

/// One pass: copy every box's new envelopes, and tell each box that had any at once, rather than
/// at the inbox's own next pass. Returns what could not be done.
pub fn pass() -> Vec<String> {
    let mut failed = Vec::new();
    for (name, copied) in copy_every_box() {
        match copied {
            Ok(0) => {}
            Ok(_) => failed.extend(crate::inbox::keep(&name).1),
            Err(e) => failed.push(format!("{name}: {e}")),
        }
    }
    failed
}

/// The loop skein-server runs. Never returns.
pub async fn watch_outboxes() {
    let mut tick = tokio::time::interval(COPY_EVERY);
    loop {
        tick.tick().await;
        match tokio::task::spawn_blocking(pass).await {
            Ok(failed) if !failed.is_empty() => {
                eprintln!(
                    "skein: the boxes' outboxes were not all read: {}",
                    failed.join("; ")
                )
            }
            Err(e) => eprintln!("skein: the boxes' outboxes were not read: {e}"),
            Ok(_) => {}
        }
    }
}

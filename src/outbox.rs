//! **Each box's outbox: what a box asks of skein, one envelope per request** (SKEIN-1517, slice 3 of
//! `docs/designs/one-outbox.md`).
//!
//! A box files a request as one file, `<id>.json`, in `<fleet root>/.skein/outbox/<box>/`. The
//! launcher makes that directory at fleet scope, covers every outbox in the box with a read-only
//! tmpfs and binds this one back writable (`src/box-session.sh`, §2.3 of the design), so **the
//! directory is who asked**, and no box sees or writes another's.
//!
//! skein reads each envelope **once**, by `boxfile`'s rules, and copies the bytes it read into its
//! own record on the host, [`copies_dir`]. The copy is what the cockpit draws and what an answer
//! acts on (architecture §8.4: the approving side keeps the bytes it rendered). After the copy,
//! rewriting or deleting the box's file changes nothing. The verdict is taken at the copy too: an
//! envelope skein cannot read, or that its kind's reader will not take, is refused with a reason,
//! kept beside the copy as `<id>.refused`. Every other copy is its kind's to answer.
//!
//! This module knows envelopes and nothing of any kind: what a question must hold, and what it is
//! answered, is `asks`'s ([`copy_box`] takes the judge), which keeps this one out of the modules
//! that kinds depend on.

use crate::util::Name;
use std::path::{Path, PathBuf};

/// The version of the envelope a box writes.
pub const SCHEMA: u64 = 1;

/// Every kind an envelope may name (the design's §2.2). Which of them skein reads from the outbox
/// yet is the judge's to say ([`copy_box`]).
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

/// How often the outboxes are read: the job queue's tick, so a new request is answered within it.
pub const COPY_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// Every box's outbox, under the fleet root: the parent the launcher covers.
pub fn outbox_dir() -> String {
    format!("{}/.skein/outbox", crate::util::fleet_root())
}

/// One box's outbox, the one directory the launcher binds writable into that box.
pub fn box_outbox_dir(box_name: &str) -> String {
    format!("{}/{box_name}", outbox_dir())
}

/// Where skein keeps its copies of every box's envelopes: on the **host**, under skein's home,
/// which no box can reach.
fn copies_root() -> PathBuf {
    crate::config::skein_home().join("outbox")
}

/// Where skein keeps its copy of every envelope one box has filed.
pub fn copies_dir(box_name: &str) -> PathBuf {
    copies_root().join(box_name)
}

/// The lock one box's copying is done under, beside the inbox locks and for their reason: where no
/// box can reach it.
fn copy_lock(box_name: &Name) -> PathBuf {
    crate::config::skein_home()
        .join("locks")
        .join("outbox")
        .join(format!("{}.lock", box_name.as_str()))
}

/// A request id: a file name and a path component, the shape every queue's ids have
/// (`gitgate::id_is_nameable`). The box chooses it, and it must be its envelope's file name.
pub fn id_is_nameable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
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
        if !old.as_str().is_some_and(id_is_nameable) {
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

/// Why skein refused an envelope, kept beside its copy as `<id>.refused`. `queue` is the queue the
/// answer is told in: the envelope's kind when its reader refused it, else `envelope`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Refusal {
    pub queue: String,
    pub why: String,
}

impl Refusal {
    /// A refusal told in the `envelope` queue: skein did not get as far as a kind it reads.
    pub fn envelope(why: impl Into<String>) -> Refusal {
        Refusal {
            queue: "envelope".into(),
            why: why.into(),
        }
    }
}

/// One envelope skein copied and took.
#[derive(Debug, Clone, PartialEq)]
pub struct Copied {
    pub envelope: Envelope,
    /// When skein made the copy, RFC 3339: when the request was received.
    pub copied: String,
}

/// What skein holds for one id of one box: the bytes it copied, its refusal if it refused them, and
/// when it made the record.
struct Held {
    id: String,
    text: Option<String>,
    refused: Option<Refusal>,
    at: String,
}

/// Everything skein holds for one box, by id.
fn held(box_name: &str) -> Vec<Held> {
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
        .filter(|id| id_is_nameable(id))
        .collect();
    ids.sort();
    ids.dedup();
    ids.into_iter()
        .map(|id| {
            let json = dir.join(format!("{id}.json"));
            let refused = dir.join(format!("{id}.refused"));
            Held {
                text: std::fs::read_to_string(&json).ok(),
                refused: std::fs::read(&refused)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok()),
                at: std::fs::metadata(&refused)
                    .or_else(|_| std::fs::metadata(&json))
                    .and_then(|m| m.modified())
                    .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339())
                    .unwrap_or_default(),
                id,
            }
        })
        .collect()
}

/// Every envelope skein copied from this box and did not refuse, oldest copy first by id.
pub fn copied(box_name: &str) -> Vec<Copied> {
    held(box_name)
        .into_iter()
        .filter(|h| h.refused.is_none())
        .filter_map(|h| {
            Some(Copied {
                envelope: read_envelope(&h.id, h.text.as_deref()?).ok()?,
                copied: h.at,
            })
        })
        .collect()
}

/// Every envelope skein refused from this box: its id, why, and when.
pub fn refused(box_name: &str) -> Vec<(String, Refusal, String)> {
    held(box_name)
        .into_iter()
        .filter_map(|h| Some((h.id, h.refused?, h.at)))
        .collect()
}

/// The boxes skein holds copies for.
pub fn copied_boxes() -> Vec<Name> {
    box_dirs(&copies_root())
}

/// The boxes with an outbox.
pub fn outbox_boxes() -> Vec<Name> {
    box_dirs(Path::new(&outbox_dir()))
}

/// The directories directly in `root` that are boxes' names, by their own entries (a link is not
/// followed).
pub fn box_dirs(root: &Path) -> Vec<Name> {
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

/// **Copy what is new in one box's outbox**, oldest first by the box's own clock, under the box's
/// copy lock. Returns how many envelopes were copied or refused.
///
/// `judge` is the kind's reader: it takes an envelope that read as one, or refuses it. It is called
/// once per new envelope, in order, so it can count (the question cap).
pub fn copy_box(
    box_name: &Name,
    mut judge: impl FnMut(&Envelope) -> Result<(), Refusal>,
) -> Result<usize, String> {
    crate::util::with_lock(&copy_lock(box_name), || {
        let name = box_name.as_str();
        let (read, unread) = crate::boxfile::drop_box_dir(
            Path::new(&box_outbox_dir(name)),
            crate::boxfile::DROP_BOX_CAP,
        );
        let dir = copies_dir(name);
        let have = |id: &str| {
            dir.join(format!("{id}.json")).exists() || dir.join(format!("{id}.refused")).exists()
        };
        let stem = |file: &str| file.strip_suffix(".json").unwrap_or(file).to_string();
        let mut fresh: Vec<(String, Option<String>)> = read
            .into_iter()
            .map(|(file, text)| (stem(&file), Some(text)))
            .chain(unread.into_iter().map(|file| (stem(&file), None)))
            // An id that cannot name an answer cannot be told anything, so it is not read.
            .filter(|(id, _)| id_is_nameable(id) && !have(id))
            .collect();
        if fresh.is_empty() {
            return Ok(0);
        }
        let at = |text: &Option<String>| {
            text.as_deref()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
                .and_then(|v| v["at"].as_str().map(str::to_string))
                .unwrap_or_default()
        };
        fresh.sort_by_cached_key(|(id, text)| (at(text), id.clone()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        let mut copied = 0;
        for (id, text) in fresh {
            let verdict = match &text {
                None => Err(Refusal::envelope(format!(
                    "skein could not read it: an envelope is a regular file of at most {} KB",
                    crate::boxfile::DROP_BOX_CAP >> 10
                ))),
                Some(text) => read_envelope(&id, text)
                    .map_err(Refusal::envelope)
                    .and_then(|env| judge(&env)),
            };
            // The refusal first: a copy with no refusal beside it reads as taken, so a stop between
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
    })
}

/// Write `bytes` into this box's outbox as envelope `<id>.json`, unless one is there: the one-time
/// move of a request filed the old way (`asks`'s carry). The outbox is made when this box has not
/// started since it existed, and is never written through a link. Whether it was written.
pub fn file_for(box_name: &Name, id: &str, bytes: &[u8]) -> Result<bool, String> {
    if !id_is_nameable(id) {
        return Err(format!("unusable request id {id:?}"));
    }
    let outbox = PathBuf::from(box_outbox_dir(box_name.as_str()));
    let _ = std::fs::create_dir_all(&outbox);
    if !std::fs::symlink_metadata(&outbox).is_ok_and(|m| m.is_dir()) {
        return Err(format!("{} is not a directory", outbox.display()));
    }
    let into = outbox.join(format!("{id}.json"));
    if std::fs::symlink_metadata(&into).is_ok() {
        return Ok(false);
    }
    crate::util::write_atomic(&into, &outbox, bytes).map(|_| true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fleet with `web-main`'s outbox and inbox made, as the launcher and the box's state make
    /// them; the guard holds the environment until the test ends.
    struct Fixture {
        home: PathBuf,
        _env: crate::testutil::EnvPins,
        _g: crate::testutil::EnvGuard,
        _dir: crate::testutil::TempDir,
    }

    fn fixture() -> Fixture {
        let g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let home = dir.to_path_buf();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        std::fs::create_dir_all(box_outbox_dir("web-main")).unwrap();
        std::fs::create_dir_all(home.join("boxes/web-main/inbox")).unwrap();
        Fixture {
            home,
            _env: env,
            _g: g,
            _dir: dir,
        }
    }

    fn web_main() -> Name {
        Name::new("web-main").unwrap()
    }

    /// One pass of the server's outbox tick.
    fn pass() -> Vec<String> {
        crate::inbox::read_outboxes()
    }

    /// The questions the cockpit is shown, before the cap.
    fn questions() -> Vec<crate::asks::Ask> {
        crate::asks::queued()
    }

    fn question(box_name: &str, id: &str) -> Option<crate::asks::Ask> {
        crate::asks::question(box_name, id)
    }

    /// The box files one envelope, as `skein_ask_person` writes it.
    fn file(id: &str, text: &str) {
        std::fs::write(
            PathBuf::from(box_outbox_dir("web-main")).join(format!("{id}.json")),
            text,
        )
        .unwrap();
    }

    fn question_envelope(id: &str, question: &str) -> String {
        serde_json::json!({"schema": 1, "id": id, "kind": "question", "at": "2026-12-15T10:00:00Z",
            "body": {"question": question, "options": ["Keep it", "Drop it"]}})
        .to_string()
    }

    /// Every answer in the box's inbox, as its file's name and its fields.
    fn inbox(f: &Fixture) -> Vec<(String, crate::mailbox::Answers)> {
        let mut out: Vec<_> = std::fs::read_dir(f.home.join("boxes/web-main/inbox"))
            .unwrap()
            .flatten()
            .map(|e| {
                let m: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap();
                crate::mailbox::told(&m);
                (
                    e.file_name().into_string().unwrap(),
                    serde_json::from_value(m["answers"].clone()).unwrap(),
                )
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// **An envelope in a box's outbox becomes one question the owner sees, `received` once, and
    /// the question answered is the one skein copied, whatever the box writes over its file after**
    /// (SKEIN-1517, slice 3).
    ///
    /// What would make it fail: the pass not copying (no question, no `received`); writing
    /// `received` on every pass (the second pass writes); the question read from the box's file
    /// rather than skein's copy (the rewritten question is shown and answered); `received` kept
    /// beside the answer once the owner answers.
    #[test]
    fn an_envelope_becomes_one_question_received_once_and_answered_as_copied() {
        let f = fixture();
        file(
            "q-0a000001",
            &question_envelope("q-0a000001", "keep the table?"),
        );

        assert!(pass().is_empty());
        let shown = questions();
        assert_eq!(
            shown.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            ["q-0a000001"],
            "{shown:?}"
        );
        assert_eq!(shown[0].box_name, "web-main");
        assert_eq!(shown[0].asked, "2026-12-15T10:00:00Z");
        let told = inbox(&f);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(
            (told[0].1.queue.as_str(), told[0].1.state.as_str()),
            ("question", "received"),
            "{told:?}"
        );
        assert!(pass().is_empty());
        assert_eq!(
            crate::inbox::keep(&web_main()),
            (0, vec![]),
            "a pass told the box again"
        );
        assert_eq!(inbox(&f), told, "a second pass changed the inbox");

        // The box rewrites its file after skein read it. Nothing it says now is the question.
        file(
            "q-0a000001",
            &question_envelope("q-0a000001", "DROP the table?"),
        );
        assert!(pass().is_empty());
        let shown = questions();
        assert_eq!(
            shown[0].question, "keep the table?",
            "the box's rewritten file is what the owner is shown"
        );
        let done = crate::asks::answer(&shown[0], &crate::asks::Reply::Answer("Keep it".into()))
            .expect("answered");
        assert_eq!(done.question, "keep the table?");
        assert_eq!(
            done.asked, "2026-12-15T10:00:00Z",
            "asked is the copy's `at`"
        );
        let told = inbox(&f);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].1.state, "answered", "{told:?}");
        assert_eq!(told[0].1.question.as_deref(), Some("keep the table?"));
        assert!(pass().is_empty());
        assert_eq!(crate::inbox::keep(&web_main()).0, 0, "received came back");
    }

    /// **A malformed envelope is refused, and the box is told why in its inbox** (SKEIN-1517).
    ///
    /// What would make it fail: a refused envelope left unanswered (no inbox file), answered
    /// `received`, shown to the owner, or answered with no reason; a reason that does not name what
    /// is wrong.
    #[test]
    fn a_malformed_envelope_is_refused_with_a_reason_the_box_reads() {
        let f = fixture();
        file("q-0b000001", "{not json");
        file(
            "q-0b000002",
            &question_envelope("q-0b000002", "x").replace("q-0b000002", "q-other"),
        );
        file(
            "q-0b000003",
            &question_envelope("q-0b000003", "x").replace("\"question\",", "\"poem\","),
        );
        file("q-0b000004", &question_envelope("q-0b000004", "  "));
        file(
            "q-0b000005",
            &question_envelope("q-0b000005", "x").replace("\"schema\":1", "\"schema\":2"),
        );
        file(
            "p-0b000006",
            &question_envelope("p-0b000006", "x").replace("\"question\",", "\"package\","),
        );

        assert!(pass().is_empty());
        assert_eq!(questions(), vec![], "a refused envelope reached the owner");
        let mut told: Vec<(String, String, String, String)> = inbox(&f)
            .into_iter()
            .map(|(_, a)| (a.request, a.queue, a.state, a.why.unwrap_or_default()))
            .collect();
        told.sort();
        let r = |id: &str, queue: &str, why: &str| {
            (id.to_string(), queue.into(), "refused".into(), why.into())
        };
        assert_eq!(
            told,
            [
                r(
                    "p-0b000006",
                    "envelope",
                    "skein does not read a package from the outbox yet; ask for it with its own \
                     tool"
                ),
                r("q-0b000001", "envelope", "it is not one JSON object"),
                r(
                    "q-0b000002",
                    "envelope",
                    "its id is not its file's name, q-0b000002"
                ),
                r(
                    "q-0b000003",
                    "envelope",
                    "\"poem\" is not a kind of request"
                ),
                r("q-0b000004", "question", "an empty question"),
                r("q-0b000005", "envelope", "its schema is not 1"),
            ]
        );
    }

    /// **A box's sixth waiting question is refused when skein copies it**, and an answered one
    /// frees its slot (SKEIN-1517), so a box that writes envelopes itself, round the tool, gets
    /// no more than the tool gives it.
    ///
    /// What would make it fail: the copy taking every envelope (the sixth is `received`), or
    /// counting answered questions as waiting (the seventh, filed after an answer, is refused).
    #[test]
    fn a_sixth_waiting_question_is_refused_and_an_answer_frees_a_slot() {
        let f = fixture();
        for i in 1..=6 {
            let id = format!("q-0c00000{i}");
            file(
                &id,
                &question_envelope(&id, "keep it?").replace("10:00:00", &format!("10:00:0{i}")),
            );
        }
        assert!(pass().is_empty());
        let state = |id: &str| {
            inbox(&f)
                .into_iter()
                .find(|(_, a)| a.request == id)
                .map(|(_, a)| a.state)
                .unwrap_or_default()
        };
        assert_eq!(state("q-0c000005"), "received");
        assert_eq!(state("q-0c000006"), "refused");
        assert_eq!(questions().len(), crate::asks::CAP);
        let first = question("web-main", "q-0c000001").unwrap();
        crate::asks::answer(&first, &crate::asks::Reply::Dismiss).unwrap();
        file("q-0c000007", &question_envelope("q-0c000007", "keep it?"));
        assert!(pass().is_empty());
        assert_eq!(state("q-0c000007"), "received");
    }

    /// **A question a running box filed the old way is moved into its outbox once and reaches the
    /// owner** (SKEIN-1517): a box started before the outbox existed has only its old drop-box.
    ///
    /// What would make it fail: the pass not reading the old drop-box (the question is never
    /// shown), leaving the old file behind (moved again on every pass), or moving it under another
    /// id than the one its answer will name.
    #[test]
    fn a_question_in_the_old_drop_box_is_moved_into_the_outbox() {
        let f = fixture();
        std::fs::remove_dir_all(box_outbox_dir("web-main")).unwrap();
        let old = PathBuf::from(crate::asks::box_requests_dir("web-main"));
        std::fs::create_dir_all(old.join("permission")).unwrap();
        std::fs::write(
            old.join("q-0d000001.json"),
            r#"{"id":"q-0d000001","box":"web-main","question":"keep the table?",
                "options":["Keep it"],"asked":"2026-12-15T09:00:00Z","state":"answered"}"#,
        )
        .unwrap();

        assert!(pass().is_empty());
        assert!(!old.join("q-0d000001.json").exists(), "the old file stayed");
        assert!(old.join("permission").is_dir(), "a permission prompt went");
        let moved = PathBuf::from(box_outbox_dir("web-main")).join("q-0d000001.json");
        let env = read_envelope("q-0d000001", &std::fs::read_to_string(moved).unwrap()).unwrap();
        assert_eq!(env.kind, "question");
        let shown = questions();
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(
            (shown[0].question.as_str(), shown[0].asked.as_str()),
            ("keep the table?", "2026-12-15T09:00:00Z")
        );
        assert_eq!(inbox(&f)[0].1.state, "received");
    }
}

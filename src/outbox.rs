//! **Each box's outbox: what a box asks of skein, one envelope per request** (SKEIN-1517, slice 3 of
//! `docs/designs/one-outbox.md`).
//!
//! A box files a request as one file, `<id>.json`, in `<fleet root>/.skein/outbox/<box>/`. The
//! launcher makes that directory at fleet scope, covers every outbox in the box with a read-only
//! tmpfs and binds this one back writable (`src/box-session.sh`, §2.3 of `docs/designs/one-outbox.md`), so **the
//! directory is who asked**, and no box sees or writes another's.
//!
//! skein reads each envelope **once**, by `boxfile`'s rules, and copies the bytes it read into its
//! own record on the host, [`copies_dir`]. The copy is what the cockpit draws and what an answer
//! acts on (architecture §2.2: the approving side keeps the bytes it rendered). After the copy,
//! rewriting or deleting the box's file changes nothing. The verdict is taken at the copy too: an
//! envelope skein cannot read, or that its kind's reader will not take, is refused with a reason,
//! kept beside the copy as `<id>.refused`. Every other copy is its kind's to answer.
//!
//! A box takes a request back, or replaces it, with another envelope, never by deleting or
//! rewriting the file (slice 4, §4 of `docs/designs/one-outbox.md`): a `withdraw` naming it in `withdraws`, or a new
//! request naming it in `supersedes`. When the kind's judge says that envelope ends the one it
//! names, the end is kept beside that request's copy ([`ended`]), under the same lock a decision is
//! written under ([`with_requests_lock`]), so of a decision and an end only the first is written. A
//! rewrite under an id already copied is read once more only to tell the box it changes nothing
//! ([`Pass::rewritten`], SKEIN-1907). Seven days after a request's final answer the box's file of it
//! is deleted, and skein's copy kept ([`delete_settled`], §5 of `docs/designs/one-outbox.md`).
//!
//! This module knows envelopes and nothing of any kind: what one must hold, and what it is answered,
//! is its kind's (`request::KINDS`). [`copy_box`] takes the judge, and `inbox::copy_box` is the one
//! that judges every kind, which keeps this one out of the modules that kinds depend on.

use crate::util::Name;
use std::path::{Path, PathBuf};

/// The version of the envelope a box writes.
pub const SCHEMA: u64 = 1;

/// The kind of an envelope that takes back another request of its box's. It asks for nothing, so it
/// has no record in `request::KINDS`: the kind it takes back judges it ([`about`]).
pub const WITHDRAW: &str = "withdraw";

/// The queue a refusal is told in when skein did not get as far as a kind it reads.
pub const ENVELOPE: &str = "envelope";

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
    crate::state::home::outbox_copies(&crate::config::skein_home())
}

/// Where skein keeps its copy of every envelope one box has filed.
pub fn copies_dir(box_name: &str) -> PathBuf {
    copies_root().join(box_name)
}

/// The lock one box's copying is done under, beside the inbox locks and for their reason: where no
/// box can reach it.
fn copy_lock(box_name: &Name) -> crate::state::locks::Lock {
    crate::state::locks::outbox(&crate::config::skein_home(), box_name.as_str())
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

/// A session id as an envelope may name one: `transcript::valid_session`'s shape, a file stem that
/// a path separator or a dot is not, spelled here so this module depends on none of the kinds'.
pub fn session_is_nameable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// One envelope, as far as skein reads it before its kind does.
#[derive(Debug, Clone, PartialEq)]
pub struct Envelope {
    pub id: String,
    pub kind: String,
    /// The box's own clock, shown to people and trusted for nothing.
    pub at: String,
    pub body: serde_json::Value,
    /// The request of the same kind from this box that this one replaces (§4 of `docs/designs/one-outbox.md`).
    pub supersedes: Option<String>,
    /// On a `withdraw` alone: the request of this box's it takes back.
    pub withdraws: Option<String>,
    /// The agent session that filed it, `CLAUDE_CODE_SESSION_ID` as the box's tools read it
    /// (SKEIN-1566). The box's word, and only ever the box's own answer turns on it: an answer
    /// that comes once another session is running in the box is told as late
    /// (`transcript::answered_late`). `None` from a writer that names none.
    pub session: Option<String>,
}

impl Envelope {
    /// The request this envelope ends if skein takes it: the one it supersedes or withdraws.
    pub fn names(&self) -> Option<&str> {
        self.supersedes.as_deref().or(self.withdraws.as_deref())
    }
}

/// Why an envelope of `kind` is refused where no kind of that name is read.
pub fn no_such_kind(kind: &str) -> String {
    match kind.len() {
        0..=40 => format!("{kind:?} is not a kind of request"),
        _ => "its kind is not a kind of request".to_string(),
    }
}

/// Read the envelope in the file `<stem>.json`, or say why it is not one. Which kinds there are is
/// not known here (`request::KINDS`): a kind that is none of them is refused by the pass that judges
/// every kind (`inbox::copy_box`).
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
    if kind.is_empty() {
        return Err("it names no kind".to_string());
    }
    let at = match o.get("at") {
        None => "",
        Some(serde_json::Value::String(at)) => at.as_str(),
        Some(_) => return Err("its at is not text".into()),
    };
    let named = |field: &str| -> Result<Option<String>, String> {
        match o.get(field) {
            None => Ok(None),
            Some(v) => match v.as_str().filter(|s| id_is_nameable(s)) {
                Some(s) if s == id => Err(format!("its {field} names itself")),
                Some(s) => Ok(Some(s.to_string())),
                None => Err(format!("its {field} is not a request id")),
            },
        }
    };
    let supersedes = named("supersedes")?;
    let withdraws = named("withdraws")?;
    let session = match o.get("session") {
        None => None,
        Some(v) => match v.as_str().filter(|s| session_is_nameable(s)) {
            Some(s) => Some(s.to_string()),
            None => return Err("its session is not a session id".into()),
        },
    };
    match (kind == WITHDRAW, &supersedes, &withdraws) {
        (true, Some(_), _) => return Err("a withdraw supersedes nothing".into()),
        (true, _, None) => {
            return Err("a withdraw names the request it takes back in withdraws".into())
        }
        (false, _, Some(_)) => return Err("only a withdraw has withdraws".into()),
        _ => {}
    }
    Ok(Envelope {
        id: id.to_string(),
        kind: kind.to_string(),
        at: at.to_string(),
        body: o.get("body").cloned().unwrap_or_default(),
        supersedes,
        withdraws,
        session,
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
            queue: ENVELOPE.into(),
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
/// when it made the record. `None` where there is no such file; the error, naming the file, where
/// there is one skein could not read (SKEIN-1947).
#[derive(Clone)]
struct Held {
    id: String,
    /// Where its copy is, for an error to name.
    json: PathBuf,
    text: Option<Result<String, String>>,
    refused: Option<Result<Refusal, String>>,
    at: String,
}

/// One of skein's own files of a request, `None` when there is none.
fn read_held(path: &Path) -> Option<Result<String, String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Some(Ok(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(Err(format!("{}: {e}", path.display()))),
    }
}

/// Everything skein holds for one box, by id, or why the box's copies could not be listed. No
/// copies yet is none.
///
/// Every kind reads its requests through this, several times in one pass, and the copies are kept
/// for good on the host's own disk, where each open is a round trip. So what was read is kept while
/// the directory has not been written in: each file here is renamed into place (SKEIN-2029).
fn held_or_why(box_name: &str) -> Result<Vec<Held>, String> {
    static HELD: crate::unmoved::Unmoved<Vec<Held>> = crate::unmoved::Unmoved::new();
    let dir = copies_dir(box_name);
    let key = dir.display().to_string();
    let look = crate::unmoved::Look::default().at(&dir);
    if let Some(held) = HELD.get(&key, &look) {
        return Ok(held);
    }
    let held = read_copies(&dir)?;
    let read = |h: &Held| !matches!(h.text, Some(Err(_))) && !matches!(h.refused, Some(Err(_)));
    if held.iter().all(read) {
        HELD.keep(&key, look, held.clone());
    }
    Ok(held)
}

/// [`held_or_why`], read off the disk.
fn read_copies(dir: &Path) -> Result<Vec<Held>, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", dir.display())),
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
    Ok(ids
        .into_iter()
        .map(|id| {
            let json = dir.join(format!("{id}.json"));
            let refused = dir.join(format!("{id}.refused"));
            Held {
                text: read_held(&json),
                refused: read_held(&refused).map(|read| {
                    read.and_then(|text| {
                        serde_json::from_str(&text)
                            .map_err(|e| format!("{}: {e}", refused.display()))
                    })
                }),
                at: std::fs::metadata(&refused)
                    .or_else(|_| std::fs::metadata(&json))
                    .and_then(|m| m.modified())
                    .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339())
                    .unwrap_or_default(),
                json,
                id,
            }
        })
        .collect())
}

/// Everything skein holds for one box that it could list. What it could not is said by
/// [`unreadable`].
fn held(box_name: &str) -> Vec<Held> {
    held_or_why(box_name).unwrap_or_default()
}

/// One held id as [`copied`] reads it: `None` when skein refused it, else its envelope or why it
/// could not be read.
fn taken(h: &Held) -> Option<Result<Envelope, String>> {
    match (&h.refused, &h.text) {
        (Some(Ok(_)), _) => None,
        (Some(Err(why)), _) => Some(Err(why.clone())),
        (None, Some(Err(why))) => Some(Err(why.clone())),
        (None, Some(Ok(text))) => {
            Some(read_envelope(&h.id, text).map_err(|why| format!("{}: {why}", h.json.display())))
        }
        (None, None) => None,
    }
}

/// Every envelope skein copied from this box and did not refuse, oldest copy first by id. A copy
/// it cannot read is not here; [`unreadable`] says which and why, for the Inbox to say (SKEIN-1947).
pub fn copied(box_name: &str) -> Vec<Copied> {
    held(box_name)
        .into_iter()
        .filter_map(|h| {
            Some(Copied {
                envelope: taken(&h)?.ok()?,
                copied: h.at,
            })
        })
        .collect()
}

/// **Why each request of this box that [`copied`] leaves out could not be read** (SKEIN-1947):
/// its copy, or its refusal, is a file skein cannot read or that does not read as an envelope, or
/// the box's copies cannot be listed at all. Every kind reads its requests through [`copied`], so
/// a request missing there is neither offered to the person nor answered to the box; the queue
/// draws each as an `unread` row naming the box and the file (`queue::request_rows`).
///
/// A copy skein cannot read beside a refusal it can is here too: nothing is offered from it, but
/// a rewrite of the box's file cannot be compared with it, so the box is not told the rewrite
/// changes nothing until it reads again ([`copy_box`], SKEIN-1949).
///
/// So is a copy of a kind `known` does not know, which a newer skein took: nothing here reads it.
pub fn unreadable(box_name: &str, known: fn(&str) -> bool) -> Vec<String> {
    match held_or_why(box_name) {
        Err(why) => vec![why],
        Ok(held) => held
            .iter()
            .filter_map(|h| match (taken(h), &h.text) {
                (Some(Err(why)), _) => Some(why),
                (Some(Ok(env)), _) if !known(&env.kind) => {
                    Some(format!("{}: {}", h.json.display(), no_such_kind(&env.kind)))
                }
                (_, Some(Err(why))) => Some(why.clone()),
                _ => None,
            })
            .collect(),
    }
}

/// What [`fleet_unreadable`] found: each listing of the fleet's requests that failed, and each
/// box's copy that could not be read.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FleetUnread {
    /// Why the fleet-side outbox every box files into ([`outbox_dir`]) could not be listed, naming
    /// it (SKEIN-1952). [`filing_boxes`] reads that as no boxes, so no box's new request is copied.
    pub outbox: Option<String>,
    /// Why the directory of skein's copies could not be listed, naming it (SKEIN-1949).
    pub copies: Option<String>,
    /// Each box's copy that could not be read, with why: [`unreadable`], one entry per file.
    pub boxes: Vec<(String, String)>,
}

/// [`unreadable`] for every box skein holds copies for, and why either directory the fleet's
/// requests are listed from could not be: read as no boxes, every box's requests would leave the
/// Inbox, or never reach it, with nothing said (SKEIN-1949, SKEIN-1952).
pub fn fleet_unreadable(known: fn(&str) -> bool) -> FleetUnread {
    let outbox = box_dirs_or_why(Path::new(&outbox_dir())).err();
    let (copies, boxes) = match box_dirs_or_why(&copies_root()) {
        Err(why) => (Some(why), Vec::new()),
        Ok(names) => (
            None,
            names
                .into_iter()
                .flat_map(|name| {
                    unreadable(name.as_str(), known)
                        .into_iter()
                        .map(move |why| (name.as_str().to_string(), why))
                })
                .collect(),
        ),
    };
    FleetUnread {
        outbox,
        copies,
        boxes,
    }
}

/// The kind of the request `id` skein copied from this box and took, or `None` when it holds none
/// by that id: what a withdrawal of it is judged as.
pub fn kind_of(box_name: &str, id: &str) -> Option<String> {
    if !crate::util::valid_name(box_name) || !id_is_nameable(id) {
        return None;
    }
    let dir = copies_dir(box_name);
    if dir.join(format!("{id}.refused")).exists() {
        return None;
    }
    let text = std::fs::read_to_string(dir.join(format!("{id}.json"))).ok()?;
    read_envelope(id, &text).ok().map(|e| e.kind)
}

/// The kind an envelope is judged as: its own, or for a withdrawal the kind of the request it takes
/// back. `None` for a withdrawal of nothing skein holds.
pub fn about(box_name: &str, env: &Envelope) -> Option<String> {
    match env.kind.as_str() {
        WITHDRAW => kind_of(box_name, env.withdraws.as_deref()?),
        kind => Some(kind.to_string()),
    }
}

/// Every envelope skein refused from this box: its id, why, and when.
pub fn refused(box_name: &str) -> Vec<(String, Refusal, String)> {
    held(box_name)
        .into_iter()
        .filter_map(|h| Some((h.id, h.refused?.ok()?, h.at)))
        .collect()
}

/// The boxes skein holds copies for.
pub fn copied_boxes() -> Vec<Name> {
    box_dirs(&copies_root())
}

/// **Every box filing into the fleet's outbox**: the boxes a copy pass reads, sorted.
///
/// An outbox that cannot be listed adds no boxes, and the pass copies nothing from it, so that is
/// said in the log, once each time why changes rather than at every tick (SKEIN-1955). It is also a
/// row in the Inbox ([`fleet_unreadable`], SKEIN-1952).
pub fn filing_boxes() -> Vec<Name> {
    filing_boxes_saying(&mut |line| eprintln!("{line}"))
}

/// [`filing_boxes`], with a listing that failed told to `say` once per change of why.
fn filing_boxes_saying(say: &mut dyn FnMut(String)) -> Vec<Name> {
    static SAID: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let listed = box_dirs_or_why(&PathBuf::from(outbox_dir()));
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    match listed {
        Ok(mut boxes) => {
            *said = None;
            boxes.sort();
            boxes
        }
        Err(why) => {
            if said.as_deref() != Some(why.as_str()) {
                say(format!(
                    "skein: could not list {why}; no box's new request filed there is copied \
                     until it can be."
                ));
                *said = Some(why);
            }
            Vec::new()
        }
    }
}

/// The directories directly in `root` that are boxes' names, by their own entries (a link is not
/// followed).
pub fn box_dirs(root: &Path) -> Vec<Name> {
    box_dirs_or_why(root).unwrap_or_default()
}

/// [`box_dirs`], or why `root` could not be listed, naming it. No `root` is no boxes.
fn box_dirs_or_why(root: &Path) -> Result<Vec<Name>, String> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", root.display())),
    };
    let mut out: Vec<Name> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().to_str().and_then(Name::new))
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// What a kind's judge makes of an envelope it takes ([`copy_box`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Take {
    /// A request of its own, and nothing else changes.
    New,
    /// A request that also ends the one it names ([`Envelope::names`]): a supersede of one still
    /// waiting, or a withdrawal. skein records the end beside its copy of that request
    /// ([`ended`]), as `superseded` or `withdrawn`, before it keeps the copy of this one.
    EndsWhatItNames,
    /// A request that supersedes another of this box's requests, one it need not name: a kind that
    /// holds one request at a time (`diskask`) takes a new one as replacing the one still waiting,
    /// whatever its `supersedes` says. Recorded as [`Take::EndsWhatItNames`] records a supersede,
    /// `superseded` by this envelope.
    Supersedes(String),
    /// Not this judge's to read: another kind's, which a pass that has that kind's judge takes. It
    /// is left uncopied, so it is read again on the next pass, and nothing about it is written.
    /// Only a pass for one kind says it ([`copy_kind`]); the pass
    /// that judges every kind (`inbox::copy_box`) refuses what no kind reads.
    NotMine,
}

/// How one of a box's requests ended without a decision: `withdrawn` or `superseded`, `by` the
/// envelope that ended it, `at` when skein took that envelope. Kept as `<id>.ended` beside the
/// copy, written by skein alone and under [`with_requests_lock`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Ended {
    pub state: String,
    pub by: String,
    pub at: String,
}

/// How request `id` of this box ended without a decision, if it did.
pub fn ended(box_name: &str, id: &str) -> Option<Ended> {
    if !crate::util::valid_name(box_name) || !id_is_nameable(id) {
        return None;
    }
    let bytes = std::fs::read(copies_dir(box_name).join(format!("{id}.ended"))).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// **Run `f` under the lock every one of this box's requests is decided under** (SKEIN-1517, §4 of
/// `docs/designs/one-outbox.md`): the copy lock, which [`copy_box`] holds while it copies. A decision takes it
/// around reading whether the request still stands and writing what was decided, and the copying
/// of a withdrawal or a supersede holds it around reading whether the request is decided and
/// writing that it ended, so of a press and a withdrawal one is written first and the other reads
/// it. One lock for the box rather than one per request: a box's requests are few, and nothing
/// holds it for more than a few small writes. Not re-entrant: `f` must not copy.
pub fn with_requests_lock<T>(
    box_name: &Name,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    crate::state::locks::hold(&copy_lock(box_name), f)
}

/// What one [`copy_box`] did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Pass {
    /// How many envelopes were new, copied or refused.
    pub copied: usize,
    /// The ids whose file in the outbox the box wrote again after skein had read it, and that the
    /// box has not yet been told of ([`told_rewrite`]).
    pub rewritten: Vec<String>,
}

/// Record that the box was told its rewrite of request `id` changes nothing (SKEIN-1907), so it is
/// told once: a marker, `<id>.rewritten`, beside the copy.
pub fn told_rewrite(box_name: &Name, id: &str) -> Result<(), String> {
    if !id_is_nameable(id) {
        return Err(format!("unusable request id {id:?}"));
    }
    let dir = copies_dir(box_name.as_str());
    let at = chrono::Utc::now().to_rfc3339();
    crate::util::write_atomic(&dir.join(format!("{id}.rewritten")), &dir, at.as_bytes())
}

/// Boxes whose outbox a pass that judges every kind has read whole ([`all_read`]).
static ALL_READ: crate::unmoved::Unmoved<()> = crate::unmoved::Unmoved::new();

/// The state of one box's outbox and of skein's copies of it. The outbox by each file in it, since
/// the box may write one in place.
pub(crate) fn look(box_name: &Name) -> crate::unmoved::Look {
    crate::unmoved::Look::default()
        .at(copies_dir(box_name.as_str()))
        .within(Path::new(&box_outbox_dir(box_name.as_str())))
}

/// Say that a pass which judges every kind, begun at `look`, found nothing left to copy, to tell
/// the box or to delete.
pub(crate) fn all_read(box_name: &Name, look: crate::unmoved::Look) {
    ALL_READ.keep(&box_outbox_dir(box_name.as_str()), look, ());
}

/// Whether `look` is as [`all_read`] last left it.
pub(crate) fn nothing_new(box_name: &Name, look: &crate::unmoved::Look) -> bool {
    ALL_READ
        .get(&box_outbox_dir(box_name.as_str()), look)
        .is_some()
}

/// How many envelopes [`copy_box`] has copied since skein started, by every caller: a reader of
/// what the boxes asked compares it to know that more has come (`queue::take_moved`,
/// `inbox::read_outboxes`).
pub fn copies() -> u64 {
    COPIES.load(std::sync::atomic::Ordering::SeqCst)
}
static COPIES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// **Copy what is new in one box's outbox**, oldest first by the box's own clock, under the box's
/// copy lock ([`with_requests_lock`]).
///
/// `judge` is the kinds' reader: it takes an envelope that read as one, refuses it, or leaves it
/// for a pass that reads its kind ([`Take::NotMine`]). It is called once per new envelope, in
/// order, so it can count (the question cap). An envelope that names
/// another request (a supersede or a withdrawal) comes after every envelope with the same time
/// that names none, so a request and its replacement filed in one second are copied in the order
/// they were meant. When the judge says the envelope ends what it names, the end is written
/// before the copy: a stop between the two leaves the envelope uncopied, to be judged again on the
/// next pass, and the judge reads an end made by this same envelope as its own.
///
/// It also finds each envelope the box wrote again, under an id skein already holds, with other
/// bytes. That rewrite is never read (`docs/designs/one-outbox.md` §2.2: the copy is the request), and it is not refused in the
/// inbox either, where its refusal would replace the answer to the request it rewrote. It is
/// returned in [`Pass::rewritten`], for the caller to tell the box once.
///
/// An envelope that could not be read for a reason that passes ([`crate::boxfile::DropBox::passing`])
/// is not refused: the pass copies the rest, except those that name another, and is an error that
/// says so, and the next one reads it (SKEIN-2142).
///
/// An outbox a whole pass has read and nothing has written since ([`all_read`]) is not read again:
/// envelopes stay a week after their answer, and this runs every [`COPY_EVERY`].
pub fn copy_box(
    box_name: &Name,
    mut judge: impl FnMut(&Envelope) -> Result<Take, Refusal>,
) -> Result<Pass, String> {
    if nothing_new(box_name, &look(box_name)) {
        return Ok(Pass::default());
    }
    with_requests_lock(box_name, || {
        let name = box_name.as_str();
        let crate::boxfile::DropBox {
            read,
            refused,
            passing,
        } = crate::boxfile::drop_box_dir(
            Path::new(&box_outbox_dir(name)),
            crate::boxfile::DROP_BOX_CAP,
        );
        let dir = copies_dir(name);
        let have = |id: &str| {
            dir.join(format!("{id}.json")).exists() || dir.join(format!("{id}.refused")).exists()
        };
        let stem = |file: &str| file.strip_suffix(".json").unwrap_or(file).to_string();
        let mut pass = Pass::default();
        for (file, text) in &read {
            let id = stem(file);
            if !id_is_nameable(&id) || !have(&id) || dir.join(format!("{id}.rewritten")).exists() {
                continue;
            }
            // A copy skein cannot read is not compared: the box is told nothing until it reads,
            // and [`unreadable`] says why (SKEIN-1949). Only a refusal with no copy is no copy.
            match std::fs::read_to_string(dir.join(format!("{id}.json"))) {
                Ok(copy) if copy == *text => {}
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {}
                _ => pass.rewritten.push(id),
            }
        }
        let mut fresh: Vec<(String, Option<String>)> = read
            .into_iter()
            .map(|(file, text)| (stem(&file), Some(text)))
            .chain(refused.into_iter().map(|file| (stem(&file), None)))
            // An id that cannot name an answer cannot be told anything, so it is not read.
            .filter(|(id, _)| id_is_nameable(id) && !have(id))
            .collect();
        let done = |pass| match passing.is_empty() {
            true => Ok(pass),
            false => Err(format!(
                "some of what it filed could not be read and is read again: {}",
                passing.join(", ")
            )),
        };
        if fresh.is_empty() {
            return done(pass);
        }
        let order = |text: &Option<String>| {
            let v = text
                .as_deref()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
                .unwrap_or_default();
            let names = v.get("supersedes").is_some() || v.get("withdraws").is_some();
            (v["at"].as_str().unwrap_or_default().to_string(), names)
        };
        fresh.sort_by_cached_key(|(id, text)| (order(text), id.clone()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        for (id, text) in fresh {
            // What it names may be what could not be read, and it would be refused for that.
            if !passing.is_empty() && order(&text).1 {
                continue;
            }
            let verdict = match &text {
                None => Err(Refusal::envelope(format!(
                    "skein could not read it: an envelope is a regular file of at most {} KB",
                    crate::boxfile::DROP_BOX_CAP >> 10
                ))),
                Some(text) => read_envelope(&id, text)
                    .map_err(Refusal::envelope)
                    .and_then(|env| judge(&env).map(|take| (take, env))),
            };
            match &verdict {
                // The refusal first: a copy with no refusal beside it reads as taken, so a stop
                // between the two writes must leave the refusal, never the copy alone.
                Err(refusal) => {
                    let bytes = serde_json::to_vec(refusal).map_err(|e| e.to_string())?;
                    crate::util::write_atomic(&dir.join(format!("{id}.refused")), &dir, &bytes)?;
                }
                Ok((take @ (Take::EndsWhatItNames | Take::Supersedes(_)), env)) => {
                    let target = match take {
                        Take::Supersedes(target) => Some(target.as_str()),
                        _ => env.names(),
                    };
                    // A path component: `names` is checked when the envelope is read, and a
                    // judge's own choice is checked here.
                    if let Some(target) = target.filter(|t| id_is_nameable(t)) {
                        let end = Ended {
                            state: if env.kind == WITHDRAW {
                                "withdrawn"
                            } else {
                                "superseded"
                            }
                            .into(),
                            by: env.id.clone(),
                            at: chrono::Utc::now().to_rfc3339(),
                        };
                        let bytes = serde_json::to_vec(&end).map_err(|e| e.to_string())?;
                        crate::util::write_atomic(
                            &dir.join(format!("{target}.ended")),
                            &dir,
                            &bytes,
                        )?;
                    }
                }
                Ok((Take::New, _)) => {}
                Ok((Take::NotMine, _)) => continue,
            }
            if let Some(text) = &text {
                crate::util::write_atomic(&dir.join(format!("{id}.json")), &dir, text.as_bytes())?;
            }
            pass.copied += 1;
            COPIES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        done(pass)
    })
}

/// [`copy_box`] for one kind and the withdrawals of it, for a reader that wants what was filed since
/// skein's last pass now. Every other envelope is left for the pass that judges every kind.
pub fn copy_kind(
    box_name: &Name,
    kind: &str,
    mut judge: impl FnMut(&Envelope) -> Result<Take, Refusal>,
) -> Result<Pass, String> {
    copy_box(box_name, |env| {
        match about(box_name.as_str(), env).as_deref() == Some(kind) {
            true => judge(env),
            false => Ok(Take::NotMine),
        }
    })
}

/// How long a box's own file of a request stays in its outbox after the request's final answer
/// (§5 of `docs/designs/one-outbox.md`): seven days.
pub const KEEP_SETTLED: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// **Delete from this box's outbox each envelope whose request has had its final answer for
/// [`KEEP_SETTLED`]** (§5 of `docs/designs/one-outbox.md`), under the box's copy lock. Returns the ids deleted.
///
/// Only the box's file goes. skein's copy, its refusal and its end stay: they are the record every
/// answer is made from (`crate::inbox` puts a lost answer back from them), the cockpit's account
/// of what a question replaced, and what marks the id as taken, so a file written again under it
/// is told it changes nothing rather than read as a new request.
///
/// `settled` is the kind's: when the request an envelope it took has its final answer, or `None`
/// while one may still come. An envelope skein refused is settled when it was refused, whatever
/// its kind. A time that does not read as RFC 3339 settles nothing. A directory under an
/// envelope's name is left alone.
///
/// A file whose name is not `<id>.json` is never read, and goes [`KEEP_SETTLED`] after the box
/// last wrote it, by its modification time. Its name is returned as it reads, lossily.
pub fn delete_settled(
    box_name: &Name,
    now: chrono::DateTime<chrono::Utc>,
    settled: impl Fn(&Envelope) -> Option<String>,
) -> Result<Vec<String>, String> {
    let keep = chrono::Duration::from_std(KEEP_SETTLED).map_err(|e| e.to_string())?;
    with_requests_lock(box_name, || {
        let Ok(outbox) = crate::boxfile::Dir::open(Path::new(&box_outbox_dir(box_name.as_str())))
        else {
            return Ok(Vec::new());
        };
        let mut deleted = Vec::new();
        for h in held(box_name.as_str()) {
            let at = match (&h.refused, &h.text) {
                (Some(Ok(_)), _) => Some(h.at.clone()),
                (None, Some(Ok(text))) => read_envelope(&h.id, text).ok().and_then(|e| settled(&e)),
                // What skein cannot read it cannot judge settled: the box's file stays.
                _ => None,
            };
            let Some(at) = at.and_then(|at| chrono::DateTime::parse_from_rfc3339(&at).ok()) else {
                continue;
            };
            if now.signed_duration_since(at) < keep {
                continue;
            }
            let file = outbox.path(format!("{}.json", h.id));
            match std::fs::symlink_metadata(&file) {
                Ok(m) if !m.is_dir() => match std::fs::remove_file(&file) {
                    Ok(()) => deleted.push(h.id),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(format!("delete {}.json: {e}", h.id)),
                },
                _ => {}
            }
        }
        // A file whose name cannot be an id is never read, so nothing settles it: it is final the
        // moment it is written, and it goes seven days after the box last wrote it (§2.2 of
        // `docs/designs/one-outbox.md`). A name starting with a dot is where the tools write an envelope before naming
        // it, and a directory is not an envelope: both are left alone.
        let Ok(entries) = std::fs::read_dir(outbox.path("")) else {
            return Ok(deleted);
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let shown = name.to_string_lossy().into_owned();
            let nameable = name
                .to_str()
                .and_then(|n| n.strip_suffix(".json"))
                .is_some_and(id_is_nameable);
            if nameable || shown.starts_with('.') {
                continue;
            }
            let file = outbox.path(&name);
            let Ok(meta) = std::fs::symlink_metadata(&file) else {
                continue;
            };
            let written = meta.modified().map(chrono::DateTime::<chrono::Utc>::from);
            if meta.is_dir() || !written.is_ok_and(|w| now.signed_duration_since(w) >= keep) {
                continue;
            }
            match std::fs::remove_file(&file) {
                Ok(()) => deleted.push(shown),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("delete {shown}: {e}")),
            }
        }
        Ok(deleted)
    })
}

/// For tests: write `bytes` into this box's outbox as envelope `<id>.json`, as the box's own tools
/// file one, unless one is there. The outbox is made if it is missing, and is never written through
/// a link. Whether it was written.
#[cfg(test)]
pub(crate) fn file_for(box_name: &Name, id: &str, bytes: &[u8]) -> Result<bool, String> {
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
        std::fs::create_dir_all(crate::state::boxes::inbox(&home, "web-main")).unwrap();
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

    /// Every message in the box's inbox, as its file's name and what it holds.
    fn messages(f: &Fixture) -> Vec<(String, serde_json::Value)> {
        let mut out: Vec<_> = std::fs::read_dir(crate::state::boxes::inbox(&f.home, "web-main"))
            .unwrap()
            .flatten()
            .map(|e| {
                (
                    e.file_name().into_string().unwrap(),
                    serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap(),
                )
            })
            .collect();
        out.sort_by(|a: &(String, serde_json::Value), b| a.0.cmp(&b.0));
        out
    }

    /// Every answer in the box's inbox, as its file's name and its fields.
    fn inbox(f: &Fixture) -> Vec<(String, crate::mailbox::Answers)> {
        messages(f)
            .into_iter()
            .filter(|(_, m)| m["kind"] == "answer")
            .map(|(name, m)| {
                crate::mailbox::told(&m);
                (name, serde_json::from_value(m["answers"].clone()).unwrap())
            })
            .collect()
    }

    /// The state the box's inbox answers request `id` with, or "" when it holds no answer to it.
    fn state_of(f: &Fixture, id: &str) -> String {
        inbox(f)
            .into_iter()
            .find(|(_, a)| a.request == id)
            .map(|(_, a)| a.state)
            .unwrap_or_default()
    }

    /// The box files a withdrawal of request `of`, as `skein_withdraw` writes it.
    fn withdraw(id: &str, of: &str) {
        file(
            id,
            &serde_json::json!({"schema": 1, "id": id, "kind": "withdraw",
                "at": "2026-12-15T10:05:00Z", "withdraws": of})
            .to_string(),
        );
    }

    /// The box files a question that replaces question `old`, as `skein_ask_person` writes it.
    fn supersede(id: &str, old: &str, question: &str) {
        let mut env: serde_json::Value =
            serde_json::from_str(&question_envelope(id, question)).unwrap();
        env["supersedes"] = old.into();
        env["at"] = "2026-12-15T10:06:00Z".into();
        file(id, &env.to_string());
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
        // Over the size a question and its options may be together (`asks::MAX_BYTES`), and under
        // the file's own cap, so it is read and then refused.
        file(
            "q-0b000006",
            &question_envelope("q-0b000006", &"x".repeat(2040)),
        );
        // Every kind in `KINDS` has its judge, so the only unread kind is one outside `KINDS`:
        // the `poem` row above, refused before any judge reads it.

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
                r("q-0b000006", "question", "2054 bytes, over 2048"),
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

    /// **A question copied by a reader that is not the outbox loop still moves the Inbox**, so an
    /// open page is sent it at the stream's next turn (SKEIN-2051). `/api/fleet/asks` copies before it
    /// lists, and the loop's own pass then finds nothing new.
    ///
    /// What would make it fail: only `inbox::read_outboxes` saying the Inbox moved.
    #[test]
    fn a_question_copied_by_any_reader_moves_the_inbox() {
        let _f = fixture();
        file("q-0d000001", &question_envelope("q-0d000001", "Keep it?"));
        crate::queue::take_moved();
        assert_eq!(crate::asks::copy_box(&web_main()), Ok(1));
        assert!(crate::queue::take_moved(), "the copy moved nothing");
        assert!(pass().is_empty());
        assert!(!crate::queue::take_moved(), "nothing new moved the Inbox");
    }

    /// **A box is told `received` by the outbox loop's next pass whoever copied its request**
    /// (SKEIN-2056), not by the inbox pass up to `inbox::KEEP_EVERY` later: a list of requests
    /// copies before it lists, and the loop's own pass then finds nothing new.
    ///
    /// What would make it fail: `inbox::read_outboxes` answering only what it copied itself.
    #[test]
    fn a_box_is_told_received_at_the_next_pass_whoever_copied_its_request() {
        let f = fixture();
        assert!(pass().is_empty());
        file("q-0d000002", &question_envelope("q-0d000002", "Keep it?"));
        assert_eq!(crate::asks::copy_box(&web_main()), Ok(1));
        assert_eq!(state_of(&f, "q-0d000002"), "", "the copy itself answered");
        assert!(pass().is_empty());
        assert_eq!(
            state_of(&f, "q-0d000002"),
            "received",
            "the pass after another reader's copy did not tell the box"
        );
    }

    /// What the cockpit's Inbox makes of the questions it is shown: the rows waiting on the owner.
    fn waiting_rows() -> Vec<String> {
        crate::queue::decisions(
            crate::asks::shown(questions()),
            vec![],
            vec![],
            &Default::default(),
        )
        .into_iter()
        .map(|r| r.id)
        .collect()
    }

    fn press(id: &str) -> Result<crate::asks::Ask, String> {
        let q = question("web-main", id).expect("skein holds the question");
        crate::asks::answer(&q, &crate::asks::Reply::Answer("Keep it".into()))
    }

    /// **A question that could not be read for a passing reason is read by the next pass, and one that
    /// never will be is refused** (SKEIN-2142). The withdrawal that names the unread one waits with
    /// it. What would make it fail: `boxfile::drop_box_dir` giving every error one meaning (the
    /// question is refused for good), the pass keeping the outbox as read whole, or the withdrawal
    /// judged while what it names is not there yet (refused as naming nothing).
    #[test]
    fn a_question_a_passing_error_kept_from_skein_is_read_by_the_next_pass() {
        let f = fixture();
        let outbox = PathBuf::from(box_outbox_dir("web-main"));
        file("q-0e000011", &question_envelope("q-0e000011", "keep it?"));
        file("q-0e000012", &question_envelope("q-0e000012", "and this?"));
        withdraw("x-0e000011", "q-0e000011");
        std::os::unix::fs::symlink("/dev/null", outbox.join("q-0e000013.json")).unwrap();
        let refused = |id: &str| {
            copies_dir("web-main")
                .join(format!("{id}.refused"))
                .exists()
        };
        for errno in [libc::EMFILE, libc::EIO] {
            crate::boxfile::FAILS.with(|f| f.borrow_mut().insert("q-0e000011.json".into(), errno));
            let failed = pass();
            assert!(
                failed.iter().any(|why| why.contains("q-0e000011.json: ")),
                "{failed:?}"
            );
            assert!(!refused("q-0e000011"), "a passing error refused it");
            assert!(!refused("x-0e000011"), "its withdrawal was refused");
            assert_eq!(waiting_rows(), ["q-0e000012"], "the others wait for nobody");
        }
        assert!(refused("q-0e000013"), "a link is refused at once");
        assert_eq!(pass(), Vec::<String>::new());
        assert_eq!(waiting_rows(), ["q-0e000012"]);
        assert_eq!(state_of(&f, "q-0e000011"), "withdrawn");
    }

    /// **A waiting question the box withdraws leaves the owner's Inbox, its inbox answer reads
    /// `withdrawn`, a press on its card afterwards is refused naming the withdrawal, and its slot is
    /// free again** (SKEIN-1517, slice 4).
    ///
    /// What would make it fail: the copy ignoring `withdraws` (the card stays, the answer goes
    /// through); the end not recorded where the inbox and the list read it (`received` stays, the
    /// list says waiting); the press not checking for the end (it is answered); a withdrawn
    /// question still counted against the limit (the fifth new one is refused).
    #[test]
    fn a_withdrawn_question_leaves_the_inbox_and_a_press_on_it_is_refused() {
        let f = fixture();
        file("q-0e000001", &question_envelope("q-0e000001", "keep it?"));
        assert!(pass().is_empty());
        assert_eq!(waiting_rows(), ["q-0e000001"]);

        withdraw("x-0e000001", "q-0e000001");
        assert!(pass().is_empty());
        assert_eq!(waiting_rows(), Vec::<String>::new(), "the card stayed");
        let shown = crate::asks::shown(questions());
        assert_eq!(
            (shown[0].state.as_str(), shown[0].by.as_str()),
            ("withdrawn", "x-0e000001"),
            "{shown:?}"
        );
        let told = inbox(&f);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(
            (told[0].1.state.as_str(), told[0].1.by.as_deref()),
            ("withdrawn", Some("x-0e000001")),
            "{told:?}"
        );
        let refused = press("q-0e000001").expect_err("a withdrawn question was answered");
        assert!(
            refused.starts_with("web-main withdrew question q-0e000001 at ")
                && refused.ends_with(". Nothing was sent."),
            "{refused}"
        );
        assert_eq!(state_of(&f, "q-0e000001"), "withdrawn");
        assert_eq!(
            crate::asks::stale("web-main", "q-0e000001").map(|e| e.state),
            Some("withdrawn".into())
        );

        for i in 2..=6 {
            let id = format!("q-0e00000{i}");
            file(&id, &question_envelope(&id, "keep it?"));
        }
        assert!(pass().is_empty());
        assert_eq!(
            state_of(&f, "q-0e000006"),
            "received",
            "a withdrawn question kept its slot"
        );
    }

    /// **A question answered before the box's withdrawal is read keeps its answer, and the
    /// withdrawal is answered `refused`, naming what the question was decided as** (SKEIN-1517).
    ///
    /// What would make it fail: a withdrawal taken whatever the question's state (the answer is
    /// replaced by `withdrawn`); the refusal not answered, or not naming the answer.
    #[test]
    fn a_withdrawal_after_the_answer_is_refused_and_the_answer_stands() {
        let f = fixture();
        file("q-0f000001", &question_envelope("q-0f000001", "keep it?"));
        assert!(pass().is_empty());
        press("q-0f000001").expect("answered");
        withdraw("x-0f000001", "q-0f000001");
        assert!(pass().is_empty());

        assert_eq!(state_of(&f, "q-0f000001"), "answered");
        let refusal = inbox(&f)
            .into_iter()
            .find(|(_, a)| a.request == "x-0f000001")
            .map(|(_, a)| a)
            .expect("the withdrawal was not answered");
        assert_eq!(
            (refusal.queue.as_str(), refusal.state.as_str()),
            ("withdraw", "refused")
        );
        let why = refusal.why.unwrap_or_default();
        assert!(
            why.starts_with("question q-0f000001 was already answered at ")
                && why.ends_with(", before skein read your withdrawal"),
            "{why}"
        );
        assert_eq!(crate::outbox::ended("web-main", "q-0f000001"), None);
    }

    /// **A question that supersedes a waiting one takes its card and its slot, the card keeps its
    /// place and shows the old version, and a press on the old card is refused; one that names a
    /// question already answered asks again as a new one** (SKEIN-1517).
    ///
    /// What would make it fail: the supersede counted against the limit (refused at five waiting);
    /// the old one left waiting (two cards); the new one not carrying what it replaced or when the
    /// old card was first asked; a press on the old version answered; a supersede of an answered
    /// question taking its card instead of asking again; one naming no question taken.
    #[test]
    fn a_superseding_question_takes_the_old_card_and_slot() {
        let f = fixture();
        for i in 1..=5 {
            let id = format!("q-1000000{i}");
            file(
                &id,
                &question_envelope(&id, "keep the table?")
                    .replace("10:00:00", &format!("10:00:0{i}")),
            );
        }
        assert!(pass().is_empty());
        supersede("q-10000006", "q-10000001", "keep the fixtures table?");
        assert!(pass().is_empty());

        assert_eq!(
            state_of(&f, "q-10000006"),
            "received",
            "a supersede counted against the limit"
        );
        assert_eq!(state_of(&f, "q-10000001"), "superseded");
        let rows = waiting_rows();
        assert_eq!(rows.len(), 5, "{rows:?}");
        assert!(!rows.contains(&"q-10000001".to_string()), "{rows:?}");
        let new = question("web-main", "q-10000006").unwrap();
        assert_eq!(new.supersedes, "q-10000001");
        assert_eq!(new.since, "2026-12-15T10:00:01Z", "the card lost its place");
        assert!(!new.changed.is_empty());
        assert_eq!(
            new.before.as_ref().map(|b| b.question.as_str()),
            Some("keep the table?")
        );
        let refused = press("q-10000001").expect_err("the old version was answered");
        assert!(
            refused.starts_with("web-main replaced question q-10000001 with q-10000006 at "),
            "{refused}"
        );
        press("q-10000006").expect("the new version is answered");

        supersede("q-10000007", "q-10000006", "keep it after all?");
        supersede("q-10000008", "q-0nothing", "keep it after all?");
        assert!(pass().is_empty());
        assert_eq!(state_of(&f, "q-10000006"), "answered");
        let again = question("web-main", "q-10000007").unwrap();
        assert_eq!(again.supersedes, "", "it took an answered question's card");
        assert_eq!(
            again.again.map(|a| (a.id, a.state)),
            Some(("q-10000006".into(), "answered".into()))
        );
        assert_eq!(state_of(&f, "q-10000007"), "received");
        assert_eq!(state_of(&f, "q-10000008"), "refused");
    }

    /// **A box that writes an envelope again under an id skein already copied is told once, in a
    /// note, that the rewrite changes nothing, and the request's own answer stands** (SKEIN-1907).
    ///
    /// What would make it fail: the rewrite ignored silently (no note); a note on every pass; the
    /// rewrite answered under the request's id (its `received` replaced by a refusal).
    #[test]
    fn a_rewrite_under_a_copied_id_is_told_once_and_its_answer_stands() {
        let f = fixture();
        file("q-11000001", &question_envelope("q-11000001", "keep it?"));
        assert!(pass().is_empty());
        file("q-11000001", &question_envelope("q-11000001", "DROP it?"));
        assert!(pass().is_empty());
        assert!(pass().is_empty());

        let notes: Vec<serde_json::Value> = messages(&f)
            .into_iter()
            .map(|(_, m)| m)
            .filter(|m| m["kind"] != "answer")
            .collect();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(notes[0]["kind"], crate::asks::REWRITTEN_KIND);
        assert_eq!(notes[0]["body"], crate::asks::rewrite_note("q-11000001"));
        assert_eq!(state_of(&f, "q-11000001"), "received");
        assert_eq!(inbox(&f).len(), 1);
        assert_eq!(
            question("web-main", "q-11000001").unwrap().question,
            "keep it?"
        );
    }

    /// **A rewrite skein cannot compare with its copy is not told it changes nothing, and the copy
    /// it cannot read is said** (SKEIN-1949).
    ///
    /// The copies of `q-11000002`, taken, and `q-11000003`, refused, are made unreadable for real,
    /// then the box rewrites both files. Read as different, as they were, the box was told each
    /// rewrite changed nothing and the id marked told, though skein could not compare them. Once
    /// the copies read again, the box is told.
    ///
    /// What would make it fail: an unreadable copy read as a rewrite (a note, and the marker), or
    /// [`unreadable`] not naming each copy, the refused one's included.
    #[test]
    fn a_rewrite_whose_copy_cannot_be_read_is_not_told_and_the_copy_is_said() {
        use std::os::unix::fs::PermissionsExt;
        let f = fixture();
        file("q-11000002", &question_envelope("q-11000002", "keep it?"));
        file("q-11000003", &question_envelope("q-11000003", "  "));
        assert!(pass().is_empty());
        let copy = copies_dir("web-main").join("q-11000002.json");
        let refused = copies_dir("web-main").join("q-11000003.json");
        assert!(copies_dir("web-main").join("q-11000003.refused").exists());
        for path in [&copy, &refused] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
            assert!(
                std::fs::read(path).is_err(),
                "{} is still readable: is this test running as root?",
                path.display()
            );
        }
        file("q-11000002", &question_envelope("q-11000002", "DROP it?"));
        file("q-11000003", &question_envelope("q-11000003", "DROP it?"));
        pass();
        let notes = |f: &Fixture| {
            messages(f)
                .into_iter()
                .filter(|(_, m)| m["kind"] == crate::asks::REWRITTEN_KIND)
                .count()
        };

        assert_eq!(notes(&f), 0, "{:?}", messages(&f));
        for id in ["q-11000002", "q-11000003"] {
            let marker = copies_dir("web-main").join(format!("{id}.rewritten"));
            assert!(!marker.exists(), "{}", marker.display());
        }
        let why = unreadable("web-main", crate::request::is_a_kind);
        assert_eq!(why.len(), 2, "{why:?}");
        for (why, path) in why.iter().zip([&copy, &refused]) {
            assert!(
                why.starts_with(&format!("{}: ", path.display()))
                    && why.contains("Permission denied"),
                "{why:?}"
            );
        }

        for path in [&copy, &refused] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        pass();
        assert_eq!(notes(&f), 2, "{:?}", messages(&f));
        assert!(unreadable("web-main", crate::request::is_a_kind).is_empty());
    }

    /// Move the time a record of skein's says something happened `days` into the past: the `field`
    /// of the JSON file at `path`.
    fn backdate(path: &Path, field: &str, days: i64) {
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        v[field] = (chrono::Utc::now() - chrono::Duration::days(days))
            .to_rfc3339()
            .into();
        std::fs::write(path, v.to_string()).unwrap();
    }

    /// Move a file's modification time `days` into the past.
    fn age_file(path: &Path, days: u64) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(
                std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86400),
            )
            .unwrap();
    }

    /// **Seven days after a request's final answer, the box's file of it is deleted from its outbox;
    /// skein's copy stays, so every answer is still made from it and the id stays taken**
    /// (SKEIN-1907, §5 of `docs/designs/one-outbox.md`).
    ///
    /// Settled eight days ago and deleted: a question answered, a question withdrawn and its
    /// withdrawal, an envelope skein refused. Kept: a question answered six days ago, and one that
    /// is only `received` although skein copied it a month ago.
    ///
    /// What would make it fail: no deletion at all; a `received` question or one answered less
    /// than seven days ago deleted; skein's copy deleted with the box's file (the answer is not put
    /// back once lost, and a file written again under the id is read as a new question).
    #[test]
    fn a_settled_envelope_leaves_the_outbox_after_seven_days_and_its_answer_stays() {
        let f = fixture();
        for id in ["q-13000001", "q-13000002", "q-13000003", "q-13000004"] {
            file(id, &question_envelope(id, "keep it?"));
        }
        file("q-13000005", "{not json");
        assert!(pass().is_empty());
        press("q-13000001").expect("answered");
        press("q-13000002").expect("answered");
        withdraw("x-13000003", "q-13000003");
        assert!(pass().is_empty());

        let days = |id: &str, d: i64| {
            backdate(
                &crate::asks::decision_path("web-main", id).unwrap(),
                "decided",
                d,
            )
        };
        days("q-13000001", 8);
        days("q-13000002", 6);
        let copies = copies_dir("web-main");
        backdate(&copies.join("q-13000003.ended"), "at", 8);
        age_file(&copies.join("q-13000005.refused"), 8);
        age_file(&copies.join("q-13000004.json"), 30);
        let states = |f: &Fixture| -> Vec<(String, String)> {
            let mut s: Vec<_> = inbox(f)
                .into_iter()
                .map(|(_, a)| (a.request, a.state))
                .collect();
            s.sort();
            s
        };
        let before = states(&f);
        assert!(pass().is_empty());

        let mut left: Vec<String> = std::fs::read_dir(box_outbox_dir("web-main"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["q-13000002.json", "q-13000004.json"]);
        assert_eq!(states(&f), before, "an answer changed: {before:?}");

        // A lost answer is still put back, from skein's copy and its records.
        for (name, _) in messages(&f) {
            std::fs::remove_file(crate::state::boxes::inbox(&f.home, "web-main").join(name))
                .unwrap();
        }
        assert_eq!(crate::inbox::keep(&web_main()).1, Vec::<String>::new());
        assert_eq!(states(&f), before, "a lost answer was not put back");

        // The id stays taken: a question written again under it is not a new one.
        file("q-13000001", &question_envelope("q-13000001", "DROP it?"));
        assert!(pass().is_empty());
        assert_eq!(
            question("web-main", "q-13000001").unwrap().question,
            "keep it?"
        );
        assert_eq!(state_of(&f, "q-13000001"), "answered");
    }

    /// **A file whose name cannot be an id leaves the outbox seven days after the box last wrote
    /// it** (SKEIN-1908, §2.2 of `docs/designs/one-outbox.md`). skein never reads it, so no answer settles it.
    ///
    /// Deleted, written eight days ago: `my question.json` (a space), `-q-1.json` (a leading dash)
    /// and `notes.txt` (not `.json`). Kept: `later.txt`, written six days ago; `.q-1.tmp`, where a
    /// tool writes before naming; a directory; and a question with a good name skein still waits
    /// on, although it was written a month ago.
    ///
    /// What would make it fail: no deletion of unnameable files (all three stay); a deletion that
    /// ignores the age, skips no dot or takes a directory (one of the kept four goes).
    #[test]
    fn a_file_named_as_no_id_leaves_the_outbox_seven_days_after_it_was_written() {
        let _f = fixture();
        let outbox = PathBuf::from(box_outbox_dir("web-main"));
        file("q-14000001", &question_envelope("q-14000001", "keep it?"));
        for name in [
            "my question.json",
            "-q-1.json",
            "notes.txt",
            "later.txt",
            ".q-1.tmp",
        ] {
            std::fs::write(outbox.join(name), "{}").unwrap();
        }
        std::fs::create_dir(outbox.join("old")).unwrap();
        for name in [
            "my question.json",
            "-q-1.json",
            "notes.txt",
            ".q-1.tmp",
            "q-14000001.json",
        ] {
            age_file(
                &outbox.join(name),
                if name.starts_with('q') { 30 } else { 8 },
            );
        }
        age_file(&outbox.join("later.txt"), 6);
        std::fs::File::open(outbox.join("old"))
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 86400))
            .unwrap();
        assert!(pass().is_empty());

        let mut left: Vec<String> = std::fs::read_dir(&outbox)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, [".q-1.tmp", "later.txt", "old", "q-14000001.json"]);
    }

    /// **A withdrawal copied while the owner's answer is being written waits for it, and is refused:
    /// the question ends one way, never both** (SKEIN-1517, `docs/designs/one-outbox.md` §4: the decision and the copied
    /// withdrawal are written under the request's lock, and whichever is written first wins).
    ///
    /// The press is held after it has read that the question stands and before it writes, and the
    /// box's withdrawal is copied from another thread in that gap.
    ///
    /// What would make it fail: the press not holding the requests lock across its check and its
    /// write, or the copy not taking it, so the withdrawal is copied in the gap: the question is
    /// then answered and withdrawn at once, and the box is told `withdrawn` for a question the
    /// owner answered.
    #[test]
    fn a_withdrawal_racing_a_press_ends_the_question_one_way() {
        let f = fixture();
        file("q-12000001", &question_envelope("q-12000001", "keep it?"));
        assert!(pass().is_empty());
        let (copying, copier) = std::sync::mpsc::channel();
        let copying = std::sync::Mutex::new(copying);
        *crate::asks::WHILE_DECIDING.lock().unwrap() = Some(std::sync::Arc::new(move || {
            withdraw("x-12000001", "q-12000001");
            let copy = std::thread::spawn(crate::inbox::read_outboxes);
            copying.lock().unwrap().send(copy).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
        }));
        let pressed = press("q-12000001");
        *crate::asks::WHILE_DECIDING.lock().unwrap() = None;
        let copied = copier.try_recv().expect("the hook ran");
        assert!(copied.join().unwrap().is_empty());

        assert!(pressed.is_ok(), "{pressed:?}");
        assert_eq!(
            crate::outbox::ended("web-main", "q-12000001"),
            None,
            "an answered question was also withdrawn"
        );
        assert_eq!(state_of(&f, "q-12000001"), "answered");
        assert_eq!(state_of(&f, "x-12000001"), "refused");
    }

    /// **A copy pass that cannot list where boxes file says so in the log, once per change of
    /// why, not at every tick** (SKEIN-1955).
    ///
    /// The fleet's outbox is made unlistable for real. Read as no boxes, as it was, every pass
    /// (`substrate`'s, `asks`', `diskask`'s, `gitgate`'s) skipped every box filing there and
    /// nothing said so, not even the log. Two passes say it once; once it lists again and fails
    /// again, it is said again.
    ///
    /// What would make it fail: a listing error read as no boxes with nothing said, the line not
    /// naming the directory and the error, said at every pass, or never again after it recovered.
    #[test]
    fn an_outbox_that_cannot_be_listed_is_said_in_the_log_once_per_change() {
        use std::os::unix::fs::PermissionsExt;
        let _f = fixture();
        let root = PathBuf::from(outbox_dir());
        let mut said = Vec::new();
        let mut passes = Vec::new();
        let chmod =
            |mode| std::fs::set_permissions(&root, std::fs::Permissions::from_mode(mode)).unwrap();
        chmod(0o000);
        let listed = std::fs::read_dir(&root).map(|_| ());
        for _ in 0..2 {
            passes.push(filing_boxes_saying(&mut |l| said.push(l)));
        }
        chmod(0o755);
        let after_unlisted = said.len();
        passes.push(filing_boxes_saying(&mut |l| said.push(l)));
        let after_listed = said.len();
        chmod(0o000);
        filing_boxes_saying(&mut |l| said.push(l));
        // Readable again before any assertion, so the temporary directory can be removed.
        chmod(0o755);

        assert!(
            listed.is_err(),
            "{} is still readable: is this test running as root?",
            root.display()
        );
        let names = |p: &Vec<Name>| p.iter().map(|n| n.as_str().to_string()).collect::<Vec<_>>();
        assert!(passes[0].is_empty(), "{:?}", names(&passes[0]));
        assert_eq!(names(&passes[2]), ["web-main"]);
        assert_eq!(after_unlisted, 1, "said once over two passes: {said:?}");
        assert_eq!(after_listed, 1, "said while it listed: {said:?}");
        assert_eq!(said.len(), 2, "not said again after it recovered: {said:?}");
        let head = format!("skein: could not list {}: ", root.display());
        assert!(
            said[0].starts_with(&head) && said[0].contains("Permission denied"),
            "{said:?}"
        );
    }
}

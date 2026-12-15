//! A box's ask for a bigger disk allowance, and the owner's answer (SKEIN-1425).
//!
//! An agent asks with the `skein_request_disk` tool (`src/plugin/bin/skein-mcp`), which files one
//! `disk` envelope in the box's own outbox (`crate::outbox`, SKEIN-1517, slice 6 of
//! `docs/designs/one-outbox.md`): `{size, why}` in its body. The launcher binds that directory,
//! alone, read-write into that box, so **the directory is the identity**, and every field in the
//! envelope is the box's own word. skein reads it once and copies it; the copy is what the Inbox
//! draws and what the owner's press acts on ([`decide`]), so a box that rewrites its file after the
//! owner looked changes nothing.
//!
//! **One open ask per box**: a new ask replaces the one still waiting, whether or not it names it
//! in `supersedes` ([`judge`]), and the old one reads `superseded`. An ask already decided stays
//! decided, and a new one after it is a new question. A box takes a waiting ask back with a
//! `withdraw` envelope; one already decided cannot be taken back, and the withdrawal is refused
//! saying so.
//!
//! **The owner's answer is kept on the host**, in the box's declared state (`fleet::box_declared`),
//! one record per ask ([`decision`]), where no box can write, and it answers the ask whose id it
//! names and no other.
//!
//! **Approve is the box-settings field's own path**, `fleet::set_box_disk_limit`, so it takes effect
//! at once: the allowance is read at every check. The box is told in its read-only inbox, one
//! answer per ask ([`recorded_answers`]: `received`, then `approved` or `denied`, or `withdrawn`,
//! `superseded` or `refused`), which `skein_requests` reads, and in its resource signal
//! (`resource_signal`, `disk_ask`), which the band reads until it reads the inbox.
//!
//! A box started before slice 6 runs the tool it started with, which writes one file, [`ASK_FILE`],
//! into its package drop-box. [`carry_old_ask`] files that ask into the box's outbox as the tool
//! now would, and leaves the file for the old tool to list.

use crate::util::Name;
use serde::{Deserialize, Serialize};

/// The file a box started before slice 6 asks in, in its package drop-box.
pub const ASK_FILE: &str = "disk-allowance";

/// The kind of the envelope a disk ask is filed as (`crate::outbox`).
pub const KIND: &str = "disk";

/// The most a reason may be, in bytes. The owner reads it on one row of the decision inbox; the
/// tool refuses a longer one, and one a box wrote round the tool is refused.
pub const MAX_WHY: usize = 300;

/// Where the owner's answer to one ask is kept, in the box's declared state on the host:
/// `disk-ask.<id>`. Before slice 6 one record, `disk-ask`, held the latest answer alone; it is
/// still read for the ask it names.
const DECISION_FLAG: &str = "disk-ask";

/// One box's ask, as the cockpit is shown it.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    #[serde(default)]
    pub id: String,
    /// The box that asked: the outbox the envelope was found in, never a field of its own.
    #[serde(default, rename = "box")]
    pub box_name: String,
    /// The allowance asked for, as the box wrote it (`20g`).
    #[serde(default)]
    pub size: String,
    /// [`Ask::size`] in MiB, by `fleet::parse_mib`. The host's reading of the box's word.
    #[serde(default)]
    pub mb: u64,
    /// The box's own reason. Rendered escaped, as plain text.
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub asked: String,
    /// `waiting`, `approved` or `denied`: **the owner's answer**, from the host's declared record,
    /// or `covered` when [`settle_covered`] closed it because the allowance was raised some other
    /// way.
    /// Whatever the box wrote is thrown away. It is what was decided, not what the box has now: an
    /// approval stays `approved` after the allowance is lowered, so what is shown comes from
    /// [`shown`].
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub decided: String,
    /// The agent session that asked, from the envelope (`outbox::Envelope::session`). The box's
    /// word, which only this box's own answer turns on. Empty for one that named none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
}

/// The host's record of one answer.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct Decision {
    id: String,
    mb: u64,
    state: String,
    decided: String,
    /// The answer came after the turn or the session that asked had ended
    /// (`transcript::answered_late`, SKEIN-1566), and the box was told so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    late: bool,
}

impl Ask {
    /// Why this ask must not be shown or decided, or `None`.
    pub fn problem(&self) -> Option<String> {
        if !crate::outbox::id_is_nameable(&self.id) {
            return Some(format!("unusable ask id {:?}", self.id));
        }
        if !crate::util::valid_name(&self.box_name) {
            return Some(format!("unusable box name {:?}", self.box_name));
        }
        if self.mb == 0 {
            return Some(format!("{:?} is not a size", self.size));
        }
        let why = self.why.trim();
        if why.is_empty() || why.contains('\n') || why.contains('\r') {
            return Some("a reason that is empty or more than one line".into());
        }
        if why.len() > MAX_WHY {
            return Some(format!("a reason of {} bytes, over {MAX_WHY}", why.len()));
        }
        None
    }
}

pub use crate::state::disk::gb;

/// What `ask` is now, against the allowance skein measures its box against (`allowance_mb`, `None`
/// for the whole disk): the disk noun's one derive (`crate::state::disk`). [`Ask::state`] is the
/// owner's answer and stays `approved` for ever; this is what the box and the Inbox are shown.
pub fn shown(ask: &Ask, allowance_mb: Option<u64>) -> crate::state::disk::Shown {
    use crate::state::disk::{derive, Declared, Observed, Record, Wanted};
    derive(&Record {
        declared: Declared::from_word(&ask.state),
        wanted: Wanted { mb: ask.mb },
        observed: Observed { allowance_mb },
    })
}

/// The decision inbox's line for an ask: `asks for 20 GB disk (now 10 GB, using 12.6 GB)`.
pub fn headline(ask: &Ask, now_mb: u64, using_mb: Option<u64>) -> String {
    match using_mb {
        Some(using) => format!(
            "asks for {} disk (now {}, using {})",
            gb(ask.mb),
            gb(now_mb),
            gb(using)
        ),
        None => format!("asks for {} disk (now {})", gb(ask.mb), gb(now_mb)),
    }
}

// ───────────────────────────── the outbox ─────────────────────────────

/// What a `disk` envelope's body holds.
#[derive(Deserialize)]
struct Body {
    #[serde(default)]
    size: String,
    #[serde(default)]
    why: String,
}

/// The ask a box's `disk` envelope makes, or why skein will not take it.
pub fn ask_of(
    box_name: &str,
    env: &crate::outbox::Envelope,
) -> Result<Ask, crate::outbox::Refusal> {
    let refused = |why: String| crate::outbox::Refusal {
        queue: KIND.into(),
        why,
    };
    if env.kind != KIND {
        return Err(refused(format!("a {} is not a disk ask", env.kind)));
    }
    let body: Body = serde_json::from_value(env.body.clone())
        .map_err(|e| refused(format!("its body is not a disk ask ({e})")))?;
    let ask = Ask {
        id: env.id.clone(),
        box_name: box_name.to_string(),
        mb: crate::fleet::parse_mib(&body.size).unwrap_or(0),
        size: body.size,
        why: body.why,
        asked: env.at.clone(),
        state: String::new(),
        decided: String::new(),
        session: env.session.clone().unwrap_or_default(),
    };
    match ask.problem() {
        Some(why) => Err(refused(why)),
        None => Ok(ask),
    }
}

/// Every disk ask skein copied from this box and took, as its copy says it, with the host's answer
/// over it.
fn copied_asks(box_name: &Name) -> Vec<Ask> {
    let name = box_name.as_str();
    crate::outbox::copied(name)
        .into_iter()
        .filter_map(|c| ask_of(name, &c.envelope).ok())
        .map(|a| decided_over(box_name, a))
        .collect()
}

/// Ask `id` of this box, as skein's copy says it, or `None` when skein took no disk ask by that id.
fn copied_ask(box_name: &Name, id: &str) -> Option<Ask> {
    copied_asks(box_name).into_iter().find(|a| a.id == id)
}

/// The host's answer to ask `id`, or none. An unreadable record reads as none: the ask shows
/// again, and pressing a button is [`decide`], which refuses a second answer only by this same
/// read, so a record is written once and never over.
fn decision(box_name: &Name, id: &str) -> Option<Decision> {
    if !crate::outbox::id_is_nameable(id) {
        return None;
    }
    let read = |flag: &str| -> Option<Decision> {
        serde_json::from_str(&crate::fleet::declared_read(box_name, flag)?).ok()
    };
    read(&format!("{DECISION_FLAG}.{id}")).or_else(|| read(DECISION_FLAG).filter(|d| d.id == id))
}

/// What a second answer to disk ask `id` is told (`mailbox::answered_first`): `approved` or
/// `denied`, and when.
pub fn first_answer(box_name: &str, id: &str) -> Option<String> {
    let d = decision(&Name::new(box_name)?, id)?;
    Some(crate::mailbox::answered_first(
        box_name, "disk ask", &d.state, &d.decided,
    ))
}

/// The refusal of an answer that came second: what the first said, and when; `state` when skein
/// has no record of it to read.
fn answered_first(name: &Name, id: &str, state: &str) -> String {
    first_answer(name.as_str(), id)
        .unwrap_or_else(|| format!("this ask is already {state}; an ask is decided once"))
}

/// The host's answer over an ask, for the one id it names. What the box wrote is never read here.
fn decided_over(box_name: &Name, mut ask: Ask) -> Ask {
    match decision(box_name, &ask.id) {
        Some(d) => {
            ask.state = d.state;
            ask.decided = d.decided;
        }
        None => {
            ask.state = "waiting".into();
            ask.decided = String::new();
        }
    }
    ask
}

/// This box's ask that waits for the owner: taken, not decided, and not withdrawn or replaced.
/// [`judge`] ends the waiting one whenever it takes a new one, so there is one at most.
fn waiting(box_name: &Name) -> Option<Ask> {
    copied_asks(box_name)
        .into_iter()
        .filter(|a| a.state == "waiting")
        .filter(|a| crate::outbox::ended(box_name.as_str(), &a.id).is_none())
        .max_by(|a, b| a.asked.cmp(&b.asked).then(a.id.cmp(&b.id)))
}

/// Whether this module judges `env`: a disk ask, or a withdrawal of one skein holds.
pub fn reads(box_name: &str, env: &crate::outbox::Envelope) -> bool {
    match env.kind.as_str() {
        KIND => true,
        "withdraw" => env
            .withdraws
            .as_deref()
            .and_then(|t| crate::outbox::kind_of(box_name, t))
            .is_some_and(|k| k == KIND),
        _ => false,
    }
}

/// **The judge of a disk envelope, or of a withdrawal of one** (SKEIN-1517, slice 6), under the
/// box's copy lock.
///
/// An ask is taken when it reads as one, and it replaces the ask still waiting, if there is one,
/// whatever its `supersedes` names: a box has one open ask ([`crate::outbox::Take::Supersedes`]).
/// A `supersedes` that names no disk ask skein holds from this box is refused, as for a question.
/// A withdrawal is taken while the ask still waits, and refused, naming what became of it, once it
/// is decided or ended.
pub fn judge(
    box_name: &str,
    env: &crate::outbox::Envelope,
) -> Result<crate::outbox::Take, crate::outbox::Refusal> {
    use crate::outbox::{Refusal, Take};
    let name = Name::new(box_name).ok_or_else(|| Refusal {
        queue: KIND.into(),
        why: format!("unusable box name {box_name:?}"),
    })?;
    if env.kind == "withdraw" {
        let target = env.withdraws.as_deref().unwrap_or_default();
        let refused = |why: String| {
            Err(Refusal {
                queue: "withdraw".into(),
                why,
            })
        };
        if let Some(d) = decision(&name, target) {
            return refused(format!(
                "disk ask {target} was already {} at {}, before skein read your withdrawal; an \
                 answered disk ask cannot be taken back",
                d.state,
                crate::mailbox::stamp_of(&d.decided)
            ));
        }
        return match crate::outbox::ended(box_name, target) {
            Some(e) if e.by == env.id => Ok(Take::EndsWhatItNames),
            Some(e) if e.state == "superseded" => refused(format!(
                "disk ask {target} was already replaced by {}; withdraw that one instead",
                e.by
            )),
            Some(e) => refused(format!(
                "disk ask {target} was already withdrawn by {} at {}",
                e.by,
                crate::mailbox::stamp_of(&e.at)
            )),
            None => {
                #[cfg(test)]
                if let Some(hook) = WHILE_WITHDRAWING.lock().unwrap().as_ref() {
                    hook();
                }
                Ok(Take::EndsWhatItNames)
            }
        };
    }
    ask_of(box_name, env)?;
    if let Some(old) = &env.supersedes {
        if crate::outbox::kind_of(box_name, old).as_deref() != Some(KIND) {
            return Err(Refusal {
                queue: KIND.into(),
                why: format!("it supersedes {old}, which is not a disk ask skein has from you"),
            });
        }
    }
    Ok(match waiting(&name).filter(|w| w.id != env.id) {
        Some(w) if env.supersedes.as_deref() == Some(w.id.as_str()) => Take::EndsWhatItNames,
        Some(w) => Take::Supersedes(w.id),
        None => Take::New,
    })
}

/// For tests: run under the box's copy lock once [`judge`] has read that the ask a withdrawal
/// names still waits, before the withdrawal is written, where a press at the same moment would
/// fall.
#[cfg(test)]
pub(crate) static WHILE_WITHDRAWING: std::sync::Mutex<Option<Box<dyn Fn() + Send>>> =
    std::sync::Mutex::new(None);

/// For tests: run under the same lock once [`decide`] has read that the ask still waits, before it
/// writes anything, where a withdrawal copied at the same moment would fall.
#[cfg(test)]
pub(crate) static WHILE_DECIDING: std::sync::Mutex<Option<Box<dyn Fn() + Send>>> =
    std::sync::Mutex::new(None);

/// When a disk envelope's ask has its final answer: when the owner answered it, or when the box
/// withdrew or replaced it. `None` while it may still be answered.
pub fn settled(box_name: &str, env: &crate::outbox::Envelope) -> Option<String> {
    (env.kind == KIND).then_some(())?;
    let name = Name::new(box_name)?;
    decision(&name, &env.id)
        .map(|d| d.decided)
        .or_else(|| crate::outbox::ended(box_name, &env.id).map(|e| e.at))
}

/// The answer this box's inbox should hold for each disk ask skein copied from it, each with when
/// (SKEIN-1517): `approved` or `denied` from the owner's record, `withdrawn` or `superseded` once the
/// box ended it, `received` until then. An answer recorded before slice 6, for an ask that was
/// never in the outbox, is kept too. `crate::inbox` keeps the inbox equal to this.
pub fn recorded_answers(box_name: &Name) -> Vec<(crate::mailbox::Answers, String)> {
    let name = box_name.as_str();
    let mut out = Vec::new();
    let mut ids = std::collections::HashSet::new();
    for c in crate::outbox::copied(name) {
        let Ok(ask) = ask_of(name, &c.envelope) else {
            continue;
        };
        let id = c.envelope.id;
        ids.insert(id.clone());
        let (fields, at) = match (decision(box_name, &id), crate::outbox::ended(name, &id)) {
            (Some(d), _) if matches!(d.state.as_str(), "approved" | "denied" | "covered") => {
                (told(&ask, &d.state, d.late), d.decided)
            }
            (_, Some(e)) => (
                crate::mailbox::Answers {
                    by: Some(e.by),
                    ..crate::mailbox::answers_to(KIND, &id, &e.state)
                },
                e.at,
            ),
            _ => (crate::mailbox::answers_to(KIND, &id, "received"), c.copied),
        };
        out.push((fields, crate::mailbox::stamp_of(&at)));
    }
    let before = crate::fleet::declared_read(box_name, DECISION_FLAG)
        .and_then(|raw| serde_json::from_str::<Decision>(&raw).ok())
        .filter(|d| crate::outbox::id_is_nameable(&d.id) && !ids.contains(&d.id))
        .filter(|d| matches!(d.state.as_str(), "approved" | "denied"));
    out.extend(before.map(|d| {
        (
            crate::mailbox::answers_to(KIND, &d.id, &d.state),
            crate::mailbox::stamp_of(&d.decided),
        )
    }));
    out
}

/// What a disk ask asked for, as its answers quote it (SKEIN-1566): the allowance, as the box wrote
/// it, so an answer read by a session that never saw the ask still says what it answers.
pub fn asked_for(ask: &Ask) -> String {
    crate::mailbox::one_line_cut(&format!("a disk allowance of {}", ask.size))
}

/// The answer the box is told of the owner's decision on `ask` in `state`: what it asked for,
/// quoted, and whether the decision came `late`. [`decide`] and [`recorded_answers`] both make it
/// here, so the pass that keeps an inbox finds the answer a decision sent and never tells it twice.
fn told(ask: &Ask, state: &str, late: bool) -> crate::mailbox::Answers {
    crate::mailbox::Answers {
        question: Some(asked_for(ask)),
        late,
        ..crate::mailbox::answers_to(KIND, &ask.id, state)
    }
}

/// Copy what is new in every outbox, disk asks and their withdrawals alone, first carrying what a
/// box started before slice 6 asked the old way. Every other envelope is left for the pass that
/// judges every kind (`inbox::copy_box`); this one is for the Inbox and the owner's press, which
/// want an ask filed since skein's last pass now.
pub fn copy_every_box() {
    // A box whose only queue is its package drop-box, where a box started before slice 6 asks.
    let old = [
        crate::asks::requests_dir(),
        crate::substrate::requests_dir(),
    ];
    for name in crate::outbox::filing_boxes(&old) {
        if let Err(e) = copy_box(&name) {
            eprintln!("skein: {name}'s disk asks were not read: {e}");
        }
    }
}

fn copy_box(name: &Name) -> Result<usize, String> {
    carry_old_ask(name);
    let n = name.as_str();
    crate::outbox::copy_box(name, |env| match reads(n, env) {
        true => judge(n, env),
        false => Ok(crate::outbox::Take::NotMine),
    })
    .map(|p| p.copied)
}

/// The ask a box started before slice 6 wrote into its package drop-box.
#[derive(Deserialize)]
struct Old {
    #[serde(default)]
    id: String,
    #[serde(default)]
    size: String,
    #[serde(default)]
    why: String,
    #[serde(default)]
    asked: String,
}

/// **The one-time move of a running box's disk ask from its package drop-box into its outbox**
/// (SKEIN-1517, slice 6).
///
/// A box started before slice 6 runs the tool it started with, which writes its ask as one file,
/// [`ASK_FILE`], in its package drop-box, a new ask over the old one. The ask there is filed into
/// the box's outbox as the envelope the tool now writes, once: an id skein already holds is not
/// filed again. The file is left where it is, for the old tool's `skein_requests` to list. Read
/// through `boxfile::read_in`, so a link, a FIFO or an oversized file in its place is never read.
pub fn carry_old_ask(box_name: &Name) {
    let dir = crate::substrate::box_requests_dir(box_name.as_str());
    let Ok(text) = crate::boxfile::read_in(
        std::path::Path::new(&dir),
        ASK_FILE,
        crate::boxfile::DROP_BOX_CAP,
    ) else {
        return;
    };
    let Ok(old) = serde_json::from_str::<Old>(&text) else {
        return;
    };
    let copies = crate::outbox::copies_dir(box_name.as_str());
    if !crate::outbox::id_is_nameable(&old.id)
        || copies.join(format!("{}.json", old.id)).exists()
        || copies.join(format!("{}.refused", old.id)).exists()
    {
        return;
    }
    let envelope = serde_json::json!({
        "schema": crate::outbox::SCHEMA, "id": old.id, "kind": KIND, "at": old.asked,
        "body": {"size": old.size, "why": old.why},
    });
    let filed = serde_json::to_vec(&envelope)
        .map_err(|e| e.to_string())
        .and_then(|bytes| crate::outbox::file_for(box_name, &old.id, &bytes));
    if let Err(e) = filed {
        eprintln!(
            "skein: disk ask {} of {box_name} stays in its old queue: {e}",
            old.id
        );
    }
}

// ───────────────────────────── the queue ─────────────────────────────

/// This box's ask as the cockpit and its signal file show it: the one waiting, or else the one the
/// owner answered last. `None` when it has none.
///
/// Read off skein's copies, which [`copy_every_box`] and `inbox::copy_box` keep. The name is minted
/// here because this is where it enters: [`list`] reads it off a directory skein keeps per box.
pub fn for_box(box_name: &str) -> Option<Ask> {
    let name = Name::new(box_name)?;
    let asks = copied_asks(&name);
    waiting(&name).or_else(|| {
        asks.into_iter()
            .filter(|a| a.state != "waiting")
            .max_by(|a, b| a.decided.cmp(&b.decided).then(a.id.cmp(&b.id)))
    })
}

/// Every box's ask, oldest first: one per box at most. The outboxes are copied first, so an ask
/// filed since skein's last pass is listed now.
pub fn list(sandbox: &str) -> Result<Vec<Ask>, String> {
    crate::place::standing_in(sandbox)?;
    copy_every_box();
    let mut out: Vec<Ask> = crate::outbox::copied_boxes()
        .iter()
        .filter_map(|name| for_box(name.as_str()))
        .collect();
    out.sort_by(|a, b| a.asked.cmp(&b.asked).then(a.box_name.cmp(&b.box_name)));
    Ok(out)
}

/// Every ask in the fleet, for the cockpit. An unreachable sandbox reads as none, as the other
/// queues do.
pub fn fleet_asks() -> Vec<Ask> {
    list(&crate::place::fleet_sandbox()).unwrap_or_default()
}

/// Each ask with the two figures its inbox row prints: the allowance its box has now, `None` for
/// the whole disk, and what it holds, `None` when the disk walk has no figure for it. The walk is
/// the board's own five-minute figure (`fleet::fleet_disk_usage`), and is asked only when there is
/// an ask.
pub fn with_figures(asks: Vec<Ask>) -> Vec<(Ask, Option<u64>, Option<u64>)> {
    if asks.is_empty() {
        return Vec::new();
    }
    let usage = crate::fleet::fleet_disk_usage();
    asks.into_iter()
        .map(|a| {
            // Each ask came through `for_box`, which minted its name; one that did not would have no
            // allowance to read.
            let now = Name::new(&a.box_name).and_then(|name| crate::fleet::box_disk_limit(&name));
            let using = usage.get(&a.box_name).copied();
            (a, now, using)
        })
        .collect()
}

/// Whether an ask is one the owner can be asked: still waiting, and more than the allowance the
/// box has now. An ask for no more than it has, or by a box allowed the whole disk, raises nothing.
pub fn open_above(ask: &Ask, now_mb: Option<u64>) -> bool {
    shown(ask, now_mb).status == "waiting"
}

/// Approve or deny **the ask the owner was looking at**, once.
///
/// `rendered` carries the box, the id and the size in MiB the page drew, and is checked against
/// skein's copy of that ask, never the box's file: a box can rewrite its file between the render
/// and the press, and what is approved must be what was seen. The box's outbox is copied first, so
/// a withdrawal or a new ask it filed is read, and the check and the record are written under the
/// lock a withdrawal is copied under, so of the two the first wins and the other is refused (§4 of
/// `docs/designs/one-outbox.md`).
///
/// An approval sets the allowance first, through the box-settings field's path, so a record never
/// says approved over an allowance that did not change; then the record, then the inbox answer, so
/// a lost answer leaves the box reading its ask as received, the direction that is not a lie, until
/// `crate::inbox` writes it from the record.
pub fn decide(rendered: &Ask, approve: bool) -> Result<Ask, String> {
    let name = Name::checked(&rendered.box_name)?;
    if let Err(e) = copy_box(&name) {
        eprintln!("skein: {name}'s disk asks were not read: {e}");
    }
    crate::outbox::with_requests_lock(&name, || decide_locked(&name, rendered, approve))
}

/// [`decide`], under the box's copy lock.
fn decide_locked(name: &Name, rendered: &Ask, approve: bool) -> Result<Ask, String> {
    let current = copied_ask(name, &rendered.id)
        .ok_or_else(|| format!("{name} has no disk ask {}", rendered.id))?;
    if current.state != "waiting" {
        return Err(answered_first(name, &current.id, &current.state));
    }
    if let Some(e) = crate::outbox::ended(name.as_str(), &current.id) {
        return Err(match e.state.as_str() {
            "withdrawn" => format!(
                "{name} withdrew this ask at {}. Nothing was changed.",
                crate::mailbox::stamp_of(&e.at)
            ),
            _ => format!(
                "{name} replaced this ask with {} at {}. Look at it again.",
                e.by,
                crate::mailbox::stamp_of(&e.at)
            ),
        });
    }
    if current.mb != rendered.mb {
        return Err(format!(
            "{name}'s ask has changed since this page drew it. Look at it again."
        ));
    }
    #[cfg(test)]
    if let Some(hook) = WHILE_DECIDING.lock().unwrap().as_ref() {
        hook();
    }
    let state = if approve {
        let now = crate::fleet::box_disk_limit(name);
        if shown(&current, now).status != "waiting" {
            return Err(format!(
                "{} would not raise {name}'s allowance, so there is nothing to approve",
                gb(current.mb),
            ));
        }
        crate::fleet::set_box_disk_limit(name, Some(&format!("{}m", current.mb)))?;
        "approved"
    } else {
        "denied"
    };
    let record = Decision {
        id: current.id.clone(),
        mb: current.mb,
        state: state.into(),
        decided: chrono::Utc::now().to_rfc3339(),
        late: crate::transcript::answered_late(name.as_str(), &current.asked, &current.session),
    };
    let body = serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?;
    // The record and its answer under the box's inbox lock (`mailbox::with_inbox_lock`).
    crate::mailbox::with_inbox_lock(name.as_str(), || {
        // **The commit is the exclusive create** (SKEIN-1564). An approval sets the allowance
        // first, on purpose, and what keeps a second answer from setting it is the read under this
        // box's requests lock above; the create is what makes a second answer impossible to record.
        let flag = format!("{DECISION_FLAG}.{}", current.id);
        if !crate::fleet::declared_write_once(name, &flag, &body)? {
            return Err(answered_first(name, &current.id, "answered"));
        }
        if let Err(e) = crate::mailbox::send_fields(
            name.as_str(),
            &told(&current, state, record.late),
            &record.decided,
        ) {
            eprintln!(
                "skein: the answer to disk ask {} did not reach {name}'s inbox: {e}",
                current.id
            );
        }
        Ok(())
    })?;
    let mut done = current;
    done.state = record.state;
    done.decided = record.decided;
    Ok(done)
}

/// **The disk noun's reconcile pass: an ask the allowance now covers, closed** (SKEIN-1516).
///
/// An ask waits for the owner's press. When the owner gives the box more in its settings instead,
/// or raises the fleet's default, the ask is met but nothing answers it: its row leaves the Inbox
/// ([`open_above`]), so no press can come, and the host's record goes on saying `waiting`. Before
/// this pass that word hid three things: the box's inbox said `received` for ever, the envelope
/// never settled so its outbox kept it, and if the allowance went down again the old ask came
/// back to the owner as if new. This records the ask `covered`, once, under the same locks and
/// the same exclusive create as the owner's press ([`decide`]), so of a press and this pass the
/// first wins, and tells the box. One line for each ask it closed.
pub fn settle_covered(sandbox: &str) -> Result<Vec<String>, String> {
    let mut closed = Vec::new();
    let mut failed = Vec::new();
    for ask in list(sandbox)? {
        if ask.state != "waiting" {
            continue;
        }
        let Ok(name) = Name::checked(&ask.box_name) else {
            continue;
        };
        if shown(&ask, crate::fleet::box_disk_limit(&name)).status != "covered" {
            continue;
        }
        match crate::outbox::with_requests_lock(&name, || cover_locked(&name, &ask.id)) {
            Ok(Some(line)) => closed.push(line),
            Ok(None) => {}
            Err(e) => failed.push(format!("{name}'s disk ask {}: {e}", ask.id)),
        }
    }
    match failed.is_empty() {
        true => Ok(closed),
        false => Err(failed.join("; ")),
    }
}

/// [`settle_covered`] for one ask, under the box's copy lock: read again, and recorded only if it
/// still waits and the allowance still covers it.
fn cover_locked(name: &Name, id: &str) -> Result<Option<String>, String> {
    let Some(current) = copied_ask(name, id) else {
        return Ok(None);
    };
    if current.state != "waiting" || crate::outbox::ended(name.as_str(), id).is_some() {
        return Ok(None);
    }
    let now = crate::fleet::box_disk_limit(name);
    if shown(&current, now).status != "covered" {
        return Ok(None);
    }
    let record = Decision {
        id: current.id.clone(),
        mb: current.mb,
        state: "covered".into(),
        decided: chrono::Utc::now().to_rfc3339(),
        late: crate::transcript::answered_late(name.as_str(), &current.asked, &current.session),
    };
    let body = serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?;
    crate::mailbox::with_inbox_lock(name.as_str(), || {
        let flag = format!("{DECISION_FLAG}.{}", current.id);
        if !crate::fleet::declared_write_once(name, &flag, &body)? {
            return Ok(None);
        }
        if let Err(e) = crate::mailbox::send_fields(
            name.as_str(),
            &told(&current, "covered", record.late),
            &record.decided,
        ) {
            eprintln!(
                "skein: the answer to disk ask {} did not reach {name}'s inbox: {e}",
                current.id
            );
        }
        let allowance = now.map(gb).unwrap_or_else(|| "the whole disk".into());
        Ok(Some(format!(
            "{name}'s disk ask {} for {} is closed: its allowance is {allowance}, which covers it",
            current.id,
            gb(current.mb)
        )))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// File `body` as `box_name`'s ask, a `disk` envelope in its outbox the way the tool writes it,
    /// every field but `size` and `why` too, and run the copy pass that reads it.
    fn plant(box_name: &str, body: serde_json::Value) {
        let name = Name::new(box_name).unwrap();
        let id = body["id"].as_str().unwrap().to_string();
        let mut inner = body.clone();
        inner.as_object_mut().unwrap().remove("id");
        let envelope = serde_json::json!({"schema": 1, "id": id, "kind": KIND,
                                          "at": body["asked"], "body": inner});
        assert!(crate::outbox::file_for(&name, &id, envelope.to_string().as_bytes()).unwrap());
        copy_box(&name).unwrap();
    }

    fn asked(id: &str, size: &str) -> serde_json::Value {
        serde_json::json!({"id": id, "size": size, "why": "the index is 14G",
                           "asked": "2026-10-31T10:00:00Z"})
    }

    fn rendered(box_name: &str, id: &str, mb: u64) -> Ask {
        Ask {
            id: id.into(),
            box_name: box_name.into(),
            mb,
            ..Default::default()
        }
    }

    /// **Approve changes the allowance at once, through the settings field's path, and the box is
    /// told; a second press is refused.**
    ///
    /// What would make it fail: `decide` recording without calling `set_box_disk_limit`, the inbox
    /// line in other words than `disk request <id>, approved`, or a decided ask decided again.
    #[test]
    fn approving_raises_the_allowance_and_tells_the_box() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        plant("web-main", asked("d-0000aaaa", "20g"));
        assert_eq!(
            crate::fleet::box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
            Some(10 * 1024)
        );

        let done = decide(&rendered("web-main", "d-0000aaaa", 20 * 1024), true).expect("approved");
        assert_eq!(done.state, "approved");
        assert_eq!(
            crate::fleet::box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
            Some(20 * 1024)
        );
        assert_eq!(for_box("web-main").unwrap().state, "approved");
        let inbox = crate::mailbox::owner_inbox(&crate::util::Name::new("web-main").unwrap());
        let said: Vec<String> = std::fs::read_dir(&inbox)
            .unwrap()
            .flatten()
            .map(|e| {
                crate::mailbox::told(
                    &serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap(),
                )
            })
            .collect();
        assert!(
            said.iter()
                .any(|m| m == "disk request d-0000aaaa \"a disk allowance of 20g\", approved"),
            "{said:?}"
        );
        assert!(decide(&rendered("web-main", "d-0000aaaa", 20 * 1024), true).is_err());
    }

    /// **An ask the allowance was raised to cover some other way is closed, once, and the box is
    /// told** (SKEIN-1516): the disk noun's reconcile pass.
    ///
    /// The owner gives the box 20 GB in its settings rather than pressing the ask's button. Before
    /// [`settle_covered`] the ask went on reading `waiting` and the box's inbox `received`, with
    /// no row left for the owner to press, and an ask the allowance does not cover is left alone.
    ///
    /// What would make it fail: a pass that closes nothing, one that closes an ask the allowance
    /// does not cover, a record other than `covered`, no answer in the box's inbox, or a second
    /// pass that closes the same ask again.
    #[test]
    fn an_ask_the_allowance_now_covers_is_closed_and_the_box_told() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        std::fs::write(
            home.join("config.json"),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();
        plant("web-main", asked("d-0000cccc", "20g"));
        plant("api-main", asked("d-0000dddd", "40g"));
        let sandbox = crate::place::fleet_sandbox();

        assert_eq!(
            settle_covered(&sandbox),
            Ok(Vec::new()),
            "nothing is covered yet"
        );
        assert_eq!(for_box("web-main").unwrap().state, "waiting");

        let web = Name::new("web-main").unwrap();
        crate::fleet::set_box_disk_limit(&web, Some("20g")).unwrap();
        crate::fleet::set_box_disk_limit(&Name::new("api-main").unwrap(), Some("30g")).unwrap();
        let closed = settle_covered(&sandbox).unwrap();
        assert_eq!(
            closed,
            vec!["web-main's disk ask d-0000cccc for 20 GB is closed: its allowance is 20 GB, which \
                  covers it"
                .to_string()],
        );
        assert_eq!(for_box("web-main").unwrap().state, "covered");
        assert_eq!(
            for_box("api-main").unwrap().state,
            "waiting",
            "30 GB does not cover 40 GB"
        );
        let answers: Vec<String> = recorded_answers(&web)
            .into_iter()
            .map(|(a, _)| a.state)
            .collect();
        assert_eq!(answers, vec!["covered".to_string()]);
        let said: Vec<String> = std::fs::read_dir(crate::mailbox::owner_inbox(&web))
            .unwrap()
            .flatten()
            .map(|e| {
                crate::mailbox::told(
                    &serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap(),
                )
            })
            .collect();
        assert!(
            said.iter()
                .any(|m| m == "disk request d-0000cccc \"a disk allowance of 20g\", covered"),
            "{said:?}"
        );
        assert_eq!(settle_covered(&sandbox), Ok(Vec::new()), "closed once");
        assert!(
            decide(&rendered("web-main", "d-0000cccc", 20 * 1024), false).is_err(),
            "a covered ask is not answered again"
        );
    }

    /// **Deny changes nothing but the record, and the box is told.**
    ///
    /// What would make it fail: a denial that sets the allowance, or one recorded as anything but
    /// `denied`.
    #[test]
    fn denying_leaves_the_allowance_and_tells_the_box() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        plant("web-main", asked("d-0000bbbb", "20g"));
        let done = decide(&rendered("web-main", "d-0000bbbb", 20 * 1024), false).expect("denied");
        assert_eq!(done.state, "denied");
        assert_eq!(
            crate::fleet::box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
            Some(10 * 1024)
        );
        assert_eq!(for_box("web-main").unwrap().state, "denied");
    }

    /// **A new ask replaces the old one, and the old one's answer is not the new one's.** And the
    /// owner's press acts only on the ask the page drew. A box has one open ask: a new one filed
    /// while one waits replaces it without naming it in `supersedes` (SKEIN-1517, slice 6), the old
    /// one reads `superseded` in the box's inbox, and a press on it is refused.
    ///
    /// What would make it fail: `decided_over` applying a record whatever id it names, `decide` not
    /// comparing the id and the size with skein's copy, or `judge` taking a new ask as
    /// [`crate::outbox::Take::New`] while another waits (two asks wait, and the old one can be
    /// approved).
    #[test]
    fn a_new_ask_replaces_the_old_and_is_asked_afresh() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        plant("web-main", asked("d-0000cccc", "15g"));
        decide(&rendered("web-main", "d-0000cccc", 15 * 1024), false).expect("denied");
        plant("web-main", asked("d-0000dddd", "20g"));
        let now = for_box("web-main").unwrap();
        assert_eq!(
            (now.id.as_str(), now.state.as_str()),
            ("d-0000dddd", "waiting")
        );
        assert!(
            decide(&rendered("web-main", "d-0000cccc", 15 * 1024), true).is_err(),
            "the replaced ask was approved"
        );
        assert!(
            decide(&rendered("web-main", "d-0000dddd", 15 * 1024), true).is_err(),
            "approved a size the page did not draw"
        );
        assert_eq!(
            crate::fleet::box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
            Some(10 * 1024)
        );

        // One open ask: a new one while d-0000dddd waits replaces it, unnamed.
        let mut later = asked("d-0000eeee", "25g");
        later["asked"] = "2026-10-31T10:05:00Z".into();
        plant("web-main", later);
        let now = for_box("web-main").unwrap();
        assert_eq!(
            (now.id.as_str(), now.state.as_str()),
            ("d-0000eeee", "waiting")
        );
        let name = Name::new("web-main").unwrap();
        let told = recorded_answers(&name);
        let of = |id: &str| {
            told.iter()
                .find(|(a, _)| a.request == id)
                .map(|(a, _)| (a.state.clone(), a.by.clone()))
        };
        assert_eq!(
            of("d-0000dddd"),
            Some(("superseded".into(), Some("d-0000eeee".into()))),
            "{told:?}"
        );
        assert_eq!(of("d-0000cccc"), Some(("denied".into(), None)));
        assert_eq!(of("d-0000eeee"), Some(("received".into(), None)));
        let refused = decide(&rendered("web-main", "d-0000dddd", 20 * 1024), true)
            .expect_err("the replaced ask was approved");
        assert!(
            refused.starts_with("web-main replaced this ask with d-0000eeee at "),
            "{refused}"
        );
        assert_eq!(
            crate::fleet::box_disk_limit(&name),
            Some(10 * 1024),
            "the replaced ask raised the allowance"
        );
    }

    /// **A size that is not a size is never shown, and an ask for no more than the box has is not
    /// one the owner is asked.**
    ///
    /// What would make it fail: `problem` not refusing `mb == 0`, or `open_above` letting through an
    /// ask at or below the allowance, or one from a box allowed the whole disk.
    #[test]
    fn a_bad_size_is_not_shown_and_a_smaller_one_is_not_asked() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        plant("web-main", asked("d-0000e0e0", "plenty"));
        assert_eq!(for_box("web-main"), None);
        plant("web-main", asked("d-0000eeee", "8g"));
        let small = for_box("web-main").unwrap();
        assert!(!open_above(&small, Some(10 * 1024)));
        assert!(decide(&rendered("web-main", "d-0000eeee", 8 * 1024), true).is_err());
        plant("web-main", asked("d-0000ffff", "20g"));
        let big = for_box("web-main").unwrap();
        assert!(open_above(&big, Some(10 * 1024)));
        assert!(
            !open_above(&big, None),
            "a box allowed everything was asked"
        );
    }

    /// **A box's own `state` is thrown away**: an ask whose envelope says `approved` or `denied`,
    /// with no host record, reads as waiting and is a row in the decision inbox.
    ///
    /// What would make it fail: `decided_over`'s `None` arm keeping the file's `state` — the ask
    /// then reads as decided and `open_above` drops it from the inbox.
    #[test]
    fn a_box_that_says_its_own_ask_is_decided_still_waits() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        for (claimed, id) in [("approved", "d-0000abab"), ("denied", "d-0000baba")] {
            let mut body = asked(id, "20g");
            body["state"] = claimed.into();
            body["decided"] = "2026-10-31T10:01:00Z".into();
            plant("web-main", body);
            let ask = for_box("web-main").expect("the box's ask");
            assert_eq!(
                (ask.state.as_str(), ask.decided.as_str()),
                ("waiting", ""),
                "a box's own {claimed:?} was believed"
            );
            let now = crate::fleet::box_disk_limit(&crate::util::Name::new("web-main").unwrap());
            // The inbox's own filter (`queue::disk_decisions`).
            assert!(
                open_above(&ask, now),
                "a box that says {claimed:?} left the inbox"
            );
        }
    }

    /// **A waiting ask is taken back by a withdrawal, and an answered one is not** (§4 of
    /// `docs/designs/one-outbox.md`): the waiting one reads `withdrawn` in the box's inbox and the
    /// owner's press on it is refused, naming the withdrawal; a withdrawal of an approved ask is
    /// refused, saying the allowance stands.
    ///
    /// What would make it fail: `reads` not taking a withdrawal of a disk ask (this kind's pass
    /// leaves it uncopied), `judge` taking a withdrawal of a decided ask, or `decide_locked` not
    /// reading the end.
    #[test]
    fn a_waiting_ask_is_withdrawn_and_an_answered_one_is_not() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        let name = Name::new("web-main").unwrap();
        let withdraw = |wid: &str, target: &str| {
            let envelope = serde_json::json!({"schema": 1, "id": wid, "kind": "withdraw",
                                              "at": "2026-10-31T10:09:00Z", "withdraws": target});
            crate::outbox::file_for(&name, wid, envelope.to_string().as_bytes()).unwrap();
            copy_box(&name).unwrap();
        };
        plant("web-main", asked("d-0000a1a1", "20g"));
        withdraw("x-0000a1a1", "d-0000a1a1");
        let told = recorded_answers(&name);
        assert_eq!(
            told.iter()
                .find(|(a, _)| a.request == "d-0000a1a1")
                .map(|(a, _)| (a.state.as_str(), a.by.as_deref())),
            Some(("withdrawn", Some("x-0000a1a1"))),
            "{told:?}"
        );
        assert_eq!(for_box("web-main"), None, "a withdrawn ask is still shown");
        let refused = decide(&rendered("web-main", "d-0000a1a1", 20 * 1024), true)
            .expect_err("a withdrawn ask was approved");
        assert!(
            refused.starts_with("web-main withdrew this ask at "),
            "{refused}"
        );

        plant("web-main", asked("d-0000b2b2", "20g"));
        decide(&rendered("web-main", "d-0000b2b2", 20 * 1024), true).expect("approved");
        withdraw("x-0000b2b2", "d-0000b2b2");
        let why = crate::outbox::refused("web-main")
            .into_iter()
            .find(|(id, _, _)| id == "x-0000b2b2")
            .map(|(_, r, _)| (r.queue, r.why));
        let (queue, why) = why.expect("the late withdrawal was taken");
        assert_eq!(queue, "withdraw");
        assert!(
            why.starts_with("disk ask d-0000b2b2 was already approved at ")
                && why.ends_with("an answered disk ask cannot be taken back"),
            "{why}"
        );
        assert_eq!(crate::fleet::box_disk_limit(&name), Some(20 * 1024));
    }

    /// **A withdrawal and the owner's press on the same ask, at the same moment: whichever is
    /// written first wins, and the other is refused** (§4 of `docs/designs/one-outbox.md`). Both use
    /// the box's copy lock, as a question's do: the press holds it from reading that the ask waits to
    /// writing its answer, and the copy holds it from reading that the ask is undecided to writing
    /// the withdrawal.
    ///
    /// Each order is held open in its gap while the other starts on another thread: the press after
    /// its check, with the withdrawal's copy started; then the copy after `judge` took the
    /// withdrawal, with a press started.
    ///
    /// What would make it fail: `decide` not taking the lock around `decide_locked`. The first
    /// order then copies the withdrawal in the press's gap, and the ask ends `withdrawn` and
    /// `approved` at once. The second order holds the copy's side: a press started after `judge`
    /// took a withdrawal is refused. Without that lock it still waits, because `decide` copies the
    /// outbox first and that copy takes the lock, so it fails only if the copy stops holding the
    /// lock across `judge` and the write. Watched on GitHub with `decide` calling `decide_locked`
    /// bare: every run failed at the first order's `ended` assertion.
    #[test]
    fn a_withdrawal_racing_the_owners_press_ends_the_ask_one_way() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        let name = Name::new("web-main").unwrap();
        let file_withdrawal = |wid: &str, target: &str| {
            let envelope = serde_json::json!({"schema": 1, "id": wid, "kind": "withdraw",
                                              "at": "2026-10-31T10:09:00Z", "withdraws": target});
            crate::outbox::file_for(
                &Name::new("web-main").unwrap(),
                wid,
                envelope.to_string().as_bytes(),
            )
            .unwrap();
        };
        let refused_why = |wid: &str| {
            crate::outbox::refused("web-main")
                .into_iter()
                .find(|(id, _, _)| id == wid)
                .map(|(_, r, _)| (r.queue, r.why))
        };

        // The press first: the withdrawal's copy waits for it, and is refused.
        plant("web-main", asked("d-0000e1e1", "20g"));
        let (sent, copier) = std::sync::mpsc::channel();
        let sent = std::sync::Mutex::new(sent);
        *WHILE_DECIDING.lock().unwrap() = Some(Box::new(move || {
            file_withdrawal("x-0000e1e1", "d-0000e1e1");
            let copy = std::thread::spawn(|| copy_box(&Name::new("web-main").unwrap()));
            sent.lock().unwrap().send(copy).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
        }));
        let pressed = decide(&rendered("web-main", "d-0000e1e1", 20 * 1024), true);
        *WHILE_DECIDING.lock().unwrap() = None;
        let copy = copier.try_recv().expect("the press's hook ran");
        copy.join().unwrap().expect("the withdrawal was copied");
        assert!(pressed.is_ok(), "{pressed:?}");
        assert_eq!(
            crate::outbox::ended("web-main", "d-0000e1e1"),
            None,
            "an approved ask was also withdrawn"
        );
        let (queue, why) = refused_why("x-0000e1e1").expect("the late withdrawal was taken");
        assert_eq!(queue, "withdraw");
        assert!(
            why.starts_with("disk ask d-0000e1e1 was already approved at "),
            "{why}"
        );
        assert_eq!(crate::fleet::box_disk_limit(&name), Some(20 * 1024));

        // The withdrawal first: the press waits for its copy, and is refused.
        plant("web-main", asked("d-0000f2f2", "30g"));
        file_withdrawal("x-0000f2f2", "d-0000f2f2");
        let (sent, presser) = std::sync::mpsc::channel();
        let sent = std::sync::Mutex::new(sent);
        *WHILE_WITHDRAWING.lock().unwrap() = Some(Box::new(move || {
            let press =
                std::thread::spawn(|| decide(&rendered("web-main", "d-0000f2f2", 30 * 1024), true));
            sent.lock().unwrap().send(press).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
        }));
        let copied = copy_box(&name);
        *WHILE_WITHDRAWING.lock().unwrap() = None;
        copied.expect("the withdrawal was copied");
        let pressed = presser
            .try_recv()
            .expect("the withdrawal's hook ran")
            .join()
            .unwrap();
        let refused = pressed.expect_err("a withdrawn ask was approved");
        assert!(
            refused.starts_with("web-main withdrew this ask at "),
            "{refused}"
        );
        assert_eq!(
            crate::outbox::ended("web-main", "d-0000f2f2").map(|e| e.state),
            Some("withdrawn".to_string())
        );
        assert_eq!(
            crate::fleet::box_disk_limit(&name),
            Some(20 * 1024),
            "the press on a withdrawn ask changed the allowance"
        );
    }

    /// **An ask a box started before slice 6 wrote in its package drop-box is carried into its
    /// outbox once, as the tool now files it**, and the box's own `state` in it is dropped on the
    /// way. The old file stays for the old tool to list.
    ///
    /// What would make it fail: `carry_old_ask` not reading the old file (nothing is listed), filing
    /// it again once skein holds its id (a rewrite the box is told of), or carrying the box's
    /// `state`.
    #[test]
    fn an_ask_filed_the_old_way_is_carried_into_the_outbox_once() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        let dir = std::path::PathBuf::from(crate::substrate::box_requests_dir("web-main"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut old = asked("d-0000c3c3", "20g");
        old["state"] = "approved".into();
        std::fs::write(dir.join(ASK_FILE), old.to_string()).unwrap();

        copy_every_box();
        let ask = for_box("web-main").expect("the old ask was not carried");
        assert_eq!(
            (ask.id.as_str(), ask.mb, ask.state.as_str()),
            ("d-0000c3c3", 20 * 1024, "waiting")
        );
        let filed: serde_json::Value = serde_json::from_slice(
            &std::fs::read(
                std::path::Path::new(&crate::outbox::box_outbox_dir("web-main"))
                    .join("d-0000c3c3.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            filed["body"],
            serde_json::json!({"size": "20g", "why": "the index is 14G"})
        );
        assert!(dir.join(ASK_FILE).exists(), "the old tool's file was taken");

        let outbox = std::path::PathBuf::from(crate::outbox::box_outbox_dir("web-main"));
        std::fs::remove_file(outbox.join("d-0000c3c3.json")).unwrap();
        copy_every_box();
        assert!(
            !outbox.join("d-0000c3c3.json").exists(),
            "an ask skein holds was carried again"
        );
    }

    /// The inbox's figures, as the owner approved the row.
    #[test]
    fn the_headline_reads_in_gigabytes() {
        let ask = Ask {
            mb: 20 * 1024,
            ..Default::default()
        };
        assert_eq!(
            headline(&ask, 10 * 1024, Some(12_902)),
            "asks for 20 GB disk (now 10 GB, using 12.6 GB)"
        );
        assert_eq!(
            headline(&ask, 10 * 1024, None),
            "asks for 20 GB disk (now 10 GB)"
        );
    }
}

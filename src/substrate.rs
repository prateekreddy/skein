//! System packages for the whole fleet: what a box asked for, and what its owner approved.
//!
//! A box cannot install one and never will be able to — it is a user namespace mapping a single
//! uid, so `sudo` there is unfixable rather than unconfigured (`box-session.sh` says so at length).
//! But the *sandbox* around those boxes has a working root, and `ensure_substrate` already uses it
//! to install tmux and jq. So the capability was never missing; only a way to ask for it was, and
//! the shim inside a box has been telling agents to "ask for it in the fleet" with nowhere to ask.
//!
//! This is that place. A box files a request, its owner approves it in the cockpit, and the install
//! runs once for every box in the sandbox.
//!
//! **What this gate is, precisely.** It is a chokepoint and an audit trail. It is not a wall between
//! boxes, and this fleet's owner has deliberately not asked for one: boxes share a uid, so any box
//! can read another's files whatever this module does. Calling that containment would be a lie
//! someone later relies on.
//!
//! It *used* to be weaker still. This paragraph read "any box can already read the agent token out
//! of the fleet root and run what it likes at fleet scope" — true when written, and the reason the
//! gate could only ever be an audit trail: a box that wanted a package did not have to ask, it could
//! `cat` the token and run `sudo apt-get` itself. `box-session.sh` now binds an empty file over that
//! token inside every box, so the ask is the only way in and the record is complete.
//!
//! **Who a request is from is the outbox it is in** (SKEIN-1517, slice 7 of
//! `docs/designs/one-outbox.md`). The sudo shim and `skein_request_package` file one `package`
//! envelope, `{manager, packages, why}` in its body, in the box's own outbox (`crate::outbox`). The
//! launcher hides every other box's outbox and binds this one alone writable, so the directory is
//! the identity, and no box reads another's requests. skein reads each envelope once, by
//! `boxfile`'s rules, and copies it; the copy is what the Inbox draws and what the owner's press acts
//! on ([`decide`]), so a box that rewrites its file after skein read it changes nothing.
//!
//! **The same ask from several boxes is one card** ([`merged_cards`]), naming every box that asked,
//! and one press answers each of them. The merge is the host's, because no box can read another
//! box's outbox. A box takes a waiting request back with a
//! `withdraw` envelope, or replaces it with one that names it in `supersedes`; one the owner already
//! answered cannot be taken back, and the withdrawal is refused saying so ([`judge`]).
//!
//! **What a box is told is in its read-only inbox and nowhere else** ([`recorded_answers`]:
//! `received`, then `granted` or `denied`, then `installed` or `not-installed`, or `withdrawn`,
//! `superseded` or `refused`). skein writes nothing back into the box's own file.
//!
//! **Where the queue lives, and why not the shared store.** The `.claude` store is per-repo; one
//! sandbox holds boxes from several repos. Scoping a fleet-wide decision to whichever repo asked
//! first would hide it from every other repo it also changes. It also keeps runtime state out of the
//! shared store, which is a standing rule of this project.
//!
//! **Why the validation happens twice.** The shim validates package names before filing, and this
//! module validates them again before installing. That is not belt-and-braces for its own sake: the
//! queue is a directory in the fleet root that the box it belongs to writes directly, so the path
//! says which box a request is from and nothing at all about what produced it — an agent bypassing
//! the shim writes the same file. The check that matters is the one on this side of the wire,
//! immediately before the name is spliced into a command running as root.

use crate::place::sandbox_itself;
use crate::util::sh_quote;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// One box's ask, and the fleet's answer to it.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub id: String,
    /// The box that asked. `box` is a Rust keyword, so the field is renamed rather than the JSON.
    #[serde(default, rename = "box")]
    pub box_name: String,
    /// `apt`, `npm`, or `playwright` for a browser the fleet fetches into its shared store without
    /// the owner (SKEIN-1341, `fleet::browsers`). Anything else is refused at [`Request::problem`].
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub packages: Vec<String>,
    /// What the box said it wants the package for, in its own words (`skein_request_package`,
    /// SKEIN-1061). Free text, shown to the approver escaped and never executed. Empty for a request
    /// filed by the sudo shim, which has nothing to say why with.
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub asked: String,
    /// `pending` → `approved` → `installed` | `failed`, or `denied`.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub decided: String,
    /// Whether approving this also records it, so a rebuilt sandbox reinstalls it unprompted.
    /// Defaults true: a fleet rebuilt without its approved packages is a fleet whose boxes silently
    /// lose a toolchain their owner already said yes to.
    #[serde(default = "yes")]
    pub remember: bool,
    /// The tail of apt's or npm's output when the install failed. The only thing that ever explains
    /// *why*, so it is carried back to the box rather than left in a log inside the sandbox.
    #[serde(default)]
    pub log: String,
    /// On a card the Inbox draws ([`merged_cards`]): every other box that asked for the same
    /// packages while this request waits, which one press answers too. Never part of a record.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    /// The agent session that asked, from the envelope (`outbox::Envelope::session`). The box's
    /// word, which only this box's own answer turns on. Empty for one that named none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// The owner's decision came after the turn or the session that asked had ended
    /// (`transcript::answered_late`, SKEIN-1566), and every answer told from this record says so.
    /// The host's, set by [`decide`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub late: bool,
}

fn yes() -> bool {
    true
}

/// Every package skein is willing to name on a privileged command line.
///
/// **This is an argv-injection guard and never a privilege guard, and the difference matters.** Any
/// approved apt or npm package is arbitrary root code by design: maintainer scripts and lifecycle
/// scripts run as root, at fleet scope, and — once remembered — at every future launch. Nothing
/// here makes a package safe. It makes the *shape* of a name safe, so that what runs is a package
/// install and not an option skein never meant to pass.
///
/// A whitelist of shapes rather than a blacklist of tricks, and it is **per kind**, which it was
/// not. It admitted `/` for every kind, so `apt-get install ./x.deb` installed a file out of the
/// box's own tree and `npm install -g /path` ran that path's lifecycle scripts — both as root, both
/// then written into the manifest and replayed at every launch. `/` is legitimate in exactly one
/// place, an npm scope, so that is the only place it is allowed.
pub fn package_is_nameable(kind: &str, p: &str) -> bool {
    if p.is_empty() || p.starts_with('-') || p.starts_with('.') || p.contains("..") {
        return false;
    }
    let body = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
    };
    match kind {
        // `<browser>@<version>`, and only the browsers and version shape `fleet::browsers` names.
        "playwright" => crate::fleet::browsers::want_is_nameable(p),
        // `@scope/name`, and nothing else with a slash in it. Not "at most one slash": the scope
        // has to be a scope, or `x/../../y` is one slash and a path.
        "npm" => match p.strip_prefix('@') {
            Some(scoped) => match scoped.split_once('/') {
                Some((scope, name)) => body(scope) && body(name),
                None => false,
            },
            None => body(p),
        },
        _ => body(p),
    }
}

/// Every request id skein is willing to act on.
///
/// An id is two things. It is a **filename in the outbox** — `<box>/<id>.json`, inside the
/// sandbox — and a **filename on the host**, which [`decision_path`] files under `$SKEIN_HOME`. The
/// box name beside it is a directory in both places, and is checked at [`Request::problem`] by
/// [`crate::util::valid_name`], as [`crate::gitgate`] checks it.
///
/// A path check alone (not empty, no slash, no `..`) is not enough: it leaves `;`, `$`, a backtick,
/// a pipe, an ampersand, a space and a newline legal in the one field on a request that a box
/// writes and nothing else constrains.
///
/// A whitelist of shapes, like [`package_is_nameable`] above it and for the same stated reason: a
/// blacklist is a list of the attacks somebody thought of. Every id this fleet files is
/// `p-<8 hex>`, or `date -u +%Y%m%d-%H%M%S-$$` from before the outbox
/// (`fleet::boxrequest`), which this admits with room to spare.
///
/// **Its own copy rather than [`crate::gitgate`]'s**, deliberately. The two queues are separate
/// gates with separate id spaces, and a shared check would mean one of them could not tighten
/// without the other.
fn id_is_nameable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

impl Request {
    /// Why this request must not be installed, or `None` if it may be.
    ///
    /// Returned as a reason rather than a bool because every caller has to *show* it: a request the
    /// cockpit silently drops looks to the box that filed it exactly like one nobody got around to.
    pub fn problem(&self) -> Option<String> {
        if !["apt", "npm", "playwright"].contains(&self.kind.as_str()) {
            return Some(format!("unknown package source {:?}", self.kind));
        }
        if self.packages.is_empty() {
            return Some("no packages named".into());
        }
        // One browser per request, so one request is one fill and one answer.
        if self.kind == "playwright" && self.packages.len() != 1 {
            return Some("a browser request names one browser, like chromium@1.56.1".into());
        }
        if let Some(bad) = self
            .packages
            .iter()
            .find(|p| !package_is_nameable(&self.kind, p))
        {
            return Some(format!("{bad:?} is not a package name"));
        }
        if !id_is_nameable(&self.id) {
            return Some(format!("unusable request id {:?}", self.id));
        }
        // The box is a **path component**: [`decision_path`] files `<box>/<id>.json`, so it is
        // checked exactly as the id is, and for the second reason too — a request whose box the
        // host cannot name is one it cannot say who filed.
        if !crate::util::valid_name(&self.box_name) {
            return Some(format!(
                "unusable box name {:?} — skein cannot tell which box filed this",
                self.box_name
            ));
        }
        None
    }

    pub fn is_pending(&self) -> bool {
        self.state == "pending"
    }
}

/// Where requests and the approved-package manifest live **inside the sandbox**.
pub fn substrate_dir() -> String {
    format!("{}/.skein/substrate", crate::fleet::fleet_root())
}

/// The record of what this fleet's owner has approved — on the **host**, beside `repos.json`.
///
/// Not in the fleet root with the queue, and the difference is the entire point of recording. The
/// fleet root lives inside the sandbox and dies with it, so a manifest kept there would be lost by
/// exactly the event it exists to survive: a rebuild would come back without the packages its owner
/// had already said yes to, and every box would start asking again. The queue stays in the sandbox
/// because boxes must be able to write it; the record does not, because only the host reads it.
fn manifest_path() -> std::path::PathBuf {
    crate::state::home::substrate(&crate::config::skein_home())
}

// ───────────────────────────── the outbox ─────────────────────────────

/// The kind of the envelope a package request is filed as (`crate::outbox`).
pub const KIND: &str = "package";

/// A package request, filed in the box's outbox (`crate::substrate`, SKEIN-1517 slice 7):
/// `granted` and then `installed` or `not-installed`, or `denied`; `withdrawn` or `superseded`
/// when the box ended it while it waited.
pub static QUEUE: crate::mailbox::Queue = crate::mailbox::Queue {
    name: KIND,
    states: &[
        "received",
        "granted",
        "denied",
        "installed",
        "not-installed",
        "withdrawn",
        "superseded",
        "refused",
    ],
    sentence,
};

fn sentence(a: &crate::mailbox::Answers) -> String {
    use crate::mailbox::{plain_sentence, reason};
    let id = &a.request;
    match a.state.as_str() {
        "received" => {
            format!("package request {id}, received: it waits for the owner in the Inbox")
        }
        "withdrawn" => {
            format!("package request {id}, withdrawn: you took it back before the owner answered")
        }
        "superseded" => {
            format!(
                "package request {id}, superseded by {}: the owner is asked that one instead",
                a.by.as_deref().unwrap_or("a newer request")
            )
        }
        "refused" => {
            format!("package request {id}, refused: {}", reason(a))
        }
        // `granted`, `denied`, `installed` and `not installed` in the words every request is
        // answered in.
        _ => plain_sentence(a),
    }
}

/// What a `package` envelope's body holds: the manager (`apt`, `npm` or `playwright`), the
/// packages, and the box's reason in one line.
#[derive(Deserialize)]
struct Body {
    #[serde(default)]
    manager: String,
    #[serde(default)]
    packages: Vec<String>,
    #[serde(default)]
    why: String,
}

/// The request a box's `package` envelope makes, or why skein will not take it: every check
/// [`Request::problem`] makes, at the copy, so a request skein could never install is refused to
/// the box with the reason rather than drawn as a card nobody can approve.
pub fn request_of(
    box_name: &str,
    env: &crate::outbox::Envelope,
) -> Result<Request, crate::outbox::Refusal> {
    let refused = |why: String| crate::outbox::Refusal {
        queue: KIND.into(),
        why,
    };
    if env.kind != KIND {
        return Err(refused(format!("a {} is not a package request", env.kind)));
    }
    let body: Body = serde_json::from_value(env.body.clone())
        .map_err(|e| refused(format!("its body is not a package request ({e})")))?;
    if body.why.contains('\n') || body.why.contains('\r') {
        return Err(refused("its why is more than one line".into()));
    }
    let r = Request {
        id: env.id.clone(),
        box_name: box_name.to_string(),
        kind: body.manager,
        packages: body.packages,
        why: body.why,
        asked: env.at.clone(),
        state: "pending".into(),
        remember: true,
        session: env.session.clone().unwrap_or_default(),
        ..Default::default()
    };
    match r.problem() {
        Some(why) => Err(refused(why)),
        None => Ok(r),
    }
}

/// Every package request skein copied from this box and took, as its copy says it.
fn copied_requests(box_name: &str) -> Vec<Request> {
    crate::outbox::copied(box_name)
        .into_iter()
        .filter_map(|c| request_of(box_name, &c.envelope).ok())
        .collect()
}

/// A decision's state as the box is told it: `granted`, `installed`, `not installed`, `denied`.
fn told_as(state: &str) -> &str {
    match state {
        "approved" => "granted",
        "failed" => "not installed",
        s => s,
    }
}

/// **The judge of a package envelope, or of a withdrawal of one** (SKEIN-1517, slice 7), under
/// the box's copy lock.
///
/// A request is taken when it reads as one ([`request_of`]). One that names a request in
/// `supersedes` ends it while it still waits; once that one is answered, the new one is a request
/// of its own, asked afresh. A `supersedes` that names no package request skein holds from this
/// box is refused. A withdrawal is taken while the request still waits, and refused, saying what
/// became of it, once the owner answered it: a granted package is installed for every box, and a
/// box cannot take that back.
pub fn judge(
    box_name: &str,
    env: &crate::outbox::Envelope,
) -> Result<crate::outbox::Take, crate::outbox::Refusal> {
    use crate::outbox::{Refusal, Take};
    if env.kind == crate::outbox::WITHDRAW {
        let target = env.withdraws.as_deref().unwrap_or_default();
        let refused = |why: String| {
            Err(Refusal {
                queue: crate::outbox::WITHDRAW.into(),
                why,
            })
        };
        if let Some(d) = decision(box_name, target) {
            return refused(format!(
                "package request {target} was already {} at {}, before skein read your \
                 withdrawal; a package request the owner answered cannot be taken back",
                told_as(&d.state),
                crate::mailbox::stamp_of(&d.decided)
            ));
        }
        return match crate::outbox::ended(box_name, target) {
            Some(e) if e.by == env.id => Ok(Take::EndsWhatItNames),
            Some(e) if e.state == "superseded" => refused(format!(
                "package request {target} was already replaced by {}; withdraw that one instead",
                e.by
            )),
            Some(e) => refused(format!(
                "package request {target} was already withdrawn by {} at {}",
                e.by,
                crate::mailbox::stamp_of(&e.at)
            )),
            None => Ok(Take::EndsWhatItNames),
        };
    }
    request_of(box_name, env)?;
    let Some(old) = &env.supersedes else {
        return Ok(Take::New);
    };
    if crate::outbox::kind_of(box_name, old).as_deref() != Some(KIND) {
        return Err(Refusal {
            queue: KIND.into(),
            why: format!("it supersedes {old}, which is not a package request skein has from you"),
        });
    }
    let waits = decision(box_name, old).is_none()
        && crate::outbox::ended(box_name, old).is_none_or(|e| e.by == env.id);
    Ok(if waits {
        Take::EndsWhatItNames
    } else {
        Take::New
    })
}

/// When a package envelope's request has its final answer: when the owner denied it or its install
/// ended, either way, or when the box withdrew or replaced it. `None` while it waits, and while it
/// is granted and not yet installed.
pub fn settled(box_name: &str, env: &crate::outbox::Envelope) -> Option<String> {
    (env.kind == KIND).then_some(())?;
    match decision(box_name, &env.id) {
        Some(d) if matches!(d.state.as_str(), "denied" | "installed" | "failed") => Some(d.decided),
        Some(_) => None,
        None => crate::outbox::ended(box_name, &env.id).map(|e| e.at),
    }
}

/// Copy what is new in every outbox, package requests and their withdrawals alone. Every other envelope is left for the pass
/// that judges every kind (`inbox::copy_box`); this one is for the readers that want a request
/// filed since skein's last pass now: the Inbox, the owner's press, and the browser pass.
pub fn copy_every_box() {
    for name in crate::outbox::filing_boxes() {
        if let Err(e) = copy_box(&name) {
            eprintln!("skein: {name}'s package requests were not read: {e}");
        }
    }
}

fn copy_box(name: &crate::util::Name) -> Result<usize, String> {
    let n = name.as_str();
    crate::outbox::copy_kind(name, KIND, |env| judge(n, env)).map(|p| p.copied)
}

// ───────────────────────────── the queue ─────────────────────────────

/// The requests the boxes have filed, each from skein's own copy of its envelope and stamped with
/// the box whose outbox it came from. Never the box's file.
fn queued() -> Vec<Request> {
    let mut out: Vec<Request> = crate::outbox::copied_boxes()
        .iter()
        .flat_map(|name| copied_requests(name.as_str()))
        .collect();
    // Newest last, so the cockpit shows a stable order and the oldest ask is at the top.
    out.sort_by(|a, b| a.asked.cmp(&b.asked).then(a.id.cmp(&b.id)));
    out
}

/// Every request the fleet knows about, oldest first, one per box's request. The outboxes are
/// copied first, so a request filed since skein's last pass is listed now.
pub fn list(sandbox: &str) -> Result<Vec<Request>, String> {
    crate::place::standing_in(sandbox)?;
    copy_every_box();
    Ok(decided_over(queued()))
}

/// The host's decision wins over the box's copy of it, request by request, and a request the box
/// withdrew or replaced while it waited reads `withdrawn` or `superseded`.
///
/// Separate and pure because it is the rule, not a detail of reading: the copy says what was
/// ASKED and the host says what was DECIDED.
fn decided_over(asked: Vec<Request>) -> Vec<Request> {
    asked
        .into_iter()
        .map(|asked| match decision(&asked.box_name, &asked.id) {
            // The host's record, with the box's `why` beside it: the reason is the part of the ask
            // only the box can know, and the decision never records it — `gitgate`'s `reason`, kept
            // the same way.
            Some(mut host) => {
                host.why = asked.why;
                host
            }
            None => {
                let ended = crate::outbox::ended(&asked.box_name, &asked.id);
                let mut r = undecided(asked);
                if let Some(e) = ended {
                    r.state = e.state;
                    r.decided = e.at;
                }
                r
            }
        })
        .collect()
}

/// Two requests ask the same thing when they name one manager and one set of packages, in any
/// order and however often.
fn same_ask(a: &Request, b: &Request) -> bool {
    fn set(r: &Request) -> std::collections::BTreeSet<&str> {
        r.packages.iter().map(String::as_str).collect()
    }
    a.kind == b.kind && set(a) == set(b)
}

/// **The cards the Inbox draws: one per ask, naming every box that asked** (SKEIN-1517, slice 7).
///
/// Waiting requests for the same packages from several boxes are one decision for the whole fleet,
/// since an install is for every box. The oldest is the card, and the other boxes are in
/// [`Request::also`]; a press on the card answers each of them ([`decide`]). A request that is not
/// waiting is its own row, as it was.
pub fn merged_cards(all: Vec<Request>) -> Vec<Request> {
    let mut out: Vec<Request> = Vec::new();
    for r in all {
        if r.is_pending() {
            if let Some(card) = out.iter_mut().find(|c| c.is_pending() && same_ask(c, &r)) {
                if r.box_name != card.box_name && !card.also.contains(&r.box_name) {
                    card.also.push(r.box_name);
                }
                continue;
            }
        }
        out.push(r);
    }
    out
}

/// A request the host has not answered, as it is allowed to describe itself (SKEIN-931).
///
/// **`state` is never the box's word.** The box writes its request inside the sandbox, so a box
/// could put `"state": "approved"` in it; shown as it is, the row would read as an install under
/// way with nothing to press, for an install that never runs, which is a veto over the owner's
/// screen.
///
/// So the three fields a *decision* writes are taken back here. What survives is the question —
/// who asked, for what — because the ask is the part only the box can know, and a request whose
/// packages were blanked would be a row nobody could act on either.
///
/// `pending` rather than dropping the row: an ask that vanishes looks, to the box that filed it,
/// exactly like one nobody got to, and there is a person who can answer this one.
fn undecided(mut asked: Request) -> Request {
    asked.state = "pending".into();
    asked.decided = String::new();
    asked.log = String::new();
    asked
}

/// Where the fleet's decisions live: on the **host**, one file per request, under the box that
/// asked.
///
/// This is the artifact, and it is the whole fix. The queue in the sandbox is a box's *input* and
/// nothing else — a box can rewrite its own request at any moment, including while its owner is
/// reading it. So the decision is not written there and is never read back from there.
///
/// **Under the box, because an id is not an identity** (ISO-7). An id is `<time>-<pid>`, written
/// by the box that filed it, and every box can read every other box's queue — so a box can file,
/// in its own drop-box, the id it just watched a neighbour use. Keyed by the id alone, one decision
/// answered both: the copy was painted with the neighbour's answer, and whichever of the two was
/// decided second was refused as already decided, its owner never asked. The queue was split per
/// box so that no box can flip another's request; an index over every box's ids put that back.
fn decision_path(box_name: &str, id: &str) -> Option<std::path::PathBuf> {
    (crate::util::valid_name(box_name) && id_is_nameable(id)).then(|| {
        crate::state::home::substrate_box(&crate::config::skein_home(), box_name)
            .join(format!("{id}.json"))
    })
}

/// The decision skein recorded for `id` — with **"nobody has answered this" kept apart from
/// "skein cannot tell"**.
///
/// The generic form is [`crate::util::read_json_or_why`], and the distinction it keeps is the one
/// [`decide`]'s guard turns on: `Ok(None)` is an id nobody has answered, `Ok(Some(_))` is the
/// answer, and `Err` is a decision file that is *there* and will not parse — the zero-length file a
/// crash between [`crate::util::write_atomic`]'s write and its rename can leave, or a hand
/// edit. A guard that reads the third as the first has no way to know it is looking at a request
/// that was already answered.
///
/// The answer carries the path it was read from, so an install records its outcome on the same
/// file.
fn decision_or_why(
    box_name: &str,
    id: &str,
) -> Result<Option<(std::path::PathBuf, Request)>, String> {
    let path = decision_path(box_name, id)
        .ok_or_else(|| format!("unusable request id {id:?} or box {box_name:?}"))?;
    Ok(crate::util::read_json_or_why::<Request>(&path)?.map(|found| (path, found)))
}

/// The decision skein recorded for `id`, if it has made one — an unreadable file reading as none.
///
/// **For the readers, and there is one left.** [`decided_over`] paints the cockpit's list, and a
/// decision it cannot read falls back to showing the box's own copy of the request: wrong, and
/// wrong in the direction a person sees, because the row reappears as pending with a button on it.
/// Pressing that button is [`decide`], which reads [`decision_or_why`] and refuses — so the
/// unreadable file costs a confusing row and never a second privileged act. Everything that
/// *decides* something asks [`decision_or_why`] instead.
pub fn decision(box_name: &str, id: &str) -> Option<Request> {
    decision_or_why(box_name, id)
        .ok()
        .flatten()
        .map(|(_, found)| found)
}

/// Approve or deny **the request the caller was looking at**, and every other box's request for
/// the same packages that still waits: the card names them all ([`merged_cards`]). Approving does
/// not install — [`install`] does, so the cockpit can answer immediately and the wait for apt
/// belongs to it. Returns each request decided, the card's first.
///
/// `rendered` is the request as it was shown to the person who clicked, and it is checked against
/// skein's copy of that request, never the box's file: the copy cannot change, and what is approved
/// must be what was seen. The outboxes are copied first, so a withdrawal or a replacement a box
/// filed is read, and the check and the record are written under the lock a withdrawal is copied
/// under (`outbox::with_requests_lock`), so of the two the first wins and the other is refused (§4
/// of `docs/designs/one-outbox.md`).
///
/// A decision is made **once**. A second call for the same id is refused rather than overwriting.
/// **Including when skein cannot read the decision it may already have made** (SKEIN-418) — see
/// the refusal in `decide_once` for why that direction is the safe one.
pub fn decide(rendered: &Request, approve: bool, remember: bool) -> Result<Vec<Request>, String> {
    if let Some(why) = rendered.problem() {
        return Err(format!("refusing to act on this request: {why}"));
    }
    let name = crate::util::Name::checked(&rendered.box_name)?;
    copy_every_box();
    let card = crate::outbox::with_requests_lock(&name, || {
        decide_locked(&name, rendered, approve, remember)
    })?;
    let mut done = vec![card.clone()];
    let others: Vec<Request> = decided_over(queued())
        .into_iter()
        .filter(|r| r.is_pending() && same_ask(r, &card))
        .filter(|r| !(r.box_name == card.box_name && r.id == card.id))
        .collect();
    for other in others {
        let Some(oname) = crate::util::Name::new(&other.box_name) else {
            continue;
        };
        match crate::outbox::with_requests_lock(&oname, || {
            decide_locked(&oname, &other, approve, remember)
        }) {
            Ok(r) => done.push(r),
            Err(e) => eprintln!(
                "skein: {oname}'s package request {} was not answered with {}'s: {e}",
                other.id, card.box_name
            ),
        }
    }
    Ok(done)
}

/// [`decide`] for one request, under its box's copy lock.
fn decide_locked(
    name: &crate::util::Name,
    rendered: &Request,
    approve: bool,
    remember: bool,
) -> Result<Request, String> {
    let current = copied_requests(name.as_str())
        .into_iter()
        .find(|r| r.id == rendered.id)
        .ok_or_else(|| format!("{name} has no package request {}", rendered.id))?;
    if let Some(e) = crate::outbox::ended(name.as_str(), &current.id) {
        return Err(match e.state.as_str() {
            "withdrawn" => format!(
                "{name} withdrew this request at {}. Nothing was installed.",
                crate::mailbox::stamp_of(&e.at)
            ),
            _ => format!(
                "{name} replaced this request with {} at {}. Look at it again.",
                e.by,
                crate::mailbox::stamp_of(&e.at)
            ),
        });
    }
    if current.kind != rendered.kind || current.packages != rendered.packages {
        return Err(format!(
            "{name}'s request has changed since this page drew it. Look at it again."
        ));
    }
    decide_once(&current, approve, remember, None)
}

fn decide_once(
    rendered: &Request,
    approve: bool,
    remember: bool,
    why: Option<&str>,
) -> Result<Request, String> {
    let path = decision_path(&rendered.box_name, &rendered.id).ok_or("unusable request id")?;
    match decision_or_why(&rendered.box_name, &rendered.id) {
        Ok(None) => {}
        Ok(Some(_)) => return Err(answered_first(rendered)),
        // **A guard is not a store, so it does not get to fall back to a default** (SKEIN-418).
        // `record`'s file has a value in it and refusing there is about not destroying it; this
        // file's value is that it EXISTS, and the whole of the guard is asking whether it does.
        // Read through `.ok()`, an unparseable one answered "no decision" — the guard passed, and
        // the approval that followed both ran an apt/npm install as root inside every box for the
        // second time and wrote its record over the first decision, which may have been a denial.
        //
        // Refusing is the safe direction because the two mistakes are not the same size. Refusing
        // an id that was never answered costs a person one file to move and one press again, and
        // they are already at the cockpit. Approving one that was answered is a privileged act
        // performed twice from a single yes, with the evidence of the first destroyed on the way.
        Err(why) => {
            return Err(format!(
                "refusing to decide {} — skein cannot read the decision it may already have made \
                 ({why}). A decision is made once, and that file is the only record of whether \
                 this one was; skein cannot tell an id nobody has answered from one already \
                 approved or denied. Approving now would run a privileged install a second time \
                 and replace the first decision. The file is left alone; fix or move it, then \
                 decide again.",
                rendered.id
            ))
        }
    }
    let mut decided = rendered.clone();
    decided.state = if approve { "approved" } else { "denied" }.into();
    decided.remember = approve && remember;
    decided.decided = chrono::Utc::now().to_rfc3339();
    decided.log = why.unwrap_or_default().to_string();
    decided.also = Vec::new();
    decided.late =
        crate::transcript::answered_late(&rendered.box_name, &rendered.asked, &rendered.session);
    // The record and its answer under the box's inbox lock, so a pass over the inbox never writes
    // an answer read from the record before this one (`mailbox::with_inbox_lock`).
    crate::mailbox::with_inbox_lock(&rendered.box_name, || {
        // **The commit is the exclusive create** (SKEIN-1564): of two answers, the record that
        // lands first counts, and the other is refused with what it said. The install's outcome
        // is written over it later ([`install_outcome`]); the decision itself never is.
        let dir = path.parent().ok_or("no decisions directory")?;
        std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        let body = serde_json::to_vec_pretty(&decided).map_err(|e| e.to_string())?;
        if !crate::util::write_once(&path, dir, &body)? {
            return Err(answered_first(rendered));
        }

        // The answer the box can believe (SKEIN-1142), worded as the owner approved it: an approval
        // here is "granted" to the box, the word its write requests get too. One answer in its own
        // read-only inbox, best-effort: a lost one is put back from the record by `crate::inbox`.
        // The install that follows an approval sends its own answer, `installed` or
        // `not installed: <why>` ([`install_outcome`]).
        if let Err(e) = crate::mailbox::send_fields(
            &rendered.box_name,
            &QUEUE,
            &told(
                &decided,
                if approve { "granted" } else { "denied" },
                if approve {
                    None
                } else {
                    why.map(str::to_string)
                },
            ),
            &decided.decided,
        ) {
            eprintln!(
                "skein: the answer to package request {} did not reach {}'s inbox: {e}",
                rendered.id, rendered.box_name
            );
        }
        Ok(())
    })?;
    Ok(decided)
}

/// What a package request asked for, as its answers quote it (SKEIN-1566): its manager and its
/// packages, `apt libnss3 jq`, so an answer read by a session that never saw the ask still says
/// what it answers.
pub fn asked_for(r: &Request) -> String {
    crate::mailbox::one_line_cut(&format!("{} {}", r.kind, r.packages.join(" ")))
}

/// The answer the box is told of the owner's decision on `r` in `state`, from its record alone:
/// what it asked for, quoted, and whether the decision came late. [`decide`], [`install`] and
/// [`recorded_answers`] all make it here, so the pass that keeps an inbox finds the answer a
/// decision sent and never tells it twice.
fn told(r: &Request, state: &str, why: Option<String>) -> crate::mailbox::Answers {
    crate::mailbox::Answers {
        why,
        question: Some(asked_for(r)),
        late: r.late,
        ..crate::mailbox::answers_to(KIND, &r.id, state)
    }
}

/// The refusal of an answer that came second: what the first said, and when.
fn answered_first(rendered: &Request) -> String {
    first_answer(&rendered.box_name, &rendered.id)
        .unwrap_or_else(|| format!("package request {} already has an answer", rendered.id))
}

/// What a second answer to package request `id` is told (`mailbox::answered_first`): `approved`
/// or `denied`, and when. An install's outcome is written on the same record after an approval,
/// and reads as the approval it followed.
pub fn first_answer(box_name: &str, id: &str) -> Option<String> {
    let d = decision(box_name, id)?;
    let said = match d.state.as_str() {
        "denied" => "denied",
        _ => "approved",
    };
    Some(crate::mailbox::answered_first(
        box_name,
        "package request",
        said,
        &d.decided,
    ))
}

fn write_decision(path: &std::path::Path, req: &Request) -> Result<(), String> {
    let dir = path.parent().ok_or("no decisions directory")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let body = serde_json::to_vec_pretty(req).map_err(|e| e.to_string())?;
    crate::util::write_atomic(path, dir, &body)
}

/// `src/package-install.sh` and `src/npm-install.sh`: the one apt install and the one npm install,
/// which the fleet's substrate at each launch and this request run. `bootstrap.sh` carries the first
/// as a byte-for-byte copy.
pub(crate) const PACKAGE_INSTALL_SH: &str = concat!(
    include_str!("package-install.sh"),
    include_str!("npm-install.sh")
);

/// Its two functions again, refusing: what [`as_this_machine_allows`] puts after them.
const NO_INSTALL_SH: &str = r#"
skein_apt_install() { echo "skein: $2 was not installed, because a test does not change the machine it runs on" >>"$1"; return 1; }
skein_npm_install() { skein_apt_install "$@"; }
"#;

/// `script`, which begins with [`PACKAGE_INSTALL_SH`], as this process may run it: whole, or with
/// its installs refused where [`crate::place::may_change_this_machine`] says no. The rest of it
/// still runs, so a box start still checks what the sandbox has.
pub(crate) fn as_this_machine_allows(script: &str) -> String {
    match script.strip_prefix(PACKAGE_INSTALL_SH) {
        Some(rest) if !crate::place::may_change_this_machine() => {
            format!("{PACKAGE_INSTALL_SH}{NO_INSTALL_SH}{rest}")
        }
        _ => script.to_string(),
    }
}

/// The install itself, as a script: [`PACKAGE_INSTALL_SH`], then one call to it.
///
/// It prints the tail of apt's or npm's own output on every exit, success or failure, because
/// that is where the reason is — `install` reads it back through `attempt` (SKEIN-1143).
pub fn install_script(kind: &str, packages: &[String]) -> String {
    let names = packages
        .iter()
        .map(|p| sh_quote(p))
        .collect::<Vec<_>>()
        .join(" ");
    let install = if kind == "npm" {
        "skein_npm_install"
    } else {
        "skein_apt_install"
    };
    as_this_machine_allows(&format!(
        "{PACKAGE_INSTALL_SH}\nlog=$(mktemp); {install} \"$log\" {names}; rc=$?; \
         tail -n 25 \"$log\"; rm -f \"$log\"; exit $rc"
    ))
}

/// What an install's outcome says to the box that asked, as an answer's state and reason:
/// `installed`, or `not-installed` with why, which the box's inbox shows as `not installed: <why>`.
///
/// `<why>` is the last line of the install's own output with something on it, which is where apt
/// and npm put the reason (`E: Unable to locate package …`), cut to 300 characters so an answer
/// stays one line. An install that failed and said nothing has only its state to give, `failed`.
fn install_outcome(state: &str, log: &str) -> (&'static str, Option<String>) {
    if state == "installed" {
        return ("installed", None);
    }
    let why: String = log
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or(state)
        .chars()
        .take(300)
        .collect();
    ("not-installed", Some(why))
}

/// An install's outcome, `done`, written to its record at `path` and then told to the box:
/// `installed` or `not installed: <why>` (SKEIN-1142). The caller holds the box's inbox lock.
pub(crate) fn install_outcome_recorded(
    path: &std::path::Path,
    done: &Request,
) -> Result<(), String> {
    write_decision(path, done)?;
    // The answer the box can believe, after the record and for `decide`'s reason: the owner's
    // words.
    let (answer, why) = install_outcome(&done.state, &done.log);
    if let Err(e) = crate::mailbox::send_fields(
        &done.box_name,
        &QUEUE,
        &told(done, answer, why),
        &done.decided,
    ) {
        eprintln!(
            "skein: the answer to package request {} did not reach {}'s inbox: {e}",
            done.id, done.box_name
        );
    }
    Ok(())
}

/// The answer this box's inbox should hold for each package request, each with when (SKEIN-1517):
/// from the records [`decide`] and [`install`] keep, `granted` for an approval not yet installed,
/// `denied` with its reason, `installed`, or `not-installed` with the reason [`install_outcome`]
/// gives; and for a request skein copied that has no record, `withdrawn` or `superseded` once the
/// box ended it, and `received` until then. `crate::inbox` keeps the inbox equal to these.
pub fn recorded_answers(box_name: &crate::util::Name) -> Vec<(crate::mailbox::Answers, String)> {
    let mut out: Vec<(crate::mailbox::Answers, String)> =
        crate::mailbox::records::<Request>("substrate", box_name)
            .into_iter()
            .filter(|r| id_is_nameable(&r.id))
            .filter_map(|r| {
                let (state, why) = match r.state.as_str() {
                    "approved" => ("granted", None),
                    "denied" => ("denied", Some(r.log.clone()).filter(|w| !w.is_empty())),
                    "installed" | "failed" => install_outcome(&r.state, &r.log),
                    _ => return None,
                };
                // A reason is one line in an answer, as `send_answer` requires.
                let why = why.and_then(|w| {
                    w.lines()
                        .map(str::trim)
                        .rfind(|l| !l.is_empty())
                        .map(str::to_string)
                });
                Some((told(&r, state, why), crate::mailbox::stamp_of(&r.decided)))
            })
            .collect();
    let name = box_name.as_str();
    for c in crate::outbox::copied(name) {
        let id = c.envelope.id.clone();
        if request_of(name, &c.envelope).is_err() || out.iter().any(|(a, _)| a.request == id) {
            continue;
        }
        out.push(match crate::outbox::ended(name, &id) {
            Some(e) => (
                crate::mailbox::Answers {
                    by: Some(e.by),
                    ..crate::mailbox::answers_to(KIND, &id, &e.state)
                },
                crate::mailbox::stamp_of(&e.at),
            ),
            None => (
                crate::mailbox::answers_to(KIND, &id, "received"),
                crate::mailbox::stamp_of(&c.copied),
            ),
        });
    }
    out
}

/// Install an approved request, then record the outcome on it.
///
/// Slow by nature — apt on a cold index is minutes — so callers run it off the request thread.
///
/// Under the request's install lease ([`install_lease_path`]), so the owner's press, a browser
/// pass and [`install_granted`] never run the same request's install at the same time. A request
/// whose lease is held is refused rather than waited for: the holder is installing it now, and its
/// outcome is what the box will be told.
///
/// An install the crossing never ran is not recorded as failed ([`NotRun::Unreached`]): the
/// request stays `approved`, and [`install_granted`] installs it once the crossing runs again.
pub fn install(sandbox: &str, box_name: &str, id: &str) -> Result<Request, String> {
    match under_install_lease(box_name, id, || Ok(install_leased(sandbox, box_name, id)))? {
        None => Err(format!("request {id} is being installed already")),
        Some(Ok(done)) => Ok(done),
        Some(Err(NotRun::Answered(e))) => Err(e),
        Some(Err(NotRun::Unreached(why))) => Err(format!(
            "request {id} is not installed yet, and is still granted: the install could not be \
             run ({why})"
        )),
    }
}

/// Why [`install_leased`] did not install a request.
enum NotRun {
    /// It was refused, or it ran and failed. Whatever ran has been recorded and told to the box.
    Answered(String),
    /// **The crossing never ran the install**: it could not be started, the sandbox is not the one
    /// this skein stands in, or skein was stopping. Nothing about the package is known, so nothing
    /// is recorded and the grant stands. Recording `failed` here turned a sandbox restart into a
    /// `not installed` answer for every box with a grant waiting, and nothing tried any of them
    /// again.
    Unreached(String),
}

impl From<String> for NotRun {
    fn from(why: String) -> Self {
        NotRun::Answered(why)
    }
}

/// **Where one request's install lease is**: `locks/install/<box>/<id>.lock` under skein's home,
/// beside the inbox locks and out of every box's reach for the same reason
/// (`mailbox::inbox_lock_path`).
///
/// **An flock, not a lease file with a deadline** (docs/decisions/five-nouns-replace-the-primitives.md describes the second). The
/// kernel lets go of an flock when the process holding it dies, so a server that stops mid-install
/// leaves nothing held, and the next pass takes the lease over at once. A deadline would have to
/// outlast apt's own fifteen minutes before a stopped install could be taken over, and could
/// still expire under a slow install that was alive. What an flock does not give is a record of
/// who holds it and since when; nothing reads that today.
fn install_lease_path(box_name: &str, id: &str) -> Option<crate::state::locks::Lock> {
    (crate::util::valid_name(box_name) && id_is_nameable(id))
        .then(|| crate::state::locks::install_lease(&crate::config::skein_home(), box_name, id))
}

/// `f` under the request's install lease, or `Ok(None)` without running it when the lease is held.
fn under_install_lease<T>(
    box_name: &str,
    id: &str,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<Option<T>, String> {
    let lease =
        install_lease_path(box_name, id).ok_or_else(|| format!("unusable request id {id:?}"))?;
    crate::state::locks::hold_within(&lease, Duration::ZERO, f)
}

/// **Every granted package that has no install outcome, installed** (SKEIN-1894).
///
/// The owner's press starts the install, and nothing else did: a grant recorded just before the
/// server stopped stayed `approved` for ever, and its box was told `granted` and never more. This
/// pass is the Operation `docs/designs/one-outbox.md` §2.6 names: desired "installed", checked
/// against the decision record, done by [`install`]'s own steps. A record whose lease is held is
/// being installed now and is passed over. One whose record no longer says `approved` once the
/// lease is taken was installed, or failed, while the pass was getting to it, and is passed over
/// too. The answer the box is told is [`install`]'s: `installed` or `not installed: <why>`.
///
/// Returns a line for each install it ran, for the server's log.
pub fn install_granted(sandbox: &str) -> Vec<String> {
    let mut said = Vec::new();
    let root = crate::state::home::substrate_dir(&crate::config::skein_home());
    let Ok(entries) = std::fs::read_dir(&root) else {
        return said;
    };
    let mut boxes: Vec<crate::util::Name> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().and_then(crate::util::Name::new))
        .collect();
    boxes.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    'boxes: for name in boxes {
        let granted = crate::mailbox::records::<Request>("substrate", &name)
            .into_iter()
            .filter(|r| r.state == "approved" && r.box_name == name.as_str());
        for r in granted {
            let ran = under_install_lease(name.as_str(), &r.id, || {
                Ok(match decision(name.as_str(), &r.id) {
                    Some(now) if now.state == "approved" => {
                        Some(install_leased(sandbox, name.as_str(), &r.id))
                    }
                    _ => None,
                })
            })
            .map(Option::flatten);
            let what = r.packages.join(" ");
            match ran {
                Ok(None) => {}
                // One line for the pass, and no more tries in it: what stopped this install stops
                // every other one behind it, and each is tried again on the next pass.
                Ok(Some(Err(NotRun::Unreached(why)))) => {
                    said.push(format!(
                        "granted packages are left for the next pass: the install could not be \
                         run ({})",
                        why.lines().next().unwrap_or("")
                    ));
                    break 'boxes;
                }
                Ok(Some(Ok(_))) => said.push(format!(
                    "installed {what} for {name}, granted in package request {} and not \
                     installed until now",
                    r.id
                )),
                Ok(Some(Err(NotRun::Answered(e)))) | Err(e) => said.push(format!(
                    "{name}'s package request {} was granted and is not installed: {}",
                    r.id,
                    e.lines().next().unwrap_or("")
                )),
            }
        }
    }
    said
}

/// How long the server's `grants` reconciler waits after one [`install_granted`] pass ends before
/// it starts the next.
///
/// Its own reconciler rather than a step of `crate::inbox`'s pass: an install can take apt's
/// fifteen minutes, and that pass is what puts a lost answer back in every box within ten seconds.
/// The wait is after a pass ends, so a long install never makes passes pile up behind it.
pub const INSTALL_GRANTED_EVERY: Duration = Duration::from_secs(10);

/// [`install`], with the request's install lease held.
fn install_leased(sandbox: &str, box_name: &str, id: &str) -> Result<Request, NotRun> {
    // The artifact, never the queue. This was the third id-keyed read of a box-writable file, and
    // closing render-to-click while leaving click-to-install open would have moved the window
    // rather than shut it: a box whose request was approved could still swap the package list
    // before apt saw it.
    //
    // Unreadable and absent are told apart here too (SKEIN-418), for the person rather than for
    // safety: this call already fails closed either way — no decision, no install — but "skein has
    // no decision recorded" sends somebody looking for a decision that is on disk in front of them.
    let (path, req) = decision_or_why(box_name, id)
        .map_err(|why| format!("refusing to install {id} — skein cannot read the decision recorded for it ({why}). The file is left alone; fix or move it, then decide again."))?
        .ok_or_else(|| format!("skein has no decision recorded for {id}"))?;
    // Checked again even though `decide` checked it: this is the last thing between a name and a
    // root command line, and a decision file on the host can be hand-edited.
    if let Some(why) = req.problem() {
        return Err(format!("refusing to install: {why}").into());
    }
    if req.state != "approved" {
        return Err(format!("request {id} is {}, not approved", req.state).into());
    }

    // `attempt`, not `exec`: `install_script` prints its diagnosis — apt's or npm's own last
    // lines — to STDOUT on every exit, success or failure alike (it always ends `tail -n 25
    // "$log"`), exactly the shape [`crate::place::Ran`]'s own doc comment warns `exec`/`bytes`
    // get wrong: they keep only stderr on a nonzero exit and throw stdout away, so a failure
    // whose reason is on stdout collapsed to "the crossing exited …" with apt's own line lost
    // (SKEIN-1143). `attempt` hands back stdout regardless of the exit code, so `state` below is
    // read from `Ran::code` and the log from `Ran::out`, not from whether the call was `Ok`.
    //
    // A browser is not an install into the sandbox at all: it is fetched into the fleet's store,
    // in a namespace of its own, by `fleet::browsers` (SKEIN-1341). Its outcome is told the same
    // way, so the record, the answer and the box's copy below need nothing of their own.
    let outcome = if req.kind == "playwright" {
        let filled = crate::fleet::browsers::fill(sandbox, &req.packages[0]);
        Ok(crate::place::Ran {
            code: if filled.is_ok() { 0 } else { 1 },
            out: filled.unwrap_or_else(|why| why).into_bytes(),
            err: String::new(),
        })
    } else {
        // **Never run is not failed.** A sandbox this skein is not standing in is refused before
        // anything runs, and so is the crossing's `Err` before its deadline: it could not be
        // started, or skein was stopping. Neither touched apt. Only the deadline's `Err` comes
        // after apt started, and that one is recorded as `failed`, as it always was.
        crate::place::standing_in(sandbox).map_err(NotRun::Unreached)?;
        let deadline = Duration::from_secs(900);
        let started = std::time::Instant::now();
        let ran = sandbox_itself(sandbox).attempt(
            &install_script(&req.kind, &req.packages),
            &[],
            deadline,
        );
        if let Err(why) = &ran {
            if started.elapsed() < deadline {
                return Err(NotRun::Unreached(why.clone()));
            }
        }
        ran
    };
    let (state, log) = match &outcome {
        Ok(ran) if ran.code == 0 => ("installed", String::from_utf8_lossy(&ran.out).into_owned()),
        // A failure keeps BOTH streams, stdout then stderr: `install_script` puts its diagnosis
        // on stdout, but nothing here promises a future script — or a hand-run one — never
        // writes to stderr too, and `install_outcome`'s "last non-empty line" only sees whatever
        // `log` holds. Whichever stream actually carried the words is what ends up last.
        Ok(ran) => {
            let mut log = String::from_utf8_lossy(&ran.out).into_owned();
            if !ran.err.is_empty() {
                if !log.is_empty() {
                    log.push('\n');
                }
                log.push_str(&ran.err);
            }
            ("failed", log)
        }
        // The crossing itself never ran to completion — sandbox unreachable, or it outlived the
        // deadline — so there is no apt output to read and its own message is what `<why>` gets.
        Err(e) => ("failed", e.clone()),
    };
    let tail: String = log
        .chars()
        .rev()
        .take(4000)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    // Recorded only once it actually installed. Recording on approval would put a package that
    // apt could not find into every future launch, where it fails again each time. And before the
    // outcome: a skein ended between the two finds the request still approved and installs it again,
    // where the other way round nothing would ever put the package in the list.
    let remembered = if state == "installed" && req.remember && req.kind != "playwright" {
        record(&req)
    } else {
        Ok(())
    };
    // The outcome lands on the ARTIFACT before the box is told, because that is skein's record.
    let mut done = req.clone();
    done.state = state.into();
    done.log = tail.clone();
    // Under the box's inbox lock, for `decide`'s reason: this is the write a pass raced. The
    // box reads why its install failed in its inbox answer, `not installed: <why>`.
    crate::mailbox::with_inbox_lock(&req.box_name, || install_outcome_recorded(&path, &done))?;

    remembered?;
    match outcome {
        Ok(ran) if ran.code == 0 => Ok(done.clone()),
        Ok(_) => Err(format!(
            "not installed: {}\n{}",
            install_outcome(state, &tail).1.unwrap_or_default(),
            done.log
        )
        .into()),
        Err(e) => Err(format!("{e}\n{}", done.log).into()),
    }
}

/// Everything the fleet has been asked for, for the cockpit: one card per ask ([`merged_cards`]).
pub fn fleet_requests() -> Vec<Request> {
    // An unreachable sandbox reads as an empty queue rather than an error: this is polled beside
    // the board, and a fleet that is down should not paint the panel red about packages.
    merged_cards(list(&crate::place::fleet_sandbox()).unwrap_or_default())
}

/// Approve a card's requests, or deny them ([`decide`]). Returns once the *decisions* are
/// recorded, the card's first; the installs that follow an approval are left to the caller to
/// run, because apt takes minutes and nothing about the answer should wait for it.
pub fn fleet_decide(
    rendered: &Request,
    approve: bool,
    remember: bool,
) -> Result<Vec<Request>, String> {
    decide(rendered, approve, remember)
}

/// Run the install for an already-approved request.
pub fn fleet_install(box_name: &str, id: &str) -> Result<Request, String> {
    install(&crate::place::fleet_sandbox(), box_name, id)
}

/// The approved-package manifest: what a rebuilt sandbox must reinstall.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub apt: Vec<String>,
    #[serde(default)]
    pub npm: Vec<String>,
    /// Who asked for each, and when it was approved. A package approved before this was kept has
    /// none, and nothing but the page in Settings reads it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<Asked>,
}

/// Which boxes asked for an approved package, and when the owner last approved it.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asked {
    pub kind: String,
    pub name: String,
    pub boxes: Vec<String>,
    /// RFC 3339.
    pub at: String,
}

impl Manifest {
    fn list(&mut self, kind: &str) -> &mut Vec<String> {
        match kind {
            "npm" => &mut self.npm,
            _ => &mut self.apt,
        }
    }

    /// Note that `req`'s box asked for package `name`, and when `req` was approved.
    fn note(&mut self, req: &Request, name: &str) {
        let held = |a: &Asked| a.kind == req.kind && a.name == name;
        let i = self.asked.iter().position(held).unwrap_or_else(|| {
            self.asked.push(Asked {
                kind: req.kind.clone(),
                name: name.into(),
                ..Default::default()
            });
            self.asked.len() - 1
        });
        let a = &mut self.asked[i];
        if !a.boxes.contains(&req.box_name) {
            a.boxes.push(req.box_name.clone());
        }
        a.at = std::mem::take(&mut a.at).max(req.decided.clone());
    }
}

/// Fold a request into the manifest, keeping it sorted and duplicate-free.
///
/// Pure, because this is the function whose output ends up on a root command line at every future
/// fleet launch — the one place where a bad name would persist rather than fail once.
pub fn merged(mut m: Manifest, req: &Request) -> Manifest {
    // A browser is in the fleet's store, not in the sandbox, so a rebuilt sandbox has nothing to
    // reinstall for it, and it must never reach the apt list below.
    if req.kind != "apt" && req.kind != "npm" {
        return m;
    }
    for p in &req.packages {
        if !package_is_nameable(&req.kind, p) {
            continue;
        }
        if !m.list(&req.kind).contains(p) {
            m.list(&req.kind).push(p.clone());
        }
        m.note(req, p);
    }
    m.list(&req.kind).sort();
    m
}

/// Read the manifest of packages this fleet's owner has approved.
///
/// A missing or unreadable file is an empty manifest, never an error: this is consulted on the
/// launch path, and a fleet that refuses to start because nobody has ever approved a package would
/// be a spectacular way to fail closed. What comes back is only ever *fewer* packages than were
/// approved, which costs a rebuilt box a reinstall and nothing else.
///
/// **That argument covers this read and does not reach [`record`]**, which writes (SKEIN-359).
/// Reading empty and then writing the result back is how the approvals themselves are lost, and
/// they are not recoverable by asking again — nobody remembers which twelve packages a fleet was
/// told to keep. So the write refuses; this stays soft, and the two are the same file.
pub fn manifest() -> Manifest {
    std::fs::read_to_string(manifest_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Add an approved request to the manifest.
fn record(req: &Request) -> Result<(), String> {
    // Under the lock. Two approvals landing together is not exotic here — the cockpit installs off
    // the request thread, so two boxes answered in quick succession finish whenever apt does — and
    // a lost update means a package its owner approved is missing from every future launch. The
    // same is true of a manifest that will not parse, only all at once: `update_json` refuses
    // rather than writing this one approval over every earlier one.
    crate::state::locks::update_json(&manifest_path(), |m: &mut Manifest| {
        *m = merged(std::mem::take(m), req);
        Ok(())
    })?;
    // It is installed now, whatever a box start last said of it.
    crate::fleet::package_was_installed(&req.kind, &req.packages);
    Ok(())
}

/// The packages a rebuilt sandbox must reinstall, as one `ensure_substrate` can splice in.
///
/// Filtered through [`package_is_nameable`] on the way out as well as on the way in. The manifest is
/// an ordinary file on the host: it can be hand-edited, and it is replayed onto a root command line
/// at every launch, which makes it the one place a bad name would persist rather than fail once.
pub fn approved_packages() -> (Vec<String>, Vec<String>) {
    let m = manifest();
    let keep = |kind: &str, v: Vec<String>| -> Vec<String> {
        v.into_iter()
            .filter(|p| package_is_nameable(kind, p))
            .collect()
    };
    (keep("apt", m.apt), keep("npm", m.npm))
}

/// The apt packages skein installs for itself, whoever approved them: `builds` and `later` in
/// `bootstrap.sh`, which hold those of the script `fleet::ensure_substrate` runs. Taking an approval
/// of one back would change nothing, so the approved list leaves them out.
const SKEINS_OWN: [&str; 6] = ["build-essential", "curl", "git", "jq", "python3", "tmux"];

/// One package the owner approved, as Settings lists it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Approved {
    /// `apt` or `npm`.
    pub kind: String,
    pub name: String,
    /// The boxes that asked for it. Empty for one approved before that was kept, whose request
    /// went with its box. It is installed for every box, whichever asked.
    pub boxes: Vec<String>,
    /// When it was approved, RFC 3339; empty as `boxes` is.
    pub at: String,
    /// What apt or npm said when a box start last could not install it; empty while it is installed.
    pub not_installed: String,
}

/// **The packages the owner approved, which skein installs again in a rebuilt sandbox**
/// (SKEIN-2183), less the ones skein needs itself. `Err` when the list cannot be read, so the page
/// never says there are none.
pub fn approved() -> Result<Vec<Approved>, String> {
    let m: Manifest = crate::util::read_json_or_why(&manifest_path())?.unwrap_or_default();
    let failed = crate::fleet::packages_not_installed();
    let past = decisions();
    let names = |kind: &'static str, list: &[String]| -> Vec<(&'static str, String)> {
        list.iter().map(|p| (kind, p.clone())).collect()
    };
    Ok(names("apt", &m.apt)
        .into_iter()
        .chain(names("npm", &m.npm))
        .filter(|(kind, p)| *kind != "apt" || !SKEINS_OWN.contains(&p.as_str()))
        .map(|(kind, name)| {
            let kept = m.asked.iter().find(|a| a.kind == kind && a.name == name);
            let asked = kept.cloned().unwrap_or_else(|| {
                // Approved before the list kept who asked: the requests themselves say, until their
                // box is deleted.
                let mut found = Manifest::default();
                let of = |r: &&Request| {
                    r.state == "installed"
                        && r.remember
                        && r.kind == kind
                        && r.packages.contains(&name)
                };
                past.iter().filter(of).for_each(|r| found.note(r, &name));
                found.asked.pop().unwrap_or_default()
            });
            Approved {
                not_installed: failed
                    .iter()
                    .find(|f| f.kind == kind && f.name == name)
                    .map(|f| f.why.clone())
                    .unwrap_or_default(),
                kind: kind.into(),
                name,
                boxes: asked.boxes,
                at: asked.at,
            }
        })
        .collect())
}

/// Every decision skein keeps on a package request, of every box.
fn decisions() -> Vec<Request> {
    let root = crate::state::home::substrate_dir(&crate::config::skein_home());
    crate::outbox::box_dirs(&root)
        .iter()
        .flat_map(|name| crate::mailbox::records::<Request>("substrate", name))
        .collect()
}

/// **Take back the owner's approval of one package** (SKEIN-2183), so no later start and no rebuilt
/// sandbox installs it. Nothing is uninstalled: every box shares the one install, and another may be
/// using it.
///
/// Refused while a request for it that will be kept is approved and not installed yet: that install
/// ends by putting the package back in the list ([`record`]). The requests are read under the
/// list's lock, so an install that ends meanwhile is seen either there or in the list.
pub fn forget_approved(kind: &str, name: &str) -> Result<(), String> {
    crate::state::locks::update_json(&manifest_path(), |m: &mut Manifest| {
        let coming = |r: &Request| {
            r.state == "approved"
                && r.remember
                && r.kind == kind
                && r.packages.iter().any(|p| p == name)
        };
        if let Some(r) = decisions().into_iter().find(coming) {
            return Err(format!(
                "{name} is being installed for {} now. Remove it once that is done.",
                r.box_name
            ));
        }
        if !matches!(kind, "apt" | "npm") || !m.list(kind).iter().any(|p| p == name) {
            return Err(format!(
                "{name} is not in the list of packages you approved."
            ));
        }
        m.list(kind).retain(|p| p != name);
        m.asked.retain(|a| a.kind != kind || a.name != name);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **An install in a test's skein installs nothing**: neither an approved request's script nor a
    /// box start's reaches `sudo`, and the request's says why. The stand-in `sudo` would refuse.
    ///
    /// What makes it fail: `as_this_machine_allows` handing back the script as it was, or either
    /// builder no longer asking it.
    #[test]
    fn a_tests_skein_installs_no_package() {
        let _env = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let log = dir.join("asked");
        for tool in ["sudo", "ps", "npm", "dpkg-query"] {
            let body = format!(
                "#!/bin/sh\necho {tool} \"$@\" >> '{}'\nexit 1\n",
                log.display()
            );
            crate::testutil::write_executable(dir.join(tool), body);
        }
        let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
        let ran = |script: &str| {
            let out = std::process::Command::new("bash")
                .args(["-c", script])
                .env("PATH", &path)
                .output()
                .unwrap();
            let asked = std::fs::read_to_string(&log).unwrap_or_default();
            assert!(!asked.contains("sudo"), "it asked for root: {asked}");
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
            )
        };
        for kind in ["apt", "npm"] {
            let (ok, said) = ran(&install_script(kind, &["jq".into()]));
            assert!(
                !ok && said.contains("jq was not installed"),
                "{kind}: {said}"
            );
        }
        ran(&crate::fleet::substrate_script("libnss3", ""));
    }

    /// Every message file in each box's owner inbox under `home`, as `(box, message)`.
    fn inbox_messages(home: &std::path::Path) -> Vec<(String, serde_json::Value)> {
        let mut out: Vec<(String, String, serde_json::Value)> = Vec::new();
        let Ok(boxes) = std::fs::read_dir(crate::state::boxes::root(home)) else {
            return Vec::new();
        };
        for b in boxes.flatten() {
            let Ok(files) = std::fs::read_dir(b.path().join("inbox")) else {
                continue;
            };
            for f in files.flatten() {
                let body = std::fs::read_to_string(f.path()).unwrap();
                out.push((
                    b.file_name().to_string_lossy().into_owned(),
                    f.file_name().to_string_lossy().into_owned(),
                    serde_json::from_str(&body).unwrap(),
                ));
            }
        }
        // In a steady order: by box, then by file name.
        out.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        out.into_iter().map(|(b, _, m)| (b, m)).collect()
    }

    /// The answer bodies in `home`'s inboxes that name `id`, each checked against its fields
    /// ([`crate::mailbox::told`]), with the box each landed in. An inbox holds one answer per
    /// request, so this is at most one per box.
    fn answers_for(home: &std::path::Path, id: &str) -> Vec<(String, String)> {
        inbox_messages(home)
            .into_iter()
            .filter(|(_, m)| m["kind"] == "answer" && m["body"].as_str().unwrap_or("").contains(id))
            .map(|(b, m)| (b, crate::mailbox::told(&m)))
            .collect()
    }

    /// **An install tells the box that asked what happened, in the owner's words**:
    /// `package request <id>, installed`, or `package request <id>, not installed: <why>`, after
    /// the `granted` its decision sent, and in no other box's inbox (SKEIN-1142).
    ///
    /// The crossing is stood in for through the execution seam: once succeeding, once failing
    /// with apt's own sentence on stderr, which is where a failed crossing's reason is kept.
    ///
    /// What would make it fail: `install` not sending an answer (only `granted` would be there); a
    /// word of either outcome changed ("installed" → "done", or the colon dropped); the answer
    /// naming another id; `<why>` taken from anywhere but the recorded outcome's last line; or
    /// the answer reaching another box's inbox.
    #[test]
    fn an_install_answers_the_box_installed_or_not_installed_with_why() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        std::fs::create_dir_all(crate::state::boxes::inbox(&home, "other-box")).unwrap();
        // The sandbox this skein stands in, so the crossing needs no hop and the seam's stand-in is
        // what runs.
        std::fs::write(
            crate::state::home::config(&home),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();

        let (ok, bad) = ("20260924-110000-1", "20260924-110000-2");
        for id in [ok, bad] {
            let rendered = Request {
                id: id.into(),
                ..req("apt", &["libnss3"])
            };
            decided(&rendered, true, false).expect("decided");
            assert_eq!(
                answers_for(&home, id),
                vec![(
                    "web-main".to_string(),
                    format!("package request {id} \"apt libnss3\", granted")
                )]
            );
        }

        {
            let _crossing = crate::place::seam::install(Box::new(|argv: &[String]| {
                if !crate::place::seam::asks(argv, &[&["skein_apt_install"]]) {
                    return None;
                }
                Some(vec![
                    "sh".into(),
                    "-c".into(),
                    "echo 'Setting up libnss3'".into(),
                ])
            }));
            install("skein-fleet", "web-main", ok).expect("installed");
        }
        {
            let _crossing = crate::place::seam::install(Box::new(|argv: &[String]| {
                if !crate::place::seam::asks(argv, &[&["skein_apt_install"]]) {
                    return None;
                }
                Some(vec![
                    "sh".into(),
                    "-c".into(),
                    "echo 'Reading package lists...' >&2; \
                     echo 'E: Unable to locate package libnss3' >&2; exit 100"
                        .into(),
                ])
            }));
            install("skein-fleet", "web-main", bad).expect_err("not installed");
        }

        let web = |body: String| ("web-main".to_string(), body);
        assert_eq!(
            answers_for(&home, ok),
            vec![web(format!(
                "package request {ok} \"apt libnss3\", installed"
            ))],
            "the install's answer is the one answer to its request, in place of `granted`"
        );
        assert_eq!(
            answers_for(&home, bad),
            vec![web(format!(
                "package request {bad} \"apt libnss3\", not installed: E: Unable to locate package libnss3"
            ))]
        );
    }

    /// A fixture for the install pass: skein's home with the sandbox this skein stands in, and an
    /// install crossing that appends a line to `installs` each time it runs, after `pause` seconds,
    /// and succeeds. It is the only crossing expected.
    fn counting_installs(
        pause: &str,
    ) -> (
        crate::testutil::EnvGuard,
        crate::testutil::TempDir,
        crate::testutil::EnvPins,
        crate::place::seam::Installed,
        std::path::PathBuf,
    ) {
        let g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        std::fs::write(
            crate::state::home::config(&home),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();
        let installs = home.join("installs");
        let crossing = crate::place::seam::install(counting_crossing(&installs, pause));
        (g, home, env, crossing, installs)
    }

    /// The install crossing [`counting_installs`] stands in: a line appended to `installs` after
    /// `pause` seconds, and success. It is the only crossing expected.
    fn counting_crossing(
        installs: &std::path::Path,
        pause: &str,
    ) -> crate::place::seam::Substitute {
        let script = format!(
            "sleep {pause}; echo once >> {}; echo 'Setting up libnss3'",
            sh_quote(&installs.to_string_lossy())
        );
        Box::new(move |argv: &[String]| {
            match argv.iter().any(|a| a.contains("skein_apt_install")) {
                true => Some(vec!["sh".into(), "-c".into(), script.clone()]),
                false => None,
            }
        })
    }

    fn installs_run(installs: &std::path::Path) -> usize {
        std::fs::read_to_string(installs)
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// **A grant the server stopped before installing is installed by the next pass, once, and
    /// the box is told `installed`** (SKEIN-1894).
    ///
    /// The owner approves, and the install the press would have started never runs, as when the
    /// server stops between the two. One pass installs it and the box's answer reads `installed`,
    /// and a second pass installs nothing, because the record now says `installed`.
    ///
    /// What would make it fail: `install_granted` not looking at the records (nothing installed,
    /// the box left at `granted`); it installing what is no longer `approved` (two installs); or
    /// the pass telling the box anything but `install`'s own answer.
    #[test]
    fn a_grant_the_server_stopped_before_installing_is_installed_by_the_next_pass() {
        let (_g, home, _env, _crossing, installs) = counting_installs("0");
        let id = "20261215-090000-1";
        let rendered = Request {
            id: id.into(),
            ..req("apt", &["libnss3"])
        };
        decided(&rendered, true, false).expect("decided");
        assert_eq!(installs_run(&installs), 0, "deciding installs nothing");

        let said = install_granted("skein-fleet");
        assert_eq!(installs_run(&installs), 1, "one pass installs it: {said:?}");
        assert_eq!(decision("web-main", id).unwrap().state, "installed");
        assert_eq!(
            answers_for(&home, id),
            vec![(
                "web-main".to_string(),
                format!("package request {id} \"apt libnss3\", installed")
            )]
        );

        install_granted("skein-fleet");
        assert_eq!(installs_run(&installs), 1, "a second pass installs nothing");
    }

    /// **An approved package is remembered once it is installed, where the owner left "remember"
    /// on**, and is then part of every later start; one the owner did not keep, and one whose
    /// install failed, are not. A package apt cannot find, once remembered, would fail every start
    /// and take the other packages down with it.
    ///
    /// What would make it fail: `install_leased` not calling `record`, or calling it whatever the
    /// owner chose, or whatever the install came to.
    #[test]
    fn a_package_is_remembered_once_installed_and_only_where_the_owner_kept_it() {
        let (_g, _home, _env, crossing, _installs) = counting_installs("0");
        let ask = |id: &str, package: &str, remember: bool| {
            let rendered = Request {
                id: id.into(),
                ..req("apt", &[package])
            };
            decided(&rendered, true, remember).expect("decided");
        };
        ask("20260924-110000-1", "libkept1", true);
        ask("20260924-110000-2", "libonce1", false);
        ask("20260924-110000-3", "libabsent1", true);
        assert!(
            manifest().apt.is_empty(),
            "remembered before it was installed"
        );
        for id in ["20260924-110000-1", "20260924-110000-2"] {
            install("skein-fleet", "web-main", id).expect("installed");
        }
        assert_eq!(manifest().apt, ["libkept1"]);

        drop(crossing);
        let _crossing = crate::place::seam::install(Box::new(|_: &[String]| {
            Some(vec!["sh".into(), "-c".into(), "exit 100".into()])
        }));
        install("skein-fleet", "web-main", "20260924-110000-3").expect_err("not installed");
        assert_eq!(manifest().apt, ["libkept1"]);
    }

    /// **A skein ended after an install, before it wrote the outcome, has the package in the list a
    /// rebuilt sandbox installs from, and tries the request again.** The outcome's write is refused
    /// here, which leaves what an end at that moment leaves.
    ///
    /// What would make it fail: writing the outcome before the list.
    #[test]
    fn an_install_cut_short_before_its_outcome_is_in_the_list_and_is_tried_again() {
        let (_g, _home, _env, _crossing, _installs) = counting_installs("0");
        let id = "20260924-110000-1";
        let rendered = Request {
            id: id.into(),
            ..req("apt", &["libcut1"])
        };
        decided(&rendered, true, true).expect("decided");
        let (path, _) = decision_or_why("web-main", id).unwrap().unwrap();
        let folder = path.parent().unwrap();
        let mode = |m| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(m)).unwrap()
        };
        mode(0o555);
        let ran = install("skein-fleet", "web-main", id);
        mode(0o755);
        ran.expect_err("the outcome was written into a folder nobody may write");
        assert_eq!(manifest().apt, ["libcut1"]);
        assert_eq!(decision("web-main", id).unwrap().state, "approved");
    }

    /// File `body` as `id` in `box_name`'s outbox, the way the launcher and `skein_withdraw` write
    /// an envelope.
    fn envelope(box_name: &str, id: &str, kind: &str, extra: serde_json::Value) {
        let name = crate::util::Name::new(box_name).unwrap();
        let mut e = serde_json::json!({"schema": 1, "id": id, "kind": kind,
                                       "at": "2026-12-15T10:00:00Z"});
        for (k, v) in extra.as_object().unwrap() {
            e[k] = v.clone();
        }
        crate::outbox::file_for(&name, id, e.to_string().as_bytes()).unwrap();
    }

    fn libnss3() -> serde_json::Value {
        serde_json::json!({"body": {"manager": "apt", "packages": ["libnss3"], "why": "chromium"}})
    }

    /// **Two boxes asking for one package make one card, and one press gives each box its own
    /// `installed`** (SKEIN-1517, slice 7).
    ///
    /// Each box files a `package` envelope in its own outbox; the outbox pass that judges every
    /// kind copies both and tells each `received`. The Inbox draws one card naming both boxes, the
    /// owner approves it once, and the install pass installs each box's grant, so each box's inbox
    /// reads `installed` for its own request and nothing for the other's.
    ///
    /// What would make it fail: `merged_cards` not merging (two cards, two rows); `decide`
    /// answering the card's request alone (`api` stays `received`, and nothing installs it);
    /// `inbox::copy_box` not dispatching a package envelope to `judge` (both are refused, and no
    /// card is drawn).
    #[test]
    fn two_boxes_asking_for_one_package_make_one_card_and_two_installed_answers() {
        let (_g, home, _env, _crossing, installs) = counting_installs("0");
        for (b, id) in [("web-main", "p-0000aaa1"), ("api", "p-0000aaa2")] {
            std::fs::create_dir_all(home.join(format!("boxes/{b}/inbox"))).unwrap();
            envelope(b, id, KIND, libnss3());
        }
        assert_eq!(crate::inbox::read_outboxes(), Vec::<String>::new());
        assert_eq!(
            answers_for(&home, "p-0000aaa"),
            vec![
                (
                    "api".to_string(),
                    "package request p-0000aaa2, received: it waits for the owner in the Inbox"
                        .to_string()
                ),
                (
                    "web-main".to_string(),
                    "package request p-0000aaa1, received: it waits for the owner in the Inbox"
                        .to_string()
                ),
            ]
        );

        let cards: Vec<Request> = merged_cards(list("skein-fleet").unwrap())
            .into_iter()
            .filter(|c| c.is_pending())
            .collect();
        assert_eq!(cards.len(), 1, "one card for one ask: {cards:?}");
        assert_eq!(
            (cards[0].box_name.as_str(), cards[0].also.clone()),
            ("web-main", vec!["api".to_string()]),
            "the card names every box that asked: {cards:?}"
        );
        let rows =
            crate::queue::decisions(Vec::new(), cards.clone(), Vec::new(), &Default::default());
        assert_eq!(rows.len(), 1, "one row in the Inbox");
        assert_eq!(rows[0].headline, "apt: libnss3 (also asked by api)");

        let done = decide(&cards[0], true, false).expect("approved");
        assert_eq!(
            done.iter()
                .map(|r| (r.box_name.as_str(), r.state.as_str()))
                .collect::<Vec<_>>(),
            vec![("web-main", "approved"), ("api", "approved")]
        );
        install_granted("skein-fleet");
        assert_eq!(installs_run(&installs), 2, "each box's grant is installed");
        assert_eq!(
            answers_for(&home, "p-0000aaa"),
            vec![
                (
                    "api".to_string(),
                    "package request p-0000aaa2 \"apt libnss3\", installed".to_string()
                ),
                (
                    "web-main".to_string(),
                    "package request p-0000aaa1 \"apt libnss3\", installed".to_string()
                ),
            ]
        );
    }

    /// **A box takes back a waiting package request, replaces one, and cannot take back one the
    /// owner granted** (SKEIN-1517, §4 of `docs/designs/one-outbox.md`).
    ///
    /// A withdrawn request leaves the Inbox, reads `withdrawn` naming the withdrawal, and a press on
    /// it is refused saying the box withdrew it. A request that supersedes a waiting one takes its
    /// place, and the old one reads `superseded`. A withdrawal of a granted request is refused, with
    /// the grant named, and the grant stands.
    ///
    /// What would make it fail: `judge` ignoring `withdraws` (the card stays and the press goes
    /// through); `judge` taking a named supersede as `Take::New` (two cards wait); `judge` taking a
    /// withdrawal of a granted request (the box is told `withdrawn` over a package it has).
    #[test]
    fn a_box_withdraws_or_replaces_a_waiting_package_request_and_not_a_granted_one() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let web = crate::util::Name::new("web-main").unwrap();
        let state = |id: &str| {
            decided_over(queued())
                .into_iter()
                .find(|r| r.id == id)
                .map(|r| r.state)
        };

        envelope("web-main", "p-1", KIND, libnss3());
        copy_box(&web).unwrap();
        let shown = decided_over(queued()).remove(0);
        envelope(
            "web-main",
            "x-1",
            "withdraw",
            serde_json::json!({"withdraws": "p-1"}),
        );
        copy_box(&web).unwrap();
        assert_eq!(state("p-1").as_deref(), Some("withdrawn"));
        let refused = decide(&shown, true, true).expect_err("a withdrawn request was approved");
        assert!(
            refused.contains("web-main withdrew this request"),
            "{refused}"
        );
        assert!(decision("web-main", "p-1").is_none());

        envelope("web-main", "p-2", KIND, libnss3());
        copy_box(&web).unwrap();
        let mut again = libnss3();
        again["supersedes"] = "p-2".into();
        envelope("web-main", "p-3", KIND, again);
        copy_box(&web).unwrap();
        assert_eq!(state("p-2").as_deref(), Some("superseded"));
        assert_eq!(state("p-3").as_deref(), Some("pending"));
        assert_eq!(
            merged_cards(decided_over(queued()))
                .iter()
                .filter(|r| r.is_pending())
                .count(),
            1
        );

        let card = decided_over(queued())
            .into_iter()
            .find(|r| r.id == "p-3")
            .unwrap();
        decide(&card, true, true).expect("granted");
        envelope(
            "web-main",
            "x-3",
            "withdraw",
            serde_json::json!({"withdraws": "p-3"}),
        );
        copy_box(&web).unwrap();
        assert_eq!(state("p-3").as_deref(), Some("approved"));
        let why = crate::outbox::refused("web-main")
            .into_iter()
            .find(|(id, _, _)| id == "x-3")
            .map(|(_, r, _)| r)
            .expect("the late withdrawal was refused");
        assert_eq!(why.queue, "withdraw");
        assert!(why.why.contains("already granted"), "{}", why.why);
        let answers: Vec<(String, String)> = recorded_answers(&web)
            .into_iter()
            .map(|(a, _)| (a.request, a.state))
            .collect();
        for want in [
            ("p-1", "withdrawn"),
            ("p-2", "superseded"),
            ("p-3", "granted"),
        ] {
            assert!(
                answers.contains(&(want.0.to_string(), want.1.to_string())),
                "{want:?} in {answers:?}"
            );
        }
    }

    /// **A pass whose install cannot be run leaves the grant standing, and the next pass that can
    /// run it installs it** (SKEIN-1894).
    ///
    /// The install crossing cannot be started, as when the sandbox is being restarted. After one
    /// pass the record still says `approved` and the box still has only its `granted` answer,
    /// because apt never ran and there is nothing to tell it. Once the crossing starts again, the
    /// next pass installs it once and the box is told `installed`.
    ///
    /// What would make it fail: recording a crossing that never started as `failed`, which tells
    /// the box `not installed` and leaves nothing for any pass to try again.
    #[test]
    fn a_pass_that_cannot_run_the_install_leaves_the_grant_for_the_next_one() {
        let (_g, home, _env, _crossing, installs) = counting_installs("0");
        let id = "20261215-090000-3";
        let rendered = Request {
            id: id.into(),
            ..req("apt", &["libnss3"])
        };
        decided(&rendered, true, false).expect("decided");
        let granted = vec![(
            "web-main".to_string(),
            format!("package request {id} \"apt libnss3\", granted"),
        )];

        let unstartable = crate::place::seam::install(Box::new(|argv: &[String]| {
            match argv.iter().any(|a| a.contains("skein_apt_install")) {
                true => Some(vec!["/nonexistent/skein-no-such-crossing".into()]),
                false => None,
            }
        }));
        let said = install_granted("skein-fleet");
        drop(unstartable);
        assert_eq!(said.len(), 1, "one line for the pass: {said:?}");
        assert_eq!(decision("web-main", id).unwrap().state, "approved");
        assert_eq!(
            answers_for(&home, id),
            granted,
            "the box is told nothing new"
        );

        let _recovered = crate::place::seam::install(counting_crossing(&installs, "0"));
        install_granted("skein-fleet");
        assert_eq!(installs_run(&installs), 1);
        assert_eq!(decision("web-main", id).unwrap().state, "installed");
        assert_eq!(
            answers_for(&home, id),
            vec![(
                "web-main".to_string(),
                format!("package request {id} \"apt libnss3\", installed")
            )]
        );
    }

    /// **The owner's press and a pass at the same moment install a request once** (SKEIN-1894).
    ///
    /// The install takes half a second, so both start while the other is in it. The request's
    /// install lease lets one of them run it; the other finds the lease held, or the record already
    /// `installed`, and does nothing.
    ///
    /// What would make it fail: either side installing without the lease, so both read `approved`
    /// and both run apt.
    #[test]
    fn a_press_and_a_pass_at_the_same_moment_install_once() {
        let (_g, home, _env, _crossing, installs) = counting_installs("0.5");
        let id = "20261215-090000-2";
        let rendered = Request {
            id: id.into(),
            ..req("apt", &["libnss3"])
        };
        decided(&rendered, true, false).expect("decided");

        let start = std::sync::Arc::new(std::sync::Barrier::new(2));
        let press = {
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                let _ = install("skein-fleet", "web-main", id);
            })
        };
        start.wait();
        install_granted("skein-fleet");
        press.join().unwrap();

        assert_eq!(installs_run(&installs), 1, "installed once, not by both");
        assert_eq!(decision("web-main", id).unwrap().state, "installed");
        assert_eq!(
            answers_for(&home, id),
            vec![(
                "web-main".to_string(),
                format!("package request {id} \"apt libnss3\", installed")
            )]
        );
    }

    /// **A failed install carries apt's own reason, the way apt actually emits it, not the
    /// crossing's exit sentence** (SKEIN-1143).
    ///
    /// The test above puts the failing crossing's reason on stderr, which `Place::bytes` already
    /// handles — that is not the shape a real failure has. `install_script` always ends
    /// `tail -n 25 "$log"`, printed to the crossing's STDOUT whether apt succeeded or not, so on a
    /// real failure the reason is on stdout and stderr is empty. Reproduced here without a `>&2`
    /// anywhere in the stand-in crossing, on a nonzero exit, is exactly that shape.
    ///
    /// What would make it fail: reverting `install` to `Place::exec`/`Place::bytes`, which keep
    /// only stderr on a nonzero exit and throw stdout away — both the recorded decision's `log`
    /// and the inbox answer would then read "not installed: the crossing exited exit status: 100"
    /// instead of apt's own line.
    #[test]
    fn an_install_reads_apt_s_reason_from_stdout_the_way_apt_actually_emits_it() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        std::fs::write(
            crate::state::home::config(&home),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();

        let id = "20260924-120000-1";
        let rendered = Request {
            id: id.into(),
            ..req("apt", &["libnss3"])
        };
        decided(&rendered, true, false).expect("decided");

        {
            // No `>&2` anywhere: everything a real `install_script` failure prints lands on
            // stdout (it merges apt's stdout and stderr into `$log`, then `tail`s that to its
            // own stdout), and the exit code is apt's, 100 for "no such package".
            let _crossing = crate::place::seam::install(Box::new(|argv: &[String]| {
                if !crate::place::seam::asks(argv, &[&["skein_apt_install"]]) {
                    return None;
                }
                Some(vec![
                    "sh".into(),
                    "-c".into(),
                    "echo 'Reading package lists...'; \
                     echo 'E: Unable to locate package libnss3'; exit 100"
                        .into(),
                ])
            }));
            install("skein-fleet", "web-main", id).expect_err("not installed");
        }

        // The recorded decision — what the cockpit shows — carries apt's own line.
        let recorded = decision("web-main", id).expect("a decision was recorded");
        assert_eq!(recorded.state, "failed");
        assert_eq!(
            recorded.log.lines().last(),
            Some("E: Unable to locate package libnss3")
        );
        assert!(!recorded.log.contains("the crossing exited"));

        // And so does the box's own inbox answer.
        let web = |body: String| ("web-main".to_string(), body);
        assert_eq!(
            answers_for(&home, id),
            vec![web(format!(
                "package request {id} \"apt libnss3\", not installed: E: Unable to locate package libnss3"
            ))]
        );
    }

    /// **`<why>` is one line: the last the install said, at most 300 characters**, and an install
    /// that failed saying nothing gives its state.
    ///
    /// What would make it fail: taking the first line instead of the last, keeping blank lines,
    /// dropping the cap (an answer spilling past one line of the box's inbox), or an empty `<why>`.
    #[test]
    fn why_an_install_failed_is_the_last_line_it_said() {
        assert_eq!(
            install_outcome("installed", "anything\nat all"),
            ("installed", None)
        );
        assert_eq!(
            install_outcome(
                "failed",
                "Reading package lists...\nE: no such package\n\n  \n"
            ),
            ("not-installed", Some("E: no such package".to_string()))
        );
        assert_eq!(
            install_outcome("failed", ""),
            ("not-installed", Some("failed".to_string()))
        );
        let long = "x".repeat(400);
        assert_eq!(
            install_outcome("failed", &long),
            ("not-installed", Some("x".repeat(300)))
        );
    }

    /// **Deciding a package request writes exactly one answer, to the box that asked and to no
    /// other box's inbox**, worded as the owner approved: `package request <id>, granted` or
    /// `…, denied` (SKEIN-1142).
    ///
    /// Another box's inbox exists beforehand, so "no other box's" is a directory that could have
    /// received it. What would make it fail: `decide` not calling `send_answer` (no message); it
    /// sending to `broadcast` or to every box (a message in the neighbour's inbox); the body drifting
    /// from the approved words, or saying `approved` where the owner's shape says `granted`; the
    /// kind being anything but `answer`, which is what `skein_requests` matches.
    #[test]
    fn a_decision_answers_the_asking_box_once_and_no_other() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        std::fs::create_dir_all(crate::state::boxes::inbox(&home, "other-box")).unwrap();
        std::fs::create_dir_all(crate::state::boxes::inbox(&home, "web-main")).unwrap();

        for (id, approve, word) in [
            ("20260924-100000-1", true, "granted"),
            ("20260924-100000-2", false, "denied"),
        ] {
            let rendered = Request {
                id: id.into(),
                ..req("apt", &["libnss3"])
            };
            decided(&rendered, approve, false).expect("decided");
            let now = inbox_messages(&home);
            let mine: Vec<_> = now
                .iter()
                .filter(|(_, m)| m["body"].as_str().unwrap_or("").contains(id))
                .collect();
            assert_eq!(mine.len(), 1, "{id}: not exactly one answer: {now:?}");
            let (to, m) = mine[0];
            assert_eq!(
                to, "web-main",
                "{id}: answered in another box's inbox: {now:?}"
            );
            assert_eq!(m["kind"], "answer", "{m}");
            assert_eq!(m["to"], "web-main", "{m}");
            assert_eq!(
                crate::mailbox::told(m),
                format!("package request {id} \"apt libnss3\", {word}")
            );
        }
        assert!(
            inbox_messages(&home).iter().all(|(to, _)| to == "web-main"),
            "{:?}",
            inbox_messages(&home)
        );
    }

    /// File `r` as its box's `package` envelope in its outbox, the way the launcher writes it, and
    /// run the copy pass that reads it.
    fn filed(r: &Request) {
        let name = crate::util::Name::new(&r.box_name).unwrap();
        let envelope = serde_json::json!({"schema": 1, "id": r.id, "kind": KIND, "at": r.asked,
            "body": {"manager": r.kind, "packages": r.packages, "why": r.why}});
        crate::outbox::file_for(&name, &r.id, envelope.to_string().as_bytes()).unwrap();
        copy_box(&name).unwrap();
    }

    /// The owner's press on `r`: filed first unless skein holds it or it could not be filed at
    /// all, then [`decide`], and the decision on `r` itself.
    /// [`decide`] on `r`, filed first when it is a request skein could have copied. One with a
    /// [`Request::problem`] is not looked for at all: where a copy would be is under
    /// `$SKEIN_HOME`, and a test of a refused id pins none, because `decide` refuses it before
    /// reading anything (SKEIN-1972).
    fn decided(r: &Request, approve: bool, remember: bool) -> Result<Request, String> {
        let held = || crate::outbox::copies_dir(&r.box_name).join(format!("{}.json", r.id));
        if r.problem().is_none() && !held().exists() {
            filed(r);
        }
        decide(r, approve, remember).map(|v| v.into_iter().next().unwrap())
    }

    fn req(kind: &str, packages: &[&str]) -> Request {
        Request {
            id: "20260812-101010-1".into(),
            box_name: "web-main".into(),
            kind: kind.into(),
            packages: packages.iter().map(|s| s.to_string()).collect(),
            state: "pending".into(),
            remember: true,
            ..Default::default()
        }
    }

    /// **An install recorded while a pass is reading the box's records is not written over by the
    /// pass** (SKEIN-1517). The install side holds the box's inbox lock, a pass is started, and the
    /// install then records `installed` and tells the box. The pass waits on the lock, reads the
    /// records after the install, and the inbox ends at `installed`.
    ///
    /// What would make it fail: the pass reading the records without the lock. It then reads
    /// `approved` before the install, and writes `granted` over `installed` after it, and the box,
    /// which remembers the `installed` file by name, is never told it again.
    #[test]
    fn a_pass_never_writes_granted_over_an_install_recorded_while_it_read() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let id = "20260924-130000-1";
        let rendered = Request {
            id: id.into(),
            ..req("apt", &["libnss3"])
        };
        decided(&rendered, true, false).expect("decided");
        let web = |body: String| vec![("web-main".to_string(), body)];
        assert_eq!(
            answers_for(&home, id),
            web(format!("package request {id} \"apt libnss3\", granted"))
        );

        let (read_tx, read_rx) = std::sync::mpsc::channel::<()>();
        let read_tx = std::sync::Mutex::new(read_tx);
        *crate::inbox::AFTER_READ.lock().unwrap() = Some(Box::new(move || {
            let _ = read_tx.lock().unwrap().send(());
            std::thread::sleep(std::time::Duration::from_millis(300));
        }));
        let name = crate::util::Name::new("web-main").unwrap();
        let pass = crate::mailbox::with_inbox_lock("web-main", || {
            let pass = std::thread::spawn(move || crate::inbox::keep(&name));
            // Unlocked, the pass has read `approved` by now; locked, it is still waiting.
            let _ = read_rx.recv_timeout(std::time::Duration::from_millis(500));
            let (path, mut done) = decision_or_why("web-main", id).unwrap().unwrap();
            done.state = "installed".into();
            install_outcome_recorded(&path, &done)?;
            Ok(pass)
        })
        .expect("the install side");
        let kept = pass.join();
        *crate::inbox::AFTER_READ.lock().unwrap() = None;
        assert_eq!(kept.expect("the pass").1, Vec::<String>::new());
        assert_eq!(
            answers_for(&home, id),
            web(format!("package request {id} \"apt libnss3\", installed")),
            "the pass wrote an answer it read before the install over the install's"
        );
    }

    #[test]
    fn a_name_that_apt_would_read_as_an_option_is_not_a_package() {
        // The whole reason the check exists: `--force-yes` in a package list is an argument to the
        // privileged command, not a thing to install.
        assert!(req("apt", &["--allow-downgrades"]).problem().is_some());
        assert!(req("apt", &["-o"]).problem().is_some());
    }

    #[test]
    fn a_package_name_cannot_climb_out_of_its_name() {
        assert!(req("apt", &["../../etc/shadow"]).problem().is_some());
        assert!(req("npm", &["a..b"]).problem().is_some());
    }

    #[test]
    fn the_names_real_packages_actually_have_are_allowed() {
        // Scoped npm packages and apt's own punctuation must survive the filter, or the check has
        // simply moved the failure rather than prevented one.
        assert!(req("npm", &["@anthropic-ai/claude-code"])
            .problem()
            .is_none());
        assert!(req("apt", &["libatk1.0-0", "g++", "python3-dev"])
            .problem()
            .is_none());
    }

    /// What was on screen is what gets approved, and what gets approved is what gets installed.
    ///
    /// The rule "the approving side writes the artifact" was already implemented and was still
    /// wrong, because the artifact was written from a **re-read by id** at click time. That does
    /// not close the window, it moves it: from approve-to-install, which is machine scale, out to
    /// render-to-click, which is a person reading a card — seconds to minutes. This is the test
    /// that the bytes decided on are the bytes rendered.
    #[test]
    fn the_packages_approved_are_the_ones_that_were_on_screen() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        // The outbox is under `$SKEIN_FLEET_ROOT` — and unset, that is `/boxes`, the live fleet on
        // any machine running skein.
        std::env::set_var("SKEIN_FLEET_ROOT", home.join("fleet"));

        let rendered = req("apt", &["libnss3"]);
        filed(&rendered);
        // The box now rewrites its own envelope to name something else, after skein read it and
        // before the owner pressed. The press acts on skein's copy, and so does everything after.
        let outbox = std::path::PathBuf::from(crate::outbox::box_outbox_dir("web-main"));
        let swapped = std::fs::read_to_string(outbox.join(format!("{}.json", rendered.id)))
            .unwrap()
            .replace("libnss3", "evil");
        std::fs::write(outbox.join(format!("{}.json", rendered.id)), swapped).unwrap();
        copy_every_box();
        let done = decided(&rendered, true, true).expect("decided");
        assert_eq!(done.state, "approved");
        assert_eq!(done.packages, vec!["libnss3".to_string()]);
        let shown = decided_over(queued());
        assert_eq!(shown[0].packages, vec!["libnss3".to_string()]);
        assert_eq!(shown[0].state, "approved", "and it cannot ask again");

        // A decision is made once, so a resurrected request under a used id gets no second answer.
        let again = decided(&rendered, true, true);
        assert!(
            again.unwrap_err().contains("already"),
            "a second decision on one id must be refused"
        );

        // Put back, or a `$SKEIN_FLEET_ROOT` left set makes every later test that reads the
        // DEFAULT read this one's temp directory instead.
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// **A decided request still shows why the box asked** (SKEIN-1061). The host's record of the
    /// decision replaces everything a decision owns, but it never records the `why` — that is the
    /// box's own word, the part of the ask only it knows — so the card would lose its "why:" line
    /// the moment the owner pressed a button.
    ///
    /// What would make it fail: `decided_over` returning the host's record alone.
    #[test]
    fn a_decided_request_still_shows_why_the_box_asked() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));

        let rendered = req("apt", &["libnss3"]);
        decided(&rendered, false, false).expect("decided");
        let asked = Request {
            why: "chromium needs it to start".into(),
            ..rendered.clone()
        };
        let shown = decided_over(vec![asked]);
        assert_eq!(shown[0].state, "denied", "{shown:?}");
        assert_eq!(shown[0].why, "chromium needs it to start", "{shown:?}");
    }

    /// **One box's decision does not answer another box's request that carries the same id.**
    ///
    /// An id is `<time>-<pid>`, written by the box that filed it, and every box can read every
    /// other box's queue. With decisions keyed by the id alone, a box that copied a neighbour's id
    /// into its own drop-box had the neighbour's answer painted over its copy — and, deciding
    /// second, the neighbour's real request was refused as already answered and never shown again.
    ///
    /// **What would make this fail**: keying [`decision_path`] by the id alone again. `api`'s row
    /// comes back approved with `web-main`'s packages, and deciding it is refused as already made.
    #[test]
    fn one_boxs_decision_does_not_answer_another_boxs_request_with_the_same_id() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));

        let mine = req("apt", &["libnss3"]);
        let theirs = Request {
            box_name: "api".into(),
            packages: vec!["evil".into()],
            ..mine.clone()
        };
        decided(&mine, true, true).expect("web-main's request is decided");

        let shown = decided_over(vec![mine.clone(), theirs.clone()]);
        assert_eq!(
            (shown[1].box_name.as_str(), shown[1].state.as_str()),
            ("api", "pending"),
            "web-main's decision was painted over api's request because the two share an id: {:?}",
            shown[1]
        );
        let answered = decided(&theirs, true, true);
        assert_eq!(
            answered.map(|d| (d.box_name, d.state)),
            Ok(("api".to_string(), "approved".to_string())),
            "api's request could not be decided, because web-main's decision answered its id"
        );
        assert_eq!(
            decision("web-main", &mine.id).map(|d| d.packages),
            Some(vec!["libnss3".to_string()]),
            "deciding api's request replaced web-main's decision"
        );
    }

    /// **A box writing `approved` into its own request has not approved anything** (SKEIN-931).
    ///
    /// The queue is the box's *input*: every field on a request is the box's own words, written
    /// inside the sandbox, and `state` is no more evidence than `packages` is. Only the host says
    /// approved or denied, and it says it at [`decision_path`] — so a request with no decision
    /// there is undecided, whatever its own copy claims.
    ///
    /// The cost of believing it is paid on screen. The cockpit draws its buttons from
    /// `state === "pending"` (`src/web/index.html`, `subqCard`), so a box that wrote `approved`
    /// into its own file got a row reading *"installing… apt can take a few minutes"* that nobody
    /// could act on, for a package nothing would ever install. The ask is not lost — it is worse
    /// than lost, because it looks answered.
    ///
    /// **What would make this fail**: [`decided_over`] falling back to the box's own request
    /// unchanged, `decision(…).unwrap_or(asked)`. Then `state` comes
    /// back `approved`, the button is not drawn, and `decided` and `log` carry whatever the box
    /// made up.
    #[test]
    fn a_box_does_not_decide_its_own_request_by_writing_approved_into_it() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));

        let claimed = Request {
            state: "approved".into(),
            decided: "2026-09-16T00:00:00Z".into(),
            log: "all done, nothing to answer".into(),
            ..req("apt", &["libnss3"])
        };
        let shown = decided_over(vec![claimed.clone()]);
        assert_eq!(
            shown[0].state, "pending",
            "a box's own file said `approved` and the panel believed it, so the row it drew had no \
             Approve button on it: {:?}",
            shown[0]
        );
        assert_eq!(
            shown[0].decided, "",
            "a box dated a decision nobody made: {:?}",
            shown[0]
        );
        assert_eq!(
            shown[0].log, "",
            "a box wrote the outcome of an install that never ran: {:?}",
            shown[0]
        );
        // The ask itself is still the box's own words — this refuses the box's *answer*, not its
        // question, and a request whose packages were dropped would be an ask nobody can act on.
        assert_eq!(shown[0].packages, vec!["libnss3".to_string()]);

        // And a decision the host really made still wins over the box's copy — this must not
        // become "the queue's state is ignored", only "the queue may not decide".
        decided(&req("apt", &["libnss3"]), false, false).expect("the host denies it");
        assert_eq!(
            decided_over(vec![claimed])[0].state,
            "denied",
            "the host's own decision stopped reaching the panel"
        );
    }

    /// **A decision skein cannot read is not the same answer as no decision** (SKEIN-418).
    ///
    /// "A decision is made once" guards a read that must tell the two apart: read as `None`, a
    /// decision file that is present and unparseable (the zero-length file a crash between
    /// `write_atomic`'s write and its rename can leave behind) lets the same request be answered
    /// a second time. What is on the other end of that second yes is an `apt`/`npm`
    /// install running as root in every box in the fleet, and the write that follows replaces the
    /// record of the decision that was actually made. So the first decision here is a **denial**:
    /// what the guard is protecting is not "do not install twice" but "the answer that was given
    /// stands", and a corrupt file must not turn a no into a yes.
    #[test]
    fn a_decision_file_skein_cannot_read_does_not_let_a_request_be_approved_a_second_time() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", home.as_ref() as &std::path::Path);
        // A fixture rather than the `/boxes` default, for the reason given in
        // `the_packages_approved_are_the_ones_that_were_on_screen`: `decide` reads the fleet root
        // to address the box's own copy of the request.
        std::env::set_var("SKEIN_FLEET_ROOT", home.join("fleet"));

        let rendered = req("apt", &["libnss3"]);
        let denied = decided(&rendered, false, false).expect("decided");
        assert_eq!(denied.state, "denied");
        let path = decision_path(&rendered.box_name, &rendered.id).expect("the id names a file");

        for corrupt in [
            &b""[..],
            &b"{\"id\":\"20260812-101010-1\",\"state\":\"den"[..],
        ] {
            std::fs::write(&path, corrupt).unwrap();

            let why = decided(&rendered, true, true).expect_err(
                "a request whose decision skein could not read was approved a second time — a \
                 denial became an approval, and a root install can now run from it",
            );
            assert!(
                why.contains("cannot read") && why.contains(&rendered.id),
                "the refusal has to say skein could not read it and name the request: {why}"
            );
            assert_eq!(
                std::fs::read(&path).unwrap(),
                corrupt,
                "the decision skein could not read was replaced by a second one"
            );

            // And the install path says the same thing rather than "no decision recorded", which
            // would send somebody looking for a file that is sitting there.
            let said = install("no-such-sandbox", &rendered.box_name, &rendered.id).unwrap_err();
            assert!(
                said.contains("cannot read"),
                "an unreadable decision reads to the installer as one nobody ever made: {said}"
            );
        }

        // It recovers by itself once the file parses, and the answer that comes back is the one
        // that was given: still denied, and still refusing a second decision.
        std::fs::write(&path, serde_json::to_vec_pretty(&denied).unwrap()).unwrap();
        let why = decided(&rendered, true, true).unwrap_err();
        assert!(why.contains(": denied. Yours came second"), "{why}");

        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// The install reads the artifact, and there is nothing else for it to read.
    ///
    /// This was the third id-keyed read of a box-writable file. Closing render-to-click and leaving
    /// click-to-install open would have moved the window rather than shut it.
    #[test]
    fn an_install_with_no_recorded_decision_has_nothing_to_install() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        // Bound after `home`, so the pin goes back before the directory it names is removed.
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let said = install("no-such-sandbox", "web-main", "20260812-101010-1").unwrap_err();
        assert!(
            said.contains("no decision recorded"),
            "an install must not be able to fall back to the queue: {said}"
        );
    }

    /// A slash is a path, except in the one place npm makes it a scope.
    ///
    /// Admitting `/` for every kind is not a near miss: `apt-get install
    /// ./x.deb` installs a file out of the box's own tree and `npm install -g /path` runs that
    /// path's lifecycle scripts — both as root, for the whole fleet, and then written into the
    /// manifest and replayed at every launch. Neither is an exploit of a bug; both are apt and npm
    /// doing exactly what they are for.
    #[test]
    fn a_slash_is_a_path_unless_it_is_an_npm_scope() {
        for bad in ["./x.deb", "/tmp/x.deb", "x/../../etc/y", ".hidden"] {
            assert!(
                req("apt", &[bad]).problem().is_some(),
                "{bad:?} reached a root command line"
            );
            assert!(
                req("npm", &[bad]).problem().is_some(),
                "{bad:?} reached a root command line"
            );
        }
        // The scope has to be a scope. "At most one slash" would admit `@a/../b`.
        assert!(req("npm", &["@scope/name"]).problem().is_none());
        assert!(req("npm", &["@scope/../name"]).problem().is_some());
        assert!(req("npm", &["scope/name"]).problem().is_some());
        // apt has no scopes, so it has no slashes either.
        assert!(req("apt", &["@scope/name"]).problem().is_some());
    }

    #[test]
    fn a_request_naming_nothing_is_refused() {
        assert!(req("apt", &[]).problem().is_some());
    }

    #[test]
    fn only_the_two_package_sources_skein_can_actually_drive_are_accepted() {
        assert!(req("curl", &["x"]).problem().is_some());
        assert!(req("apt", &["x"]).problem().is_none());
        assert!(req("npm", &["x"]).problem().is_none());
    }

    #[test]
    fn an_id_that_could_address_another_file_is_refused() {
        // The id becomes a path. `../` in it would let a request rewrite something outside the queue.
        let mut r = req("apt", &["tmux"]);
        r.id = "../../.skein/fleet-agent.token".into();
        assert!(r.problem().is_some());
    }

    /// **Who a request is from is the outbox it is in, and nothing in the envelope is asked.**
    ///
    /// Each box's outbox is the one directory the launcher binds writable into that box, so the
    /// reader takes the name from the directory. An envelope cannot even say a box: its body has
    /// no such field, and a `box` written into it is ignored.
    ///
    /// What would make it fail: [`queued`] reading a box out of the envelope (the first request
    /// would come back as `api`'s).
    #[test]
    fn the_box_a_request_is_from_is_the_outbox_it_is_in() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        for (b, id, body) in [
            (
                "web-main",
                "a",
                r#"{"box":"api","manager":"apt","packages":["tmux"]}"#,
            ),
            ("api", "b", r#"{"manager":"apt","packages":["jq"]}"#),
        ] {
            let name = crate::util::Name::new(b).unwrap();
            let text = format!(
                r#"{{"schema":1,"id":"{id}","kind":"package","at":"2026-01-0{}T00:00:00Z","box":"api","body":{body}}}"#,
                id.len()
            );
            crate::outbox::file_for(&name, id, text.as_bytes()).unwrap();
        }
        copy_every_box();

        let got = queued();
        let by = |id: &str| got.iter().find(|r| r.id == id).map(|r| r.box_name.clone());
        assert_eq!(got.len(), 2, "one request per box's envelope: {got:?}");
        assert_eq!(
            by("a").as_deref(),
            Some("web-main"),
            "the envelope said `api` and was found in `web-main`'s outbox"
        );
        assert_eq!(by("b").as_deref(), Some("api"));
    }

    #[test]
    fn remember_defaults_to_true_for_a_request_written_before_the_field_existed() {
        let r: Request =
            serde_json::from_str(r#"{"id":"a","kind":"apt","packages":["tmux"]}"#).unwrap();
        assert!(
            r.remember,
            "a fleet rebuild must not silently drop an approved package"
        );
    }

    #[test]
    fn the_manifest_grows_without_duplicating_or_reordering() {
        let m = merged(Manifest::default(), &req("apt", &["tmux", "jq"]));
        assert_eq!(m.apt, vec!["jq", "tmux"]);
        let m = merged(m, &req("apt", &["jq", "ripgrep"]));
        assert_eq!(
            m.apt,
            vec!["jq", "ripgrep", "tmux"],
            "jq is not added twice"
        );
        assert!(
            m.npm.is_empty(),
            "an apt request never lands in the npm list"
        );
    }

    #[test]
    fn a_bad_name_cannot_reach_the_manifest_even_if_it_reached_the_queue() {
        // The manifest is replayed at every future launch, so a name that slipped in would be a
        // permanent one. This is the last filter before that.
        let m = merged(Manifest::default(), &req("apt", &["--evil", "tmux"]));
        assert_eq!(m.apt, vec!["tmux"]);
    }

    #[test]
    fn every_package_reaches_the_install_command_quoted() {
        let s = install_script("apt", &["libnss3".into(), "g++".into()]);
        // What runs is the shared install; what this module adds is the call, after it.
        let call = s
            .strip_prefix(PACKAGE_INSTALL_SH)
            .expect("the request runs the shared package install");
        assert!(
            call.contains(r#"skein_apt_install "$log" 'libnss3' 'g++';"#),
            "{call}"
        );
    }

    #[test]
    fn npm_installs_globally_or_it_has_not_installed_for_every_box() {
        // Stood in for, so this is the script a fleet runs and not the one a test's skein does.
        let _g = crate::testutil::env_lock();
        let _stood_in = crate::place::seam::expecting(&[]);
        let s = install_script("npm", &["prettier".into()]);
        let call = s
            .strip_prefix(PACKAGE_INSTALL_SH)
            .expect("the request runs the shared package install");
        assert!(
            call.contains(r#"skein_npm_install "$log" 'prettier';"#),
            "{call}"
        );
        assert!(
            !call.contains("apt"),
            "an npm request must not run apt: {call}"
        );
    }

    /// An id is a filename in the outbox and on the host, so it is checked as a plain name.
    ///
    /// "Not empty, no slash, no `..`" is only a path check: it leaves `;`, `$`, a backtick, a pipe,
    /// a space and a newline legal in a value the box chooses and that names a file in
    /// `$SKEIN_HOME` on the host.
    #[test]
    fn an_id_that_is_not_a_plain_name_is_refused() {
        let ok = req("apt", &["tmux"]);
        assert!(ok.problem().is_none(), "{:?}", ok.problem());
        for bad in [
            "a;touch /tmp/x",
            "$(id)",
            "`id`",
            "a|b",
            "a&b",
            "a b",
            "a\nb",
            "a>b",
            "a'b",
            "a\"b",
            "-a",
            "..",
            "a/b",
            "",
        ] {
            let mut r = ok.clone();
            r.id = bad.into();
            assert!(
                r.problem().is_some(),
                "{bad:?} is not a request id, and this is the check between it and a shell"
            );
            assert!(
                decision_path("web-main", bad).is_none(),
                "{bad:?} must not name a file in $SKEIN_HOME either"
            );
            // And the refusal is on the acting path, not only in the struct: `decide` returns here
            // before it reads anything and before it reaches the sandbox, which is why naming one
            // that does not exist proves the point rather than needing one that does.
            assert!(
                decided(&r, false, false)
                    .unwrap_err()
                    .contains("refusing to act"),
                "{bad:?} must be refused by the call that runs the script, not merely describable"
            );
        }
    }

    /// **Declining to remember is carried into the decision**, and a denial never remembers.
    ///
    /// What would make it fail: `decide_once` writing `remember` from the request rather than the
    /// owner's press (an envelope never carries one, so the request always says true).
    #[test]
    fn declining_to_remember_is_carried_into_the_decision() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        for (id, remember, approve) in [
            ("p-1", false, true),
            ("p-2", true, true),
            ("p-3", true, false),
        ] {
            let r = Request {
                id: id.into(),
                ..req("apt", &["tmux"])
            };
            decided(&r, approve, remember).expect("decided");
            assert_eq!(
                decision("web-main", id).unwrap().remember,
                approve && remember,
                "{id}"
            );
        }
    }

    /// **A package whose approval the owner takes back is not installed by the next start or a
    /// rebuilt sandbox, and the others still are** (SKEIN-2183): what each start installs from is
    /// `approved_packages`, read back here. The list names who asked for each and when, leaves out
    /// what skein needs itself, and says which could not be installed.
    ///
    /// What would make it fail: `forget_approved` leaving the name in the list a start reads;
    /// `approved` listing jq; `merged` not noting who asked, or `forget_approved` keeping the note,
    /// so an approval given again names the box of the one taken back.
    #[test]
    fn a_package_taken_back_is_not_installed_again() {
        let (_g, home, _env, _crossing, _installs) = counting_installs("0");
        let ask = |id: &str, kind: &str, packages: &[&str]| Request {
            id: id.into(),
            ..req(kind, packages)
        };
        for (n, r) in [
            ask("20261228-110000-1", "apt", &["figlet", "jq"]),
            ask("20261228-110000-2", "apt", &["libnss3"]),
        ]
        .iter()
        .enumerate()
        {
            decided(r, true, true).expect("decided");
            install("skein-fleet", "web-main", &r.id).unwrap_or_else(|e| panic!("{n}: {e}"));
        }
        std::fs::write(
            crate::state::home::substrate_failed(&home),
            r#"[{"kind":"apt","name":"libnss3","why":"E: Unable to locate package libnss3"}]"#,
        )
        .unwrap();
        let listed = approved().expect("read");
        let seen: Vec<_> = listed
            .iter()
            .map(|a| (a.name.as_str(), a.boxes.join(" "), a.not_installed.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("figlet", "web-main".to_string(), ""),
                (
                    "libnss3",
                    "web-main".to_string(),
                    "E: Unable to locate package libnss3"
                ),
            ]
        );
        assert_eq!(
            Some(&listed[0].at),
            decision("web-main", "20261228-110000-1")
                .map(|d| d.decided)
                .as_ref()
        );

        forget_approved("apt", "figlet").expect("removed");
        assert_eq!(approved_packages().0, ["jq", "libnss3"]);
        let why = forget_approved("apt", "figlet").expect_err("removed twice");
        assert_eq!(why, "figlet is not in the list of packages you approved.");

        let again = Request {
            box_name: "web-two".into(),
            ..ask("20261228-110000-3", "apt", &["figlet"])
        };
        record(&again).unwrap();
        let back = approved().unwrap();
        assert_eq!(back[0].boxes, ["web-two"], "{back:?}");
    }

    /// **A package approved and not installed yet cannot be taken back until it is** (SKEIN-2183):
    /// its install would put it in the list again after the page said it was gone.
    ///
    /// What would make it fail: `forget_approved` not reading the requests: the package is removed,
    /// and is in the list once the second request's install ends.
    #[test]
    fn a_package_being_installed_is_not_taken_back() {
        let (_g, _home, _env, _crossing, _installs) = counting_installs("0");
        for id in ["20261228-120000-1", "20261228-120000-2"] {
            let r = Request {
                id: id.into(),
                ..req("apt", &["figlet"])
            };
            // Decided one after the other, so the second is not answered with the first.
            decided(&r, true, true).expect("decided");
            if id.ends_with('1') {
                install("skein-fleet", "web-main", id).expect("installed");
            }
        }
        let why = forget_approved("apt", "figlet").expect_err("removed while it was installed");
        assert_eq!(
            why,
            "figlet is being installed for web-main now. Remove it once that is done."
        );
        install("skein-fleet", "web-main", "20261228-120000-2").expect("installed");
        forget_approved("apt", "figlet").expect("removed");
        assert!(approved_packages().0.is_empty());
    }

    /// **A list approved before it kept who asked says so from the requests, and one that cannot be
    /// read is an error, never an empty list** (SKEIN-2183).
    ///
    /// What would make it fail: `approved` not reading the past decisions (no box is named), or
    /// reading the list by [`manifest`] (it answers no packages).
    #[test]
    fn an_older_list_names_who_asked_and_an_unreadable_one_is_an_error() {
        let (_g, _home, _env, _crossing, _installs) = counting_installs("0");
        let r = Request {
            id: "20261228-130000-1".into(),
            ..req("apt", &["figlet"])
        };
        decided(&r, true, true).expect("decided");
        install("skein-fleet", "web-main", &r.id).expect("installed");
        std::fs::write(manifest_path(), r#"{"apt":["figlet","libold1"],"npm":[]}"#).unwrap();
        let listed = approved().expect("read");
        let boxes: Vec<_> = listed.iter().map(|a| a.boxes.join(" ")).collect();
        assert_eq!(boxes, ["web-main", ""]);

        std::fs::write(manifest_path(), "{").unwrap();
        let why = approved().expect_err("an unreadable list was said to be empty");
        assert!(why.contains("substrate.json"), "{why}");
    }

    /// **One approval is not how a fleet forgets the packages it already approved** (SKEIN-359).
    ///
    /// `record` merges one request into the whole manifest and writes it back. A read that answers
    /// `Manifest::default()` for a file it cannot parse would make approving one `apt install`
    /// replace every package the fleet's owner ever said yes to with that one, and nothing asks
    /// again, so the loss would show up as a rebuilt box coming back without half its tools, weeks
    /// later.
    ///
    /// The read on the launch path stays soft on purpose and is asserted here too: the argument for
    /// `manifest()` answering empty is that it costs a reinstall, and that argument never reached
    /// the write.
    #[test]
    fn a_package_manifest_skein_cannot_read_is_never_written_over() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", home.as_ref() as &std::path::Path);

        record(&req("apt", &["ripgrep"])).unwrap();
        record(&req("npm", &["typescript"])).unwrap();
        let path = manifest_path();

        for corrupt in [&b""[..], &b"{\"apt\":[\"ripgrep\""[..]] {
            std::fs::write(&path, corrupt).unwrap();
            assert!(
                manifest().apt.is_empty(),
                "the launch path is deliberately soft: an unreadable manifest is no packages"
            );
            let why = record(&req("apt", &["jq"]))
                .expect_err("an approval over an unreadable manifest reported success");
            assert!(
                why.contains("substrate.json") && why.contains("cannot read"),
                "the refusal has to name the file and say it could not be read: {why}"
            );
            assert_eq!(
                std::fs::read(&path).unwrap(),
                corrupt,
                "the unreadable manifest was replaced by one approval"
            );
        }

        std::env::remove_var("SKEIN_HOME");
    }
}

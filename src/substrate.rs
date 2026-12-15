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
//! **Who a request is from is the directory it is in.** This paragraph used to end "a request
//! proves *that* it was filed, never *by whom*", and that was true of a queue that was one shared
//! read-write directory: any box could file under another box's name, and the only thing against it
//! was `$SKEIN_BOX` — an environment variable of a process the box owns. The queue is now
//! `requests/<box>/`, created by the launcher outside the namespace and bound read-write into that
//! box alone (`box-session.sh`, the drop-box block), which is the order architecture §8.4 asks for:
//! bind the artifact, make the request path per box, then unmask. So [`list`] takes the box from
//! the path and overwrites the field, and no value a box wrote decides who it is.
//!
//! What that does *not* buy, and is worth naming rather than implying otherwise: boxes share a uid
//! and the queue root is readable, so a box can still read every other box's asks. This gate is a
//! chokepoint and an audit trail, as the paragraph above says; the per-box path makes the trail
//! attributable, not the fleet compartmented.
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

use crate::place::own_sandbox;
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
fn package_is_nameable(kind: &str, p: &str) -> bool {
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
/// An id is three things and used to be checked as one of them. It is a **filename in the queue** —
/// `<queue>/<box>/<id>.json`, inside the sandbox. It is a **filename on the host**, which
/// [`decision_path`] files under `$SKEIN_HOME`. And it is a **shell word**, because
/// [`decision_script`] and [`log_script`] name the queue file in scripts the host runs. The box name
/// beside it is now two of those three — a directory in the queue and a word in the same scripts —
/// and is checked at [`Request::problem`] by [`crate::util::valid_name`], which is what
/// [`crate::gitgate`] already asked of it.
///
/// The old check — not empty, no slash, no `..` — is a path check, and it left `;`, `$`, a
/// backtick, a pipe, an ampersand, a space and a newline all legal in the one field on a request
/// that a box writes and nothing else constrains.
///
/// A whitelist of shapes, like [`package_is_nameable`] above it and for the same stated reason: a
/// blacklist is a list of the attacks somebody thought of. Every id this fleet files is
/// `date -u +%Y%m%d-%H%M%S-$$` (`box-session.sh`, `ask`), which this admits with room to spare.
///
/// **Its own copy rather than [`crate::gitgate`]'s**, deliberately. The two queues are separate
/// gates with separate id spaces, and a shared check would mean one of them could not tighten
/// without the other. It is also not what makes the scripts safe — they quote — which is why
/// having two is cheap: neither is load-bearing alone.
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
        // The box is a **path component** now that the queue is per box: [`decision_script`] and
        // [`log_script`] name `<queue>/<box>/<id>.json`, so it is checked exactly as the id is, and
        // for the second reason too — a request whose box the host cannot name is one it cannot say
        // who filed. That is what an empty name means here: [`queued`] stamps the empty string
        // on a file found directly under the queue root, from before it was split per box. Such a
        // request is shown and refused, rather than dropped, because a person seeing an ask they
        // cannot act on is recoverable and an ask nobody sees is not.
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

/// The queue root, and **one directory below it is a box's identity**.
///
/// A request lives at `requests/<box>/<id>.json`. The launcher creates that directory outside the
/// box's mount namespace and binds it — alone — read-write into that box, so a request that landed
/// there landed there because that box wrote it. The root itself is read-only in every box, which
/// is what makes the one writable directory mean something. Everything else about a request is a
/// value the box chose, the `box` field included, which is why [`list`] overwrites that field from
/// the path rather than reading it.
pub(crate) fn requests_dir() -> String {
    format!("{}/requests", substrate_dir())
}

/// One box's drop-box in that queue — the directory the launcher makes and binds, and the only path
/// under `.skein` a box can write.
///
/// It exists because the drop-box has to be *removable* by the same spelling that reads it:
/// destroying a box leaves this directory behind, which `fleet::forget_departed_box` now sweeps
/// (SKEIN-736), and a `format!("{}/requests/{name}", …)` written over there would be a second
/// spelling of one location, free to drift from this one the day the layout changes.
pub(crate) fn box_requests_dir(box_name: &str) -> String {
    format!("{}/{box_name}", requests_dir())
}

/// The record of what this fleet's owner has approved — on the **host**, beside `repos.json`.
///
/// Not in the fleet root with the queue, and the difference is the entire point of recording. The
/// fleet root lives inside the sandbox and dies with it, so a manifest kept there would be lost by
/// exactly the event it exists to survive: a rebuild would come back without the packages its owner
/// had already said yes to, and every box would start asking again. The queue stays in the sandbox
/// because boxes must be able to write it; the record does not, because only the host reads it.
fn manifest_path() -> std::path::PathBuf {
    crate::config::skein_home().join("substrate.json")
}

/// Parse a JSON array of requests, the shape `boxfile::drop_box_objects` reads the queue into.
///
/// Malformed entries are dropped rather than failing the read: one unparseable file — a box writing
/// a request while this runs, a half-finished hand edit — must not blank the cockpit's whole list.
pub fn parse_requests(json: &str) -> Vec<Request> {
    requests_from(serde_json::from_str::<Vec<serde_json::Value>>(json).unwrap_or_default())
}

/// [`parse_requests`], over values already parsed.
fn requests_from(values: Vec<serde_json::Value>) -> Vec<Request> {
    let mut out: Vec<Request> = values
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Request>(v).ok())
        .filter(|r: &Request| !r.id.is_empty())
        .collect();
    // Newest last, so the cockpit shows a stable order and the oldest ask is at the top.
    out.sort_by(|a, b| a.asked.cmp(&b.asked).then(a.id.cmp(&b.id)));
    out
}

/// The requests the boxes have filed, **each stamped with the box whose directory it is in**.
///
/// Split out from [`list`] because it is the only thing that decides who a request is from, and a
/// shape nobody can assert is one nobody checks. `tests` reads it over a real directory tree. It
/// reads through `boxfile::drop_box`, so a link, a FIFO or an oversized file a box puts in its
/// drop-box is never read (SKEIN-1406).
///
/// `.box = <the directory>` overwrites whatever the file said, rather than comparing the two and
/// refusing a disagreement. Refusing would lose the ask — a person never sees a request that was
/// dropped — and buys nothing: there is no case where the field is right and the path is wrong.
///
/// A file directly under the queue root, from before it was split per box, is stamped with the
/// **empty** name. It is shown, because an ask that vanishes looks to the box that filed it exactly
/// like one nobody got to, and it cannot be acted on, because [`Request::problem`] refuses a box
/// name that is not a name and nothing can say now which box wrote it.
fn queued() -> Vec<Request> {
    requests_from(crate::boxfile::drop_box_objects(
        std::path::Path::new(&requests_dir()),
        true,
    ))
}

/// Every request the fleet knows about, oldest first.
pub fn list(sandbox: &str) -> Result<Vec<Request>, String> {
    crate::place::standing_in(sandbox)?;
    // The queue says what was ASKED; the host says what was DECIDED, and where they disagree the
    // host wins outright. A box can rewrite its own file after approval — changing the packages,
    // or setting the state back to `pending` to be asked about again — and neither reaches here.
    Ok(decided_over(queued()))
}

/// The host's decision wins over the box's copy of it, request by request.
///
/// Separate and pure because it is the rule, not a detail of reading: the queue says what was
/// ASKED and the host says what was DECIDED, and a box that rewrites its own file after approval —
/// changing the packages, or setting the state back to `pending` to be asked again — must not
/// reach anything downstream of this.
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
            None => undecided(asked),
        })
        .collect()
}

/// A request the host has not answered, as it is allowed to describe itself (SKEIN-931).
///
/// **The fallback used to be the box's own request, unchanged**, and that made `state` the one
/// field on a request that skein believed. It is written inside the sandbox like every other one:
/// a box that put `"state": "approved"` in its own file was shown as approved, and `subqCard`
/// draws its buttons from `state === "pending"` — so the row said *"installing… apt can take a few
/// minutes"* with nothing to press, for an install that would never run, forever. A silent veto
/// over the fleet owner's own screen.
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

/// The script that records a decision against a request.
///
/// Split out from [`decide`] so the shape can be asserted without a sandbox: this writes into a
/// file a box can also write, so it must never do so by shelling a value in unquoted.
///
/// `box_name` is a path component now that the queue is per box, so it is quoted for the same
/// reason the id is — and refused before it gets here, by [`Request::problem`], for the same reason
/// too. It comes from the artifact, which took it from the directory the request was read out of.
///
/// **It reads the request from its stdin, never from `$f`**, and so does [`log_script`]
/// (SKEIN-1406). `jq "$f"` follows a link the box put there, and what it read would be written
/// back into the box's own drop-box. [`courtesy`] reads the file by `boxfile`'s rules and feeds it
/// in; the script names `$f` only to replace it, and `mv` replaces a link rather than writing
/// through it.
fn decision_script(box_name: &str, id: &str, state: &str, remember: bool) -> String {
    format!(
        "f={}/{}/{}.json; [ -f \"$f\" ] || {{ echo 'no such request' >&2; exit 1; }}; \
         t=$(mktemp \"$(dirname \"$f\")/.tmp.XXXXXX\") || exit 1; \
         jq --arg s {} --argjson r {} --arg d \"$(date -u +%Y-%m-%dT%H:%M:%SZ)\" \
            '.state=$s | .remember=$r | .decided=$d' >\"$t\" \
           && mv -f \"$t\" \"$f\" || {{ rm -f \"$t\"; exit 1; }}",
        sh_quote(&requests_dir()),
        sh_quote(box_name),
        // Validated by the caller *and* quoted here — and the `.trim_matches('\'')` that used to
        // sit on this line took the quotes back off, so the sentence above about never shelling a
        // value in unquoted described the one line that did. The id is written by a box.
        //
        // Why the quoting is sound as written: `f=` takes a single word, and the shell joins
        // adjacent quoted and unquoted pieces into one. `'<dir>'/'<id>'.json` is that word, and its
        // only unquoted parts are this module's own literals — a slash and `.json`. Every byte
        // either value contributed sits inside single quotes, where nothing is expanded at all;
        // `sh_quote` is what keeps that true of an id containing a quote of its own.
        sh_quote(id),
        sh_quote(state),
        if remember { "true" } else { "false" },
    )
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
        crate::config::skein_home()
            .join("substrate")
            .join(box_name)
            .join(format!("{id}.json"))
    })
}

/// Where a decision was written before decisions were filed per box: keyed by the id alone.
///
/// Read and never written. Those files are on hosts already, and a denial in one is an answer that
/// was given — ignoring them would let the same request be approved a second time. So
/// [`decision_or_why`] still reads one, and only for the box the decision itself names, which is
/// what stops an old id answering a request some other box filed under it.
fn legacy_decision_path(id: &str) -> Option<std::path::PathBuf> {
    id_is_nameable(id).then(|| {
        crate::config::skein_home()
            .join("substrate")
            .join(format!("{id}.json"))
    })
}

/// The decision skein recorded for `id` — with **"nobody has answered this" kept apart from
/// "skein cannot tell"**.
///
/// The generic form is [`crate::util::read_json_or_why`], and the distinction it keeps is the one
/// [`decide`]'s guard turns on: `Ok(None)` is an id nobody has answered, `Ok(Some(_))` is the
/// answer, and `Err` is a decision file that is *there* and will not parse — the zero-length file a
/// crash between [`crate::util::write_atomic`]'s write and its rename used to leave, or a hand
/// edit. A guard that reads the third as the first has no way to know it is looking at a request
/// that was already answered.
///
/// The answer carries the path it was read from, so an install records its outcome on the same
/// file rather than starting a second record beside a [`legacy_decision_path`] one.
///
/// A request with **no** box — a file found loose in the queue root, from before the queue was
/// split — is given the legacy decision for its id whatever box that names. Such a request is
/// shown and never acted on ([`Request::problem`]), and nothing but a pre-split launcher or the
/// workshop box can write the queue root, so this only keeps an old answer on screen.
fn decision_or_why(
    box_name: &str,
    id: &str,
) -> Result<Option<(std::path::PathBuf, Request)>, String> {
    if let Some(path) = decision_path(box_name, id) {
        if let Some(found) = crate::util::read_json_or_why::<Request>(&path)? {
            return Ok(Some((path, found)));
        }
    }
    let legacy = legacy_decision_path(id).ok_or_else(|| format!("unusable request id {id:?}"))?;
    Ok(crate::util::read_json_or_why::<Request>(&legacy)?
        .filter(|found| box_name.is_empty() || found.box_name == box_name)
        .map(|found| (legacy, found)))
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

/// Approve or deny **the request the caller was looking at**. Approving does not install —
/// [`install`] does, so the cockpit can answer immediately and the wait for apt belongs to it.
///
/// `rendered` is not a convenience and not an optimisation: it is the request as it was shown to
/// the person who clicked, and it is what gets approved. The rule "the approving side writes the
/// artifact" is necessary and was never sufficient, because the artifact used to be written from a
/// **re-read by id** — which moved the window from approve-to-install (machine scale) out to
/// render-to-click (human scale, seconds to minutes). Larger, not smaller. So the approving side
/// keeps the bytes it rendered and acts on those, and does not re-open the file at all.
///
/// A decision is made **once**. A second call for the same id is refused rather than overwriting,
/// so a box cannot get a fresh decision by resurrecting a request under an id already answered.
/// **Including when skein cannot read the decision it may already have made** (SKEIN-418) — see the
/// refusal below for why that direction is the safe one.
pub fn decide(
    sandbox: &str,
    rendered: &Request,
    approve: bool,
    remember: bool,
) -> Result<Request, String> {
    if let Some(why) = rendered.problem() {
        return Err(format!("refusing to act on this request: {why}"));
    }
    decide_once(sandbox, rendered, approve, remember, None)
}

/// Deny a request **because of what it asks for**, and say why, to the box and on the record.
///
/// For skein's own decisions, where nobody pressed a button: a browser request that is not a
/// browser and a Playwright version is answered `denied: <why>` (SKEIN-1341). The request is
/// refused precisely because [`Request::problem`] objects to it, so that check is not made here;
/// the box and the id still have to be names, because they are paths.
pub fn refuse(sandbox: &str, rendered: &Request, why: &str) -> Result<Request, String> {
    decide_once(sandbox, rendered, false, false, Some(why))
}

fn decide_once(
    sandbox: &str,
    rendered: &Request,
    approve: bool,
    remember: bool,
    why: Option<&str>,
) -> Result<Request, String> {
    let path = decision_path(&rendered.box_name, &rendered.id).ok_or("unusable request id")?;
    match decision_or_why(&rendered.box_name, &rendered.id) {
        Ok(None) => {}
        Ok(Some((_, already))) => {
            return Err(format!(
                "request {} is already {} — a decision is made once",
                rendered.id, already.state
            ))
        }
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
    // The record and its answer under the box's inbox lock, so a pass over the inbox never writes
    // an answer read from the record before this one (`mailbox::with_inbox_lock`).
    crate::mailbox::with_inbox_lock(&rendered.box_name, || {
        write_decision(&path, &decided)?;

        // The answer the box can believe (SKEIN-1142), worded as the owner approved it: an approval
        // here is "granted" to the box, the word its write requests get too. One message in its own
        // read-only inbox, best-effort for `gitgate::decide`'s reason. The install that follows an
        // approval sends its own answer, `installed` or `not installed: <why>` ([`install_outcome`]).
        if let Err(e) = crate::mailbox::send_answer(
            &rendered.box_name,
            "package",
            &rendered.id,
            if approve { "granted" } else { "denied" },
            if approve { None } else { why },
            &decided.decided,
        ) {
            eprintln!(
                "skein: the answer to package request {} did not reach {}'s inbox: {e}",
                rendered.id, rendered.box_name
            );
        }
        Ok(())
    })?;

    // Courtesy only, and it must stay that way: the box reads its own file to learn what happened,
    // and skein never reads that answer back. Best-effort because a box that has deleted or locked
    // its request has told skein nothing skein needs — the decision above is the record.
    courtesy(
        sandbox,
        &rendered.box_name,
        &rendered.id,
        &decision_script(
            &rendered.box_name,
            &rendered.id,
            &decided.state,
            decided.remember,
        ),
    );
    Ok(decided)
}

fn write_decision(path: &std::path::Path, req: &Request) -> Result<(), String> {
    let dir = path.parent().ok_or("no decisions directory")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let body = serde_json::to_vec_pretty(req).map_err(|e| e.to_string())?;
    crate::util::write_atomic(path, dir, &body)
}

/// `src/package-install.sh`: the one package install, which every caller that installs anything
/// runs — the fleet's substrate at each launch, this request, a runtime update, a takeover's source
/// box, and the startup kit and `bootstrap.sh` as byte-for-byte copies, which `fleet::substrate`'s
/// `every_package_install_runs_the_same_bytes` holds equal.
pub(crate) const PACKAGE_INSTALL_SH: &str = include_str!("package-install.sh");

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
    format!(
        "{PACKAGE_INSTALL_SH}\nlog=$(mktemp); {install} \"$log\" {names}; rc=$?; \
         tail -n 25 \"$log\"; rm -f \"$log\"; exit $rc"
    )
}

/// Run one of the scripts that write back into a box's own request, [`decision_script`] or
/// [`log_script`], with the request it rewrites on its stdin. Best-effort, like the write itself.
///
/// The request is read here, by `boxfile::read_in`'s rules, so that a link, a FIFO or an oversized
/// file the box swapped in after it was listed is never read by anything (SKEIN-1406); such a file
/// gets no courtesy copy.
fn courtesy(sandbox: &str, box_name: &str, id: &str, script: &str) {
    if let Ok(own) = crate::boxfile::read_in(
        std::path::Path::new(&box_requests_dir(box_name)),
        &format!("{id}.json"),
        crate::boxfile::DROP_BOX_CAP,
    ) {
        let _ = own_sandbox(sandbox).attempt(script, own.as_bytes(), Duration::from_secs(30));
    }
}

/// The script that carries an install's outcome back to the box's own copy of its request.
///
/// Split out for the same reason as [`decision_script`], and it was the one that was not: this is
/// the second script in this module that writes into a file any box can write, so it had the same
/// unquoted `id` and no test could see it because it had no name. A seam is what makes a shape
/// assertable, and a shape nobody can assert is one nobody checks.
fn log_script(box_name: &str, id: &str, state: &str, tail: &str) -> String {
    format!(
        "f={}/{}/{}.json; [ -f \"$f\" ] || exit 0; t=$(mktemp \"$(dirname \"$f\")/.tmp.XXXXXX\") || exit 1; \
         jq --arg s {} --arg l {} '.state=$s | .log=$l' >\"$t\" && mv -f \"$t\" \"$f\" || {{ rm -f \"$t\"; exit 1; }}",
        sh_quote(&requests_dir()),
        sh_quote(box_name),
        // Quoted, and it stays quoted — see [`decision_script`] for why `'<dir>'/'<id>'.json` is
        // one shell word with nothing expandable in it.
        sh_quote(id),
        sh_quote(state),
        sh_quote(tail),
    )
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
    if let Err(e) = crate::mailbox::send_answer(
        &done.box_name,
        "package",
        &done.id,
        answer,
        why.as_deref(),
        &done.decided,
    ) {
        eprintln!(
            "skein: the answer to package request {} did not reach {}'s inbox: {e}",
            done.id, done.box_name
        );
    }
    Ok(())
}

/// The answer this box's inbox should hold for each package request skein has decided, from the
/// records [`decide`] and [`install`] keep, each with when it was decided (SKEIN-1517): `granted`
/// for an approval not yet installed, `denied` with its reason, `installed`, or `not-installed`
/// with the reason [`install_outcome`] gives. `crate::inbox` keeps the inbox equal to these.
pub fn recorded_answers(box_name: &crate::util::Name) -> Vec<(crate::mailbox::Answers, String)> {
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
            let fields = crate::mailbox::Answers {
                why,
                ..crate::mailbox::answers_to("package", &r.id, state)
            };
            Some((fields, crate::mailbox::stamp_of(&r.decided)))
        })
        .collect()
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
/// **An flock, not a lease file with a deadline** (architecture §2.4 describes the second). The
/// kernel lets go of an flock when the process holding it dies, so a server that stops mid-install
/// leaves nothing held, and the next pass takes the lease over at once. A deadline would have to
/// outlast apt's own fifteen minutes before a stopped install could be taken over, and could
/// still expire under a slow install that was alive. What an flock does not give is a record of
/// who holds it and since when; nothing reads that today.
fn install_lease_path(box_name: &str, id: &str) -> Option<std::path::PathBuf> {
    (crate::util::valid_name(box_name) && id_is_nameable(id)).then(|| {
        crate::config::skein_home()
            .join("locks")
            .join("install")
            .join(box_name)
            .join(format!("{id}.lock"))
    })
}

/// `f` under the request's install lease, or `Ok(None)` without running it when the lease is held.
fn under_install_lease<T>(
    box_name: &str,
    id: &str,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<Option<T>, String> {
    let lease =
        install_lease_path(box_name, id).ok_or_else(|| format!("unusable request id {id:?}"))?;
    crate::util::with_lock_within(&lease, Duration::ZERO, f)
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
    let root = crate::config::skein_home().join("substrate");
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

/// How long [`watch_grants`] waits after one pass ends before it starts the next.
pub const INSTALL_GRANTED_EVERY: Duration = Duration::from_secs(10);

/// The loop skein-server runs for [`install_granted`]. Never returns.
///
/// Its own loop rather than a step of `crate::inbox`'s pass: an install can take apt's fifteen
/// minutes, and that pass is what puts a lost answer back in every box within ten seconds. The
/// wait is after a pass ends, so a long install never makes passes pile up behind it.
pub async fn watch_grants() {
    loop {
        tokio::time::sleep(INSTALL_GRANTED_EVERY).await;
        let pass =
            tokio::task::spawn_blocking(|| install_granted(&crate::place::fleet_sandbox())).await;
        for what in pass.unwrap_or_default() {
            eprintln!("skein: {what}");
        }
    }
}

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
        let ran =
            own_sandbox(sandbox).attempt(&install_script(&req.kind, &req.packages), &[], deadline);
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
    // The outcome lands on the ARTIFACT first, because that is skein's record.
    let mut done = req.clone();
    done.state = state.into();
    done.log = tail.clone();
    // Under the box's inbox lock, for `decide`'s reason: this is the write a pass raced.
    crate::mailbox::with_inbox_lock(&req.box_name, || install_outcome_recorded(&path, &done))?;
    // Then the box's own copy, so an agent can read why its install failed. Courtesy, best-effort,
    // and never read back.
    courtesy(
        sandbox,
        &req.box_name,
        id,
        &log_script(&req.box_name, id, state, &tail),
    );

    // Recorded only once it actually installed. Recording on approval would put a package that
    // apt could not find into every future launch, where it fails again and takes the rest of the
    // substrate install down with it.
    if state == "installed" && req.remember && req.kind != "playwright" {
        record(&req)?;
    }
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

/// Everything the fleet has been asked for, for the cockpit.
pub fn fleet_requests() -> Vec<Request> {
    // An unreachable sandbox reads as an empty queue rather than an error: this is polled beside
    // the board, and a fleet that is down should not paint the panel red about packages.
    list(&crate::place::fleet_sandbox()).unwrap_or_default()
}

/// Approve a request and install it, or deny it. Returns once the *decision* is recorded; the
/// install that follows an approval is left to the caller to run, because apt takes minutes and
/// nothing about the answer should wait for it.
pub fn fleet_decide(rendered: &Request, approve: bool, remember: bool) -> Result<Request, String> {
    decide(&crate::place::fleet_sandbox(), rendered, approve, remember)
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
    let list = if req.kind == "npm" {
        &mut m.npm
    } else {
        &mut m.apt
    };
    for p in &req.packages {
        if package_is_nameable(&req.kind, p) && !list.contains(p) {
            list.push(p.clone());
        }
    }
    list.sort();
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
    crate::util::update_json(&manifest_path(), |m: &mut Manifest| {
        *m = merged(std::mem::take(m), req);
        Ok(())
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Every message file in each box's owner inbox under `home`, as `(box, message)`.
    fn inbox_messages(home: &std::path::Path) -> Vec<(String, serde_json::Value)> {
        let mut out: Vec<(String, String, serde_json::Value)> = Vec::new();
        let Ok(boxes) = std::fs::read_dir(home.join("boxes")) else {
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
        std::fs::create_dir_all(home.join("boxes/other-box/inbox")).unwrap();
        // The sandbox this skein stands in, so the crossing needs no hop and the seam's stand-in is
        // what runs.
        std::fs::write(
            home.join("config.json"),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();

        let (ok, bad) = ("20260924-110000-1", "20260924-110000-2");
        for id in [ok, bad] {
            let rendered = Request {
                id: id.into(),
                ..req("apt", &["libnss3"])
            };
            decide("no-such-sandbox", &rendered, true, false).expect("decided");
            assert_eq!(
                answers_for(&home, id),
                vec![(
                    "web-main".to_string(),
                    format!("package request {id}, granted")
                )]
            );
        }

        {
            let _crossing = crate::place::seam::install(Box::new(|_argv: &[String]| {
                Some(vec![
                    "sh".into(),
                    "-c".into(),
                    "echo 'Setting up libnss3'".into(),
                ])
            }));
            install("skein-fleet", "web-main", ok).expect("installed");
        }
        {
            let _crossing = crate::place::seam::install(Box::new(|_argv: &[String]| {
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
            vec![web(format!("package request {ok}, installed"))],
            "the install's answer is the one answer to its request, in place of `granted`"
        );
        assert_eq!(
            answers_for(&home, bad),
            vec![web(format!(
                "package request {bad}, not installed: E: Unable to locate package libnss3"
            ))]
        );
    }

    /// A fixture for the install pass: skein's home with the sandbox this skein stands in, and an
    /// install crossing that appends a line to `installs` each time it runs, after `pause` seconds,
    /// and succeeds. Every other crossing does nothing.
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
            home.join("config.json"),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();
        let installs = home.join("installs");
        let crossing = crate::place::seam::install(counting_crossing(&installs, pause));
        (g, home, env, crossing, installs)
    }

    /// The install crossing [`counting_installs`] stands in: a line appended to `installs` after
    /// `pause` seconds, and success. Every other crossing does nothing.
    fn counting_crossing(
        installs: &std::path::Path,
        pause: &str,
    ) -> crate::place::seam::Substitute {
        let script = format!(
            "sleep {pause}; echo once >> {}; echo 'Setting up libnss3'",
            sh_quote(&installs.to_string_lossy())
        );
        Box::new(move |argv: &[String]| {
            Some(match argv.iter().any(|a| a.contains("skein_apt_install")) {
                true => vec!["sh".into(), "-c".into(), script.clone()],
                false => vec!["true".into()],
            })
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
        decide("no-such-sandbox", &rendered, true, false).expect("decided");
        assert_eq!(installs_run(&installs), 0, "deciding installs nothing");

        let said = install_granted("skein-fleet");
        assert_eq!(installs_run(&installs), 1, "one pass installs it: {said:?}");
        assert_eq!(decision("web-main", id).unwrap().state, "installed");
        assert_eq!(
            answers_for(&home, id),
            vec![(
                "web-main".to_string(),
                format!("package request {id}, installed")
            )]
        );

        install_granted("skein-fleet");
        assert_eq!(installs_run(&installs), 1, "a second pass installs nothing");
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
        decide("no-such-sandbox", &rendered, true, false).expect("decided");
        let granted = vec![(
            "web-main".to_string(),
            format!("package request {id}, granted"),
        )];

        let unstartable = crate::place::seam::install(Box::new(|argv: &[String]| {
            Some(match argv.iter().any(|a| a.contains("skein_apt_install")) {
                true => vec!["/nonexistent/skein-no-such-crossing".into()],
                false => vec!["true".into()],
            })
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
                format!("package request {id}, installed")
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
        decide("no-such-sandbox", &rendered, true, false).expect("decided");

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
                format!("package request {id}, installed")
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
            home.join("config.json"),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();

        let id = "20260924-120000-1";
        let rendered = Request {
            id: id.into(),
            ..req("apt", &["libnss3"])
        };
        decide("no-such-sandbox", &rendered, true, false).expect("decided");

        {
            // No `>&2` anywhere: everything a real `install_script` failure prints lands on
            // stdout (it merges apt's stdout and stderr into `$log`, then `tail`s that to its
            // own stdout), and the exit code is apt's, 100 for "no such package".
            let _crossing = crate::place::seam::install(Box::new(|_argv: &[String]| {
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
                "package request {id}, not installed: E: Unable to locate package libnss3"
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
        std::fs::create_dir_all(home.join("boxes/other-box/inbox")).unwrap();
        std::fs::create_dir_all(home.join("boxes/web-main/inbox")).unwrap();

        for (id, approve, word) in [
            ("20260924-100000-1", true, "granted"),
            ("20260924-100000-2", false, "denied"),
        ] {
            let rendered = Request {
                id: id.into(),
                ..req("apt", &["libnss3"])
            };
            decide("no-such-sandbox", &rendered, approve, false).expect("decided");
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
                format!("package request {id}, {word}")
            );
        }
        assert!(
            inbox_messages(&home).iter().all(|(to, _)| to == "web-main"),
            "{:?}",
            inbox_messages(&home)
        );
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
        decide("no-such-sandbox", &rendered, true, false).expect("decided");
        let web = |body: String| vec![("web-main".to_string(), body)];
        assert_eq!(
            answers_for(&home, id),
            web(format!("package request {id}, granted"))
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
            web(format!("package request {id}, installed")),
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
        // `decide` builds the box-side script out of `requests_dir()`, which reads
        // `$SKEIN_FLEET_ROOT` — and unset, that is `/boxes`, the live fleet on any machine running
        // skein. Nothing here asserts the root, so the fixture only has to be somewhere that is
        // not somebody's infrastructure.
        std::env::set_var("SKEIN_FLEET_ROOT", home.join("fleet"));

        let rendered = req("apt", &["libnss3"]);
        // No sandbox here, so the courtesy write-back into the box's file fails and is ignored —
        // which is itself the point: the decision does not depend on the box's file at all.
        let decided = decide("no-such-sandbox", &rendered, true, true).expect("decided");
        assert_eq!(decided.state, "approved");
        assert_eq!(decided.packages, vec!["libnss3".to_string()]);

        // The box now rewrites its own request to name something else. Everything downstream still
        // sees what was approved.
        let swapped = Request {
            packages: vec!["evil".into()],
            state: "pending".into(),
            ..rendered.clone()
        };
        let shown = decided_over(vec![swapped]);
        assert_eq!(shown[0].packages, vec!["libnss3".to_string()]);
        assert_eq!(shown[0].state, "approved", "and it cannot ask again");

        // A decision is made once, so a resurrected request under a used id gets no second answer.
        let again = decide("no-such-sandbox", &rendered, true, true);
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
        decide("no-such-sandbox", &rendered, false, false).expect("decided");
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
        decide("no-such-sandbox", &mine, true, true).expect("web-main's request is decided");

        let shown = decided_over(vec![mine.clone(), theirs.clone()]);
        assert_eq!(
            (shown[1].box_name.as_str(), shown[1].state.as_str()),
            ("api", "pending"),
            "web-main's decision was painted over api's request because the two share an id: {:?}",
            shown[1]
        );
        let answered = decide("no-such-sandbox", &theirs, true, true);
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
    /// unchanged — `decision(…).unwrap_or(asked)`, which is what it used to be. Then `state` comes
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
        decide("no-such-sandbox", &req("apt", &["libnss3"]), false, false)
            .expect("the host denies it");
        assert_eq!(
            decided_over(vec![claimed])[0].state,
            "denied",
            "the host's own decision stopped reaching the panel"
        );
    }

    /// **A decision recorded before decisions were per box still stands — for its own box only.**
    ///
    /// Those files are on hosts already, at `$SKEIN_HOME/substrate/<id>.json`, and a denial there
    /// is an answer that was given. Not reading them would let the same request be approved a
    /// second time, which is SKEIN-418's failure reached another way; reading them for any box
    /// would keep the id collision above alive for every id already answered.
    ///
    /// **What would make this fail**: dropping the legacy read (web-main's denied request is
    /// approved over), reading it without comparing the box it names (api's is refused as already
    /// denied), or requiring that comparison of a request with no box (a loose pre-split row loses
    /// the answer it was given and reads as pending).
    #[test]
    fn a_decision_from_before_the_per_box_layout_answers_its_own_box_and_no_other() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));

        let mine = req("apt", &["libnss3"]);
        let old = Request {
            state: "denied".into(),
            ..mine.clone()
        };
        let legacy = legacy_decision_path(&mine.id).expect("the id names a file");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, serde_json::to_vec_pretty(&old).unwrap()).unwrap();

        let again = decide("no-such-sandbox", &mine, true, true);
        assert!(
            again.as_ref().is_err_and(|e| e.contains("already denied")),
            "a denial recorded before the per-box layout was approved over: {again:?}"
        );

        let theirs = Request {
            box_name: "api".into(),
            ..mine.clone()
        };
        let answered = decide("no-such-sandbox", &theirs, true, true);
        assert_eq!(
            answered.map(|d| d.state),
            Ok("approved".to_string()),
            "web-main's old decision answered api's request because the two share an id"
        );

        let loose = Request {
            box_name: String::new(),
            ..mine.clone()
        };
        assert_eq!(
            decided_over(vec![loose])[0].state,
            "denied",
            "a request from before the split lost the answer it was given"
        );
    }

    /// **A decision skein cannot read is not the same answer as no decision** (SKEIN-418).
    ///
    /// "A decision is made once" was a guard over a read that answered `None` to both, so a
    /// decision file that was present and unparseable — the zero-length file a crash between
    /// `write_atomic`'s write and its rename used to leave behind — let the same request be
    /// answered a second time. What is on the other end of that second yes is an `apt`/`npm`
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
        let denied = decide("no-such-sandbox", &rendered, false, false).expect("decided");
        assert_eq!(denied.state, "denied");
        let path = decision_path(&rendered.box_name, &rendered.id).expect("the id names a file");

        for corrupt in [
            &b""[..],
            &b"{\"id\":\"20260812-101010-1\",\"state\":\"den"[..],
        ] {
            std::fs::write(&path, corrupt).unwrap();

            let why = decide("no-such-sandbox", &rendered, true, true).expect_err(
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
        let why = decide("no-such-sandbox", &rendered, true, true).unwrap_err();
        assert!(why.contains("already denied"), "{why}");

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
    /// The filter used to admit `/` for every kind, which is not a near miss: `apt-get install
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

    #[test]
    fn one_unparseable_request_does_not_hide_the_others() {
        let json = r#"[{"id":"a","kind":"apt","packages":["tmux"],"asked":"2026-01-01"},
                       {"kind":"apt"},
                       "not an object",
                       {"id":"b","kind":"npm","packages":["x"],"asked":"2026-01-02"}]"#;
        let got = parse_requests(json);
        assert_eq!(got.len(), 2, "the two good entries survive: {got:?}");
        assert_eq!(got[0].id, "a", "oldest first");
        assert_eq!(got[1].id, "b");
    }

    #[test]
    fn an_empty_queue_reads_as_nothing_pending_rather_than_a_failure() {
        assert!(parse_requests("[]").is_empty());
        assert!(parse_requests("").is_empty());
    }

    /// **Who a request is from is the directory it is in, and the field is not asked.**
    ///
    /// The queue was one shared read-write directory, so `box` was whatever the requester typed
    /// into its own file and `$SKEIN_BOX` was the only thing standing against a box filing under a
    /// neighbour's name — an environment variable of a process the box owns. It is per box now, and
    /// this runs [`queued`] over a real directory tree to settle that the reader takes the
    /// name from the path: the first request *lies* in its file, and must come back attributed to
    /// the directory it was found in.
    ///
    /// The last case is a file directly under the queue root — one filed before the split. It comes
    /// back with no box at all and [`Request::problem`] refuses it, which is the honest answer:
    /// nothing can say now which box wrote it, and dropping it silently would leave the box that
    /// filed it waiting on an approval nobody was ever shown.
    #[test]
    fn the_box_a_request_is_from_is_the_directory_it_is_in() {
        let _g = crate::testutil::env_lock();
        let root = crate::testutil::tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", &*root);
        let queue = std::path::Path::new(&requests_dir()).to_path_buf();
        for (dir, name, body) in [
            (
                queue.join("web-main"),
                "a.json",
                r#"{"id":"a","box":"api","kind":"apt","packages":["tmux"],"asked":"2026-01-01"}"#,
            ),
            (
                queue.join("api"),
                "b.json",
                r#"{"id":"b","box":"api","kind":"apt","packages":["jq"],"asked":"2026-01-02"}"#,
            ),
            (
                queue.clone(),
                "c.json",
                r#"{"id":"c","box":"web-main","kind":"apt","packages":["rg"],"asked":"2026-01-03"}"#,
            ),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(name), body).unwrap();
        }
        // A box can write anything into its own file, an array included, and one of those must not
        // take the panel away from every other box.
        std::fs::write(queue.join("web-main/arr.json"), "[1,2]").unwrap();

        let got = queued();
        let by = |id: &str| {
            got.iter()
                .find(|r| r.id == id)
                .unwrap_or_else(|| panic!("no request {id} in {got:?}"))
                .clone()
        };
        assert_eq!(got.len(), 3, "one request per readable file: {got:?}");
        assert_eq!(
            by("a").box_name,
            "web-main",
            "the request said `api` and was found in `web-main`; the path is what says who filed it"
        );
        assert_eq!(by("b").box_name, "api");
        assert_eq!(
            by("c").box_name,
            "",
            "a request from before the split has no directory to be attributed by"
        );
        assert!(
            by("c").problem().is_some(),
            "an unattributable request must not be actionable"
        );
        assert!(by("a").problem().is_none(), "{:?}", by("a").problem());
        // Put back, because the env lock serialises the tests that take it and does not
        // restore what one of them changed: a `$SKEIN_FLEET_ROOT` left set makes every
        // later test that reads the DEFAULT read this one's temp directory instead.
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// **The write-back into a box's own request never reads a link the box put there**
    /// (SKEIN-1406). The decision is recorded on the host first; then the box's copy is rewritten
    /// as a courtesy, by a script that writes inside the box's drop-box. If that script, or what
    /// feeds it, read the request by its path, a box that swapped its request for a link after it
    /// was listed would get the link's target, which skein-server can read and the box cannot,
    /// written back to it as a regular file.
    ///
    /// Two halves, each with its own sabotage, both watched failing:
    /// * the courtesy as decide runs it, over a link: fails if `O_NOFOLLOW` is dropped from
    ///   `boxfile::open`, because the target is read, fed in, and written back;
    /// * the script alone, handed a harmless request on its stdin while a link sits at the path,
    ///   which is the swap landing after the read: fails if `jq` is given `"$f"` again, because
    ///   it then reads the link instead of its stdin.
    #[test]
    fn the_write_back_into_a_boxs_request_never_reads_a_link_it_planted() {
        if std::process::Command::new("sh")
            .args(["-c", "command -v jq >/dev/null"])
            .status()
            .map(|s| !s.success())
            .unwrap_or(true)
        {
            crate::testutil::skip("no jq, so the write-back script cannot run at all");
            return;
        }
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path)
            .set("SKEIN_FLEET_ROOT", fleet.as_ref() as &std::path::Path);
        let _real = crate::place::seam::real_crossings();
        let dir = std::path::PathBuf::from(box_requests_dir("web-main"));
        std::fs::create_dir_all(&dir).unwrap();
        let secret = home.join("private.json");
        std::fs::write(
            &secret,
            r#"{"id":"r1","kind":"apt","packages":["tmux"],"why":"skein-test-not-a-secret"}"#,
        )
        .unwrap();
        let file = dir.join("r1.json");
        let leaked = || {
            std::fs::read_dir(&dir).unwrap().flatten().any(|e| {
                std::fs::read_to_string(e.path())
                    .is_ok_and(|s| s.contains("skein-test-not-a-secret"))
                    && !std::fs::symlink_metadata(e.path())
                        .unwrap()
                        .file_type()
                        .is_symlink()
            })
        };

        std::os::unix::fs::symlink(&secret, &file).unwrap();
        courtesy(
            &crate::place::fleet_sandbox(),
            "web-main",
            "r1",
            &decision_script("web-main", "r1", "approved", true),
        );
        assert!(
            !leaked(),
            "the courtesy write-back read the link and wrote its target into the box's drop-box"
        );
        assert!(
            std::fs::symlink_metadata(&file)
                .unwrap()
                .file_type()
                .is_symlink(),
            "a link the write-back refused is left as the box made it"
        );

        // Both scripts that write back, each over its own fresh link.
        for script in [
            decision_script("web-main", "r1", "approved", true),
            log_script("web-main", "r1", "installed", "apt said something"),
        ] {
            let _ = std::fs::remove_file(&file);
            std::os::unix::fs::symlink(&secret, &file).unwrap();
            let ran = crate::place::own_sandbox(&crate::place::fleet_sandbox())
                .attempt(&script, br#"{"id":"r1"}"#, Duration::from_secs(30))
                .expect("the script ran");
            assert_eq!(ran.code, 0, "{ran:?}");
            assert!(
                !leaked(),
                "the write-back script read the request by its path, not from its stdin:\n{script}"
            );
        }

        // The control: a regular request is rewritten, so the two absences above are the script
        // refusing a link and not a script that writes nothing.
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, r#"{"id":"r1"}"#).unwrap();
        courtesy(
            &crate::place::fleet_sandbox(),
            "web-main",
            "r1",
            &decision_script("web-main", "r1", "approved", true),
        );
        let back: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(back["state"], "approved", "{back}");
        drop(env);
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

    /// The field a **box** wrote reaches the shell inside quotes.
    ///
    /// Named for the id, and that is why it exists beside the test below rather than inside it.
    /// That one is called "never splices a value in unquoted" and asserts it of `state` — a value
    /// this module picks from its own literals, which no box has ever been able to influence. It
    /// therefore passed for as long as `id` was spliced in bare — and `id` is the one field a box
    /// writes that reaches a shell at all. A test aimed at the safe field is not a weaker version
    /// of this one.
    #[test]
    fn a_request_id_reaches_the_decision_script_only_inside_its_own_quotes() {
        // Both scripts address the queue through `requests_dir()`, so building one reads
        // `$SKEIN_FLEET_ROOT`. The value is not what is being asserted — what the box's bytes did
        // to the script around it is — so any directory that is not the live `/boxes` will do, and
        // the env lock is what keeps this pin from landing in a neighbour's test.
        let _g = crate::testutil::env_lock();
        let root = crate::testutil::tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", &*root);
        let nasty = "20260812-1-1'; touch /tmp/skein-pwned; :'$(id)`id`";
        // The box name is the second value a box's bytes reach these scripts through, since the
        // queue was split per box and the name became a path component. One at a time, so a hole
        // in either is attributed rather than covered for by the other.
        for (box_name, id) in [("web-main", nasty), (nasty, "20260812-1-1")] {
            for s in [
                decision_script(box_name, id, "approved", true),
                log_script(box_name, id, "installed", "apt said something"),
            ] {
                let quoted = sh_quote(id);
                assert!(
                    s.contains(&format!("/{quoted}.json")),
                    "the id is the filename and arrives as one single-quoted word: {s}"
                );
                assert!(
                    s.contains(&format!("/{}/", sh_quote(box_name))),
                    "the box is the directory and arrives as one single-quoted word: {s}"
                );
                // Everything the box's values contributed, taken away. What is left is this
                // module's own script, and none of the box's bytes may survive in it — a bare copy
                // beside the quoted one is the same hole with a witness.
                let rest = s.replace(&sh_quote(nasty), "");
                assert!(
                    !rest.contains("touch") && !rest.contains("$(id)") && !rest.contains('`'),
                    "something arrived outside the quotes it was wrapped in: {rest}"
                );
            }
        }
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// The same property, settled by a shell instead of by reading one.
    ///
    /// `$(…)` needs no quote-balancing to work — it expands inside double quotes and inside none,
    /// and only single quotes stop it — so it is exactly what an unquoted splice costs, and a
    /// marker file is evidence rather than an argument. Nothing else in either script runs: the
    /// file the id names does not exist, so both give up on the line after the assignment.
    #[test]
    fn a_request_id_cannot_run_a_command_when_a_decision_or_a_log_is_written() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        // These scripts are RUN, and the first thing each does is stat a path under the fleet root.
        // Unpinned that is `/boxes/.skein/substrate/requests/…` on the owner's live fleet — the
        // one queue in the fleet that boxes can write, reached here with a payload designed to be
        // hostile. The fixture is the same directory the marker files are watched in, so the whole
        // test acts inside one tree that is deleted when it ends.
        std::env::set_var("SKEIN_FLEET_ROOT", &*dir);
        for which in ["decision", "log"] {
            for field in ["id", "box"] {
                let marker = dir.join(format!("pwned-{which}-{field}"));
                let payload = format!("$(touch {})", marker.display());
                let (box_name, id) = match field {
                    "id" => ("web-main", payload.as_str()),
                    _ => (payload.as_str(), "20260812-1-1"),
                };
                let script = match which {
                    "decision" => decision_script(box_name, id, "denied", false),
                    _ => log_script(box_name, id, "failed", "apt said something"),
                };
                let out = std::process::Command::new("sh")
                    .arg("-c")
                    .arg(&script)
                    .current_dir(&*dir)
                    .output()
                    .expect("sh");
                assert!(
                    !marker.exists(),
                    "the {field} ran a command while the {which} script was being read:\n{script}\n{out:?}"
                );
            }
        }
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// An id is a filename and a shell word, so it is checked as both.
    ///
    /// It used to be checked as neither, quite: "not empty, no slash, no `..`" is a path check, and
    /// it leaves `;`, `$`, a backtick, a pipe, a space and a newline legal in a value that reaches
    /// `sh -c` in the sandbox and names a file in `$SKEIN_HOME` on the host.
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
                decide("no-such-sandbox", &r, false, false)
                    .unwrap_err()
                    .contains("refusing to act"),
                "{bad:?} must be refused by the call that runs the script, not merely describable"
            );
        }
    }

    #[test]
    fn a_decision_never_splices_a_value_into_the_script_unquoted() {
        // `decision_script` reads the fleet root to address the queue; the fixture keeps that read
        // off `/boxes` without changing anything asserted below.
        let _g = crate::testutil::env_lock();
        let root = crate::testutil::tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", &*root);
        let s = decision_script("web-main", "20260812-1-1", "approved", true);
        assert!(s.contains("--arg s 'approved'"), "{s}");
        assert!(s.contains(".remember=$r"), "{s}");
        assert!(
            s.contains("mv -f"),
            "the request is replaced atomically: {s}"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    #[test]
    fn declining_to_remember_is_carried_into_the_decision() {
        // Same read of `$SKEIN_FLEET_ROOT`, same fixture, for the same reason.
        let _g = crate::testutil::env_lock();
        let root = crate::testutil::tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", &*root);
        assert!(decision_script("b", "a", "approved", false).contains("--argjson r false"));
        assert!(decision_script("b", "a", "approved", true).contains("--argjson r true"));
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// **One approval is not how a fleet forgets the packages it already approved** (SKEIN-359).
    ///
    /// `record` merges one request into the whole manifest and writes it back. Read through
    /// `update_json`, whose read used to answer `Manifest::default()` for a file it could not
    /// parse, approving one `apt install` replaced every package the fleet's owner had ever said
    /// yes to with that one — and nothing asks again, so the loss shows up as a rebuilt box coming
    /// back without half its tools, weeks later.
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

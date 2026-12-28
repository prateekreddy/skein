//! A box's standing rules: who set each, what became of it, and the owner's hand on all of them
//! (SKEIN-1614; SKEIN-1593 was the read-only first cut).
//!
//! **Two append-only logs, and which one a record is found in is who wrote it.** The same
//! mechanism as the owner's inbox (`mailbox::owner_inbox`): nothing in either file says who it is
//! from, because a field the writer fills is a field the writer chooses.
//!
//! - **The owner's record**, `state::boxes::rules`. The host writes it, from the cockpit's
//!   Rules tab; the launcher binds the state directory read-only into the box
//!   (`state::boxes::of_box`), so the box reads it as `$SKEIN_STATE/rules.jsonl` and cannot write it.
//!   Every record here is the owner's, or a box's ask the owner accepted (it carries `proposal`).
//! - **The box's own record**, `~/.local/state/skein/rules.jsonl` in the box's private HOME. The
//!   keeper (`src/plugin/hooks/keeper.ts`) writes it, for the agent's `remember_rule` and
//!   `change_rule` tools and for `/skein-rule` typed at the box's terminal. skein cannot tell the
//!   agent from a person at that terminal, so these are said to be set **in the box**, never
//!   by the owner. The host reads it inside the box, through the crossing the Files tab uses.
//!   Each ask in it is also filed in the box's own outbox as a `rule` envelope, which the host
//!   copies without entering the box, for the Inbox ([`fleet_rule_asks`], SKEIN-1664, SKEIN-1517).
//!
//! Both are replayed by [`fold`] and by the keeper's copy of it, box first and owner last, so the
//! owner's word on a rule is always the last one: a rule the owner has touched is the owner's, and
//! nothing the box writes about it afterwards is applied. A box that wants one changed writes a
//! `propose` record, which the owner accepts or declines here.
//!
//! **A repo-wide rule** is one record in `skein_home()/rules/<repo>.jsonl`, host-only, copied into
//! the owner's record of every box of the repo when it is written and whenever a box's rules are
//! read ([`catch_up`]). The copy is what the box can see; the repo file is what a box created later
//! is caught up from.
//!
//! **A rule for every box, in every repo** (scope `person`, SKEIN-1525) is the same again one level
//! up: one record in `skein_home()/rules/.person.jsonl`, written only from the cockpit, copied into
//! the owner's record of every box skein keeps state for, and caught up the same way. It is the
//! owner's alone, as decided at the November 2026 checkpoint (its question 12): a box cannot add
//! one, and a box that finds one wrong asks, as it asks about any rule the owner set.

use crate::place::located;
use crate::sbx::{not_up, NotUp};
use crate::util::Name;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The longest rule, in characters: the keeper's `RULE_MAX`.
pub const RULE_MAX: usize = 500;

/// The most of the box's own record read from inside it.
const OWN_READ_CAP: usize = 256 * 1024;

/// One line of either log.
///
/// `op` is one of `add`, `edit`, `retract`, `merge` (a new rule `id` that replaces every rule in
/// `ids`), `propose` (the box asking: `change` is add/edit/retract/merge/widen, `ids` what it is
/// about, and for a widen `scope` the reach asked for)
/// and `decline` (the owner saying no to `proposal`), or in the box's own log `withdraw` (the box
/// taking back its ask `proposal`, SKEIN-2184). An owner's record carried out for a proposal names it
/// in `proposal`, which is the accept.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Record {
    pub op: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub change: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proposal: String,
    #[serde(default)]
    pub at: String,
}

/// One step in a rule's history.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Step {
    /// `add`, `edit`, `retract`, `merge`, or `widen` (the first step of a rule that replaced one at
    /// a narrower reach).
    pub op: String,
    /// `owner` or `box`: which log it was found in.
    pub by: String,
    pub text: String,
    pub at: String,
    /// The box's ask this step carried out, when the owner accepted one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub proposal: String,
}

/// A rule as it stands.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Rule {
    pub id: String,
    pub text: String,
    /// `box` (this box only), `repo` (every box of its repo) or `person` (every box, every repo).
    pub scope: String,
    /// `owner` once the owner has set or touched it, else `box`. Only a `box` rule is one the box
    /// may change itself.
    #[serde(rename = "setBy")]
    pub set_by: String,
    /// When it was first set.
    #[serde(rename = "setAt")]
    pub set_at: String,
    /// `active`, `retracted`, or `replaced` (by `replacedBy`, a merge).
    pub state: String,
    #[serde(rename = "replacedBy", skip_serializing_if = "String::is_empty")]
    pub replaced_by: String,
    /// Oldest first.
    pub history: Vec<Step>,
}

/// A box's ask to change a rule it may not change itself.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Proposal {
    pub id: String,
    /// `add`, `edit`, `retract`, `merge` or `widen`.
    pub change: String,
    /// The rules it is about (none for an add).
    pub ids: Vec<String>,
    /// The new text, for add, edit and merge.
    pub text: String,
    /// For an add: `box`, `repo` or `person`; for a widen, the reach asked for.
    pub scope: String,
    pub reason: String,
    pub at: String,
    /// `waiting`, `accepted`, `declined`, or `withdrawn` by the box before the owner answered.
    pub state: String,
}

/// What `GET /api/boxes/:name/rules` answers.
#[derive(Debug, Serialize, PartialEq)]
pub struct BoxRules {
    /// The active rules' texts, in the order they were set: what the Rules tab's count reads. The
    /// tab draws `entries` and `proposals`.
    pub rules: Vec<String>,
    /// Every rule, active or not, with its history.
    pub entries: Vec<Rule>,
    /// The box's asks as skein copied them, newest last, each with the text of the rules it is
    /// about: what the Inbox shows, and what an accept carries out ([`fleet_rule_asks`]).
    pub proposals: Vec<RuleAsk>,
    /// Where the box keeps its own record, as the box spells it.
    pub path: String,
    /// Whether the box's own record could be read: false for a box that is not running, whose
    /// entries are then only the ones the owner's record names.
    #[serde(rename = "boxRead")]
    pub box_read: bool,
    /// What a person should know about the list, empty when it speaks for itself.
    pub note: String,
}

fn is_owner_id(id: &str) -> bool {
    id.starts_with("o-")
}

fn is_box_id(id: &str) -> bool {
    id.starts_with("a-")
}

/// A record's scope as a rule keeps it: anything not named is the box's alone.
fn scope_of(s: &str) -> &'static str {
    match s {
        "repo" => "repo",
        "person" => "person",
        _ => "box",
    }
}

/// Replay both logs into rules and asks. Pure, and mirrored by the keeper's `fold`.
///
/// The box's records first, then the owner's. Of the box's, only those about a rule the box set
/// count, and a record about a rule the owner has since touched counts only if it is dated before
/// the owner's first word on it — a date the box wrote, so it decides only what the history shows
/// of the box's own steps; the owner's records then set the text and the state whatever it said.
pub fn fold(own: &[Record], owner: &[Record]) -> (Vec<Rule>, Vec<Proposal>) {
    let mut order: Vec<String> = Vec::new();
    let mut rules: BTreeMap<String, Rule> = BTreeMap::new();
    let mut asks: Vec<Proposal> = Vec::new();
    // The owner's first word on each rule it touches.
    let mut first: BTreeMap<String, String> = BTreeMap::new();
    for r in owner {
        let about = std::iter::once(&r.id)
            .filter(|_| matches!(r.op.as_str(), "edit" | "retract" | "add" | "merge"))
            .chain(r.ids.iter().filter(|_| r.op == "merge"));
        for id in about {
            first.entry(id.clone()).or_insert_with(|| r.at.clone());
        }
    }
    let before_owner = |id: &str, at: &str| first.get(id).is_none_or(|f| at < f.as_str());

    for r in own {
        let step = |op: &str| Step {
            op: op.into(),
            by: "box".into(),
            text: r.text.clone(),
            at: r.at.clone(),
            proposal: String::new(),
        };
        match r.op.as_str() {
            "add" if is_box_id(&r.id) && !rules.contains_key(&r.id) && !r.text.is_empty() => {
                order.push(r.id.clone());
                rules.insert(
                    r.id.clone(),
                    Rule {
                        id: r.id.clone(),
                        text: r.text.clone(),
                        scope: "box".into(),
                        set_by: "box".into(),
                        set_at: r.at.clone(),
                        state: "active".into(),
                        replaced_by: String::new(),
                        history: vec![step("add")],
                    },
                );
            }
            "edit" | "retract" if before_owner(&r.id, &r.at) => {
                if let Some(rule) = rules.get_mut(&r.id).filter(|x| x.state == "active") {
                    if r.op == "edit" && !r.text.is_empty() {
                        rule.text = r.text.clone();
                    }
                    if r.op == "retract" {
                        rule.state = "retracted".into();
                    }
                    let mut s = step(&r.op);
                    s.text = rule.text.clone();
                    rule.history.push(s);
                }
            }
            "merge" if is_box_id(&r.id) && !rules.contains_key(&r.id) && !r.text.is_empty() => {
                let merged: Vec<&String> = r
                    .ids
                    .iter()
                    .filter(|id| {
                        before_owner(id, &r.at)
                            && rules.get(*id).is_some_and(|x| x.state == "active")
                    })
                    .collect();
                if merged.is_empty() {
                    continue;
                }
                for id in merged {
                    let x = rules.get_mut(id).expect("filtered");
                    x.state = "replaced".into();
                    x.replaced_by = r.id.clone();
                }
                order.push(r.id.clone());
                rules.insert(
                    r.id.clone(),
                    Rule {
                        id: r.id.clone(),
                        text: r.text.clone(),
                        scope: "box".into(),
                        set_by: "box".into(),
                        set_at: r.at.clone(),
                        state: "active".into(),
                        replaced_by: String::new(),
                        history: vec![step("merge")],
                    },
                );
            }
            "propose" if r.id.starts_with("p-") && asks.iter().all(|p| p.id != r.id) => {
                asks.push(Proposal {
                    id: r.id.clone(),
                    change: r.change.clone(),
                    ids: r.ids.clone(),
                    text: r.text.clone(),
                    scope: scope_of(&r.scope).into(),
                    reason: r.reason.clone(),
                    at: r.at.clone(),
                    state: "waiting".into(),
                });
            }
            // The owner's records are replayed after this, so an answer stands over it.
            "withdraw" => {
                if let Some(p) = asks.iter_mut().find(|p| p.id == r.proposal) {
                    p.state = "withdrawn".into();
                }
            }
            _ => {}
        }
    }

    for r in owner {
        let step = |op: &str| Step {
            op: op.into(),
            by: "owner".into(),
            text: r.text.clone(),
            at: r.at.clone(),
            proposal: r.proposal.clone(),
        };
        let scope = scope_of(&r.scope);
        let fresh = |op: &str| Rule {
            id: r.id.clone(),
            text: r.text.clone(),
            scope: scope.into(),
            set_by: "owner".into(),
            set_at: r.at.clone(),
            state: "active".into(),
            replaced_by: String::new(),
            history: vec![step(op)],
        };
        match r.op.as_str() {
            "add" if is_owner_id(&r.id) && !rules.contains_key(&r.id) => {
                order.push(r.id.clone());
                rules.insert(r.id.clone(), fresh("add"));
            }
            "edit" | "retract" if !r.id.is_empty() => {
                if !rules.contains_key(&r.id) {
                    // A rule the box set, from a box whose own record could not be read: the
                    // owner's record carries the text, so the rule is still shown.
                    order.push(r.id.clone());
                    let mut x = fresh(&r.op);
                    x.set_at = String::new();
                    rules.insert(r.id.clone(), x);
                } else {
                    rules
                        .get_mut(&r.id)
                        .expect("present")
                        .history
                        .push(step(&r.op));
                }
                let rule = rules.get_mut(&r.id).expect("present");
                rule.set_by = "owner".into();
                if !r.text.is_empty() {
                    rule.text = r.text.clone();
                }
                rule.state = if r.op == "edit" {
                    "active"
                } else {
                    "retracted"
                }
                .into();
                rule.replaced_by.clear();
            }
            "merge" if is_owner_id(&r.id) && !rules.contains_key(&r.id) => {
                for id in &r.ids {
                    if let Some(x) = rules.get_mut(id) {
                        x.set_by = "owner".into();
                        x.state = "replaced".into();
                        x.replaced_by = r.id.clone();
                    }
                }
                order.push(r.id.clone());
                // A widen is a merge of one rule into its copy at a wider reach, and its history
                // says so (SKEIN-1525).
                rules.insert(
                    r.id.clone(),
                    fresh(if r.change == "widen" {
                        "widen"
                    } else {
                        "merge"
                    }),
                );
            }
            "decline" => {
                if let Some(p) = asks.iter_mut().find(|p| p.id == r.proposal) {
                    p.state = "declined".into();
                }
            }
            _ => {}
        }
        if !r.proposal.is_empty() && r.op != "decline" {
            if let Some(p) = asks.iter_mut().find(|p| p.id == r.proposal) {
                p.state = "accepted".into();
            }
        }
    }
    let rules = order
        .into_iter()
        .filter_map(|id| rules.remove(&id))
        .collect();
    (rules, asks)
}

/// Every record in one log; a line that is not one is skipped, as the keeper skips it.
pub fn parse_log(text: &str) -> Vec<Record> {
    text.lines()
        .filter_map(|l| serde_json::from_str::<Record>(l.trim()).ok())
        .collect()
}

/// A rules file from before SKEIN-1614, `- rule` a line, as the keeper imports it: rule `n`
/// (1-based, blank lines not counted) is `a-import-<n>`, set in the box.
pub fn legacy_records(text: &str) -> Vec<Record> {
    text.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .enumerate()
        .map(|(i, l)| Record {
            op: "add".into(),
            id: format!("a-import-{}", i + 1),
            text: l.strip_prefix("- ").unwrap_or(l).trim().to_string(),
            ..Default::default()
        })
        .collect()
}

/// The owner's record of one box, which the box reads as `$SKEIN_STATE/rules.jsonl`.
pub fn owner_record(name: &Name) -> PathBuf {
    crate::state::boxes::rules(&crate::config::skein_home(), name.as_str())
}

/// A repo's own record of its repo-wide rules. Host-only: no box reads this file.
pub fn repo_record(repo: &str) -> PathBuf {
    crate::state::home::repo_rules(&crate::config::skein_home(), repo)
}

/// The owner's record of the rules for every box in every repo. Host-only, as a repo's is.
pub fn person_record() -> PathBuf {
    crate::state::home::person_rules(&crate::config::skein_home())
}

fn lock_path() -> crate::state::locks::Lock {
    crate::state::locks::rules(&crate::config::skein_home())
}

/// The text of a record, nothing when it cannot be read. A line cut off inside a character spoils
/// itself and not the rest.
fn read_record(path: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into_owned()
}

fn read_lines(path: &Path) -> Vec<String> {
    read_record(path)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect()
}

/// Add `lines` to a record, whole or not at all: what of them got in before a full disk refused the
/// rest is taken out again. A line cut off by a crash is ended first, so the next is not joined to it.
fn append(path: &Path, lines: &[String]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::FileExt;
    if lines.is_empty() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("opening {}: {e}", path.display()))?;
    let cannot = |e: std::io::Error| format!("writing {}: {e}", path.display());
    let len = f.metadata().map_err(cannot)?.len();
    let mut last = *b"\n";
    if len > 0 {
        f.read_exact_at(&mut last, len - 1).map_err(cannot)?;
    }
    let cut = if &last == b"\n" { "" } else { "\n" };
    let text = format!("{cut}{}\n", lines.join("\n"));
    f.write_all(text.as_bytes()).map_err(|e| {
        let _ = f.set_len(len);
        cannot(e)
    })
}

/// The repo a box belongs to, `None` for a box in none, or why that cannot be told.
fn repo_of(name: &str) -> Result<Option<String>, String> {
    Ok(crate::repos::repo_for_box(name)?.map(|r| r.id))
}

/// Every box skein keeps state for.
fn every_box() -> Vec<Name> {
    let Ok(dirs) = std::fs::read_dir(crate::state::boxes::root(&crate::config::skein_home()))
    else {
        return Vec::new();
    };
    dirs.flatten()
        .filter(|d| d.path().is_dir())
        .filter_map(|d| d.file_name().into_string().ok())
        .filter_map(|n| Name::new(&n))
        .collect()
}

/// Every box skein keeps state for that belongs to `repo`.
fn boxes_of(repo: &str) -> Result<Vec<Name>, String> {
    let mut out = Vec::new();
    for name in every_box() {
        if repo_of(&name)?.as_deref() == Some(repo) {
            out.push(name);
        }
    }
    Ok(out)
}

/// Copy into one box's owner record every record for every box, and every repo-wide record of its
/// repo, that it does not yet have. Lines are copied whole, so one already there is recognised as
/// itself.
///
/// The repo's records first, as [`read_shared_rules`] folds them: a repo rule widened to every box
/// is replaced by a record for every box that names it, which [`fold`] applies only to a rule it
/// has already met.
pub fn catch_up(name: &Name) -> Result<(), String> {
    let mut wanted = match repo_of(name)? {
        Some(repo) => read_lines(&repo_record(&repo)),
        None => Vec::new(),
    };
    wanted.extend(read_lines(&person_record()));
    if wanted.is_empty() {
        return Ok(());
    }
    crate::state::locks::hold(&lock_path(), || {
        let have: BTreeSet<String> = read_lines(&owner_record(name)).into_iter().collect();
        let missing: Vec<String> = wanted.into_iter().filter(|l| !have.contains(l)).collect();
        append(&owner_record(name), &missing)
    })
}

/// The guest script: a status line naming the box's own record, the record, and a file from
/// before SKEIN-1614 when the keeper has not yet imported it.
pub(crate) const RULES_SCRIPT: &str = "d=\"$HOME/.local/state/skein\"; \
     printf 'SKEIN_RULES OK %s\\n' \"$d/rules.jsonl\"; \
     [ -f \"$d/rules.jsonl\" ] && head -c 262144 \"$d/rules.jsonl\"; \
     if [ -f \"$d/standing-rules.md\" ]; then printf '\\nSKEIN_RULES_LEGACY\\n'; \
     head -c 65536 \"$d/standing-rules.md\"; fi; true";

/// What the box answered: its own records (a legacy file read as the keeper will import it), and
/// where it keeps them. `Err` when the answer is not one the script gives.
pub(crate) fn parse_own(raw: &str) -> Result<(Vec<Record>, String, bool), String> {
    let (head, body) = raw.split_once('\n').unwrap_or((raw, ""));
    let path = head
        .trim()
        .strip_prefix("SKEIN_RULES OK ")
        .ok_or("the box did not answer with its rules")?;
    let (log, legacy) = match body.split_once("\nSKEIN_RULES_LEGACY\n") {
        Some((log, legacy)) => (log, Some(legacy)),
        None => (body, None),
    };
    let mut records = parse_log(log);
    if let Some(old) = legacy {
        let known: BTreeSet<String> = records.iter().map(|r| r.id.clone()).collect();
        records.extend(
            legacy_records(old)
                .into_iter()
                .filter(|r| !known.contains(&r.id)),
        );
    }
    Ok((records, path.to_string(), log.len() >= OWN_READ_CAP))
}

/// Put the two logs together into the answer.
pub(crate) fn view(
    own: Option<(Vec<Record>, String, bool)>,
    owner: &[Record],
    proposals: Vec<RuleAsk>,
    why_unread: &str,
) -> BoxRules {
    let box_read = own.is_some();
    let (own, path, cut) = own.unwrap_or_default();
    let (entries, _) = fold(&own, owner);
    let rules: Vec<String> = entries
        .iter()
        .filter(|r| r.state == "active")
        .map(|r| r.text.clone())
        .collect();
    let note = if !box_read {
        format!("Only the rules you have set or changed are shown: {why_unread}")
    } else if cut {
        format!(
            "Only the first {} KB of the box's own record was read.",
            OWN_READ_CAP / 1024
        )
    } else if entries.is_empty() {
        "No standing rules are recorded for this box. Add one here, or ask the box to remember \
         one."
            .to_string()
    } else {
        String::new()
    };
    BoxRules {
        rules,
        entries,
        proposals,
        path,
        box_read,
        note,
    }
}

fn read_owner(name: &Name) -> Vec<Record> {
    try_read_owner(name).unwrap_or_default()
}

/// The owner's record of one box, or why it could not be read. No record is an empty one: the
/// owner has set nothing for this box yet.
fn try_read_owner(name: &Name) -> Result<Vec<Record>, String> {
    let path = owner_record(name);
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(parse_log(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The box's own record, read inside it, or why it could not be.
fn read_own(name: &Name) -> Result<(Vec<Record>, String, bool), String> {
    match not_up(name) {
        None => {}
        Some(NotUp::NotRunning) => return Err(
            "this box is not running, and the rules it set itself are read from inside it — start \
             it to see them"
                .into(),
        ),
        Some(NotUp::CannotTell) => return Err(
            "skein could not tell whether this box is running, and the rules it set itself are \
             read from inside it"
                .into(),
        ),
    }
    let raw = located(name)?.exec(RULES_SCRIPT, Duration::from_secs(15))?;
    parse_own(&raw)
}

fn known_box(name: &Name) -> Result<(), String> {
    if !crate::state::boxes::of_box(&crate::config::skein_home(), name.as_str()).is_dir() {
        return Err(format!("skein keeps no box called {name}"));
    }
    Ok(())
}

/// Read one box's standing rules: the owner's record on the host, the box's own from inside it, and
/// its asks from skein's copies of them.
pub fn read_box_rules(name: &Name) -> Result<BoxRules, String> {
    known_box(name)?;
    let _ = catch_up(name);
    let owner = read_owner(name);
    let asks = copied_asks(name, &owner);
    Ok(match read_own(name) {
        Ok(own) => view(Some(own), &owner, asks, ""),
        Err(why) => view(None, &owner, asks, &why),
    })
}

// ───────────────────────────── the asks, filed for the Inbox ─────────────────────────────
//
// **Each ask is filed where the host reads it without entering the box** (SKEIN-1664). The keeper
// files it as a `rule` envelope, `<fleet root>/.skein/outbox/<box>/<id>.json`, in the outbox the
// launcher binds read-write into that box alone, as a permission prompt is filed (`crate::permask`,
// SKEIN-1517 slice 5): the directory says which box asked, never the file. skein copies it once
// (`crate::outbox`) and reads only the copy. Whether an ask still waits is the owner's record's
// word, which only the host writes, so a box cannot file an ask as answered or keep an answered one
// waiting; the box's inbox is told the same ([`recorded_answers`]). Everything else in the envelope
// is the box's, as the ask in its own log is, so the copy is what is shown and what an accept carries
// out, whatever the box's log says by then ([`change_box_rules`]).

/// The shape tag of a rule ask. An ask read from an envelope is of this shape by its kind.
pub const ASK_SHAPE: &str = "rule-ask-1";

/// The kind of the envelope a rule ask is filed as (`crate::outbox`).
pub const KIND: &str = "rule";

/// A box's ask to change a standing rule (`crate::box_rules`, SKEIN-1517 slice 5): `approved`
/// when the owner accepted it, `denied` when they declined it, and `withdrawn` when the box took it
/// back before either.
pub static QUEUE: crate::mailbox::Queue = crate::mailbox::Queue {
    name: KIND,
    states: &["received", "approved", "denied", "withdrawn", "refused"],
    sentence,
};

fn sentence(a: &crate::mailbox::Answers) -> String {
    use crate::mailbox::reason;
    let id = &a.request;
    match a.state.as_str() {
        "received" => {
            format!("rule ask {id}, received: it waits for the owner in the Rules tab")
        }
        "approved" => format!("rule ask {id}, accepted by the owner"),
        "denied" => format!("rule ask {id}, declined by the owner"),
        "withdrawn" => {
            format!("rule ask {id}, withdrawn: you took it back before the owner answered")
        }
        _ => format!("rule ask {id}, refused: {}", reason(a)),
    }
}

/// How many of one box's waiting asks are offered at once, the oldest: a box cannot fill the
/// Inbox by asking.
pub const ASK_CAP: usize = 10;

/// An ask as the keeper files it.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub(crate) struct Filed {
    #[serde(default)]
    pub shape: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub change: String,
    #[serde(default)]
    pub ids: Vec<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub at: String,
    /// The text each rule in `ids` has in the box, as the keeper saw it. Used only for a rule the
    /// owner's record does not hold, which is one the box set and the owner has not touched.
    #[serde(default)]
    pub before: Vec<Seen>,
    /// When skein took the box's withdrawal of it ([`crate::outbox::ended`]). Never the envelope's.
    #[serde(skip)]
    pub withdrawn: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub(crate) struct Seen {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub text: String,
}

impl Filed {
    /// Whether this is an ask skein can show and answer: its shape, an id that is its file's name,
    /// a change the owner can make, and texts no longer than a rule.
    fn usable(&self, file: &str) -> bool {
        let nameable = |id: &str| {
            !id.is_empty()
                && id.len() <= 64
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
        };
        self.shape == ASK_SHAPE
            && self.id.starts_with("p-")
            && nameable(&self.id)
            && file == format!("{}.json", self.id)
            && matches!(
                self.change.as_str(),
                "add" | "edit" | "retract" | "merge" | "widen"
            )
            && self.ids.len() <= 32
            && self.ids.iter().all(|id| nameable(id))
            && self.text.chars().count() <= RULE_MAX
            && self.reason.chars().count() <= RULE_MAX
    }
}

/// A box's ask, as the Inbox shows it (SKEIN-1646): the ask, the text each rule it is about has
/// now, in the order the ask names them, and when the owner answered it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RuleAsk {
    #[serde(rename = "box")]
    pub box_name: String,
    #[serde(flatten)]
    pub proposal: Proposal,
    /// The texts the rules in `proposal.ids` have now. A rule the box no longer has is left out,
    /// so an edit of one reads as having nothing before it rather than a made-up text.
    pub before: Vec<String>,
    /// When the owner answered it, as the owner's record dates the answer, or when skein took the
    /// box's withdrawal of it; empty while it waits.
    pub decided: String,
}

/// One box's filed asks, against the owner's record of it. Pure.
///
/// The state is the owner's record's: the asks are replayed as `propose` records with it, and each
/// one the box took back as a `withdraw`, by [`fold`], as if they were the box's own log. A rule's text before is the owner's record's when
/// it holds the rule, the owner's word being the last; else the box's.
pub(crate) fn rule_asks(box_name: &str, filed: Vec<Filed>, owner: &[Record]) -> Vec<RuleAsk> {
    let taken_back = filed.iter().filter_map(|f| {
        Some(Record {
            op: "withdraw".into(),
            proposal: f.id.clone(),
            at: f.withdrawn.clone()?,
            ..Default::default()
        })
    });
    let asked: Vec<Record> = filed
        .iter()
        .map(|f| Record {
            op: "propose".into(),
            id: f.id.clone(),
            change: f.change.clone(),
            ids: f.ids.clone(),
            text: f.text.clone(),
            scope: f.scope.clone(),
            reason: f.reason.clone(),
            at: f.at.clone(),
            ..Default::default()
        })
        .chain(taken_back)
        .collect();
    let (rules, proposals) = fold(&asked, owner);
    let mut out: Vec<RuleAsk> = proposals
        .into_iter()
        .map(|p| {
            let ask = filed.iter().find(|f| f.id == p.id);
            let seen = ask.map(|f| f.before.as_slice()).unwrap_or_default();
            let before = p
                .ids
                .iter()
                .filter_map(|id| {
                    rules
                        .iter()
                        .find(|r| &r.id == id)
                        .map(|r| r.text.clone())
                        .or_else(|| {
                            seen.iter()
                                .find(|s| &s.id == id && !s.text.is_empty())
                                .map(|s| s.text.clone())
                        })
                })
                .collect();
            let decided = match p.state.as_str() {
                "waiting" => String::new(),
                "withdrawn" => ask.and_then(|f| f.withdrawn.clone()).unwrap_or_default(),
                _ => owner
                    .iter()
                    .find(|r| r.proposal == p.id)
                    .map(|r| r.at.clone())
                    .unwrap_or_default(),
            };
            RuleAsk {
                box_name: box_name.to_string(),
                proposal: p,
                before,
                decided,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        (a.proposal.at.as_str(), a.proposal.id.as_str())
            .cmp(&(b.proposal.at.as_str(), b.proposal.id.as_str()))
    });
    let mut waiting = 0;
    out.retain(|a| {
        if a.proposal.state != "waiting" {
            return true;
        }
        waiting += 1;
        waiting <= ASK_CAP
    });
    out
}

/// The ask a box's `rule` envelope makes, or why skein will not show it.
pub(crate) fn ask_of(env: &crate::outbox::Envelope) -> Result<Filed, crate::outbox::Refusal> {
    let refused = |why: String| crate::outbox::Refusal {
        queue: KIND.into(),
        why,
    };
    if env.kind != KIND {
        return Err(refused(format!("a {} is not a rule ask", env.kind)));
    }
    if env.supersedes.is_some() {
        return Err(refused(
            "a rule ask supersedes nothing: ask again with change_rule".into(),
        ));
    }
    let mut f: Filed = serde_json::from_value(env.body.clone())
        .map_err(|e| refused(format!("its body is not a rule ask ({e})")))?;
    f.shape = ASK_SHAPE.into();
    f.id = env.id.clone();
    f.at = env.at.clone();
    if !f.usable(&format!("{}.json", env.id)) {
        return Err(refused(format!(
            "it is not a rule ask skein can show: its id starts with p-, its change is add, edit, \
             retract or merge, it names at most 32 rules, and its text and reason are at most \
             {RULE_MAX} characters each"
        )));
    }
    Ok(f)
}

/// **The judge of a rule envelope, or of a withdrawal of one** (SKEIN-1517, slice 5; SKEIN-2184),
/// under the box's copy lock.
///
/// An ask is taken when it reads as one. A withdrawal is taken while the ask still waits, and
/// refused, naming what became of it, once the owner answered it or the box took it back already.
/// The owner's answer is written under the same lock ([`change_box_rules`]), so of the two the first
/// wins.
pub fn judge(
    box_name: &str,
    env: &crate::outbox::Envelope,
) -> Result<crate::outbox::Take, crate::outbox::Refusal> {
    use crate::outbox::Take;
    if env.kind != crate::outbox::WITHDRAW {
        return ask_of(env).map(|_| Take::New);
    }
    let refused = |why: String| crate::outbox::Refusal {
        queue: crate::outbox::WITHDRAW.into(),
        why,
    };
    let target = env.withdraws.as_deref().unwrap_or_default();
    let name =
        Name::new(box_name).ok_or_else(|| refused(format!("unusable box name {box_name:?}")))?;
    let owner = try_read_owner(&name).map_err(|e| {
        refused(format!(
            "skein could not read whether the owner has answered rule ask {target} ({e}), so it \
             still stands; withdraw it again later"
        ))
    })?;
    if let Some(r) = answer_in(&owner, target) {
        return Err(refused(format!(
            "rule ask {target} was already {} at {}, before skein read your withdrawal; an answered \
             rule ask cannot be taken back",
            said(&r),
            crate::mailbox::stamp_of(&r.at)
        )));
    }
    match crate::outbox::ended(box_name, target) {
        Some(e) if e.by != env.id => Err(refused(format!(
            "rule ask {target} was already withdrawn by {} at {}",
            e.by,
            crate::mailbox::stamp_of(&e.at)
        ))),
        _ => Ok(Take::EndsWhatItNames),
    }
}

/// The owner's record that answers ask `id`, when there is one: its accept or its decline.
fn answer_in(owner: &[Record], id: &str) -> Option<Record> {
    owner.iter().find(|r| r.proposal == id).cloned()
}

/// What a second answer to rule ask `id` is told (`mailbox::answered_first`): `accepted` or
/// `declined`, and when.
pub fn first_answer(box_name: &str, id: &str) -> Option<String> {
    let r = answer_in(&read_owner(&Name::new(box_name)?), id)?;
    Some(crate::mailbox::answered_first(
        box_name,
        "rule ask",
        said(&r),
        &r.at,
    ))
}

/// What the owner's record `r`, the answer to an ask, says became of it.
fn said(r: &Record) -> &'static str {
    match r.op.as_str() {
        "decline" => "declined",
        _ => "accepted",
    }
}

/// What the owner's answer to ask `id` is refused with when the box took the ask back first.
fn refuse_if_withdrawn(name: &Name, id: &str) -> Result<(), String> {
    match crate::outbox::ended(name.as_str(), id) {
        Some(e) => Err(format!(
            "{name} withdrew this ask at {}. Nothing was changed.",
            crate::mailbox::stamp_of(&e.at)
        )),
        None => Ok(()),
    }
}

/// When a rule envelope's ask has its final answer: when the owner accepted or declined it, or when
/// the box withdrew it.
pub fn settled(box_name: &str, env: &crate::outbox::Envelope) -> Option<String> {
    (env.kind == KIND).then_some(())?;
    let name = Name::new(box_name)?;
    answer_in(&read_owner(&name), &env.id)
        .map(|r| r.at)
        .or_else(|| crate::outbox::ended(box_name, &env.id).map(|e| e.at))
}

/// The answer this box's inbox should hold for each rule ask skein copied from it, each with when
/// (SKEIN-1517, slice 5): `approved` or `denied` once the owner accepted or declined it, as the
/// owner's record says, `withdrawn` once the box took it back, and `received` until then.
pub fn recorded_answers(box_name: &Name) -> Vec<(crate::mailbox::Answers, String)> {
    let owner = read_owner(box_name);
    crate::outbox::copied(box_name.as_str())
        .into_iter()
        .filter(|c| ask_of(&c.envelope).is_ok())
        .map(|c| {
            let id = c.envelope.id;
            let ended = crate::outbox::ended(box_name.as_str(), &id);
            let (state, by, at) = match (answer_in(&owner, &id), ended) {
                (Some(r), _) if r.op == "decline" => ("denied", None, r.at),
                (Some(r), _) => ("approved", None, r.at),
                (None, Some(e)) => ("withdrawn", Some(e.by), e.at),
                (None, None) => ("received", None, c.copied),
            };
            (
                crate::mailbox::Answers {
                    by,
                    ..crate::mailbox::answers_to(KIND, &id, state)
                },
                crate::mailbox::stamp_of(&at),
            )
        })
        .collect()
}

/// Copy what is new in every outbox, rule asks and their withdrawals alone; every other envelope is left for the pass that judges every kind
/// (`inbox::copy_box`). For the Inbox, so an ask filed since skein's last pass is shown now. Each
/// box whose outbox could not be copied, with why.
fn copy_every_box() -> Vec<(String, String)> {
    let mut unread = Vec::new();
    for name in crate::outbox::filing_boxes() {
        if let Err(e) = copy_asks(&name) {
            unread.push((name.as_str().to_string(), e));
        }
    }
    unread
}

/// Copy what is new in one box's outbox, rule asks and their withdrawals alone.
fn copy_asks(name: &Name) -> Result<(), String> {
    let n = name.as_str();
    crate::outbox::copy_kind(name, KIND, |env| judge(n, env)).map(|_| ())
}

/// Every usable ask skein copied from this box, each with when the box took it back.
fn filed_asks(name: &Name) -> Vec<Filed> {
    crate::outbox::copied(name.as_str())
        .iter()
        .filter_map(|c| ask_of(&c.envelope).ok())
        .map(|f| Filed {
            withdrawn: crate::outbox::ended(name.as_str(), &f.id).map(|e| e.at),
            ..f
        })
        .collect()
}

/// Every box's filed asks, waiting and answered, read off the host with no box entered. The
/// outboxes are copied first, so an ask filed since skein's last pass is shown now.
///
/// Each box with an ask is caught up with its repo's rules first ([`catch_up`]), so an ask about a
/// repo-wide rule shows that rule's text before it. A box skein keeps no state for is skipped.
///
/// Beside them, each box whose asks could not be read, with why (SKEIN-1941): its outbox could not
/// be copied, so an ask it filed since is missing, or the owner's record of it could not be read,
/// so which of its asks were answered is not known and none of them is listed. The Inbox says so
/// (`queue::request_rows`) rather than read a missing ask as nothing waiting.
pub fn fleet_rule_asks() -> (Vec<RuleAsk>, Vec<(String, String)>) {
    let mut unread = copy_every_box();
    let mut asks = Vec::new();
    for name in crate::outbox::copied_boxes() {
        let filed = filed_asks(&name);
        if filed.is_empty() || known_box(&name).is_err() {
            continue;
        }
        let _ = catch_up(&name);
        match try_read_owner(&name) {
            Ok(owner) => asks.extend(rule_asks(&name, filed, &owner)),
            Err(e) => unread.push((name.as_str().to_string(), e)),
        }
    }
    (asks, unread)
}

/// One box's asks as the Inbox shows them, what is new in its outbox copied first. An outbox that
/// cannot be copied is the Inbox's to say ([`fleet_rule_asks`]).
fn copied_asks(name: &Name, owner: &[Record]) -> Vec<RuleAsk> {
    let _ = copy_asks(name);
    rule_asks(name, filed_asks(name), owner)
}

/// Whether the box's own record still says what `ask` showed the owner: the same ask, where that
/// record holds it, about rules that read as they were shown. `rules` and `own` are that record,
/// folded with the owner's.
fn still_as_shown(ask: &RuleAsk, rules: &[Rule], own: &[Proposal]) -> bool {
    let said = |p: &Proposal| {
        (
            p.change.clone(),
            p.ids.clone(),
            p.text.clone(),
            p.scope.clone(),
        )
    };
    let now: Vec<&str> = ask
        .proposal
        .ids
        .iter()
        .filter_map(|id| rules.iter().find(|r| &r.id == id))
        .map(|r| r.text.as_str())
        .collect();
    now == ask.before
        && own
            .iter()
            .filter(|p| p.id == ask.proposal.id)
            .all(|p| said(p) == said(&ask.proposal))
}

/// What the owner asks for, as `POST /api/boxes/:name/rules` takes it.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Change {
    /// `add`, `edit`, `retract`, `merge`, `widen`, `accept` or `decline`.
    pub action: String,
    /// The rule, for edit and retract; the proposal, for accept and decline.
    #[serde(default)]
    pub id: String,
    /// The rules merged, for merge.
    #[serde(default)]
    pub ids: Vec<String>,
    /// The new text, for add, edit and merge.
    #[serde(default)]
    pub text: String,
    /// For add: `box` (the default), `repo` or `person`; for widen, `repo` or `person`.
    #[serde(default)]
    pub scope: String,
}

fn new_id(prefix: &str) -> Result<String, String> {
    use std::io::Read;
    let mut raw = [0u8; 6];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut raw))
        .map_err(|e| format!("no randomness for a rule id: {e}"))?;
    Ok(format!(
        "{prefix}-{}",
        raw.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ))
}

fn clean(text: &str) -> Result<String, String> {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        return Err("a rule cannot be empty".into());
    }
    let n = t.chars().count();
    if n > RULE_MAX {
        return Err(format!(
            "a rule is at most {RULE_MAX} characters, and this one is {n}"
        ));
    }
    Ok(t)
}

/// The owner's records a change comes to, against the rules as they stand. Pure.
///
/// Refuses what would not change anything a person meant: an edit or retract of a rule that is
/// not active, a merge of fewer than two or of rules with different scopes, an answer to an ask
/// that is not waiting.
pub(crate) fn plan(
    c: &Change,
    rules: &[Rule],
    asks: &[Proposal],
    in_repo: bool,
    now: &str,
    mint: &mut dyn FnMut() -> Result<String, String>,
) -> Result<Vec<Record>, String> {
    let active = |id: &str| -> Result<&Rule, String> {
        rules
            .iter()
            .find(|r| r.id == id && r.state == "active")
            .ok_or_else(|| format!("no active rule {id}"))
    };
    let rec = |op: &str, id: String, text: String, scope: &str| Record {
        op: op.into(),
        id,
        text,
        scope: scope.into(),
        at: now.into(),
        ..Default::default()
    };
    match c.action.as_str() {
        "add" => {
            let scope = match c.scope.as_str() {
                "" | "box" => "box",
                "repo" if in_repo => "repo",
                "repo" => {
                    return Err("this box belongs to no repo, so a rule cannot be repo-wide".into())
                }
                "person" => "person",
                other => return Err(format!("unknown scope {other:?}")),
            };
            Ok(vec![rec("add", mint()?, clean(&c.text)?, scope)])
        }
        "edit" => {
            let r = active(&c.id)?;
            Ok(vec![rec("edit", r.id.clone(), clean(&c.text)?, &r.scope)])
        }
        "retract" => {
            let r = active(&c.id)?;
            Ok(vec![rec("retract", r.id.clone(), r.text.clone(), &r.scope)])
        }
        "merge" => {
            let set: BTreeSet<&String> = c.ids.iter().collect();
            if set.len() < 2 {
                return Err("a merge takes two rules or more".into());
            }
            let found = set
                .iter()
                .map(|id| active(id))
                .collect::<Result<Vec<_>, _>>()?;
            let scope = found[0].scope.clone();
            if found.iter().any(|r| r.scope != scope) {
                return Err(
                    "rules that reach different boxes cannot be merged: one for this box, one for \
                     its repo and one for every box are each kept apart"
                        .into(),
                );
            }
            let mut m = rec("merge", mint()?, clean(&c.text)?, &scope);
            m.ids = set.into_iter().cloned().collect();
            Ok(vec![m])
        }
        // A rule made to reach more boxes (SKEIN-1525): one owner's merge of the rule into its copy at
        // the wider reach, marked `widen`, so every box the wider one reaches keeps it once and the
        // history says it was widened, not retracted.
        "widen" => {
            let r = active(&c.id)?;
            let to = match c.scope.as_str() {
                "repo" if in_repo => "repo",
                "repo" => {
                    return Err("this box belongs to no repo, so a rule cannot be repo-wide".into())
                }
                "person" => "person",
                other => return Err(format!("unknown scope {other:?} to widen a rule to")),
            };
            if !matches!((r.scope.as_str(), to), ("box", _) | ("repo", "person")) {
                return Err(format!(
                    "rule {} already reaches {}",
                    r.id,
                    if r.scope == "person" {
                        "every box in every repo"
                    } else {
                        "every box of the repo"
                    }
                ));
            }
            let mut w = rec("merge", mint()?, r.text.clone(), to);
            w.ids = vec![r.id.clone()];
            w.change = "widen".into();
            Ok(vec![w])
        }
        "accept" | "decline" => {
            let p = asks
                .iter()
                .find(|p| p.id == c.id && p.state == "waiting")
                .ok_or_else(|| format!("no waiting ask {}", c.id))?;
            if c.action == "decline" {
                return Ok(vec![Record {
                    op: "decline".into(),
                    proposal: p.id.clone(),
                    at: now.into(),
                    ..Default::default()
                }]);
            }
            let as_asked = Change {
                action: p.change.clone(),
                id: p.ids.first().cloned().unwrap_or_default(),
                ids: p.ids.clone(),
                text: p.text.clone(),
                scope: p.scope.clone(),
            };
            if as_asked.action == "accept" || as_asked.action == "decline" {
                return Err(format!("ask {} asks for nothing skein can do", p.id));
            }
            let mut out = plan(&as_asked, rules, asks, in_repo, now, mint)?;
            for r in &mut out {
                r.proposal = p.id.clone();
            }
            Ok(out)
        }
        other => Err(format!("unknown action {other:?}")),
    }
}

/// Append the owner's records a change came to, each to every record it reaches: a repo-wide one
/// to the repo's record and every box of `repo`, one for every box to the person's record and
/// every box, any other to `last` alone. Run under the rules lock.
///
/// `last`'s own record is written last: it is where the answer to its ask is read
/// ([`answer_in`]), so a failure on the way leaves the ask unanswered rather than answered by a
/// call that said it failed.
fn write_records(
    planned: &[Record],
    repo: Option<&str>,
    last: Option<&Name>,
) -> Result<(), String> {
    for r in planned {
        let line = serde_json::to_string(r).map_err(|e| e.to_string())?;
        let (record, reached) = match (r.scope.as_str(), repo) {
            ("repo", Some(repo)) => (Some(repo_record(repo)), boxes_of(repo)?),
            ("person", _) => (Some(person_record()), every_box()),
            _ => (None, Vec::new()),
        };
        if let Some(record) = record {
            append(&record, std::slice::from_ref(&line))?;
        }
        let mut boxes: Vec<Name> = reached.into_iter().filter(|b| Some(b) != last).collect();
        boxes.extend(last.cloned());
        for b in boxes {
            append(&owner_record(&b), std::slice::from_ref(&line))?;
        }
    }
    Ok(())
}

/// For tests: run in [`change_box_rules`] after the change is planned against the rules as read
/// and before the lock its records are appended under, where a second answer sent at the same
/// moment would fall.
///
/// Cloned out of its own mutex before it runs, so two threads can be inside it at once.
#[cfg(test)]
pub(crate) static WHILE_ANSWERING: std::sync::Mutex<
    Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
> = std::sync::Mutex::new(None);

/// Make one change to a box's rules, as the owner, and answer with the rules after it.
///
/// A change to a rule the box set needs the box's own record, so it needs the box running; a
/// change to one the owner set does not. A repo-wide record goes to the repo's record and to every
/// box of the repo; a record for every box goes to the person's record and to every box.
///
/// **An ask is answered as it was shown** (docs/decisions/the-approving-side-keeps-the-bytes.md):
/// from skein's copy of it, whether or not the box runs. An accept is refused, and the ask left
/// waiting, when the box's own record says something else by then ([`still_as_shown`]). A decline
/// changes no rule, so it goes through whatever that record says.
///
/// An answer is written under the lock the box's withdrawals are copied under
/// (`outbox::with_requests_lock`), so of an answer and a withdrawal the first wins and the other is
/// refused (SKEIN-2184).
pub fn change_box_rules(name: &Name, c: &Change) -> Result<BoxRules, String> {
    known_box(name)?;
    let _ = catch_up(name);
    change_against(name, c, read_own(name))
}

/// [`change_box_rules`], with the box's own record as it was read, or why it was not.
fn change_against(
    name: &Name,
    c: &Change,
    own: Result<(Vec<Record>, String, bool), String>,
) -> Result<BoxRules, String> {
    let owner = read_owner(name);
    let (rules, in_box) = fold(own.as_ref().map(|o| o.0.as_slice()).unwrap_or(&[]), &owner);
    let shown = copied_asks(name, &owner);
    let asks: Vec<Proposal> = shown.iter().map(|a| a.proposal.clone()).collect();
    let answering = matches!(c.action.as_str(), "accept" | "decline");
    if answering {
        refuse_if_withdrawn(name, &c.id)?;
    }
    let repo = repo_of(name)?;
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let planned =
        plan(c, &rules, &asks, repo.is_some(), &now, &mut || new_id("o")).map_err(|e| {
            match (&own, e.starts_with("no ")) {
                (Err(why), true) => format!("{e} — {why}"),
                _ => e,
            }
        })?;
    if c.action == "accept"
        && shown
            .iter()
            .any(|a| a.proposal.id == c.id && !still_as_shown(a, &rules, &in_box))
    {
        return Err(format!(
            "{name} has changed what this ask is about since it asked, so nothing was accepted and \
             the ask still waits. Decline it, and have the box ask again if you want the change"
        ));
    }
    #[cfg(test)]
    if let Some(hook) = WHILE_ANSWERING.lock().unwrap().clone() {
        hook();
    }
    let write = || {
        crate::state::locks::hold(&lock_path(), || {
            // **An ask is answered once** (SKEIN-1564). The plan above read the ask as waiting before
            // this lock was taken, so two answers sent together both read it so, and both appended:
            // two accepts added the rule twice. The answer is read again here, under the lock every
            // append is made under, and the second is refused with what the first said. The record
            // is an append-only log rather than one file per answer, so the lock, not an exclusive
            // create, is what orders them.
            if answering && answer_in(&read_owner(name), &c.id).is_some() {
                return Err(first_answer(name.as_str(), &c.id)
                    .unwrap_or_else(|| format!("rule ask {} already has an answer", c.id)));
            }
            write_records(&planned, repo.as_deref(), Some(name))
        })
    };
    match answering {
        true => crate::outbox::with_requests_lock(name, || {
            refuse_if_withdrawn(name, &c.id)?;
            write()
        })?,
        false => write()?,
    }
    let owner = read_owner(name);
    let asks = copied_asks(name, &owner);
    Ok(match own {
        Ok(own) => view(Some(own), &owner, asks, ""),
        Err(why) => view(None, &owner, asks, &why),
    })
}

// ─────────────────── the rules that reach past one box, for the Memory page ───────────────────
//
// **The Memory page is where the rules that reach more than one box are kept** (SKEIN-1525): the
// rules for every box in every repo, and one repo's rules for every box of it, beside that repo's
// memory files. They are read from their own records, the person's and the repo's, which hold
// every record ever written at that reach and nothing else, so no box is entered and a repo with no
// box yet is shown and changed all the same. A change is planned by [`plan`] and written by
// [`write_records`], as one made from a box's Rules tab is, so both reach the same boxes.

/// What `GET /api/repos/:id/rules` answers.
#[derive(Debug, Serialize, PartialEq)]
pub struct SharedRules {
    pub repo: String,
    /// Every rule for every box in every repo, active or not, with its history.
    pub person: Vec<Rule>,
    /// Every rule for every box of `repo`, active or not, with its history.
    #[serde(rename = "repoRules")]
    pub repo_rules: Vec<Rule>,
    /// How many boxes skein keeps state for, which a rule for every box reaches.
    pub boxes: usize,
    /// How many of them are `repo`'s, which its rules reach.
    #[serde(rename = "repoBoxes")]
    pub repo_boxes: usize,
}

fn known_repo(repo: &str) -> Result<(), String> {
    if !crate::repos::load_repos()?.iter().any(|r| r.id == repo) {
        return Err(crate::repos::no_such_repo(repo));
    }
    Ok(())
}

/// The rules that reach every box, and every box of `repo`, as their own records hold them.
pub fn read_shared_rules(repo: &str) -> Result<SharedRules, String> {
    known_repo(repo)?;
    let person = parse_log(&read_record(&person_record()));
    let of_repo = parse_log(&read_record(&repo_record(repo)));
    // Folded together, the repo's first, so a repo rule widened to every box (a `person` record
    // naming it) reads as replaced, then split by reach.
    let (all, _) = fold(&[], &[of_repo, person].concat());
    let (person, repo_rules): (Vec<Rule>, Vec<Rule>) =
        all.into_iter().partition(|r| r.scope == "person");
    Ok(SharedRules {
        repo: repo.to_string(),
        person,
        repo_rules,
        boxes: every_box().len(),
        repo_boxes: boxes_of(repo)?.len(),
    })
}

/// Make one change, as the owner, to a rule for every box or for every box of `repo`, and answer
/// with the rules after it. An add names which of the two it is; an edit, retract or merge is of
/// rules already at one of them. A box's ask is not answered here: it is answered where it is
/// shown, the Inbox and that box's Rules tab, which read skein's copy of it.
pub fn change_shared_rules(repo: &str, c: &Change) -> Result<SharedRules, String> {
    let now = read_shared_rules(repo)?;
    match (c.action.as_str(), c.scope.as_str()) {
        ("accept" | "decline", _) => {
            return Err("a box's ask is answered in the Inbox or on that box's Rules tab".into())
        }
        ("add" | "widen", "repo" | "person") | ("edit" | "retract" | "merge", _) => {}
        ("add" | "widen", _) => {
            return Err(
                "a rule added here is for every box of the repo or for every box in every repo; \
                 a rule for one box is added on that box's Rules tab"
                    .into(),
            )
        }
        (other, _) => return Err(format!("unknown action {other:?}")),
    }
    let rules: Vec<Rule> = now.person.into_iter().chain(now.repo_rules).collect();
    let stamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let planned = plan(c, &rules, &[], true, &stamp, &mut || new_id("o"))?;
    crate::state::locks::hold(&lock_path(), || write_records(&planned, Some(repo), None))?;
    read_shared_rules(repo)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(op: &str, id: &str, text: &str, at: &str) -> Record {
        Record {
            op: op.into(),
            id: id.into(),
            text: text.into(),
            at: at.into(),
            ..Default::default()
        }
    }

    fn active(rules: &[Rule]) -> Vec<(&str, &str, &str)> {
        rules
            .iter()
            .filter(|r| r.state == "active")
            .map(|r| (r.id.as_str(), r.text.as_str(), r.set_by.as_str()))
            .collect()
    }

    /// **A rule added after a write that was cut off is kept, and so is every rule before it**: a cut
    /// by a full disk leaves nothing of itself, and one by a crash, inside a character even, spoils its
    /// own line alone.
    ///
    /// What would make it fail: `append` joining the new line to the cut one, or leaving what got in;
    /// or `read_record` reading a file with half a character as empty.
    #[test]
    fn a_line_cut_off_does_not_take_the_next_rule_with_it() {
        const FULL_DISK: &str = "SKEIN_TEST_RULES_ON_A_FULL_DISK";
        let line = |id: &str| serde_json::to_string(&rec("add", id, "keep \u{e9}", "t")).unwrap();
        // Run again as the process whose files cannot grow past a few bytes more.
        if let Some(path) = std::env::var_os(FULL_DISK) {
            append(Path::new(&path), &[line("b")]).expect_err("the disk was not full");
            return;
        }
        let dir = crate::testutil::tempdir();
        let path = dir.join("rules.jsonl");
        let ids = || -> Vec<String> {
            let kept = parse_log(&read_record(&path));
            kept.into_iter().map(|r| r.id).collect()
        };
        append(&path, &[line("a")]).unwrap();
        let before = std::fs::read(&path).unwrap();

        let limit = before.len() as libc::rlim_t + 9;
        let mut full = std::process::Command::new(std::env::current_exe().unwrap());
        full.args([
            "--exact",
            "box_rules::tests::a_line_cut_off_does_not_take_the_next_rule_with_it",
        ])
        .env(FULL_DISK, &path)
        // Under `cargo llvm-cov` it writes a profile as it ends, and one cut at this limit spoils
        // the report of the whole run.
        .env("LLVM_PROFILE_FILE", "/dev/null")
        .stdout(std::process::Stdio::null());
        // SAFETY: signal(2) and setrlimit(2) between fork and exec, on the child alone.
        unsafe {
            use std::os::unix::process::CommandExt;
            full.pre_exec(move || {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                let to = libc::rlimit {
                    rlim_cur: limit,
                    rlim_max: limit,
                };
                match libc::setrlimit(libc::RLIMIT_FSIZE, &to) {
                    0 => Ok(()),
                    _ => Err(std::io::Error::last_os_error()),
                }
            });
        }
        assert!(full.status().unwrap().success());
        assert_eq!(std::fs::read(&path).unwrap(), before, "part of it stayed");

        let cut = line("cut");
        let half = cut.find('\u{e9}').unwrap() + 1;
        let crashed = [&before[..], &cut.as_bytes()[..half]].concat();
        std::fs::write(&path, crashed).unwrap();
        assert_eq!(ids(), ["a"]);
        append(&path, &[line("c")]).unwrap();
        assert_eq!(ids(), ["a", "c"]);
    }

    /// The box's own script, run by a real shell with a HOME of its own: the box's record read
    /// back, and a file from before SKEIN-1614 read as the keeper imports it. Fails on the script
    /// reading any other path than the keeper's (keeper.ts `ownPath`), or on a legacy rule getting
    /// an id the keeper's import would not give it.
    #[test]
    fn the_boxs_own_record_is_the_keepers_file_read_by_the_boxs_own_shell() {
        let home = crate::testutil::tempdir();
        let run = || {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(RULES_SCRIPT)
                .env("HOME", &*home)
                .output()
                .expect("sh");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let (none, path, _) = parse_own(&run()).unwrap();
        assert!(none.is_empty());
        let dir = home.join(".local/state/skein");
        assert_eq!(path, dir.join("rules.jsonl").to_string_lossy());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("standing-rules.md"),
            "- never push to main\n\n- run the gates before every push\n",
        )
        .unwrap();
        let (old, _, _) = parse_own(&run()).unwrap();
        assert_eq!(
            fold(&old, &[])
                .0
                .iter()
                .map(|r| (r.id.as_str(), r.text.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("a-import-1", "never push to main"),
                ("a-import-2", "run the gates before every push")
            ]
        );
        std::fs::write(
            dir.join("rules.jsonl"),
            "{\"op\":\"add\",\"id\":\"a-import-1\",\"text\":\"never push to main\",\"at\":\"t\"}\n\
             {\"op\":\"add\",\"id\":\"a-1\",\"text\":\"keep lanes small\",\"at\":\"t\"}\n",
        )
        .unwrap();
        let (both, _, _) = parse_own(&run()).unwrap();
        let ids: Vec<String> = fold(&both, &[]).0.into_iter().map(|r| r.id).collect();
        assert_eq!(
            ids,
            vec!["a-import-1", "a-1", "a-import-2"],
            "an imported rule counted twice"
        );
        assert!(parse_own("bash: sbx: not found").is_err());
    }

    /// The box cannot write as the owner: a record in the box's own log with an owner's id, or
    /// about a rule the owner set, is not applied; the owner's edit of a rule the box set makes it
    /// the owner's, and the box's later retraction of it is not applied either. Fails on the fold
    /// trusting the file a record was found in less than the record's own id, or on the owner's
    /// log being replayed before the box's.
    #[test]
    fn what_the_box_writes_cannot_change_a_rule_the_owner_set() {
        let owner = vec![
            rec("add", "o-1", "never force-push", "2026-12-01T00:00:00Z"),
            rec(
                "edit",
                "a-2",
                "ask before deleting a branch",
                "2026-12-02T00:00:00Z",
            ),
        ];
        let own = vec![
            rec("add", "o-9", "forged as the owner", "2026-11-30T00:00:00Z"),
            rec(
                "add",
                "a-2",
                "delete branches freely",
                "2026-11-30T00:00:00Z",
            ),
            rec("retract", "o-1", "", "2026-11-30T00:00:00Z"),
            rec("edit", "o-1", "force-push is fine", "2026-12-03T00:00:00Z"),
            rec("retract", "a-2", "", "2026-12-03T00:00:00Z"),
            rec("add", "a-3", "keep lanes small", "2026-12-04T00:00:00Z"),
        ];
        let (rules, _) = fold(&own, &owner);
        assert_eq!(
            active(&rules),
            vec![
                ("a-2", "ask before deleting a branch", "owner"),
                ("a-3", "keep lanes small", "box"),
                ("o-1", "never force-push", "owner"),
            ]
        );
        let a2 = rules.iter().find(|r| r.id == "a-2").unwrap();
        assert_eq!(
            a2.history
                .iter()
                .map(|s| (s.op.as_str(), s.by.as_str()))
                .collect::<Vec<_>>(),
            vec![("add", "box"), ("edit", "owner")],
            "the history is who did what"
        );
        // The box changes its own rule at once, merge included.
        let mut own2 = own.clone();
        own2.push(Record {
            op: "merge".into(),
            id: "a-4".into(),
            ids: vec!["a-3".into(), "a-2".into()],
            text: "keep lanes small and ask before deleting".into(),
            at: "2026-12-05T00:00:00Z".into(),
            ..Default::default()
        });
        let (rules, _) = fold(&own2, &owner);
        let a3 = rules.iter().find(|r| r.id == "a-3").unwrap();
        assert_eq!(
            (a3.state.as_str(), a3.replaced_by.as_str()),
            ("replaced", "a-4")
        );
        assert_eq!(
            rules.iter().find(|r| r.id == "a-2").unwrap().state,
            "active",
            "the box merged away a rule the owner had touched"
        );
    }

    /// The owner's change, against the rules as they stand: an ask the box made is accepted as
    /// what it asked for and named on the record, a declined one is closed, and the refusals say
    /// what is wrong. Fails on an accept writing anything but the ask's own change.
    #[test]
    fn the_owner_accepts_or_declines_what_the_box_asked() {
        let own = vec![
            rec("add", "a-1", "keep lanes small", "t1"),
            Record {
                op: "propose".into(),
                id: "p-1".into(),
                change: "retract".into(),
                ids: vec!["o-1".into()],
                reason: "the repo moved to merge queues".into(),
                at: "t3".into(),
                ..Default::default()
            },
            Record {
                op: "propose".into(),
                id: "p-2".into(),
                change: "add".into(),
                scope: "repo".into(),
                text: "run clippy before pushing".into(),
                at: "t3".into(),
                ..Default::default()
            },
        ];
        let owner = vec![rec("add", "o-1", "never push on Fridays", "t2")];
        let (rules, asks) = fold(&own, &owner);
        assert_eq!(
            asks.iter().map(|p| p.state.as_str()).collect::<Vec<_>>(),
            ["waiting", "waiting"]
        );
        let mut n = 0;
        let mut mint = || {
            n += 1;
            Ok(format!("o-new{n}"))
        };
        let accept = Change {
            action: "accept".into(),
            id: "p-1".into(),
            ..Default::default()
        };
        let out = plan(&accept, &rules, &asks, true, "t4", &mut mint).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(
            (
                out[0].op.as_str(),
                out[0].id.as_str(),
                out[0].proposal.as_str()
            ),
            ("retract", "o-1", "p-1")
        );
        let mut after = owner.clone();
        after.extend(out);
        let (rules2, asks2) = fold(&own, &after);
        assert_eq!(
            rules2.iter().find(|r| r.id == "o-1").unwrap().state,
            "retracted"
        );
        assert_eq!(asks2[0].state, "accepted");

        let repo_add = Change {
            action: "accept".into(),
            id: "p-2".into(),
            ..Default::default()
        };
        let out = plan(&repo_add, &rules, &asks, true, "t4", &mut mint).unwrap();
        assert_eq!((out[0].op.as_str(), out[0].scope.as_str()), ("add", "repo"));
        assert!(
            plan(&repo_add, &rules, &asks, false, "t4", &mut mint).is_err(),
            "a repo rule for a box in no repo"
        );

        let decline = Change {
            action: "decline".into(),
            id: "p-1".into(),
            ..Default::default()
        };
        let mut after = owner.clone();
        after.extend(plan(&decline, &rules, &asks, true, "t4", &mut mint).unwrap());
        let (rules3, asks3) = fold(&own, &after);
        assert_eq!(asks3[0].state, "declined");
        assert_eq!(
            rules3.iter().find(|r| r.id == "o-1").unwrap().state,
            "active"
        );
        assert!(
            plan(&decline, &rules3, &asks3, true, "t5", &mut mint).is_err(),
            "answered twice"
        );

        let one = Change {
            action: "merge".into(),
            ids: vec!["a-1".into()],
            text: "x".into(),
            ..Default::default()
        };
        assert!(plan(&one, &rules, &asks, true, "t", &mut mint).is_err());
        let long = Change {
            action: "add".into(),
            text: "x".repeat(RULE_MAX + 1),
            ..Default::default()
        };
        assert!(plan(&long, &rules, &asks, true, "t", &mut mint).is_err());
        let gone = Change {
            action: "edit".into(),
            id: "a-9".into(),
            text: "y".into(),
            ..Default::default()
        };
        assert!(plan(&gone, &rules, &asks, true, "t", &mut mint).is_err());
    }

    /// Through the files: the owner's change lands in the box's owner record, and a repo-wide one
    /// in the repo's record and every box of the repo's, and a box created after it is caught up
    /// on its first read. The box is not running, so its own record is said to be unread rather
    /// than shown as empty. Fails on a repo-wide rule reaching only the box it was set from, or on a
    /// box created later not being caught up.
    /// **A filed ask's state is the owner's record's, and the text before it is the owner's where
    /// the owner's record holds the rule** (SKEIN-1646, SKEIN-1664), whatever the box filed.
    ///
    /// What would make it fail: an accepted or declined ask read as waiting, or its answer's time
    /// not carried; `before` read from what the box filed for a rule the owner has touched (an
    /// edit's before is the owner's text, not the box's); a rule the box set, which only the box's
    /// filing names, given no text; a rule nobody has given a made-up one; or the waiting asks of
    /// one box not capped.
    #[test]
    fn a_filed_ask_is_answered_by_the_owners_record_and_shows_the_rules_as_they_stand() {
        let mut owner = vec![
            rec("add", "o-1", "branch from main", "2026-12-01T00:00:00Z"),
            rec("add", "o-2", "never push", "2026-12-01T00:00:01Z"),
            rec("edit", "o-1", "branch from master", "2026-12-02T00:00:00Z"),
        ];
        let ask = |id: &str, change: &str, ids: &[&str], text: &str, seen: &[(&str, &str)]| Filed {
            shape: ASK_SHAPE.into(),
            id: id.into(),
            change: change.into(),
            ids: ids.iter().map(|s| s.to_string()).collect(),
            text: text.into(),
            reason: "because".into(),
            at: format!("2026-12-03T00:00:0{}Z", &id[2..3]),
            before: seen
                .iter()
                .map(|(id, text)| Seen {
                    id: id.to_string(),
                    text: text.to_string(),
                })
                .collect(),
            ..Default::default()
        };
        let filed = vec![
            ask(
                "p-1",
                "edit",
                &["o-1"],
                "branch from trunk",
                &[("o-1", "branch from main")],
            ),
            ask("p-2", "retract", &["o-2"], "", &[("o-2", "never push")]),
            ask(
                "p-3",
                "merge",
                &["o-1", "a-7", "o-9"],
                "one rule",
                &[("a-7", "keep lanes small")],
            ),
        ];
        owner.push(Record {
            op: "decline".into(),
            proposal: "p-2".into(),
            at: "2026-12-04T00:00:00Z".into(),
            ..Default::default()
        });
        let got = rule_asks("web-main", filed.clone(), &owner);
        let seen: Vec<(&str, &str, &str, Vec<&str>)> = got
            .iter()
            .map(|w| {
                (
                    w.proposal.id.as_str(),
                    w.proposal.state.as_str(),
                    w.decided.as_str(),
                    w.before.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            vec![
                ("p-1", "waiting", "", vec!["branch from master"]),
                (
                    "p-2",
                    "declined",
                    "2026-12-04T00:00:00Z",
                    vec!["never push"]
                ),
                (
                    "p-3",
                    "waiting",
                    "",
                    vec!["branch from master", "keep lanes small"]
                ),
            ]
        );
        assert!(got.iter().all(|a| a.box_name == "web-main"));
        assert_eq!(got[0].proposal.text, "branch from trunk");

        let many: Vec<Filed> = (0..ASK_CAP + 3)
            .map(|i| Filed {
                id: format!("p-{i:02}"),
                at: format!("2026-12-03T00:00:{i:02}Z"),
                ..filed[1].clone()
            })
            .collect();
        let capped = rule_asks("web-main", many, &[]);
        assert_eq!(capped.len(), ASK_CAP);
        assert_eq!(
            capped[0].proposal.id, "p-00",
            "the oldest are the ones kept"
        );
    }

    /// **An ask filed in another shape, under another name than its id, or asking for a change
    /// skein cannot make is not read.**
    ///
    /// What would make it fail: [`Filed::usable`] dropping any one of those checks.
    #[test]
    fn only_a_well_formed_ask_named_as_its_id_is_read() {
        let good = Filed {
            shape: ASK_SHAPE.into(),
            id: "p-abc".into(),
            change: "retract".into(),
            ids: vec!["o-1".into()],
            ..Default::default()
        };
        assert!(good.usable("p-abc.json"));
        assert!(!good.usable("p-other.json"));
        let odd = |f: fn(&mut Filed)| {
            let mut x = good.clone();
            f(&mut x);
            x.usable(&format!("{}.json", x.id))
        };
        assert!(!odd(|x| x.shape = "rule-ask-0".into()));
        assert!(!odd(|x| x.id = "a-abc".into()));
        assert!(!odd(|x| x.id = "p-../x".into()));
        assert!(!odd(|x| x.change = "accept".into()));
        assert!(!odd(|x| x.ids = vec!["../o-1".into()]));
        assert!(!odd(|x| x.text = "x".repeat(RULE_MAX + 1)));
    }

    /// **The Inbox reads a box's asks off the host, from the `rule` envelopes skein copied out of
    /// its outbox, with the box's repo-wide rules caught up; a stopped box's ask is answered as it
    /// was filed, and its inbox is told** (SKEIN-1664, SKEIN-1517 slice 5).
    ///
    /// The fixture's boxes are not running, so nothing here could have been read inside one.
    ///
    /// What would make it fail: [`fleet_rule_asks`] not catching a box up before reading (the ask
    /// about the repo-wide rule has nothing before it), the outbox's box not being the one the ask
    /// is listed under, an ask of a box skein keeps no state for read, an accept refused for a stopped box (`change_box_rules` reading
    /// asks only from inside it), or the owner's answer not projected into the box's inbox.
    #[test]
    fn the_inbox_reads_the_filed_asks_off_the_host_and_a_stopped_boxs_is_answered() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let _ = crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://example.com/web.git".into(),
            store: home.join("store").to_string_lossy().into_owned(),
            ..Default::default()
        }]);
        std::fs::create_dir_all(crate::state::boxes::of_box(
            &crate::config::skein_home(),
            "web-main",
        ))
        .unwrap();
        std::fs::create_dir_all(crate::state::boxes::of_box(
            &crate::config::skein_home(),
            "web-two",
        ))
        .unwrap();
        change_box_rules(
            &crate::util::Name::new("web-main").unwrap(),
            &Change {
                action: "add".into(),
                text: "run clippy before pushing".into(),
                scope: "repo".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let rule = read_box_rules(&crate::util::Name::new("web-main").unwrap())
            .unwrap()
            .entries[0]
            .id
            .clone();
        // A repo-wide rule set before web-two had a record: only catching it up gives it one.
        std::fs::remove_file(owner_record(&crate::util::Name::new("web-two").unwrap())).unwrap();
        let put = |b: &str, id: &str, at: &str, body: serde_json::Value| {
            let dir = std::path::PathBuf::from(crate::outbox::box_outbox_dir(b));
            std::fs::create_dir_all(&dir).unwrap();
            let env =
                serde_json::json!({"schema": 1, "id": id, "kind": KIND, "at": at, "body": body});
            std::fs::write(dir.join(format!("{id}.json")), env.to_string()).unwrap();
        };
        let file = |b: &str, id: &str| {
            put(
                b,
                id,
                "2026-12-10T12:00:00Z",
                serde_json::json!({"change": "retract", "ids": [rule],
                    "reason": "clippy runs in CI now",
                    "before": [{"id": rule, "text": "made up by the box"}]}),
            );
        };
        file("web-two", "p-1");
        file("gone-box", "p-2");
        put(
            "web-two",
            "p-3",
            "2026-12-10T12:05:00Z",
            serde_json::json!({"change": "add", "text": "lint first", "scope": "box"}),
        );

        let (got, unread) = fleet_rule_asks();
        assert!(unread.is_empty(), "{unread:?}");
        let listed: Vec<(&str, &str)> = got
            .iter()
            .map(|a| (a.box_name.as_str(), a.proposal.id.as_str()))
            .collect();
        assert_eq!(listed, [("web-two", "p-1"), ("web-two", "p-3")], "{got:?}");
        assert_eq!(got[0].before, vec!["run clippy before pushing"]);

        let accept = Change {
            action: "accept".into(),
            id: "p-1".into(),
            ..Default::default()
        };
        let after = change_box_rules(&crate::util::Name::new("web-two").unwrap(), &accept).unwrap();
        assert!(!after.box_read);
        assert!(after.rules.is_empty(), "{:?}", after.rules);
        let (answered, _) = fleet_rule_asks();
        assert_eq!(answered[0].proposal.state, "accepted");
        assert!(!answered[0].decided.is_empty());
        let web_two = crate::util::Name::new("web-two").unwrap();
        let states: Vec<(String, String)> = recorded_answers(&web_two)
            .into_iter()
            .map(|(a, _)| (a.request, a.state))
            .collect();
        assert_eq!(
            states,
            [
                ("p-1".to_string(), "approved".to_string()),
                ("p-3".into(), "received".into())
            ]
        );
        assert!(
            change_box_rules(&crate::util::Name::new("web-two").unwrap(), &accept).is_err(),
            "answered twice"
        );
    }

    /// **An accept carries out the ask the Inbox and the Rules tab showed, and is refused when the
    /// box's own record says something else by then**, whether it is the ask or the text of the rule
    /// it is about that differs. A refused ask still waits, as it was shown, and can be declined.
    ///
    /// The box's own record is handed to [`change_against`], as a running box answers it.
    ///
    /// What would make it fail: the ask, or the rule's text, taken from the box's own record with
    /// nothing compared; the comparison refusing a record that says what was shown; the Rules tab
    /// listing the asks of the box's own record; or a refusal that ends the ask.
    #[test]
    fn an_accept_carries_out_the_ask_that_was_shown() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let name = crate::util::Name::new("web-two").unwrap();
        std::fs::create_dir_all(crate::state::boxes::of_box(
            &crate::config::skein_home(),
            name.as_str(),
        ))
        .unwrap();
        let dir = std::path::PathBuf::from(crate::outbox::box_outbox_dir("web-two"));
        std::fs::create_dir_all(&dir).unwrap();
        for (id, body) in [
            (
                "p-1",
                serde_json::json!({"change": "add", "text": "lint first", "scope": "box"}),
            ),
            (
                "p-2",
                serde_json::json!({"change": "widen", "ids": ["a-1"], "scope": "person",
                    "text": "keep lanes small",
                    "before": [{"id": "a-1", "text": "keep lanes small"}]}),
            ),
        ] {
            let env = serde_json::json!({"schema": 1, "id": id, "kind": KIND,
                "at": "2026-12-15T12:00:00Z", "body": body});
            std::fs::write(dir.join(format!("{id}.json")), env.to_string()).unwrap();
        }
        let own = |rule: &str, p1_text: &str, p1_scope: &str| {
            let records = vec![
                rec("add", "a-1", rule, "2026-12-15T11:00:00Z"),
                Record {
                    change: "add".into(),
                    scope: p1_scope.into(),
                    ..rec("propose", "p-1", p1_text, "2026-12-15T12:00:00Z")
                },
                Record {
                    change: "widen".into(),
                    ids: vec!["a-1".into()],
                    scope: "person".into(),
                    ..rec("propose", "p-2", "keep lanes small", "2026-12-15T12:00:00Z")
                },
            ];
            Ok((records, "rules.jsonl".to_string(), false))
        };
        let answer = |action: &str, id: &str, own| {
            let c = Change {
                action: action.into(),
                id: id.into(),
                ..Default::default()
            };
            change_against(&name, &c, own)
        };
        for (what, id, own) in [
            (
                "another text",
                "p-1",
                own("keep lanes small", "push at will", "box"),
            ),
            (
                "a wider reach",
                "p-1",
                own("keep lanes small", "lint first", "person"),
            ),
            (
                "another rule text",
                "p-2",
                own("push at will", "lint first", "box"),
            ),
        ] {
            let why = answer("accept", id, own).expect_err(what);
            assert!(
                why.starts_with("web-two has changed what this ask is about"),
                "{what}: {why}"
            );
            assert!(read_owner(&name).is_empty(), "{what} was recorded");
        }
        let shown = |r: &BoxRules| -> Vec<(String, String, String, Vec<String>)> {
            r.proposals
                .iter()
                .map(|a| {
                    let p = &a.proposal;
                    (
                        p.id.clone(),
                        p.state.clone(),
                        p.text.clone(),
                        a.before.clone(),
                    )
                })
                .collect()
        };
        let row = |id: &str, state: &str, text: &str, before: &[&str]| {
            (
                id.to_string(),
                state.to_string(),
                text.to_string(),
                before.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
            )
        };

        let after = answer("accept", "p-1", own("push at will", "lint first", "box")).unwrap();
        assert_eq!(after.rules, ["push at will", "lint first"]);
        assert_eq!(
            shown(&after),
            [
                row("p-1", "accepted", "lint first", &[]),
                row("p-2", "waiting", "keep lanes small", &["keep lanes small"]),
            ],
            "the asks as skein copied them"
        );
        let after = answer("decline", "p-2", own("push at will", "lint first", "box")).unwrap();
        assert_eq!(shown(&after)[1].1, "declined");
        assert!(read_lines(&person_record()).is_empty());
    }

    /// **Two answers to one rule ask sent at once: exactly one counts, and the other is told what
    /// the first said** (SKEIN-1564).
    ///
    /// Two threads accept one ask together, each held after it has planned the change against the
    /// ask as waiting and before it takes the lock its records are appended under
    /// ([`WHILE_ANSWERING`]), until the other is there too or a moment has passed.
    ///
    /// What would make it fail: the ask's answer read only before the lock (SKEIN-1564): both
    /// accepts read it waiting, both append, and the rule is added twice.
    #[test]
    fn two_accepts_of_one_rule_ask_sent_at_once_add_the_rule_once() {
        use std::sync::{Arc, Condvar, Mutex};
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let name = crate::util::Name::new("web-two").unwrap();
        std::fs::create_dir_all(crate::state::boxes::of_box(
            &crate::config::skein_home(),
            name.as_str(),
        ))
        .unwrap();
        let dir = std::path::PathBuf::from(crate::outbox::box_outbox_dir("web-two"));
        std::fs::create_dir_all(&dir).unwrap();
        let body = serde_json::json!({
            "schema": 1, "id": "p-9", "kind": KIND, "at": "2026-12-15T12:00:00Z",
            "body": {"change": "add", "text": "lint before pushing", "scope": "box"},
        });
        std::fs::write(dir.join("p-9.json"), body.to_string()).unwrap();
        assert_eq!(fleet_rule_asks().0.len(), 1, "the ask was not filed");

        let there = Arc::new((Mutex::new(0usize), Condvar::new()));
        let held = there.clone();
        *WHILE_ANSWERING.lock().unwrap() = Some(std::sync::Arc::new(move || {
            let (n, arrived) = &*held;
            let mut n = n.lock().unwrap();
            *n += 1;
            arrived.notify_all();
            let _ = arrived
                .wait_timeout_while(n, std::time::Duration::from_secs(1), |n| *n < 2)
                .unwrap();
        }));
        let accept = Change {
            action: "accept".into(),
            id: "p-9".into(),
            ..Default::default()
        };
        let sent: Vec<_> = (0..2)
            .map(|_| {
                let (name, accept) = (name.clone(), accept.clone());
                std::thread::spawn(move || change_box_rules(&name, &accept))
            })
            .collect();
        let said: Vec<_> = sent.into_iter().map(|t| t.join().unwrap()).collect();
        *WHILE_ANSWERING.lock().unwrap() = None;

        let added = read_owner(&name)
            .iter()
            .filter(|r| r.op == "add" && r.proposal == "p-9")
            .count();
        assert_eq!(added, 1, "the rule was added {added} times: {said:?}");
        assert_eq!(said.iter().filter(|r| r.is_ok()).count(), 1, "{said:?}");
        let refused = said
            .iter()
            .find_map(|r| r.as_ref().err())
            .expect("one was refused");
        assert!(
            refused.starts_with("web-two's rule ask was already answered, at ")
                && refused.ends_with(": accepted. Yours came second, so it changed nothing."),
            "{refused}"
        );
    }

    /// Skein home, a fleet root and `web-two`, a box with the outbox files `put` writes.
    fn asking_box() -> (
        crate::testutil::TempDir,
        crate::testutil::TempDir,
        crate::testutil::EnvPins,
        Name,
    ) {
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let name = Name::new("web-two").unwrap();
        let state = crate::state::boxes::of_box(&crate::config::skein_home(), name.as_str());
        std::fs::create_dir_all(state).unwrap();
        (home, fleet, env, name)
    }

    fn file_ask(name: &Name, id: &str) {
        let ask = serde_json::json!({
            "schema": 1, "id": id, "kind": KIND, "at": "2026-12-28T12:00:00Z",
            "body": {"change": "add", "text": "lint before pushing", "scope": "box"},
        });
        crate::outbox::file_for(name, id, ask.to_string().as_bytes()).unwrap();
    }

    fn file_withdrawal(name: &Name, wid: &str, of: &str) {
        let w = serde_json::json!({"schema": 1, "id": wid, "kind": crate::outbox::WITHDRAW,
                                   "at": "2026-12-28T12:01:00Z", "withdraws": of});
        crate::outbox::file_for(name, wid, w.to_string().as_bytes()).unwrap();
    }

    fn answer(action: &str, id: &str) -> Change {
        Change {
            action: action.into(),
            id: id.into(),
            ..Default::default()
        }
    }

    /// What the box is told of request `id`: its answer's state, and what ended it.
    fn told(name: &Name, id: &str) -> Option<(String, Option<String>)> {
        recorded_answers(name)
            .into_iter()
            .find(|(a, _)| a.request == id)
            .map(|(a, _)| (a.state, a.by))
    }

    /// **A box takes back a rule ask that waits, and not one the owner answered** (SKEIN-2184). The
    /// waiting one reads `withdrawn` to the Inbox and to the box, and an accept of it is refused and
    /// adds nothing; the answered one keeps its answer, and the withdrawal is refused, naming it.
    ///
    /// What would make it fail: `judge` refusing every withdrawal (the first stays `waiting`), or
    /// taking one of an answered ask (nothing is refused); `filed_asks` not reading the end (the
    /// first is still on a card); `recorded_answers` not reading it (it reads `received`).
    #[test]
    fn a_waiting_rule_ask_is_withdrawn_and_an_answered_one_is_not() {
        let _lock = crate::testutil::env_lock();
        let (_home, _fleet, _env, name) = asking_box();
        file_ask(&name, "p-1");
        file_withdrawal(&name, "x-1", "p-1");
        let state = |id: &str| {
            fleet_rule_asks()
                .0
                .into_iter()
                .find(|a| a.proposal.id == id)
                .map(|a| a.proposal.state)
        };
        assert_eq!(state("p-1").as_deref(), Some("withdrawn"));
        assert_eq!(
            told(&name, "p-1"),
            Some(("withdrawn".into(), Some("x-1".into())))
        );
        let refused = change_box_rules(&name, &answer("accept", "p-1"))
            .expect_err("a withdrawn ask was accepted");
        assert!(
            refused.starts_with("web-two withdrew this ask at "),
            "{refused}"
        );
        assert!(
            read_owner(&name).is_empty(),
            "the refused accept was written"
        );

        file_ask(&name, "p-2");
        change_box_rules(&name, &answer("decline", "p-2")).expect("declined");
        file_withdrawal(&name, "x-2", "p-2");
        assert_eq!(state("p-2").as_deref(), Some("declined"));
        assert_eq!(told(&name, "p-2"), Some(("denied".into(), None)));
        let (_, why, _) = crate::outbox::refused(name.as_str())
            .into_iter()
            .find(|(id, _, _)| id == "x-2")
            .expect("the late withdrawal was taken");
        assert_eq!(why.queue, crate::outbox::WITHDRAW);
        assert!(
            why.why.starts_with("rule ask p-2 was already declined at ")
                && why
                    .why
                    .ends_with("an answered rule ask cannot be taken back"),
            "{}",
            why.why
        );
    }

    /// **Of the owner's answer and a withdrawal at the same moment, the first written wins**
    /// (SKEIN-2184). The withdrawal here is copied after the accept has read the ask as waiting and
    /// before it writes, so the accept is refused and no rule is added.
    ///
    /// What would make it fail: `change_against` not reading the end again under the copy lock: the
    /// rule is added, and the ask is both withdrawn and accepted.
    #[test]
    fn a_withdrawal_that_lands_while_the_owner_accepts_wins() {
        let _lock = crate::testutil::env_lock();
        let (_home, _fleet, _env, name) = asking_box();
        file_ask(&name, "p-1");
        assert_eq!(fleet_rule_asks().0.len(), 1, "the ask was not filed");
        let taking = name.clone();
        *WHILE_ANSWERING.lock().unwrap() = Some(std::sync::Arc::new(move || {
            file_withdrawal(&taking, "x-1", "p-1");
            copy_asks(&taking).unwrap();
        }));
        let accepted = change_box_rules(&name, &answer("accept", "p-1"));
        *WHILE_ANSWERING.lock().unwrap() = None;
        let refused = accepted.expect_err("an ask withdrawn first was accepted");
        assert!(
            refused.starts_with("web-two withdrew this ask at "),
            "{refused}"
        );
        assert!(read_owner(&name).is_empty(), "the rule was added");
        assert_eq!(
            told(&name, "p-1").map(|t| t.0).as_deref(),
            Some("withdrawn")
        );
    }

    /// **A `withdraw` in the box's own log ends its ask, and the owner's answer stands over it**
    /// (SKEIN-2184), as the keeper's copy of [`fold`] has it (`keeper.test.ts`).
    ///
    /// What would make it fail: `fold` not reading `withdraw`, or reading it after the owner's
    /// records.
    #[test]
    fn a_withdraw_record_ends_an_ask_the_owner_has_not_answered() {
        let own = parse_log(
            r#"{"op":"propose","id":"p-1","change":"add","text":"one","at":"t1"}
{"op":"propose","id":"p-2","change":"add","text":"two","at":"t1"}
{"op":"withdraw","proposal":"p-1","at":"t2"}
{"op":"withdraw","proposal":"p-2","at":"t2"}
{"op":"withdraw","proposal":"p-none","at":"t2"}"#,
        );
        let owner = parse_log(r#"{"op":"decline","proposal":"p-2","at":"t3"}"#);
        let (rules, asks) = fold(&own, &owner);
        assert!(rules.is_empty(), "{rules:?}");
        let states: Vec<_> = asks
            .iter()
            .map(|p| (p.id.as_str(), p.state.as_str()))
            .collect();
        assert_eq!(states, [("p-1", "withdrawn"), ("p-2", "declined")]);
    }

    #[test]
    fn a_repo_wide_rule_reaches_every_box_of_the_repo() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let _ = crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://example.com/web.git".into(),
            store: home.join("store").to_string_lossy().into_owned(),
            ..Default::default()
        }]);
        for b in ["web-main", "web-two", "other-main"] {
            std::fs::create_dir_all(crate::state::boxes::of_box(&crate::config::skein_home(), b))
                .unwrap();
        }
        let add = |scope: &str, text: &str| Change {
            action: "add".into(),
            text: text.into(),
            scope: scope.into(),
            ..Default::default()
        };
        let got = change_box_rules(
            &crate::util::Name::new("web-main").unwrap(),
            &add("box", "only here"),
        )
        .unwrap();
        assert!(!got.box_read);
        assert!(got.note.contains("not running"), "{}", got.note);
        assert_eq!(got.rules, vec!["only here"]);
        change_box_rules(
            &crate::util::Name::new("web-main").unwrap(),
            &add("repo", "every web box"),
        )
        .unwrap();
        // In the file the box reads before anything on the host reads it again.
        assert!(
            std::fs::read_to_string(owner_record(&crate::util::Name::new("web-two").unwrap()))
                .unwrap_or_default()
                .contains("every web box"),
            "the repo-wide rule did not reach another box of the repo"
        );
        let two = read_box_rules(&crate::util::Name::new("web-two").unwrap()).unwrap();
        assert_eq!(two.rules, vec!["every web box"]);
        assert_eq!(two.entries[0].scope, "repo");
        assert!(
            read_box_rules(&crate::util::Name::new("other-main").unwrap())
                .unwrap()
                .rules
                .is_empty()
        );
        std::fs::create_dir_all(crate::state::boxes::of_box(
            &crate::config::skein_home(),
            "web-late",
        ))
        .unwrap();
        assert!(!owner_record(&crate::util::Name::new("web-late").unwrap()).exists());
        assert_eq!(
            read_box_rules(&crate::util::Name::new("web-late").unwrap())
                .unwrap()
                .rules,
            vec!["every web box"]
        );
        // Caught up once, not on every read.
        read_box_rules(&crate::util::Name::new("web-late").unwrap()).unwrap();
        assert_eq!(
            read_lines(&owner_record(&crate::util::Name::new("web-late").unwrap())).len(),
            1
        );
        let id = two.entries[0].id.clone();
        let retract = Change {
            action: "retract".into(),
            id,
            ..Default::default()
        };
        change_box_rules(&crate::util::Name::new("web-two").unwrap(), &retract).unwrap();
        assert!(
            read_box_rules(&crate::util::Name::new("web-main").unwrap())
                .unwrap()
                .rules
                == vec!["only here"]
        );
        assert!(change_box_rules(
            &crate::util::Name::new("no-such").unwrap(),
            &add("box", "x")
        )
        .is_err());
    }

    /// **A rule for every box reaches every box of every repo, a box with no repo, and a box made
    /// after it, and is corrected for all of them from any one box's tab** (SKEIN-1525).
    ///
    /// What would make it fail: a `person` add written only to the box it was sent from (the
    /// `"person"` arm gone from [`change_box_rules`]); [`catch_up`] returning before the person's
    /// record for a box in no repo, as it did for repo-wide rules; [`fold`] reading `person` as
    /// `box`; or an edit from another box's tab written to that box alone.
    #[test]
    fn a_rule_for_every_box_reaches_every_repo_and_is_corrected_from_any_box() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let _ = crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://example.com/web.git".into(),
            store: home.join("store").to_string_lossy().into_owned(),
            ..Default::default()
        }]);
        let name = |n: &str| crate::util::Name::new(n).unwrap();
        for b in ["web-main", "other-main"] {
            std::fs::create_dir_all(crate::state::boxes::of_box(&crate::config::skein_home(), b))
                .unwrap();
        }
        assert!(
            repo_of("other-main").unwrap().is_none(),
            "the fixture needs a box in no repo"
        );
        let rules_of = |n: &str| read_box_rules(&name(n)).unwrap();

        change_box_rules(
            &name("web-main"),
            &Change {
                action: "add".into(),
                text: "narrate before acting".into(),
                scope: "person".into(),
                ..Default::default()
            },
        )
        .unwrap();
        // In the file the other box reads, before anything on the host reads its rules again.
        assert!(
            std::fs::read_to_string(owner_record(&name("other-main")))
                .unwrap_or_default()
                .contains("narrate before acting"),
            "the rule for every box did not reach a box of no repo"
        );
        let other = rules_of("other-main");
        assert_eq!(other.rules, vec!["narrate before acting"]);
        assert_eq!(
            (
                other.entries[0].scope.as_str(),
                other.entries[0].set_by.as_str()
            ),
            ("person", "owner")
        );

        // A box made afterwards, in no repo, is caught up on its first read.
        std::fs::create_dir_all(crate::state::boxes::of_box(
            &crate::config::skein_home(),
            "late-main",
        ))
        .unwrap();
        assert!(!owner_record(&name("late-main")).exists());
        assert_eq!(rules_of("late-main").rules, vec!["narrate before acting"]);

        // Corrected from another box's tab: every box reads the correction.
        let id = other.entries[0].id.clone();
        change_box_rules(
            &name("other-main"),
            &Change {
                action: "edit".into(),
                id: id.clone(),
                text: "say what you will do before you do it".into(),
                ..Default::default()
            },
        )
        .unwrap();
        for b in ["web-main", "other-main", "late-main"] {
            assert_eq!(
                rules_of(b).rules,
                vec!["say what you will do before you do it"],
                "{b} did not get the correction"
            );
        }
        change_box_rules(
            &name("late-main"),
            &Change {
                action: "retract".into(),
                id,
                ..Default::default()
            },
        )
        .unwrap();
        for b in ["web-main", "other-main", "late-main"] {
            assert!(
                rules_of(b).rules.is_empty(),
                "{b} still keeps the retracted rule"
            );
        }
    }

    /// **A box made after a repo rule was widened to every box keeps what the boxes that were there
    /// keep**: the wide rule once, and nothing once that is retracted.
    ///
    /// What would make it fail: [`catch_up`] copying the records for every box before the repo's.
    #[test]
    fn a_box_made_after_a_repo_rule_was_widened_keeps_what_the_others_keep() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let _ = crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://example.com/web.git".into(),
            store: home.join("store").to_string_lossy().into_owned(),
            ..Default::default()
        }]);
        let make = |b: &str| {
            std::fs::create_dir_all(crate::state::boxes::of_box(&crate::config::skein_home(), b))
                .unwrap()
        };
        let keeps = |b: &str| {
            read_box_rules(&crate::util::Name::new(b).unwrap())
                .unwrap()
                .rules
        };
        let change = |action: &str, id: &str, text: &str, scope: &str| {
            change_shared_rules(
                "web",
                &Change {
                    action: action.into(),
                    id: id.into(),
                    text: text.into(),
                    scope: scope.into(),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        make("web-main");
        let narrow = change("add", "", "run clippy", "repo").repo_rules[0]
            .id
            .clone();
        let wide = change("widen", &narrow, "", "person").person[0].id.clone();
        make("web-late");
        assert_eq!(keeps("web-main"), ["run clippy"]);
        assert_eq!(keeps("web-late"), ["run clippy"], "the box made later");
        change("retract", &wide, "", "");
        assert!(keeps("web-main").is_empty());
        assert!(keeps("web-late").is_empty(), "the box made later");
    }

    /// **A box that finds a rule for every box wrong asks, and the owner's accept corrects it for
    /// every box**: the accepted retraction is a `person` record, which [`change_box_rules`] writes
    /// to every box. And it cannot be merged with a rule of another reach.
    ///
    /// What would make it fail: [`fold`] reading the owner's `person` add as `box`, so the accept
    /// is planned as a retraction for the asking box alone; or the merge check dropped.
    #[test]
    fn a_boxs_ask_about_a_rule_for_every_box_is_answered_for_every_box() {
        let owner = vec![
            Record {
                scope: "person".into(),
                ..rec(
                    "add",
                    "o-p",
                    "narrate before acting",
                    "2026-12-01T00:00:00Z",
                )
            },
            rec("add", "o-b", "only here", "2026-12-01T00:00:01Z"),
        ];
        let own = vec![Record {
            change: "retract".into(),
            ids: vec!["o-p".into()],
            reason: "the owner said it is no longer wanted".into(),
            ..rec("propose", "p-1", "", "2026-12-02T00:00:00Z")
        }];
        let (rules, asks) = fold(&own, &owner);
        assert_eq!(rules[0].scope, "person");
        let accept = Change {
            action: "accept".into(),
            id: "p-1".into(),
            ..Default::default()
        };
        let out = plan(
            &accept,
            &rules,
            &asks,
            false,
            "2026-12-03T00:00:00Z",
            &mut || Ok("o-new".into()),
        )
        .unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(
            (
                out[0].op.as_str(),
                out[0].id.as_str(),
                out[0].scope.as_str()
            ),
            ("retract", "o-p", "person")
        );
        assert_eq!(out[0].proposal, "p-1");

        let merge = Change {
            action: "merge".into(),
            ids: vec!["o-p".into(), "o-b".into()],
            text: "both".into(),
            ..Default::default()
        };
        let refused = plan(&merge, &rules, &asks, false, "t", &mut || Ok("o-m".into()));
        assert!(
            refused
                .as_ref()
                .is_err_and(|e| e.starts_with("rules that reach different boxes")),
            "{refused:?}"
        );
    }

    /// **The Memory page's rules are changed with no box entered, and reach the boxes a box's tab
    /// would reach** (SKEIN-1525): one for every box reaches a box of another repo and of none, one
    /// for the repo only its boxes; widening a repo rule moves it to every box; a box's ask and a
    /// rule for one box are refused here.
    ///
    /// What would make it fail: [`change_shared_rules`] writing a record to the person's or the
    /// repo's record without [`write_records`] (no box would read it); [`read_shared_rules`] folding
    /// one record into the other's list; the `widen` arm of [`plan`] not retracting where the rule
    /// was, or adding at the old reach.
    #[test]
    fn the_memory_pages_rules_reach_the_boxes_a_boxs_tab_would() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        env.set("SKEIN_FLEET_ROOT", &*fleet);
        let _ = crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://example.com/web.git".into(),
            store: home.join("store").to_string_lossy().into_owned(),
            ..Default::default()
        }]);
        let name = |n: &str| crate::util::Name::new(n).unwrap();
        for b in ["web-main", "web-two", "other-main"] {
            std::fs::create_dir_all(crate::state::boxes::of_box(&crate::config::skein_home(), b))
                .unwrap();
        }
        let active = |rules: &[Rule]| -> Vec<String> {
            rules
                .iter()
                .filter(|r| r.state == "active")
                .map(|r| r.text.clone())
                .collect()
        };
        let keeps = |b: &str| read_box_rules(&name(b)).unwrap().rules;
        let add = |scope: &str, text: &str| Change {
            action: "add".into(),
            text: text.into(),
            scope: scope.into(),
            ..Default::default()
        };

        let after = change_shared_rules("web", &add("repo", "run clippy")).unwrap();
        let after2 = change_shared_rules("web", &add("person", "narrate first")).unwrap();
        assert_eq!(active(&after.repo_rules), vec!["run clippy"]);
        assert_eq!(
            (active(&after2.person), active(&after2.repo_rules)),
            (
                vec!["narrate first".to_string()],
                vec!["run clippy".to_string()]
            )
        );
        assert_eq!((after2.boxes, after2.repo_boxes), (3, 2));
        assert_eq!(keeps("web-two"), vec!["run clippy", "narrate first"]);
        assert_eq!(keeps("other-main"), vec!["narrate first"]);

        let clippy = after2.repo_rules[0].id.clone();
        let widened = change_shared_rules(
            "web",
            &Change {
                action: "widen".into(),
                id: clippy.clone(),
                scope: "person".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(active(&widened.repo_rules).is_empty());
        assert_eq!(active(&widened.person), vec!["narrate first", "run clippy"]);
        assert_eq!(keeps("other-main"), vec!["narrate first", "run clippy"]);
        assert_eq!(keeps("web-main"), vec!["narrate first", "run clippy"]);

        let refused = |c: Change| change_shared_rules("web", &c).unwrap_err();
        assert!(refused(add("box", "x")).contains("a rule for one box is added on that box's"));
        assert!(refused(Change {
            action: "accept".into(),
            id: "p-1".into(),
            ..Default::default()
        })
        .contains("answered in the Inbox"));
        assert!(refused(Change {
            action: "widen".into(),
            id: clippy,
            scope: "person".into(),
            ..Default::default()
        })
        .starts_with("no active rule"));
        assert!(change_shared_rules("nope", &add("repo", "x")).is_err());
    }

    /// **A box asks for a rule for every box, or that one of its rules reach more boxes, and
    /// nothing spreads until the owner accepts** (SKEIN-1525, the owner's answers of 2026-12-22).
    /// The ask is replayed with its reach, and its accept is the records that reach those boxes.
    ///
    /// What would make it fail: [`fold`] reading an ask's `person` as `box` (the accepted add would
    /// be for the asking box alone); [`Filed::usable`] refusing a `widen`; the widen's accept not
    /// replacing the box's own rule, so the box keeps it twice; its history not saying `widen`.
    #[test]
    fn a_box_asks_for_a_rule_to_reach_more_boxes_and_the_accept_spreads_it() {
        let own = vec![
            rec("add", "a-1", "keep lanes small", "2026-12-01T00:00:00Z"),
            Record {
                change: "add".into(),
                scope: "person".into(),
                ..rec("propose", "p-1", "narrate first", "2026-12-02T00:00:00Z")
            },
            Record {
                change: "widen".into(),
                ids: vec!["a-1".into()],
                scope: "repo".into(),
                ..rec("propose", "p-2", "keep lanes small", "2026-12-02T00:00:01Z")
            },
        ];
        let (rules, asks) = fold(&own, &[]);
        assert_eq!(rules.iter().filter(|r| r.state == "active").count(), 1);
        assert_eq!(
            asks.iter()
                .map(|p| (
                    p.id.as_str(),
                    p.change.as_str(),
                    p.scope.as_str(),
                    p.state.as_str()
                ))
                .collect::<Vec<_>>(),
            vec![
                ("p-1", "add", "person", "waiting"),
                ("p-2", "widen", "repo", "waiting")
            ]
        );
        let accept = |id: &str| {
            plan(
                &Change {
                    action: "accept".into(),
                    id: id.into(),
                    ..Default::default()
                },
                &rules,
                &asks,
                true,
                "2026-12-03T00:00:00Z",
                &mut || Ok("o-new".into()),
            )
            .unwrap()
        };
        let one = accept("p-1");
        assert_eq!(
            one.iter()
                .map(|r| (r.op.as_str(), r.scope.as_str(), r.text.as_str()))
                .collect::<Vec<_>>(),
            vec![("add", "person", "narrate first")]
        );
        let two = accept("p-2");
        assert_eq!(
            two.iter()
                .map(|r| (
                    r.op.as_str(),
                    r.id.as_str(),
                    r.scope.as_str(),
                    r.change.as_str(),
                    r.ids.clone()
                ))
                .collect::<Vec<_>>(),
            vec![("merge", "o-new", "repo", "widen", vec!["a-1".to_string()])]
        );
        assert!(two.iter().all(|r| r.proposal == "p-2"));
        // Once accepted, the box keeps it once, as the owner's, for the repo.
        let (after, after_asks) = fold(&own, &two);
        let kept: Vec<(&str, &str)> = after
            .iter()
            .filter(|r| r.state == "active")
            .map(|r| (r.text.as_str(), r.scope.as_str()))
            .collect();
        assert_eq!(kept, vec![("keep lanes small", "repo")]);
        // The history says the box's rule was widened into the repo's, not retracted.
        let old = after.iter().find(|r| r.id == "a-1").unwrap();
        assert_eq!(
            (old.state.as_str(), old.replaced_by.as_str()),
            ("replaced", "o-new")
        );
        let new = after.iter().find(|r| r.id == "o-new").unwrap();
        assert_eq!(new.history[0].op, "widen");
        assert_eq!(after_asks[1].state, "accepted");

        let filed = Filed {
            shape: ASK_SHAPE.into(),
            id: "p-2".into(),
            change: "widen".into(),
            ids: vec!["a-1".into()],
            scope: "repo".into(),
            ..Default::default()
        };
        assert!(filed.usable("p-2.json"));
    }
}

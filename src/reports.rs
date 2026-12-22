//! **What a box reports about itself, in a directory only that box can write** (SKEIN-1896, the
//! owner's answer 1b in `docs/designs/one-outbox.md` §5).
//!
//! A box's turn state, its engine's word, what became of its agent's process, the last thing it
//! said and the task it is on are written from inside the box, by skein's plugin and the probe
//! scripts beside it. They used to go into the repo's store (`<store>/status/<box>.json`,
//! `status/<box>.mod.json`, `status/<box>.agent.json`, `sessions/<box>.json`, `tasks/<box>.json`),
//! which every box of the repo can write, so any box could set any other box's row on the board.
//! The `box` field inside each file was the only attribution, and a box writes that field too.
//!
//! Now each box writes them into `<fleet root>/.skein/reports/<box>/`, bound the way its outbox is
//! (`src/box-session.sh`, "the outbox and the reports"): the launcher makes the directory at fleet
//! scope, covers `.skein/reports` with a tmpfs, binds this box's own directory back writable and
//! makes the cover read-only. So **the directory is who reported**: no box sees another's reports,
//! and none can write them. The workshop box sees the fleet root read-write, as it sees everything.
//!
//! The same holds since SKEIN-1948 for the rest of what the board reads about a box out of a store
//! any box of the repo could write: its hook heartbeat, its diff badge, its journal and its
//! registry entry; and since SKEIN-1954 for its boot report. Since SKEIN-1083 nothing skein ships
//! writes a record into a store as it runs: a box's token counts and its whole journal are here too,
//! and [`file_run`] keeps them in the repo's own directory once the box stops ([`clear_stores`] is
//! the move of what the stores still held).
//!
//! Every file here is still *requested* state (architecture §2.1): the box says it about itself,
//! and it decides only what the board shows. The readers are in `signals`.

use crate::util::Name;
use std::path::{Path, PathBuf};

/// The plugin's command hooks' turn state, `box-status.sh`'s `{status, detail?, ts, box}`.
pub const TURN: &str = "turn.json";
/// `box-status.sh`'s count of sub-agents in flight, and the lock it is changed under.
pub const SUBAGENTS: &str = "turn.agents";
pub const SUBAGENTS_LOCK: &str = "turn.agents.lock";
/// Where `box-status.sh` writes down the state a compaction interrupted, to restore it after.
pub const PRECOMPACT: &str = "turn.precompact";
/// The box's engine's own word, written by the plugin's `attention.ts` (`signals::engine_signal`).
pub const ENGINE: &str = "mod.json";
/// What became of the agent's process, written by `probe/box-launch.sh` (`signals::agent_launch`),
/// and by skein once it has stopped the box ([`write_stopped`]).
pub const LAUNCH: &str = "agent.json";
/// The last thing the agent said, or the prompt it is blocked on (`probe/box-session.sh`).
pub const SESSION: &str = "session.json";
/// The task in progress, from its TodoWrite list (`probe/box-task.sh`).
pub const TASK: &str = "task.json";
/// One line per probe firing, appended before the probe does anything else (`probe/box-status.sh`,
/// `probe/box-session.sh`): whether it exists at all is how `signals::hook_health` tells a box
/// whose hooks never fired from a quiet one (SKEIN-1948).
pub const HOOK_LOG: &str = "hook-log.jsonl";
/// The branch's shortstat against its base, the board's diff badge (`probe/box-diff.sh`,
/// `diff::read_diffstat_file`; SKEIN-1948).
pub const DIFF: &str = "diff.json";
/// The tail of the box's own `.skein/journal.md`, which the board reads for what it says comes next
/// (`probe/box-journal.sh`, `digest::read_journal`; SKEIN-1948).
pub const JOURNAL: &str = "journal.md";
/// The whole of that journal, beside its tail, which [`file_run`] keeps as the repo's record of
/// the run (`probe/box-journal.sh`, SKEIN-1083).
pub const JOURNAL_WHOLE: &str = "journal.whole.md";
/// One line a turn: its tokens, its tool calls and how long it took (`probe/box-token-usage.sh`).
/// Nothing in skein reads it; [`file_run`] keeps it as the repo's record of the run (SKEIN-1083).
pub const TELEMETRY: &str = "telemetry.jsonl";
/// The start of the name of each file saying how many lines of one transcript [`TELEMETRY`] has
/// counted: the rest is a checksum of the transcript's path (`probe/box-token-usage.sh`).
pub const TELEMETRY_COUNTED: &str = "telemetry.counted.";
/// When the turn under way started, in seconds since the epoch: `probe/box-status.sh` writes it
/// and `probe/box-token-usage.sh` reads it.
pub const TURN_STARTED: &str = "turn.started";
/// Which branch the box is on, where its checkout is and when it last said so, `{branch, dir,
/// lastSeen, started}` (`store/sandbox-bootstrap.sh` at its start, `probe/box-status.sh` at each
/// turn): the box's entry in the registry, `registry::all_sandboxes` (SKEIN-1948). It was the box's
/// key in the store's `sandboxes.json`, which any box of the repo could rewrite. Its last word goes
/// into the repo's `state::runs::destroyed` when the box is destroyed.
pub const REGISTRY: &str = "registry.json";
/// The box's boot report: what its kit found as it started (its store link, shared home, tools,
/// the prompts its agent will ask) and the hook revision its session loaded, `probe_revision`
/// (`kit/skein-startup.sh`, `store/sandbox-bootstrap.sh`). Read by `signals::probe_is_stale` for
/// a row's `stale` hook health and by the health page's boot lines (SKEIN-1954). It was the
/// store's `skein/boot/<box>.json`, which any box of the repo could rewrite.
pub const BOOT: &str = "boot.json";
/// The lock `REGISTRY`'s two writers merge under.
pub const REGISTRY_LOCK: &str = "registry.lock";

/// Every box's reports: the parent the launcher covers.
pub fn reports_dir() -> String {
    format!("{}/.skein/reports", crate::util::fleet_root())
}

/// One box's reports, the one directory of them the launcher binds writable into that box.
pub fn box_reports_dir(box_name: &str) -> PathBuf {
    Path::new(&reports_dir()).join(box_name)
}

/// One file of a box's reports: `file` is one of the names above.
pub fn report(box_name: &str, file: &str) -> PathBuf {
    box_reports_dir(box_name).join(file)
}

/// **Who or what ended a box**, as skein says it in the box's launch record ([`LAUNCH`]) once its
/// stop has run (SKEIN-2008): one `stopped` record with this key as `by`.
///
/// Every path in skein that ends a box's processes says which one it is, because until this none
/// did: a stop killed the box's processes, its launch shell and that shell's watcher with them, so
/// the record went on saying `started` about a box that was gone, and nothing anywhere said why.
///
/// A key and not words, because the file is in the box's own reports, which the box can write too
/// (the module note): a box can make its own row say one of these, and nothing else. The words
/// the row says are skein's, in `signals::launch_line`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// The Stop in the box's settings in the cockpit (`POST /api/boxes/<box>/stop`).
    Cockpit,
    /// `skein stop <box>`, typed in a terminal.
    Command,
    /// A whole-box restart someone asked for (the cockpit's Restart, `skein restart`), stopped for
    /// the start that follows it.
    Restart,
    /// skein restarting an idle box onto a rolled-out version (`fleet::versions`).
    Rollout,
    /// skein ending a session it could not enter, to start the box again (`ensure_box_session`).
    Orphan,
    /// The box's repo was archived.
    Archive,
    /// A move: the box's repo, or the whole fleet, is going somewhere else.
    Move,
}

impl StopReason {
    const ALL: [StopReason; 7] = [
        StopReason::Cockpit,
        StopReason::Command,
        StopReason::Restart,
        StopReason::Rollout,
        StopReason::Orphan,
        StopReason::Archive,
        StopReason::Move,
    ];

    /// The record's `by`.
    pub fn key(self) -> &'static str {
        match self {
            StopReason::Cockpit => "cockpit",
            StopReason::Command => "command",
            StopReason::Restart => "restart",
            StopReason::Rollout => "rollout",
            StopReason::Orphan => "orphan",
            StopReason::Archive => "archive",
            StopReason::Move => "move",
        }
    }

    /// The reason a record's `by` names, or `None` for a key skein does not write.
    pub fn from_key(key: &str) -> Option<StopReason> {
        StopReason::ALL.into_iter().find(|r| r.key() == key)
    }
}

/// Say in `name`'s launch record that its stop has run, and why: `{"box", "from":"launch",
/// "agent", "event":"stopped", "by", "ts"}`, the shape `probe/box-launch.sh` writes, so the one
/// reader (`signals::agent_launch`) reads it. Whole, by rename, never through a name the box
/// could have planted ([`crate::util::write_atomic`]). Written after the stop, so nothing of the
/// box is left to write over it; the box's next agent start writes `started` over it.
///
/// `agent` is the box's runtime, which the reader holds the record to. A box with no reports
/// directory has never run a session, so there is nothing to say and nothing is made.
pub fn write_stopped(name: &Name, agent: &str, why: StopReason) -> Result<(), String> {
    let dir = box_reports_dir(name.as_str());
    if !dir.is_dir() {
        return Ok(());
    }
    let record = serde_json::json!({
        "box": name.as_str(),
        "from": "launch",
        "agent": agent,
        "event": "stopped",
        "by": why.key(),
        "ts": chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    });
    crate::util::write_atomic(&dir.join(LAUNCH), &dir, format!("{record}\n").as_bytes())
}

/// The most of one box's journal or token counts [`file_run`] files: far past any real run, and a
/// bound on what a box can make skein copy.
const RUN_CAP: u64 = 64 << 20;

/// **File what outlives box `name`'s run into its repo's directory** (`state::runs`): its token
/// counts, appended to those of its earlier runs and taken out of its reports, and its journal, a
/// copy in place of the last one. Called once the box is stopped or destroyed, so nothing of the
/// box is writing them. A box that wrote neither files nothing, and nothing is made for it.
///
/// Both are the box's own to write, so they are opened as such (`boxfile::open`: no link, no FIFO).
/// What cannot be filed stays in the reports, and the answer says which and why.
pub fn file_run(home: &Path, repo: &str, name: &Name) -> Result<(), String> {
    use crate::state::runs;
    let counts = report(name.as_str(), TELEMETRY);
    let journal = report(name.as_str(), JOURNAL_WHOLE);
    let there = |p: &Path| std::fs::symlink_metadata(p).is_ok();
    if !there(&counts) && !there(&journal) {
        return Ok(());
    }
    crate::state::locks::hold(&crate::state::locks::runs(home, repo), || {
        let mut trouble = Vec::new();
        if there(&counts) {
            let to = runs::telemetry(home, repo, name.as_str());
            let filed = append_file(&counts, &to).and_then(|()| std::fs::remove_file(&counts));
            if let Err(e) = filed {
                trouble.push(format!("its token counts, {}: {e}", counts.display()));
            }
        }
        if there(&journal) {
            let to = runs::journal(home, repo, name.as_str());
            let filed = crate::boxfile::read(&journal, RUN_CAP)
                .map_err(|e| e.to_string())
                .and_then(|text| {
                    let dir = runs::journals(home, repo);
                    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                    crate::util::write_atomic(&to, &dir, &text)
                });
            if let Err(e) = filed {
                trouble.push(format!("its journal, {}: {e}", journal.display()));
            }
        }
        match trouble.is_empty() {
            true => Ok(()),
            false => Err(trouble.join("; ")),
        }
    })
}

/// **Say in repo `repo`'s runs that box `name` was destroyed**: one line, the box's own registry
/// entry (its branch, when it started, when it last spoke) with its name and the time. A box with
/// no entry that reads gets a line all the same, with the name and the time.
pub fn file_destroyed(home: &Path, repo: &str, name: &Name) -> Result<(), String> {
    let entry =
        crate::boxfile::read_text(&report(name.as_str(), REGISTRY), crate::boxfile::SIGNAL_CAP)
            .ok()
            .and_then(|t| {
                serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&t).ok()
            });
    let mut line = entry.unwrap_or_default();
    line.insert("name".into(), name.as_str().into());
    line.insert(
        "archivedAt".into(),
        chrono::Utc::now()
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
            .into(),
    );
    let text = format!("{}\n", serde_json::Value::Object(line));
    let to = crate::state::runs::destroyed(home, repo);
    crate::state::locks::hold(&crate::state::locks::runs(home, repo), || {
        append(&to, &mut text.as_bytes()).map_err(|e| format!("{}: {e}", to.display()))
    })
}

/// Append the whole of the plain file `from` to `to`.
fn append_file(from: &Path, to: &Path) -> std::io::Result<()> {
    let (file, meta) = crate::boxfile::open(from)?;
    if meta.len() > RUN_CAP {
        return Err(std::io::Error::other(format!(
            "it is larger than {RUN_CAP} bytes"
        )));
    }
    append(to, &mut std::io::Read::take(file, meta.len()))
}

/// Append `what` to `to`, made with its directory if missing, and all of it or none: `to` is cut
/// back to what it was when the write fails partway, so a second try does not repeat a half.
fn append(to: &Path, what: &mut dyn std::io::Read) -> std::io::Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut out = std::fs::File::options()
        .create(true)
        .append(true)
        .open(to)?;
    let before = out.metadata()?.len();
    let wrote = std::io::copy(what, &mut out).and_then(|_| out.sync_all());
    if wrote.is_err() {
        let _ = out.set_len(before);
    }
    wrote
}

/// What becomes of one kind of record a box's scripts once kept in the repo's store.
#[derive(Clone, Copy)]
enum Old {
    /// Moved to this file of the box's reports, where the box writes it now.
    Report(&'static str),
    /// Removed: nothing reads it, and nothing it says is worth keeping.
    Dead,
}

/// Where each record a box kept about itself was in the repo's store, by directory: the end of the
/// file's name after the box's, and what becomes of it. A name is read by the longest end it has,
/// so `web.mod.json` is box `web`'s and not the turn state of a box `web.mod`.
const OLD_PLACES: &[(&str, &[(&str, Old)])] = &[
    (
        "status",
        &[
            (".json", Old::Report(TURN)),
            (".agents", Old::Report(SUBAGENTS)),
            (".precompact", Old::Report(PRECOMPACT)),
            (".mod.json", Old::Report(ENGINE)),
            (".agent.json", Old::Report(LAUNCH)),
            (".agents.lock", Old::Dead),
            // What the screen observer wrote until SKEIN-1523.
            (".pane.json", Old::Dead),
        ],
    ),
    ("sessions", &[(".json", Old::Report(SESSION))]),
    ("tasks", &[(".json", Old::Report(TASK))]),
    (
        "hook-log",
        &[(".jsonl", Old::Report(HOOK_LOG)), (".jsonl.tmp", Old::Dead)],
    ),
    (
        "diffs",
        &[
            (".json", Old::Report(DIFF)),
            // The patch and the commit list `box-diff.sh` wrote until SKEIN-1803.
            (".patch", Old::Dead),
            (".commits", Old::Dead),
        ],
    ),
    ("skein/boot", &[(".json", Old::Report(BOOT))]),
    ("telemetry/.turn-start", &[("", Old::Report(TURN_STARTED))]),
];

/// The start of the temporary names each script gave a file it was still writing, in [`OLD_PLACES`]'
/// directories and at the top of the store: what a script killed halfway left.
const OLD_TEMPORARY: &[&str] = &[".st.", ".pane.", ".ss.", ".tk.", ".sbxreg."];

/// What one start's [`clear_stores`] did.
#[derive(Debug, Default, PartialEq)]
pub struct Cleared {
    /// How many records moved out of the stores.
    pub moved: usize,
    /// What was left where it is, one sentence each, and why.
    pub left: Vec<String>,
}

/// **At each server start: take out of every repo's store what skein's scripts once wrote there as
/// they ran** (SKEIN-1896, SKEIN-1948, SKEIN-1954, SKEIN-1083), so a store holds what a person or
/// an agent wrote. `stores` is each repo's id and store. Nothing is left to do once no store holds
/// any of it.
///
/// * **What a box says about itself** ([`OLD_PLACES`]) moves into that box's own reports, for a box
///   with a placement record (`placed`), unless the box has already written one there, which is
///   newer. A box without one is gone, or not here yet, and what its row last said is removed: a
///   reports directory is what says a box is one (`registry::all_sandboxes`), so making one for a
///   departed box would bring it back.
/// * **What outlives a box** (`journals/`, `telemetry/`, `handoffs/`, `skein/imports/`,
///   `history.jsonl`) moves into the
///   repo's `state::runs`, whoever's it is.
/// * **What nothing reads any more** is removed: `sandboxes.json`, whose entries each box keeps in
///   its own reports, and the locks and temporary files beside it.
///
/// Then each directory it emptied is removed. Everything else in the store is somebody's, and is
/// not touched: a file here goes only by a name skein's scripts gave it, a link is never followed
/// or removed, and a file that cannot be moved or read is left and said.
///
/// A box started before the update that brought this has the scripts' new copies already, since it
/// runs them from skein's installed plugin, which a server start rewrites in place. A script it
/// was in the middle of may leave one more file here, for the next start.
pub fn clear_stores(
    home: &Path,
    stores: &[(String, PathBuf)],
    placed: impl Fn(&str) -> bool,
) -> Cleared {
    let mut done = Cleared::default();
    let mut departed = std::collections::BTreeSet::new();
    for (repo, store) in stores {
        clear_reports(store, &placed, &mut departed, &mut done);
        clear_counted(store, &placed, &mut done);
        clear_runs(home, repo, store, &mut done);
        clear_registry(home, repo, store, &mut done);
        // Deepest first: `telemetry/` holds two of these.
        for dir in [
            "telemetry/.turn-start",
            "telemetry/.offsets",
            "telemetry",
            "status",
            "sessions",
            "tasks",
            "hook-log",
            "diffs",
            "journals",
            "handoffs",
            "skein/boot",
            "skein/imports",
        ] {
            remove_emptied(store, dir, &mut done.left);
        }
    }
    for name in departed {
        let dir = box_reports_dir(name.as_str());
        // A directory an earlier start made for a departed box and then could not fill. Never
        // through a link, and `remove_dir` takes only an empty one.
        if real_dir(&dir) {
            let _ = std::fs::remove_dir(&dir);
        }
    }
    done
}

fn real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// Whether `<store>/<kind>` is a directory reached through no link inside the store.
fn really_in(store: &Path, kind: &str) -> bool {
    let mut dir = store.to_path_buf();
    kind.split('/').filter(|p| !p.is_empty()).all(|part| {
        dir.push(part);
        real_dir(&dir)
    })
}

/// The plain files directly in `<store>/<kind>`, each with its name. None when any part of `kind`
/// is a link: what is behind one is not the store's.
fn plain_files(store: &Path, kind: &str) -> Vec<(String, PathBuf)> {
    if !really_in(store, kind) {
        return Vec::new();
    }
    let dir = store.join(kind);
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| Some((e.file_name().to_str()?.to_string(), e.path())))
        .collect();
    found.sort();
    found
}

/// The box a file is about and what follows its name, by the longest of `ends` the name has.
fn box_of<'a, T: Copy>(file: &str, ends: &'a [(&'a str, T)]) -> Option<(Name, T)> {
    let (end, what) = ends
        .iter()
        .filter(|(end, _)| file.ends_with(end))
        .max_by_key(|(end, _)| end.len())?;
    Some((Name::new(file.strip_suffix(end)?)?, *what))
}

fn remove(path: &Path, left: &mut Vec<String>) {
    if let Err(e) = std::fs::remove_file(path) {
        left.push(format!("{} could not be removed: {e}", path.display()));
    }
}

fn is_temporary(file: &str) -> bool {
    OLD_TEMPORARY.iter().any(|start| file.starts_with(start))
}

/// [`OLD_PLACES`], for one store.
fn clear_reports(
    store: &Path,
    placed: &impl Fn(&str) -> bool,
    departed: &mut std::collections::BTreeSet<Name>,
    done: &mut Cleared,
) {
    for (kind, ends) in OLD_PLACES {
        for (file, path) in plain_files(store, kind) {
            if is_temporary(&file) {
                remove(&path, &mut done.left);
                continue;
            }
            let Some((name, what)) = box_of(&file, ends) else {
                continue;
            };
            match what {
                Old::Report(report) if placed(name.as_str()) => {
                    carry_said(&path, name.as_str(), report, done);
                }
                Old::Report(_) => {
                    remove(&path, &mut done.left);
                    departed.insert(name);
                }
                Old::Dead => remove(&path, &mut done.left),
            }
        }
    }
}

/// How far into each transcript a box's token counts go: `telemetry/.offsets/<box>.<checksum>`, one
/// file per transcript, moved into the box's reports so its next turn is counted from there and not
/// from the transcript's first line.
fn clear_counted(store: &Path, placed: &impl Fn(&str) -> bool, done: &mut Cleared) {
    for (file, path) in plain_files(store, "telemetry/.offsets") {
        let Some((name, key)) = file.rsplit_once('.').and_then(|(name, key)| {
            let digits = !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit());
            digits.then_some(())?;
            Some((Name::new(name)?, key))
        }) else {
            continue;
        };
        match placed(name.as_str()) {
            true => carry_said(
                &path,
                name.as_str(),
                &format!("{TELEMETRY_COUNTED}{key}"),
                done,
            ),
            false => remove(&path, &mut done.left),
        }
    }
}

fn carry_said(path: &Path, name: &str, report: &str, done: &mut Cleared) {
    match carry_one(path, name, report) {
        Ok(()) => done.moved += 1,
        Err(e) => done
            .left
            .push(format!("{} could not be moved: {e}", path.display())),
    }
}

/// What outlives its box, from one store into its repo's `state::runs`.
fn clear_runs(home: &Path, repo: &str, store: &Path, done: &mut Cleared) {
    use crate::state::runs;
    let journals = plain_files(store, "journals");
    let telemetry = plain_files(store, "telemetry");
    let handoffs = plain_files(store, "handoffs");
    let imports = plain_files(store, "skein/imports");
    if [&journals, &telemetry, &handoffs, &imports]
        .iter()
        .all(|files| files.is_empty())
    {
        return;
    }
    // Under the lock a stop files under, so a box stopped now and this do not write one file at once.
    let filed = crate::state::locks::hold(&crate::state::locks::runs(home, repo), || {
        for (file, path) in &journals {
            if file.ends_with(".md.tmp") {
                remove(path, &mut done.left);
            } else if box_of(file, &[(".md", ())]).is_some() {
                keep(path, &runs::journals(home, repo), file, done);
            }
        }
        for (file, path) in &telemetry {
            if let Some((name, ())) = box_of(file, &[(".jsonl", ())]) {
                let to = runs::telemetry(home, repo, name.as_str());
                match append_file(path, &to) {
                    Ok(()) => {
                        done.moved += 1;
                        remove(path, &mut done.left);
                    }
                    Err(e) => done
                        .left
                        .push(format!("{} could not be moved: {e}", path.display())),
                }
            } else if [".offset.json", ".tools", ".tools.lock"]
                .iter()
                .any(|end| file.ends_with(end))
            {
                // The removed Codex runtime's own counters (SKEIN-1511).
                remove(path, &mut done.left);
            }
        }
        for (file, path) in &handoffs {
            if file.ends_with(".md") {
                keep(path, &runs::handoffs(home, repo), file, done);
            }
        }
        for (file, path) in &imports {
            if file.ends_with(".json") {
                keep(path, &runs::imports(home, repo), file, done);
            }
        }
        Ok(())
    });
    if let Err(e) = filed {
        done.left.push(format!(
            "{}: its boxes' journals, token counts, hand-off briefs and import receipts were left there: {e}",
            store.display()
        ));
    }
}

/// Move `from` into `dir` as `file`, or beside a file already there under the next free name
/// (`web-a.2.md`), so nothing a later run filed is written over.
fn keep(from: &Path, dir: &Path, file: &str, done: &mut Cleared) {
    let (stem, end) = file.rsplit_once('.').unwrap_or((file, ""));
    let to = std::iter::once(file.to_string())
        .chain((2..).map(|n| format!("{stem}.{n}.{end}")))
        .find(|name| std::fs::symlink_metadata(dir.join(name)).is_err())
        .unwrap_or_else(|| file.to_string());
    let moved =
        std::fs::create_dir_all(dir).and_then(|()| carry_into(from, &dir.join(&to), dir, &to));
    match moved {
        Ok(()) => done.moved += 1,
        Err(e) => done
            .left
            .push(format!("{} could not be moved: {e}", from.display())),
    }
}

/// The store's own registry of its boxes, and what sat beside it. One that does not read as JSON is
/// left and said: skein did not write it so.
fn clear_registry(home: &Path, repo: &str, store: &Path, done: &mut Cleared) {
    for (file, path) in plain_files(store, "") {
        match file.as_str() {
            "sandboxes.json" => {
                let reads = crate::boxfile::read(&path, RUN_CAP)
                    .is_ok_and(|b| serde_json::from_slice::<serde_json::Value>(&b).is_ok());
                match reads {
                    true => remove(&path, &mut done.left),
                    false => done.left.push(format!(
                        "{} is not a list of boxes skein can read, so it was not removed. Nothing \
                         reads it: delete it if it holds nothing of yours",
                        path.display()
                    )),
                }
            }
            "history.jsonl" => {
                let to = crate::state::runs::destroyed(home, repo);
                let moved =
                    crate::state::locks::hold(&crate::state::locks::runs(home, repo), || {
                        append_file(&path, &to).map_err(|e| e.to_string())
                    });
                match moved {
                    Ok(()) => {
                        done.moved += 1;
                        remove(&path, &mut done.left);
                    }
                    Err(e) => done
                        .left
                        .push(format!("{} could not be moved: {e}", path.display())),
                }
            }
            ".sandboxes.lock" | ".settings.json.lock" => remove(&path, &mut done.left),
            _ if is_temporary(&file) => remove(&path, &mut done.left),
            _ => {}
        }
    }
}

/// Remove `<store>/<kind>` when nothing is left in it but a Finder's `.DS_Store`, and say so when
/// something is. Never through a link.
fn remove_emptied(store: &Path, kind: &str, left: &mut Vec<String>) {
    let dir = &store.join(kind);
    if !really_in(store, kind) {
        if std::fs::symlink_metadata(dir).is_ok() {
            left.push(format!(
                "{} is not a directory skein made, so it was not read",
                dir.display()
            ));
        }
        return;
    }
    let names: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    if names.iter().all(|n| n == ".DS_Store") {
        for name in names {
            let _ = std::fs::remove_file(dir.join(name));
        }
        if std::fs::remove_dir(dir).is_ok() {
            return;
        }
    }
    left.push(format!(
        "{} still holds files skein did not name or could not move, so it stays",
        dir.display()
    ));
}

/// Move one old report, `from`, to `box_name`'s `file`, or remove it when the box already has
/// one there. The store and the fleet root need not be one filesystem (on the owner's machine the
/// store is on the shared volume and the fleet root is not), so a rename that fails with `EXDEV`
/// is done as a copy: into a temporary name beside the report, with the store's modification
/// time, read back and compared byte for byte with the source, and put in place without replacing
/// a report the box wrote meanwhile. The source goes only after that, and stays when anything
/// above fails, for the next start to try again.
fn carry_one(from: &Path, box_name: &str, file: &str) -> std::io::Result<()> {
    let to = report(box_name, file);
    if to.exists() {
        return std::fs::remove_file(from);
    }
    let dir = box_reports_dir(box_name);
    let made = !dir.exists();
    std::fs::create_dir_all(&dir)?;
    let carried = carry_into(from, &to, &dir, file);
    if carried.is_err() && made {
        // Made for this file alone: an empty directory is not left behind for it.
        let _ = std::fs::remove_dir(&dir);
    }
    carried
}

/// Move `from` to `to` in `dir`, which is there: [`carry_one`]'s move, and [`keep`]'s.
fn carry_into(from: &Path, to: &Path, dir: &Path, file: &str) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {}
        done => return done,
    }
    let before = std::fs::metadata(from)?;
    let temp = dir.join(format!(".{file}.carry"));
    // Never through a name the box could have planted there.
    let _ = std::fs::remove_file(&temp);
    let copied = (|| {
        std::fs::copy(from, &temp)?;
        let mut times = std::fs::FileTimes::new().set_modified(before.modified()?);
        if let Ok(accessed) = before.accessed() {
            times = times.set_accessed(accessed);
        }
        std::fs::File::options()
            .write(true)
            .open(&temp)?
            .set_times(times)?;
        let after = std::fs::metadata(from)?;
        // A box still writing the store's copy: the next start carries what it wrote.
        if after.len() != before.len() || after.modified()? != before.modified()? {
            return Err(std::io::Error::other(
                "the report changed while it was copied",
            ));
        }
        if std::fs::read(&temp)? != std::fs::read(from)? {
            return Err(std::io::Error::other("the copy is not the report"));
        }
        // A link, not a rename, so a report the box wrote since is never replaced.
        std::fs::hard_link(&temp, to)
    })();
    let _ = std::fs::remove_file(&temp);
    copied?;
    std::fs::remove_file(from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The move takes each old report to its box's directory, keeps one the box already wrote
    /// there, and leaves a file that is not a box's report alone.
    ///
    /// **What would make it fail**: a suffix matched loosely (`web-main.mod.json` carried as the
    /// turn state of a box `web-main.mod`); the newer report overwritten by the store's; the old
    /// file left behind.
    #[test]
    fn old_reports_move_once_into_each_boxs_own_directory() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let root = dir.to_path_buf();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", root.join("fleet"));
        pins.set("SKEIN_HOME", root.join("home"));
        let store = root.join("store");
        for (kind, file, body) in [
            ("status", "web-main.json", "turn"),
            ("status", "web-main.mod.json", "engine"),
            ("status", "web-main.agent.json", "launch"),
            ("status", "web-main.agents", "2"),
            ("sessions", "web-main.json", "said"),
            ("tasks", "web-main.json", "task"),
            ("hook-log", "web-main.jsonl", "beat"),
            ("diffs", "web-main.json", "diff"),
            ("status", "other-main.mod.json", "old engine"),
            ("status", "notes.txt", "not a report"),
        ] {
            std::fs::create_dir_all(store.join(kind)).unwrap();
            std::fs::write(store.join(kind).join(file), body).unwrap();
        }
        std::fs::create_dir_all(box_reports_dir("other-main")).unwrap();
        std::fs::write(report("other-main", ENGINE), "new engine").unwrap();

        let clear = || {
            clear_stores(&root.join("home"), &[("web".into(), store.clone())], |_| {
                true
            })
        };
        assert_eq!(clear().moved, 9);
        for (file, body) in [
            (TURN, "turn"),
            (ENGINE, "engine"),
            (LAUNCH, "launch"),
            (SUBAGENTS, "2"),
            (SESSION, "said"),
            (TASK, "task"),
            (HOOK_LOG, "beat"),
            (DIFF, "diff"),
        ] {
            assert_eq!(
                std::fs::read_to_string(report("web-main", file))
                    .ok()
                    .as_deref(),
                Some(body),
                "{file}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(report("other-main", ENGINE)).unwrap(),
            "new engine"
        );
        assert!(!box_reports_dir("web-main.mod").exists());
        for gone in [
            "status/web-main.json",
            "status/web-main.mod.json",
            "status/other-main.mod.json",
            "sessions/web-main.json",
            "tasks/web-main.json",
            "hook-log/web-main.jsonl",
            "diffs/web-main.json",
        ] {
            assert!(!store.join(gone).exists(), "{gone} was left in the store");
        }
        assert!(store.join("status/notes.txt").exists());
        let again = clear();
        assert_eq!(again.moved, 0);
        assert_eq!(again.left.len(), 1, "{again:?}");
        assert!(again.left[0].contains("status still holds"), "{again:?}");
        for emptied in ["sessions", "tasks", "hook-log", "diffs"] {
            assert!(!store.join(emptied).exists(), "{emptied} was left, empty");
        }
    }

    /// A directory under `/dev/shm`, removed when it goes out of scope: a tmpfs, so a second
    /// filesystem beside the test's own temporary directory.
    struct ShmDir(PathBuf);
    impl Drop for ShmDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// **A report is carried across filesystems, with its modification time, and the store's
    /// copy goes only once the carried one is whole** (SKEIN-1513). On the owner's machine the
    /// stores are on the shared volume and the fleet root is not, and a rename between them fails
    /// with `EXDEV`: the first version of this move made each box's directory, moved nothing, and
    /// left 73 empty directories.
    ///
    /// The store is on `/dev/shm` (tmpfs) and the fleet root in the test's temporary directory;
    /// the test checks they are two devices before it trusts what it sees.
    ///
    /// **What would make it fail**: the `EXDEV` fallback gone (nothing moves, and the store keeps
    /// its file); the modification time not carried (the board would read a stale report as
    /// fresh); a temporary copy left beside the report; the source removed with no copy made.
    #[test]
    fn a_report_is_carried_across_filesystems_with_its_time() {
        use std::os::unix::fs::MetadataExt;
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let root = dir.to_path_buf();
        let shm = ShmDir(PathBuf::from(format!(
            "/dev/shm/skein-test-carry-{}",
            std::process::id()
        )));
        if std::fs::create_dir_all(&shm.0).is_err() {
            return crate::testutil::skip("no /dev/shm here, so no second filesystem to cross");
        }
        let dev = |p: &Path| std::fs::metadata(p).unwrap().dev();
        if dev(&shm.0) == dev(&root) {
            return crate::testutil::skip(
                "/dev/shm and the temporary directory are one filesystem here, so no rename \
                 between them fails with EXDEV",
            );
        }
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", root.join("fleet"));
        pins.set("SKEIN_HOME", root.join("home"));
        let store = shm.0.join("store");
        std::fs::create_dir_all(store.join("status")).unwrap();
        let old = store.join("status/web-main.json");
        std::fs::write(&old, "turn").unwrap();
        let then =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(then)
            .unwrap();

        assert_eq!(
            clear_stores(&root.join("home"), &[("web".into(), store)], |_| true),
            Cleared {
                moved: 1,
                left: vec![]
            },
            "the report was not carried across filesystems"
        );
        assert_eq!(
            std::fs::read_to_string(report("web-main", TURN))
                .ok()
                .as_deref(),
            Some("turn")
        );
        assert_eq!(
            std::fs::metadata(report("web-main", TURN))
                .unwrap()
                .modified()
                .unwrap(),
            then,
            "the carried report did not keep its modification time"
        );
        assert!(!old.exists(), "the store's copy was left behind");
        let left: Vec<_> = std::fs::read_dir(box_reports_dir("web-main"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            left,
            [TURN],
            "something beside the report was left: {left:?}"
        );
    }

    /// **A departed box's report is removed and not carried, and the empty directory an earlier start left
    /// for it goes; a box with a record is carried, and nothing else is touched.** A box's reports
    /// directory is what says it is a box (`registry::all_sandboxes`).
    ///
    /// **What would make it fail**: the carry ignoring the record (`gone-main` gets a directory
    /// with its report in it, and is a box again); the sweep taking a directory with anything in
    /// it (`kept-main`'s file goes), or one no store holds a report of (`other-main`, which some
    /// other writer made); the departed box's empty directory left.
    #[test]
    fn a_departed_boxs_report_is_not_carried_and_its_empty_directory_goes() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let root = dir.to_path_buf();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", root.join("fleet"));
        pins.set("SKEIN_HOME", root.join("home"));
        for name in ["gone-main", "other-main", "kept-main"] {
            std::fs::create_dir_all(box_reports_dir(name)).unwrap();
        }
        std::fs::write(report("kept-main", TURN), "turn").unwrap();
        let store = root.join("store");
        std::fs::create_dir_all(store.join("status")).unwrap();
        for name in ["gone-main", "kept-main", "web-main"] {
            std::fs::write(store.join(format!("status/{name}.json")), "old turn").unwrap();
        }
        let placed = |name: &str| name == "web-main";

        assert_eq!(
            clear_stores(&root.join("home"), &[("web".into(), store.clone())], placed),
            Cleared {
                moved: 1,
                left: vec![]
            }
        );
        assert_eq!(
            std::fs::read_to_string(report("web-main", TURN))
                .ok()
                .as_deref(),
            Some("old turn"),
            "a placed box's report was not carried"
        );
        assert!(
            !box_reports_dir("gone-main").exists(),
            "a departed box has a reports directory, so it reads as a box"
        );
        assert!(
            !store.join("status").exists(),
            "what a departed box last said was left in the store"
        );
        assert_eq!(
            std::fs::read_to_string(report("kept-main", TURN))
                .ok()
                .as_deref(),
            Some("turn"),
            "a report directory with a file in it was changed"
        );
        assert!(
            box_reports_dir("other-main").is_dir(),
            "an empty directory no store holds a report of was removed"
        );
    }

    /// A scratch home, fleet and the store of repo `web`, all pinned.
    struct Scratch {
        home: PathBuf,
        store: PathBuf,
        _dir: crate::testutil::TempDir,
        _pins: crate::testutil::EnvPins,
    }

    impl Scratch {
        fn new() -> Scratch {
            let dir = crate::testutil::tempdir();
            let mut pins = crate::testutil::env_pins();
            pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
            let home = dir.join("home");
            pins.set("SKEIN_HOME", &home);
            let store = crate::state::home::repo_store(&home, "web").join("data");
            std::fs::create_dir_all(&store).unwrap();
            Scratch {
                home,
                store,
                _dir: dir,
                _pins: pins,
            }
        }

        fn put(&self, rel: &str, body: &str) {
            let at = self.store.join(rel);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, body).unwrap();
        }

        fn clear(&self) -> Cleared {
            clear_stores(&self.home, &[("web".into(), self.store.clone())], |name| {
                name == "web-main"
            })
        }

        /// Every file, link and empty directory in the store, by its path in it.
        fn listing(&self) -> Vec<String> {
            fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
                let entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
                if entries.is_empty() && dir != base {
                    out.push(format!("{}/", dir.strip_prefix(base).unwrap().display()));
                }
                for e in entries {
                    match e.file_type().unwrap().is_dir() {
                        true => walk(base, &e.path(), out),
                        false => {
                            out.push((e.path().strip_prefix(base).unwrap()).display().to_string())
                        }
                    }
                }
            }
            let mut out = Vec::new();
            walk(&self.store, &self.store, &mut out);
            out.sort();
            out
        }
    }

    fn text(path: impl AsRef<Path>) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    /// **A store an older skein kept its records in holds, after one start, only what somebody
    /// wrote, and what outlives a box is in the repo's directory** (SKEIN-1083). `web-main` is a
    /// box; `web-gone` was destroyed.
    ///
    /// **What would make it fail**: any kind left out of the move (its file is still in the
    /// listing); authored content or mail touched (it is missing from it); a journal filed over
    /// one a later run filed; token counts replacing those already filed; a departed box's
    /// records dropped with its reports; the counted lines not carried, so a transcript is counted
    /// twice; a second start that moves or says anything.
    #[test]
    fn a_store_is_left_with_only_what_somebody_wrote() {
        use crate::state::runs;
        let _g = crate::testutil::env_lock();
        let s = Scratch::new();
        let authored = [
            "README.md",
            "mailbox/1.json",
            "mailbox/.lock",
            "memory/MEMORY.md",
            "memory/status/notes.json",
            "settings.json",
            "skills/mine/SKILL.md",
            "skein/bin/mailbox.sh",
        ];
        for rel in authored {
            s.put(rel, "mine");
        }
        for (rel, body) in [
            ("status/web-main.json", "turn"),
            ("status/web-main.pane.json", "{}"),
            ("status/web-main.agents.lock", ""),
            ("status/.st.a1b2c3", "{}"),
            ("status/.DS_Store", "x"),
            ("sessions/web-gone.json", "{}"),
            ("tasks/.tk.a1b2c3", "{}"),
            ("hook-log/web-gone.jsonl", "beat"),
            ("diffs/web-main.patch", "+"),
            ("diffs/web-main.commits", "a"),
            ("journals/web-main.md", "main did x"),
            ("journals/web-gone.md", "gone did y"),
            ("telemetry/web-main.jsonl", "{\"n\":2}\n"),
            ("telemetry/web-gone.jsonl", "{\"n\":9}\n"),
            ("telemetry/web-main.offset.json", "{}"),
            ("telemetry/web-main.tools", "Bash"),
            ("telemetry/web-main.tools.lock", ""),
            ("telemetry/.offsets/web-main.123", "40"),
            ("telemetry/.offsets/web-gone.123", "7"),
            ("telemetry/.turn-start/web-main", "1700000000"),
            ("handoffs/web-gone.md", "carry on"),
            ("skein/boot/web-gone.json", "{}"),
            ("skein/imports/20260101T000000Z-web-gone.json", "{}"),
            ("sandboxes.json", "{\"web-main\":{}}"),
            ("history.jsonl", "{\"name\":\"web-old\"}\n"),
            (".sandboxes.lock", ""),
            (".settings.json.lock", ""),
            (".sbxreg.a1b2c3", "{}"),
        ] {
            s.put(rel, body);
        }
        // A run already filed by this skein, before the store was cleared.
        let filed = runs::journal(&s.home, "web", "web-main");
        std::fs::create_dir_all(filed.parent().unwrap()).unwrap();
        std::fs::write(&filed, "a later run").unwrap();
        let counts = runs::telemetry(&s.home, "web", "web-main");
        std::fs::create_dir_all(counts.parent().unwrap()).unwrap();
        std::fs::write(&counts, "{\"n\":1}\n").unwrap();

        let did = s.clear();
        assert_eq!(did.left, Vec::<String>::new());
        let mut want: Vec<String> = authored.iter().map(|r| r.to_string()).collect();
        want.sort();
        assert_eq!(s.listing(), want);

        assert_eq!(text(&filed), "a later run");
        let journals = runs::journals(&s.home, "web");
        assert_eq!(text(journals.join("web-main.2.md")), "main did x");
        assert_eq!(text(journals.join("web-gone.md")), "gone did y");
        assert_eq!(text(&counts), "{\"n\":1}\n{\"n\":2}\n");
        assert_eq!(
            text(runs::telemetry(&s.home, "web", "web-gone")),
            "{\"n\":9}\n"
        );
        assert_eq!(
            text(runs::destroyed(&s.home, "web")),
            "{\"name\":\"web-old\"}\n"
        );
        assert_eq!(
            text(runs::handoffs(&s.home, "web").join("web-gone.md")),
            "carry on"
        );
        assert!(runs::imports(&s.home, "web")
            .join("20260101T000000Z-web-gone.json")
            .is_file());
        assert_eq!(text(report("web-main", TURN)), "turn");
        assert_eq!(text(report("web-main", TURN_STARTED)), "1700000000");
        let counted = report("web-main", &format!("{TELEMETRY_COUNTED}123"));
        assert_eq!(text(counted), "40");
        assert!(!box_reports_dir("web-gone").exists());

        assert_eq!(s.clear(), Cleared::default(), "a second start did more");
    }

    /// **What the move cannot read or did not make, it leaves and says, and it follows no link**
    /// (SKEIN-1083).
    ///
    /// **What would make it fail**: a registry that does not parse removed as if it were empty; a
    /// file nobody's script named removed with its directory; a linked `journals/` or a linked
    /// journal read through, which takes the file out of the directory it points at.
    #[test]
    fn what_the_move_cannot_read_or_did_not_make_is_left_and_said() {
        let _g = crate::testutil::env_lock();
        let s = Scratch::new();
        let elsewhere = s.home.join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("boot")).unwrap();
        for file in ["web-main.md", "web-main.jsonl", "boot/web-main.json"] {
            std::fs::write(elsewhere.join(file), "not the store's").unwrap();
        }
        s.put("sandboxes.json", "{ torn");
        s.put("telemetry/notes.txt", "mine");
        std::os::unix::fs::symlink(&elsewhere, s.store.join("journals")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, s.store.join("skein")).unwrap();
        std::os::unix::fs::symlink(
            elsewhere.join("web-main.jsonl"),
            s.store.join("telemetry/web-main.jsonl"),
        )
        .unwrap();
        let before = s.listing();

        let did = s.clear();
        assert_eq!(did.moved, 0, "{did:?}");
        assert_eq!(s.listing(), before);
        for file in ["web-main.md", "web-main.jsonl", "boot/web-main.json"] {
            assert_eq!(text(elsewhere.join(file)), "not the store's", "{file}");
        }
        for what in ["sandboxes.json", "telemetry", "journals"] {
            assert!(
                did.left.iter().any(|l| l.contains(what)),
                "nothing said {what} was left: {:?}",
                did.left
            );
        }
    }

    /// **Each stop files the run so far: token counts added to the last stop's and taken out of the
    /// reports, the journal in place of the last one** (SKEIN-1083).
    ///
    /// **What would make it fail**: counts left in the reports (the next stop files them twice);
    /// counts written over rather than added to; the journal appended; a file or directory made for
    /// a box that wrote nothing.
    #[test]
    fn each_stop_files_the_run_so_far_once() {
        use crate::state::runs;
        let _g = crate::testutil::env_lock();
        let s = Scratch::new();
        let name = Name::new("web-main").unwrap();
        std::fs::create_dir_all(box_reports_dir("web-main")).unwrap();
        file_run(&s.home, "web", &name).unwrap();
        assert!(!runs::dir(&s.home, "web").exists());

        for (counts, journal) in [("1\n", "one"), ("2\n", "one, two")] {
            std::fs::write(report("web-main", TELEMETRY), counts).unwrap();
            std::fs::write(report("web-main", JOURNAL_WHOLE), journal).unwrap();
            file_run(&s.home, "web", &name).unwrap();
            // A second stop with no turn between them.
            file_run(&s.home, "web", &name).unwrap();
            assert!(!report("web-main", TELEMETRY).exists());
        }
        assert_eq!(text(runs::telemetry(&s.home, "web", "web-main")), "1\n2\n");
        assert_eq!(text(runs::journal(&s.home, "web", "web-main")), "one, two");
    }
}

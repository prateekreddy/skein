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
//! and it decides only what the board shows. Their one reader for that is
//! `signals::Reports`.

use crate::boxfile::{between, Beneath};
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
/// `diff::reported`; SKEIN-1948).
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

/// **Whether `file` of a box's reports goes with the box when it moves to another fleet or machine,
/// and how large it may be**: `None` for one that stays.
///
/// What goes is the box's history: its last words and its task, its heartbeat, its diff badge, its
/// journal, the token counts not yet filed, and how far into each transcript they go, without
/// which its next turn there is counted from the transcript's first line. Every other name stays:
/// what says how the box is now (its turn, its engine, its launch, its registry entry with when it
/// last spoke, its boot) is about its run here, and its first start there writes it again.
///
/// The cap is the one [`file_run`] and the readers in `signals` hold each file to.
pub fn travels(file: &str) -> Option<u64> {
    match file {
        JOURNAL_WHOLE | TELEMETRY => Some(RUN_CAP),
        SESSION | TASK | HOOK_LOG | DIFF | JOURNAL => Some(crate::boxfile::SIGNAL_CAP),
        _ if is_count(file) => Some(crate::boxfile::SIGNAL_CAP),
        _ => None,
    }
}

/// Whether `file` says how much of one transcript is counted ([`TELEMETRY_COUNTED`]).
fn is_count(file: &str) -> bool {
    file.strip_prefix(TELEMETRY_COUNTED)
        .is_some_and(|key| !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit()))
}

/// Leave box `name`'s counts beside its filed tokens (`state::runs::counted`), for [`take_counts`]
/// on whichever fleet runs the box next.
fn leave_counts(home: &Path, repo: &str, name: &Name, own: &Beneath) -> std::io::Result<()> {
    let to = crate::state::runs::counted(home, repo, name.as_str());
    std::fs::create_dir_all(&to)?;
    raise_counts(own, &Beneath::root(&to)?)
}

/// **Go on counting box `name`'s tokens from where the last fleet to file them left off**
/// (SKEIN-2053, SKEIN-2060). The transcripts are on the volume and a box's own counts are on its
/// fleet's disk, so on a fleet that takes the volume, however it takes it, the box's next turn
/// would count again every turn it took elsewhere. Called before the box runs.
pub fn take_counts(home: &Path, repo: &str, name: &Name) -> std::io::Result<()> {
    let left = match Beneath::root(&crate::state::runs::counted(home, repo, name.as_str())) {
        Ok(left) => left,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    // Not there yet on a fleet the box has not run on; the box's start makes it otherwise.
    let own = box_reports_dir(name.as_str());
    std::fs::create_dir_all(&own)?;
    raise_counts(&left, &Beneath::root(&own)?)
}

/// Raise each count in `to` to the one in `from`, and never lower one.
fn raise_counts(from: &Beneath, to: &Beneath) -> std::io::Result<()> {
    // One that is missing or no number is none counted, as `probe/box-token-usage.sh` reads it.
    let count = |dir: &Beneath, file: &str| -> std::io::Result<u64> {
        if !dir.has(file) {
            return Ok(0);
        }
        let read = dir.read(file, crate::boxfile::SIGNAL_CAP)?;
        Ok(read
            .and_then(|(bytes, _)| String::from_utf8(bytes).ok())
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0))
    };
    for (file, _) in from.entries()? {
        if !is_count(&file) {
            continue;
        }
        let counted = count(from, &file)?;
        if counted > count(to, &file)? {
            to.put(&file, counted.to_string().as_bytes(), None)?;
        }
    }
    Ok(())
}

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
/// How far its tokens were counted is left beside them ([`leave_counts`]), so the counts on the
/// volume are of the tokens on the volume.
///
/// Both are the box's own to write, so they are opened as such ([`Held::take`]: no link, no FIFO).
/// What cannot be filed stays in the reports, and the answer says which and why.
pub fn file_run(home: &Path, repo: &str, name: &Name) -> Result<(), String> {
    use crate::state::runs;
    let shown = box_reports_dir(name.as_str());
    let Ok(dir) = Beneath::root(&shown) else {
        // No reports: a box whose launcher made it none.
        return Ok(());
    };
    let own = Held { dir, shown };
    let files = own.dir.entries();
    let files = files.map_err(|e| format!("{}: {e}", own.shown.display()))?;
    let has_counts = files.iter().any(|(file, _)| is_count(file));
    if !own.dir.has(TELEMETRY) && !own.dir.has(JOURNAL_WHOLE) && !has_counts {
        return Ok(());
    }
    crate::state::locks::hold(&crate::state::locks::runs(home, repo), || {
        let mut trouble = Vec::new();
        // Tokens that cannot be filed leave no count, or the next fleet would skip their turns.
        if own.dir.has(TELEMETRY) {
            let to = runs::telemetry(home, repo, name.as_str());
            let filed = (own.take(TELEMETRY))
                .and_then(|taken| append(&to, &taken.bytes).and_then(|()| own.drop(&taken)));
            if let Err(e) = filed {
                let from = own.shown.join(TELEMETRY);
                trouble.push(format!("its token counts, {}: {e}", from.display()));
            }
        }
        if has_counts && trouble.is_empty() {
            if let Err(e) = leave_counts(home, repo, name, &own.dir) {
                trouble.push(format!("how far its tokens were counted: {e}"));
            }
        }
        if own.dir.has(JOURNAL_WHOLE) {
            let to = runs::journal(home, repo, name.as_str());
            let filed = (own.take(JOURNAL_WHOLE).map_err(|e| e.to_string())).and_then(|taken| {
                let dir = runs::journals(home, repo);
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                crate::util::write_atomic(&to, &dir, &taken.bytes)
            });
            if let Err(e) = filed {
                let from = own.shown.join(JOURNAL_WHOLE);
                trouble.push(format!("its journal, {}: {e}", from.display()));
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
        append(&to, text.as_bytes()).map_err(|e| format!("{}: {e}", to.display()))
    })
}

/// Append `what` to `to`, a file in skein's home, made with its directory if missing, and all of it
/// or none: `to` is cut back to what it was when the write fails partway, so a second try does not
/// repeat a half. `what` is lines, and a last one without its end is given one, so what is appended
/// next starts a line of its own.
fn append(to: &Path, what: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut out = std::fs::File::options()
        .create(true)
        .append(true)
        .open(to)?;
    let before = out.metadata()?.len();
    let end: &[u8] = match what.last() {
        None | Some(b'\n') => b"",
        Some(_) => b"\n",
    };
    let wrote = (out.write_all(what))
        .and_then(|()| out.write_all(end))
        .and_then(|()| out.sync_all());
    if wrote.is_err() {
        let _ = out.set_len(before);
    }
    wrote
}

/// A directory a box can write, held open ([`Beneath`]), and its path, which is for saying where
/// something is and never for reaching it.
struct Held {
    dir: Beneath,
    shown: PathBuf,
}

/// A plain file as it was read, and which file that was.
struct Taken {
    name: String,
    bytes: Vec<u8>,
    meta: std::fs::Metadata,
}

impl Held {
    /// `<this>/<kind>`, one name at a time and through no link. `None` when it is not there.
    fn below(&self, kind: &str) -> std::io::Result<Option<Held>> {
        let mut at = self.dir.dir(".", false)?;
        for part in kind.split('/') {
            at = match at.dir(part, false) {
                Ok(next) => next,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e),
            };
        }
        Ok(Some(Held {
            dir: at,
            shown: self.shown.join(kind),
        }))
    }

    /// The names of the plain files directly here.
    fn files(&self) -> Vec<String> {
        let found = self.dir.entries().unwrap_or_default();
        between("listed", &self.shown);
        let plain = found.into_iter().filter(|(_, plain)| *plain);
        plain.map(|(name, _)| name).collect()
    }

    /// Read `file` whole, by the one descriptor that says it is a plain file and how big: no link
    /// is followed and no FIFO waited on. Refused over [`RUN_CAP`], and when it changed while it
    /// was read, which is a box still writing it.
    fn take(&self, file: &str) -> std::io::Result<Taken> {
        use std::io::{Error, Read as _};
        between("reading", &self.shown.join(file));
        let (mut open, meta) = self.dir.open_regular(file)?;
        if meta.len() > RUN_CAP {
            return Err(Error::other(format!("it is larger than {RUN_CAP} bytes")));
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        (&mut open).take(RUN_CAP + 1).read_to_end(&mut bytes)?;
        let after = open.metadata()?;
        if bytes.len() as u64 != meta.len()
            || after.len() != meta.len()
            || after.modified()? != meta.modified()?
        {
            return Err(Error::other("it changed while it was read"));
        }
        Ok(Taken {
            name: file.to_string(),
            bytes,
            meta,
        })
    }

    /// Remove what [`Held::take`] read, unless its name is something else's by now.
    // `stat`'s fields are not the same width on every platform.
    #[allow(clippy::unnecessary_cast)]
    fn drop(&self, taken: &Taken) -> std::io::Result<()> {
        use std::os::unix::fs::MetadataExt;
        between("removing", &self.shown.join(&taken.name));
        let now = self.dir.stat(&taken.name)?;
        if (now.st_dev as u64, now.st_ino as u64) != (taken.meta.dev(), taken.meta.ino()) {
            return Err(std::io::Error::other("another file has its name now"));
        }
        self.dir.unlink(&taken.name)
    }

    /// Remove `file`, whatever has the name: only the name goes, never what a link leads to.
    fn remove(&self, file: &str, left: &mut Vec<String>) {
        between("removing", &self.shown.join(file));
        if let Err(e) = self.dir.unlink(file) {
            let path = self.shown.join(file);
            left.push(format!("{} could not be removed: {e}", path.display()));
        }
    }

    /// Leave `file`, which is about a box of another repo, and say so.
    fn leave(&self, file: &str, done: &mut Cleared) {
        done.left.push(format!(
            "{} is about a box of another repo, so it stays",
            self.shown.join(file).display()
        ));
    }

    /// Say whether `file` moved.
    fn moved(&self, file: &str, how: std::io::Result<()>, done: &mut Cleared) {
        match how {
            Ok(()) => done.moved += 1,
            Err(e) => {
                let path = self.shown.join(file);
                let said = format!("{} could not be moved: {e}", path.display());
                done.left.push(said);
            }
        }
    }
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
    // The removed Codex runtime's own counters (SKEIN-1511).
    (
        "telemetry/.codex-turn",
        &[
            (".offset.json", Old::Dead),
            (".tools", Old::Dead),
            (".tools.lock", Old::Dead),
        ],
    ),
];

/// The start of the temporary names each script gave a file it was still writing, in [`OLD_PLACES`]'
/// directories and at the top of the store: what a script killed halfway left.
const OLD_TEMPORARY: &[&str] = &[".st.", ".pane.", ".ss.", ".tk.", ".sbxreg.", ".codex-off."];

/// The box a store's file is named for, as [`clear_stores`] treats what the file says.
enum Whose {
    /// A box of the repo whose store this is.
    Own,
    /// A box of another repo.
    Anothers,
    /// No box that is here.
    Nobodys,
}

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
///   departed box would bring it back. Only out of the store its own repo keeps (`own`): any
///   other is written by another repo's boxes, and what it says of this one stays there and is said.
/// * **What outlives a box** (`journals/`, `telemetry/`, `handoffs/`, `skein/imports/`,
///   `history.jsonl`) moves into the
///   repo's `state::runs`, whoever's it is.
/// * **What nothing reads any more** is removed: `sandboxes.json`, whose entries each box keeps in
///   its own reports, and the locks and temporary files beside it.
///
/// Then each directory it emptied is removed. Everything else in the store is somebody's, and is
/// not touched: a file here goes only by a name skein's scripts gave it, a link is never followed,
/// and a file that cannot be moved or read is left and said.
///
/// **The boxes may be running, and each can write its store and its reports while this runs outside
/// them all.** So every directory is held open and every file reached from it ([`Held`]), and what
/// moves is the bytes of the one descriptor that was checked, written to a new file: a directory or
/// a file a box swaps for a link at any moment is refused, and a box still holding the old file
/// open has no hand on the new one.
///
/// A box started before the update that brought this has the scripts' new copies already, since it
/// runs them from skein's installed plugin, which a server start rewrites in place. A script it
/// was in the middle of may leave one more file here, for the next start.
pub fn clear_stores(
    home: &Path,
    stores: &[(String, PathBuf)],
    placed: impl Fn(&str) -> bool,
    own: impl Fn(&str, &Path) -> bool,
) -> Cleared {
    let mut done = Cleared::default();
    let mut departed = std::collections::BTreeSet::new();
    for (repo, path) in stores {
        let whose = |name: &str| match (placed(name), own(name, path)) {
            (false, _) => Whose::Nobodys,
            (true, true) => Whose::Own,
            (true, false) => Whose::Anothers,
        };
        let store = match Beneath::root(path) {
            Ok(dir) => Held {
                dir,
                shown: path.clone(),
            },
            Err(e) => {
                let said = format!("{} could not be opened as a store: {e}", path.display());
                done.left.push(said);
                continue;
            }
        };
        clear_reports(&store, &whose, &mut departed, &mut done);
        clear_counted(&store, &whose, &mut done);
        clear_runs(home, repo, &store, &mut done);
        clear_registry(home, repo, &store, &mut done);
        // Deepest first: `telemetry/` holds three of these.
        for dir in [
            "telemetry/.codex-turn",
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
            remove_emptied(&store, dir, &mut done.left);
        }
    }
    if let Ok(reports) = Beneath::root(Path::new(&reports_dir())) {
        for name in departed {
            // A directory an earlier start made for a departed box and then could not fill. Never a
            // link, and only an empty one.
            let _ = reports.rmdir(name.as_str());
        }
    }
    done
}

/// The plain files directly in `<store>/<kind>`, and that directory held open. None when it is not
/// there or any part of `kind` is a link: what is behind one is not the store's
/// ([`remove_emptied`] says so).
fn files_in(store: &Held, kind: &str) -> Option<(Held, Vec<String>)> {
    let dir = store.below(kind).ok().flatten()?;
    let files = dir.files();
    Some((dir, files))
}

/// The box a file is about and what follows its name, by the longest of `ends` the name has.
fn box_of<'a, T: Copy>(file: &str, ends: &'a [(&'a str, T)]) -> Option<(Name, T)> {
    let (end, what) = ends
        .iter()
        .filter(|(end, _)| file.ends_with(end))
        .max_by_key(|(end, _)| end.len())?;
    Some((Name::new(file.strip_suffix(end)?)?, *what))
}

fn is_temporary(file: &str) -> bool {
    OLD_TEMPORARY.iter().any(|start| file.starts_with(start))
}

/// [`OLD_PLACES`], for one store.
fn clear_reports(
    store: &Held,
    whose: &impl Fn(&str) -> Whose,
    departed: &mut std::collections::BTreeSet<Name>,
    done: &mut Cleared,
) {
    for (kind, ends) in OLD_PLACES {
        let Some((dir, files)) = files_in(store, kind) else {
            continue;
        };
        for file in files {
            if is_temporary(&file) {
                dir.remove(&file, &mut done.left);
                continue;
            }
            let Some((name, what)) = box_of(&file, ends) else {
                continue;
            };
            match what {
                Old::Report(report) => match whose(name.as_str()) {
                    Whose::Own => {
                        dir.moved(&file, carry_one(&dir, &file, name.as_str(), report), done);
                    }
                    Whose::Anothers => dir.leave(&file, done),
                    Whose::Nobodys => {
                        dir.remove(&file, &mut done.left);
                        departed.insert(name);
                    }
                },
                Old::Dead => dir.remove(&file, &mut done.left),
            }
        }
    }
}

/// How far into each transcript a box's token counts go: `telemetry/.offsets/<box>.<checksum>`, one
/// file per transcript, moved into the box's reports so its next turn is counted from there and not
/// from the transcript's first line.
fn clear_counted(store: &Held, whose: &impl Fn(&str) -> Whose, done: &mut Cleared) {
    let Some((dir, files)) = files_in(store, "telemetry/.offsets") else {
        return;
    };
    for file in files {
        let Some((name, key)) = file.rsplit_once('.').and_then(|(name, key)| {
            let digits = !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit());
            digits.then_some(())?;
            Some((Name::new(name)?, key))
        }) else {
            continue;
        };
        let to = format!("{TELEMETRY_COUNTED}{key}");
        match whose(name.as_str()) {
            Whose::Own => dir.moved(&file, carry_one(&dir, &file, name.as_str(), &to), done),
            Whose::Anothers => dir.leave(&file, done),
            Whose::Nobodys => dir.remove(&file, &mut done.left),
        }
    }
}

/// What outlives its box, from one store into its repo's `state::runs`.
fn clear_runs(home: &Path, repo: &str, store: &Held, done: &mut Cleared) {
    use crate::state::runs;
    let kinds = ["journals", "telemetry", "handoffs", "skein/imports"];
    let kinds = kinds.map(|kind| files_in(store, kind).filter(|(_, files)| !files.is_empty()));
    if kinds.iter().all(|kind| kind.is_none()) {
        return;
    }
    let [journals, telemetry, handoffs, imports] = &kinds;
    // Under the lock a stop files under, so a box stopped now and this do not write one file at once.
    let filed = crate::state::locks::hold(&crate::state::locks::runs(home, repo), || {
        for (dir, file) in each(journals) {
            if file.ends_with(".md.tmp") {
                dir.remove(file, &mut done.left);
            } else if box_of(file, &[(".md", ())]).is_some() {
                dir.moved(file, keep(dir, file, &runs::journals(home, repo)), done);
            }
        }
        for (dir, file) in each(telemetry) {
            if let Some((name, ())) = box_of(file, &[(".jsonl", ())]) {
                let to = runs::telemetry(home, repo, name.as_str());
                dir.moved(file, append_kept(dir, file, &to), done);
            }
        }
        for (dir, file) in each(handoffs) {
            if file.ends_with(".md") {
                dir.moved(file, keep(dir, file, &runs::handoffs(home, repo)), done);
            }
        }
        for (dir, file) in each(imports) {
            if file.ends_with(".json") {
                dir.moved(file, keep(dir, file, &runs::imports(home, repo)), done);
            }
        }
        Ok(())
    });
    if let Err(e) = filed {
        done.left.push(format!(
            "{}: its boxes' journals, token counts, hand-off briefs and import receipts were left there: {e}",
            store.shown.display()
        ));
    }
}

fn each(kind: &Option<(Held, Vec<String>)>) -> impl Iterator<Item = (&Held, &String)> {
    kind.iter()
        .flat_map(|(dir, files)| files.iter().map(move |file| (dir, file)))
}

/// Move `file` into skein's own directory `to`, or beside a file already there under the next free
/// name (`web-a.2.md`), so nothing a later run filed is written over. One already there with the
/// same bytes is this one, from a start that stopped before it removed the store's.
fn keep(from: &Held, file: &str, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    let into = Beneath::root(to)?;
    let taken = from.take(file)?;
    let (stem, end) = file.rsplit_once('.').unwrap_or((file, ""));
    for n in 1.. {
        let name = match n {
            1 => file.to_string(),
            n => format!("{stem}.{n}.{end}"),
        };
        if !into.has(&name) {
            place_new(&taken, &into, &name)?;
            break;
        }
        if crate::boxfile::read(&to.join(&name), RUN_CAP).is_ok_and(|b| b == taken.bytes) {
            break;
        }
    }
    from.drop(&taken)
}

/// Move the lines of `file` to the end of skein's own `to`. Lines already there, at its end, are
/// these, from a start that stopped before it removed the store's.
fn append_kept(from: &Held, file: &str, to: &Path) -> std::io::Result<()> {
    let taken = from.take(file)?;
    let there = |kept: Vec<u8>| {
        let lines = |b: &[u8]| b.strip_suffix(b"\n").unwrap_or(b).to_vec();
        lines(&kept).ends_with(&lines(&taken.bytes))
    };
    if !std::fs::read(to).is_ok_and(there) {
        append(to, &taken.bytes)?;
    }
    from.drop(&taken)
}

/// The store's own registry of its boxes, and what sat beside it. One that does not read as JSON is
/// left and said: skein did not write it so.
fn clear_registry(home: &Path, repo: &str, store: &Held, done: &mut Cleared) {
    for file in store.files() {
        match file.as_str() {
            "sandboxes.json" => {
                let gone = store.take(&file).and_then(|taken| {
                    serde_json::from_slice::<serde_json::Value>(&taken.bytes)?;
                    store.drop(&taken)
                });
                if let Err(e) = gone {
                    done.left.push(format!(
                        "{} is not a list of boxes skein can read, so it was not removed: {e}. \
                         Nothing reads it: delete it if it holds nothing of yours",
                        store.shown.join(&file).display()
                    ));
                }
            }
            "history.jsonl" => {
                let to = crate::state::runs::destroyed(home, repo);
                let lock = crate::state::locks::runs(home, repo);
                let moved = crate::state::locks::hold(&lock, || {
                    append_kept(store, &file, &to).map_err(|e| e.to_string())
                });
                store.moved(&file, moved.map_err(std::io::Error::other), done);
            }
            ".sandboxes.lock" | ".settings.json.lock" => store.remove(&file, &mut done.left),
            _ if is_temporary(&file) => store.remove(&file, &mut done.left),
            _ => {}
        }
    }
}

/// Remove `<store>/<kind>` when nothing is left in it but a Finder's `.DS_Store`, and say so when
/// something is. Never through a link.
fn remove_emptied(store: &Held, kind: &str, left: &mut Vec<String>) {
    let shown = store.shown.join(kind);
    let (above, last) = match kind.rsplit_once('/') {
        Some((above, last)) => (store.below(above), last),
        None => (
            store.dir.dir(".", false).map(|dir| {
                let shown = store.shown.clone();
                Some(Held { dir, shown })
            }),
            kind,
        ),
    };
    let held = above.and_then(|above| {
        let Some(above) = above else { return Ok(None) };
        Ok(above.below(last)?.map(|dir| (above, dir)))
    });
    let (above, dir) = match held {
        Ok(Some(held)) => held,
        Ok(None) => return,
        Err(e) => {
            left.push(format!(
                "{} is not a directory skein made, so it was not read: {e}",
                shown.display()
            ));
            return;
        }
    };
    let entries = dir.dir.entries();
    between("emptying", &shown);
    if entries.is_ok_and(|all| all.iter().all(|(name, _)| name == ".DS_Store")) {
        let _ = dir.dir.unlink(".DS_Store");
        if above.dir.rmdir(last).is_ok() {
            return;
        }
    }
    left.push(format!(
        "{} still holds files skein did not name or could not move, so it stays",
        shown.display()
    ));
}

/// Move the old report `from` holds as `file` to `box_name`'s `report`, or remove it when the box
/// already has one there.
fn carry_one(from: &Held, file: &str, box_name: &str, report: &str) -> std::io::Result<()> {
    let taken = from.take(file)?;
    std::fs::create_dir_all(reports_dir())?;
    let reports = Beneath::root(Path::new(&reports_dir()))?;
    let made = !reports.has(box_name);
    let own = reports.dir(box_name, true)?;
    between("placing", &box_reports_dir(box_name).join(report));
    let placed = match own.has(report) {
        true => Ok(()),
        false => place_new(&taken, &own, report),
    };
    if placed.is_err() && made {
        // Made for this file alone: an empty directory is not left behind for it.
        let _ = reports.rmdir(box_name);
    }
    placed?;
    from.drop(&taken)
}

/// Write what was taken as the new file `name` in `into`, with its mode and modification time:
/// under a temporary name first, read back and compared, and given its name without replacing a
/// file the box put there meanwhile.
fn place_new(taken: &Taken, into: &Beneath, name: &str) -> std::io::Result<()> {
    use std::io::{Read as _, Seek as _, Write as _};
    use std::os::unix::fs::PermissionsExt;
    let temp = format!(".{name}.carry");
    let _ = into.unlink(&temp);
    let mut file = into.create_new(&temp)?;
    let placed = (|| {
        file.write_all(&taken.bytes)?;
        file.sync_all()?;
        file.rewind()?;
        let mut back = Vec::with_capacity(taken.bytes.len());
        file.read_to_end(&mut back)?;
        if back != taken.bytes {
            return Err(std::io::Error::other("the copy is not the file"));
        }
        let mode = taken.meta.permissions().mode() & 0o777;
        file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        file.set_modified(taken.meta.modified()?)?;
        into.link(&temp, name)
    })();
    let _ = into.unlink(&temp);
    placed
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
            clear_stores(
                &root.join("home"),
                &[("web".into(), store.clone())],
                |_| true,
                |_, _| true,
            )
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
            clear_stores(
                &root.join("home"),
                &[("web".into(), store)],
                |_| true,
                |_, _| true
            ),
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
            clear_stores(
                &root.join("home"),
                &[("web".into(), store.clone())],
                placed,
                |_, _| true
            ),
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
            clear_stores(
                &self.home,
                &[("web".into(), self.store.clone())],
                |name| name == "web-main",
                |_, _| true,
            )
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
            ("telemetry/.codex-turn/web-main.offset.json", "{}"),
            ("telemetry/.codex-turn/web-main.tools", "Bash"),
            ("telemetry/.codex-turn/web-main.tools.lock", ""),
            ("telemetry/.codex-turn/.codex-off.a1b2c3", "{}"),
            // A script stopped mid-write left its last line without an end.
            ("telemetry/web-torn.jsonl", "{\"n\":5}"),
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
            text(runs::telemetry(&s.home, "web", "web-torn")),
            "{\"n\":5}\n",
            "the next line appended would run into this one"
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
    /// a box that wrote nothing; a count left on the volume for tokens that could not be filed, which
    /// the next fleet to run the box would then skip (SKEIN-2060).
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

        let count = format!("{TELEMETRY_COUNTED}7");
        let left = runs::counted(&s.home, "web", "web-main").join(&count);
        std::fs::write(report("web-main", &count), "3").unwrap();
        // Not a file, so it cannot be filed.
        std::fs::create_dir(report("web-main", TELEMETRY)).unwrap();
        file_run(&s.home, "web", &name).unwrap_err();
        assert!(!left.exists(), "a count was left for tokens not filed");
        std::fs::remove_dir(report("web-main", TELEMETRY)).unwrap();
        file_run(&s.home, "web", &name).unwrap();
        assert_eq!(text(left), "3");
    }

    /// One of every kind of file the move acts on, and the directories they are in.
    const SWAPPED: [&str; 13] = [
        "status/web-main.json",
        "status/web-gone.json",
        "status/web-main.pane.json",
        "sessions/web-main.json",
        "journals/web-main.md",
        "telemetry/web-main.jsonl",
        "telemetry/.codex-turn/web-main.tools",
        "telemetry/.offsets/web-main.123",
        "telemetry/.turn-start/web-main",
        "handoffs/web-gone.md",
        "skein/imports/x-web-main.json",
        "sandboxes.json",
        "history.jsonl",
    ];

    /// **A box that swaps a directory or a file for a link between skein's look and its act moves
    /// and removes nothing outside its store, and brings nothing in** (SKEIN-1083). The swap is made
    /// by [`between`], at every step of every kind, one run each, so no timing is involved.
    ///
    /// `outside` has a file of every name the move acts on, as a skein home the box cannot read
    /// might. Each run swaps one thing at one step: the directory the step is in for a link to the
    /// same one outside; or the file for a link to the one outside, or for a FIFO, which would hang
    /// a start that waited on it; or the box's own reports directory for a link to one outside.
    ///
    /// **What would make it fail**: any directory walked to again by its path after it was looked
    /// at (the file outside is moved or removed, or a report is written there), a file opened
    /// through a link (`outside` turns up under the home or in the reports), or an open that waits
    /// on a FIFO.
    #[test]
    fn a_swap_between_the_look_and_the_act_reaches_nothing_outside_the_store() {
        let _g = crate::testutil::env_lock();
        let (mut runs, mut swapped) = (0, std::collections::BTreeSet::new());
        for how in ["directory", "file", "fifo", "reports"] {
            for stage in ["listed", "reading", "removing", "emptying", "placing"] {
                for target in SWAPPED {
                    let s = Scratch::new();
                    let outside = s._dir.join("outside");
                    for rel in SWAPPED {
                        s.put(rel, "{}");
                        let at = outside.join("store").join(rel);
                        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                        std::fs::write(at.with_file_name(".DS_Store"), "outside").unwrap();
                        std::fs::write(at, "\"outside\"").unwrap();
                    }
                    // Empty, as a directory an `rmdir` would take is.
                    std::fs::create_dir_all(outside.join("reports")).unwrap();
                    let before = crate::boxfile::swap::tree(&outside);

                    let (store, out) = (s.store.clone(), outside.clone());
                    let hit = std::rc::Rc::new(std::cell::Cell::new(false));
                    let did = hit.clone();
                    let file = store.join(target);
                    let dir = file.parent().unwrap().to_path_buf();
                    // What is swapped, and what for. A box cannot swap the store itself.
                    let (from, to) = match how {
                        "directory" => {
                            let rel = dir.strip_prefix(&store).unwrap();
                            (dir.clone(), out.join("store").join(rel))
                        }
                        "reports" => (box_reports_dir("web-main"), out.join("reports")),
                        _ => (file.clone(), out.join("store").join(target)),
                    };
                    let swapping = crate::boxfile::swap::Swapping::with(move |now, path| {
                        let about = match how {
                            "reports" => path.starts_with(&from),
                            _ => path == file || path == dir,
                        };
                        if now == stage && about && from != store && !did.get() {
                            did.set(true);
                            // Aside and not removed, as a box would keep it.
                            let aside = store.join("aside");
                            std::fs::create_dir_all(&aside).unwrap();
                            let _ = std::fs::rename(&from, aside.join("was"));
                            match how {
                                "fifo" => crate::boxfile::plant_fifo(&from),
                                _ => std::os::unix::fs::symlink(&to, &from).unwrap(),
                            }
                        }
                    });
                    s.clear();
                    drop(swapping);
                    let which = format!("{how} of {target} swapped when {stage}");
                    if !hit.get() {
                        continue;
                    }
                    runs += 1;
                    swapped.insert((how, stage));
                    assert_eq!(
                        crate::boxfile::swap::tree(&outside),
                        before,
                        "{which}: something outside changed"
                    );
                    let fleet = PathBuf::from(reports_dir());
                    let kept = crate::state::runs::dir(&s.home, "web");
                    for dir in [&fleet, &kept].into_iter().filter(|d| d.exists()) {
                        for (path, body) in crate::boxfile::swap::tree(dir) {
                            let planted = path == box_reports_dir("web-main") && how == "reports";
                            assert!(
                                planted || !body.contains("outside"),
                                "{which}: {} holds what was outside: {body}",
                                path.display()
                            );
                        }
                    }
                }
            }
        }
        // The swaps this is about were made, and not passed over by a hook that never ran.
        for want in [
            ("directory", "listed"),
            ("directory", "reading"),
            ("directory", "removing"),
            ("directory", "emptying"),
            ("file", "listed"),
            ("file", "reading"),
            ("file", "removing"),
            ("fifo", "reading"),
            ("reports", "placing"),
        ] {
            assert!(swapped.contains(&want), "{want:?} was never swapped");
        }
        assert!(runs > 60, "only {runs} swaps were made");
    }

    /// **A start that stopped after it kept a file and before it removed the store's keeps it once**
    /// (SKEIN-1083).
    ///
    /// **What would make it fail**: the comparison in [`keep`] gone (`web-gone.2.md` appears), or
    /// the one in [`append_kept`] (the lines are there twice).
    #[test]
    fn a_move_cut_short_is_finished_and_not_done_twice() {
        use crate::state::runs;
        let _g = crate::testutil::env_lock();
        let s = Scratch::new();
        for _ in 0..2 {
            s.put("journals/web-gone.md", "did y");
            s.put("telemetry/web-gone.jsonl", "1\n");
            assert_eq!(s.clear().left, Vec::<String>::new());
        }
        let journals: Vec<_> = std::fs::read_dir(runs::journals(&s.home, "web"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(journals, ["web-gone.md"]);
        assert_eq!(text(runs::telemetry(&s.home, "web", "web-gone")), "1\n");
    }

    /// **A box's reports are carried out of its own repo's store alone, into its own folder**
    /// (SKEIN-2039): the store of `web` holds a file of each kind named for a box of `api`.
    ///
    /// **What would make it fail**: the box taken from the file's name alone (`api-main` has a
    /// report `web`'s store gave it).
    #[test]
    fn a_report_is_carried_only_out_of_the_store_of_its_boxs_own_repo() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        pins.set("SKEIN_HOME", dir.join("home"));
        let store = |id: &str| dir.join(id).join("store");
        let repos: Vec<crate::repos::Repo> = (["web", "api"].iter())
            .map(|id| crate::repos::Repo {
                id: (*id).into(),
                store: store(id).display().to_string(),
                ..Default::default()
            })
            .collect();
        for id in ["web", "api"] {
            std::fs::create_dir_all(store(id)).unwrap();
        }
        crate::repos::save_repos(&repos).unwrap();
        let put = |id: &str, rel: &str| {
            let at = store(id).join(rel);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, format!("{{\"by\":\"{id}\"}}")).unwrap();
        };
        let others = [
            "status/api-main.json",
            "sessions/api-main.json",
            "telemetry/.offsets/api-main.1234",
        ];
        for rel in others {
            put("web", rel);
        }
        put("api", "status/api-main.json");

        let done = crate::probes::clear_stores(|_| true);
        assert_eq!(done.moved, 1, "{done:?}");
        let said = done.left.iter().filter(|s| s.contains("another repo"));
        assert_eq!(said.count(), others.len(), "{done:?}");
        for rel in others {
            assert!(store("web").join(rel).exists(), "{rel} was taken");
        }
        assert_eq!(
            std::fs::read_to_string(report("api-main", TURN)).unwrap(),
            "{\"by\":\"api\"}"
        );
        assert!(!store("api").join("status/api-main.json").exists());
        let has = std::fs::read_dir(box_reports_dir("api-main")).unwrap();
        assert_eq!(
            has.count(),
            1,
            "another repo's store gave this box a report"
        );
    }

    /// **A report is carried into a new file in its box's own folder, and through no link**
    /// (SKEIN-2039): with a link where the folder is, or at a name in it, what is beside it stays
    /// as it was.
    ///
    /// **What would make it fail**: the folder opened through a link, or a name in it written
    /// through one.
    #[test]
    fn a_carried_report_is_a_new_file_in_its_boxs_own_folder() {
        use std::os::unix::fs::symlink;
        for linked in ["", TURN, ".turn.json.carry"] {
            let _g = crate::testutil::env_lock();
            let dir = crate::testutil::tempdir();
            let mut pins = crate::testutil::env_pins();
            pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
            pins.set("SKEIN_HOME", dir.join("home"));
            let (store, beside) = (dir.join("store"), dir.join("beside"));
            crate::testutil::register_store(&store, &["web"]);
            std::fs::create_dir_all(store.join("status")).unwrap();
            std::fs::write(store.join("status/web-main.json"), "{}").unwrap();
            std::fs::create_dir_all(&beside).unwrap();
            std::fs::write(beside.join("file"), "as it was").unwrap();
            let own = box_reports_dir("web-main");
            std::fs::create_dir_all(own.parent().unwrap()).unwrap();
            if linked.is_empty() {
                symlink(&beside, &own).unwrap();
            } else {
                std::fs::create_dir_all(&own).unwrap();
                symlink(beside.join("file"), own.join(linked)).unwrap();
            }
            let before = crate::boxfile::swap::tree(&beside);
            crate::probes::clear_stores(|_| true);
            assert_eq!(crate::boxfile::swap::tree(&beside), before, "{linked:?}");
        }
    }
}

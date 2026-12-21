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
//! registry entry; and since SKEIN-1954 for its boot report. What a store still takes from a box,
//! skein shows the person none of (`docs/threat-model.md`, the row for `.skein/reports/<box>/`).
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
/// (`probe/box-journal.sh`, `digest::read_journal`; SKEIN-1948). The repo's store keeps its own
/// copy as the repo's record of past runs, which skein does not read.
pub const JOURNAL: &str = "journal.md";
/// Which branch the box is on, where its checkout is and when it last said so, `{branch, dir,
/// lastSeen, started}` (`store/sandbox-bootstrap.sh` at its start, `probe/box-status.sh` at each
/// turn): the box's entry in the registry, `registry::all_sandboxes` (SKEIN-1948). It was the box's
/// key in the store's `sandboxes.json`, which any box of the repo could rewrite.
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

/// Where each report was in the repo's store before SKEIN-1896, as `(kind directory, suffix of
/// the box's name, file now)`: `<store>/<kind>/<box><suffix>` moves to [`report`]`(box, file)`.
const OLD_PLACES: &[(&str, &str, &str)] = &[
    ("status", ".json", TURN),
    ("status", ".agents", SUBAGENTS),
    ("status", ".precompact", PRECOMPACT),
    ("status", ".mod.json", ENGINE),
    ("status", ".agent.json", LAUNCH),
    ("sessions", ".json", SESSION),
    ("tasks", ".json", TASK),
    // SKEIN-1948. The journal is not carried: the store's copy is the repo's record and stays.
    // Nor the store's `sandboxes.json`, whose entries are one file and not one per box; see
    // `registry::all_sandboxes`.
    ("hook-log", ".jsonl", HOOK_LOG),
    ("diffs", ".json", DIFF),
    // SKEIN-1954.
    ("skein/boot", ".json", BOOT),
];

/// **Once, at start: move each report a box filed in one of `stores` into its own directory**
/// (SKEIN-1896, SKEIN-1948, SKEIN-1954); `probes::carry_old_reports` hands it every store skein
/// knows. Each file named in [`OLD_PLACES`] whose name is a box with a placement record (`placed`)
/// moves to that box's directory, made here only when there is a file to carry into it, unless the
/// box has already written one there, which is newer; either way the store's copy is removed
/// ([`carry_one`]). Returns how many moved. A no-op once no store holds one.
///
/// **Only a box with a record**, because a box's reports directory is what says it is a box
/// (`registry::all_sandboxes`: one the launcher started and nothing destroyed). Carrying a departed
/// box's last report would make it a box again, so mail to it reads as delivered rather than gone.
/// Its file stays in the store, where nothing reads it.
///
/// And for such a departed box, a reports directory that holds nothing at all is removed: what an
/// earlier start of this move left when it made the directory and its rename failed across
/// filesystems. Only for a name the stores still hold a report of, so a directory skein cannot
/// attribute to that start is left alone.
///
/// A box started before this keeps writing its reports into the store until it starts again,
/// and nothing reads them there: its row reads `not-reporting` until then.
pub fn carry_old_reports_from(stores: &[PathBuf], placed: impl Fn(&str) -> bool) -> usize {
    let mut moved = 0;
    let mut departed = std::collections::BTreeSet::new();
    for store in stores {
        for (kind, suffix, file) in OLD_PLACES {
            let dir = store.join(kind);
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                // A plain file only: a link in the store is a box's, and could name anything.
                if !entry.file_type().is_ok_and(|t| t.is_file()) {
                    continue;
                }
                let Some(name) = entry.file_name().to_str().and_then(|f| {
                    let stem = f.strip_suffix(suffix)?;
                    // `<box>.json` must not take `<box>.mod.json` as a box named `<box>.mod`.
                    (!stem.contains('.')).then_some(stem)?;
                    Name::new(stem)
                }) else {
                    continue;
                };
                if !placed(name.as_str()) {
                    departed.insert(name);
                    continue;
                }
                moved += usize::from(carry_one(&entry.path(), name.as_str(), file).is_ok());
            }
        }
    }
    for name in departed {
        let dir = box_reports_dir(name.as_str());
        // A real directory only, never through a link; `remove_dir` takes only an empty one.
        if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            let _ = std::fs::remove_dir(&dir);
        }
    }
    moved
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

/// [`carry_one`]'s move, once the box's directory is there.
fn carry_into(from: &Path, to: &Path, dir: &Path, file: &str) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {}
        done => return done,
    }
    let before = std::fs::metadata(from)?;
    let temp = dir.join(format!(".{file}.carry"));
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

        assert_eq!(
            carry_old_reports_from(std::slice::from_ref(&store), |_| true),
            9
        );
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
        assert_eq!(
            carry_old_reports_from(std::slice::from_ref(&store), |_| true),
            0
        );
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
            carry_old_reports_from(std::slice::from_ref(&store), |_| true),
            1,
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

    /// **A departed box's report is not carried, and the empty directory an earlier start left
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
            carry_old_reports_from(std::slice::from_ref(&store), placed),
            1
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
            store.join("status/gone-main.json").is_file(),
            "a departed box's report was taken out of the store"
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
}

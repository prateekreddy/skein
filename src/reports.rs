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

use crate::boxfile::{between, Beneath};
use crate::util::Name;
use std::os::unix::fs::MetadataExt as _;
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
/// What became of the agent's process, written by `probe/box-launch.sh` (`signals::agent_launch`).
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
/// knows. Each file named in [`OLD_PLACES`] whose name is that of a box of the
/// store's own repo (`own`; another repo's boxes write every other store) moves to that box's directory,
/// made here if the box has not started since, unless the box has already written one there,
/// which is newer; either way the store's copy is removed. Returns how many moved. A no-op once no store holds one.
///
/// A box started before this keeps writing its reports into the store until it starts again,
/// and nothing reads them there: its row reads `not-reporting` until then.
pub fn carry_old_reports_from(stores: &[PathBuf], own: impl Fn(&str, &Path) -> bool) -> usize {
    let mut moved = 0;
    for store in stores {
        for (kind, suffix, file) in OLD_PLACES {
            let held = (store.canonicalize().and_then(|at| Beneath::root(&at)))
                .and_then(|at| kind.split('/').try_fold(at, |at, d| at.dir(d, false)));
            let Ok((held, entries)) = held.and_then(|held| held.entries().map(|all| (held, all)))
            else {
                continue;
            };
            for (from, plain) in entries {
                // A plain file only: a link in the store is a box's, and could name anything.
                let Some(name) = from
                    .strip_suffix(suffix)
                    .filter(|_| plain)
                    .and_then(|stem| {
                        // `<box>.json` must not take `<box>.mod.json` as a box named `<box>.mod`.
                        (!stem.contains('.')).then_some(stem)?;
                        Name::new(stem)
                    })
                else {
                    continue;
                };
                if !own(name.as_str(), store) {
                    eprintln!(
                        "skein: {} is about no box of this store's repo, so it stays",
                        store.join(kind).join(&from).display()
                    );
                    continue;
                }
                between("moving", &store.join(kind).join(&from));
                match carry(&held, &from, &box_reports_dir(name.as_str()), file) {
                    Ok(()) => moved += 1,
                    Err(e) => eprintln!(
                        "skein: {} was not moved into its box's reports: {e}",
                        store.join(kind).join(&from).display()
                    ),
                }
            }
        }
    }
    moved
}

/// Put the file `from` of `store` in the box's reports `to` as `file`, with its time, unless one is
/// there already, and then remove it from `store`. Both are directories a box can write, so both
/// are held.
fn carry(store: &Beneath, from: &str, to: &Path, file: &str) -> std::io::Result<()> {
    /// Far past any report; a hook log is the largest, and its script keeps it short.
    const CAP: u64 = 64 << 20;
    std::fs::create_dir_all(to)?;
    let to = Beneath::root(to)?;
    if !to.has(file) {
        let gone = || std::io::Error::from(std::io::ErrorKind::NotFound);
        let (bytes, meta) = store.read(from, CAP)?.ok_or_else(gone)?;
        to.put(file, &bytes, None)?;
        let _ = to.set_mtime(file, u64::try_from(meta.mtime()).unwrap_or(0));
    }
    store.unlink(from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **What moves out of a store at a start is in that store** (SKEIN-2039): with each directory
    /// it is moved from a link to one beside the store, from the start or from the first move on,
    /// everything beside the store stays as it was.
    ///
    /// **What would make it fail**: listing, reading or removing by path.
    #[test]
    fn a_start_moves_nothing_that_is_beside_the_store() {
        use crate::boxfile::swap::{link_at, tree};
        let kinds: std::collections::BTreeSet<&str> = (OLD_PLACES.iter().map(|(kind, ..)| *kind))
            .chain(["skein/launch", "telemetry/.offsets", "telemetry", "skein"])
            .collect();
        let mut changed = Vec::new();
        for kind in kinds {
            for swapped in [false, true] {
                let _g = crate::testutil::env_lock();
                let dir = crate::testutil::tempdir();
                let mut pins = crate::testutil::env_pins();
                pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
                pins.set("SKEIN_HOME", dir.join("home"));
                let (store, beside) = (dir.join("store"), dir.join("beside"));
                crate::testutil::register_store(&store, &["web"]);
                for at in [&store, &beside] {
                    for (kind, suffix, _) in OLD_PLACES {
                        std::fs::create_dir_all(at.join(kind)).unwrap();
                        std::fs::write(at.join(kind).join(format!("web-main{suffix}")), "{}")
                            .unwrap();
                    }
                    for file in ["skein/launch/web-main.json", "telemetry/.offsets/web-main"] {
                        std::fs::create_dir_all(at.join(file).parent().unwrap()).unwrap();
                        std::fs::write(at.join(file), "{}").unwrap();
                    }
                }
                let before = tree(&beside);
                let stage = match kind.starts_with("telemetry") {
                    true => "removing",
                    false => "moving",
                };
                let (from, to) = (store.join(kind), beside.join(kind));
                let swapping = swapped.then(|| link_at(stage, from.clone(), to.clone()));
                if !swapped {
                    std::fs::rename(&from, dir.join("aside")).unwrap();
                    std::os::unix::fs::symlink(&to, &from).unwrap();
                }
                crate::probes::carry_old_reports();
                crate::probes::drop_old_usage_offsets();
                drop(swapping);
                if tree(&beside) != before {
                    changed.push(format!("{kind}, swapped: {swapped}"));
                }
            }
        }
        assert!(changed.is_empty(), "changed beside the store: {changed:#?}");
    }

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
            carry_old_reports_from(std::slice::from_ref(&store), |_, _| true),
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
            carry_old_reports_from(std::slice::from_ref(&store), |_, _| true),
            0
        );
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
            "skein/launch/api-main.json",
        ];
        for rel in others {
            put("web", rel);
        }
        put("api", "status/api-main.json");

        assert_eq!(crate::probes::carry_old_reports(), 1);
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
        let spec = crate::repos::launch_spec_path("api-main");
        assert!(
            !spec.exists(),
            "another repo's store gave this box a launch spec"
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
            crate::probes::carry_old_reports();
            assert_eq!(crate::boxfile::swap::tree(&beside), before, "{linked:?}");
        }
    }
}

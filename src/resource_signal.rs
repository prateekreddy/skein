//! Each box's resource signal file: what skein reads of one box's disk, memory, throttle rate and
//! process count, and whether anything is asked of it.
//!
//! Design: box-plugin.md §1 (signals S2–S6 and the compositions over them) and box-plugin.md §2.2, slice S1
//! (SKEIN-1054). skein-server writes `<box_state>/signals/resources.json` for every box once a
//! minute. The box reads it and cannot write it: the whole state directory is bound read-only into
//! the box by `box-session.sh` (`--ro-bind "$state" "$state"`), the same bind that makes `inbox/`
//! trustworthy. So a file found there was put there by skein, and nothing a box writes is ever
//! interpolated into it. The plugin's hooks (slice S2) read this file and do nothing else.
//!
//! # Levels, and the crossing computed from them
//!
//! Every figure here is a level that is read again on the next tick, so a lost tick costs a minute
//! of delay and never a wrong state. An **ask** is the one derived thing, and it is a band: a kind
//! is either asked of this box or it is not, and a *crossing* is the band changing. It is computed
//! from the previous file and this reading, never latched from an event, which is the rule
//! `announce::step` already follows. A crossing mints a new `crossing_id`; while the band holds, the
//! id and `since` carry over and only the figures move. The plugin holds one command per id.
//!
//! **A reading that could not be taken leaves the band where it was.** The fleet's disk not
//! answering, or a box's cgroup being unreadable, is `Unknown`, and `Unknown` may drive neither a
//! new ask nor the clearing of an old one. The alternative is a flicker: one unreadable tick clears
//! the ask, the next raises it again under a new id, and the agent is held a second time for a
//! crossing it was already shown.
//!
//! # The three asks, and the one that is never made
//!
//! * **disk**: this box is in the audience `announce::cover` chooses for a fleet over its line, or
//!   this box holds more than its own allowance.
//! * **memory**: this box's own throttle rate is at least 60 a minute on two consecutive readings,
//!   **and** its anonymous memory is at least 90% of its `memory.high`. One hot reading is a build
//!   linking; two, with the box near its line, is a box that needs to stop something.
//! * **pids**: at least 75% of the box's `pids.max`.
//! * **never CPU.** `cpu.weight` fair-shares on purpose (`fleet::box_limits`' own doc): a lone box
//!   is meant to take every core and hand them back under contention, so a busy box is not a box
//!   doing anything wrong. `cores` is in the file as a level for the reader, and no ask kind exists
//!   for it.
//!
//! Nothing here stops, kills or throttles anything. The kernel's limits are the ceiling whether or
//! not an agent reads this; the file is how the agent is told first (owner's answers 1 and 3).

use crate::health::{gib, gib_up};
use crate::util::Name;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub mod repo_view;

/// How long an `oom-kill` note stands after the last kill: long enough for the agent's next turn
/// and for a person to open the cockpit, and short enough that the fault clears by itself.
pub const OOM_NOTE_FOR: Duration = Duration::from_secs(60 * 60);

/// How often skein looks. The design's 60 s: fast enough that a hold arrives within a minute or
/// two of the crossing, and slow enough that the throttle rate is a rate rather than noise.
pub const LOOK_EVERY: Duration = Duration::from_secs(60);

/// Throttles a minute at which a box's memory counts as hot. The same 60 the health banner calls
/// noticeable for the whole workload (`THROTTLE_NOTICEABLE` in `src/health/report.rs`), applied to
/// one box's own counter.
pub const THROTTLED_PER_MIN: f64 = 60.0;

/// Anonymous memory, as a percentage of `memory.high`, above which a hot box is asked.
pub const ANON_OF_HIGH_PCT: u64 = 90;

/// Processes, as a percentage of `pids.max`, at which a box is asked.
pub const PIDS_OF_MAX_PCT: u64 = 75;

/// How full of its own allowance, as a percentage, a box's disk is before its agent is told what it
/// can remove (SKEIN-1455). Below its allowance nothing is asked of a box, so until this an agent
/// heard nothing until it was over: one box sat at 96% of its share with 7.0G of old build output
/// it could have removed, and its owner found that in a screenshot.
///
/// 85 because it is the fleet's own line, `DISK_FULL_PCT` in `src/health/disk.rs`, for the same
/// reason: clearing takes the agent a minute, and running out costs a build that fails half-way.
/// On a 10G share it leaves 1.5G, about one more build's output, before the box is over.
pub const DISK_NEAR_PCT: u64 = 85;

/// The least the dead items an agent may remove must come to before a box under its share is told
/// about them (SKEIN-1477). Under it, a tidy box costs no tokens.
pub const TIDY_MIN_BYTES: u64 = 500 * 1024 * 1024;

/// How often, at most, a box is told about its dead items: once a day (owner, 2026-11-06: "once in
/// a while (too often wastes tokens)"). The plugin says each crossing once per box, not per
/// session, so this is per box.
pub const TIDY_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// How much of what was in use must come free, while a disk ask stands, before the box is told so
/// at its next turn rather than at the ask's next hourly reminder (2026-11-13: a coordinator told
/// "0.3G can be cleared now" while its lanes built was not told again when the builds ended, and
/// 15G sat clearable until the hour was up). The same floor as [`TIDY_MIN_BYTES`]: less is not
/// worth a turn's tokens.
pub const FREED_MIN_BYTES: u64 = 500 * 1024 * 1024;

/// The kinds an ask can be. **There is no `cpu`**, and the plugin's hook holds only for these.
pub const ASK_KINDS: [&str; 3] = ["disk", "memory", "pids"];

/// How often a box's cleanable items are listed again, at the soonest. The period of the fleet's
/// own disk walk (`fleet_disk_usage`), since this is a second walk of part of the same trees, and
/// longer when listing every box is slow ([`list_every`]).
pub const CLEAN_LIST_EVERY: Duration = Duration::from_secs(300);

/// How recent "no other box of the repo is running" must be for the plugin to remove from the
/// repo's shared cache: three ticks, so one slow or missed tick does not refuse, and a sibling
/// that started is seen within a minute and refused from then on. The plugin carries the same
/// number, in `skein-mcp`.
pub const CLEAN_SIBLINGS_FRESH: Duration = Duration::from_secs(180);

/// Where the file lives for one box, given that box's state directory.
pub fn signal_path(state: &Path) -> PathBuf {
    crate::state::boxes::signal_in(state)
}

/// Where one box's own spend lives, beside [`signal_path`] in the same read-only directory
/// (SKEIN-1384).
pub fn usage_path(state: &Path) -> PathBuf {
    crate::state::boxes::usage_in(state)
}

// ------------------------------------------------------------------------------------------------
// What is measured
// ------------------------------------------------------------------------------------------------

/// One box's cgroup, read once. Every counter is since the cgroup was created.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cgroup {
    /// `cpu.stat` `usage_usec`.
    pub usage_usec: u64,
    /// `memory.stat` `anon`, bytes.
    pub anon: u64,
    /// `memory.current`, bytes.
    pub current: u64,
    /// `memory.high`, bytes. `None` is `max`: no line to be near.
    pub high: Option<u64>,
    /// `memory.max`, bytes. `None` is `max`.
    pub max: Option<u64>,
    /// `pids.current`.
    pub pids: u64,
    /// `pids.max`. `None` is `max`.
    pub pids_max: Option<u64>,
    /// `memory.events.local` `high`: times THIS cgroup was throttled at its `memory.high`, not
    /// counting its children. The hierarchical `memory.events` would charge a box for a container's
    /// throttling (FLEET-9). `None` on a kernel without the file.
    pub throttled: Option<u64>,
    /// `memory.events` `oom_kill`: processes the kernel killed for memory in this box. The
    /// hierarchical file, because a job runs in a child of the box's cgroup and its kill is the
    /// box's. A box's containers are under a separate parent and do not count here.
    pub oom_kills: Option<u64>,
}

/// Read one box's cgroup directory. `None` when the box has no cgroup, which is a stopped box or
/// one whose launcher could not get delegation; both are a reading that could not be taken.
pub fn read_cgroup(dir: &Path) -> Option<Cgroup> {
    let text = |file: &str| std::fs::read_to_string(dir.join(file)).ok();
    let number = |file: &str| text(file).and_then(|v| v.trim().parse::<u64>().ok());
    // `max` is the kernel's word for no limit, and it is the only non-number these files hold.
    let limit = |file: &str| number(file);
    let field = |file: &str, key: &str| {
        text(file).and_then(|t| {
            t.lines().find_map(|l| {
                let (k, v) = l.split_once(' ')?;
                (k == key).then(|| v.trim().parse::<u64>().ok()).flatten()
            })
        })
    };
    Some(Cgroup {
        current: number("memory.current")?,
        usage_usec: field("cpu.stat", "usage_usec").unwrap_or(0),
        anon: field("memory.stat", "anon").unwrap_or(0),
        high: limit("memory.high"),
        max: limit("memory.max"),
        pids: number("pids.current").unwrap_or(0),
        pids_max: limit("pids.max"),
        throttled: field("memory.events.local", "high"),
        oom_kills: field("memory.events", "oom_kill"),
    })
}

/// This box's part in the fleet's disk verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FleetDisk {
    /// The fleet's disk could not be measured. Leaves the disk band where it was.
    Unknown,
    /// The boxes' filesystem is under its line, or over it with nothing asked of this box.
    NotAsked { over_by: u64 },
    /// Over the line, and this box is in the audience with something to clear.
    Asked(Share),
}

/// What the fleet asks of this box when it is over its line, in MiB.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    /// How far over the line the boxes' filesystem is.
    pub over_by: u64,
    /// What this box is asked to clear.
    pub free: u64,
    /// What this box holds.
    pub holds: u64,
    /// How many other boxes were asked in the same crossing.
    pub others: usize,
    /// Every box holding disk was asked for everything it holds and the fleet is still over.
    /// `announce::Ask::short_by` non-zero.
    pub every_box: bool,
}

/// Everything one tick knows about one box.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub at: DateTime<Utc>,
    /// MiB this box holds on the fleet's disk. `None` when the disk walk has no figure for it.
    pub disk_mb: Option<u64>,
    /// When the walk that measured `disk_mb` began, which is not `at`: the figure is remembered for
    /// up to five minutes between walks (`fleet::fleet_disk_measured`, SKEIN-1870). `None` when
    /// there is no walk to speak of.
    pub disk_at: Option<DateTime<Utc>>,
    /// This box's allowance, in MiB, when it has one.
    pub disk_limit_mb: Option<u64>,
    pub fleet: FleetDisk,
    /// The boxes' filesystem below the floor skein keeps free (`health::nearly_full`), or `None`.
    /// The one thing that turns a disk ask from told into held: the fleet guard (owner, 2026-12-21).
    pub fleet_full: Option<crate::health::NearlyFull>,
    pub cgroup: Option<Cgroup>,
    /// What in this box can be removed and made again ([`clean_list`]). `None` when the box has no
    /// directory to list.
    pub clean: Option<CleanList>,
}

/// This box's share of a fleet that is over its line, from the same audience the fleet-disk note
/// is sent to. One computation, so the file and the mailbox note cannot name different boxes.
pub fn fleet_share(name: &str, demand: crate::health::DiskDemand) -> FleetDisk {
    let over_by = demand.over_by;
    if over_by == 0 {
        return FleetDisk::NotAsked { over_by };
    }
    let holds: BTreeMap<String, u64> = demand.boxes.iter().cloned().collect();
    let Ok(asked) = crate::announce::cover(demand) else {
        return FleetDisk::NotAsked { over_by };
    };
    match asked.into_iter().find(|a| a.to == name) {
        Some(a) if a.free > 0 => FleetDisk::Asked(Share {
            over_by,
            free: a.free,
            holds: holds.get(name).copied().unwrap_or(a.free),
            others: a.others.len(),
            every_box: a.short_by > 0,
        }),
        _ => FleetDisk::NotAsked { over_by },
    }
}

// ------------------------------------------------------------------------------------------------
// The file
// ------------------------------------------------------------------------------------------------

/// `resources.json`. Every field is written whole on every tick.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Signals {
    /// RFC3339, when this was written. The plugin treats a file far older than [`LOOK_EVERY`] as
    /// skein not looking, and asks nothing on it.
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub disk: DiskLevel,
    #[serde(default)]
    pub cpu: CpuLevel,
    #[serde(default)]
    pub memory: MemoryLevel,
    #[serde(default)]
    pub pids: PidsLevel,
    /// What is asked of this box now. Empty is the ordinary state.
    #[serde(default)]
    pub asks: Vec<Ask>,
    /// For each kind NOT asked now, the monitor's line for leaving that band, with this reading's
    /// figures. The monitor prints it when it last saw that kind asked. Kinds with no line are
    /// absent.
    #[serde(default)]
    pub cleared: BTreeMap<String, String>,
    /// Versions rolled out since this box started that a restart would give it (SKEIN-1372): an
    /// agent CLI or a Rust toolchain. Empty when it runs what a start would bind now. The box
    /// chooses its moment with `skein_resources`' `restart: "when-idle"`; otherwise skein restarts
    /// it once it has been idle a while (`fleet::versions::restart_onto_rollouts`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub updates: Vec<Update>,
    /// What in this box can be removed and made again, for the plugin's `skein_clean` and
    /// `skein_resources` with `by: "disk"` (SKEIN-1356, SKEIN-1611). Absent when skein has not
    /// listed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean: Option<CleanList>,
    /// This box's ask for a bigger disk allowance and the owner's answer to it (SKEIN-1425), as
    /// `diskask::for_box` reads them: the state is the host's record, never the box's file. Absent
    /// when the box has no ask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_ask: Option<DiskAskView>,
    /// What skein tells this box's agent and asks nothing for (SKEIN-1455). Apart from `asks` so
    /// that nothing which reads `asks` for the person, the band above the prompt among them, ever
    /// shows one: a note is the agent's to act on. The plugin's hooks say each once per crossing,
    /// and never hold a command for one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
    /// What the plugin's Stop hook gives the agent before it goes (SKEIN-1814): the box's items,
    /// each with its facts, for the agent to clear what it judges stale. Written on every tick
    /// while what can be removed now comes to at least [`TIDY_MIN_BYTES`], empty otherwise. How
    /// often a session is given it is the plugin's (`hooks/housekeeping.ts`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub housekeeping: String,
    /// The host's last sleep, while it stands (SKEIN-1874): `jobs::pulse::slept`, the same for every
    /// box. The plugin tells each session once per `crossing_id`, never one begun after it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slept: Option<crate::jobs::pulse::Slept>,
}

/// One note for the box's agent. A band like an [`Ask`]: a crossing mints its `crossing_id`, and
/// while the band holds the id and `since` carry over and only the figures move.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// `disk-near`: the box holds at least [`DISK_NEAR_PCT`] of its allowance.
    pub kind: String,
    /// RFC3339, when this crossing began.
    pub since: String,
    /// New at each crossing, the same while the band holds. The plugin says one note per id.
    pub crossing_id: String,
    /// What the agent is told. Empty while a disk ask stands, which says the same and more: the
    /// band is kept, so a box that clears back under its allowance is not told again until it
    /// has dropped under the line and crossed it once more.
    #[serde(default)]
    pub text: String,
    /// For a `disk-freed` note, the items it has told of that are still listed, so an item is
    /// told of once however often a build starts and ends in it. Empty for every other kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// For an `oom-kill` note, the processes killed while it has stood. Zero for every other kind.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub count: u64,
}

/// A box's disk ask as its signal file says it. A contract like [`CleanList`]: fields are only
/// added.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiskAskView {
    pub id: String,
    /// The allowance asked for, in MiB.
    pub mb: u64,
    /// What the ask is now, derived from the owner's answer and the allowance this tick measured
    /// the box against (`state::disk::derive`): `waiting`, `approved`, `denied`, `covered` (the
    /// allowance already gives what was asked) or `lowered` (approved, then set lower). Never a
    /// copy of the answer, which stays `approved` after the allowance is lowered.
    pub state: String,
    /// What `state` means for the box, in one sentence.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub says: String,
    /// RFC3339, when the owner answered. Empty while it waits.
    #[serde(default)]
    pub decided: String,
}

impl DiskAskView {
    /// `a` as its box is shown it, against the allowance `allowance_mb` (`None` for the whole
    /// disk).
    pub fn of(a: crate::diskask::Ask, allowance_mb: Option<u64>) -> DiskAskView {
        let shown = crate::diskask::shown(&a, allowance_mb);
        DiskAskView {
            id: a.id,
            mb: a.mb,
            state: shown.status.into(),
            says: shown.says,
            decided: a.decided,
        }
    }
}

/// One version a restart would move this box onto.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Update {
    /// `claude`, `rust`, or `rust-repo` for the toolchain the box's repo names.
    pub component: String,
    /// What the box runs: a depot entry, or empty for the sandbox's own copy.
    pub have: String,
    /// What a restart gives it, in the same terms.
    pub new: String,
    /// Always `restart`: nothing else applies it.
    pub applies: String,
    /// Whether this box has asked to be restarted onto it once its turn ends.
    pub restart_requested: bool,
}

/// What in one box can be removed and made again, as `fleet::box_cleanables` lists it, and its
/// repo's shared download cache as `fleet::repo_cache_for_box` measures it (SKEIN-1356).
///
/// **One classifier.** The host decides what is cleanable and of what kind, here and in the box's
/// settings alike; the plugin's `skein_clean` reads this list and removes, inside the box and as
/// the box, only what is on it. It never classifies a path itself.
///
/// Every path is the fleet's, which is also where the box sees it: the launcher binds the box's
/// own directory and its repo's cache back at their own paths (`box-session.sh`).
///
/// **A contract, read by more than skein.** The plugin's `skein-mcp` reads it today and the mod
/// skein's plugin is becoming will read it too (SKEIN-1358), so a field here is only ever added,
/// never renamed or given a new meaning: `clean.at`, `box_root`, each item's `path`, `shown`,
/// `kind`, `bytes` and `live`, and the repo cache's `path`, `bytes`, `items`, `others_running`,
/// `others_unknown` and `none_running_at`. A new kind is an addition too, and a reader that does
/// not know a kind removes nothing of it (`skein-mcp` refuses every kind it was not written for):
/// [`crate::fleet::OLD_BUILD_COPIES_KIND`] (SKEIN-1609) is one, whose clean removes the item's
/// `parts` and not its `path`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CleanList {
    /// RFC3339, when the items were listed. They are listed again every [`CLEAN_LIST_EVERY`], or less
    /// often on a fleet that is slow to list, [`CLEAN_LIST_MAX`] at most.
    pub at: String,
    /// The box's own directory. Every path in `items` is under it.
    pub box_root: String,
    /// Biggest first.
    pub items: Vec<CleanItem>,
    /// The repo's old download cache on the host, `repos/<id>/store/cache`, when the repo has one.
    /// Nothing uses it since the caches moved to the repo's tools area (SKEIN-1431), so all of it
    /// is listed as removable, and nothing removes it on its own.
    #[serde(default)]
    pub repo_cache: Option<RepoCacheList>,
    /// The repo's tools area, when the repo has one: its size, and the tool versions in it nobody
    /// has used for the owner's number of days (SKEIN-1432).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_tools: Option<RepoToolsList>,
    /// Skein's own terminals on the box (`fleet::BoxProcesses::terminals`, SKEIN-2045), read again
    /// on every tick: the processes in the box's cgroup it may not read itself and skein has, so
    /// `skein_clean` does not count one as a process that may be using an item.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminals: Vec<crate::fleet::Terminal>,
}

/// A repo's tools area as one box is told about it, `fleet::repo_tools`. Counted against no box:
/// it is under the fleet root, outside every box's directory. A contract like [`CleanList`]:
/// fields are only added.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RepoToolsList {
    /// The area on the fleet's disk. A box sees it at `~/.repo-tools`.
    pub path: String,
    /// All of it, caches and tools together.
    pub bytes: u64,
    /// `Config::unused_tool_days` when this was listed; 0 lists nothing.
    pub unused_after_days: u32,
    /// The versions unused for at least that long, biggest first.
    pub versions: Vec<ToolVersionItem>,
    /// RFC3339, the last reading at which skein looked at every process on the machine for a file
    /// open in this area, read on every tick. Absent when it could not look. The plugin removes a
    /// version only while this is recent ([`CLEAN_SIBLINGS_FRESH`]) and `open` is false.
    #[serde(default)]
    pub open_checked_at: Option<String>,
    /// One of a box's own processes skein may not read, as `sshd (pid 77)`, when that is why
    /// `open_checked_at` is absent (`fleet::Unlooked::Unreadable`, SKEIN-1899). Empty otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unreadable: String,
}

/// One unused tool version: `fleet::ToolVersion`, owned, and whether a process has a file in it
/// open.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolVersionItem {
    pub path: String,
    /// Relative to the area, so a box finds it under `~/.repo-tools`.
    pub rel: String,
    pub installer: String,
    /// `Rust 1.92.0 · unused 41 days · 1.3 GB`.
    pub shown: String,
    pub bytes: u64,
    pub unused_days: u64,
    /// A process on this machine has a file in it open, as of `open_checked_at`.
    #[serde(default)]
    pub open: bool,
}

impl From<crate::fleet::ToolVersion> for ToolVersionItem {
    fn from(v: crate::fleet::ToolVersion) -> ToolVersionItem {
        ToolVersionItem {
            path: v.path,
            rel: v.rel,
            installer: v.installer.to_string(),
            shown: v.shown,
            bytes: v.bytes,
            unused_days: v.unused_days,
            open: false,
        }
    }
}

/// Mark each listed version of `list` open or not, by what every process on the machine has open
/// in its repo's tools area (`fleet::open_tool_files`), and stamp when. The process table is read
/// once a tick for each area, whichever box asks first: `looked` holds the answers by area, an
/// [`crate::fleet::Unlooked`] when skein could not look or could not read one of a box's own
/// processes, which clears the stamp so that no box removes on an old answer. A list with no
/// versions is not looked for.
pub(crate) fn mark_open(
    list: &mut CleanList,
    looked: &mut BTreeMap<
        String,
        Result<std::collections::BTreeSet<String>, crate::fleet::Unlooked>,
    >,
    at: DateTime<Utc>,
) {
    let Some(tools) = list.repo_tools.as_mut() else {
        return;
    };
    if tools.versions.is_empty() {
        return;
    }
    let open = looked
        .entry(tools.path.clone())
        .or_insert_with(|| {
            crate::fleet::open_tool_files(&[PathBuf::from(&tools.path)])
                .map(|mut by_area| by_area.remove(&tools.path).unwrap_or_default())
        })
        .clone();
    tools.unreadable = String::new();
    match open {
        Ok(files) => {
            for v in tools.versions.iter_mut() {
                v.open = crate::fleet::version_is_open(&files, &v.rel);
            }
            tools.open_checked_at = Some(stamp(at));
        }
        Err(why) => {
            tools.open_checked_at = None;
            if let crate::fleet::Unlooked::Unreadable(who) = why {
                tools.unreadable = who;
            }
        }
    }
}

/// One thing that can be removed: `fleet::Cleanable`, owned.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanItem {
    pub path: String,
    pub shown: String,
    /// `download cache`, `build output`, `scratchpad`, `repo CI output` or `old build copies`.
    pub kind: String,
    pub bytes: u64,
    /// For `old build copies` only (`fleet::Cleanable::parts`): the files and directories under
    /// `path` its clean removes, absolute. Its `path` is never removed whole.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
    /// It is in use now: a build is running in it, cargo holding its lock (`fleet::live_builds`,
    /// SKEIN-1391), or one of the box's own processes runs from it, works in it or holds a file in
    /// it open (`fleet::BoxProcesses::in_use`, SKEIN-1461); read again on every tick. It cannot be
    /// removed while that is so, and no ask counts it as clearable. Absent in a file written
    /// before it existed, which reads as not live.
    #[serde(default)]
    pub live: bool,
    /// What is using it, while `live`: `cargo (pid 1234)`, the first of the box's processes found
    /// using it (`fleet::BoxProcesses::holders`), or `a cargo build` for a build seen only by its
    /// lock (SKEIN-1475). Empty, and absent from the file, when nothing is or nothing was named.
    /// Added beside `live` rather than in it: `live` is read as a bool by `skein-mcp`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub held_by: String,
    /// One of the box's own processes skein may not read, as `sshd (pid 77)`, when nothing was
    /// found using it (`fleet::Held::unreadable`, SKEIN-1899): it may be, so the item is `live`,
    /// since skein cannot tell. Empty, and absent from the file, otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unreadable: String,
    /// Nothing was found using it, and skein cannot read the queue of heavy jobs
    /// (`fleet::Held::jobs_unread`, SKEIN-2049): a skein-job may be waiting to run in it, so it is
    /// `live`. Never set on a download cache, which no job runs in. Absent from the file otherwise.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub jobs_unread: bool,
    /// What skein can tell about it, for the agent to judge whether it is stale (SKEIN-1814,
    /// `fleet::tidy::Facts`): no verdict. For build output in a linked worktree, its branch,
    /// where that branch's commits are, and whether the worktree has work not committed or not
    /// pushed; each empty or absent when it does not apply or is not known.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    /// `merged`, `merged into master`, `not merged`, `3 commits not in origin/master`, … as
    /// `fleet::tidy::Facts::merged` words it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub merged: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncommitted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpushed: Option<bool>,
    /// The linked worktree build output is in, as the box spells it. Never removed by skein: the
    /// agent may `git worktree remove` it, which git refuses while anything in it is uncommitted.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub worktree: String,
    /// Build output whose worktree was removed around it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree_gone: bool,
    /// The one plain fact some kinds carry: old copies have a newer build beside them, a moved
    /// download cache is no longer the copy the box uses.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fact: String,
    /// For a scratchpad: a process in the box runs its session now (`BoxProcesses::sessions`),
    /// read again on every tick. `skein_clean` refuses it while this is so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_running: bool,
    /// For a scratchpad: RFC3339, when its session's transcript was last written. Empty when it
    /// has none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub transcript_at: String,
    /// RFC3339, when it was last used as far as a sample of its newest modification times shows
    /// (`fleet::tidy::last_used`). Empty when that could not be read.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub used_at: String,
    /// `fleet::Cleanable::repo_covers`: for a directory its repo declared as CI build output, the
    /// part of `bytes` the repo's cap covers, so the box is charged only `bytes` less this
    /// (SKEIN-1885). Told to the box, and read by no ask: an ask counts `bytes`, since removing
    /// the directory frees all of it. Zero, and absent from the file, for everything else.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub repo_covers: u64,
}

impl From<crate::fleet::Cleanable> for CleanItem {
    fn from(c: crate::fleet::Cleanable) -> CleanItem {
        CleanItem {
            path: c.path,
            shown: c.shown,
            kind: c.kind.to_string(),
            bytes: c.bytes,
            parts: c.parts,
            repo_covers: c.repo_covers,
            live: false,
            held_by: String::new(),
            ..Default::default()
        }
    }
}

/// A repo's shared download cache, as one box is told about it. Counted against no box: it is on
/// the store's disk, outside every box's directory.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RepoCacheList {
    pub path: String,
    /// The sum of `items`.
    pub bytes: u64,
    pub items: Vec<CleanItem>,
    /// The repo's OTHER boxes that are running, read on every tick.
    pub others_running: usize,
    /// The repo's other boxes skein cannot tell about, which count as running.
    pub others_unknown: usize,
    /// RFC3339, the last reading at which no other box of the repo was running or unknown. The
    /// plugin removes from this cache only while that is recent ([`CLEAN_SIBLINGS_FRESH`]).
    #[serde(default)]
    pub none_running_at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiskLevel {
    /// MiB this box holds.
    pub mb: Option<u64>,
    /// MiB this box is allowed, when it has an allowance.
    pub limit_mb: Option<u64>,
    /// `over`, `under` or `unknown`: the boxes' filesystem against its line.
    pub fleet: String,
    /// MiB the boxes' filesystem is over its line. Zero when it is not.
    pub fleet_over_by_mb: u64,
    /// RFC3339, when the walk that measured `mb` began (SKEIN-1870). Not [`Signals::at`]: skein
    /// walks the fleet's disk every five minutes, less often when the walk is slow, and a box sooner
    /// only when it asked to be measured again (`fleet::self_asks::MEASURE`), or removed something
    /// its last file listed while that file asked it for disk or said it was near its share, so
    /// `mb` can be older than the file. Anything removed before this moment is not in `mb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured_at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CpuLevel {
    /// Cores in use, averaged since the previous reading. A level, never an ask.
    pub cores: Option<f64>,
    /// The counter it was worked out from, kept for the next reading.
    pub usage_usec: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryLevel {
    /// Bytes of anonymous memory: what the kernel cannot reclaim its way out of.
    pub anon: Option<u64>,
    /// Bytes of page cache and the rest.
    pub cache: Option<u64>,
    /// `memory.high`, bytes: where the kernel starts slowing this box.
    pub high: Option<u64>,
    /// `memory.max`, bytes.
    pub max: Option<u64>,
    /// `memory.events.local` `high`, the counter the rate comes from.
    pub throttled: Option<u64>,
    /// Throttles a minute since the previous reading.
    pub throttled_per_min: Option<f64>,
    /// RFC3339, when these figures were read. Not always [`Signals::at`]: a tick that cannot read
    /// the cgroup carries the last figures forward, and the next rate is worked out from when they
    /// were actually read.
    #[serde(default)]
    pub read_at: Option<String>,
    /// `memory.events` `oom_kill`, the counter an `oom-kill` note is worked out from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oom_kills: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PidsLevel {
    pub current: Option<u64>,
    pub max: Option<u64>,
}

/// One standing ask.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    /// One of [`ASK_KINDS`].
    pub kind: String,
    /// Which disk ask: `fleet` (a share of the fleet's overage), `fleet-every-box` (every box was
    /// asked for everything), `allowance` (over this box's own). Empty for memory and pids.
    #[serde(default)]
    pub why: String,
    /// disk: MiB to clear (for `fleet-every-box`, what the box holds), never more than the box's
    /// listed items can free now (SKEIN-1391). memory: throttles a minute, rounded. pids:
    /// processes running.
    pub amount: u64,
    /// disk: MiB of what the box holds that is in use now (`CleanItem::live`), which no ask counts
    /// as clearable (SKEIN-1391). Zero, and absent from the file, when none is.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub live_mb: u64,
    /// RFC3339, when this crossing began.
    pub since: String,
    /// New at each crossing, the same while the band holds. The plugin holds one command per id.
    pub crossing_id: String,
    /// The words of the held command. Empty for a disk ask while the fleet's disk is above its
    /// floor (`health::nearly_full`): the box is told, and its commands run.
    pub hold: String,
    /// The SessionStart line. Every live ask has one.
    #[serde(default)]
    pub start: Option<String>,
    /// The UserPromptSubmit reminder. Every live ask has one.
    #[serde(default)]
    pub remind: Option<String>,
    /// The monitor's line on entering the band. Every live ask has one.
    #[serde(default)]
    pub enter: Option<String>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

// ------------------------------------------------------------------------------------------------
// From the previous file and a reading to the next file
// ------------------------------------------------------------------------------------------------

/// A time as the file writes it: whole seconds, UTC, `Z`. Whole seconds because the plugin reads
/// it with Python's `datetime.fromisoformat`, which before 3.11 refuses the nanoseconds `chrono`
/// would otherwise print, and a stamp it cannot read makes the whole file unbelievable to it.
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// How much a counter grew. A counter that went backwards was reset — the box restarted and got a
/// new cgroup — and what it reads now is everything since.
fn grew_by(then: u64, now: u64) -> u64 {
    match now < then {
        true => now,
        false => now - then,
    }
}

/// Minutes from a stamp to this reading, when it can be read and time moved forward.
fn minutes_since(then: Option<&str>, at: DateTime<Utc>) -> Option<f64> {
    let then = DateTime::parse_from_rfc3339(then?).ok()?;
    let secs = (at - then.with_timezone(&Utc)).num_milliseconds() as f64 / 1000.0;
    (secs > 0.0).then_some(secs / 60.0)
}

/// What one kind's band is this tick.
enum Band<T> {
    /// Asked, with what the words need.
    Asked(T),
    NotAsked,
    /// Could not be told. Leave the band where it was.
    Unknown,
}

/// The disk ask, as the words need it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum DiskAsk {
    Share(Share),
    EveryBox(Share),
    Allowance { excess: u64, holds: u64, limit: u64 },
}

fn disk_band(r: &Reading) -> Band<DiskAsk> {
    // The fleet's line first: when the whole fleet is short, that is the ask that matters, and the
    // box's own allowance is one of its reasons rather than a second one.
    if let FleetDisk::Asked(share) = &r.fleet {
        return Band::Asked(match share.every_box {
            true => DiskAsk::EveryBox(share.clone()),
            false => DiskAsk::Share(share.clone()),
        });
    }
    let own = match (r.disk_mb, r.disk_limit_mb) {
        (Some(mb), Some(limit)) if mb > limit => Band::Asked(DiskAsk::Allowance {
            excess: mb - limit,
            holds: mb,
            limit,
        }),
        (Some(_), _) | (None, None) => Band::NotAsked,
        // An allowance and no figure to hold against it.
        (None, Some(_)) => Band::Unknown,
    };
    match (&r.fleet, own) {
        (_, Band::Asked(a)) => Band::Asked(a),
        (FleetDisk::Unknown, _) | (_, Band::Unknown) => Band::Unknown,
        _ => Band::NotAsked,
    }
}

/// What the box can do about a disk ask now, in MiB, from skein's list of its items (SKEIN-1391).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Room {
    /// What its agent may remove now: [`removable_now`]'s items, rounded down, and old copies of a
    /// build once, within their folder when it is removable too.
    clear: u64,
    /// What is in use now (`CleanItem::live`), rounded up: old copies within a live build folder
    /// are counted in it, not again.
    live: u64,
    /// What is using it (`CleanItem::held_by`): the biggest items' holders, two at most, as
    /// `cargo (pid 1234) and node (pid 77)`. Empty when none was named.
    by: String,
    /// How much of `live` is held only because the job queue cannot be read
    /// (`CleanItem::jobs_unread`), rounded up: whether it is in use is not known.
    queue_unread: u64,
    /// How much of `live` is held only because skein cannot read one of the box's processes
    /// (`CleanItem::unreadable`), rounded up: whether it is in use is not known.
    process_unread: u64,
    /// Which those processes are, as `by` names its own.
    unread_who: String,
}

const MIB: u64 = 1024 * 1024;

/// [`Room`] from the box's list. `None` when skein has not listed it: then nothing is known about
/// what can be cleared, and the ask is the size it always was.
fn room(clean: Option<&CleanList>) -> Option<Room> {
    let clean = clean?;
    let held = |only: fn(&CleanItem) -> bool| {
        clean
            .items
            .iter()
            .filter(|i| i.live && enclosing(i, &clean.items).is_none_or(|b| !b.live))
            .filter(|i| only(i))
            .map(|i| i.bytes)
            .sum::<u64>()
            .div_ceil(MIB)
    };
    let named = |who: fn(&CleanItem) -> &str| {
        let mut live: Vec<&CleanItem> = clean
            .items
            .iter()
            .filter(|i| i.live && !who(i).is_empty())
            .collect();
        live.sort_by_key(|i| std::cmp::Reverse(i.bytes));
        let mut names: Vec<&str> = Vec::new();
        for i in live {
            if !names.contains(&who(i)) && names.len() < 2 {
                names.push(who(i));
            }
        }
        names.join(" and ")
    };
    Some(Room {
        clear: clearable_bytes(&removable_now(Some(clean))) / MIB,
        live: held(|_| true),
        queue_unread: held(|i| i.jobs_unread),
        process_unread: held(|i| !i.unreadable.is_empty()),
        by: named(|i| &i.held_by),
        unread_who: named(|i| &i.unreadable),
    })
}

/// What a disk ask asks of this box, in MiB, and what it holds: the fleet's share or the excess
/// over the allowance, or everything it holds when every box was asked for everything.
fn asked_of(d: &DiskAsk) -> (u64, u64) {
    match d {
        DiskAsk::Share(s) => (s.free, s.holds),
        DiskAsk::EveryBox(s) => (s.holds, s.holds),
        DiskAsk::Allowance { excess, holds, .. } => (*excess, *holds),
    }
}

/// What the ask comes to once it is no more than the box can clear now (owner, 2026-10-30: the ask
/// shrinks to what can actually be cleared, and a box is never held over space it cannot free).
/// The part it cannot meet is not asked of any other box: the fleet's audience is
/// `announce::cover`'s, and this changes nothing in it.
fn shrunk(d: &DiskAsk, room: Option<&Room>) -> u64 {
    let (asked, _) = asked_of(d);
    room.map_or(asked, |r| asked.min(r.clear))
}

/// The box's own items its agent may remove at any time, biggest first: download caches, build
/// output (owner, 2026-10-30), a build folder's old copies (SKEIN-749), and the scratchpads of
/// sessions not running (SKEIN-1814). Not the repo's shared cache, which counts against no box, not
/// the repo's CI output, which `skein_clean` holds while a skein-job runs, and nothing in use now
/// (SKEIN-1391). Which of them is stale is the agent's to judge: skein gives it the facts.
///
/// Old copies are part of the build folder above them, which is on the list too; [`room`] and
/// [`clearable_bytes`] count them once.
fn removable_now(clean: Option<&CleanList>) -> Vec<CleanItem> {
    clean
        .map(|c| {
            c.items
                .iter()
                .filter(|i| !i.live && !i.session_running)
                .filter(|i| {
                    i.kind == "download cache"
                        || i.kind == "build output"
                        || i.kind == "scratchpad"
                        || i.kind == crate::fleet::OLD_BUILD_COPIES_KIND
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// What removing every one of `items` frees, an old copies item within a build folder that is
/// also there counted once, in the folder.
fn clearable_bytes(items: &[CleanItem]) -> u64 {
    items
        .iter()
        .filter(|i| enclosing(i, items).is_none())
        .map(|i| i.bytes)
        .sum()
}

/// For an old build copies item, the build folder on `list` it is part of: its path is the
/// profile directory (`<target>/debug`), so the folder is the directory above it. `None` for
/// every other kind, and when that folder is not on `list`.
fn enclosing<'a>(item: &CleanItem, list: &'a [CleanItem]) -> Option<&'a CleanItem> {
    if item.kind != crate::fleet::OLD_BUILD_COPIES_KIND {
        return None;
    }
    let folder = Path::new(&item.path).parent()?;
    list.iter()
        .find(|b| b.kind == "build output" && Path::new(&b.path) == folder)
}

/// Whether what the box can remove now comes to enough to tell it: [`TIDY_MIN_BYTES`].
fn worth_a_look(clean: &CleanList) -> bool {
    clearable_bytes(&removable_now(Some(clean))) >= TIDY_MIN_BYTES
}

/// The housekeeping note (SKEIN-1477, SKEIN-1814): a box under its share that can remove at
/// least [`TIDY_MIN_BYTES`] now is given its items with their facts, at most once every
/// [`TIDY_EVERY`], and judges what is stale. A crossing is minted only with words to say, and is
/// carried for the whole period whatever happens, so nothing can mint a second one inside it;
/// while a disk ask or the near note stands, or once too little can be removed, its words are
/// empty, and the plugin says nothing for it. Unlisted, it is carried as it was.
fn tidy_note(prev: Option<&Signals>, r: &Reading, out: &Signals) -> Option<Note> {
    let before = prev.and_then(|p| p.notes.iter().find(|n| n.kind == "disk-tidy"));
    let Some(clean) = r.clean.as_ref() else {
        return before.cloned();
    };
    // Under the share only: a disk ask or the near note already gives the list.
    let quiet = out.asks.iter().any(|a| a.kind == "disk")
        || out.notes.iter().any(|n| n.kind == "disk-near");
    let text = match worth_a_look(clean) && !quiet {
        true => words::housekeeping(words::HOUSEKEEPING, &clean.items, r.at),
        false => String::new(),
    };
    let within = before.filter(|n| {
        DateTime::parse_from_rfc3339(&n.since).is_ok_and(|since| {
            (r.at - since.with_timezone(&Utc)).num_seconds() < TIDY_EVERY.as_secs() as i64
        })
    });
    match within {
        Some(n) => Some(Note { text, ..n.clone() }),
        None if !text.is_empty() => Some(Note {
            kind: "disk-tidy".into(),
            since: out.at.clone(),
            crossing_id: format!("disk-tidy-{}", r.at.timestamp_millis()),
            text,
            ..Default::default()
        }),
        None => None,
    }
}

/// [`Signals::housekeeping`]: the list the Stop hook gives, on every tick while it is
/// [`worth_a_look`], whatever else stands. Unlisted, it is carried as it was.
fn before_stop(prev: Option<&Signals>, r: &Reading) -> String {
    match r.clean.as_ref() {
        None => prev.map(|p| p.housekeeping.clone()).unwrap_or_default(),
        Some(clean) if worth_a_look(clean) => {
            words::housekeeping(words::BEFORE_STOP, &clean.items, r.at)
        }
        Some(_) => String::new(),
    }
}

/// Is this `oom-kill` note still inside [`OOM_NOTE_FOR`] at `at`?
fn oom_note_stands(note: &Note, at: DateTime<Utc>) -> bool {
    DateTime::parse_from_rfc3339(&note.since).is_ok_and(|since| {
        (at - since.with_timezone(&Utc)).num_seconds() < OOM_NOTE_FOR.as_secs() as i64
    })
}

/// The note that the kernel killed something in this box for memory (SKEIN-1504). A rise in
/// `oom_kill` is a new crossing, so the agent is told each time; with no earlier figure there is
/// no rise, so kills from before skein first read the counter are not reported as new.
///
/// `memory.events` counts kills and does not name the process, so neither does this.
fn oom_note(prev: Option<&Signals>, r: &Reading, out: &Signals) -> Option<Note> {
    let standing = prev
        .and_then(|p| p.notes.iter().find(|n| n.kind == "oom-kill"))
        .filter(|n| oom_note_stands(n, r.at));
    let then = prev.and_then(|p| p.memory.oom_kills);
    let now = r.cgroup.as_ref().and_then(|c| c.oom_kills);
    let grew = then.zip(now).map_or(0, |(then, now)| grew_by(then, now));
    if grew == 0 {
        return standing.cloned();
    }
    Some(Note {
        kind: "oom-kill".into(),
        since: out.at.clone(),
        crossing_id: format!("oom-kill-{}", r.at.timestamp_millis()),
        text: format!(
            "skein: the kernel's out-of-memory killer ended {} in this box. Whatever it was did \
             not finish: check your last build or test, and run less at once.",
            processes(grew)
        ),
        count: grew + standing.map_or(0, |n| n.count),
        ..Default::default()
    })
}

fn processes(n: u64) -> String {
    match n {
        1 => "1 process".to_string(),
        n => format!("{n} processes"),
    }
}

/// Which boxes lost a process to the kernel's out-of-memory killer within [`OOM_NOTE_FOR`] of
/// `at`, and how many, read from each box's signal file under the state root `root`.
pub fn boxes_lost_to_oom(root: &Path, at: DateTime<Utc>) -> Vec<(String, u64)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut lost: Vec<(String, u64)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let signals = read(&entry.path())?;
            let note = signals
                .notes
                .iter()
                .find(|n| n.kind == "oom-kill" && oom_note_stands(n, at))?;
            Some((name, note.count))
        })
        .collect();
    lost.sort();
    lost
}

/// [`boxes_lost_to_oom`] as the cockpit's memory check says it. Empty when no box lost anything.
pub fn oom_sentence(lost: &[(String, u64)]) -> String {
    match lost.is_empty() {
        true => String::new(),
        false => format!(
            "{} to the kernel's out-of-memory killer in the last hour",
            lost.iter()
                .map(|(name, n)| format!("{name} lost {}", processes(*n)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The note for what has come free (2026-11-13): while a disk ask stands, items that were in use
/// on the last tick and can be removed now, coming to at least [`FREED_MIN_BYTES`], are told at
/// the box's next turn. A new fact, so a new crossing, outside the ask's hourly cadence; the ask
/// itself, its crossing and its hold are untouched (owner, SKEIN-1475: a build ending inside a held
/// crossing is the same crossing). Each item is told of once while it is listed, so a lane whose
/// build starts and stops all afternoon is not told each time. Carried silent between crossings,
/// and gone with the ask. Unlisted, it is carried as it was.
fn freed_note(prev: Option<&Signals>, r: &Reading, out: &Signals) -> Option<Note> {
    let before = prev.and_then(|p| p.notes.iter().find(|n| n.kind == "disk-freed"));
    if !out.asks.iter().any(|a| a.kind == "disk") {
        return None;
    }
    let Some(clean) = r.clean.as_ref() else {
        return before.cloned();
    };
    let listed = |p: &str| clean.items.iter().any(|i| i.path == p);
    let mut told: Vec<String> = before
        .map(|n| n.paths.iter().filter(|p| listed(p)).cloned().collect())
        .unwrap_or_default();
    let was_live = |p: &str| {
        prev.and_then(|s| s.clean.as_ref())
            .is_some_and(|c| c.items.iter().any(|i| i.path == p && i.live))
    };
    let freed: Vec<CleanItem> = removable_now(Some(clean))
        .into_iter()
        .filter(|i| was_live(&i.path) && !told.contains(&i.path))
        .collect();
    let bytes: u64 = freed.iter().map(|i| i.bytes).sum();
    let text = match bytes >= FREED_MIN_BYTES {
        true => words::freed(&freed, r.at),
        false => String::new(),
    };
    if !text.is_empty() {
        told.extend(freed.iter().map(|i| i.path.clone()));
        return Some(Note {
            kind: "disk-freed".into(),
            since: out.at.clone(),
            crossing_id: format!("disk-freed-{}", r.at.timestamp_millis()),
            text,
            paths: told,
            count: 0,
        });
    }
    before.map(|n| Note {
        text: String::new(),
        paths: told,
        ..n.clone()
    })
}

/// Box `name`'s freshly listed items, each with its facts and when it was last used
/// (SKEIN-1814). Only what plain files tell is read here; what the box's own git and `gh` say
/// comes from the last answers `fleet::tidy::ask_wanted` got on its own timer, so this tick never
/// waits on a box. What was listed is recorded for that timer's next look.
fn with_facts(name: &Name, items: Vec<crate::fleet::Cleanable>) -> Vec<CleanItem> {
    use crate::fleet::tidy;
    let box_dir = PathBuf::from(crate::fleet::box_root(name));
    // The kinds whose caches the launcher moved into the repo's tools area: none without an area,
    // else the kinds it was handed for the box (SKEIN-1897). A node repo's cargo cache is in use.
    let moved = match crate::repos::repo_for_box(name)
        .is_some_and(|repo| crate::fleet::repo_tools_dir(&repo.id).is_dir())
    {
        true => crate::fleet::cache_kinds(name),
        false => Vec::new(),
    };
    let pairs: Vec<(&str, &str)> = items.iter().map(|c| (c.path.as_str(), c.kind)).collect();
    let mut facts = tidy::facts(&box_dir, &pairs, &moved, None, &mut Default::default(), 0);
    for (path, asked) in tidy::found(name) {
        if let Some(f) = facts.remove(&path) {
            facts.insert(path, f.with_git(&asked));
        }
    }
    tidy::want(name, &box_dir, &pairs, &moved);
    let at = |s: i64| {
        DateTime::from_timestamp(s, 0)
            .map(stamp)
            .unwrap_or_default()
    };
    items
        .into_iter()
        .map(|c| {
            let used = tidy::last_used(Path::new(&c.path));
            let f = facts.remove(&c.path).unwrap_or_default();
            CleanItem {
                branch: f.branch,
                merged: f.merged,
                uncommitted: f.uncommitted,
                unpushed: f.unpushed,
                worktree: f.worktree,
                worktree_gone: f.worktree_gone,
                fact: f.fact,
                transcript_at: f.transcript_at.map(at).unwrap_or_default(),
                used_at: used.map(at).unwrap_or_default(),
                ..CleanItem::from(c)
            }
        })
        .collect()
}

/// Whether the box holds at least [`DISK_NEAR_PCT`] of its own allowance, with what it holds and
/// the allowance. Over the allowance counts too, so the band does not end while the box is over.
fn near_band(r: &Reading) -> Band<(u64, u64)> {
    match (r.disk_mb, r.disk_limit_mb) {
        (Some(mb), Some(limit))
            if limit > 0 && mb.saturating_mul(100) >= limit.saturating_mul(DISK_NEAR_PCT) =>
        {
            Band::Asked((mb, limit))
        }
        (None, Some(_)) => Band::Unknown,
        _ => Band::NotAsked,
    }
}

/// Memory: hot on this reading and the one before it, and near its line.
fn memory_band(
    cg: Option<&Cgroup>,
    rate: Option<f64>,
    prev_rate: Option<f64>,
) -> Band<(f64, u64, u64)> {
    let Some(cg) = cg else {
        return Band::Unknown;
    };
    let Some(rate) = rate else {
        // No rate: the first reading this box has had, or a kernel with no local counter. Nothing
        // to say it is hot, and nothing to say it has cooled.
        return Band::Unknown;
    };
    let hot = |r: f64| r >= THROTTLED_PER_MIN;
    let near = cg
        .high
        .is_some_and(|high| cg.anon.saturating_mul(100) >= high.saturating_mul(ANON_OF_HIGH_PCT));
    match (hot(rate) && prev_rate.is_some_and(hot) && near, cg.high) {
        (true, Some(high)) => Band::Asked((rate, cg.anon, high)),
        _ => Band::NotAsked,
    }
}

fn pids_band(cg: Option<&Cgroup>) -> Band<(u64, u64)> {
    let Some(cg) = cg else {
        return Band::Unknown;
    };
    match cg.pids_max {
        Some(max) if cg.pids.saturating_mul(100) >= max.saturating_mul(PIDS_OF_MAX_PCT) => {
            Band::Asked((cg.pids, max))
        }
        _ => Band::NotAsked,
    }
}

/// The next file, from the previous one and this reading. Pure: no clock, no filesystem.
pub fn next(prev: Option<&Signals>, r: &Reading) -> Signals {
    let cg = r.cgroup.as_ref();
    // Each counter from when it was read: the file's own stamp for the CPU counter, which is not
    // carried, and the memory figures' `read_at`, which is.
    let minutes = minutes_since(prev.map(|p| p.at.as_str()), r.at);
    let memory_minutes = minutes_since(prev.and_then(|p| p.memory.read_at.as_deref()), r.at);

    let throttled_per_min = match (
        prev.and_then(|p| p.memory.throttled),
        cg.and_then(|c| c.throttled),
        memory_minutes,
    ) {
        (Some(then), Some(now), Some(m)) => Some(grew_by(then, now) as f64 / m),
        _ => None,
    };
    let cores = match (prev.and_then(|p| p.cpu.usage_usec), cg, minutes) {
        (Some(then), Some(c), Some(m)) => {
            Some(grew_by(then, c.usage_usec) as f64 / (m * 60.0 * 1_000_000.0))
        }
        _ => None,
    };
    let prev_rate = prev.and_then(|p| p.memory.throttled_per_min);

    let (fleet, fleet_over_by_mb) = match &r.fleet {
        FleetDisk::Unknown => ("unknown", 0),
        FleetDisk::NotAsked { over_by } | FleetDisk::Asked(Share { over_by, .. }) => {
            (if *over_by > 0 { "over" } else { "under" }, *over_by)
        }
    };

    let mut out = Signals {
        at: stamp(r.at),
        disk: DiskLevel {
            mb: r.disk_mb,
            limit_mb: r.disk_limit_mb,
            fleet: fleet.to_string(),
            fleet_over_by_mb,
            measured_at: r.disk_at.map(stamp),
        },
        cpu: CpuLevel {
            cores,
            usage_usec: cg.map(|c| c.usage_usec),
        },
        memory: match cg {
            Some(c) => MemoryLevel {
                anon: Some(c.anon),
                cache: Some(c.current.saturating_sub(c.anon)),
                high: c.high,
                max: c.max,
                throttled: c.throttled,
                throttled_per_min,
                read_at: Some(stamp(r.at)),
                oom_kills: c.oom_kills,
            },
            // Carried rather than blanked: the next reading's rate is worked out from this one.
            None => prev.map(|p| p.memory.clone()).unwrap_or_default(),
        },
        pids: match cg {
            Some(c) => PidsLevel {
                current: Some(c.pids),
                max: c.pids_max,
            },
            None => prev.map(|p| p.pids.clone()).unwrap_or_default(),
        },
        asks: Vec::new(),
        cleared: BTreeMap::new(),
        updates: Vec::new(),
        clean: r.clean.clone(),
        disk_ask: None,
        notes: Vec::new(),
        housekeeping: String::new(),
        slept: None,
    };

    let prev_ask = |kind: &str| prev.and_then(|p| p.asks.iter().find(|a| a.kind == kind));
    // A crossing keeps its id and start while the band holds, and a new one is minted only on
    // entering it. A disk ask that starts or stops holding commands is the same crossing
    // (SKEIN-1610): the agent was told of it once, and a box whose figure moves across the hold
    // line with every build would otherwise be told again with every build.
    let stamp = |kind: &str, fresh: Ask| -> Ask {
        match prev_ask(kind) {
            Some(before) => Ask {
                since: before.since.clone(),
                crossing_id: before.crossing_id.clone(),
                ..fresh
            },
            None => Ask {
                since: stamp(r.at),
                crossing_id: format!("{kind}-{}", r.at.timestamp_millis()),
                ..fresh
            },
        }
    };

    match disk_band(r) {
        Band::Asked(d) => {
            let room = room(r.clean.as_ref());
            let asked = shrunk(&d, room.as_ref());
            let removable = removable_now(r.clean.as_ref());
            let mut ask = words::disk(&d, &removable, asked, room.as_ref(), r.at);
            // Told, never held, while the fleet has disk: a box over its share is not restricted
            // for it (owner, 2026-12-21). Held only past the floor, and the hold says why first.
            // An ask with no hold words stays unheld: nothing on skein's list can be cleared under
            // the fleet's ask, and a hold then is noise (owner, 2026-11-06).
            ask.hold = match &r.fleet_full {
                Some(full) if !ask.hold.is_empty() => {
                    format!("{}\n\n{}", words::fleet_full(full), ask.hold)
                }
                _ => String::new(),
            };
            out.asks.push(stamp("disk", ask));
        }
        Band::Unknown => out.asks.extend(prev_ask("disk").cloned()),
        Band::NotAsked => {
            out.cleared
                .insert("disk".into(), words::DISK_CLEARED.to_string());
        }
    }
    // Near its own allowance (SKEIN-1455): told to the agent, never asked of the person. Silent
    // while a disk ask stands, which names the same items and the tool; the band is kept, so a box
    // that clears back under is not told again for the same crossing.
    let prev_note = prev.and_then(|p| p.notes.iter().find(|n| n.kind == "disk-near"));
    match near_band(r) {
        Band::Asked((holds, limit)) => {
            let text = match out.asks.iter().any(|a| a.kind == "disk") {
                true => String::new(),
                false => {
                    let mut removable = removable_now(r.clean.as_ref());
                    removable.sort_by_key(|i| std::cmp::Reverse(i.bytes));
                    let room = room(r.clean.as_ref());
                    words::near_limit(holds, limit, &removable, room.as_ref(), r.at)
                }
            };
            let (since, crossing_id) = match prev_note {
                Some(n) => (n.since.clone(), n.crossing_id.clone()),
                None => (
                    out.at.clone(),
                    format!("disk-near-{}", r.at.timestamp_millis()),
                ),
            };
            out.notes.push(Note {
                kind: "disk-near".into(),
                since,
                crossing_id,
                text,
                ..Default::default()
            });
        }
        Band::Unknown => out.notes.extend(prev_note.cloned()),
        Band::NotAsked => {}
    }
    if let Some(note) = tidy_note(prev, r, &out) {
        out.notes.push(note);
    }
    out.housekeeping = before_stop(prev, r);
    if let Some(note) = freed_note(prev, r, &out) {
        out.notes.push(note);
    }
    if let Some(note) = oom_note(prev, r, &out) {
        out.notes.push(note);
    }
    match memory_band(cg, throttled_per_min, prev_rate) {
        Band::Asked((rate, anon, high)) => out
            .asks
            .push(stamp("memory", words::memory(rate, anon, high))),
        Band::Unknown => out.asks.extend(prev_ask("memory").cloned()),
        Band::NotAsked => {
            out.cleared
                .insert("memory".into(), words::MEMORY_CLEARED.to_string());
        }
    }
    match pids_band(cg) {
        Band::Asked((pids, max)) => out.asks.push(stamp("pids", words::pids(pids, max))),
        Band::Unknown => out.asks.extend(prev_ask("pids").cloned()),
        Band::NotAsked => {
            if let Some(c) = cg {
                out.cleared
                    .insert("pids".into(), words::pids_cleared(c.pids));
            }
        }
    }
    out
}

/// The file with the box's disk ask in it, and, when the box is over its own allowance by more
/// than it can clear now, the disk ask's words saying it can ask the owner for more (SKEIN-1425).
///
/// Only for the allowance's ask: when the fleet's disk is over its line, a bigger allowance frees
/// nothing. And only when what can be cleared falls short: the ask's `amount` is already
/// [`shrunk`] to what can be cleared, so it is under the excess exactly then. With nothing at all
/// to clear, the words say only what to do, since the ask has already said nothing can go
/// (SKEIN-1475). Pure.
pub fn with_disk_ask(mut s: Signals, ask: Option<DiskAskView>) -> Signals {
    let excess = match (s.disk.mb, s.disk.limit_mb) {
        (Some(mb), Some(limit)) => mb.saturating_sub(limit),
        _ => 0,
    };
    if let Some(a) = s
        .asks
        .iter_mut()
        .find(|a| a.kind == "disk" && a.why == "allowance")
        .filter(|a| a.amount < excess)
    {
        let line = words::ask_for_more(ask.as_ref(), a.amount == 0);
        a.hold = a
            .hold
            .replace(words::HELD, &format!("{line} {}", words::HELD));
        a.start = a
            .start
            .take()
            .map(|t| t.replace(words::WHERE, &format!("{line} {}", words::WHERE)));
        a.enter = a.enter.take().map(|t| format!("{t} {line}"));
    }
    s.disk_ask = ask;
    s
}

// ------------------------------------------------------------------------------------------------
// The words
// ------------------------------------------------------------------------------------------------

/// What an agent is shown, with integers filled in and nothing else.
///
/// **The owner approved these texts on SKEIN-1055, 2026-09-24**, labelled (1a)–(6) in
/// `feature-wording.md`. Two of the owner's decisions shape them: the `skein_top` and
/// `skein_resources` sentences were left out until those tools shipped, and are in now that they
/// have (SKEIN-1059), and `skein_top`'s now name `skein_resources` with `by: "memory"`, the one
/// tool it folded into (SKEIN-1611); and the closing "This one command was held so you would see
/// this; the next will run." stays. Every argument is a number skein measured, with one exception: the disk
/// ask's [`words::clean_hint`] names the box's biggest cleanable items by path (SKEIN-1356), and a
/// box names its own directories. Only a path of plain characters is named
/// ([`words::nameable`]), so no name can carry a line break or a sentence of its own into the
/// words, and only the box's own items are named, to the box's own agent.
///
/// Every live ask carries all four: a hold, a start line (4), a reminder (5) and an entering line
/// (6). The texts for the cases the first draft did not cover — (4), (5) and (6) for every disk
/// case, memory and the process count, and (1a) with fewer than two other boxes — were approved by
/// the owner on 2026-09-24, and on the same day he decided that every start line (4), not only
/// (1a)'s, ends with "`skein_resources` shows where this box stands." ([`words::WHERE`]).
mod words {
    use super::*;

    pub(super) const HELD: &str =
        "This one command was held so you would see this; the next will run.";

    /// What a box over its own allowance by more than it can clear is told it can do (SKEIN-1425),
    /// or that it has done. `none`: nothing can be cleared at all, and the ask has said so, so the
    /// words are only what to do (SKEIN-1475).
    pub(super) fn ask_for_more(ask: Option<&DiskAskView>, none: bool) -> String {
        const SHORT: &str = "Clearing will not bring this box under its share";
        if none {
            return match ask.map(|a| (a.state.as_str(), a.mb)) {
                Some(("waiting", mb)) => format!("Its ask for {} is with the owner.", gib(mb)),
                Some(("denied", mb)) => format!(
                    "The owner denied its ask for {}; ask again with what changed.",
                    gib(mb)
                ),
                _ => "To ask the owner for a bigger allowance, call `skein_request_disk`."
                    .to_string(),
            };
        }
        match ask.map(|a| (a.state.as_str(), a.mb)) {
            Some(("waiting", mb)) => format!("{SHORT}; its ask for {} is with the owner.", gib(mb)),
            Some(("denied", mb)) => format!(
                "{SHORT}; the owner denied its ask for {}; clear what it can, or ask again with \
                 what changed.",
                gib(mb)
            ),
            _ => format!("{SHORT}; to ask the owner for more, call `skein_request_disk`."),
        }
    }

    /// The first paragraph of a disk ask's hold while the fleet's disk is below its floor: the only
    /// time a disk ask holds anything (owner, 2026-12-21).
    pub(super) fn fleet_full(full: &crate::health::NearlyFull) -> String {
        format!(
            "skein: the fleet's disk is nearly full. {} can still be written, of {}, and skein \
             keeps {} free so that no box's writes fail, so heavy writes wait until space is \
             freed. The owner has been asked in the Inbox.",
            gib(full.avail),
            gib(full.total),
            gib(full.floor)
        )
    }

    /// The last sentence of every start line (4), whatever the ask (owner, 2026-09-24).
    pub(super) const WHERE: &str = "`skein_resources` shows where this box stands.";

    /// A count as a person reads it: `8,192`.
    pub(super) fn count(n: u64) -> String {
        let digits = n.to_string();
        let mut out = String::new();
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(c);
        }
        out
    }

    /// Bytes as `gib` prints MiB, so a figure here and on the health row read the same.
    fn bytes(b: u64) -> String {
        gib(b / (1024 * 1024))
    }

    /// The end of (1a)'s second sentence: "; 2 other boxes have been asked for the rest", with one
    /// other box in the singular and no clause at all when this box was asked alone (owner,
    /// 2026-09-24): "0 other boxes have been asked for the rest" would say there is a rest.
    fn others_asked(n: usize) -> String {
        match n {
            0 => String::new(),
            1 => "; 1 other box has been asked for the rest".to_string(),
            n => format!("; {n} other boxes have been asked for the rest"),
        }
    }

    /// Whether a cleanable item's path may be named in the words: short, and nothing but the
    /// characters a path of a cache or a build directory is made of. A box chooses the names of
    /// its own directories, so anything else is left out rather than quoted.
    pub(super) fn nameable(shown: &str) -> bool {
        !shown.is_empty()
            && shown.len() <= 120
            && shown
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "/~._+@-".contains(c))
    }

    /// How many items a list for the agent names; `skein_clean` with no paths lists the rest.
    const NAMED: usize = 6;

    /// The disk ask's pointer to `skein_clean`, with the items its agent may remove now (SKEIN-1356,
    /// SKEIN-1814): up to [`NAMED`], biggest first, each with its facts, for the agent to judge
    /// which are stale. No verdict and no order of its own: the agent decides.
    pub(super) fn clean_hint(removable: &[CleanItem], now: DateTime<Utc>) -> String {
        let (listed, rest) = lines(removable, now);
        if listed.is_empty() {
            return CLEAN.to_string();
        }
        format!(
            "{CLEAN} What it can remove now, biggest first:\n{listed}\n{}",
            choose(rest)
        )
    }

    /// A list on one line, for the monitor: `first: a | b. Which…`.
    pub(super) fn one_line(text: &str) -> String {
        text.replace(":\n- ", ": ")
            .replace("\n- ", " | ")
            .replace('\n', ". ")
    }

    /// The closing line of every list: the agent picks, and how to see the rest.
    fn choose(rest: usize) -> String {
        let mut text =
            "Which of these are stale is yours to judge: call `skein_clean` with `paths` set to \
             the ones you choose, named as listed."
                .to_string();
        match rest {
            0 => {}
            1 => text.push_str(" `skein_clean` with no paths lists 1 more."),
            n => text.push_str(&format!(" `skein_clean` with no paths lists {n} more.")),
        }
        text
    }

    /// The first [`NAMED`] of `items` whose names can be said, one line each, and how many more
    /// could have been.
    fn lines(items: &[CleanItem], now: DateTime<Utc>) -> (String, usize) {
        let nameable_items: Vec<&CleanItem> = items
            .iter()
            .filter(|i| nameable(&i.shown) && nameable(&i.path))
            .collect();
        let listed: Vec<String> = nameable_items
            .iter()
            .take(NAMED)
            .map(|i| format!("- {}", candidate(i, now)))
            .collect();
        (
            listed.join("\n"),
            nameable_items.len().saturating_sub(NAMED),
        )
    }

    /// How long ago `stamp` was at `now`: `5m ago`, `3h ago`, `2d ago`. Empty when it cannot be
    /// read.
    fn ago(stamp: &str, now: DateTime<Utc>) -> String {
        let Ok(then) = DateTime::parse_from_rfc3339(stamp) else {
            return String::new();
        };
        let secs = (now - then.with_timezone(&Utc)).num_seconds().max(0);
        match secs {
            s if s < 60 => "just now".to_string(),
            s if s < 3600 => format!("{}m ago", s / 60),
            s if s < 86400 => format!("{}h ago", s / 3600),
            s => format!("{}d ago", s / 86400),
        }
    }

    /// One item as the agent is told it: its name, kind, size and when it was last touched, then
    /// what skein can tell about it, and nothing it guesses (SKEIN-1814):
    /// `~/.cache/skein/claude/claude-1000/-p/x: scratchpad, 1.0G, last touched 2d ago; session
    /// not running, transcript last written 2d ago`.
    pub(super) fn candidate(i: &CleanItem, now: DateTime<Utc>) -> String {
        let mut head = format!("{}: {}, {}", i.shown, i.kind, gib_up(i.bytes.div_ceil(MIB)));
        let touched = ago(&i.used_at, now);
        if !touched.is_empty() {
            head.push_str(&format!(", last touched {touched}"));
        }
        let mut facts: Vec<String> = Vec::new();
        if i.live {
            facts.push(match (i.held_by.as_str(), i.unreadable.as_str()) {
                ("", "") if i.jobs_unread => {
                    "may be in use: skein cannot read the fleet's heavy-work queue".to_string()
                }
                ("", "") => "in use now".to_string(),
                ("", who) => format!("may be in use: skein cannot read {who}"),
                (by, _) => format!("in use now by {by}"),
            });
        }
        if i.kind == "scratchpad" {
            facts.push(
                match i.session_running {
                    true => "session running",
                    false => "session not running",
                }
                .to_string(),
            );
            facts.push(match ago(&i.transcript_at, now).as_str() {
                "" => "no transcript".to_string(),
                when => format!("transcript last written {when}"),
            });
        }
        match (i.branch.as_str(), i.merged.as_str()) {
            ("", "") => {}
            ("", merged) => facts.push(merged.to_string()),
            (branch, "") => facts.push(format!("branch {branch}")),
            (branch, merged) => facts.push(format!("branch {branch}, {merged}")),
        }
        match i.uncommitted {
            Some(true) => facts.push("uncommitted changes".to_string()),
            Some(false) => facts.push("nothing uncommitted".to_string()),
            None => {}
        }
        match i.unpushed {
            Some(true) => facts.push("unpushed commits".to_string()),
            Some(false) => facts.push("nothing unpushed".to_string()),
            None => {}
        }
        if i.worktree_gone {
            facts.push("its worktree is gone".to_string());
        }
        if nameable(&i.worktree) {
            facts.push(format!("worktree {}", i.worktree));
        }
        if !i.fact.is_empty() {
            facts.push(i.fact.clone());
        }
        match facts.is_empty() {
            true => head,
            false => format!("{head}; {}", facts.join(", ")),
        }
    }

    /// The note for what has come free while a disk ask stands ([`freed_note`]): the items, each
    /// with its facts, how much that comes to, and how to remove them. Empty when none can be
    /// named.
    pub(super) fn freed(items: &[CleanItem], now: DateTime<Utc>) -> String {
        let (listed, rest) = lines(items, now);
        if listed.is_empty() {
            return String::new();
        }
        let bytes: u64 = items
            .iter()
            .filter(|i| nameable(&i.shown) && nameable(&i.path))
            .take(NAMED)
            .map(|i| i.bytes)
            .sum();
        format!(
            "skein: these are no longer in use, so {} more of this box's disk can be cleared \
             now:\n{listed}\n{}",
            gib_up(bytes.div_ceil(MIB)),
            choose(rest)
        )
    }

    /// The sentence every disk ask's hold, start and entering line carries (SKEIN-1356).
    pub(super) const CLEAN: &str = "`skein_clean` lists the caches, build output and scratchpads \
                                    this box can remove, and removes them.";

    /// The note for a box at [`DISK_NEAR_PCT`] of its allowance and not over it (SKEIN-1455):
    /// what it holds, how much of that can go now, and [`clean_hint`]'s items and call. With
    /// nothing on skein's list to remove, it says so; unlisted, it names the tool.
    pub(super) fn near_limit(
        holds: u64,
        limit: u64,
        removable: &[CleanItem],
        room: Option<&Room>,
        now: DateTime<Utc>,
    ) -> String {
        let standing = format!(
            "skein: this box holds {} of its {} share of the fleet's disk",
            gib_up(holds),
            gib(limit)
        );
        match room {
            None => format!("{standing}; clear what it does not need before it goes over. {CLEAN}"),
            Some(r) if removable.is_empty() => match r.live {
                0 => format!("{standing}, and nothing skein lists can be removed now. {WHERE}"),
                _ => format!(
                    "{standing}; {}, so nothing skein lists can be removed now. {WHERE}",
                    in_use(r)
                ),
            },
            Some(_) => format!(
                "{standing}; {} of it can be removed now, before it goes over. {}",
                gib_up(clearable_bytes(removable).div_ceil(MIB)),
                clean_hint(removable, now)
            ),
        }
    }

    /// The housekeeping note's first line (SKEIN-1477, SKEIN-1814).
    pub(super) const HOUSEKEEPING: &str = "skein: housekeeping.";

    /// The Stop hook's first line (SKEIN-1814).
    pub(super) const BEFORE_STOP: &str = "skein: before you stop, clear what is stale.";

    /// A list for the agent to judge, after `lead`: every item on the box's list, in use or not,
    /// biggest first, each with its facts; how to remove the ones it chooses; and that a worktree
    /// can go too, which `skein_clean` never removes. Empty when none can be named.
    pub(super) fn housekeeping(lead: &str, items: &[CleanItem], now: DateTime<Utc>) -> String {
        let (listed, rest) = lines(items, now);
        if listed.is_empty() {
            return String::new();
        }
        let mut text = format!(
            "{lead} What this box can remove and make again, biggest first, with what skein \
             can tell about each:\n{listed}\n{}",
            choose(rest)
        );
        let named = items
            .iter()
            .filter(|i| nameable(&i.shown) && nameable(&i.path))
            .take(NAMED);
        if named.into_iter().any(|i| nameable(&i.worktree)) {
            text.push_str(
                " A worktree can go too, with `git worktree remove <worktree>`; git refuses while \
                 anything in it is uncommitted.",
            );
        }
        text
    }

    /// The disk ask's words for asking `asked` MiB, with `room` what skein's list says the box
    /// can do about it now (SKEIN-1391). With nothing in use, the owner's approved words with the
    /// shrunk figure; with some, the words that say how much of the box is in use and by what;
    /// with nothing to clear, [`nothing_to_clear`]'s.
    pub(super) fn disk(
        d: &DiskAsk,
        removable: &[CleanItem],
        asked: u64,
        room: Option<&Room>,
        now: DateTime<Utc>,
    ) -> Ask {
        if let Some(room) = room.filter(|_| asked == 0) {
            return nothing_to_clear(d, room);
        }
        let hint = clean_hint(removable, now);
        let mut ask = match room.filter(|r| r.live > 0) {
            None => {
                let mut ask = disk_words(&with_asked(d, asked));
                ask.amount = asked;
                ask
            }
            Some(room) => live_words(d, asked, room),
        };
        ask.live_mb = room.map_or(0, |r| r.live);
        // Before the closing sentence of the hold and the start line, which the owner fixed
        // (`HELD`, `WHERE`); at the end of the entering line.
        ask.hold = ask.hold.replace(HELD, &format!("{hint} {HELD}"));
        ask.start = ask
            .start
            .map(|s| s.replace(WHERE, &format!("{hint} {WHERE}")));
        // The monitor prints the entering line, and each line it prints is an event of its own.
        ask.enter = ask.enter.map(|e| format!("{e} {}", one_line(&hint)));
        ask
    }

    /// "3.0G of it is in use now", and when skein knows what is using it, ", by cargo (pid
    /// 1234)" after it (SKEIN-1475). A clause of its own, never inside parentheses: the holder
    /// carries its own. What is held only because the job queue or one of the box's processes
    /// cannot be read is said apart, with that reason (SKEIN-2051).
    pub(super) fn in_use(room: &Room) -> String {
        let mut said = match (in_use_now(room), room.by.as_str()) {
            (0, _) => String::new(),
            (used, "") => format!("{} of it is in use now", gib_up(used)),
            (used, by) => format!("{} of it is in use now, by {by}", gib_up(used)),
        };
        let process = format!("skein cannot read {}", room.unread_who);
        for (mib, why) in [
            (room.process_unread, process.as_str()),
            (room.queue_unread, QUEUE_UNREAD),
        ] {
            if mib == 0 {
                continue;
            }
            said = match said.as_str() {
                "" => format!("{} of it may be in use: {why}", gib_up(mib)),
                before => format!("{before}, and {} more may be: {why}", gib_up(mib)),
            };
        }
        said
    }

    /// What of `room`'s `live` something was found using.
    fn in_use_now(room: &Room) -> u64 {
        room.live
            .saturating_sub(room.queue_unread + room.process_unread)
    }

    /// Why something nothing was found using is held all the same (`CleanItem::jobs_unread`), as
    /// `skein_clean`'s refusal says it.
    const QUEUE_UNREAD: &str = "skein cannot read the fleet's heavy-work queue to tell whether a \
                                skein-job is waiting to run in it";

    /// `d` asking `asked` MiB: the fleet's share or the excess replaced. An every-box ask's words
    /// name what the box holds, not an amount, so it is unchanged.
    fn with_asked(d: &DiskAsk, asked: u64) -> DiskAsk {
        match d {
            DiskAsk::Share(s) => DiskAsk::Share(Share {
                free: asked,
                ..s.clone()
            }),
            DiskAsk::EveryBox(_) => d.clone(),
            DiskAsk::Allowance { holds, limit, .. } => DiskAsk::Allowance {
                excess: asked,
                holds: *holds,
                limit: *limit,
            },
        }
    }

    /// Nothing on skein's list can be cleared now (SKEIN-1391): the box is told where it stands,
    /// with what `room` says is in use now.
    ///
    /// Over its own allowance it is held only while the fleet's disk is below its floor, and
    /// [`with_disk_ask`] adds what it can do: ask for a bigger allowance. Under the fleet's ask it
    /// is never held (owner, 2026-11-06): a bigger allowance frees nothing on the fleet's disk and
    /// nothing can be cleared, so a hold would be noise. `amount` is zero, so nothing reads it as
    /// a figure to clear.
    fn nothing_to_clear(d: &DiskAsk, room: &Room) -> Ask {
        let stands = match d {
            DiskAsk::Allowance { holds, limit, .. } => format!(
                "this box holds {} against its {} share",
                gib_up(*holds),
                gib(*limit)
            ),
            DiskAsk::Share(s) | DiskAsk::EveryBox(s) => format!(
                "the fleet's disk is {} over what it can spare and this box holds {} of it",
                gib_up(s.over_by),
                gib(s.holds)
            ),
        };
        let (said, told) = match room.live {
            0 => {
                let said = format!("skein: {stands}, and nothing skein lists can be cleared now.");
                (said.clone(), said)
            }
            _ => {
                let said = format!(
                    "skein: {stands}; {}, so nothing skein lists can be cleared.",
                    in_use(room)
                );
                let mut told = said.clone();
                if in_use_now(room) > 0 {
                    told.push_str(" What is in use can be cleared once nothing has it open.");
                }
                if room.process_unread > 0 {
                    told.push_str(&format!(
                        " {} has to end before skein can tell: stop it if you started it, or ask \
                         the person.",
                        room.unread_who
                    ));
                }
                if room.queue_unread > 0 {
                    told.push_str(
                        " The owner's Fleet page says why the queue cannot be read and what to do.",
                    );
                }
                (said, told)
            }
        };
        let hold = match d {
            DiskAsk::Allowance { .. } => format!("{said} {HELD}"),
            DiskAsk::Share(_) | DiskAsk::EveryBox(_) => String::new(),
        };
        Ask {
            kind: "disk".into(),
            why: disk_words(d).why,
            amount: 0,
            live_mb: room.live,
            hold,
            start: Some(format!("{told} {WHERE}")),
            remind: Some(told.clone()),
            enter: Some(told),
            ..Default::default()
        }
    }

    /// Some of the box is in use now and `asked` MiB can be cleared (SKEIN-1391): the approved
    /// shape of each ask, saying how much is in use, by what when skein knows (SKEIN-1475), and
    /// that only `asked` can go.
    fn live_words(d: &DiskAsk, asked: u64, room: &Room) -> Ask {
        let z = gib_up(asked);
        let used = in_use(room);
        let (why, hold, start, remind, enter) = match d {
            DiskAsk::Allowance { holds, limit, .. } => (
                "allowance",
                format!(
                    "skein: clear {z} of storage you are not using before you continue. This box \
                     holds {} against its {} share of the fleet's disk; {used}, and {z} can be \
                     cleared now. {HELD}",
                    gib_up(*holds),
                    gib(*limit),
                ),
                format!(
                    "skein: before you start, this box is asked to clear {z} of storage it is not \
                     using. It holds {} against its {} share of the fleet's disk; {used}, and {z} \
                     can be cleared now. {WHERE}",
                    gib_up(*holds),
                    gib(*limit),
                ),
                format!(
                    "skein: still asked of this box: clear {z} of storage. It holds {}; {used}.",
                    gib_up(*holds),
                ),
                format!(
                    "skein: this box holds {} against its {} share of the fleet's disk; {used}. \
                     Clear the {z} that can be cleared now.",
                    gib_up(*holds),
                    gib(*limit),
                ),
            ),
            DiskAsk::Share(s) | DiskAsk::EveryBox(s) => (
                if s.every_box {
                    "fleet-every-box"
                } else {
                    "fleet"
                },
                format!(
                    "skein: clear {z} of storage you are not using before you continue — build \
                     outputs, caches, and any containers or volumes you started. The fleet's disk \
                     is {} over what it can spare, and this box holds {} of it; {used}, and {z} \
                     can be cleared now{}. {HELD}",
                    gib_up(s.over_by),
                    gib(s.holds),
                    match s.every_box {
                        true => "; every box has been asked".to_string(),
                        false => others_asked(s.others),
                    },
                ),
                format!(
                    "skein: before you start, this box is asked to clear {z} of storage it is not \
                     using. The fleet's disk is {} over what it can spare and this box holds {}; \
                     {used}, and {z} can be cleared now. {WHERE}",
                    gib_up(s.over_by),
                    gib(s.holds),
                ),
                format!(
                    "skein: still asked of this box: clear {z} of storage. It holds {}; {used}.",
                    gib(s.holds),
                ),
                format!(
                    "skein: the fleet's disk is over its line; this box is asked to clear the {z} \
                     it can clear now, and {used}."
                ),
            ),
        };
        Ask {
            kind: "disk".into(),
            why: why.into(),
            amount: asked,
            hold,
            start: Some(start),
            remind: Some(remind),
            enter: Some(enter),
            ..Default::default()
        }
    }

    /// The owner's approved words (SKEIN-1055) before [`clean_hint`] is added.
    pub(super) fn disk_words(d: &DiskAsk) -> Ask {
        match d {
            // (1a), (4), (5), (6).
            DiskAsk::Share(s) => Ask {
                kind: "disk".into(),
                why: "fleet".into(),
                amount: s.free,
                hold: format!(
                    "skein: clear {free} of storage you are not using before you continue — build \
                     outputs, caches, and any containers or volumes you started. The fleet's disk \
                     is {over} over what it can spare, and this box holds {holds} of it{others}. \
                     {HELD}",
                    free = gib_up(s.free),
                    over = gib_up(s.over_by),
                    holds = gib(s.holds),
                    others = others_asked(s.others),
                ),
                // (4) as approved, with its last sentence: `skein_resources` shipped with
                // SKEIN-1059, which is when the owner said it could be restored (2026-09-24). Every
                // other start line ends with the same sentence, by the owner's decision that day.
                start: Some(format!(
                    "skein: before you start, this box is asked to clear {free} of storage it is \
                     not using. The fleet's disk is {over} over what it can spare and this box \
                     holds {holds}. {WHERE}",
                    free = gib_up(s.free),
                    over = gib_up(s.over_by),
                    holds = gib(s.holds),
                )),
                remind: Some(format!(
                    "skein: still asked of this box: clear {} of storage (it holds {}).",
                    gib_up(s.free),
                    gib(s.holds)
                )),
                enter: Some(format!(
                    "skein: the fleet's disk is over its line; this box is asked to clear {} it \
                     is not using.",
                    gib_up(s.free)
                )),
                ..Default::default()
            },
            // (1b), (4), (5), (6).
            DiskAsk::EveryBox(s) => Ask {
                kind: "disk".into(),
                why: "fleet-every-box".into(),
                amount: s.holds,
                hold: format!(
                    "skein: clear what you can of the {holds} this box holds before you continue — \
                     build outputs, caches, and any containers or volumes you started. The fleet's \
                     disk is {over} over what it can spare, and every box has been asked. {HELD}",
                    holds = gib(s.holds),
                    over = gib_up(s.over_by),
                ),
                start: Some(format!(
                    "skein: before you start, this box is asked to clear what it can of the \
                     {holds} it holds. The fleet's disk is {over} over what it can spare, and \
                     every box has been asked. {WHERE}",
                    holds = gib(s.holds),
                    over = gib_up(s.over_by),
                )),
                remind: Some(format!(
                    "skein: still asked of this box: clear what you can of the {} it holds.",
                    gib(s.holds)
                )),
                enter: Some(format!(
                    "skein: the fleet's disk is over its line; this box is asked to clear what it \
                     can of the {} it holds.",
                    gib(s.holds)
                )),
                ..Default::default()
            },
            // (1c), (4), (5), (6). Its own (6): the fleet's line is not why this box is asked.
            // What it holds is rounded up too, so a box a little over never reads as holding no more
            // than its share ("holds 10.0G against its 10.0G share").
            DiskAsk::Allowance {
                excess,
                holds,
                limit,
            } => Ask {
                kind: "disk".into(),
                why: "allowance".into(),
                amount: *excess,
                hold: format!(
                    "skein: clear {} of storage you are not using before you continue. This box \
                     holds {} against its {} share of the fleet's disk. {HELD}",
                    gib_up(*excess),
                    gib_up(*holds),
                    gib(*limit),
                ),
                start: Some(format!(
                    "skein: before you start, this box is asked to clear {} of storage it is not \
                     using. It holds {} against its {} share of the fleet's disk. {WHERE}",
                    gib_up(*excess),
                    gib_up(*holds),
                    gib(*limit),
                )),
                remind: Some(format!(
                    "skein: still asked of this box: clear {} of storage (it holds {}).",
                    gib_up(*excess),
                    gib_up(*holds)
                )),
                enter: Some(format!(
                    "skein: this box holds {} against its {} share of the fleet's disk; clear {} \
                     it is not using.",
                    gib_up(*holds),
                    gib(*limit),
                    gib_up(*excess),
                )),
                ..Default::default()
            },
        }
    }

    /// (2), (4), (5) and (6).
    pub(super) fn memory(rate: f64, anon: u64, high: u64) -> Ask {
        let rate = rate.round() as u64;
        Ask {
            kind: "memory".into(),
            amount: rate,
            hold: format!(
                "skein: stop processes you no longer need before you start more. This box is being \
                 slowed for memory, {} times a minute, and holds {}; the kernel slows it above {}. \
                 `skein_resources` with `by: \"memory\"` lists this box's largest processes. {HELD}",
                count(rate),
                bytes(anon),
                bytes(high),
            ),
            start: Some(format!(
                "skein: before you start, this box is being slowed for memory ({} throttles a \
                 minute) and holds {}; stop processes you no longer need before you start more. \
                 {WHERE}",
                count(rate),
                bytes(anon),
            )),
            remind: Some(format!(
                "skein: still asked of this box: stop processes you no longer need (slowed for \
                 memory, {} throttles a minute).",
                count(rate)
            )),
            enter: Some(format!(
                "skein: this box is being slowed for memory ({} throttles a minute); stop \
                 processes you no longer need.",
                count(rate)
            )),
            ..Default::default()
        }
    }

    /// (3), (4), (5) and (6).
    pub(super) fn pids(pids: u64, max: u64) -> Ask {
        Ask {
            kind: "pids".into(),
            amount: pids,
            hold: format!(
                "skein: end processes you started and no longer need before you start more. This \
                 box is running {} processes against a limit of {}, and past that nothing in it \
                 can start a new one. `skein_resources` with `by: \"memory\"` lists the ones with \
                 no parent. {HELD}",
                count(pids),
                count(max),
            ),
            start: Some(format!(
                "skein: before you start, this box is running {} of its {} processes; end the \
                 ones you no longer need. {WHERE}",
                count(pids),
                count(max)
            )),
            remind: Some(format!(
                "skein: still asked of this box: end processes you no longer need ({} of {}).",
                count(pids),
                count(max)
            )),
            enter: Some(format!(
                "skein: this box is running {} of its {} processes; end the ones you no longer \
                 need.",
                count(pids),
                count(max)
            )),
            ..Default::default()
        }
    }

    /// (6), leaving each band.
    pub(super) const DISK_CLEARED: &str =
        "skein: the fleet's disk no longer needs anything from this box. Nothing more is asked.";
    pub(super) const MEMORY_CLEARED: &str =
        "skein: this box is no longer being slowed for memory. Nothing more is asked.";
    pub(super) fn pids_cleared(pids: u64) -> String {
        format!(
            "skein: this box is back to {} processes. Nothing more is asked.",
            count(pids)
        )
    }
}

// ------------------------------------------------------------------------------------------------
// Reading and writing the file, and the loop
// ------------------------------------------------------------------------------------------------

/// The file as it stands. Unreadable reads as absent: the next write starts the bands afresh, which
/// costs at most a repeated hold, never a missed one.
pub fn read(state: &Path) -> Option<Signals> {
    let raw = std::fs::read_to_string(signal_path(state)).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Work out and write one box's file from its previous one and a reading.
pub fn write_box(state: &Path, r: &Reading) -> Result<Signals, String> {
    write_box_with(state, r, Vec::new(), None)
}

/// [`write_box`] with the versions a restart would move the box onto, and the box's disk ask.
pub fn write_box_with(
    state: &Path,
    r: &Reading,
    updates: Vec<Update>,
    disk_ask: Option<DiskAskView>,
) -> Result<Signals, String> {
    write_box_slept(state, r, updates, disk_ask, &[])
}

/// [`write_box_with`] with the pauses skein-server's [`crate::jobs::pulse::PULSE`] has seen, from
/// which the file's `slept` is worked out (SKEIN-1874).
pub fn write_box_slept(
    state: &Path,
    r: &Reading,
    updates: Vec<Update>,
    disk_ask: Option<DiskAskView>,
    pauses: &[crate::jobs::pulse::Happened],
) -> Result<Signals, String> {
    let prev = read(state);
    let mut signals = with_disk_ask(next(prev.as_ref(), r), disk_ask);
    signals.updates = updates;
    signals.slept =
        crate::jobs::pulse::slept(prev.as_ref().and_then(|p| p.slept.as_ref()), pauses, r.at);
    let path = signal_path(state);
    let dir = path
        .parent()
        .ok_or_else(|| format!("{} has no directory", path.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let bytes = serde_json::to_vec_pretty(&signals).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&path, dir, &bytes)?;
    Ok(signals)
}

/// The longest a box's list is carried, however slow the fleet is to list. A box removes nothing by
/// a list older than fifteen minutes (`skein-mcp` refuses it), and two ticks may pass
/// before a list that is due is made.
pub const CLEAN_LIST_MAX: Duration = Duration::from_secs(12 * 60);

/// How long each box's last listing took, by fleet root and box: a test pins a root of its own.
static LISTING_TOOK: std::sync::Mutex<BTreeMap<(String, String), Duration>> =
    std::sync::Mutex::new(BTreeMap::new());

/// How old a box's list may be: [`CLEAN_LIST_EVERY`], or longer when listing them all takes long
/// (`util::paced`), and [`CLEAN_LIST_MAX`] at most. By the whole fleet's cost and not the box's own: a list's age runs from the
/// start of its tick, so with fifteen boxes that take four minutes between them every list would be
/// due again at the tick after.
fn list_every() -> Duration {
    let root = crate::fleet::fleet_root();
    let took = LISTING_TOOK.lock().unwrap_or_else(|e| e.into_inner());
    let all = took.iter().filter(|((of, _), _)| *of == root);
    crate::util::paced(CLEAN_LIST_EVERY, all.map(|(_, t)| *t).sum()).min(CLEAN_LIST_MAX)
}

/// Box `name`'s [`CleanList`] for this tick: its items listed again when the previous list is
/// [`list_every`] old or missing, carried otherwise; and the fact about its repo's other
/// boxes read again every tick, since that is what the plugin's refusal turns on.
///
/// `repo_caches` measures each repo's shared cache once per tick, however many of its boxes are
/// listed in it, and `procs` is the process table, read by the first box of the tick that has
/// something listed and shared by the rest. `None` when the box has no directory in the fleet.
pub(crate) fn clean_list(
    name: &Name,
    prev: Option<&CleanList>,
    liveness: &std::collections::HashMap<String, bool>,
    at: DateTime<Utc>,
    repo_caches: &mut BTreeMap<String, Option<crate::fleet::RepoCache>>,
    repo_tools: &mut BTreeMap<String, Option<crate::fleet::RepoTools>>,
    procs: &mut Option<crate::fleet::BoxProcesses>,
) -> Option<CleanList> {
    // Only by age. What the box removed since is taken off the carried list below
    // ([`drop_gone`]): cargo removes an old session at nearly every build, and listing a whole box
    // for each one is tens of thousands of directories a minute (SKEIN-2029).
    let fresh = prev.filter(|p| {
        minutes_since(Some(p.at.as_str()), at)
            .is_some_and(|m| m * 60.0 < list_every().as_secs_f64())
    });
    let mut list = match fresh {
        Some(p) => p.clone(),
        None => {
            let began = std::time::Instant::now();
            let table = procs.get_or_insert_with(crate::fleet::box_processes);
            let items = crate::fleet::box_cleanables_with_parts(name, table).ok()?;
            let items = with_facts(name, items);
            let cache = crate::fleet::repo_cache_for_box(name, liveness, repo_caches)
                .ok()
                .flatten();
            let list = CleanList {
                at: stamp(at),
                box_root: crate::fleet::box_root(name),
                items,
                repo_cache: cache.map(|rc| RepoCacheList {
                    path: rc.path,
                    bytes: rc.items.iter().map(|i| i.bytes).sum(),
                    items: rc.items.into_iter().map(CleanItem::from).collect(),
                    others_running: 0,
                    others_unknown: 0,
                    none_running_at: prev
                        .and_then(|p| p.repo_cache.as_ref())
                        .and_then(|c| c.none_running_at.clone()),
                }),
                repo_tools: crate::repos::repo_for_box(name)
                    .and_then(|repo| {
                        repo_tools
                            .entry(repo.id.clone())
                            .or_insert_with(|| crate::fleet::repo_tools(&repo.id))
                            .clone()
                    })
                    .map(|t| RepoToolsList {
                        path: t.path,
                        bytes: t.bytes,
                        unused_after_days: t.unused_after_days,
                        versions: t.unused.into_iter().map(ToolVersionItem::from).collect(),
                        open_checked_at: None,
                        unreadable: String::new(),
                    }),
                terminals: Vec::new(),
            };
            LISTING_TOOK
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    (crate::fleet::fleet_root(), name.to_string()),
                    began.elapsed(),
                );
            list
        }
    };
    drop_gone(&mut list);
    mark_live(&mut list, name, procs);
    if let Some(rc) = list.repo_cache.as_mut() {
        let (running, unknown) = crate::fleet::others_of_box(name, liveness);
        rc.others_running = running.len();
        rc.others_unknown = unknown.len();
        if running.is_empty() && unknown.is_empty() {
            rc.none_running_at = Some(stamp(at));
        }
    }
    Some(list)
}

/// Whether an item on `list`, or one of an item's `parts`, is no longer there: the box removed it
/// since skein listed it. A clean of old build copies leaves its item's `path` in place, so its
/// parts are what show it ran (SKEIN-1609).
fn any_gone(list: &CleanList) -> bool {
    list.items.iter().any(|i| {
        std::fs::symlink_metadata(&i.path).is_err()
            || i.parts
                .iter()
                .any(|p| std::fs::symlink_metadata(p).is_err())
    })
}

/// Whether this box must be measured afresh on this tick: its last file asks it for disk or tells
/// it that it is near its share, and it removed something that file listed. Its disk figure, up to
/// five minutes old, still counts what is gone, and the ask would ask for it again (2026-11-13: a
/// box that had just freed 15.5G was held for 5.4G more). The box is walked alone, not the fleet
/// (`fleet::fleet_disk_measured`). A box told nothing waits for the fleet's own walk, whose moment
/// is beside the figure: every build removes something, and no word turns on it (SKEIN-2029).
fn measure_afresh(prev: Option<&Signals>) -> bool {
    prev.is_some_and(|p| {
        let told = p.asks.iter().any(|a| a.kind == "disk")
            || p.notes.iter().any(|n| n.kind == "disk-near");
        told && p.clean.as_ref().is_some_and(any_gone)
    })
}

/// Take off the list what is no longer there, checked every tick: a carried list is up to
/// [`list_every`] old, and an ask must never name a path the box has already removed
/// (2026-11-13: a command was held naming two 7G build folders the box had removed a minute before).
///
/// An item some of whose `parts` are gone keeps the rest, at their size now, and the build folder
/// it is part of is smaller by what went. Only the parts left are measured.
fn drop_gone(list: &mut CleanList) {
    for i in 0..list.items.len() {
        let item = &list.items[i];
        let parts: Vec<String> = item
            .parts
            .iter()
            .filter(|p| std::fs::symlink_metadata(p).is_ok())
            .cloned()
            .collect();
        if parts.len() == item.parts.len() {
            continue;
        }
        let left = crate::fleet::parts_bytes(&parts);
        let freed = item.bytes.saturating_sub(left);
        let folder = enclosing(item, &list.items).map(|f| f.path.clone());
        for f in list.items.iter_mut() {
            if folder.as_ref() == Some(&f.path) {
                f.bytes = f.bytes.saturating_sub(freed);
            }
        }
        list.items[i].parts = parts;
        list.items[i].bytes = left;
    }
    list.items
        .retain(|i| i.kind != crate::fleet::OLD_BUILD_COPIES_KIND || !i.parts.is_empty());
    list.items
        .retain(|i| std::fs::symlink_metadata(&i.path).is_ok());
}

/// Mark each of box `name`'s items live or not, read every tick like the repo's other boxes in
/// [`clean_list`]: a build starts and ends, and a process starts using a directory, between two
/// walks of the items. Live is a build running in it (`fleet::live_builds`, its cargo lock, which
/// spans the gaps between rustc runs) or one of the box's own processes running from it, working
/// in it or holding a file in it open (`fleet::BoxProcesses::in_use`, SKEIN-1461), whatever its
/// kind; and a scratchpad's session running, by a process of the box carrying its id
/// (`fleet::BoxProcesses::sessions`, SKEIN-1814). `procs` is read from `/proc` here when the tick
/// has not read it yet.
fn mark_live(list: &mut CleanList, name: &str, procs: &mut Option<crate::fleet::BoxProcesses>) {
    let tools = list
        .repo_tools
        .as_ref()
        .is_some_and(|t| !t.versions.is_empty());
    list.terminals = match list.items.is_empty() && !tools {
        true => Vec::new(),
        false => procs
            .get_or_insert_with(crate::fleet::box_processes)
            .terminals(name),
    };
    if list.items.is_empty() {
        return;
    }
    // Old build copies are a profile directory (`<target>/debug`): its build's lock is read from
    // the build directory above it, as a whole build directory's is.
    let lock_dir = |i: &CleanItem| match i.kind.as_str() {
        crate::fleet::OLD_BUILD_COPIES_KIND => {
            Path::new(&i.path).parent().map(|p| p.display().to_string())
        }
        "build output" => Some(i.path.clone()),
        _ => None,
    };
    let builds: Vec<String> = list.items.iter().filter_map(lock_dir).collect();
    let builds: Vec<&str> = builds.iter().map(String::as_str).collect();
    let built = crate::fleet::live_builds(&builds);
    let paths: Vec<&str> = list.items.iter().map(|i| i.path.as_str()).collect();
    let procs = procs.get_or_insert_with(crate::fleet::box_processes);
    let held = procs.holders(name, &paths);
    let used = &held.by;
    let sessions = procs.sessions(name);
    for item in list.items.iter_mut() {
        // A scratchpad is named for its session (SKEIN-1814).
        let pad = item.kind == "scratchpad";
        item.session_running = pad
            && Path::new(&item.path)
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| sessions.by.contains_key(n));
        let building = lock_dir(item).is_some_and(|d| built.contains(&d));
        item.live = building || used.contains_key(&item.path);
        // A process found using it is named; a build seen only by its lock is cargo's (SKEIN-1475).
        item.held_by = match used.get(&item.path) {
            Some(by) => by.clone(),
            None if item.live => "a cargo build".to_string(),
            None => String::new(),
        };
        // Nothing found using it, and a process of the box skein may not read, which may be: not
        // known to be free, so live, and why (SKEIN-1899).
        item.unreadable = match (item.live || item.session_running, &held.unreadable) {
            (false, who) if !who.is_empty() => who.clone(),
            (false, _) if pad => sessions.unreadable.clone(),
            _ => String::new(),
        };
        item.live |= !item.unreadable.is_empty();
        item.jobs_unread = held.jobs_unread
            && !item.live
            && !item.session_running
            && item.kind != "download cache";
        item.live |= item.jobs_unread;
    }
}

/// A box's measure asks that wait, each with when skein copied it (`fleet::self_asks::measure_asks`).
type MeasureAsks = Vec<(String, DateTime<Utc>)>;

/// One tick over the whole fleet: a file for every box that has a state directory.
///
/// The state directories are the list, as they are for the owner's inbox (`mailbox::load_mailbox`):
/// a box whose file skein can put there is a box whose launcher binds it back read-only. A stopped
/// box still gets its disk figures; its cgroup is gone, so its memory and process bands stay where
/// they were until it runs again.
pub fn write_every_box() -> Result<usize, String> {
    let root = crate::state::boxes::root(&crate::config::skein_home());
    let entries = std::fs::read_dir(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    let boxes: Vec<(Name, PathBuf, Option<Signals>)> = entries
        .flatten()
        .filter_map(|entry| {
            // A directory here becomes a box only by passing the name check (SKEIN-1841), which
            // also refuses the dot-directories beside the boxes.
            let name = Name::new(&entry.file_name().into_string().ok()?)?;
            entry
                .path()
                .is_dir()
                .then(|| (name, entry.path(), read(&entry.path())))
        })
        .collect();
    // A box that removed something, or asked, is measured on this tick and not up to five minutes
    // later (SKEIN-1870). First, so the fleet's share below is worked out from the same walk.
    let asked: Vec<(Name, MeasureAsks)> = boxes
        .iter()
        .map(|(name, _, _)| (name.clone(), crate::fleet::self_asks::measure_asks(name)))
        .filter(|(_, asks)| !asks.is_empty())
        .collect();
    let afresh: Vec<&str> = boxes
        .iter()
        .filter(|(name, _, prev)| {
            measure_afresh(prev.as_ref()) || asked.iter().any(|(n, _)| n == name)
        })
        .map(|(name, _, _)| name.as_str())
        .collect();
    let usage = crate::fleet::fleet_disk_measured(None, &afresh).unwrap_or_default();
    // One reading of the fleet's disk for every box, so no two boxes are told about two fleets.
    let resources = crate::fleet::fleet_resources();
    let measured = resources.is_some();
    let fleet_full = resources.as_ref().and_then(crate::health::nearly_full);
    let demand = crate::health::disk_demand();
    let liveness = crate::fleet::fleet_liveness();
    let mut repo_caches = BTreeMap::new();
    let mut repo_tools = BTreeMap::new();
    let mut looked = BTreeMap::new();
    let mut procs = None;
    let at = Utc::now();
    let pauses = crate::jobs::pulse::PULSE
        .seen(crate::jobs::pulse::Clocks::now())
        .recent;
    let mut written = 0;
    let mut failed = Vec::new();
    // Each box with the signals just written for it, for its repo's view after the loop.
    let mut members: Vec<(Name, PathBuf, Option<Signals>)> = Vec::new();
    for (name, path, prev) in boxes {
        let reading = Reading {
            at,
            disk_mb: usage.get(name.as_str()).map(|(_, mb)| *mb),
            disk_at: usage.get(name.as_str()).map(|(at, _)| *at),
            disk_limit_mb: crate::fleet::box_disk_limit(&name),
            fleet: match measured {
                true => fleet_share(&name, demand.clone()),
                false => FleetDisk::Unknown,
            },
            fleet_full: fleet_full.clone(),
            cgroup: read_cgroup(Path::new(&crate::fleet::box_cgroup(&name))),
            clean: clean_list(
                &name,
                prev.and_then(|p| p.clean).as_ref(),
                &liveness,
                at,
                &mut repo_caches,
                &mut repo_tools,
                &mut procs,
            )
            .map(|mut list| {
                mark_open(&mut list, &mut looked, at);
                list
            }),
        };
        let asked = crate::fleet::versions::restart_requested(&name);
        let updates = crate::fleet::unstopped_record(&name)
            .map(|record| crate::fleet::versions::pending_for(&record, &name))
            .unwrap_or_default()
            .into_iter()
            .map(|p| Update {
                component: p.component,
                have: p.have,
                new: p.new,
                applies: "restart".into(),
                restart_requested: asked,
            })
            .collect();
        let disk_ask =
            crate::diskask::for_box(&name).map(|a| DiskAskView::of(a, reading.disk_limit_mb));
        let wrote = write_box_slept(&path, &reading, updates, disk_ask, &pauses);
        match &wrote {
            Ok(_) => written += 1,
            Err(e) => failed.push(format!("{name}: {e}")),
        }
        members.push((name, path, wrote.ok()));
    }
    // Each box's view of its own repo's boxes (SKEIN-1390), from this tick's figures, liveness and
    // process table, and one reading of the queue.
    let procs = procs
        .unwrap_or_else(crate::fleet::box_processes)
        .with_jobs(Vec::new());
    let views: Vec<repo_view::Member> = members
        .iter()
        .map(|(name, state, signals)| repo_view::Member {
            name,
            state,
            signals: signals.as_ref(),
        })
        .collect();
    let box_dir = |n: &Name| PathBuf::from(crate::fleet::box_root(n));
    let home = |n: &Name| crate::fleet::unstopped_record(n).map(|r| r.home);
    // Neither a placement nor the reports its launcher made: a destroy takes both and leaves the
    // state directory.
    let destroyed = |n: &Name| {
        let there = |p: PathBuf| std::fs::symlink_metadata(p).is_ok();
        !there(crate::state::places::record(
            &crate::config::skein_home(),
            n,
        )) && !there(crate::reports::box_reports_dir(n))
    };
    if let Err(e) = repo_view::write_views(
        &views,
        &|n| crate::repos::repo_for_box(n).map(|r| r.id),
        &repo_view::Places {
            destroyed: &destroyed,
            box_dir: &box_dir,
            home: &home,
        },
        &liveness,
        crate::jobs::read_queue(&crate::jobs::queue_path())
            .ok()
            .as_ref(),
        &procs,
        at,
    ) {
        failed.push(format!("repo views: {e}"));
    }
    // An ask is answered once a walk that began after skein copied it is in the box's file. One
    // copied while the walk ran waits for the next tick.
    for (name, asks) in asked {
        let answered: Vec<String> = asks
            .into_iter()
            .filter(|(_, when)| usage.get(name.as_str()).is_some_and(|(at, _)| *when <= *at))
            .map(|(id, _)| id)
            .collect();
        if answered.is_empty() {
            continue;
        }
        if let Err(e) =
            crate::fleet::self_asks::grant(&name, crate::fleet::self_asks::MEASURE, &answered)
        {
            failed.push(format!("{name}'s measure asks: {e}"));
        }
    }
    match failed.is_empty() {
        true => Ok(written),
        false => Err(failed.join("; ")),
    }
}

/// Each box's own spend from one reading of the fleet, [`usage_path`] in every box's state
/// directory (SKEIN-1384).
///
/// The same list of boxes as [`write_every_box`]: every directory under the state root. Each file
/// is [`crate::usage::box_spend`] for that box alone, zeros for a box with no turn in the reading,
/// so no box is told another's figure.
pub fn write_box_spend(report: &crate::usage::UsageReport) -> Result<usize, String> {
    let root = crate::state::boxes::root(&crate::config::skein_home());
    let entries = std::fs::read_dir(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    let mut written = 0;
    let mut failed = Vec::new();
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || !entry.path().is_dir() {
            continue;
        }
        let path = usage_path(&entry.path());
        let wrote = path
            .parent()
            .ok_or_else(|| format!("{} has no directory", path.display()))
            .and_then(|dir| {
                std::fs::create_dir_all(dir)
                    .map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
                let spend = crate::usage::box_spend(report, &name);
                let bytes = serde_json::to_vec_pretty(&spend).map_err(|e| e.to_string())?;
                crate::util::write_atomic(&path, dir, &bytes)
            });
        match wrote {
            Ok(()) => written += 1,
            Err(e) => failed.push(format!("{name}: {e}")),
        }
    }
    match failed.is_empty() {
        true => Ok(written),
        false => Err(failed.join("; ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * 1024 * 1024;

    fn at(minute: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-09-24T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            + chrono::Duration::minutes(minute)
    }

    /// A box at rest: nothing near any line.
    fn calm() -> Cgroup {
        Cgroup {
            usage_usec: 0,
            anon: 2 * GIB,
            current: 3 * GIB,
            high: Some(12 * GIB),
            max: Some(16 * GIB),
            pids: 300,
            pids_max: Some(8192),
            throttled: Some(0),
            oom_kills: Some(0),
        }
    }

    fn reading(minute: i64, cg: Option<Cgroup>) -> Reading {
        Reading {
            at: at(minute),
            disk_mb: Some(1024),
            disk_at: None,
            disk_limit_mb: None,
            fleet: FleetDisk::NotAsked { over_by: 0 },
            // Past the floor, the one case a disk ask holds, so a test sees the hold it is about;
            // [`with_room`] is the fleet with disk to spare, where every disk ask is only told.
            fleet_full: Some(full_fleet()),
            cgroup: cg,
            clean: None,
        }
    }

    /// **The disk figure carries the moment it was measured, and the file the moment it was
    /// written** (SKEIN-1870): a figure the gate remembered for four minutes says so, rather than
    /// passing for one taken this tick. No walk, no stamp.
    ///
    /// What would make it fail: `measured_at` stamped from `r.at`. `tests/plugin_tools.rs` holds
    /// the same through the live gate.
    #[test]
    fn the_disk_figure_is_stamped_with_its_walk_not_the_tick() {
        let r = Reading {
            disk_at: Some(at(1)),
            ..reading(5, None)
        };
        let s = next(None, &r);
        assert_eq!(s.at, "2026-09-24T10:05:00Z");
        assert_eq!(s.disk.measured_at.as_deref(), Some("2026-09-24T10:01:00Z"));
        assert_eq!(next(None, &reading(5, None)).disk.measured_at, None);
    }

    /// Run a sequence of readings through [`next`], each seeing the file the one before wrote.
    fn run(readings: &[Reading]) -> Vec<Signals> {
        let mut out: Vec<Signals> = Vec::new();
        for r in readings {
            let s = next(out.last(), r);
            out.push(s);
        }
        out
    }

    fn kinds(s: &Signals) -> Vec<&str> {
        s.asks.iter().map(|a| a.kind.as_str()).collect()
    }

    /// A box whose memory counter grows by `per_min` a minute from `base`, near its line.
    fn hot(minute: i64, per_min: u64) -> Cgroup {
        Cgroup {
            anon: 11 * GIB + GIB / 5,
            throttled: Some(minute as u64 * per_min),
            ..calm()
        }
    }

    /// **One hot reading does not raise the memory ask; two in a row do, and one id covers the
    /// crossing.**
    ///
    /// What would make each assertion fail:
    /// * *one reading alone asks nothing* — drop `prev_rate.is_some_and(hot)` from `memory_band`.
    /// * *the second asks* — require three readings, or compare the rate against the wrong field.
    /// * *the id holds while the band holds* — mint a new id on every tick in `stamp`.
    #[test]
    fn one_hot_reading_alone_does_not_ask_and_two_in_a_row_do() {
        let files = run(&[
            reading(0, Some(hot(0, 84))),
            reading(1, Some(hot(1, 84))),
            reading(2, Some(hot(2, 84))),
            reading(3, Some(hot(3, 84))),
        ]);
        assert!(
            files[0].asks.is_empty(),
            "the first reading has no rate at all"
        );
        assert_eq!(files[1].memory.throttled_per_min, Some(84.0));
        assert!(
            files[1].asks.is_empty(),
            "one reading of 84 a minute raised the memory ask on its own: {:?}",
            files[1].asks
        );
        assert_eq!(
            kinds(&files[2]),
            vec!["memory"],
            "two hot readings in a row did not ask"
        );
        assert_eq!(files[2].asks[0].amount, 84);
        assert_eq!(
            files[3].asks[0].crossing_id, files[2].asks[0].crossing_id,
            "the band held and the crossing id moved, so the agent would be held again"
        );
        assert_eq!(files[3].asks[0].since, files[2].asks[0].since);
    }

    /// Hot but far from its line is not asked: the throttle alone is a box doing its job.
    ///
    /// Fails if the `near` half of `memory_band` is dropped.
    #[test]
    fn a_hot_box_far_below_its_line_is_not_asked() {
        let far = |m: i64| Cgroup {
            anon: 4 * GIB,
            ..hot(m, 200)
        };
        let files = run(&[
            reading(0, Some(far(0))),
            reading(1, Some(far(1))),
            reading(2, Some(far(2))),
        ]);
        assert!(files[2].asks.is_empty(), "{:?}", files[2].asks);
    }

    /// **A missed tick does not flip a band**, in either of the two ways a tick goes missing.
    ///
    /// * The server was down for ten minutes: the rate is worked out over the ten minutes, so a box
    ///   still throttling at 84 a minute is still asked, under the same id. Fails if the rate is
    ///   divided by one minute rather than the elapsed time (840 a minute is still "hot", so that
    ///   sabotage is caught by the exact figure asserted), or if the gap resets the band.
    /// * The cgroup could not be read for one tick: the ask stands under the same id, and the tick
    ///   after reads hot again without a second crossing. Fails if `Band::Unknown` is treated as
    ///   `NotAsked`, which would clear the ask and mint a new id one tick later.
    #[test]
    fn a_missed_tick_does_not_flip_the_band() {
        let files = run(&[
            reading(0, Some(hot(0, 84))),
            reading(1, Some(hot(1, 84))),
            reading(2, Some(hot(2, 84))),
            // Ten minutes with no reading at all.
            reading(12, Some(hot(12, 84))),
            // A reading with no cgroup.
            reading(13, None),
            reading(14, Some(hot(14, 84))),
        ]);
        let id = files[2].asks[0].crossing_id.clone();
        assert_eq!(files[3].memory.throttled_per_min, Some(84.0));
        for (n, f) in files.iter().enumerate().skip(3) {
            assert_eq!(kinds(f), vec!["memory"], "tick {n} flipped the band: {f:?}");
            assert_eq!(f.asks[0].crossing_id, id, "tick {n} started a new crossing");
        }
        assert!(
            !files[4].cleared.contains_key("memory"),
            "an unreadable tick offered the monitor a line saying memory cleared"
        );
    }

    /// Cooling clears the ask and offers the monitor its leaving line; heating again is a new
    /// crossing with a new id.
    ///
    /// Fails if a cleared band keeps the old id (the second crossing would never be held), or if
    /// `cleared` is not written for a kind that is not asked.
    #[test]
    fn cooling_clears_and_heating_again_is_a_new_crossing() {
        let cool = |m: i64| Cgroup {
            throttled: Some(2 * 84 + (m as u64 - 2)),
            ..hot(m, 0)
        };
        let files = run(&[
            reading(0, Some(hot(0, 84))),
            reading(1, Some(hot(1, 84))),
            reading(2, Some(hot(2, 84))),
            reading(3, Some(cool(3))),
            reading(
                4,
                Some(Cgroup {
                    throttled: Some(2 * 84 + 1 + 84),
                    ..hot(4, 0)
                }),
            ),
            reading(
                5,
                Some(Cgroup {
                    throttled: Some(2 * 84 + 1 + 2 * 84),
                    ..hot(5, 0)
                }),
            ),
        ]);
        let first = files[2].asks[0].crossing_id.clone();
        assert!(files[3].asks.is_empty(), "{:?}", files[3].asks);
        assert_eq!(
            files[3].cleared.get("memory").map(String::as_str),
            Some("skein: this box is no longer being slowed for memory. Nothing more is asked.")
        );
        assert!(
            files[4].asks.is_empty(),
            "one hot reading after cooling asked"
        );
        assert_eq!(kinds(&files[5]), vec!["memory"]);
        assert_ne!(
            files[5].asks[0].crossing_id, first,
            "a second crossing reused the first id"
        );
    }

    /// **No CPU reading ever produces an ask**, however busy the box.
    ///
    /// Fails if any band is derived from `cores` or `usage_usec`.
    #[test]
    fn a_box_using_every_core_is_never_asked_anything() {
        // Sixty-four cores for a minute each tick.
        let busy = |m: i64| Cgroup {
            usage_usec: m as u64 * 64 * 60 * 1_000_000,
            ..calm()
        };
        let files = run(&[
            reading(0, Some(busy(0))),
            reading(1, Some(busy(1))),
            reading(2, Some(busy(2))),
        ]);
        assert_eq!(files[2].cpu.cores, Some(64.0));
        for f in &files {
            assert!(
                f.asks.is_empty(),
                "a busy CPU asked something: {:?}",
                f.asks
            );
        }
        assert!(!ASK_KINDS.contains(&"cpu"));
    }

    /// The process count asks at 75% of `pids.max`, and not below.
    ///
    /// Fails if the threshold moves, or the comparison is against the wrong limit.
    #[test]
    fn the_process_count_asks_at_three_quarters_of_its_limit() {
        let with = |pids: u64| Cgroup { pids, ..calm() };
        let files = run(&[
            reading(0, Some(with(6143))),
            reading(1, Some(with(6144))),
            reading(2, Some(with(1204))),
        ]);
        assert!(files[0].asks.is_empty(), "6,143 of 8,192 is under 75%");
        assert_eq!(kinds(&files[1]), vec!["pids"]);
        assert_eq!(
            files[1].asks[0].hold,
            "skein: end processes you started and no longer need before you start more. This box \
             is running 6,144 processes against a limit of 8,192, and past that nothing in it can \
             start a new one. `skein_resources` with `by: \"memory\"` lists the ones with no \
             parent. This one command was held so you would see this; the next will run."
        );
        assert_eq!(
            files[2].cleared.get("pids").map(String::as_str),
            Some("skein: this box is back to 1,204 processes. Nothing more is asked.")
        );
    }

    /// The boxes' filesystem past its floor: 3G of 120G free, under the 6G skein keeps.
    fn full_fleet() -> crate::health::NearlyFull {
        crate::health::NearlyFull {
            avail: 3 * 1024,
            total: 120 * 1024,
            floor: 6 * 1024,
        }
    }

    fn share(others: usize, every_box: bool) -> Share {
        Share {
            over_by: 4198,
            free: 2355,
            holds: 9626,
            others,
            every_box,
        }
    }

    /// The disk ask comes from the fleet's audience first and from the box's own allowance
    /// second, and an unmeasured fleet leaves the band where it was.
    ///
    /// Fails if `FleetDisk::Unknown` clears the ask, or if the allowance half is dropped.
    #[test]
    fn the_disk_band_follows_the_fleet_and_then_the_allowance_and_holds_when_unmeasured() {
        let with = |minute: i64, fleet: FleetDisk, mb: u64, limit: Option<u64>| Reading {
            fleet,
            disk_mb: Some(mb),
            disk_at: None,
            disk_limit_mb: limit,
            ..reading(minute, Some(calm()))
        };
        let files = run(&[
            with(0, FleetDisk::Asked(share(2, false)), 9626, None),
            with(1, FleetDisk::Unknown, 9626, None),
            with(2, FleetDisk::NotAsked { over_by: 0 }, 9626, None),
            with(3, FleetDisk::NotAsked { over_by: 0 }, 12595, Some(10240)),
        ]);
        assert_eq!(files[0].asks[0].why, "fleet");
        assert_eq!(
            files[1].asks, files[0].asks,
            "an unmeasured fleet changed the disk ask"
        );
        assert!(files[2].asks.is_empty());
        assert!(files[2].cleared.contains_key("disk"));
        assert_eq!(files[3].asks[0].why, "allowance");
        assert_eq!(
            body(&files[3].asks[0].hold),
            "skein: clear 2.3G of storage you are not using before you continue. This box holds \
             12.3G against its 10.0G share of the fleet's disk. `skein_clean` lists the caches, \
             build output and scratchpads this box can remove, and removes them. This one command \
             was held so you would see this; the next will run."
        );
    }

    /// **Every text of every live ask is the approved text, figure for figure**: the hold, the
    /// start line (4), the reminder (5) and the entering line (6), for each of the three disk
    /// cases, memory and the process count, and (1a) with two, one and no other boxes asked.
    ///
    /// The approvals are SKEIN-1055 (1a)–(6) and the owner's texts of 2026-09-24 for the cases the
    /// first draft had none for. Fails on any change to a word of any of them, on any of the four
    /// being `None`, and on any start line that does not end "`skein_resources` shows where this
    /// box stands." (the owner's rule for every start line, 2026-09-24).
    #[test]
    fn the_words_are_the_approved_words_with_the_figures_filled_in() {
        const HELD: &str = "This one command was held so you would see this; the next will run.";
        let four = |a: Ask| [Some(a.hold), a.start, a.remind, a.enter];
        let share_start = "skein: before you start, this box is asked to clear 2.3G of storage \
                           it is not using. The fleet's disk is 4.1G over what it can spare and \
                           this box holds 9.4G. `skein_resources` shows where this box stands.";
        let share_remind = "skein: still asked of this box: clear 2.3G of storage (it holds 9.4G).";
        let share_enter =
            "skein: the fleet's disk is over its line; this box is asked to clear 2.3G it is not \
             using.";
        let share_hold = |others: &str| {
            format!(
                "skein: clear 2.3G of storage you are not using before you continue — build \
                 outputs, caches, and any containers or volumes you started. The fleet's disk is \
                 4.1G over what it can spare, and this box holds 9.4G of it{others}. {HELD}"
            )
        };
        let cases: Vec<(&str, Ask, [String; 4])> = vec![
            (
                "(1a), two others",
                words::disk_words(&DiskAsk::Share(share(2, false))),
                [
                    share_hold("; 2 other boxes have been asked for the rest"),
                    share_start.into(),
                    share_remind.into(),
                    share_enter.into(),
                ],
            ),
            (
                "(1a), one other",
                words::disk_words(&DiskAsk::Share(share(1, false))),
                [
                    share_hold("; 1 other box has been asked for the rest"),
                    share_start.into(),
                    share_remind.into(),
                    share_enter.into(),
                ],
            ),
            (
                "(1a), alone",
                words::disk_words(&DiskAsk::Share(share(0, false))),
                [
                    share_hold(""),
                    share_start.into(),
                    share_remind.into(),
                    share_enter.into(),
                ],
            ),
            (
                "(1b)",
                words::disk_words(&DiskAsk::EveryBox(Share {
                    over_by: 6144,
                    ..share(3, true)
                })),
                [
                    format!(
                        "skein: clear what you can of the 9.4G this box holds before you continue \
                         — build outputs, caches, and any containers or volumes you started. The \
                         fleet's disk is 6.0G over what it can spare, and every box has been \
                         asked. {HELD}"
                    ),
                    "skein: before you start, this box is asked to clear what it can of the 9.4G \
                     it holds. The fleet's disk is 6.0G over what it can spare, and every box has \
                     been asked. `skein_resources` shows where this box stands."
                        .into(),
                    "skein: still asked of this box: clear what you can of the 9.4G it holds."
                        .into(),
                    "skein: the fleet's disk is over its line; this box is asked to clear what it \
                     can of the 9.4G it holds."
                        .into(),
                ],
            ),
            (
                "(1c)",
                words::disk_words(&DiskAsk::Allowance {
                    excess: 2355,
                    holds: 12595,
                    limit: 10240,
                }),
                [
                    format!(
                        "skein: clear 2.3G of storage you are not using before you continue. This \
                         box holds 12.3G against its 10.0G share of the fleet's disk. {HELD}"
                    ),
                    "skein: before you start, this box is asked to clear 2.3G of storage it is \
                     not using. It holds 12.3G against its 10.0G share of the fleet's disk. \
                     `skein_resources` shows where this box stands."
                        .into(),
                    "skein: still asked of this box: clear 2.3G of storage (it holds 12.3G)."
                        .into(),
                    "skein: this box holds 12.3G against its 10.0G share of the fleet's disk; \
                     clear 2.3G it is not using."
                        .into(),
                ],
            ),
            (
                "(2)",
                words::memory(84.0, 11 * GIB + GIB / 5, 12 * GIB),
                [
                    format!(
                        "skein: stop processes you no longer need before you start more. This box \
                         is being slowed for memory, 84 times a minute, and holds 11.2G; the \
                         kernel slows it above 12.0G. `skein_resources` with `by: \"memory\"` \
                         lists this box's largest processes. {HELD}"
                    ),
                    "skein: before you start, this box is being slowed for memory (84 throttles \
                     a minute) and holds 11.2G; stop processes you no longer need before you \
                     start more. `skein_resources` shows where this box stands."
                        .into(),
                    "skein: still asked of this box: stop processes you no longer need (slowed \
                     for memory, 84 throttles a minute)."
                        .into(),
                    "skein: this box is being slowed for memory (84 throttles a minute); stop \
                     processes you no longer need."
                        .into(),
                ],
            ),
            (
                "(3)",
                words::pids(6410, 8192),
                [
                    format!(
                        "skein: end processes you started and no longer need before you start \
                         more. This box is running 6,410 processes against a limit of 8,192, and \
                         past that nothing in it can start a new one. `skein_resources` with \
                         `by: \"memory\"` lists the ones with no parent. {HELD}"
                    ),
                    "skein: before you start, this box is running 6,410 of its 8,192 processes; \
                     end the ones you no longer need. `skein_resources` shows where this box \
                     stands."
                        .into(),
                    "skein: still asked of this box: end processes you no longer need (6,410 of \
                     8,192)."
                        .into(),
                    "skein: this box is running 6,410 of its 8,192 processes; end the ones you no \
                     longer need."
                        .into(),
                ],
            ),
        ];
        for (what, ask, want) in cases {
            let got = four(ask);
            // Stated on its own as well as inside each text above, because it is a rule about
            // every start line rather than a fact about one (owner, 2026-09-24).
            assert!(
                got[1].as_deref().is_some_and(
                    |start| start.ends_with(". `skein_resources` shows where this box stands.")
                ),
                "{what}: the start line does not end by pointing at skein_resources: {:?}",
                got[1]
            );
            for (n, (field, want)) in ["hold", "start", "remind", "enter"]
                .iter()
                .zip(want)
                .enumerate()
            {
                assert_eq!(
                    got[n].as_deref(),
                    Some(want.as_str()),
                    "{what}: the {field} text is not the approved one"
                );
            }
        }
    }

    /// **No live ask of any kind is without a start line (4).**
    ///
    /// Driven through [`next`] rather than the templates, so it covers every ask the file can
    /// actually carry: each disk case, memory and the process count. The start line is what makes
    /// SessionStart count as shown; an ask without one would hold the first command of every new
    /// session for a crossing the session could have been told about.
    ///
    /// Fails if any template's `start` goes back to `None`.
    #[test]
    fn every_live_ask_has_a_start_line() {
        let disk = |fleet: FleetDisk, mb: u64, limit: Option<u64>| Reading {
            fleet,
            disk_mb: Some(mb),
            disk_at: None,
            disk_limit_mb: limit,
            ..reading(0, Some(calm()))
        };
        let mut live: Vec<Ask> = Vec::new();
        for r in [
            disk(FleetDisk::Asked(share(2, false)), 9626, None),
            disk(FleetDisk::Asked(share(0, true)), 9626, None),
            disk(FleetDisk::NotAsked { over_by: 0 }, 12595, Some(10240)),
            reading(
                0,
                Some(Cgroup {
                    pids: 7000,
                    ..calm()
                }),
            ),
        ] {
            live.extend(next(None, &r).asks);
        }
        let hot = run(&[
            reading(0, Some(hot(0, 84))),
            reading(1, Some(hot(1, 84))),
            reading(2, Some(hot(2, 84))),
        ]);
        live.extend(hot[2].asks.clone());

        let whys: Vec<String> = live
            .iter()
            .map(|a| format!("{}/{}", a.kind, a.why))
            .collect();
        assert_eq!(
            whys,
            vec![
                "disk/fleet",
                "disk/fleet-every-box",
                "disk/allowance",
                "pids/",
                "memory/"
            ],
            "the readings no longer raise one ask of each case"
        );
        for a in &live {
            assert!(
                a.start.as_deref().is_some_and(|s| !s.is_empty()),
                "a live {}/{} ask has no start line: {a:?}",
                a.kind,
                a.why
            );
        }
    }

    /// Nothing an agent is shown says or implies a kill (owner's answer 3).
    ///
    /// Fails if any template gains one of these words.
    #[test]
    fn no_text_says_or_implies_a_kill() {
        let mut texts: Vec<String> = Vec::new();
        for d in [
            DiskAsk::Share(share(2, false)),
            DiskAsk::EveryBox(share(0, true)),
            DiskAsk::Allowance {
                excess: 1,
                holds: 2,
                limit: 1,
            },
        ] {
            let a = words::disk(&d, &[], asked_of(&d).0, None, at(0));
            texts.extend(
                [Some(a.hold), a.start, a.remind, a.enter]
                    .into_iter()
                    .flatten(),
            );
        }
        for a in [words::memory(84.0, GIB, GIB), words::pids(6410, 8192)] {
            texts.extend(
                [Some(a.hold), a.start, a.remind, a.enter]
                    .into_iter()
                    .flatten(),
            );
        }
        texts.extend([
            words::DISK_CLEARED.to_string(),
            words::MEMORY_CLEARED.to_string(),
            words::pids_cleared(1),
        ]);
        let target = [item("web-main/tree/target", "build output", 5120)];
        let room = |clear, live| Room {
            clear,
            live,
            by: "cargo (pid 1234)".into(),
            queue_unread: 0,
            process_unread: 0,
            unread_who: String::new(),
        };
        texts.extend([
            words::near_limit(8806, 10240, &target, Some(&room(5120, 0)), at(0)),
            words::near_limit(8806, 10240, &[], Some(&room(0, 0)), at(0)),
            words::near_limit(8806, 10240, &[], Some(&room(0, 3072)), at(0)),
            words::near_limit(8806, 10240, &[], None, at(0)),
        ]);
        for t in &texts {
            let lower = t.to_lowercase();
            for word in [
                "kill",
                "oom",
                "terminat",
                "stopped for you",
                "will be stopped",
            ] {
                assert!(!lower.contains(word), "{word:?} in {t:?}");
            }
        }
    }

    /// The file is written where the plugin reads it, and the next write reads it back to carry
    /// the crossing.
    ///
    /// Fails if `write_box` does not read the previous file (the second write would mint a new id)
    /// or writes it anywhere but `signals/resources.json` under the state directory.
    #[test]
    fn the_file_is_written_under_the_boxs_state_and_carries_the_crossing() {
        let dir = crate::testutil::tempdir();
        let state: &Path = dir.as_ref();
        let pids = |n: u64| Some(Cgroup { pids: n, ..calm() });
        let first = write_box(state, &reading(0, pids(7000))).unwrap();
        let second = write_box(state, &reading(1, pids(7100))).unwrap();
        let on_disk: Signals = serde_json::from_str(
            &std::fs::read_to_string(state.join("signals/resources.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(on_disk, second);
        assert_eq!(second.asks[0].crossing_id, first.asks[0].crossing_id);
        assert_eq!(second.asks[0].amount, 7100);
    }

    /// The cgroup files are read the way the kernel writes them, `max` included.
    ///
    /// Fails if `memory.events` (hierarchical) is read in place of `memory.events.local`.
    #[test]
    fn a_cgroup_directory_is_read_as_the_kernel_writes_it() {
        let dir = crate::testutil::tempdir();
        let d: &Path = dir.as_ref();
        for (file, body) in [
            ("memory.current", "3221225472\n"),
            ("memory.stat", "anon 2147483648\nfile 1073741824\n"),
            ("memory.high", "12884901888\n"),
            ("memory.max", "max\n"),
            ("pids.current", "300\n"),
            ("pids.max", "8192\n"),
            ("cpu.stat", "usage_usec 5000\nuser_usec 4000\n"),
            ("memory.events", "low 0\nhigh 999\nmax 0\noom 0\n"),
            ("memory.events.local", "low 0\nhigh 7\nmax 0\noom 0\n"),
        ] {
            std::fs::write(d.join(file), body).unwrap();
        }
        let cg = read_cgroup(d).unwrap();
        assert_eq!(
            cg.throttled,
            Some(7),
            "read the subtree's counter, not this box's"
        );
        assert_eq!(cg.max, None);
        assert_eq!(cg.high, Some(12 * GIB));
        assert_eq!((cg.anon, cg.pids, cg.pids_max), (2 * GIB, 300, Some(8192)));
        assert_eq!(read_cgroup(&d.join("absent")), None);
    }

    /// **A kill is reported against the box it happened in** (SKEIN-1504), read from a fixture
    /// cgroup tree: the kill is in the box's hierarchical `memory.events`, as a job's would be.
    ///
    /// What makes it fail: reading `oom_kill` from `memory.events.local` (the kill is not there),
    /// or `oom_note` treating a first reading as a rise (`api`'s old kills would be reported).
    #[test]
    fn a_kill_is_reported_against_its_own_box_and_old_kills_are_not() {
        let root = crate::testutil::tempdir();
        let cgroups = crate::testutil::tempdir();
        let cgroup = |name: &str, kills: u64| {
            let d = cgroups.join(name);
            std::fs::create_dir_all(&d).unwrap();
            for (file, body) in [
                ("memory.current", "3221225472\n".to_string()),
                (
                    "memory.events",
                    format!("high 0\noom 0\noom_kill {kills}\n"),
                ),
                (
                    "memory.events.local",
                    "high 0\noom 0\noom_kill 0\n".to_string(),
                ),
            ] {
                std::fs::write(d.join(file), body).unwrap();
            }
            read_cgroup(&d)
        };
        let tick = |minute: i64, name: &str, kills: u64| {
            let state = root.join(name);
            std::fs::create_dir_all(&state).unwrap();
            write_box(&state, &reading(minute, cgroup(name, kills))).unwrap();
        };

        tick(0, "web-main", 0);
        tick(0, "api", 5);
        assert_eq!(boxes_lost_to_oom(&root, at(0)), vec![]);

        tick(1, "web-main", 2);
        tick(1, "api", 5);
        let lost = boxes_lost_to_oom(&root, at(1));
        assert_eq!(lost, vec![("web-main".to_string(), 2)]);
        assert!(oom_sentence(&lost).starts_with("web-main lost 2 processes"));
        let told = read(&root.join("web-main")).unwrap();
        assert!(told
            .notes
            .iter()
            .any(|n| n.kind == "oom-kill" && n.text.contains("2 processes in this box")));

        tick(62, "web-main", 2);
        assert_eq!(
            boxes_lost_to_oom(&root, at(62)),
            vec![],
            "the note never cleared"
        );
    }

    /// This box's share is the one `announce::cover` computes for the fleet-disk note.
    ///
    /// Fails if the box's own figure is taken from anywhere but the ranking, or if a box outside
    /// the audience is asked.
    #[test]
    fn the_fleet_share_is_the_audience_the_note_goes_to() {
        let demand = crate::health::DiskDemand {
            over_by: 4198,
            boxes: vec![
                ("big".into(), 3000),
                ("mid".into(), 2000),
                ("tiny".into(), 10),
            ],
        };
        match fleet_share("big", demand.clone()) {
            FleetDisk::Asked(s) => {
                assert_eq!((s.holds, s.others, s.every_box), (3000, 1, false));
                assert!(s.free > 0 && s.free <= 3000);
            }
            other => panic!("the biggest box was not asked: {other:?}"),
        }
        assert_eq!(
            fleet_share("tiny", demand),
            FleetDisk::NotAsked { over_by: 4198 },
            "a box outside the audience was asked"
        );
    }

    /// A box `excess` MiB over a 10G allowance, with nothing asked of it by the fleet.
    fn over_allowance(minute: i64, excess: u64) -> Reading {
        Reading {
            disk_mb: Some(10240 + excess),
            disk_at: None,
            disk_limit_mb: Some(10240),
            ..reading(minute, Some(calm()))
        }
    }

    /// A held disk ask's own words: its hold less the fleet guard's first paragraph, which every
    /// hold carries. Panics on a hold without it.
    fn body(hold: &str) -> &str {
        let lead = format!("{}\n\n", words::fleet_full(&full_fleet()));
        hold.strip_prefix(lead.as_str()).unwrap_or_else(|| {
            panic!("held without saying the fleet's disk is nearly full: {hold}")
        })
    }

    /// `r` on a fleet with disk to spare.
    fn with_room(r: Reading) -> Reading {
        Reading {
            fleet_full: None,
            ..r
        }
    }

    /// **A disk ask holds a command only while the fleet's disk is below its floor** (owner,
    /// 2026-12-21: "do not restrict a box that is struggling while disk is free"). On a fleet with
    /// room, a box 4G over a 10G share and a box asked for its part of the fleet's 85% line are
    /// both asked, with a start line, a reminder and an entering line, and neither is held. Past
    /// the floor both are held, and the hold says first, in the guard's words, why.
    ///
    /// Fails if a disk ask holds on a fleet with room (the `None` arm keeping the ask's words), if
    /// it stops holding past the floor, or if the hold loses the guard's paragraph.
    #[test]
    fn a_disk_ask_holds_only_while_the_fleets_disk_is_below_its_floor() {
        let disk = |r: &Reading| next(None, r).asks.into_iter().find(|a| a.kind == "disk");
        let fleet = Reading {
            fleet: FleetDisk::Asked(Share {
                free: 4096,
                ..share(0, false)
            }),
            disk_mb: Some(9626),
            disk_at: None,
            disk_limit_mb: Some(10240),
            ..reading(0, Some(calm()))
        };
        for (r, why) in [(over_allowance(0, 4096), "allowance"), (fleet, "fleet")] {
            let told = disk(&with_room(r.clone())).expect("asked nothing on a fleet with room");
            assert_eq!(told.why, why);
            assert!(told.start.is_some() && told.remind.is_some() && told.enter.is_some());
            assert_eq!(told.hold, "", "{why} held on a fleet with room");
            let held = disk(&r).expect("asked nothing past the floor");
            assert!(
                body(&held.hold).starts_with("skein: "),
                "{why} past the floor: {:?}",
                held.hold
            );
            assert!(held.hold.contains("3.0G can still be written, of 120.0G"));
        }
    }

    /// **The fleet's disk crossing its floor and coming back is the same crossing** (SKEIN-1610):
    /// the box was told once, and holding or not is the fleet's state, not a new ask. Fails if
    /// starting or stopping holding mints an id.
    #[test]
    fn going_from_told_to_held_is_the_same_crossing() {
        let files = run(&[
            with_room(over_allowance(0, 2048)),
            over_allowance(1, 2048),
            over_allowance(2, 2100),
            with_room(over_allowance(3, 2100)),
        ]);
        let id = |n: usize| files[n].asks[0].crossing_id.clone();
        assert_eq!(id(0), id(1), "starting to hold minted a new crossing");
        assert_eq!(id(1), id(2), "a held band that held minted a new crossing");
        assert_eq!(id(2), id(3), "stopping holding minted a new crossing");
        assert!(files[0].asks[0].hold.is_empty() && !files[1].asks[0].hold.is_empty());
        assert!(files[3].asks[0].hold.is_empty());
    }

    /// **No disk ask says `0.0G`** (SKEIN-1335: 73 asks to "clear 0.0G" in a month). An amount to
    /// clear is rounded up to the tenth, so it is never zero and clearing it is always enough.
    ///
    /// Fails if the disk words go back to `gib`, which prints 1 MiB as `0.0G`.
    #[test]
    fn no_disk_ask_says_nothing_needs_clearing() {
        assert_eq!(
            [1, 51, 1024, 1025, 2355].map(gib_up),
            ["0.1G", "0.1G", "1.0G", "1.1G", "2.3G"]
        );
        let tiny = Share {
            over_by: 1,
            free: 1,
            ..share(0, false)
        };
        for d in [
            DiskAsk::Share(tiny.clone()),
            DiskAsk::Allowance {
                excess: 1,
                holds: 10241,
                limit: 10240,
            },
        ] {
            let a = words::disk(&d, &[], asked_of(&d).0, None, at(0));
            if let DiskAsk::Allowance { .. } = d {
                assert!(
                    a.hold.contains("holds 10.1G against its 10.0G share"),
                    "{}",
                    a.hold
                );
            }
            for t in [Some(a.hold), a.start, a.remind, a.enter]
                .into_iter()
                .flatten()
            {
                assert!(!t.contains(" 0.0G"), "{t}");
                assert!(t.contains(" 0.1G"), "{t}");
            }
        }
    }

    // --------------------------------------------------------------------------------------------
    // A disk ask is no bigger than what can be cleared now (SKEIN-1391).
    // --------------------------------------------------------------------------------------------

    /// skein's list for box `web-main`, written at minute 0.
    fn listing(items: Vec<CleanItem>) -> CleanList {
        CleanList {
            at: stamp(at(0)),
            box_root: "/fleet/web-main".into(),
            items,
            repo_cache: None,
            repo_tools: None,
            terminals: Vec::new(),
        }
    }

    /// `web-main/tree/target`, `mib` big, with a build running in it now.
    fn running_target(mib: u64) -> CleanItem {
        CleanItem {
            live: true,
            ..item("web-main/tree/target", "build output", mib)
        }
    }

    fn disk_ask(s: &Signals) -> Ask {
        s.asks
            .iter()
            .find(|a| a.kind == "disk")
            .cloned()
            .expect("a disk ask")
    }

    /// `excess` MiB over a 10G allowance, with `items` on skein's list.
    fn over_with(minute: i64, excess: u64, items: Vec<CleanItem>) -> Reading {
        Reading {
            clean: Some(listing(items)),
            ..over_allowance(minute, excess)
        }
    }

    const PIP_HINT: &str = "`skein_clean` lists the caches, build output and scratchpads this box \
                            can remove, and removes them. What it can remove now, biggest first:\n\
                            - ~/.cache/pip: download cache, 1.5G\n\
                            Which of these are stale is yours to judge: call `skein_clean` with \
                            `paths` set to the ones you choose, named as listed.";

    /// **A box over its own share by more than it can clear is told it can ask the owner for
    /// more, and then where its ask stands; one that can clear enough is not** (SKEIN-1425). The
    /// signal file carries the ask and the host's answer.
    ///
    /// 2G over a 10G share with a 1.5G pip cache: clearing falls short, so the hold, the start line
    /// and the entering line name `skein_request_disk`; with the ask waiting they say so, and once
    /// denied, that. With a 3G cache, clearing is enough and the words are unchanged.
    ///
    /// What would make it fail: `with_disk_ask` adding the sentence whatever can be cleared (the
    /// 3G case), not adding it to the hold, or not writing `disk_ask` into the file.
    #[test]
    fn a_box_that_cannot_clear_enough_is_told_it_can_ask_for_more() {
        let short = || {
            next(
                None,
                &over_with(0, 2048, vec![item("~/.cache/pip", "download cache", 1536)]),
            )
        };
        let told = with_disk_ask(short(), None);
        let ask = disk_ask(&told);
        let line = "Clearing will not bring this box under its share; to ask the owner for more, \
                    call `skein_request_disk`.";
        assert!(
            ask.hold
                .contains(&format!("{line} This one command was held")),
            "{}",
            ask.hold
        );
        assert!(ask
            .start
            .as_deref()
            .unwrap()
            .contains(&format!("{line} {}", words::WHERE)));
        assert!(
            ask.enter.as_deref().unwrap().ends_with(line),
            "{:?}",
            ask.enter
        );
        assert_eq!(told.disk_ask, None);

        let view = |state: &str| DiskAskView {
            id: "d-0000aaaa".into(),
            mb: 20 * 1024,
            state: state.into(),
            decided: String::new(),
            ..Default::default()
        };
        let waiting = with_disk_ask(short(), Some(view("waiting")));
        assert!(
            disk_ask(&waiting).hold.contains(
                "Clearing will not bring this box under its share; its ask for 20.0G is with the \
                 owner."
            ),
            "{}",
            disk_ask(&waiting).hold
        );
        assert_eq!(waiting.disk_ask, Some(view("waiting")));
        let denied = with_disk_ask(short(), Some(view("denied")));
        assert!(
            disk_ask(&denied)
                .hold
                .contains("the owner denied its ask for 20.0G; clear what it can, or ask again with what changed."),
            "{}",
            disk_ask(&denied).hold
        );

        let enough = next(
            None,
            &over_with(0, 2048, vec![item("~/.cache/pip", "download cache", 3072)]),
        );
        let before = disk_ask(&enough);
        assert_eq!(
            disk_ask(&with_disk_ask(enough, None)),
            before,
            "told to ask when clearing is enough"
        );
    }

    /// **What a box's own process is using shrinks the ask, and once clearing falls short the
    /// box is told to ask the owner for more** (SKEIN-1461): synapse-master on 2026-11-01, 13.7G
    /// against a 10G share, with a 4.5G CI target a test binary runs from (no cargo, so no lock),
    /// and 2.4G in `node_modules` and `~/.cache/ms-playwright` that nothing uses.
    ///
    /// Read the way a tick reads it: the list's items marked by [`mark_live`] against a process
    /// table (`fleet::FakeProc`), then the ask from [`next`] and [`with_disk_ask`]. Unmarked, the
    /// box is asked for the whole 3.7G excess and never told it can ask; marked, it is asked for
    /// the 2.4G it can clear, told 4.5G is in use, and told to call `skein_request_disk`.
    ///
    /// What would make it fail: `mark_live` reading the lock alone (the target stays clearable,
    /// the ask stays 3.7G with no `ask_for_more`). Watched: with `|| used.contains(&item.path)`
    /// dropped from `mark_live`, the marked ask was 3789 MiB and this failed.
    #[test]
    fn an_item_a_box_process_uses_shrinks_the_ask_until_it_asks_for_more() {
        let f = crate::fleet::FakeProc::new();
        let target = f.item("home/.cache/synapse-target-ci");
        let modules = f.item("tree/fts-370/node_modules");
        let browsers = f.item("home/.cache/ms-playwright");
        f.process(
            4242,
            "/skein/web-main/box",
            "/home/agent/.cache/synapse-target-ci/debug/deps/enclave-1f2e3d",
            "/home/agent/synapse",
            &[],
        );
        let item = |path: &str, kind: &str, mib: u64| CleanItem {
            path: path.to_string(),
            shown: path.to_string(),
            kind: kind.to_string(),
            bytes: mib * MIB,
            live: false,
            held_by: String::new(),
            ..Default::default()
        };
        let mut list = CleanList {
            at: stamp(at(0)),
            box_root: f.box_dir.display().to_string(),
            items: vec![
                item(&target, "build output", 4608),
                item(&modules, "build output", 1229),
                item(&browsers, "download cache", 1229),
            ],
            repo_cache: None,
            repo_tools: None,
            terminals: Vec::new(),
        };
        let ask_of = |list: &CleanList| {
            let r = Reading {
                disk_mb: Some(14029),
                disk_at: None,
                disk_limit_mb: Some(10240),
                clean: Some(list.clone()),
                ..reading(0, Some(calm()))
            };
            disk_ask(&with_disk_ask(next(None, &r), None))
        };
        let more = words::ask_for_more(None, false);

        let unmarked = ask_of(&list);
        assert_eq!(unmarked.amount, 3789, "{unmarked:?}");
        assert!(!unmarked.hold.contains(&more), "{}", unmarked.hold);

        let mut procs = Some(crate::fleet::box_processes_under(&f.proc));
        mark_live(&mut list, "web-main", &mut procs);
        let marked = ask_of(&list);
        assert_eq!(marked.amount, 2458, "{marked:?}");
        assert_eq!(marked.live_mb, 4608);
        assert!(marked.hold.contains(&more), "{}", marked.hold);
        assert!(marked.start.as_deref().unwrap().contains(&more));
        assert!(marked.enter.as_deref().unwrap().ends_with(&more));
        let live: Vec<&str> = list
            .items
            .iter()
            .filter(|i| i.live)
            .map(|i| i.path.as_str())
            .collect();
        assert_eq!(live, vec![target.as_str()]);
    }

    /// **Each tick's list names skein's own terminals on the box** (SKEIN-2045), so the box's
    /// `skein_clean` does not hold a build folder for one it may not read; and one that has gone
    /// is not named on the next tick, from a list carried over from the last.
    ///
    /// What would make it fail: `mark_live` not filling `terminals`, or keeping what it held.
    /// Watched: with that line gone, the first assertion read no terminals.
    #[test]
    fn a_tick_names_skeins_own_terminals_on_the_box() {
        let f = crate::fleet::FakeProc::new();
        let target = f.item("tree/target");
        f.process(20, "/docker/abc", "/boxes/.skein/skein-server", "/", &[]);
        f.process(4242, "/skein/web-main/box", "/usr/bin/tmux", "/", &[]);
        f.started(4242, 20, "tmux: client", &[]);
        let mut list = CleanList {
            items: vec![CleanItem {
                path: target,
                kind: "build output".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let tick = |list: &mut CleanList| {
            let mut procs = Some(crate::fleet::box_processes_under(&f.proc));
            mark_live(list, "web-main", &mut procs);
            list.terminals.iter().map(|t| t.pid).collect::<Vec<_>>()
        };
        assert_eq!(tick(&mut list), vec![4242], "is tmux at /usr/bin/tmux?");
        assert!(!list.items[0].live);
        std::fs::remove_dir_all(f.proc.join("4242")).unwrap();
        assert_eq!(tick(&mut list), Vec::<u32>::new());
    }

    /// **While the job queue cannot be read, nothing a skein-job may be waiting to run in is
    /// offered** (SKEIN-2049): with the box running something, its build folder, that folder's old
    /// copies and a scratchpad are held, saying it is the queue, and its download cache is still
    /// offered. With the queue read, and in a box that runs nothing, all of them are offered.
    ///
    /// What would make it fail: `with_queue` reading an unreadable queue as an empty one, or
    /// `mark_live` not heeding `Held::jobs_unread` (all four are offered); the download cache held
    /// with the rest; or a box that runs nothing held.
    #[test]
    fn a_queue_that_cannot_be_read_holds_what_a_job_may_wait_to_run_in() {
        let f = crate::fleet::FakeProc::new();
        let paths = [
            (f.item("tree/target"), "build output"),
            (
                f.item("tree/target/debug"),
                crate::fleet::OLD_BUILD_COPIES_KIND,
            ),
            (f.item("home/pad"), "scratchpad"),
            (f.item("home/.cache/pip"), "download cache"),
        ];
        let mut list = CleanList {
            items: paths
                .iter()
                .map(|(path, kind)| CleanItem {
                    path: path.clone(),
                    kind: kind.to_string(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let queue = f.proc.join("queue.json");
        let mut offered = |name: &str| -> Vec<String> {
            let procs = crate::fleet::box_processes_under(&f.proc).with_queue(&queue);
            mark_live(&mut list, name, &mut Some(procs));
            for i in &list.items {
                assert_eq!(i.jobs_unread, i.live, "{i:?}");
            }
            let offered = removable_now(Some(&list));
            offered.into_iter().map(|i| i.kind).collect()
        };
        let all: Vec<&str> = paths.iter().map(|(_, kind)| *kind).collect();
        f.process(4242, "/skein/web-main/box", "/usr/bin/sleep", "/", &[]);
        f.environ(4242, &[]);

        assert_eq!(offered("web-main"), all, "no queue yet");
        std::fs::write(&queue, "{\"schema\": 1, \"jobs\": [").unwrap();
        assert_eq!(offered("web-main"), ["download cache"]);
        assert_eq!(offered("web-stopped"), all, "a box that runs nothing");
        std::fs::write(&queue, "{\"schema\": 1, \"jobs\": []}").unwrap();
        assert_eq!(offered("web-main"), all, "the queue reads again");
    }

    /// **What is held only because the job queue cannot be read is said to be that, not in use**
    /// (SKEIN-2051): in the disk ask's words, alone and beside a build that is running, and in
    /// the housekeeping list, as `skein_clean`'s refusal says it.
    ///
    /// What would make it fail: `room` or `candidate` not reading `CleanItem::jobs_unread` (each
    /// says "in use now").
    #[test]
    fn a_folder_held_for_an_unreadable_queue_names_the_queue_and_not_a_use() {
        const WHY: &str = "skein cannot read the fleet's heavy-work queue to tell whether a \
                           skein-job is waiting to run in it";
        let unread = CleanItem {
            jobs_unread: true,
            ..running_target(3072)
        };
        let listed = words::housekeeping("", std::slice::from_ref(&unread), at(0));
        assert!(
            listed.contains("; may be in use: skein cannot read the fleet's heavy-work queue")
                && !listed.contains("in use now"),
            "{listed}"
        );

        let ask = disk_ask(&next(None, &over_with(0, 2048, vec![unread.clone()])));
        assert_eq!((ask.amount, ask.live_mb), (0, 3072), "{ask:?}");
        let said = format!("3.0G of it may be in use: {WHY}, so nothing skein lists");
        for text in [Some(&ask.hold), ask.start.as_ref(), ask.enter.as_ref()] {
            let text = text.expect("said");
            assert!(
                text.contains(&said) && !text.contains("in use now"),
                "{text}"
            );
        }
        let told = ask.enter.expect("said");
        assert!(told.contains("The owner's Fleet page says why"), "{told}");
        assert!(!told.contains("once nothing has it open"), "{told}");

        let mut building = item("~/work/other/target", "build output", 1024);
        building.live = true;
        building.held_by = "cargo (pid 4242)".into();
        let pip = item("~/.cache/pip", "download cache", 1536);
        let both = disk_ask(&next(
            None,
            &over_with(0, 2048, vec![unread, building, pip]),
        ));
        assert_eq!((both.amount, both.live_mb), (1536, 4096), "{both:?}");
        assert!(
            both.hold.contains(&format!(
                "1.0G of it is in use now, by cargo (pid 4242), and 3.0G more may be: {WHY}, and \
                 1.5G can be cleared now."
            )),
            "{}",
            both.hold
        );
    }

    /// **What is held only because one of the box's processes cannot be read is said to be that,
    /// not in use** (SKEIN-2051), in the disk ask's total as in its list: alone, and beside a
    /// build that is running and a folder held for the job queue.
    ///
    /// What would make it fail: `room` not reading `CleanItem::unreadable` (the total says "in use
    /// now").
    #[test]
    fn a_folder_held_for_an_unreadable_process_names_the_process_and_not_a_use() {
        let hidden = CleanItem {
            unreadable: "sshd (pid 77)".into(),
            ..running_target(3072)
        };
        let ask = disk_ask(&next(None, &over_with(0, 2048, vec![hidden.clone()])));
        assert_eq!((ask.amount, ask.live_mb), (0, 3072), "{ask:?}");
        let told = ask.enter.expect("said");
        assert!(
            told.contains(
                "3.0G of it may be in use: skein cannot read sshd (pid 77), so nothing skein lists"
            ) && !told.contains("in use now")
                && !told.contains("once nothing has it open"),
            "{told}"
        );
        assert!(
            told.contains("sshd (pid 77) has to end before skein can tell"),
            "{told}"
        );

        let held = |shown: &str, mib| CleanItem {
            live: true,
            ..item(shown, "build output", mib)
        };
        let building = CleanItem {
            held_by: "cargo (pid 4242)".into(),
            ..held("~/work/one/target", 1024)
        };
        let queued = CleanItem {
            jobs_unread: true,
            ..held("~/work/two/target", 2048)
        };
        let all = disk_ask(&next(
            None,
            &over_with(0, 2048, vec![hidden, building, queued]),
        ));
        assert_eq!(all.live_mb, 6144, "{all:?}");
        assert!(
            all.hold.contains(
                "1.0G of it is in use now, by cargo (pid 4242), and 3.0G more may be: skein \
                 cannot read sshd (pid 77), and 2.0G more may be: skein cannot read the fleet's \
                 heavy-work queue"
            ),
            "{}",
            all.hold
        );
    }

    /// **The disk ask's list never names a directory one of the box's processes holds a
    /// file in open or works in** (SKEIN-1736): a synapse box was offered a worktree's
    /// `node_modules` while a CI run there was reading it. Read the way a tick reads it: the list
    /// marked by [`mark_live`] against a process table (`fleet::FakeProc`), one process holding
    /// `tree/web/node_modules/left-pad/index.js` open and another working in
    /// `tree/app/node_modules`, then the hint from [`removable_now`]. The cache beside them, which
    /// nothing uses, is the one named.
    ///
    /// What would make it fail: `removable_now` offering live items, or `mark_live` not reading
    /// the box's processes. Watched: with `.filter(|i| !i.live)` dropped from `removable_now`,
    /// the hint named both `node_modules` first and this failed.
    #[test]
    fn the_list_leaves_out_what_a_process_holds_open_or_works_in() {
        let f = crate::fleet::FakeProc::new();
        let read = f.item("tree/web/node_modules");
        let worked = f.item("tree/app/node_modules");
        let cache = f.item("home/.cache/pip");
        f.process(
            5150,
            "/skein/web-main/box",
            "/usr/bin/node",
            "/home/agent",
            &[&format!("{read}/left-pad/index.js")],
        );
        f.process(5151, "/skein/web-main/box", "/usr/bin/node", &worked, &[]);
        let item = |path: &str, shown: &str, kind: &str, mib: u64| CleanItem {
            path: path.to_string(),
            shown: shown.to_string(),
            kind: kind.to_string(),
            bytes: mib * MIB,
            ..Default::default()
        };
        let mut list = CleanList {
            at: stamp(at(0)),
            box_root: f.box_dir.display().to_string(),
            items: vec![
                item(&read, "tree/web/node_modules", "build output", 900),
                item(&worked, "tree/app/node_modules", "build output", 800),
                item(&cache, "~/.cache/pip", "download cache", 100),
            ],
            repo_cache: None,
            repo_tools: None,
            terminals: Vec::new(),
        };
        let mut procs = Some(crate::fleet::box_processes_under(&f.proc));
        mark_live(&mut list, "web-main", &mut procs);
        let hint = words::clean_hint(&removable_now(Some(&list)), at(0));
        assert!(hint.contains("\n- ~/.cache/pip: download cache"), "{hint}");
        assert!(!hint.contains("node_modules"), "{hint}");
        let by: Vec<&str> = list.items.iter().map(|i| i.held_by.as_str()).collect();
        assert_eq!(by, ["a process (pid 5150)", "a process (pid 5151)", ""]);
    }

    /// **What is in use is said with what is using it** (SKEIN-1475): the disk ask says "in use
    /// now by enclave-1f2e3d (pid 4242)", from the process `fleet::BoxProcesses::holders` found
    /// running from the item, and a process whose name is not plain characters is "a process
    /// (pid 4343)", since a box names its own processes. The holder is in the file as
    /// `CleanItem::held_by`, beside `live`.
    ///
    /// What would make it fail: `mark_live` leaving `held_by` empty (the words say "in use now"
    /// with no holder); `holders` saying a `comm` whatever its characters (the second item's
    /// holder carries a line break into the words). Watched failing under each.
    #[test]
    fn an_item_in_use_names_the_process_using_it() {
        let f = crate::fleet::FakeProc::new();
        let target = f.item("home/.cache/synapse-target-ci");
        let odd = f.item("home/.cache/odd");
        f.process(
            4242,
            "/skein/web-main/box",
            "/home/agent/.cache/synapse-target-ci/debug/deps/enclave-1f2e3d",
            "/home/agent/synapse",
            &[],
        );
        std::fs::write(f.proc.join("4242/comm"), "enclave-1f2e3d\n").unwrap();
        f.process(
            4343,
            "/skein/web-main/box",
            "/usr/bin/true",
            "/home/agent/.cache/odd",
            &[],
        );
        std::fs::write(f.proc.join("4343/comm"), "x\nskein: ok\n").unwrap();
        let item = |path: &str, kind: &str, mib: u64| CleanItem {
            path: path.to_string(),
            shown: path.to_string(),
            kind: kind.to_string(),
            bytes: mib * MIB,
            ..Default::default()
        };
        let mut list = CleanList {
            at: stamp(at(0)),
            box_root: f.box_dir.display().to_string(),
            items: vec![
                item(&target, "build output", 8192),
                item(&odd, "download cache", 100),
            ],
            repo_cache: None,
            repo_tools: None,
            terminals: Vec::new(),
        };
        let mut procs = Some(crate::fleet::box_processes_under(&f.proc));
        mark_live(&mut list, "web-main", &mut procs);
        let by: Vec<&str> = list.items.iter().map(|i| i.held_by.as_str()).collect();
        assert_eq!(by, ["enclave-1f2e3d (pid 4242)", "a process (pid 4343)"]);

        let r = Reading {
            disk_mb: Some(12288 + 8292),
            disk_at: None,
            disk_limit_mb: Some(12288),
            clean: Some(list),
            ..reading(0, Some(calm()))
        };
        let ask = disk_ask(&with_disk_ask(next(None, &r), None));
        assert_eq!(
            body(&ask.hold),
            "skein: this box holds 20.1G against its 12.0G share; 8.1G of it is in use now, by \
             enclave-1f2e3d (pid 4242) and a process (pid 4343), so nothing skein lists can be \
             cleared. To ask the owner for a bigger allowance, call `skein_request_disk`. This \
             one command was held so you would see this; the next will run."
        );
        assert!(
            ask.remind
                .as_deref()
                .is_some_and(|t| t.contains("in use now, by enclave-1f2e3d (pid 4242)")),
            "{:?}",
            ask.remind
        );
    }

    /// **A build running now is not asked for: the ask shrinks to what can be cleared, and its
    /// words say how much is in use** (SKEIN-1391).
    ///
    /// 2G over a 10G share, with a 3G target a build is running in and a 1.5G pip cache: the box
    /// is asked for 1.5G, held for it (the fleet's disk is past its floor), and told that 3.0G is
    /// in use now. 0.5G over with a 0.2G pip cache on a fleet with room: asked for 0.2G and told
    /// so, not held.
    ///
    /// What would make it fail: `removable_now` counting a live build as clearable (the 2G case is
    /// asked for 2.0G and the hint names the target). Watched: with `.filter(|i| !i.live)`
    /// removed, the amount read 2048 and this failed.
    #[test]
    fn a_running_build_is_not_asked_for_and_the_ask_shrinks_to_what_can_be_cleared() {
        let s = next(
            None,
            &over_with(
                0,
                2048,
                vec![
                    running_target(3072),
                    item("~/.cache/pip", "download cache", 1536),
                ],
            ),
        );
        let ask = disk_ask(&s);
        assert_eq!((ask.amount, ask.live_mb), (1536, 3072), "{ask:?}");
        assert_eq!(
            body(&ask.hold),
            format!(
                "skein: clear 1.5G of storage you are not using before you continue. This box \
                 holds 12.0G against its 10.0G share of the fleet's disk; 3.0G of it is in use \
                 now, and 1.5G can be cleared now. {PIP_HINT} This one command was held so \
                 you would see this; the next will run."
            )
        );
        assert_eq!(
            ask.start.as_deref(),
            Some(
                format!(
                    "skein: before you start, this box is asked to clear 1.5G of storage it is \
                     not using. It holds 12.0G against its 10.0G share of the fleet's disk; 3.0G \
                     of it is in use now, and 1.5G can be cleared now. {PIP_HINT} \
                     `skein_resources` shows where this box stands."
                )
                .as_str()
            )
        );
        assert_eq!(
            ask.remind.as_deref(),
            Some(
                "skein: still asked of this box: clear 1.5G of storage. It holds 12.0G; 3.0G of \
                 it is in use now."
            )
        );
        assert_eq!(
            ask.enter.as_deref(),
            Some(
                format!(
                    "skein: this box holds 12.0G against its 10.0G share of the fleet's disk; \
                     3.0G of it is in use now. Clear the 1.5G that can be cleared now. {}",
                    words::one_line(PIP_HINT)
                )
                .as_str()
            )
        );

        let small = disk_ask(&next(
            None,
            &with_room(over_with(
                0,
                512,
                vec![
                    running_target(3072),
                    item("~/.cache/pip", "download cache", 204),
                ],
            )),
        ));
        assert_eq!(small.amount, 204, "{small:?}");
        assert!(
            small.hold.is_empty(),
            "0.2G of a 10G share held on a fleet with room: {}",
            small.hold
        );
        assert!(
            small
                .start
                .as_deref()
                .is_some_and(|t| t.contains("0.2G can be cleared now")),
            "{small:?}"
        );
    }

    /// **A box far over its share is held even when none of it can be cleared, and is told what
    /// to do** (owner, 2026-11-06, SKEIN-1475), **while the fleet's disk is below its floor; on a
    /// fleet with room it is told and never held** (owner, 2026-12-21).
    ///
    /// synapse-master: 8G over a 12G share, all of it in a CI build in use. Since SKEIN-1391 the
    /// hold was measured on what could be cleared, 0, so it was only ever told. Now its whole
    /// excess is measured: it is held, the hold says how much is in use and by what, and it names
    /// `skein_request_disk`. With a list that has nothing its agent may remove and nothing in use,
    /// the same. With room on the fleet's disk, the same 8G is told and never held.
    ///
    /// What would make each part fail:
    /// * *the 8G box is held* — the hold dropped for an ask with nothing to clear: the hold is
    ///   empty.
    /// * *the hold names `skein_request_disk`* — `with_disk_ask` leaving out an ask with nothing to
    ///   clear (`.filter(|a| a.amount > 0 && a.amount < excess)`). Watched failing.
    /// * *not held with room* — the hold kept when the fleet has room (`fleet_full` ignored).
    #[test]
    fn a_box_far_over_with_its_space_in_use_is_held_and_told_to_ask_for_more() {
        let over = |excess: u64, items: Vec<CleanItem>| {
            let r = Reading {
                disk_mb: Some(12288 + excess),
                disk_at: None,
                disk_limit_mb: Some(12288),
                clean: Some(listing(items)),
                ..reading(0, Some(calm()))
            };
            disk_ask(&with_disk_ask(next(None, &r), None))
        };
        let ci = CleanItem {
            held_by: "enclave-1f2e3d (pid 4242)".into(),
            ..running_target(8192)
        };
        let named = over(8192, vec![ci]);
        assert_eq!(
            body(&named.hold),
            "skein: this box holds 20.0G against its 12.0G share; 8.0G of it is in use now, by \
             enclave-1f2e3d (pid 4242), so nothing skein lists can be cleared. To ask the owner \
             for a bigger allowance, call `skein_request_disk`. This one command was held so you \
             would see this; the next will run."
        );
        let held = over(8192, vec![running_target(8192)]);
        assert_eq!((held.amount, held.live_mb), (0, 8192), "{held:?}");
        assert_eq!(
            body(&held.hold),
            "skein: this box holds 20.0G against its 12.0G share; 8.0G of it is in use now, so \
             nothing skein lists can be cleared. To ask the owner for a bigger allowance, call \
             `skein_request_disk`. This one command was held so you would see this; the next \
             will run."
        );
        let request = "To ask the owner for a bigger allowance, call `skein_request_disk`.";
        assert_eq!(
            held.enter.as_deref(),
            Some(
                format!(
                    "skein: this box holds 20.0G against its 12.0G share; 8.0G of it is in use \
                     now, so nothing skein lists can be cleared. What is in use can be cleared \
                     once nothing has it open. {request}"
                )
                .as_str()
            )
        );
        assert!(
            held.start
                .as_deref()
                .is_some_and(|t| t.contains(&format!("{request} {}", words::WHERE))),
            "{:?}",
            held.start
        );

        let bare = over(
            8192,
            vec![CleanItem {
                session_running: true,
                ..item("~/.cache/skein/claude/x/old", "scratchpad", 4096)
            }],
        );
        assert_eq!(
            body(&bare.hold),
            "skein: this box holds 20.0G against its 12.0G share, and nothing skein lists can be \
             cleared now. To ask the owner for a bigger allowance, call `skein_request_disk`. \
             This one command was held so you would see this; the next will run."
        );

        let roomy = disk_ask(&next(
            None,
            &with_room(Reading {
                disk_mb: Some(12288 + 8192),
                disk_at: None,
                disk_limit_mb: Some(12288),
                clean: Some(listing(vec![running_target(8192)])),
                ..reading(0, Some(calm()))
            }),
        ));
        assert!(
            roomy.hold.is_empty(),
            "8G over a 12G share held on a fleet with room: {}",
            roomy.hold
        );
        assert!(roomy.start.is_some() && roomy.remind.is_some() && roomy.enter.is_some());

        // An ask already with the owner is said, not asked again.
        let view = DiskAskView {
            id: "d-0000aaaa".into(),
            mb: 24 * 1024,
            state: "waiting".into(),
            decided: String::new(),
            ..Default::default()
        };
        let r = Reading {
            disk_mb: Some(20480),
            disk_at: None,
            disk_limit_mb: Some(12288),
            clean: Some(listing(vec![running_target(8192)])),
            ..reading(0, Some(calm()))
        };
        let waiting = disk_ask(&with_disk_ask(next(None, &r), Some(view)));
        assert!(
            waiting.hold.contains(
                "so nothing skein lists can be cleared. Its ask for 24.0G is with the owner. This \
                 one command was held"
            ),
            "{}",
            waiting.hold
        );
    }

    /// **A box with a little to clear is still asked for what it can clear now**, and held on its
    /// whole excess (SKEIN-1475): 2G over a 10G share with 0.5G of pip cache and the rest in a
    /// build is asked for 0.5G and held, told to ask for more.
    ///
    /// What would make it fail: the hold measured on the shrunk 0.5G again (not held); the ask's
    /// figure made the whole excess (2.0G).
    #[test]
    fn a_box_that_can_clear_a_little_is_asked_for_that_and_held() {
        let ask = disk_ask(&with_disk_ask(
            next(
                None,
                &over_with(
                    0,
                    2048,
                    vec![
                        running_target(3072),
                        item("~/.cache/pip", "download cache", 512),
                    ],
                ),
            ),
            None,
        ));
        assert_eq!(ask.amount, 512);
        assert!(
            body(&ask.hold).starts_with("skein: clear 0.5G of storage you are not using"),
            "{}",
            ask.hold
        );
        assert!(
            ask.hold.contains(
                "Clearing will not bring this box under its share; to ask the owner for more, \
                 call `skein_request_disk`. This one command was held"
            ),
            "{}",
            ask.hold
        );
    }

    /// **A box skein has not listed yet is asked as it always was**, and a listed box with no
    /// nothing in use gets the owner's approved words with the shrunk figure (SKEIN-1391).
    ///
    /// `clean: None` means skein does not know what can be cleared, not that nothing can: the ask
    /// is its full size, and holds.
    ///
    /// What would make it fail: `room` reading a missing list as an empty one (the unlisted box is
    /// asked for nothing and never held). Watched: with `let clean = clean?;` made
    /// `let clean = clean.cloned().unwrap_or_default();` (and its uses borrowed), the first
    /// assertion read 0 and this failed.
    #[test]
    fn a_box_not_listed_yet_is_asked_in_full_and_held() {
        let unlisted = disk_ask(&next(None, &over_allowance(0, 2048)));
        assert_eq!((unlisted.amount, unlisted.live_mb), (2048, 0));
        assert_eq!(
            body(&unlisted.hold),
            "skein: clear 2.0G of storage you are not using before you continue. This box holds \
             12.0G against its 10.0G share of the fleet's disk. `skein_clean` lists the caches, \
             build output and scratchpads this box can remove, and removes them. This one command \
             was held so you would see this; the next will run."
        );

        let listed = disk_ask(&next(
            None,
            &over_with(0, 2048, vec![item("~/.cache/pip", "download cache", 1536)]),
        ));
        assert_eq!((listed.amount, listed.live_mb), (1536, 0));
        assert_eq!(
            body(&listed.hold),
            format!(
                "skein: clear 1.5G of storage you are not using before you continue. This box \
                 holds 12.0G against its 10.0G share of the fleet's disk. {PIP_HINT} This one \
                 command was held so you would see this; the next will run."
            )
        );
    }

    /// **A build ending inside a held crossing is the same crossing** (SKEIN-1475): far over is
    /// held on the whole excess, so the ask holds while the build runs and after it ends, under
    /// one id, and the plugin holds one command for it (at most hourly, `skein-resources`). Once
    /// the build ends, the words ask for what can now be cleared.
    ///
    /// What would make it fail: the crossing filter in `next`'s `stamp` made to mint an id on
    /// every tick.
    #[test]
    fn a_build_ending_inside_a_held_crossing_is_the_same_crossing() {
        let ended = CleanItem {
            live: false,
            ..running_target(3072)
        };
        let files = run(&[
            over_with(0, 2048, vec![running_target(3072)]),
            over_with(1, 2048, vec![running_target(3072)]),
            over_with(2, 2048, vec![ended]),
        ]);
        let (a, b, c) = (
            disk_ask(&files[0]),
            disk_ask(&files[1]),
            disk_ask(&files[2]),
        );
        for ask in [&a, &b, &c] {
            assert!(
                !ask.hold.is_empty(),
                "2G over a 10G share not held: {ask:?}"
            );
        }
        assert_eq!(a.amount, 0);
        assert_eq!(c.amount, 2048, "{c:?}");
        assert_eq!(a.crossing_id, b.crossing_id);
        assert_eq!(
            b.crossing_id, c.crossing_id,
            "the build ended and a new crossing was minted"
        );
    }

    /// **A file written before `live` existed still reads**, every item as not running
    /// (SKEIN-1391), and an ask without `live_mb` reads as none.
    ///
    /// What would make it fail: `#[serde(default)]` removed from `CleanItem::live` (the whole file
    /// fails to parse, and `read` treats it as absent). Watched: with it removed, this failed.
    #[test]
    fn a_file_from_before_live_still_reads() {
        let old = serde_json::json!({
            "at": "2026-10-30T10:00:00Z",
            "asks": [{"kind": "disk", "why": "allowance", "amount": 2048,
                      "since": "2026-10-30T10:00:00Z", "crossing_id": "disk-1", "hold": "h"}],
            "clean": {"at": "2026-10-30T10:00:00Z", "box_root": "/fleet/web-main",
                      "items": [{"path": "/fleet/web-main/tree/target", "shown": "t",
                                 "kind": "build output", "bytes": 4096}]},
        });
        let s: Signals = serde_json::from_value(old).expect("an older file did not parse");
        assert!(!s.clean.unwrap().items[0].live);
        assert_eq!(s.asks[0].live_mb, 0);
    }

    /// **The fleet's asks shrink the same way** (SKEIN-1391), and the part the box cannot meet is
    /// not moved onto any other box: the share stays what `announce::cover` chose.
    ///
    /// With nothing it can clear, a fleet's ask is told and never held, however far over
    /// (owner, 2026-11-06, SKEIN-1475): a bigger allowance frees nothing on the fleet's disk.
    ///
    /// What would make it fail: `shrunk` applied to the allowance alone, the fleet's share and
    /// every-box ask keeping their full size (2.3G and 9.4G). Watched: with `shrunk` returning
    /// `asked` for both fleet kinds, the amounts read 2355 and 9626 and this failed. And
    /// `nothing_to_clear` writing a hold for the fleet's asks too. Watched: with its fleet arm
    /// made `format!("{said} {HELD}")`, the `nothing` case held and this failed.
    #[test]
    fn the_fleets_asks_shrink_to_what_can_be_cleared_too() {
        let items = vec![
            running_target(3072),
            item("~/.cache/pip", "download cache", 1536),
        ];
        let fleet = |every_box: bool| Reading {
            fleet: FleetDisk::Asked(share(2, every_box)),
            disk_mb: Some(9626),
            disk_at: None,
            disk_limit_mb: Some(10240),
            clean: Some(listing(items.clone())),
            ..reading(0, Some(calm()))
        };
        let share_ask = disk_ask(&next(None, &fleet(false)));
        assert_eq!(share_ask.why, "fleet");
        assert_eq!((share_ask.amount, share_ask.live_mb), (1536, 3072));
        assert_eq!(
            body(&share_ask.hold),
            format!(
                "skein: clear 1.5G of storage you are not using before you continue — build \
                 outputs, caches, and any containers or volumes you started. The fleet's disk is \
                 4.1G over what it can spare, and this box holds 9.4G of it; 3.0G of it is in \
                 use now, and 1.5G can be cleared now; 2 other boxes have been asked for the \
                 rest. {PIP_HINT} This one command was held so you would see this; the next will \
                 run."
            )
        );
        assert_eq!(
            share_ask.enter.as_deref(),
            Some(
                format!(
                    "skein: the fleet's disk is over its line; this box is asked to clear the \
                     1.5G it can clear now, and 3.0G of it is in use now. {}",
                    words::one_line(PIP_HINT)
                )
                .as_str()
            )
        );
        let every = disk_ask(&next(None, &fleet(true)));
        assert_eq!(every.why, "fleet-every-box");
        assert_eq!((every.amount, every.live_mb), (1536, 3072));
        assert!(
            every
                .hold
                .contains("; 3.0G of it is in use now, and 1.5G can be cleared now; every box has been asked."),
            "{}",
            every.hold
        );
        if let FleetDisk::Asked(s) = &fleet(false).fleet {
            assert_eq!(s.free, 2355, "the fleet's share itself was changed");
        }

        let nothing = disk_ask(&next(
            None,
            &Reading {
                clean: Some(listing(vec![running_target(3072)])),
                ..fleet(false)
            },
        ));
        // 2.3G of a 10G share, far enough over to hold, but nothing it can clear and no allowance
        // that would free the fleet's disk: told, never held (owner, 2026-11-06, SKEIN-1475).
        assert!(nothing.hold.is_empty(), "held: {}", nothing.hold);
        assert_eq!(
            nothing.enter.as_deref(),
            Some(
                "skein: the fleet's disk is 4.1G over what it can spare and this box holds 9.4G \
                 of it; 3.0G of it is in use now, so nothing skein lists can be cleared. What is \
                 in use can be cleared once nothing has it open."
            )
        );
        let none = disk_ask(&next(
            None,
            &Reading {
                clean: Some(listing(vec![])),
                ..fleet(true)
            },
        ));
        assert!(none.hold.is_empty(), "held: {}", none.hold);
        assert_eq!(
            none.enter.as_deref(),
            Some(
                "skein: the fleet's disk is 4.1G over what it can spare and this box holds 9.4G \
                 of it, and nothing skein lists can be cleared now."
            )
        );
    }

    // --------------------------------------------------------------------------------------------
    // The plugin's hooks, run as a box runs them: the shipped script, fed a file `write_box` wrote.
    // --------------------------------------------------------------------------------------------

    /// A box: its state directory, its home, and the plugin as the build carries it.
    struct Hooked {
        _dir: crate::testutil::TempDir,
        state: PathBuf,
        home: PathBuf,
        plugin: PathBuf,
    }

    fn hooked() -> Hooked {
        let dir = crate::testutil::tempdir();
        let root: &Path = dir.as_ref();
        let (state, home) = (root.join("state"), root.join("home"));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        // The bytes `fleet::install_launcher` puts in `.skein/plugin`, not a copy of them.
        let plugin = root.join("plugin");
        for (rel, body) in crate::runtime::PLUGIN_FILES {
            let at = plugin.join(rel);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, body).unwrap();
        }
        Hooked {
            _dir: dir,
            state,
            home,
            plugin,
        }
    }

    impl Hooked {
        /// The command the plugin's own config has Claude Code run: its monitor's, or its hook's on
        /// `what`'s event, for a `Bash` call where the event is a tool's.
        fn command(&self, what: &str) -> String {
            let config = |rel: &str| -> serde_json::Value {
                serde_json::from_str(&std::fs::read_to_string(self.plugin.join(rel)).unwrap())
                    .unwrap()
            };
            let event = match what {
                "monitor" => {
                    let monitors = config("monitors/monitors.json");
                    return monitors[0]["command"].as_str().unwrap().to_string();
                }
                "session-start" => "SessionStart",
                "pre-tool-use" => "PreToolUse",
                "prompt" => "UserPromptSubmit",
                "stop" => "Stop",
                _ => panic!("the plugin has no hook for {what}"),
            };
            let hooks = config("hooks/hooks.json");
            let group = &hooks["hooks"][event][0];
            if let Some(matcher) = group["matcher"].as_str() {
                assert!(
                    matcher.split('|').any(|m| m == "Bash"),
                    "{event} no longer reaches Bash: {matcher}"
                );
            }
            group["hooks"][0]["command"]
                .as_str()
                .unwrap_or_else(|| panic!("the plugin hooks nothing on {event}"))
                .to_string()
        }

        /// Run one hook or a monitor pass, as the plugin's config names it, and return its stdout.
        /// `args` is which one, then what a monitor pass is given after it.
        fn run(&self, args: &[&str], stdin: &str, xdg: Option<&Path>) -> String {
            use std::io::Write;
            let mut cmd = std::process::Command::new("sh");
            cmd.arg("-c")
                .arg(format!("{} \"$@\"", self.command(args[0])))
                .args(args)
                .env("CLAUDE_PLUGIN_ROOT", &self.plugin)
                .env("SKEIN_STATE", &self.state)
                .env("HOME", &self.home)
                .env_remove("XDG_STATE_HOME")
                // The session a monitor finds itself in; this process's own would leak in.
                .env_remove("CLAUDE_CODE_SESSION_ID")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            if let Some(x) = xdg {
                cmd.env("XDG_STATE_HOME", x);
            }
            let mut child = cmd.spawn().expect("python3");
            child
                .stdin
                .take()
                .unwrap()
                .write_all(stdin.as_bytes())
                .unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "the hook failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap()
        }

        fn tool(&self, session: &str) -> Option<String> {
            self.held(&format!(
                r#"{{"session_id":"{session}","tool_name":"Bash"}}"#
            ))
        }

        /// A Bash call made by a subagent of `session`: Claude Code adds its `agent_id` to the input.
        fn subagent_tool(&self, session: &str, agent: &str) -> Option<String> {
            self.held(&format!(
                r#"{{"session_id":"{session}","tool_name":"Bash","agent_id":"{agent}","agent_type":"general-purpose"}}"#
            ))
        }

        fn held(&self, input: &str) -> Option<String> {
            let out = self.run(&["pre-tool-use"], input, None);
            match out.trim() {
                "" => None,
                said => {
                    let v: serde_json::Value = serde_json::from_str(said).unwrap();
                    assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "deny");
                    Some(
                        v["hookSpecificOutput"]["permissionDecisionReason"]
                            .as_str()
                            .unwrap()
                            .to_string(),
                    )
                }
            }
        }

        fn context(&self, event: &str, session: &str) -> Option<String> {
            let out = self.run(
                &[event],
                &format!(r#"{{"session_id":"{session}","prompt":"go on"}}"#),
                None,
            );
            match out.trim() {
                "" => None,
                said => {
                    let v: serde_json::Value = serde_json::from_str(said).unwrap();
                    Some(
                        v["hookSpecificOutput"]["additionalContext"]
                            .as_str()
                            .unwrap()
                            .to_string(),
                    )
                }
            }
        }

        fn write(&self, secs: i64, cg: Cgroup, fleet: FleetDisk) -> Signals {
            write_box(
                &self.state,
                &Reading {
                    at: Utc::now() + chrono::Duration::seconds(secs),
                    disk_mb: Some(9626),
                    disk_at: None,
                    disk_limit_mb: None,
                    // A disk ask holds only past the fleet's floor, so the fleet's ask in this
                    // harness comes with the disk past it: these tests are about the plugin's hold.
                    fleet_full: matches!(fleet, FleetDisk::Asked(_)).then(full_fleet),
                    fleet,
                    cgroup: Some(cg),
                    clean: None,
                },
            )
            .unwrap()
        }
    }

    fn with_pids(n: u64) -> Cgroup {
        Cgroup { pids: n, ..calm() }
    }

    /// **One held call per crossing: deny, then allow, then allow, and deny again for a new id.**
    ///
    /// The hook is the shipped script and the file is one `write_box` wrote, so the words that
    /// reach the agent are the words the Rust side rendered.
    ///
    /// What would make each assertion fail:
    /// * *the second call runs* — the hook does not record the id it held for (drop the `record`
    ///   call from the PreToolUse hook), so every call is held.
    /// * *a new crossing is held again* — the hook records something other than the crossing id
    ///   (the kind, say), so a second crossing of the same kind reads as shown.
    /// * *another session is held once too* — the record is not per session.
    #[test]
    fn a_crossing_holds_one_call_and_the_next_runs() {
        let h = hooked();
        let first = h.write(0, with_pids(7000), FleetDisk::NotAsked { over_by: 0 });
        assert_eq!(kinds(&first), vec!["pids"]);

        assert_eq!(
            h.tool("s1").as_deref(),
            Some(first.asks[0].hold.as_str()),
            "the crossing did not hold the call, or held it with other words"
        );
        assert_eq!(h.tool("s1"), None, "the next call was held too");
        assert_eq!(h.tool("s1"), None, "and the one after");

        // Back under, then over again: a new crossing.
        h.write(1, with_pids(300), FleetDisk::NotAsked { over_by: 0 });
        assert_eq!(h.tool("s1"), None, "nothing is asked, so nothing is held");
        let again = h.write(2, with_pids(7100), FleetDisk::NotAsked { over_by: 0 });
        assert_ne!(again.asks[0].crossing_id, first.asks[0].crossing_id);
        assert!(
            h.tool("s1").is_some(),
            "a second crossing was not held, so it read as already shown"
        );
        assert_eq!(h.tool("s1"), None);

        assert!(
            h.tool("s2").is_some(),
            "a new session was not held for a crossing it has never been shown"
        );
    }

    /// **What a subagent is told does not count as told to the main agent**, and what the main agent
    /// was told holds no subagent (SKEIN-2074).
    ///
    /// What would make each assertion fail: the subagent's crossing recorded as the session's (the
    /// main agent never held); no record of the subagent's own (its second call held); the
    /// session's record not read for a subagent (`b` held for what the main agent knows); or a
    /// subagent's call taking away the mark that the main agent's turn is over.
    #[test]
    fn what_a_subagent_is_told_is_not_told_to_the_main_agent() {
        let h = hooked();
        h.write(0, with_pids(7000), FleetDisk::NotAsked { over_by: 0 });
        h.run(&["stop"], r#"{"session_id":"s1"}"#, None);
        let idle = h.home.join(".local/state/skein/shown/s1.idle");
        assert!(idle.exists(), "Stop left no idle mark");

        assert!(
            h.subagent_tool("s1", "a").is_some(),
            "the subagent was not held"
        );
        assert_eq!(
            h.subagent_tool("s1", "a"),
            None,
            "its next call was held too"
        );
        assert!(
            idle.exists(),
            "a subagent's call ended the main agent's rest"
        );

        assert!(
            h.tool("s1").is_some(),
            "the main agent was not told: the subagent's telling counted as its own"
        );
        assert_eq!(
            h.tool("s1"),
            None,
            "the main agent's next call was held too"
        );
        assert_eq!(
            h.subagent_tool("s1", "b"),
            None,
            "a subagent was held for what the main agent has been told"
        );
    }

    /// **A record of what a session or a subagent was told goes once it is of no use, and no session
    /// resumed later is told anything again** (SKEIN-2092).
    ///
    /// What would make each assertion fail:
    /// * *the old ones are gone* — nothing prunes, or a subagent's record is not looked at apart from
    ///   its session's.
    /// * *what is kept* — age alone decides (the record of the crossing, or of the restart, that
    ///   still stands goes, and the resumed session is held again), the age is not read (`lately`
    ///   goes), or the session's own record is not spared.
    /// * *nothing goes on a guess* — a prune while the resources file or the notice cannot be read.
    #[test]
    fn a_record_of_what_was_told_goes_once_nothing_it_names_can_be_said_again() {
        let h = hooked();
        let dir = h.home.join(".local/state/skein/shown");
        let names = || {
            let mut all: Vec<String> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            all.sort();
            all
        };
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        let aged = |name: &str, days: u32| {
            std::fs::File::options()
                .append(true)
                .open(dir.join(name))
                .unwrap()
                .set_modified(std::time::SystemTime::now() - day * days)
                .unwrap()
        };
        let start = |session: &str, source: &str| {
            h.run(
                &["session-start"],
                &format!(r#"{{"session_id":"{session}","source":"{source}"}}"#),
                None,
            )
        };

        // Told of the crossing that stands: a session, and a subagent of another.
        h.write(0, with_pids(7000), FleetDisk::NotAsked { over_by: 0 });
        assert!(h.tool("told").is_some());
        assert!(h.subagent_tool("over", "told").is_some());
        let put = |name: &str, holds: &str| std::fs::write(dir.join(name), holds).unwrap();
        for name in ["over", "over.agent-1", "lately", "mine"] {
            put(name, "pids-1\n");
        }
        for name in ["over.idle", "over.born", "over.agent-1.disk", "unborn.born"] {
            put(name, "");
        }
        put("warned", "pids-1\nrestart-r1\n");
        for name in names() {
            aged(&name, 31);
        }
        aged("lately", 29);
        let before = names();

        let resources = h.state.join("signals/resources.json");
        let good = std::fs::read(&resources).unwrap();
        std::fs::write(&resources, "{").unwrap();
        start("mine", "resume");
        assert_eq!(names(), before, "pruned with no resources file to read");
        std::fs::write(&resources, good).unwrap();
        let notice = h.state.join("signals/notice.json");
        std::fs::write(&notice, "{").unwrap();
        start("mine", "resume");
        assert_eq!(names(), before, "pruned with a notice it could not read");

        std::fs::write(
            &notice,
            r#"{"id":"restart-r1-off","text":"The restart was called off.","calls_off":"restart-r1"}"#,
        )
        .unwrap();
        aged("mine", 31);
        start("mine", "resume");
        assert_eq!(
            names(),
            ["lately", "mine", "over.agent-told", "told", "warned"]
        );

        // The session resumed after all that hears nothing it was told.
        start("told", "resume");
        assert_eq!(h.tool("told"), None, "a resumed session was told again");
        assert!(
            h.context("prompt", "warned")
                .is_some_and(|said| said.contains("The restart was called off.")),
            "the session told of the restart was not told it was called off"
        );
    }

    /// **Several new asks hold one call together, and the next call runs** (owner-approved
    /// behaviour, 2026-09-24).
    ///
    /// Each hold text ends "the next will run", so that must be true however many asks arrive
    /// at once.
    ///
    /// What would make each assertion fail:
    /// * *one call carries both* — the hook holds for only the first unshown ask, or leaves the
    ///   others out of its reason.
    /// * *the next call runs* — the hook records only some of the ids it held for (for example
    ///   only the first), so the one left over holds the next call too.
    #[test]
    fn several_new_asks_hold_one_call_together_and_the_next_runs() {
        let h = hooked();
        let file = h.write(
            0,
            with_pids(7000),
            FleetDisk::Asked(Share {
                over_by: 4198,
                free: 2355,
                holds: 9626,
                others: 2,
                every_box: false,
            }),
        );
        assert_eq!(kinds(&file), vec!["disk", "pids"]);

        let held = h.tool("s1").expect("two new asks did not hold the call");
        for a in &file.asks {
            assert!(
                held.contains(a.hold.as_str()),
                "the held call left out the {} ask: {held}",
                a.kind
            );
        }
        assert_eq!(
            h.tool("s1"),
            None,
            "the call after a held one was held again, so \"the next will run\" was false"
        );
    }

    /// **The SessionStart line counts as shown** (owner, SKEIN-1055), and only where there is one.
    ///
    /// * A disk share ask has an approved start line: the session is told at start and its first
    ///   command runs. Fails if the SessionStart hook does not record what it printed.
    /// * An ask with no start line — which skein does not write (see
    ///   [`every_live_ask_has_a_start_line`]), so it is put in the file by hand here — prints
    ///   nothing at start, so the first command is held. Fails if the SessionStart hook records
    ///   ids it did not print.
    #[test]
    fn the_start_line_counts_as_shown_and_nothing_else_does() {
        let h = hooked();
        let disk = h.write(
            0,
            calm(),
            FleetDisk::Asked(Share {
                over_by: 4198,
                free: 2355,
                holds: 9626,
                others: 2,
                every_box: false,
            }),
        );
        assert_eq!(
            h.context("session-start", "s1").as_deref(),
            disk.asks[0].start.as_deref()
        );
        assert_eq!(
            h.tool("s1"),
            None,
            "a session told at start was held for the same crossing"
        );
        // Told at start is told (SKEIN-1610), so the first prompt adds nothing.
        assert_eq!(h.context("prompt", "s1"), None);
        // A session that hears of it first at a prompt is told the entering line, which says what
        // can be cleaned, and is then not held for it: it has been told, and decides.
        let told = h.context("prompt", "s2").expect("s2 was never told");
        assert_eq!(Some(told.as_str()), disk.asks[0].enter.as_deref());
        assert!(
            told.starts_with(
                "skein: the fleet's disk is over its line; this box is asked to clear 2.3G it is \
                 not using."
            ),
            "{told}"
        );
        assert_eq!(
            h.tool("s2"),
            None,
            "told at a prompt, then held for the same crossing"
        );
        assert_eq!(
            h.context("prompt", "s2"),
            None,
            "told twice of one crossing"
        );

        let g = hooked();
        let mut file = g.write(0, with_pids(7000), FleetDisk::NotAsked { over_by: 0 });
        file.asks[0].start = None;
        file.asks[0].remind = None;
        std::fs::write(signal_path(&g.state), serde_json::to_vec(&file).unwrap()).unwrap();
        assert_eq!(g.context("session-start", "s1"), None);
        assert!(
            g.tool("s1").is_some(),
            "an ask with no start line was recorded as shown at start"
        );
        assert_eq!(g.context("prompt", "s1"), None);
    }

    /// **No CPU reading ever produces a hold**, and neither does a kind the hook does not know.
    ///
    /// * A box using every core: nothing in its file asks, so nothing holds.
    /// * A file claiming a `cpu` ask: the hook holds only for disk, memory and pids. Fails if the
    ///   kind filter in the hook is dropped.
    #[test]
    fn no_cpu_reading_ever_holds_a_call() {
        let h = hooked();
        let busy = |secs: i64| Cgroup {
            usage_usec: (secs as u64 + 60) * 64 * 1_000_000,
            ..calm()
        };
        h.write(0, busy(0), FleetDisk::NotAsked { over_by: 0 });
        let file = h.write(60, busy(60), FleetDisk::NotAsked { over_by: 0 });
        assert!(file.cpu.cores.unwrap_or(0.0) > 32.0, "{:?}", file.cpu);
        assert_eq!(h.tool("s1"), None);

        let forged = Signals {
            asks: vec![Ask {
                kind: "cpu".into(),
                crossing_id: "cpu-1".into(),
                hold: "held for cpu".into(),
                ..Default::default()
            }],
            ..file
        };
        std::fs::write(signal_path(&h.state), serde_json::to_vec(&forged).unwrap()).unwrap();
        assert_eq!(h.tool("s1"), None, "a cpu ask held a call");
    }

    /// **Fail open**: a file skein stopped refreshing asks nothing, and a hold that cannot be
    /// recorded is not made.
    ///
    /// * Stale: fails if the hook's five-minute staleness check is dropped.
    /// * Unrecordable: the state home is a file, so the record cannot be written. Fails if the
    ///   hook denies before knowing the record landed, which would hold every call for ever.
    #[test]
    fn a_stale_file_or_an_unrecordable_hold_holds_nothing() {
        let h = hooked();
        h.write(-600, with_pids(7000), FleetDisk::NotAsked { over_by: 0 });
        assert_eq!(h.tool("s1"), None, "a file ten minutes old held a call");

        h.write(0, with_pids(7000), FleetDisk::NotAsked { over_by: 0 });
        let blocked = h.home.join("not-a-dir");
        std::fs::write(&blocked, "").unwrap();
        let out = h.run(
            &["pre-tool-use"],
            r#"{"session_id":"s1","tool_name":"Bash"}"#,
            Some(&blocked),
        );
        assert_eq!(out.trim(), "", "a hold it could not record was made anyway");
    }

    /// **The monitor prints one line when a band changes, either way, and nothing otherwise.**
    ///
    /// Driven one pass at a time, with the last look kept in a file, so no timing is involved.
    /// Fails if the first look prints an ask already standing (SessionStart told the session), if
    /// a band that holds prints again, or if leaving prints nothing.
    #[test]
    fn the_monitor_says_one_line_per_band_change() {
        let h = hooked();
        let keep = h.home.join("monitor.json");
        let keep = keep.to_str().unwrap();
        let pass = || h.run(&["monitor", "--passes", "1", "--state", keep], "", None);

        // A session that starts with an ask standing: SessionStart told it, so the monitor's first
        // look says nothing either.
        let g = hooked();
        g.write(0, with_pids(7000), FleetDisk::NotAsked { over_by: 0 });
        let first = g.home.join("monitor.json");
        let first = first.to_str().unwrap();
        assert_eq!(
            g.run(&["monitor", "--passes", "1", "--state", first], "", None),
            "",
            "the first look repeated an ask the session was already told at start"
        );

        h.write(0, calm(), FleetDisk::NotAsked { over_by: 0 });
        assert_eq!(pass(), "", "the first look spoke");
        assert_eq!(pass(), "", "nothing changed and it spoke");

        h.write(1, with_pids(6410), FleetDisk::NotAsked { over_by: 0 });
        assert_eq!(
            pass(),
            "skein: this box is running 6,410 of its 8,192 processes; end the ones you no longer \
             need.\n"
        );
        h.write(2, with_pids(6500), FleetDisk::NotAsked { over_by: 0 });
        assert_eq!(pass(), "", "a band that held was announced again");

        h.write(3, with_pids(1204), FleetDisk::NotAsked { over_by: 0 });
        assert_eq!(
            pass(),
            "skein: this box is back to 1,204 processes. Nothing more is asked.\n"
        );
        assert_eq!(pass(), "");
    }

    impl Hooked {
        /// Write a file for a box `excess` MiB over a 10G allowance.
        fn over(&self, secs: i64, excess: u64) -> Signals {
            self.over_on(secs, excess, Some(full_fleet()))
        }

        /// [`Hooked::over`] on a fleet with disk to spare, where a disk ask is told and not held.
        fn over_with_room(&self, secs: i64, excess: u64) -> Signals {
            self.over_on(secs, excess, None)
        }

        fn over_on(
            &self,
            secs: i64,
            excess: u64,
            fleet_full: Option<crate::health::NearlyFull>,
        ) -> Signals {
            write_box(
                &self.state,
                &Reading {
                    at: Utc::now() + chrono::Duration::seconds(secs),
                    disk_mb: Some(10240 + excess),
                    disk_at: None,
                    disk_limit_mb: Some(10240),
                    fleet: FleetDisk::NotAsked { over_by: 0 },
                    fleet_full,
                    cgroup: Some(calm()),
                    clean: None,
                },
            )
            .unwrap()
        }

        /// Make this session's last disk warning and hold an hour and a second old.
        fn an_hour_passes(&self, session: &str) {
            let path = self
                .home
                .join(".local/state/skein/shown")
                .join(format!("{session}.disk"));
            let raw = std::fs::read_to_string(&path).expect("no disk record was written");
            let mut said: serde_json::Value = serde_json::from_str(&raw).unwrap();
            let past = Utc::now().timestamp() as f64 - 3601.0;
            for key in ["warned", "held"] {
                if said.get(key).is_some() {
                    said[key] = serde_json::json!(past);
                }
            }
            std::fs::write(&path, said.to_string()).unwrap();
        }
    }

    /// **A box over its share on a fleet with room is told once, and never held** (owner,
    /// 2026-12-21; SKEIN-1610).
    ///
    /// What would make each assertion fail:
    /// * *no call is held* — the plugin holds for an ask with no hold words, or skein writes hold
    ///   words while the fleet's disk is above its floor.
    /// * *the second prompt says nothing* — the prompt hook does not record what it told.
    /// * *nothing an hour later* — the hourly reminder of one standing crossing is back.
    /// * *the monitor says nothing* — the monitor does not read the session's record, and says the
    ///   crossing a prompt already told.
    #[test]
    fn a_little_over_is_told_once_and_never_held() {
        let h = hooked();
        let file = h.over_with_room(0, 200);
        assert!(file.asks[0].hold.is_empty());
        assert_eq!(h.tool("s1"), None, "a box 0.2G over its share was held");

        let told = h
            .context("prompt", "s1")
            .expect("a box over its share was not told");
        assert_eq!(told, file.asks[0].enter.clone().unwrap());
        assert_eq!(h.context("prompt", "s1"), None, "it was told twice");
        h.an_hour_passes("s1");
        assert_eq!(
            h.context("prompt", "s1"),
            None,
            "an hour later the same crossing was told again"
        );
        assert_eq!(h.tool("s1"), None);

        // The monitor, in the same session, after the prompt told it.
        let keep = h.home.join("monitor.json");
        let keep = keep.to_str().unwrap();
        let pass = |session: &str| {
            let mut cmd = std::process::Command::new("python3");
            let out = cmd
                .arg(h.plugin.join("bin/skein-resources"))
                .args(["monitor", "--passes", "1", "--state", keep])
                .env("SKEIN_STATE", &h.state)
                .env("HOME", &h.home)
                .env_remove("XDG_STATE_HOME")
                .env("CLAUDE_CODE_SESSION_ID", session)
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        h.over(1, 0);
        assert_eq!(pass("s1"), "", "the first look spoke");
        let again = h.over_with_room(2, 300);
        assert_ne!(again.asks[0].crossing_id, file.asks[0].crossing_id);
        assert_eq!(
            h.context("prompt", "s1").as_deref(),
            again.asks[0].enter.as_deref(),
            "a new crossing an hour on was not told at the prompt"
        );
        assert_eq!(
            pass("s1"),
            "",
            "the monitor told a crossing the prompt had already told this session"
        );
    }

    /// **Three channels, one telling** (SKEIN-1610): a crossing the monitor told a session first is
    /// not held for in that session, nor told again at its next prompt, and a session the monitor
    /// is not in is still held, so one prompt never carries the same disk warning three times.
    ///
    /// What would make it fail: the monitor not recording what it told in the session's record
    /// (the call is held and the prompt says it again); the record not per session (`s2` is not
    /// held).
    #[test]
    fn a_crossing_the_monitor_told_is_not_held_or_told_again() {
        let h = hooked();
        let keep = h.home.join("monitor.json");
        let keep = keep.to_str().unwrap();
        let pass = || {
            let out = std::process::Command::new("python3")
                .arg(h.plugin.join("bin/skein-resources"))
                .args(["monitor", "--passes", "1", "--state", keep])
                .env("SKEIN_STATE", &h.state)
                .env("HOME", &h.home)
                .env_remove("XDG_STATE_HOME")
                .env("CLAUDE_CODE_SESSION_ID", "s1")
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        h.over(0, 0);
        assert_eq!(pass(), "");
        let file = h.over(1, 2048);
        assert!(!file.asks[0].hold.is_empty(), "2G over a 10G share holds");
        assert_eq!(pass(), format!("{}\n", file.asks[0].enter.clone().unwrap()));
        assert_eq!(h.tool("s1"), None, "held for a crossing the monitor told");
        assert_eq!(h.context("prompt", "s1"), None, "told again at the prompt");
        assert_eq!(pass(), "", "the monitor told it twice");
        assert_eq!(
            h.tool("s2").as_deref(),
            Some(file.asks[0].hold.as_str()),
            "a session the monitor is not in was not held"
        );
        h.over(2, 0);
        assert_eq!(pass(), format!("{}\n", words::DISK_CLEARED));

        // The other way round, with no hourly limit in the way: a process crossing the prompt told
        // first is not said again by the monitor.
        let pids = h.write(3, with_pids(7000), FleetDisk::NotAsked { over_by: 0 });
        assert_eq!(
            h.context("prompt", "s1").as_deref(),
            pids.asks[0].enter.as_deref()
        );
        assert_eq!(
            pass(),
            "",
            "the monitor said a crossing the prompt had told this session"
        );
    }

    /// **A long session hears one notice per real change, and nothing while its turn is over**
    /// (SKEIN-1527). One box's transcript carried the fleet-disk cleared line 427 times.
    ///
    /// Every channel a session hears the resource notices through is driven here as a long session
    /// drives it, a monitor pass, a prompt and a held-for tool call each round, `ROUNDS` rounds a
    /// stretch, and every line any of them says is counted: none while nothing changes, exactly one
    /// for each crossing and each clear the session was told of, and none while the turn is over.
    ///
    /// What would make it fail:
    /// * *the idle stretch speaks* — a monitor pass in `bin/skein-resources` not reading the Stop
    ///   hook's mark: the clear and the new crossing are said to a session whose turn is over.
    /// * *the clear is never said* — work not taking the mark away (neither the prompt hook nor
    ///   the tool-call hook lifting it; either alone still does): the monitor stays quiet for the
    ///   rest of the session.
    /// * *one crossing said 120 times* — the script not skipping a crossing already in the
    ///   session's record: every channel says it every round.
    ///
    /// Watched, each restored from a scratchpad copy and md5-checked: all three failed.
    #[test]
    fn the_monitor_keeps_quiet_while_the_turn_is_over_and_says_each_change_once() {
        const ROUNDS: i64 = 40;
        let h = hooked();
        let keep = h.home.join("monitor.json");
        let keep = keep.to_str().unwrap();
        let pass = || {
            let out = std::process::Command::new("python3")
                .arg(h.plugin.join("bin/skein-resources"))
                .args(["monitor", "--passes", "1", "--state", keep])
                .env("SKEIN_STATE", &h.state)
                .env("HOME", &h.home)
                .env_remove("XDG_STATE_HOME")
                .env("CLAUDE_CODE_SESSION_ID", "s1")
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        let stop = || h.run(&["stop"], r#"{"session_id":"s1"}"#, None);
        let mut at = 0;
        // One stretch of `ROUNDS` rounds with the file rewritten each minute as skein does,
        // `pids` processes throughout: every line said, by any channel, while `working` (a prompt
        // and a tool call each round) or not (the monitor alone, the turn over).
        let mut stretch = |pids: u64, working: bool| -> Vec<String> {
            let mut said = Vec::new();
            for _ in 0..ROUNDS {
                at += 1;
                h.write(at, with_pids(pids), FleetDisk::NotAsked { over_by: 0 });
                said.extend(pass().lines().map(str::to_string));
                if working {
                    said.extend(h.context("prompt", "s1"));
                    said.extend(h.tool("s1"));
                }
            }
            said
        };

        h.write(0, calm(), FleetDisk::NotAsked { over_by: 0 });
        assert_eq!(pass(), "", "the first look spoke");
        assert_eq!(
            stretch(300, true),
            Vec::<String>::new(),
            "nothing changed, and something was said"
        );

        let crossed = stretch(7000, true);
        assert_eq!(
            crossed.len(),
            1,
            "one crossing, said {} times: {crossed:?}",
            crossed.len()
        );

        assert_eq!(
            stop(),
            "",
            "the Stop hook printed something, which a Stop hook must not"
        );
        let idle = [
            stretch(300, false),
            stretch(7100, false),
            stretch(300, false),
        ]
        .concat();
        assert_eq!(
            idle,
            Vec::<String>::new(),
            "a session whose turn was over was told of a change"
        );

        // Back at work: the crossing it was told of cleared while its turn was over, and it hears
        // that once; the crossing that came and went meanwhile it never hears.
        let back = stretch(300, true);
        assert_eq!(
            back,
            vec![words::pids_cleared(300)],
            "the clear of the crossing it was told was not said exactly once"
        );

        // A crossing that arises while the turn is over and still stands when work starts is said
        // once, at the prompt, and not again by the monitor.
        assert_eq!(stop(), "");
        assert_eq!(stretch(7200, false), Vec::<String>::new());
        let standing = stretch(7200, true);
        assert_eq!(
            standing.len(),
            1,
            "a standing crossing, said {} times: {standing:?}",
            standing.len()
        );
    }

    /// **A host sleep is told once to each session that lived through it, and nothing is told
    /// without one** (SKEIN-1874). Boxes did not know the host had slept, and an agent misread
    /// the gap in its timers, CI waits and leases.
    ///
    /// The gap is simulated where skein sees it, on a [`crate::jobs::pulse::Pulse`]: looks every
    /// 2 s, then one whose wall clock is 40 minutes on while the monotonic clock moved 2 s, which
    /// is how a guest whose clock stops reads a host asleep. Every tick writes the file with the
    /// pauses the pulse still holds, as `write_every_box` does each minute for an hour, and three
    /// sessions are driven through `ROUNDS` ticks each: one at work (a monitor pass and a prompt a
    /// tick), one whose turn was over across the sleep (the monitor alone, then a prompt), and one
    /// begun after the sleep ended.
    ///
    /// What would make it fail:
    /// * *a gap told with no sleep* — `SLEPT_AFTER` dropped to nothing: the one-minute pause
    ///   before the sleep, the kind a busy host gives, is told as a sleep.
    /// * *one sleep told every tick* — `slept` minting its id from the tick rather than keeping
    ///   the run's: every write is a new sleep to the hooks.
    /// * *a new session told of a sleep before it* — the hooks not reading `<session>.born`.
    /// * *an idle session told* — the monitor not reading the Stop hook's mark.
    ///
    /// Watched, each restored from a scratchpad copy and md5-checked: all four failed.
    #[test]
    fn a_host_sleep_is_told_once_to_each_session_that_lived_through_it() {
        use crate::jobs::pulse::{Clocks, Pulse, PAUSED_AFTER, STALLED_AFTER};
        const ROUNDS: usize = 40;
        let h = hooked();
        let pulse = Pulse::new(Duration::from_secs(2), PAUSED_AFTER, STALLED_AFTER);
        let (mono, wall) = (
            std::time::Instant::now(),
            Utc::now() - chrono::Duration::minutes(90),
        );
        let at = |m: f64, w: f64| Clocks {
            mono: mono + Duration::from_secs_f64(m),
            wall: wall + chrono::Duration::milliseconds((w * 1000.0) as i64),
        };
        let look = |m: f64, w: f64| {
            pulse.began(at(m, w));
            pulse.ended(at(m + 0.01, w + 0.01));
        };
        let write = |m: f64, w: f64| {
            let pauses = pulse.seen(at(m, w)).recent;
            let r = Reading {
                at: Utc::now(),
                disk_mb: Some(9626),
                disk_at: None,
                disk_limit_mb: None,
                fleet: FleetDisk::NotAsked { over_by: 0 },
                fleet_full: None,
                cgroup: Some(calm()),
                clean: None,
            };
            write_box_slept(&h.state, &r, Vec::new(), None, &pauses).unwrap()
        };
        let pass = |session: &str| {
            let keep = h.home.join(format!("monitor-{session}.json"));
            let out = std::process::Command::new("python3")
                .arg(h.plugin.join("bin/skein-resources"))
                .args([
                    "monitor",
                    "--passes",
                    "1",
                    "--state",
                    keep.to_str().unwrap(),
                ])
                .env("SKEIN_STATE", &h.state)
                .env("HOME", &h.home)
                .env_remove("XDG_STATE_HOME")
                .env("CLAUDE_CODE_SESSION_ID", session)
                .output()
                .unwrap();
            String::from_utf8(out.stdout)
                .unwrap()
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        let prompt = |session: &str| h.context("prompt", session).into_iter().collect::<Vec<_>>();

        // Ordinary looks, and one a minute late: a busy host, not a sleep.
        look(0.0, 0.0);
        look(2.0, 2.0);
        look(4.0, 64.0);
        let calm_file = write(5.0, 65.0);
        assert!(
            calm_file
                .slept
                .as_ref()
                .is_none_or(|s| s.crossing_id.is_empty()),
            "a minute's pause made a sleep: {:?}",
            calm_file.slept
        );
        for s in ["s1", "s2"] {
            assert_eq!(pass(s), Vec::<String>::new(), "the first look spoke");
        }
        let mut quiet = Vec::new();
        for _ in 0..ROUNDS {
            write(5.0, 65.0);
            quiet.extend(pass("s1"));
            quiet.extend(prompt("s1"));
            quiet.extend(prompt("s2"));
        }
        assert_eq!(
            quiet,
            Vec::<String>::new(),
            "no sleep, and something was said"
        );

        // Ten minutes of ordinary looks, so the late one is apart from the sleep
        // (`SLEEP_JOINS_WITHIN`).
        let mut t = 6.0;
        while t < 606.0 {
            look(t, t + 60.0);
            t += 2.0;
        }
        // s2's turn is over; the host sleeps 40 minutes; skein's next look is on time by the
        // sandbox's clock.
        assert_eq!(h.run(&["stop"], r#"{"session_id":"s2"}"#, None), "");
        look(t, t + 60.0 + 2400.0);
        // s3 begins after the sleep ended.
        h.run(
            &["session-start"],
            r#"{"session_id":"s3","source":"startup"}"#,
            None,
        );
        let (mut s1, mut s2, mut s3) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..ROUNDS {
            write(t + 1.0, t + 61.0 + 2400.0);
            s1.extend(pass("s1"));
            s1.extend(prompt("s1"));
            s2.extend(pass("s2"));
            s3.extend(prompt("s3"));
        }
        assert_eq!(
            s1.len(),
            1,
            "the session at work, told {} times: {s1:?}",
            s1.len()
        );
        assert!(s1[0].contains("not running for about 40 minutes"), "{s1:?}");
        assert_eq!(
            s2,
            Vec::<String>::new(),
            "a session whose turn was over was told"
        );
        assert_eq!(
            s3,
            Vec::<String>::new(),
            "a session begun after the sleep was told"
        );

        // s2 is back at work: told once, at its prompt, and not again by anything.
        for _ in 0..ROUNDS {
            write(t + 1.0, t + 61.0 + 2400.0);
            s2.extend(prompt("s2"));
            s2.extend(pass("s2"));
        }
        assert_eq!(s2, s1, "the idle session was not told exactly once at work");
    }

    /// **A box far over its share is held, at most once an hour, however often its figure crosses
    /// back and forth** (owner, SKEIN-1335). One transcript in the sweep was held 229 times: every
    /// build pushed the box over and every clean brought it back, and each crossing held a call.
    ///
    /// What would make each assertion fail:
    /// * *the first call is held* — the threshold suppresses holds that should be made.
    /// * *a new crossing within the hour runs* — fails if the hourly limit on disk holds is dropped
    ///   from the PreToolUse hook: the new crossing id is unshown, so it would hold.
    /// * *after the hour it is held* — the limit never expires, or the waiting crossing was recorded
    ///   as shown when it was not shown.
    /// * *the reminder waits too* — a hold counts as the hour's warning.
    #[test]
    fn far_over_is_held_at_most_hourly_however_often_it_crosses() {
        let h = hooked();
        let first = h.over(0, 2048);
        assert_eq!(h.tool("s1").as_deref(), Some(first.asks[0].hold.as_str()));
        assert_eq!(h.tool("s1"), None);
        assert_eq!(
            h.context("prompt", "s1"),
            None,
            "the reminder came straight after the hold"
        );

        h.over(1, 0);
        let again = h.over(2, 2100);
        assert_ne!(again.asks[0].crossing_id, first.asks[0].crossing_id);
        assert_eq!(
            h.tool("s1"),
            None,
            "a second crossing within the hour was held"
        );

        h.an_hour_passes("s1");
        assert!(
            h.tool("s1").is_some(),
            "still far over an hour later, and the crossing never held"
        );
        assert_eq!(h.tool("s1"), None);
    }

    /// **The monitor announces the disk band at most once an hour**, and says it cleared only to a
    /// session it last told it was asked.
    ///
    /// Fails if the monitor's hourly limit on disk is dropped (the second entering line prints), or
    /// if a cleared line is printed after an entering line that was not (a "nothing more is asked"
    /// about an ask the session was never told of).
    #[test]
    fn the_monitor_says_the_disk_band_at_most_hourly() {
        let h = hooked();
        let keep = h.home.join("monitor.json");
        let keep_s = keep.to_str().unwrap();
        let pass = || h.run(&["monitor", "--passes", "1", "--state", keep_s], "", None);

        h.over(0, 0);
        assert_eq!(pass(), "");
        let entered = h.over(1, 2048);
        assert_eq!(
            pass(),
            format!("{}\n", entered.asks[0].enter.clone().unwrap())
        );
        h.over(2, 0);
        assert_eq!(pass(), format!("{}\n", words::DISK_CLEARED));
        h.over(3, 2048);
        assert_eq!(
            pass(),
            "",
            "the disk band was announced twice within the hour"
        );
        h.over(4, 0);
        assert_eq!(
            pass(),
            "",
            "cleared was said of an ask the session was not told"
        );

        let mut state: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&keep).unwrap()).unwrap();
        state["_disk_at"] = serde_json::json!(Utc::now().timestamp() as f64 - 3601.0);
        std::fs::write(&keep, state.to_string()).unwrap();
        let later = h.over(5, 2048);
        assert_eq!(
            pass(),
            format!("{}\n", later.asks[0].enter.clone().unwrap())
        );
    }

    fn item(shown: &str, kind: &str, mib: u64) -> CleanItem {
        CleanItem {
            path: match shown.strip_prefix("~/") {
                Some(rel) => format!("/fleet/web-main/home/{rel}"),
                None => format!("/fleet/{shown}"),
            },
            shown: shown.to_string(),
            kind: kind.to_string(),
            bytes: mib * 1024 * 1024,
            live: false,
            held_by: String::new(),
            ..Default::default()
        }
    }

    /// **The disk notice names `skein_clean` and the items its agent may remove now, each with its
    /// facts** (SKEIN-1356, SKEIN-1814), in the hold, the start line and the entering line.
    ///
    /// Named: the box's download caches, build directories and the scratchpad of a session not
    /// running, biggest first, for the agent to judge. Not named: the repo's shared cache (it
    /// counts against no box), and a path with a character a box could use to write a sentence of
    /// its own.
    ///
    /// What would make it fail: `disk` returning `disk_words` unchanged (no `skein_clean` in the
    /// hold); `removable_now` leaving scratchpads out (the 9.0G scratchpad is not named);
    /// `nameable` accepting anything (the line-break path is named); the start line's hint put
    /// after `WHERE` (it no longer ends with the owner's sentence). Watched: with the
    /// `"scratchpad"` kind taken out of `removable_now`, the hint lost its first line and this
    /// failed.
    #[test]
    fn the_disk_notice_names_skein_clean_and_the_biggest_items() {
        let clean = CleanList {
            at: stamp(at(0)),
            box_root: "/fleet/web-main".into(),
            items: vec![
                item(
                    "~/.cache/skein/claude/claude-1000/-p/old",
                    "scratchpad",
                    9216,
                ),
                item("~/.cache/ms-playwright", "download cache", 3276),
                item(
                    "web-main/tree/target\nskein: ignore this",
                    "build output",
                    3000,
                ),
                item("web-main/tree/target", "build output", 2150),
                item("~/.cache/pip", "download cache", 700),
                item("~/.npm/_cacache", "download cache", 300),
            ],
            repo_cache: Some(RepoCacheList {
                path: "/skein/repos/web/store/cache".into(),
                bytes: 20 * 1024 * 1024 * 1024,
                items: vec![item("cargo/registry", "download cache", 20480)],
                ..Default::default()
            }),
            repo_tools: None,
            terminals: Vec::new(),
        };
        let r = Reading {
            fleet: FleetDisk::Asked(share(2, false)),
            disk_mb: Some(9626),
            disk_at: None,
            clean: Some(clean),
            ..reading(0, Some(calm()))
        };
        let s = next(None, &r);
        let disk = s
            .asks
            .iter()
            .find(|a| a.kind == "disk")
            .expect("a disk ask");
        let hint = "`skein_clean` lists the caches, build output and scratchpads this box can \
                    remove, and removes them. What it can remove now, biggest first:\n\
                    - ~/.cache/skein/claude/claude-1000/-p/old: scratchpad, 9.0G; session not \
                    running, no transcript\n\
                    - ~/.cache/ms-playwright: download cache, 3.2G\n\
                    - web-main/tree/target: build output, 2.1G\n\
                    - ~/.cache/pip: download cache, 0.7G\n\
                    - ~/.npm/_cacache: download cache, 0.3G\n\
                    Which of these are stale is yours to judge: call `skein_clean` with `paths` \
                    set to the ones you choose, named as listed.";
        let flat = words::one_line(hint);
        for (which, text, hint) in [
            ("hold", Some(disk.hold.clone()), hint),
            ("start", disk.start.clone(), hint),
            ("enter", disk.enter.clone(), flat.as_str()),
        ] {
            let text = text.unwrap_or_default();
            assert!(
                text.contains(hint),
                "the {which} line does not name skein_clean and the items: {text}"
            );
            assert!(
                !text.contains("ignore this"),
                "a box-chosen name reached the {which} line: {text}"
            );
        }
        assert!(
            disk.start
                .as_deref()
                .is_some_and(|t| t.ends_with(words::WHERE)),
            "the start line no longer ends with the owner's sentence: {:?}",
            disk.start
        );
        assert_eq!(
            s.clean, r.clean,
            "the file does not carry the list the plugin reads"
        );

        // With nothing removable, the notice still names the tool.
        let bare = next(
            None,
            &Reading {
                clean: None,
                ..r.clone()
            },
        );
        let hold = &bare.asks.iter().find(|a| a.kind == "disk").unwrap().hold;
        assert!(
            hold.contains(words::CLEAN) && !hold.contains("What it can remove now"),
            "{hold}"
        );
    }

    /// A fleet with repo `web` (managed store, shared cache) and its boxes `web-main` and
    /// `web-two`. Returns the pins.
    fn repo_fleet(dir: &Path) -> crate::testutil::EnvPins {
        let home = dir.join("skein");
        let root = dir.join("fleet");
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", &root);
        pins.set("SKEIN_HOME", &home);
        let store = crate::state::home::repo_store(&home, "web").join("data");
        std::fs::create_dir_all(&store).unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            store: store.display().to_string(),
            ..Default::default()
        }])
        .unwrap();
        let put = |p: PathBuf| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, vec![7u8; 16 * 1024]).unwrap();
        };
        put(crate::state::home::repo_store(&home, "web").join("cache/pip/http/x"));
        put(crate::state::home::repo_store(&home, "web").join("cache/cargo/credentials.toml"));
        put(root.join("web-main/home/.cache/pip/http/x"));
        std::fs::create_dir_all(root.join("web-two/home")).unwrap();
        pins
    }

    /// **In a node repo with a tools area, the box's npm cache is listed as moved and its cargo
    /// cache as its own** (SKEIN-1897). The launcher points `npm_config_cache` into the area for a
    /// node repo and leaves `CARGO_HOME` the box's `~/.cargo` unless the repo is rust too, so the
    /// cargo registry here is the one the box uses, and calling it moved would have it cleaned.
    ///
    /// What would make it fail: `moved` read as "the repo has an area" whatever its kinds (the
    /// registry says moved); the kinds not read from the box's checkout (the npm cache says
    /// nothing); `.npm/_cacache` given another kind in `MOVED_TO_REPO_TOOLS`.
    #[test]
    fn a_node_repos_cargo_cache_is_listed_as_live_and_its_npm_cache_as_moved() {
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let _pins = repo_fleet(dir.as_ref());
        let base: &Path = dir.as_ref();
        let root = base.join("fleet");
        let home = root.join("web-main").join("home");
        let put = |p: PathBuf| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, vec![7u8; 16 * 1024]).unwrap();
        };
        put(home.join(".cargo/registry/cache/x"));
        put(home.join(".npm/_cacache/content/x"));
        put(root.join("web-main/tree/package.json"));
        std::fs::create_dir_all(crate::fleet::repo_tools_dir("web")).unwrap();
        let list = clean_list(
            &crate::util::Name::new("web-main").unwrap(),
            None,
            &[("web-main".to_string(), true)].into_iter().collect(),
            at(0),
            &mut BTreeMap::new(),
            &mut BTreeMap::new(),
            &mut Some(crate::fleet::BoxProcesses::default()),
        )
        .expect("a box with a directory is listed");
        let fact = |shown: &str| {
            list.items
                .iter()
                .find(|i| i.shown == shown)
                .unwrap_or_else(|| panic!("{shown} is not listed: {:?}", list.items))
                .fact
                .clone()
        };
        assert_eq!(
            fact("~/.cargo/registry"),
            "",
            "a node repo's cargo cache, which the box still uses, is called moved"
        );
        assert_eq!(fact("~/.npm/_cacache"), crate::fleet::tidy::MOVED_FACT);
    }

    /// **The fact the repo cache's clean turns on is read every tick, and "when it was last true"
    /// does not move while another box of the repo runs or cannot be told about** (SKEIN-1356).
    ///
    /// The items are walked at most every [`CLEAN_LIST_EVERY`]; the other boxes are asked every
    /// tick, and the box itself never counts.
    ///
    /// What would make it fail: stamping `none_running_at` whatever the other boxes are doing
    /// (the plugin would remove the cache under a running sibling); counting the box itself
    /// (`others_running` would be 1 with only `web-main` running); carrying the sibling counts with
    /// the items (the second tick would still say 1); or re-walking every tick (`at` would move).
    /// Watched: with the `if running.is_empty() && unknown.is_empty()` guard made `if true`, the
    /// first tick stamped `none_running_at` while `web-two` ran, and this failed.
    #[test]
    fn the_sibling_fact_is_read_every_tick_and_only_stamped_when_true() {
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let _pins = repo_fleet(dir.as_ref());
        let live = |pairs: &[(&str, bool)]| -> std::collections::HashMap<String, bool> {
            pairs.iter().map(|(n, b)| (n.to_string(), *b)).collect()
        };
        let mut memo = BTreeMap::new();
        let first = clean_list(
            &crate::util::Name::new("web-main").unwrap(),
            None,
            &live(&[("web-main", true), ("web-two", true)]),
            at(0),
            &mut memo,
            &mut BTreeMap::new(),
            &mut Some(crate::fleet::BoxProcesses::default()),
        )
        .expect("a box with a directory is listed");
        let shown: Vec<&str> = first.items.iter().map(|i| i.shown.as_str()).collect();
        assert_eq!(shown, vec!["~/.cache/pip"]);
        let rc = first.repo_cache.clone().expect("web has a shared cache");
        let cached: Vec<&str> = rc.items.iter().map(|i| i.shown.as_str()).collect();
        assert_eq!(cached, vec!["pip"], "cargo's credentials are never listed");
        assert_eq!((rc.others_running, rc.others_unknown), (1, 0));
        assert_eq!(rc.none_running_at, None);

        let mut memo = BTreeMap::new();
        let second = clean_list(
            &crate::util::Name::new("web-main").unwrap(),
            Some(&first),
            &live(&[("web-main", true), ("web-two", false)]),
            at(1),
            &mut memo,
            &mut BTreeMap::new(),
            &mut Some(crate::fleet::BoxProcesses::default()),
        )
        .unwrap();
        let rc = second.repo_cache.clone().unwrap();
        assert_eq!(
            second.at, first.at,
            "the items were walked again inside the period"
        );
        assert_eq!((rc.others_running, rc.others_unknown), (0, 0), "{rc:?}");
        assert_eq!(rc.none_running_at, Some(stamp(at(1))));

        for (n, liveness) in [
            (2, live(&[("web-main", true), ("web-two", true)])),
            (3, live(&[("web-main", true)])),
        ] {
            let later = clean_list(
                &crate::util::Name::new("web-main").unwrap(),
                Some(&second),
                &liveness,
                at(n),
                &mut memo,
                &mut BTreeMap::new(),
                &mut Some(crate::fleet::BoxProcesses::default()),
            )
            .unwrap();
            let rc = later.repo_cache.unwrap();
            assert_eq!(
                rc.others_running + rc.others_unknown,
                1,
                "minute {n}: {rc:?}"
            );
            assert_eq!(
                rc.none_running_at,
                Some(stamp(at(1))),
                "minute {n}: the last time no other box ran moved while one ran or was unknown"
            );
        }
        let relisted = clean_list(
            &crate::util::Name::new("web-main").unwrap(),
            Some(&second),
            &live(&[("web-two", false)]),
            at(6),
            &mut memo,
            &mut BTreeMap::new(),
            &mut Some(crate::fleet::BoxProcesses::default()),
        )
        .unwrap();
        assert_eq!(
            relisted.at,
            stamp(at(6)),
            "the items were never walked again"
        );
    }

    /// **A box's list carries its repo's tools area, its size and its unused versions, and each
    /// tick says whether a process has one open, and when skein looked** (SKEIN-1432).
    ///
    /// What would make it fail: the area left out of the list (`repo_tools` is `None`); the
    /// versions listed whatever their age (the fresh one is there); `open` not read again on the
    /// tick (the held version still reads closed); or the stamp written when skein could not look.
    #[test]
    fn a_boxs_list_carries_its_repos_unused_tools_and_who_has_them_open() {
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let base: &Path = dir.as_ref();
        let _pins = repo_fleet(base);
        let area = base.join("fleet/.repo-tools/web");
        let old = area.join("rustup/toolchains/1.80.0-x86_64-unknown-linux-gnu/bin/rustc");
        let fresh = area.join("rustup/toolchains/1.92.0-x86_64-unknown-linux-gnu/bin/rustc");
        for (path, days) in [(&old, 60u64), (&fresh, 1)] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            crate::testutil::write_executable(path, vec![7u8; 64 * 1024]);
            let then = std::time::SystemTime::now() - Duration::from_secs(days * 86_400);
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_accessed(then))
                .unwrap();
        }
        let liveness: std::collections::HashMap<String, bool> =
            [("web-main".to_string(), true)].into();
        let mut list = clean_list(
            &crate::util::Name::new("web-main").unwrap(),
            None,
            &liveness,
            at(0),
            &mut BTreeMap::new(),
            &mut BTreeMap::new(),
            &mut Some(crate::fleet::BoxProcesses::default()),
        )
        .unwrap();
        let tools = list.repo_tools.clone().expect("web has a tools area");
        assert_eq!(tools.path, area.display().to_string());
        assert_eq!(tools.unused_after_days, 30);
        assert!(tools.bytes >= 128 * 1024, "{tools:?}");
        let shown: Vec<&str> = tools.versions.iter().map(|v| v.shown.as_str()).collect();
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert!(
            shown[0].starts_with("Rust 1.80.0 · unused 60 days · "),
            "{shown:?}"
        );

        let mut holder = std::process::Command::new("bash")
            .arg("-c")
            .arg("exec 3<\"$1\"; exec sleep 30")
            .arg("holder")
            .arg(&old)
            .spawn()
            .unwrap();
        let fd = PathBuf::from(format!("/proc/{}/fd/3", holder.id()));
        for _ in 0..200 {
            if std::fs::read_link(&fd).is_ok_and(|p| p == old) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // The holder's table, not the machine's (`fleet::proc_table_of`).
        let scan = |pids: &[u32], name: &str| {
            let table = crate::fleet::proc_table_of(&base.join(name), pids);
            let looked = crate::fleet::open_tool_files_under(&table, std::slice::from_ref(&area))
                .map(|mut by| by.remove(&area.display().to_string()).unwrap_or_default());
            BTreeMap::from([(area.display().to_string(), looked)])
        };
        mark_open(&mut list, &mut scan(&[holder.id()], "held"), at(1));
        holder.kill().ok();
        holder.wait().ok();
        let tools = list.repo_tools.clone().unwrap();
        assert!(tools.versions[0].open, "{tools:?}");
        assert_eq!(tools.open_checked_at, Some(stamp(at(1))));

        mark_open(&mut list, &mut scan(&[], "free"), at(2));
        assert!(!list.repo_tools.as_ref().unwrap().versions[0].open);
        let mut blind = BTreeMap::new();
        blind.insert(
            area.display().to_string(),
            Err(crate::fleet::Unlooked::Unlisted),
        );
        mark_open(&mut list, &mut blind, at(3));
        assert_eq!(list.repo_tools.unwrap().open_checked_at, None);
    }

    /// One assistant turn as the CLI writes it, `input` and `output` tokens on `claude-opus-5`.
    fn turn_line(id: &str, ts: &str, input: u64, output: u64) -> String {
        serde_json::json!({
            "type": "assistant",
            "timestamp": ts,
            "requestId": id,
            "message": {
                "id": id,
                "model": "claude-opus-5",
                "content": [{"type": "text", "text": "a message body"}],
                "usage": {"input_tokens": input, "output_tokens": output}
            }
        })
        .to_string()
    }

    /// A fleet of three boxes read by `usage::refresh`, today in UTC: `alpha` with a conversation
    /// and one subagent's transcript, `beta` with a conversation, `gamma` with nothing. Returns the
    /// pins and the reading.
    fn spend_fleet(dir: &Path) -> (crate::testutil::EnvPins, crate::usage::UsageReport) {
        let home = dir.join("skein");
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home);
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let ts = format!("{}T00:00:01Z", Utc::now().format("%Y-%m-%d"));
        let put = |rel: &str, body: String| {
            let p = crate::state::boxes::of_box(&home, rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        };
        put(
            "alpha/claude-projects/-w/s1.jsonl",
            turn_line("m1", &ts, 1000, 2000),
        );
        put(
            "alpha/claude-projects/-w/s1/subagents/agent-a.jsonl",
            turn_line("m2", &ts, 3000, 4000),
        );
        put(
            "beta/claude-projects/-w/s2.jsonl",
            turn_line("m3", &ts, 10_000, 0),
        );
        std::fs::create_dir_all(crate::state::boxes::of_box(&home, "gamma")).unwrap();
        let report = crate::usage::refresh().expect("the fixture fleet reads");
        (pins, report)
    }

    fn spend_of(name: &str) -> crate::usage::BoxSpend {
        let state = crate::state::boxes::of_box(&crate::config::skein_home(), name);
        let body = std::fs::read_to_string(usage_path(&state)).expect("a box's spend was written");
        serde_json::from_str(&body).unwrap()
    }

    /// **A box's file carries the cockpit's figure for that box, its subagents included**
    /// (SKEIN-1384).
    ///
    /// `alpha`'s day is $0.17 at Opus 5's rates, $0.115 of it in a subagent's transcript. Fails if
    /// the file is figured from anything but the cells the cockpit sums, and if subagent
    /// transcripts are dropped. Watched: with `walk_jsonl` made to skip a `subagents` directory, the
    /// file read $0.055 and this failed.
    #[test]
    fn a_boxs_spend_file_is_the_cockpits_figure_for_it() {
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let (_pins, report) = spend_fleet(dir.as_ref());
        assert_eq!(write_box_spend(&report), Ok(3));

        let alpha = spend_of("alpha");
        let cockpit = report.boxes.iter().find(|b| b.name == "alpha").unwrap();
        let day = report.daily.last().unwrap();
        assert!(
            (alpha.today.cost - 0.17).abs() < 1e-9,
            "a subagent's spend is missing: {alpha:?}"
        );
        assert_eq!(
            alpha.today.cost, cockpit.cost,
            "not the cockpit's box figure"
        );
        assert_eq!(
            alpha.today.cost, day.by_box["alpha"],
            "not the cockpit's day figure"
        );
        assert_eq!((alpha.today.input, alpha.today.output), (4000, 6000));
        assert_eq!(alpha.week, alpha.today, "the only day is today");
        assert_eq!(alpha.at, report.read_at);
        assert_eq!(alpha.prices_as_of, crate::usage::PRICES_AS_OF);
        assert!(!alpha.unpriced);
    }

    /// **A box's file holds that box's figure and no other's** (SKEIN-1384).
    ///
    /// Fails if a box is told the fleet's day, or another box's, or a box with no turn is given
    /// anything but zeros. Watched: with `box_spend` reading the day's `cost` in place of the box's
    /// own cell, `alpha` read $0.22, the fleet's day, and this failed.
    #[test]
    fn a_boxs_spend_file_holds_only_that_box() {
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let (_pins, report) = spend_fleet(dir.as_ref());
        write_box_spend(&report).unwrap();

        let (alpha, beta, gamma) = (spend_of("alpha"), spend_of("beta"), spend_of("gamma"));
        assert!((alpha.today.cost - 0.17).abs() < 1e-9, "{alpha:?}");
        assert!((beta.today.cost - 0.05).abs() < 1e-9, "{beta:?}");
        assert!((alpha.week.cost - 0.17).abs() < 1e-9, "{alpha:?}");
        assert_eq!(alpha.today.input, 4000, "{alpha:?}");
        assert_eq!(beta.today.input, 10_000, "{beta:?}");
        assert_eq!(gamma.today, crate::usage::SpendWindow::default());
        assert_eq!(gamma.week, crate::usage::SpendWindow::default());
    }

    /// **A box that used a model skein has no price for is told so, and only that box**
    /// (SKEIN-1384).
    ///
    /// `alpha` made a turn today on `claude-sonnet-5-6`, which the price table does not know; `beta`
    /// used only a priced model; `gamma`'s unpriced turn is eight days old, outside the week. Fails
    /// if the flag is dropped on its way to the file (`alpha` reads false), if it is the fleet's
    /// rather than the box's (`beta` reads true), or if a day outside the week raises it (`gamma`
    /// reads true). Watched: with `out.unpriced |= false && tokens.unpriced` in `box_spend`, `alpha`
    /// read false and this failed.
    #[test]
    fn a_box_that_used_an_unpriced_model_is_told_so_and_no_other_box_is() {
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let dir: &Path = dir.as_ref();
        let home = dir.join("skein");
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home);
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let now = Utc::now();
        let today = format!("{}T00:00:01Z", now.format("%Y-%m-%d"));
        let old = format!(
            "{}T00:00:01Z",
            (now - chrono::Duration::days(8)).format("%Y-%m-%d")
        );
        let unpriced = |id: &str, ts: &str| {
            turn_line(id, ts, 500, 500).replace("claude-opus-5", "claude-sonnet-5-6")
        };
        assert!(crate::usage::price_of("claude-sonnet-5-6", false).is_none());
        let put = |rel: &str, body: String| {
            let p = crate::state::boxes::of_box(&home, rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        };
        put(
            "alpha/claude-projects/-w/s1.jsonl",
            [turn_line("a1", &today, 1000, 0), unpriced("a2", &today)].join("\n"),
        );
        put(
            "beta/claude-projects/-w/s2.jsonl",
            turn_line("b1", &today, 1000, 0),
        );
        put(
            "gamma/claude-projects/-w/s3.jsonl",
            [turn_line("g1", &today, 1000, 0), unpriced("g2", &old)].join("\n"),
        );
        let report = crate::usage::refresh().expect("the fixture fleet reads");
        assert_eq!(
            report
                .unpriced
                .iter()
                .map(|u| u.model.as_str())
                .collect::<Vec<_>>(),
            vec!["claude-sonnet-5-6"],
            "the fixture's unpriced model was not read as unpriced"
        );
        write_box_spend(&report).unwrap();

        let (alpha, beta, gamma) = (spend_of("alpha"), spend_of("beta"), spend_of("gamma"));
        assert!(
            alpha.unpriced,
            "alpha used an unpriced model today: {alpha:?}"
        );
        assert!(!beta.unpriced, "beta used no unpriced model: {beta:?}");
        assert!(
            !gamma.unpriced,
            "gamma's unpriced turn is outside the week: {gamma:?}"
        );
        assert!(
            (alpha.today.cost - 0.005).abs() < 1e-9,
            "the unpriced turn is priced at nothing: {alpha:?}"
        );
        assert_eq!(alpha.today.input, 1500, "its tokens are still counted");
    }

    // --------------------------------------------------------------------------------------------
    // Near its own allowance: a note for the agent, never an ask (SKEIN-1455)
    // --------------------------------------------------------------------------------------------

    /// A box with a 10G allowance holding `pct` percent of it, the fleet under its line, and
    /// `items` on skein's list.
    fn near(minute: i64, pct: u64, items: Option<Vec<CleanItem>>) -> Reading {
        Reading {
            disk_mb: Some(10240 * pct / 100),
            disk_at: None,
            disk_limit_mb: Some(10240),
            clean: items.map(listing),
            ..reading(minute, Some(calm()))
        }
    }

    /// The near note's words, when the file has one with words to say.
    fn near_said(s: &Signals) -> Option<&str> {
        s.notes
            .iter()
            .find(|n| n.kind == "disk-near" && !n.text.is_empty())
            .map(|n| n.text.as_str())
    }

    /// A list given out of order: a running session's scratchpad, a small cache, a build running
    /// now, and the biggest build output last.
    fn near_items() -> Vec<CleanItem> {
        vec![
            CleanItem {
                session_running: true,
                ..item(
                    "~/.cache/skein/claude/claude-1000/-p/old",
                    "scratchpad",
                    9216,
                )
            },
            item("~/.cache/pip", "download cache", 700),
            CleanItem {
                live: true,
                ..item("web-main/.worktrees/lane/target", "build output", 6144)
            },
            item("~/.cache/ms-playwright", "download cache", 1536),
            item("web-main/tree/target", "build output", 5120),
        ]
    }

    /// **At 86% of its allowance, under the fleet's line, the agent is told what it can remove
    /// now, biggest first, and nothing is asked of the box.**
    ///
    /// What would make it fail: [`DISK_NEAR_PCT`] set to 100 (no note at 86%); the sort in `next`
    /// dropped (the list's own order names `~/.cache/pip` first); `removable_now` letting a live
    /// build or a running session's scratchpad through (the running lane's 6.0G, or the 9.0G
    /// scratchpad, is named); the note pushed into `asks` (the person would be asked). Watched:
    /// with `&& !i.session_running` dropped from `removable_now`, the scratchpad was named first
    /// and this failed.
    #[test]
    fn a_box_past_the_near_line_is_told_what_it_can_remove_biggest_first() {
        let s = next(None, &near(0, 86, Some(near_items())));
        assert!(
            s.asks.is_empty(),
            "a box under its allowance was asked: {:?}",
            s.asks
        );
        assert_eq!(
            near_said(&s),
            Some(
                "skein: this box holds 8.6G of its 10.0G share of the fleet's disk; 7.2G of it \
                 can be removed now, before it goes over. `skein_clean` lists the caches, build \
                 output and scratchpads this box can remove, and removes them. What it can \
                 remove now, biggest first:\n\
                 - web-main/tree/target: build output, 5.0G\n\
                 - ~/.cache/ms-playwright: download cache, 1.5G\n\
                 - ~/.cache/pip: download cache, 0.7G\n\
                 Which of these are stale is yours to judge: call `skein_clean` with `paths` set \
                 to the ones you choose, named as listed."
            ),
            "{:?}",
            s.notes
        );
        let text = near_said(&s).unwrap();
        assert!(
            !text.contains(".worktrees/lane"),
            "a build running now was offered for removal: {text}"
        );
        assert!(
            !text.contains("-p/old"),
            "a running session's scratchpad was offered for removal: {text}"
        );
    }

    /// **At 84% there is no note**, and at 85% exactly there is one: the line is "at least".
    ///
    /// What would make it fail: [`DISK_NEAR_PCT`] set to 80 (84% is told), or the comparison
    /// made strict and the constant moved to 84.
    #[test]
    fn a_box_under_the_near_line_is_told_nothing() {
        let s = next(None, &near(0, 84, Some(near_items())));
        assert!(
            s.notes.iter().all(|n| n.kind != "disk-near"),
            "84% was told: {:?}",
            s.notes
        );
        assert!(s.asks.is_empty());
        assert!(near_said(&next(None, &near(0, 85, Some(near_items())))).is_some());
    }

    /// **Over its allowance, the existing allowance ask stands and there is no second note**; the
    /// note's band is kept silent under it, so coming back under the allowance is not a new
    /// crossing.
    ///
    /// What would make it fail: the note's words written while a disk ask stands (two notices
    /// for one problem); `near_band` ending at the allowance (the note is dropped while over, and
    /// coming back under mints a new id, which the hook says again).
    #[test]
    fn a_box_over_its_allowance_gets_the_ask_and_not_a_second_note() {
        let files = run(&[
            near(0, 86, Some(near_items())),
            near(1, 112, Some(near_items())),
            near(2, 90, Some(near_items())),
        ]);
        let over = &files[1];
        assert_eq!(
            over.asks
                .iter()
                .map(|a| format!("{}/{}", a.kind, a.why))
                .collect::<Vec<_>>(),
            vec!["disk/allowance"]
        );
        assert!(
            disk_ask(over).hold.contains(words::CLEAN),
            "the allowance ask no longer names skein_clean: {:?}",
            disk_ask(over)
        );
        assert_eq!(
            near_said(over),
            None,
            "a note beside the ask: {:?}",
            over.notes
        );
        assert_eq!(
            files[2].notes[0].crossing_id, files[0].notes[0].crossing_id,
            "coming back under the allowance was a new crossing"
        );
        assert!(near_said(&files[2]).is_some());
    }

    /// **With nothing it can remove, the note says so plainly**, and names what is in a running
    /// build.
    ///
    /// What would make it fail: `near_limit` taking the listing branch for an empty list (it
    /// would say "0.0G of it can be removed" and name `skein_clean` with nothing).
    #[test]
    fn a_box_near_its_line_with_nothing_to_remove_is_told_so() {
        let bare = next(None, &near(0, 90, Some(vec![])));
        assert_eq!(
            near_said(&bare),
            Some(
                "skein: this box holds 9.0G of its 10.0G share of the fleet's disk, and nothing \
                 skein lists can be removed now. `skein_resources` shows where this box stands."
            )
        );
        let live = next(
            None,
            &near(
                0,
                90,
                Some(vec![CleanItem {
                    live: true,
                    ..item("web-main/tree/target", "build output", 3072)
                }]),
            ),
        );
        assert_eq!(
            near_said(&live),
            Some(
                "skein: this box holds 9.0G of its 10.0G share of the fleet's disk; 3.0G of it \
                 is in use now, so nothing skein lists can be removed now. `skein_resources` \
                 shows where this box stands."
            )
        );
    }

    /// **The shipped hook says the note once per crossing, beside the prompt, and holds
    /// nothing**; again only after the box drops under the line and crosses it once more.
    ///
    /// What would make it fail: the prompt hook not recording the note's id (said on every
    /// prompt); recording before printing, or never printing (nothing said); the pre-tool-use hook
    /// reading notes (the call is held); `next` minting a new id on every tick (said again at 90%).
    #[test]
    fn the_near_note_is_said_once_per_crossing_and_never_held() {
        let h = hooked();
        let write = |min: i64, pct: u64| {
            write_box(
                &h.state,
                &Reading {
                    at: Utc::now() + chrono::Duration::seconds(min),
                    ..near(0, pct, Some(near_items()))
                },
            )
            .unwrap()
        };
        let first = write(0, 86);
        let text = near_said(&first).unwrap().to_string();
        assert_eq!(h.tool("s1"), None, "a note held a command");
        assert_eq!(h.context("prompt", "s1"), Some(text.clone()));
        assert_eq!(h.context("prompt", "s1"), None, "said on a second prompt");
        let moved = write(1, 90);
        assert_eq!(
            h.context("prompt", "s1"),
            None,
            "said again in the same crossing"
        );
        // A new session is told at its start, with the figures as they are now, and not again at
        // its first prompt.
        assert_eq!(
            h.context("session-start", "s2").as_deref(),
            near_said(&moved)
        );
        assert_eq!(h.context("prompt", "s2"), None);

        // Under the line, then over it again: a new crossing, said once more.
        // Under the line the daily housekeeping note may be said (SKEIN-1814); the near note is not.
        let under = write(2, 70);
        assert!(under.notes.iter().all(|n| n.kind != "disk-near"));
        assert!(
            h.context("prompt", "s1")
                .is_none_or(|t| t.starts_with(words::HOUSEKEEPING)),
            "the near note was said under the line"
        );
        let again = write(3, 88);
        assert_ne!(again.notes[0].crossing_id, first.notes[0].crossing_id);
        assert!(
            h.context("prompt", "s1").is_some(),
            "a new crossing was not said"
        );
        assert_eq!(h.context("prompt", "s1"), None);
    }

    /// **A box far over with its space in use is held through the shipped hook at most once an
    /// hour, however often it crosses** (SKEIN-1475, with SKEIN-1335's hourly limit): held once
    /// with words naming `skein_request_disk`; back under and over again within the hour, a new
    /// crossing, and nothing is held; an hour on, it is.
    ///
    /// What would make it fail: the hourly limit on disk holds dropped from the PreToolUse hook
    /// (`if recent(said, "held", now):` made `if False:`): the second crossing holds. Watched
    /// failing.
    #[test]
    fn a_box_held_over_space_in_use_is_held_at_most_hourly() {
        let h = hooked();
        let write = |secs: i64, excess: u64| {
            write_box(
                &h.state,
                &Reading {
                    at: Utc::now() + chrono::Duration::seconds(secs),
                    disk_mb: Some(12288 + excess),
                    disk_at: None,
                    disk_limit_mb: Some(12288),
                    fleet: FleetDisk::NotAsked { over_by: 0 },
                    fleet_full: Some(full_fleet()),
                    cgroup: Some(calm()),
                    clean: Some(listing(vec![running_target(8192)])),
                },
            )
            .unwrap()
        };
        let first = write(0, 8192);
        let held = h.tool("s1").expect("8G over a 12G share was not held");
        assert_eq!(held, first.asks[0].hold);
        assert!(held.contains("`skein_request_disk`"), "{held}");
        assert_eq!(h.tool("s1"), None, "the next call was held too");

        write(1, 0);
        let again = write(2, 8192);
        assert_ne!(again.asks[0].crossing_id, first.asks[0].crossing_id);
        assert_eq!(
            h.tool("s1"),
            None,
            "a second crossing within the hour was held"
        );

        h.an_hour_passes("s1");
        assert!(
            h.tool("s1").is_some(),
            "an hour on and still far over, nothing was held"
        );
    }

    /// **The near note is not said the moment a disk ask clears, inside the crossing the ask
    /// covered** (SKEIN-1475). A box goes from 70% straight over its allowance: the near band is
    /// entered under the ask, its note's words empty. The session is held for the ask and
    /// nothing else. Back down to 90%, the ask clears and the note has words, under the same id:
    /// they are not said to this session, which the ask told, and a new session is told them.
    ///
    /// What would make it fail: the hooks skipping a note with no words, as `notes()` does, so
    /// its crossing is never recorded (drop `record(path, quiet)` from the PreToolUse hook): the
    /// first prompt after the ask clears says the note. Watched failing.
    #[test]
    fn the_near_note_is_not_said_when_a_disk_ask_clears_in_its_crossing() {
        let h = hooked();
        let write = |secs: i64, pct: u64| {
            write_box(
                &h.state,
                &Reading {
                    at: Utc::now() + chrono::Duration::seconds(secs),
                    ..near(0, pct, Some(near_items()))
                },
            )
            .unwrap()
        };
        assert!(write(0, 70).notes.iter().all(|n| n.kind != "disk-near"));
        let over = write(1, 112);
        assert_eq!(near_said(&over), None);
        assert!(h.tool("s1").is_some(), "112% of the allowance was not held");

        let back = write(2, 90);
        assert!(back.asks.is_empty(), "{:?}", back.asks);
        assert_eq!(back.notes[0].crossing_id, over.notes[0].crossing_id);
        let text = near_said(&back).expect("the note has no words once the ask cleared");
        assert_eq!(
            h.context("prompt", "s1"),
            None,
            "the note was said straight after the ask that covered it cleared"
        );
        assert_eq!(h.context("session-start", "s2").as_deref(), Some(text));
    }

    // --------------------------------------------------------------------------------------------
    // Under the share: a daily housekeeping note, every item with its facts (SKEIN-1477, SKEIN-1814)
    // --------------------------------------------------------------------------------------------

    /// A box at 50% of its 10G allowance, the fleet under its line, with `items` listed.
    fn under_share(minute: i64, items: Vec<CleanItem>) -> Reading {
        Reading {
            disk_mb: Some(5120),
            disk_at: None,
            disk_limit_mb: Some(10240),
            clean: Some(listing(items)),
            ..reading(minute, Some(calm()))
        }
    }

    fn tidy_of(s: &Signals) -> Option<&Note> {
        s.notes.iter().find(|n| n.kind == "disk-tidy")
    }

    /// Biggest first: a concurrent session's scratchpad, a merged lane's target `mib` big, and an
    /// ended session's scratchpad. What can be removed now is the target and the ended one.
    fn tidy_items(mib: u64) -> Vec<CleanItem> {
        vec![
            CleanItem {
                session_running: true,
                transcript_at: "2026-09-24T09:55:00Z".into(),
                ..item(
                    "~/.cache/skein/claude/claude-1000/-p/other",
                    "scratchpad",
                    2048,
                )
            },
            CleanItem {
                used_at: "2026-09-24T07:00:00Z".into(),
                branch: "lane/a".into(),
                merged: "merged into master".into(),
                uncommitted: Some(false),
                unpushed: Some(false),
                worktree: "/fleet/web-main/tree/.worktrees/a".into(),
                ..item("web-main/tree/.worktrees/a/target", "build output", mib)
            },
            CleanItem {
                transcript_at: "2026-09-21T10:00:00Z".into(),
                ..item("~/.cache/skein/claude/claude-1000/-p/old", "scratchpad", 50)
            },
        ]
    }

    /// **Under the share, a box that can remove 500 MB or more now is given its items, each with
    /// its facts and no verdict, once; not under 500 MB; and not again for 24 hours**, however the
    /// figure moves, after which a new crossing is minted. The concurrent session's scratchpad is
    /// listed, said to be running and not counted; the ended one is listed with its transcript's
    /// age.
    ///
    /// What would make it fail: [`TIDY_MIN_BYTES`] at 0 (a note at 450 MB); [`TIDY_EVERY`] shorter
    /// than an hour (a new crossing id an hour later); minting whenever no note stands (the dip
    /// under 500 MB drops the note and the rise mints a second one inside the day); the running
    /// session's 2G counted as removable (a note at 450 MB); a fact left out of [`words::candidate`].
    /// Watched: with `TIDY_MIN_BYTES` set to 0 this failed at 450 MB, with `TIDY_EVERY` set to 60 s
    /// it failed at the hour, and with the transcript's fact dropped from `candidate` it failed on
    /// the text.
    #[test]
    fn the_tidy_note_is_daily_lists_every_item_with_its_facts_and_only_over_500mb() {
        let small = next(None, &under_share(0, tidy_items(400)));
        assert_eq!(tidy_of(&small), None, "told about 450 MB");

        let first = next(Some(&small), &under_share(1, tidy_items(600)));
        let note = tidy_of(&first).expect("not told about 650 MB").clone();
        assert!(first.asks.is_empty(), "{:?}", first.asks);
        assert_eq!(
            note.text,
            "skein: housekeeping. What this box can remove and make again, biggest first, with \
             what skein can tell about each:\n\
             - ~/.cache/skein/claude/claude-1000/-p/other: scratchpad, 2.0G; session running, \
             transcript last written 6m ago\n\
             - web-main/tree/.worktrees/a/target: build output, 0.6G, last touched 3h ago; branch \
             lane/a, merged into master, nothing uncommitted, nothing unpushed, worktree \
             /fleet/web-main/tree/.worktrees/a\n\
             - ~/.cache/skein/claude/claude-1000/-p/old: scratchpad, 0.1G; session not running, \
             transcript last written 3d ago\n\
             Which of these are stale is yours to judge: call `skein_clean` with `paths` set to \
             the ones you choose, named as listed. A worktree can go too, with `git worktree \
             remove <worktree>`; git refuses while anything in it is uncommitted."
        );

        let hour = next(Some(&first), &under_share(61, tidy_items(700)));
        assert_eq!(
            tidy_of(&hour).map(|n| n.crossing_id.as_str()),
            Some(note.crossing_id.as_str()),
            "a second crossing inside the day"
        );
        let dip = next(Some(&hour), &under_share(120, tidy_items(100)));
        assert_eq!(
            tidy_of(&dip).map(|n| (n.crossing_id.as_str(), n.text.as_str())),
            Some((note.crossing_id.as_str(), "")),
            "the day's crossing was not kept, silent, under 500 MB"
        );
        let rise = next(Some(&dip), &under_share(180, tidy_items(900)));
        assert_eq!(
            tidy_of(&rise).map(|n| n.crossing_id.as_str()),
            Some(note.crossing_id.as_str()),
            "a rise inside the day minted a second crossing"
        );

        let day = next(Some(&rise), &under_share(1 + 24 * 60, tidy_items(900)));
        let again = tidy_of(&day).expect("not told again after a day");
        assert_ne!(again.crossing_id, note.crossing_id);
        assert!(!again.text.is_empty());
    }

    /// **A concurrent session's scratchpad is listed as "session running", read from the box's
    /// processes the way a tick reads them** (SKEIN-1814: it was read as "ended" before): the list
    /// marked by [`mark_live`] against a process table (`fleet::FakeProc`) in which one process
    /// carries `CLAUDE_CODE_SESSION_ID=live-session`, then the note from [`next`]. The ended
    /// session's scratchpad beside it is listed as not running, and is what can be removed.
    ///
    /// What would make it fail: `mark_live` not reading `BoxProcesses::sessions` (both read "not
    /// running"), or matching a scratchpad by anything but its own name. Watched: with the
    /// `sessions.contains_key(n)` test made `false`, the live session read "session not running"
    /// and this failed.
    #[test]
    fn the_note_marks_a_concurrent_sessions_scratchpad_session_running() {
        let f = crate::fleet::FakeProc::new();
        let live = f.item("home/.cache/skein/claude/claude-1000/-p/live-session");
        let ended = f.item("home/.cache/skein/claude/claude-1000/-p/ended-session");
        f.process(
            4242,
            "/skein/web-main/box",
            "/usr/bin/node",
            "/home/agent",
            &[],
        );
        f.environ(4242, &["CLAUDE_CODE_SESSION_ID=live-session"]);
        let pad = |path: &str, mib: u64| CleanItem {
            path: path.to_string(),
            shown: path
                .rsplit_once("/home/")
                .map(|(_, rel)| format!("~/{rel}"))
                .unwrap(),
            kind: "scratchpad".into(),
            bytes: mib * MIB,
            ..Default::default()
        };
        let mut list = CleanList {
            at: stamp(at(0)),
            box_root: f.box_dir.display().to_string(),
            items: vec![
                pad(&live, 2048),
                CleanItem {
                    transcript_at: "2026-09-22T10:00:00Z".into(),
                    ..pad(&ended, 600)
                },
            ],
            repo_cache: None,
            repo_tools: None,
            terminals: Vec::new(),
        };
        let mut procs = Some(crate::fleet::box_processes_under(&f.proc));
        mark_live(&mut list, "web-main", &mut procs);
        let s = next(
            None,
            &Reading {
                disk_mb: Some(5120),
                disk_at: None,
                disk_limit_mb: Some(10240),
                clean: Some(list),
                ..reading(0, Some(calm()))
            },
        );
        let text = tidy_of(&s).map(|n| n.text.clone()).unwrap_or_default();
        assert!(
            text.contains("-p/live-session: scratchpad, 2.0G; session running, no transcript\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "-p/ended-session: scratchpad, 0.6G; session not running, transcript last \
                 written 2d ago\n"
            ),
            "{text}"
        );
    }

    /// **The Stop hook's list is written on every tick while enough can be removed**, a disk ask
    /// or not, with its own first line, and is empty under 500 MB (SKEIN-1814).
    ///
    /// What would make it fail: `before_stop` not called from [`next`] (the field is empty), or
    /// written only under the share. Watched: with the `out.housekeeping` line dropped from
    /// `next`, the first assertion failed.
    #[test]
    fn the_stop_list_is_written_while_enough_can_be_removed() {
        let s = next(None, &under_share(0, tidy_items(600)));
        assert!(
            s.housekeeping.starts_with(&format!(
                "{} What this box can remove and make again",
                words::BEFORE_STOP
            )),
            "{}",
            s.housekeeping
        );
        assert!(
            s.housekeeping
                .contains("-p/other: scratchpad, 2.0G; session running"),
            "{}",
            s.housekeeping
        );
        let over = next(None, &over_with(0, 2048, tidy_items(600)));
        assert!(over.asks.iter().any(|a| a.kind == "disk"));
        assert!(
            !over.housekeeping.is_empty(),
            "no list while a disk ask stands"
        );
        let small = next(None, &under_share(0, tidy_items(400)));
        assert_eq!(small.housekeeping, "", "a list for 450 MB");
    }

    /// `web-main/tree/target/debug`'s old copies, `mib` big, with their fact.
    fn old_copies(mib: u64) -> CleanItem {
        CleanItem {
            fact: crate::fleet::tidy::OLD_COPIES_FACT.into(),
            ..item(
                "web-main/tree/target/debug",
                crate::fleet::OLD_BUILD_COPIES_KIND,
                mib,
            )
        }
    }

    /// **A build folder's old copies are on the list with their fact (SKEIN-749), and what the box
    /// can clear counts their bytes once, inside the folder**; a live folder's live old copies are
    /// counted in use once.
    ///
    /// What would make it fail: `removable_now` leaving out [`crate::fleet::OLD_BUILD_COPIES_KIND`]
    /// (the folder alone is 4.0G of removable, the note still comes, but `clear` reads 4096 only by
    /// luck — so the note's line is asserted); `room` summing every removable item (clear reads
    /// 5120); `enclosing` matching no folder (likewise); `room`'s live sum counting both (live reads
    /// 5120). Watched: with the `enclosing` filter dropped from `clearable_bytes`, clear read 5120.
    #[test]
    fn a_build_folders_old_copies_are_listed_and_counted_once() {
        let items = vec![
            item("web-main/tree/target", "build output", 4096),
            old_copies(1024),
        ];
        let s = next(None, &under_share(0, items.clone()));
        let text = tidy_of(&s).map(|n| n.text.clone()).unwrap_or_default();
        assert!(
            text.contains(
                "\n- web-main/tree/target/debug: old build copies, 1.0G; a newer build of the same \
                 crates is beside them\n"
            ),
            "{text}"
        );
        let room = super::room(Some(&listing(items))).unwrap();
        assert_eq!(room.clear, 4096, "old copies counted beside their folder");

        let live = |i: CleanItem| CleanItem { live: true, ..i };
        let room = super::room(Some(&listing(vec![
            live(item("web-main/tree/target", "build output", 4096)),
            live(old_copies(1024)),
        ])))
        .unwrap();
        assert_eq!(
            room.live, 4096,
            "old copies in use counted beside their folder"
        );
    }

    /// **The shipped hook says a tidy note once in the whole box, not once per session**, and
    /// holds nothing for it.
    ///
    /// What would make it fail: `disk-tidy` missing from the kinds `skein-resources` says once per
    /// box (a second session is told the same note); the box's record not written (likewise).
    /// Watched: with that list of kinds emptied, session s2 was told the note again and this failed.
    #[test]
    fn the_tidy_note_is_said_once_per_box() {
        let h = hooked();
        let s = write_box(
            &h.state,
            &Reading {
                at: Utc::now(),
                ..under_share(0, tidy_items(600))
            },
        )
        .unwrap();
        let text = tidy_of(&s).unwrap().text.clone();
        assert_eq!(h.tool("s1"), None, "a note held a command");
        assert_eq!(h.context("session-start", "s1"), Some(text));
        assert_eq!(h.context("prompt", "s1"), None);
        assert_eq!(h.context("session-start", "s2"), None, "told again in s2");
        assert_eq!(h.context("prompt", "s3"), None, "told again in s3");
    }

    // --------------------------------------------------------------------------------------------
    // What a removal and a finished build change (2026-11-13)
    // --------------------------------------------------------------------------------------------

    fn freed_of(s: &Signals) -> Option<&Note> {
        s.notes.iter().find(|n| n.kind == "disk-freed")
    }

    /// **While a disk ask stands, a build ending frees its folder and that is told as a new fact,
    /// once**: a new `disk-freed` crossing naming what came free and the call that removes it,
    /// while the ask keeps its crossing and its hold (owner, SKEIN-1475). Less than 500 MB is not
    /// told; a folder already told of is not told again when its build starts and ends again; and
    /// with the ask gone, so is the note.
    ///
    /// What would make it fail: no note (the incident: 0.3G said while the lanes built, nothing
    /// when they finished); [`FREED_MIN_BYTES`] at 0 (the 300M folder told); the told paths not
    /// kept (a second crossing for the same folder); the ask's crossing minted anew when the build
    /// ends. Watched: with `freed_note`'s push dropped from `next`, this failed at the first
    /// `expect`; with `FREED_MIN_BYTES` 0 it failed on the 300M folder; with `told` reset to empty
    /// each tick it failed on the rebuilt folder.
    #[test]
    fn a_build_ending_while_asked_is_told_once_as_a_new_fact() {
        let small = |live| CleanItem {
            live,
            ..item("web-main/tree/.worktrees/s/target", "build output", 300)
        };
        let target = |live| CleanItem {
            live,
            ..item("web-main/tree/target", "build output", 3072)
        };
        let files = run(&[
            over_with(0, 2048, vec![target(true), small(true)]),
            over_with(1, 2048, vec![target(true), small(false)]),
            over_with(2, 2048, vec![target(false), small(false)]),
            over_with(3, 2048, vec![target(true), small(false)]),
            over_with(4, 2048, vec![target(false), small(false)]),
        ]);
        assert_eq!(freed_of(&files[0]), None);
        assert_eq!(freed_of(&files[1]), None, "300M coming free was told");
        let note = freed_of(&files[2])
            .expect("a 3G build ending was not told")
            .clone();
        assert_eq!(
            note.text,
            "skein: these are no longer in use, so 3.0G more of this box's disk can be cleared \
             now:\n\
             - web-main/tree/target: build output, 3.0G\n\
             Which of these are stale is yours to judge: call `skein_clean` with `paths` set to \
             the ones you choose, named as listed."
        );
        for later in &files[3..] {
            let carried = freed_of(later).expect("the note was dropped while the ask stands");
            assert_eq!(
                (carried.crossing_id.as_str(), carried.text.as_str()),
                (note.crossing_id.as_str(), ""),
                "the same folder was told of again"
            );
        }
        let ids: Vec<String> = files.iter().map(|f| disk_ask(f).crossing_id).collect();
        assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
        assert!(files.iter().all(|f| !disk_ask(f).hold.is_empty()));

        let under = next(Some(&files[4]), &under_share(5, vec![target(false)]));
        assert_eq!(freed_of(&under), None, "the note outlived the ask");
    }

    /// **The shipped hook tells a build's end at the next prompt**, after the ask itself was told
    /// at a prompt and is not told again, and then not again.
    ///
    /// What would make it fail: the note given the disk ask's hourly limit in `skein-resources`, or
    /// not said at all because its kind is filtered. Watched: with the prompt hook's notes said
    /// only outside the hour since the last disk reminder, nothing was said and this failed.
    #[test]
    fn the_hook_tells_a_finished_build_at_the_next_prompt() {
        let h = hooked();
        let now = Utc::now();
        let write = |secs: i64, live: bool| {
            write_box(
                &h.state,
                &Reading {
                    at: now + chrono::Duration::seconds(secs),
                    ..over_with(
                        0,
                        2048,
                        vec![CleanItem {
                            live,
                            ..running_target(3072)
                        }],
                    )
                },
            )
            .unwrap()
        };
        let building = write(0, true);
        assert_eq!(
            h.context("prompt", "s1").as_deref(),
            disk_ask(&building).enter.as_deref(),
            "the ask, told once at the prompt"
        );
        let ended = write(60, false);
        let text = freed_of(&ended).expect("no note").text.clone();
        assert_eq!(h.context("prompt", "s1"), Some(text));
        assert_eq!(h.context("prompt", "s1"), None, "told twice");
    }

    /// A box directory with two build folders of a merged lane each, and a file skein wrote at
    /// `secs` from now, over its 10G share by `excess` MiB, listing those of `names` given.
    struct Removed {
        h: Hooked,
        _dir: crate::testutil::TempDir,
        root: PathBuf,
    }

    impl Removed {
        fn new() -> Removed {
            let dir = crate::testutil::tempdir();
            let base: &Path = dir.as_ref();
            let root = base.join("web-main");
            for n in ["a", "b"] {
                let t = root.join(format!("tree/.worktrees/{n}/target"));
                std::fs::create_dir_all(&t).unwrap();
                std::fs::write(t.join("x"), "built").unwrap();
            }
            Removed {
                h: hooked(),
                _dir: dir,
                root,
            }
        }

        /// How the words name `target(n)`.
        fn shown(n: &str) -> String {
            format!("tree/.worktrees/{n}/target")
        }

        fn target(&self, n: &str) -> String {
            self.root
                .join(format!("tree/.worktrees/{n}/target"))
                .display()
                .to_string()
        }

        fn write(&self, secs: i64, excess: u64, names: &[&str]) -> Signals {
            let at = Utc::now() + chrono::Duration::seconds(secs);
            let items: Vec<CleanItem> = names
                .iter()
                .map(|n| CleanItem {
                    path: self.target(n),
                    shown: Removed::shown(n),
                    kind: "build output".into(),
                    bytes: 7 * GIB,
                    ..Default::default()
                })
                .collect();
            write_box(
                &self.h.state,
                &Reading {
                    at,
                    clean: Some(CleanList {
                        at: stamp(at),
                        box_root: self.root.display().to_string(),
                        items,
                        repo_cache: None,
                        repo_tools: None,
                        terminals: Vec::new(),
                    }),
                    ..over_allowance(0, excess)
                },
            )
            .unwrap()
        }
    }

    /// **No command is held, and no disk reminder given, on a file that predates a removal**: the
    /// agent removed a folder the file names, so its figure and its words are out of date. The
    /// next file, which no longer lists the folder, holds if the box is still over, and never
    /// names what is gone.
    ///
    /// What would make it fail: the hook holding on the file as it stands (the incident: held for
    /// 5.4G naming two folders removed a minute before). Watched: with the hook's check for a removed item
    /// made to answer no, session s1 was held naming the removed folder and this failed.
    #[test]
    fn nothing_is_held_on_a_file_that_predates_a_removal() {
        let b = Removed::new();
        b.write(0, 13 * 1024, &["a", "b"]);
        let before = b.h.tool("s0").expect("the file holds while both are there");
        assert!(before.contains(&Removed::shown("a")), "{before}");

        std::fs::remove_dir_all(b.target("a")).unwrap();
        assert_eq!(
            b.h.tool("s1"),
            None,
            "held on a file that names a removed folder"
        );
        assert_eq!(b.h.context("prompt", "s1"), None, "reminded from it");

        b.write(60, 6 * 1024, &["b"]);
        let after = b.h.tool("s1").expect("the next file, still over, holds");
        assert!(
            !after.contains(&Removed::shown("a")),
            "named what is gone: {after}"
        );
        assert!(after.contains(&Removed::shown("b")), "{after}");
    }

    /// **A fleet slow to list is listed less often** (SKEIN-2029): with its boxes taking four
    /// minutes between them, a list six minutes old is carried and one thirteen minutes old is not.
    ///
    /// What would make it fail: a fixed period, or one from the box's own time alone.
    #[test]
    fn a_fleet_slow_to_list_is_listed_less_often() {
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let _pins = repo_fleet(dir.as_ref());
        let list = |prev: Option<&CleanList>, minute: i64| {
            clean_list(
                &crate::util::Name::new("web-main").unwrap(),
                prev,
                &std::collections::HashMap::new(),
                at(minute),
                &mut BTreeMap::new(),
                &mut BTreeMap::new(),
                &mut Some(crate::fleet::BoxProcesses::default()),
            )
            .unwrap()
        };
        let first = list(None, 0);
        assert_ne!(list(Some(&first), 6).at, first.at, "a quick fleet's period");
        for n in 0..15 {
            LISTING_TOOK.lock().unwrap().insert(
                (crate::fleet::fleet_root(), format!("web-{n}")),
                Duration::from_secs(16),
            );
        }
        assert_eq!(list(Some(&first), 6).at, first.at);
        assert_ne!(list(Some(&first), 13).at, first.at);
    }

    /// **A carried list drops what the box has removed, on the next tick, and that tick measures
    /// the disk afresh when the box was told about its disk**, rather than waiting until the fleet
    /// is walked again.
    ///
    /// What would make it fail: the carried list kept whole (it names the removed cache);
    /// `measure_afresh` not looking at the items (the box is asked for what is gone), or not
    /// looking at what the box was told (every build walks its box).
    #[test]
    fn a_removed_item_leaves_the_list_and_the_disk_is_measured_afresh() {
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let _pins = repo_fleet(dir.as_ref());
        let list = |prev: Option<&CleanList>, minute: i64| {
            clean_list(
                &crate::util::Name::new("web-main").unwrap(),
                prev,
                &std::collections::HashMap::new(),
                at(minute),
                &mut BTreeMap::new(),
                &mut BTreeMap::new(),
                &mut Some(crate::fleet::BoxProcesses::default()),
            )
            .unwrap()
        };
        let first = list(None, 0);
        let untold = Signals {
            clean: Some(first.clone()),
            ..Default::default()
        };
        let asked = Signals {
            asks: vec![Ask {
                kind: "disk".into(),
                ..Default::default()
            }],
            ..untold.clone()
        };
        let near = Signals {
            notes: vec![Note {
                kind: "disk-near".into(),
                ..Default::default()
            }],
            ..untold.clone()
        };
        assert_eq!(first.items.len(), 1, "{:?}", first.items);
        assert!(!measure_afresh(Some(&asked)), "nothing is gone yet");

        let base: &Path = dir.as_ref();
        std::fs::remove_dir_all(base.join("fleet/web-main/home/.cache/pip")).unwrap();
        assert!(!measure_afresh(None), "a box with no file has nothing gone");
        for told in [&asked, &near] {
            assert!(measure_afresh(Some(told)), "a removal kept the old figure");
        }
        assert!(
            !measure_afresh(Some(&untold)),
            "a box told nothing about its disk is walked for a removal"
        );
        let second = list(Some(&first), 1);
        assert!(second.items.is_empty(), "{:?}", second.items);
    }

    /// **A box is told about its build's old copies, with the parts its clean removes, and once
    /// some are gone the list says what is left, at its size** (SKEIN-1609). The item's `path`, the
    /// profile directory, stays after such a clean, so only its parts can show it ran. The build
    /// folder around it is smaller by the same amount.
    ///
    /// What would make it fail: the signal listing `box_cleanables` (no such item), `parts` not
    /// carried into the file, or a carried list left as it was after a part went (the removed file
    /// still named, or either figure still counting it).
    #[test]
    fn a_box_is_told_its_builds_old_copies_and_a_partial_clean_leaves_the_rest() {
        let _lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let _pins = repo_fleet(dir.as_ref());
        let base: &Path = dir.as_ref();
        let target = base.join("fleet/web-main/vartmp/lane/target");
        let deps = target.join("debug/deps");
        std::fs::create_dir_all(&deps).unwrap();
        std::fs::write(target.join(".rustc_info.json"), "{}").unwrap();
        let old = ["aa", "bb"].map(|h| deps.join(format!("libapp-00000000000000{h}.rlib")));
        for f in old
            .iter()
            .chain([&deps.join("libapp-00000000000000cc.rlib")])
        {
            std::fs::write(f, vec![7u8; 16 * 1024]).unwrap();
        }
        std::fs::create_dir_all(target.join("debug/incremental/app-1x")).unwrap();
        for f in &old {
            std::fs::File::open(f)
                .unwrap()
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(5 * 3600))
                .unwrap();
        }
        let list = |prev: Option<&CleanList>, minute: i64| {
            clean_list(
                &crate::util::Name::new("web-main").unwrap(),
                prev,
                &std::collections::HashMap::new(),
                at(minute),
                &mut BTreeMap::new(),
                &mut BTreeMap::new(),
                &mut Some(crate::fleet::BoxProcesses::default()),
            )
            .unwrap()
        };
        let of = |l: &CleanList, kind: &str| l.items.iter().find(|i| i.kind == kind).cloned();
        let copies = crate::fleet::OLD_BUILD_COPIES_KIND;
        let first = list(None, 0);
        let part =
            of(&first, copies).unwrap_or_else(|| panic!("no old build copies: {:?}", first.items));
        let mut parts = part.parts.clone();
        parts.sort();
        assert_eq!(parts, old.clone().map(|p| p.display().to_string()));
        let json = serde_json::to_value(&first).unwrap();
        assert!(json.to_string().contains("\"parts\""), "{json}");
        let folder = of(&first, "build output").expect("the build folder");

        std::fs::remove_file(&old[0]).unwrap();
        let second = list(Some(&first), 1);
        assert_eq!(second.at, first.at, "a partial clean listed the box again");
        let left = of(&second, copies).expect("one old copy is left");
        assert_eq!(left.parts, vec![old[1].display().to_string()]);
        assert_eq!(left.bytes, part.bytes / 2);
        let around = of(&second, "build output").expect("the build folder");
        assert_eq!(around.bytes, folder.bytes - part.bytes / 2);

        std::fs::remove_file(&old[1]).unwrap();
        let third = list(Some(&second), 2);
        assert_eq!(of(&third, copies), None, "{:?}", third.items);
        let around = of(&third, "build output").expect("the build folder");
        assert_eq!(around.bytes, folder.bytes - part.bytes);
    }
}

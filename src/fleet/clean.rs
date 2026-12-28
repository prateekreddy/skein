//! What in one box can be made again — build output, download caches, session scratchpads — and
//! how big it is (SKEIN-1341): the list a box's agent is told it may clean, and
//! removes from inside the box with `skein_clean`. skein itself removes none of it: the cockpit's
//! clean went with the old page (owner Q6, SKEIN-1735), and a box over its share is told and
//! decides. So the rules here are about what may never be on that list:
//!
//!   * **Nothing a symlink leads to.** The walks read `symlink_metadata` and never descend through
//!     a link, so `~/shared` (a link into the repo's store) and anything else a box linked in is
//!     neither measured nor offered. Every candidate is also checked to be on the box directory's
//!     own device and under it.
//!   * **No work in a checkout.** A build directory inside a git checkout is offered only when git
//!     says the path is ignored, which is false for a tracked path and for untracked work.
//!   * **No conversation.** Scratchpads are offered, transcripts never; and the scratchpad of the
//!     conversation a restart would continue is kept.

use super::*;
use std::path::Path;

/// One thing in a box that can be removed and made again, with its size.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Cleanable {
    /// Absolute, as the fleet sees it.
    pub path: String,
    /// The same path for a person: `~/…` under the box's home, `<box>/…` elsewhere in it.
    pub shown: String,
    /// `build output`, `download cache`, `scratchpad`, or [`CI_OUTPUT_KIND`] for the repo's CI
    /// build output, which counts against no box.
    pub kind: &'static str,
    /// What removing it frees: allocated bytes, by the walk every other disk figure in skein comes
    /// from, less every file that is also linked from outside it (`freed_bytes`).
    pub bytes: u64,
    /// For [`OLD_BUILD_COPIES_KIND`] only: the files and directories under `path` that a clean of
    /// it removes, absolute, and nothing else under `path` (SKEIN-1609). Empty for every other
    /// kind, whose clean removes `path` whole.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
    /// For a directory its repo declared as CI build output (SKEIN-1885): the part of `bytes` the
    /// repo's cap covers, [`CiDir::covered`], which is not charged to the box. All of it while the
    /// repo is under its cap; over it, the box's share of the cap, and `bytes` less this is what
    /// the box is charged. Zero for everything else. It changes no ask: an ask counts `bytes`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub repo_covers: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The kind of an item that is part of a cargo build directory, not all of it (SKEIN-1609): the
/// old copies of the workspace's own crates that cargo leaves in `deps/` and `incremental/` and
/// never deletes, and every incremental session but the newest. The item's `path` is the profile
/// directory (`<target>/debug`); its `parts` are what a clean removes. The newest build is kept,
/// so the next one stays fast, which is why this may be the right thing to clear while a job is
/// queued in the checkout.
pub const OLD_BUILD_COPIES_KIND: &str = "old build copies";

/// How far behind the newest copy of a workspace crate an older one must be to count as old: one
/// build writes all of its variants (lib, bins, unit tests) within this of each other. The
/// coordinator's own prune (`clean.sh`, owner 2026-12-10) uses the same window.
const OLD_COPY_WINDOW: std::time::Duration = std::time::Duration::from_secs(3 * 3600);

/// Download caches under a box's home, and what each one is. A fixed list on purpose: a box's
/// `~/.cache` also holds whatever its agent chose to put there — logs, patches, backups of files it
/// was editing — measured on a live fleet, so "everything under `~/.cache`" is not regenerable.
/// A backup leaves these out as a box's tool caches (`volume::plan`); a clean offers them less [`NEVER_OFFERED`].
pub(crate) const DOWNLOAD_CACHES: &[&str] = &[
    ".cache/ms-playwright",
    ".cache/pip",
    ".cache/uv",
    ".cache/pnpm",
    ".npm/_cacache",
    ".cargo/registry",
    ".cargo/git",
];

/// Download caches a clean never offers, even when the box filled them itself (SKEIN-1609):
/// `~/.cache/ms-playwright` is the browsers a test run drives, and nothing a build or a test does
/// fetches them again, so removing them broke the box's e2e run until someone ran
/// `playwright install` by hand. The toolchain is not a cache.
const NEVER_OFFERED: &[&str] = &[".cache/ms-playwright"];

/// How deep the build-output walk goes below each of a box's top directories. A checkout's
/// `target` is two levels down (`tree/target`), a worktree's under the box's `/var/tmp` three.
const BUILD_DEPTH: usize = 5;

/// `~/opt`, the conventional place for a tool installed by hand, such as `~/opt/node-22.11.0`; the
/// box guide once named it as the place to put one, and now names the repo's tools area instead.
/// Nothing under it is offered: a hand-installed Node's `lib/node_modules` is the tool, not a
/// build's output, and removing it broke the box's local CI with exit 127.
const INSTALLED_TOOLS: &str = "opt";

/// A framework's build cache, found by its directory's own name (SKEIN-1507): Next's `.next`,
/// Turborepo's `.turbo`, Parcel's `.parcel-cache`, a bundler's `dist`, and a `target` that carries
/// no cargo marker (Maven's, sbt's). A Next.js worktree held 856M of `.next` beside its
/// `node_modules`, and the box found it only with `du`.
///
/// **By name is weaker evidence than a marker**, since `dist` and `target` are also names a person
/// gives a directory of their own. So one of these is offered only inside a git checkout whose git
/// says the path is ignored: the checkout's own `.gitignore` is what says it is output. Outside
/// every checkout, and tracked or untracked inside one, it is not offered.
const BUILD_CACHE_NAMES: &[&str] = &[".next", ".turbo", ".parcel-cache", "dist", "target"];

/// Where a test pins the browsers it drives inside what is otherwise build output (SKEIN-1507),
/// relative to the item: `PLAYWRIGHT_BROWSERS_PATH=0` puts Playwright's in
/// `node_modules/playwright-core/.local-browsers`, a CI cache setup points it at
/// `node_modules/.cache/ms-playwright`, and Puppeteer's are in `puppeteer/.local-chromium` or
/// `.cache/puppeteer`. An install of the packages does not fetch them again, so an item holding
/// one is a runtime, as `~/.cache/ms-playwright` is ([`NEVER_OFFERED`]), and is never offered.
const PINNED_BROWSERS: &[&str] = &[
    "playwright-core/.local-browsers",
    ".cache/ms-playwright",
    "puppeteer/.local-chromium",
    ".cache/puppeteer",
];

/// Whether `item` holds browsers a test pinned there ([`PINNED_BROWSERS`]).
fn holds_pinned_browsers(item: &Path) -> bool {
    PINNED_BROWSERS
        .iter()
        .any(|rel| std::fs::symlink_metadata(item.join(rel)).is_ok())
}

/// The variables that put a test's browsers wherever they name (SKEIN-1861), which
/// [`PINNED_BROWSERS`]' fixed places cannot know: Playwright's, Puppeteer's and Cypress's. A value
/// that is not an absolute path names no directory here: `PLAYWRIGHT_BROWSERS_PATH=0` is Playwright's
/// own place inside the package, which [`PINNED_BROWSERS`] already has.
const BROWSER_DIR_VARS: &[&str] = &[
    "PLAYWRIGHT_BROWSERS_PATH",
    "PUPPETEER_CACHE_DIR",
    "CYPRESS_CACHE_FOLDER",
];

/// Everything in box `name` that can be removed and made again, biggest first.
///
/// Reading only; a running box is measured like any other. `procs` is the machine's process
/// table: an item holding a directory one of the box's processes names in a [`BROWSER_DIR_VARS`]
/// variable is never offered ([`BoxProcesses::browser_dirs`]).
pub fn box_cleanables(name: &str, procs: &BoxProcesses) -> Result<Vec<Cleanable>, String> {
    if !crate::util::valid_name(name) {
        return Err(crate::util::box_name_refusal(name));
    }
    let box_dir = std::path::Path::new(&fleet_root()).join(name);
    let Ok(meta) = std::fs::symlink_metadata(&box_dir) else {
        return Err(format!("{name} has no directory in this fleet"));
    };
    if !meta.is_dir() {
        return Err(format!("{name} has no directory in this fleet"));
    }
    use std::os::unix::fs::MetadataExt;
    let dev = meta.dev();
    let home = box_dir.join("home");
    let mut found: Vec<(std::path::PathBuf, &'static str)> = Vec::new();

    for rel in DOWNLOAD_CACHES
        .iter()
        .filter(|r| !NEVER_OFFERED.contains(r))
    {
        let path = home.join(rel);
        if real_all_the_way(&box_dir, &path, dev) && !holds_skeins_links(&path) {
            found.push((path, "download cache"));
        }
    }
    // The repo's CI build output, while its cap covers it (SKEIN-1476): listed so the agent sees
    // it, under its own kind, and kept out of the build walk below so it is not listed twice. Over
    // the cap it is not here, and the walk finds it as the box's build output, as before.
    let (ci_dirs, ci_exempt) = box_ci_dirs(name);
    for d in ci_dirs.iter().filter(|_| ci_exempt) {
        let path = std::path::PathBuf::from(&d.path);
        if !inside_a_checkout_and_kept(&box_dir, &path) {
            found.push((path, CI_OUTPUT_KIND));
        }
    }
    found.extend(
        session_scratchpads(&box_dir, &home, dev)
            .into_iter()
            .map(|p| (p, "scratchpad")),
    );
    let mut skip: Vec<std::path::PathBuf> = found.iter().map(|(p, _)| p.clone()).collect();
    skip.push(home.join(INSTALLED_TOOLS));
    skip.extend(NEVER_OFFERED.iter().map(|rel| home.join(rel)));
    let mut builds = Vec::new();
    // The box's own state is looked in by itself: it is the one part of what a mount covers in the
    // home that the box sees as it is here.
    let state = home.join(super::binds::OWN_STATE);
    if real_all_the_way(&box_dir, &state, dev) {
        let below = super::binds::OWN_STATE.split('/').count();
        build_dirs(&state, dev, BUILD_DEPTH - below, &skip, &mut builds);
    }
    // What the box cannot see it cannot remove.
    skip.extend(super::binds::covered_in_home().map(|rel| home.join(rel)));
    for top in ["home", "tree", "vartmp"] {
        build_dirs(&box_dir.join(top), dev, BUILD_DEPTH, &skip, &mut builds);
    }
    for (build, by_name) in builds {
        if holds_pinned_browsers(&build) {
            continue;
        }
        let offered = match by_name {
            // Only where the checkout's git says it is output.
            true => ignored_in_a_checkout(&box_dir, &build) == Some(true),
            false => !inside_a_checkout_and_kept(&box_dir, &build),
        };
        if offered {
            found.push((build, "build output"));
        }
    }

    // Browsers the box put elsewhere by a variable (SKEIN-1861): an item that is, or holds, one of
    // those directories is a runtime, as one holding [`PINNED_BROWSERS`] is.
    let browsers = procs.browser_dirs(name);
    if !browsers.is_empty() {
        found.retain(|(path, _)| {
            std::fs::symlink_metadata(path)
                .map_or(true, |m| !browsers.contains(&(m.dev(), m.ino())))
        });
    }

    let mut out: Vec<Cleanable> = found
        .into_iter()
        .map(|(path, kind)| Cleanable {
            shown: shown(&box_dir, &path),
            bytes: freed_bytes(&path, Some(dev)),
            repo_covers: ci_dirs
                .iter()
                .find(|d| Path::new(&d.path) == path)
                .map_or(0, |d| d.covered),
            path: path.display().to_string(),
            kind,
            parts: Vec::new(),
        })
        .filter(|c| c.bytes > 0 && real_all_the_way(&box_dir, Path::new(&c.path), dev))
        .collect();
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
    Ok(out)
}

/// The file cargo holds an exclusive `flock` on for the whole of a build, one per profile
/// directory: `<target>/debug/.cargo-lock`, `<target>/release/.cargo-lock`.
pub const CARGO_BUILD_LOCK: &str = ".cargo-lock";

/// Which of `build_dirs` a build is running in now (SKEIN-1391): cargo holds the lock on one of
/// its profile directories' [`CARGO_BUILD_LOCK`] files, as `/proc/locks` lists it.
///
/// **The lock, not the process.** A target directory's mtime, a process's working directory and
/// its open files all miss the gaps between two rustc runs; cargo's lock is held from the start of
/// the build to its end. And it is **only read, never taken**: a probe `flock` of the file would
/// make the box's own cargo print "Blocking waiting for file lock" for as long as skein held it.
///
/// `/proc/locks` names a file by its device and inode. Both are matched, since an inode number is
/// only unique on one filesystem. A directory skein cannot read, or a `/proc/locks` it cannot read,
/// is a build that is not running: the ask then stays the size it would have been without this.
///
/// **`/proc/locks` lists a lock under the pid that took it**, and leaves it out once that pid is
/// gone or is not visible in the reader's pid namespace. So a lock taken by one process and held
/// through a descriptor it handed to a child — `flock(1)` running a command — is held and not
/// listed (measured: its `fdinfo` showed it under pid 0). Cargo takes and holds its lock in its own
/// process for the whole build, so a running cargo is listed; skein reads from outside every box's
/// namespace, and a box's own tools from inside it, and both see the box's cargo.
///
/// **The process, as well as the lock** (SKEIN-1461). The lock is the rule for a cargo build, and
/// it stays the rule: process state alone misses the gaps between rustc runs. But it sees nothing
/// else. On synapse-master a CI run executed test binaries from its target directory with no cargo
/// running, node had `node_modules` open and Chromium ran out of `~/.cache/ms-playwright`, and all
/// three read as not live, so the box was asked day after day to clear 6.9G it could not. So an
/// item is also live while one of its own box's processes runs from it, works in it or holds a
/// file in it open ([`BoxProcesses::in_use`]), for every kind on the list; the two are joined in
/// `resource_signal::clean_list`.
pub fn live_builds(build_dirs: &[&str]) -> std::collections::BTreeSet<String> {
    let locks = std::fs::read_to_string("/proc/locks").unwrap_or_default();
    live_builds_in(&locks, build_dirs)
}

/// [`live_builds`] against the text of a `/proc/locks`.
pub(crate) fn live_builds_in(
    locks: &str,
    build_dirs: &[&str],
) -> std::collections::BTreeSet<String> {
    use std::os::unix::fs::MetadataExt;
    let held = held_locks(locks);
    let mut out = std::collections::BTreeSet::new();
    if held.is_empty() {
        return out;
    }
    for dir in build_dirs {
        let Ok(profiles) = std::fs::read_dir(dir) else {
            continue;
        };
        let running = profiles.flatten().any(|p| {
            std::fs::symlink_metadata(p.path().join(CARGO_BUILD_LOCK))
                .is_ok_and(|m| m.is_file() && held.contains(&(dev_pair(m.dev()), m.ino())))
        });
        if running {
            out.insert(dir.to_string());
        }
    }
    out
}

/// Every file `/proc/locks` lists, as ((major, minor), inode). The kernel writes each lock as
/// `1: FLOCK  ADVISORY  WRITE 1234 fd:01:5678 0 EOF`, the device's major and minor in hex and the
/// inode in decimal; a waiter's line is marked `->` and names the same file as the lock it waits on.
fn held_locks(text: &str) -> std::collections::BTreeSet<((u64, u64), u64)> {
    text.lines()
        .flat_map(|l| l.split_whitespace())
        .filter_map(|word| {
            let mut parts = word.split(':');
            let (major, minor, ino) = (parts.next()?, parts.next()?, parts.next()?);
            if parts.next().is_some() {
                return None;
            }
            Some((
                (
                    u64::from_str_radix(major, 16).ok()?,
                    u64::from_str_radix(minor, 16).ok()?,
                ),
                ino.parse::<u64>().ok()?,
            ))
        })
        .collect()
}

/// A device number, as `stat` gives it, as the kernel's (major, minor), decoded the way glibc's
/// `major` and `minor` do.
fn dev_pair(dev: u64) -> (u64, u64) {
    (
        ((dev >> 8) & 0xfff) | ((dev >> 32) & 0xffff_f000),
        (dev & 0xff) | ((dev >> 12) & 0xffff_ff00),
    )
}

/// Which box every process on the machine is in, read from `/proc` once a tick and shared by
/// every box's list (SKEIN-1461). A box's processes' paths ([`process_paths`]) are read only when
/// that box asks ([`BoxProcesses::in_use`]), which it does once a tick, so nothing is read for a
/// box with nothing listed or for a process in no box.
///
/// **Whose a process is, is its cgroup.** The launcher puts a box's session in `box_cgroup(<box>)`
/// before it starts anything, and a process cannot leave its cgroup by forking, so
/// `/proc/<pid>/cgroup` names the box of everything the box runs: its own processes under
/// `/skein/<box>/box`, a granted job's under `/skein/<box>/job-<id>`, and a container the shim put
/// in `box_container_cgroup(<box>)`. A process in no box's cgroup — skein, the sandbox's own, a
/// container dockerd put in `CONTAINER_CGROUP/<container id>`, which names no box — makes nothing
/// live. Boxes share the sandbox's pid namespace, so skein sees every box's pids.
///
/// **A process that ended between the listing and the read holds nothing; one this reader may not
/// look into is not known to hold nothing** (SKEIN-1899): [`Held::unreadable`] names it, and an
/// item no process is found using is not cleared while it does. Only a box's own processes and its
/// jobs' are held to that: skein runs as the boxes' uid, so a box's container, which runs as
/// another user, is never readable, and is passed over as one that holds nothing.
#[derive(Debug, Clone, Default)]
pub struct BoxProcesses {
    proc_root: std::path::PathBuf,
    /// Each box's pids.
    by_box: std::collections::HashMap<String, Vec<String>>,
    /// The pids among them in one of the box's containers' cgroups, not the box's own.
    contained: std::collections::HashSet<String>,
    /// The skein-jobs waiting or running, from the queue: what [`Self::holders`] holds an item
    /// for when it contains the job's working directory (SKEIN-1609).
    jobs: Vec<crate::jobs::Job>,
    /// The queue is there and cannot be read, so `jobs` being empty does not say none waits.
    jobs_unread: bool,
}

/// [`BoxProcesses`] read from this machine's `/proc`, with the job queue.
pub fn box_processes() -> BoxProcesses {
    box_processes_under(Path::new("/proc")).with_queue(&crate::jobs::queue_path())
}

/// [`BoxProcesses`] over the process table at `proc_root`.
pub(crate) fn box_processes_under(proc_root: &Path) -> BoxProcesses {
    let mut by_box: std::collections::HashMap<String, Vec<String>> = Default::default();
    let mut contained = std::collections::HashSet::new();
    for entry in std::fs::read_dir(proc_root).into_iter().flatten().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
            .map(str::to_string)
        else {
            continue;
        };
        let cgroup =
            std::fs::read_to_string(proc_root.join(&pid).join("cgroup")).unwrap_or_default();
        let Some(name) = box_of_cgroup(&cgroup) else {
            continue;
        };
        if !in_own_box_cgroup(&cgroup) {
            contained.insert(pid.clone());
        }
        by_box.entry(name).or_default().push(pid);
    }
    BoxProcesses {
        proc_root: proc_root.to_path_buf(),
        by_box,
        contained,
        jobs: Vec::new(),
        jobs_unread: false,
    }
}

/// Whether a `/proc/<pid>/cgroup` puts its process in a box's own cgroup, `<box>` or one under it
/// (its leaf, a granted job's), rather than in a container's or in no box's.
pub(crate) fn in_own_box_cgroup(text: &str) -> bool {
    let path = text
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .unwrap_or_default()
        .trim();
    let containers = format!("{}/", super::CONTAINER_CGROUP);
    box_of_cgroup(text).is_some()
        && !path.starts_with(containers.as_str())
        && super::box_of_container_slice(path).is_none()
}

/// What a scan of a box's processes found, and the first of them it may not read (SKEIN-1899).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Held {
    /// What was found, each with the first process found for it, as `cargo (pid 1234)`.
    pub by: std::collections::BTreeMap<String, String>,
    /// The first of the box's own processes this reader may not look into, as `sshd (pid 77)`, or
    /// empty. It may hold or run anything, so nothing missing from `by` is known to be free while
    /// this is set.
    pub unreadable: String,
    /// The box runs something and the job queue cannot be read (SKEIN-2049), so one of its
    /// skein-jobs may be waiting to run in an item missing from `by`.
    pub jobs_unread: bool,
}

/// One of skein's own terminals on a box: the `tmux` client a cockpit terminal is, which skein
/// started in the box from outside it, and which skein has read ([`BoxProcesses::terminals`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Terminal {
    pub pid: u32,
    /// When it started, in clock ticks since boot (`/proc/<pid>/stat`'s 22nd field), so that a
    /// later process with the same pid is not taken for it.
    pub started: u64,
    /// Its `comm` when skein read it. A client that has since run another program in its place, as
    /// `tmux detach-client -E` has it do, has another.
    pub comm: String,
}

/// The `tmux` every box runs, the sandbox's own: a box's root is the sandbox's, read-only, so it is
/// the same file in both.
const TMUX: &str = "/usr/bin/tmux";

/// The box a `/proc/<pid>/cgroup` puts its process in, by its cgroup v2 line (`0::<path>`), or
/// `None` for a process in no box's cgroup. The paths are [`box_cgroup`]'s and
/// [`box_container_cgroup`]'s, below the cgroup file system's mount — [`box_cgroup_rel`] and
/// [`super::CONTAINER_CGROUP`], which name no mount, so this parse never asks
/// `util::cgroup_root` (SKEIN-1840) for a tree it does not open.
fn box_of_cgroup(text: &str) -> Option<String> {
    let path = text.lines().find_map(|l| l.strip_prefix("0::"))?.trim();
    let first = |rest: &str| -> Option<String> {
        let name = rest.split('/').next()?;
        crate::util::valid_name(name).then(|| name.to_string())
    };
    let containers = format!("{}/", super::CONTAINER_CGROUP);
    if let Some(rest) = path.strip_prefix(containers.as_str()) {
        return first(rest);
    }
    // A rootless daemon's container, in its box's slice under agent's user manager (SKEIN-2016).
    if let Some(name) = super::box_of_container_slice(path) {
        return Some(name);
    }
    let boxes = box_cgroup_rel("");
    let rest = path.strip_prefix(boxes.as_str())?;
    // `containers` is a child of `skein` only when the boxes are in `skein`.
    let parent = containers
        .strip_prefix(&boxes)
        .map(|p| p.trim_end_matches('/'));
    first(rest).filter(|name| Some(name.as_str()) != parent)
}

/// Items by their last name, each with its (device, inode): what [`BoxProcesses::in_use`] looks
/// an ancestor up in.
type ByLastName<'a> = std::collections::HashMap<std::ffi::OsString, Vec<((u64, u64), &'a str)>>;

impl BoxProcesses {
    /// The same table, with `jobs` as the queue's jobs.
    pub(crate) fn with_jobs(mut self, jobs: Vec<crate::jobs::Job>) -> BoxProcesses {
        self.jobs = jobs;
        self.jobs_unread = false;
        self
    }

    /// The same table, with the jobs of the queue at `path`, or [`Held::jobs_unread`] while that
    /// cannot be read.
    pub(crate) fn with_queue(mut self, path: &Path) -> BoxProcesses {
        let queue = crate::jobs::read_queue(path);
        self.jobs_unread = queue.is_err();
        self.jobs = queue.unwrap_or_default().jobs;
        self
    }

    /// Which of `wanted` contain the working directory of one of box `name`'s skein-jobs that is
    /// waiting or running, with words for the job: removing it would pull the directory out from
    /// under a command the box has queued, which then fails where it stands (SKEIN-1609). The
    /// directory is spelled as the box spells it, so it is looked up through the root of the job's
    /// own wrapper, which must be one of the box's processes; a job whose wrapper has gone holds
    /// nothing, as the queue itself says.
    fn job_holders(
        &self,
        name: &str,
        wanted: &ByLastName,
    ) -> std::collections::BTreeMap<String, String> {
        use std::os::unix::fs::MetadataExt;
        let mut out = std::collections::BTreeMap::new();
        let pids = self.by_box.get(name).map(Vec::as_slice).unwrap_or_default();
        for job in &self.jobs {
            let active = job.state == "waiting" || job.state == "granted";
            if job.box_name != name || !active || !pids.contains(&job.pid.to_string()) {
                continue;
            }
            let root = self.proc_root.join(job.pid.to_string()).join("root");
            let words = match job.state.as_str() {
                "waiting" => "a skein-job waiting to run in it",
                _ => "a skein-job running in it",
            };
            let command: String = job
                .command
                .chars()
                .filter(|c| !c.is_control())
                .take(80)
                .collect();
            for dir in Path::new(&job.cwd).ancestors() {
                let Some(candidates) = dir.file_name().and_then(|n| wanted.get(n)) else {
                    continue;
                };
                let rel = dir.strip_prefix("/").unwrap_or(dir);
                let Ok(m) = std::fs::metadata(root.join(rel)) else {
                    continue;
                };
                if let Some((_, item)) = candidates.iter().find(|(k, _)| *k == (m.dev(), m.ino())) {
                    out.entry(item.to_string())
                        .or_insert_with(|| format!("{words} ({command})"));
                }
            }
        }
        out
    }

    /// Box `name`'s processes as the idle test reads them (`fleet::idle::others`): each one's
    /// parent, `comm` and arguments, and whether it is in a cgroup of its own under the box's (a
    /// granted job's, a container's) and not in the box's own, which is `<box>` or its leaf
    /// `<box>/box` (`jobs::cgroup::BOX_LEAF`). A process that ended since the listing is left
    /// out, as one that holds nothing.
    pub fn table(&self, name: &str) -> Vec<super::idle::Proc> {
        let own = box_cgroup_rel(name);
        let leaf = format!("{own}/{}", crate::jobs::cgroup::BOX_LEAF);
        let pids = self.by_box.get(name).map(Vec::as_slice).unwrap_or_default();
        pids.iter()
            .filter_map(|pid| {
                let at = self.proc_root.join(pid);
                // `pid (comm) state ppid …`, and a `comm` may hold spaces and brackets of its
                // own, so the parent is read after the last `)`.
                let stat = std::fs::read_to_string(at.join("stat")).ok()?;
                let ppid = stat
                    .rsplit_once(')')?
                    .1
                    .split_whitespace()
                    .nth(1)?
                    .parse()
                    .ok()?;
                let cgroup = std::fs::read_to_string(at.join("cgroup")).ok()?;
                let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?.trim();
                let args = std::fs::read(at.join("cmdline")).unwrap_or_default();
                Some(super::idle::Proc {
                    pid: pid.parse().ok()?,
                    ppid,
                    comm: std::fs::read_to_string(at.join("comm"))
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                    args: args
                        .split(|b| *b == 0)
                        .filter(|a| !a.is_empty())
                        .map(|a| String::from_utf8_lossy(a).into_owned())
                        .collect(),
                    apart: path != own && path != leaf,
                })
            })
            .collect()
    }

    /// The sessions box `name`'s processes run now, by the session id the agent's CLI puts in the
    /// environment of everything it starts (`CLAUDE_CODE_SESSION_ID`: its tools' shells, its MCP
    /// servers, its monitors), each with the first process found carrying it, as
    /// `python3 (pid 1234)`. A session's scratchpad directory is named for that id, so a scratchpad
    /// whose name is here belongs to a session that is running (SKEIN-1814). A process that ended
    /// says nothing; one of the box's own whose environment skein may not read is
    /// [`Held::unreadable`], since it may run any session (SKEIN-1899).
    pub fn sessions(&self, name: &str) -> Held {
        const KEY: &[u8] = b"CLAUDE_CODE_SESSION_ID=";
        let mut held = Held::default();
        let out = &mut held.by;
        for pid in self.by_box.get(name).map(Vec::as_slice).unwrap_or_default() {
            let at = self.proc_root.join(pid);
            let env = match std::fs::read(at.join("environ")) {
                Ok(env) => env,
                Err(e) => {
                    if refused(&e, &at)
                        && held.unreadable.is_empty()
                        && !self.contained.contains(pid)
                    {
                        held.unreadable = named(&at, pid);
                    }
                    continue;
                }
            };
            for var in env.split(|b| *b == 0) {
                let Some(id) = var.strip_prefix(KEY) else {
                    continue;
                };
                let id = String::from_utf8_lossy(id).into_owned();
                if !id.is_empty() && crate::util::valid_name(&id) {
                    out.entry(id).or_insert_with(|| named(&at, pid));
                }
            }
        }
        held
    }

    /// Skein's own terminals on box `name` now, for the box's `skein_clean`, which may not read
    /// them (SKEIN-2045).
    ///
    /// **Why the box cannot.** The terminal is a crossing: its process joins the box's cgroup and
    /// then a Landlock domain of its own ([`crate::scope`]). The kernel refuses one domain's
    /// process the `cwd`, `exe`, `fd` and `maps` of another's, and the box's agent is in the
    /// session's. skein is in none, so it reads both.
    ///
    /// **Why the box can take skein's word for it, a tick old.** A `tmux` client keeps its terminal
    /// and its server's socket open, takes up no other file and never changes directory, so what
    /// skein read is still so: an item it works in or holds open is `live` by [`Self::holders`],
    /// and any other item it does not use.
    /// Every other process a crossing starts (a git hook, a resumed agent and its builds) may open
    /// anything at any moment, so none is listed.
    ///
    /// **What makes one, and none of it a name a process gives itself**: the program it runs is
    /// the sandbox's `tmux`, by device and inode; its parent is a process outside every box, which
    /// a process a box started never has (one whose parent ended is the sandbox's pid 1's, and is
    /// not listed); and skein could read everything it holds.
    pub fn terminals(&self, name: &str) -> Vec<Terminal> {
        self.terminals_of(name, Path::new(TMUX))
    }

    fn terminals_of(&self, name: &str, tmux: &Path) -> Vec<Terminal> {
        use std::os::unix::fs::MetadataExt;
        let id = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
        let Some(tmux) = id(tmux) else {
            return Vec::new();
        };
        let pids = self.by_box.get(name).map(Vec::as_slice).unwrap_or_default();
        pids.iter()
            .filter(|pid| !self.contained.contains(*pid))
            .filter_map(|pid| {
                let at = self.proc_root.join(pid);
                if id(&at.join("exe")) != Some(tmux) {
                    return None;
                }
                let stat = std::fs::read_to_string(at.join("stat")).ok()?;
                // After the last `)`: state is field 3, the parent 4 and the start time 22.
                let rest: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
                let ppid = *rest.get(1)?;
                let started = rest.get(19)?.parse().ok()?;
                let parent =
                    std::fs::read_to_string(self.proc_root.join(ppid).join("cgroup")).ok()?;
                if ppid == "1" || box_of_cgroup(&parent).is_some() {
                    return None;
                }
                process_paths(&at)?;
                Some(Terminal {
                    pid: pid.parse().ok()?,
                    started,
                    comm: std::fs::read_to_string(at.join("comm"))
                        .ok()?
                        .trim_end_matches('\n')
                        .to_string(),
                })
            })
            .collect()
    }

    /// Every directory box `name`'s processes put browsers in by a [`BROWSER_DIR_VARS`] variable,
    /// and every directory above each, by (device, inode): an item whose own is here is, or holds,
    /// such a directory (SKEIN-1861).
    ///
    /// **The box's environment is its processes'.** skein lists a box's items from outside it,
    /// and the start sets `PLAYWRIGHT_BROWSERS_PATH` in the session
    /// every process of the box inherits, so `/proc/<pid>/environ` holds both that and whatever
    /// the box set for itself since — in a shell's profile, an agent's settings, a skein-job's
    /// command. A value is spelled as the box spells it, so it is looked up through the process's
    /// own root, as [`Self::holders`] does, once per (mount namespace, value). A directory that
    /// does not exist holds no browsers; a variable set only on a command that has ended is not
    /// seen.
    pub fn browser_dirs(&self, name: &str) -> std::collections::HashSet<(u64, u64)> {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::MetadataExt;
        let mut out = std::collections::HashSet::new();
        let mut seen: std::collections::HashSet<(String, Vec<u8>)> = Default::default();
        for pid in self.by_box.get(name).map(Vec::as_slice).unwrap_or_default() {
            let at = self.proc_root.join(pid);
            let Ok(env) = std::fs::read(at.join("environ")) else {
                continue;
            };
            let mnt = std::fs::read_link(at.join("ns/mnt"))
                .map(|l| l.to_string_lossy().into_owned())
                .unwrap_or_else(|_| format!("pid {pid}"));
            let root = at.join("root");
            for var in env.split(|b| *b == 0) {
                let Some(value) = BROWSER_DIR_VARS.iter().find_map(|k| {
                    var.strip_prefix(k.as_bytes())
                        .and_then(|rest| rest.strip_prefix(b"="))
                }) else {
                    continue;
                };
                if !value.starts_with(b"/") || !seen.insert((mnt.clone(), value.to_vec())) {
                    continue;
                }
                let dir = Path::new(std::ffi::OsStr::from_bytes(value));
                if !std::fs::metadata(root.join(dir.strip_prefix("/").unwrap_or(dir)))
                    .is_ok_and(|m| m.is_dir())
                {
                    continue;
                }
                for above in dir.ancestors() {
                    let rel = above.strip_prefix("/").unwrap_or(above);
                    if rel.as_os_str().is_empty() {
                        break;
                    }
                    if let Ok(m) = std::fs::metadata(root.join(rel)) {
                        out.insert((m.dev(), m.ino()));
                    }
                }
            }
        }
        out
    }

    /// Which of `items`, directories in box `name` as the fleet sees them, one of that box's own
    /// processes runs from, works in, holds open or has mapped now.
    ///
    /// **A box's process spells a path its own way** — `/home/agent/.cache/ms-playwright` for the
    /// fleet's `<box>/home/.cache/ms-playwright`, `/var/tmp/…` for `<box>/vartmp/…` — and skein
    /// reads it from outside every box. So nothing is translated by prefix: an ancestor of each
    /// path the process names is looked up through the process's own root,
    /// `/proc/<pid>/root/<ancestor>`, and it is the item exactly when it is the same directory, by
    /// device and inode. The mounts that make the spelling differ are the box's binds, and a bind
    /// shows the one directory at both names.
    ///
    /// **Cheap, and never a walk of an item.** Only an ancestor whose last name is an item's last
    /// name is looked up, since a directory keeps its name inside the binds above it, and each
    /// (mount namespace, ancestor) once. An item that is itself a mount point at another name in
    /// the box would be missed; the launcher makes none.
    pub fn in_use(&self, name: &str, items: &[&str]) -> std::collections::BTreeSet<String> {
        self.holders(name, items).by.into_keys().collect()
    }

    /// [`Self::in_use`], with what holds each item: the first of the box's processes found using
    /// it, as `cargo (pid 1234)` from its `comm`, or `a process (pid 1234)` when that cannot be
    /// read or is not plain characters (SKEIN-1475). The words `skein-mcp`'s `holders()` gives inside the box.
    /// With the first of the box's own processes skein may not read ([`Held::unreadable`]), and
    /// whether the job queue could not be read ([`Held::jobs_unread`]).
    pub fn holders(&self, name: &str, items: &[&str]) -> Held {
        use std::os::unix::fs::MetadataExt;
        let mut held = Held::default();
        let Some(pids) = self.by_box.get(name) else {
            return held;
        };
        let mut wanted: ByLastName = Default::default();
        for item in items {
            let path = Path::new(item);
            let (Some(last), Ok(m)) = (path.file_name(), std::fs::symlink_metadata(path)) else {
                continue;
            };
            if m.is_dir() {
                wanted
                    .entry(last.to_os_string())
                    .or_default()
                    .push(((m.dev(), m.ino()), item));
            }
        }
        if wanted.is_empty() {
            return held;
        }
        held.jobs_unread = self.jobs_unread;
        let mut out = self.job_holders(name, &wanted);
        let mut seen: std::collections::HashMap<(String, String), (u64, u64)> = Default::default();
        for pid in pids {
            let at = self.proc_root.join(pid);
            // Processes in one mount namespace see every path the same way; one whose namespace
            // cannot be read is asked about on its own.
            let mnt = std::fs::read_link(at.join("ns/mnt"))
                .map(|l| l.to_string_lossy().into_owned())
                .unwrap_or_else(|_| format!("pid {pid}"));
            let root = at.join("root");
            let Some(paths) = process_paths(&at) else {
                if held.unreadable.is_empty() && !self.contained.contains(pid) {
                    held.unreadable = named(&at, pid);
                }
                continue;
            };
            for raw in &paths {
                let spelled = raw.strip_suffix(" (deleted)").unwrap_or(raw);
                for dir in Path::new(spelled).ancestors() {
                    let Some(candidates) = dir.file_name().and_then(|n| wanted.get(n)) else {
                        continue;
                    };
                    let key = (mnt.clone(), dir.display().to_string());
                    let id = match seen.get(&key) {
                        Some(id) => *id,
                        None => {
                            let rel = dir.strip_prefix("/").unwrap_or(dir);
                            // Not remembered when it fails: another process in the namespace may
                            // still be there to look through.
                            let Ok(m) = std::fs::metadata(root.join(rel)) else {
                                continue;
                            };
                            seen.insert(key, (m.dev(), m.ino()));
                            (m.dev(), m.ino())
                        }
                    };
                    if let Some((_, item)) = candidates.iter().find(|(k, _)| *k == id) {
                        out.entry(item.to_string())
                            .or_insert_with(|| named(&at, pid));
                        break;
                    }
                }
            }
        }
        held.by = out;
        held
    }
}

/// A process as the words name it: `cargo (pid 1234)` from its `comm`, or `a process (pid 1234)`
/// when that cannot be read or is not plain characters. A box names its own processes.
pub(crate) fn named(at: &Path, pid: &str) -> String {
    let comm = std::fs::read_to_string(at.join("comm")).unwrap_or_default();
    let c = comm.trim_end_matches('\n');
    let plain = c
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || "._+-".contains(ch));
    match c {
        c if !c.is_empty() && plain => format!("{c} (pid {pid})"),
        _ => format!("a process (pid {pid})"),
    }
}

/// What a repo's shared download cache holds that a clean may remove, relative to it (SKEIN-1350).
///
/// Named one by one, as [`DOWNLOAD_CACHES`] is, and not "everything under the cache": cargo's part
/// is a whole `CARGO_HOME`, so it can also hold a `config.toml` or a `credentials.toml` a box wrote
/// with `cargo login`, and neither is something a tool downloads again.
const REPO_CACHES: &[&str] = &[
    "cargo/registry",
    "cargo/git",
    "npm/_cacache",
    "npm/_npx",
    "pip",
    "uv",
    "pnpm",
];

/// A repo's shared download cache (SKEIN-1350): where it is, what of it a clean may remove, and
/// which of the repo's boxes would stop that.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RepoCache {
    /// The cache directory, `repos/<id>/store/cache` (`kit::repo_cache_dir`).
    pub path: String,
    /// What a clean may remove, biggest first. `shown` is relative to the cache.
    pub items: Vec<Cleanable>,
    /// The repo's boxes that are running. A clean waits until there are none.
    pub running: Vec<String>,
    /// The repo's boxes skein cannot tell about, which stop a clean just as a running one does.
    pub unknown: Vec<String>,
}

/// Repo `id`'s shared download cache, measured, or `None` when it has none: its store is kept
/// elsewhere, so its boxes keep their own caches. Reading only.
fn repo_cache_given(
    id: &str,
    liveness: &std::collections::HashMap<String, bool>,
) -> Result<Option<RepoCache>, String> {
    let repo = crate::repos::load_repos()?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| format!("{id} is not a registered repo"))?;
    let Some(dir) = crate::kit::repo_cache_dir(Path::new(&repo.store)) else {
        return Ok(None);
    };
    let mut items = Vec::new();
    use std::os::unix::fs::MetadataExt;
    if let Ok(meta) = std::fs::symlink_metadata(&dir) {
        if meta.is_dir() {
            let dev = meta.dev();
            for rel in REPO_CACHES {
                let path = dir.join(rel);
                if !real_all_the_way(&dir, &path, dev) {
                    continue;
                }
                let bytes = freed_bytes(&path, Some(dev));
                if bytes > 0 {
                    items.push(Cleanable {
                        path: path.display().to_string(),
                        shown: rel.to_string(),
                        kind: "download cache",
                        bytes,
                        parts: Vec::new(),
                        repo_covers: 0,
                    });
                }
            }
        }
    }
    items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
    let (mut running, mut unknown) = (Vec::new(), Vec::new());
    for name in boxes_of_repo(id)? {
        match liveness.get(&name) {
            Some(false) => {}
            Some(true) => running.push(name),
            None => unknown.push(name),
        }
    }
    Ok(Some(RepoCache {
        path: dir.display().to_string(),
        items,
        running,
        unknown,
    }))
}

/// Every box directory in the fleet that belongs to repo `id`, by the rule the board uses
/// (`repos::repo_for_box`: the longest registered id the name starts with).
///
/// `Err` when that cannot be told of one of them, or the fleet's directory cannot be listed: a clean
/// waits for these boxes to stop, so one left out is one it would delete under.
pub(super) fn boxes_of_repo(id: &str) -> Result<Vec<String>, String> {
    let rd = match std::fs::read_dir(fleet_root()) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("listing {}: {e}", fleet_root())),
    };
    let names = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| crate::util::valid_name(n));
    let mut out = Vec::new();
    for name in names {
        if crate::repos::repo_for_box(&name)?.is_some_and(|r| r.id == id) {
            out.push(name);
        }
    }
    out.sort();
    Ok(out)
}

/// The shared download cache of box `name`'s repo, as [`repo_cache_given`] measures it, for the box's own
/// `skein_clean` (SKEIN-1356). `None` when the box has no repo or the repo's store is kept
/// elsewhere. `running` and `unknown` name the repo's OTHER boxes only, so a box is never held back
/// by itself: its agent knows what it is running.
///
/// `measured` holds each repo's cache as measured once, keyed by repo id, so a pass over many boxes
/// of one repo walks its cache once.
pub fn repo_cache_for_box(
    name: &str,
    liveness: &std::collections::HashMap<String, bool>,
    measured: &mut std::collections::BTreeMap<String, Option<RepoCache>>,
) -> Result<Option<RepoCache>, String> {
    let Some(repo) = crate::repos::repo_for_box(name)? else {
        return Ok(None);
    };
    let mut found = match measured.get(&repo.id) {
        Some(m) => m.clone(),
        None => {
            let m = repo_cache_given(&repo.id, liveness)?;
            measured.insert(repo.id.clone(), m.clone());
            m
        }
    };
    if let Some(rc) = found.as_mut() {
        let (running, unknown) = others_of_box(name, liveness)?;
        rc.running = running;
        rc.unknown = unknown;
    }
    Ok(found)
}

/// The other boxes of box `name`'s repo that are running, and those skein cannot tell about, by
/// the rule a clean of the repo's cache uses: every box of the repo shares it. Cheap: a directory listing and a liveness map, no walk.
/// `Err` when which boxes those are cannot be told.
pub fn others_of_box(
    name: &str,
    liveness: &std::collections::HashMap<String, bool>,
) -> Result<(Vec<String>, Vec<String>), String> {
    let (mut running, mut unknown) = (Vec::new(), Vec::new());
    let Some(repo) = crate::repos::repo_for_box(name)? else {
        return Ok((running, unknown));
    };
    for other in boxes_of_repo(&repo.id)? {
        if other == name {
            continue;
        }
        match liveness.get(&other) {
            Some(false) => {}
            Some(true) => running.push(other),
            None => unknown.push(other),
        }
    }
    Ok((running, unknown))
}

/// Whether every component from `box_dir` down to `path` is a real directory on `dev`, never a
/// link. Checking only the last component is not enough: `symlink_metadata` follows every
/// component before the last, so a box that made its own `~/.cache` a link to another box's home
/// or into the store would have had that directory offered, and removed, as its own.
pub(super) fn real_all_the_way(box_dir: &Path, path: &Path, dev: u64) -> bool {
    let Ok(rel) = path.strip_prefix(box_dir) else {
        return false;
    };
    if !is_real_dir(box_dir, dev) {
        return false;
    }
    let mut at = box_dir.to_path_buf();
    for part in rel.components() {
        match part {
            std::path::Component::Normal(p) => at.push(p),
            _ => return false,
        }
        if !is_real_dir(&at, dev) {
            return false;
        }
    }
    true
}

/// A directory, not a link to one, on the box directory's own device. About the last component
/// only: callers either walk down from the box directory one component at a time, or use
/// [`real_all_the_way`].
pub(super) fn is_real_dir(path: &std::path::Path, dev: u64) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.dev() == dev)
}

/// Every session scratchpad under the box's home except the one a restart would continue. They
/// are at [`MODEL_SCRATCH`]`/claude-<uid>/<project>/<session>/`. A session running now is listed
/// too: whether one runs is a fact the agent is given ([`BoxProcesses::sessions`]), and
/// `skein_clean` refuses its scratchpad at the call (SKEIN-1814; this was once called "ended" and
/// a concurrent session's scratchpad was read as finished).
///
/// The kept one is named by the conversation itself: `--continue` resumes the project's chat last
/// written to, and a scratchpad directory is named for its chat's session id. So the one kept is
/// the one whose chat ([`Chats`]) was written last; a chat with no scratchpad has none to keep.
/// Where none of them has a chat that can be read, the newest scratchpad directory is kept
/// instead, so one is always kept and an unreadable conversation never costs the live one its files.
fn session_scratchpads(box_dir: &Path, home: &Path, dev: u64) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let scratch = home.join(MODEL_SCRATCH);
    if !real_all_the_way(box_dir, &scratch, dev) {
        return out;
    }
    for uid_dir in real_subdirs(&scratch, dev) {
        for project in real_subdirs(&uid_dir, dev) {
            if !is_project_slug(&project) {
                continue;
            }
            let sessions = real_subdirs(&project, dev);
            let chats = Chats::of(box_dir, &project);
            let keep = sessions
                .iter()
                .filter_map(|s| Some((chats.as_ref()?.written(s)?, s)))
                .max()
                .map(|(_, s)| s.clone())
                .or_else(|| newest(sessions.iter().cloned()));
            out.extend(sessions.into_iter().filter(|s| Some(s) != keep.as_ref()));
        }
    }
    out
}

/// One project's chats in a box, `<session>.jsonl` each, held open.
///
/// They are in the box's state directory (`state::boxes::projects`). `~/.claude/projects` is where
/// the box sees them, by a bind (`binds::PROJECT_HISTORY`), and from outside the box that is an
/// empty directory in its home. The box writes them, so each directory on the way is opened
/// without following a link, and a chat is only ever asked for by one session's name: what a box
/// puts beside them is never listed.
pub(super) struct Chats(crate::boxfile::Beneath);

impl Chats {
    /// The chats of the project whose scratchpads are in `project`, in the box at `box_dir`: the
    /// CLI names both directories alike. `None` when it has none, or a link is in the way.
    pub(super) fn of(box_dir: &Path, project: &Path) -> Option<Chats> {
        let name = box_dir.file_name()?.to_str()?;
        let state = crate::state::boxes::of_box(&skein_home(), name);
        let at = crate::state::boxes::projects(&skein_home(), name).join(project.file_name()?);
        crate::boxfile::Beneath::under(&state, &at).ok().map(Chats)
    }

    /// When the chat of the session whose scratchpad is `scratchpad` was last written, in seconds
    /// and nanoseconds since the epoch. `None` when it has none that is a regular file.
    pub(super) fn written(&self, scratchpad: &Path) -> Option<(i64, i64)> {
        let session = scratchpad.file_name()?.to_str()?;
        let st = self.0.stat(&format!("{session}.jsonl")).ok()?;
        (st.st_mode & libc::S_IFMT == libc::S_IFREG).then_some((st.st_mtime, st.st_mtime_nsec))
    }
}

/// Whether `dir`, under `claude-<uid>/`, is a project's scratchpads: Claude names that directory
/// for the session's working directory, an absolute path with each `/` made `-`, so the name
/// starts with `-`. The CLI keeps other things beside them — `bash-edit-diff`, holding ninety-odd
/// small directories of its own, and `bundled-skills` — which are not a project, and whose
/// subdirectories are not sessions. Listing them buried the real items.
fn is_project_slug(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.len() > 1 && n.starts_with('-'))
}

/// Whether the download cache `dir` holds a link into skein's own directory (`<fleet root>/.skein`):
/// it is then skein's, not the box's. `~/.cache/ms-playwright` is that, when the kit links the
/// fleet's shared browsers into it at box start (`skein-link-browsers.sh`, a link per browser into
/// `<fleet root>/.skein/browsers`). Removing it took every browser away from the box until it
/// started again, and broke its e2e run; there is nothing in it to download again. Read from the
/// links themselves (the kit binds `.skein` at its own path, so the box's link names the fleet's
/// path), and so a cache holding only the box's own downloads stays on the list.
fn holds_skeins_links(dir: &Path) -> bool {
    let ours = std::path::PathBuf::from(skein_dir());
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            e.file_type().is_ok_and(|t| t.is_symlink())
                && std::fs::read_link(e.path()).is_ok_and(|to| to.starts_with(&ours))
        })
}

fn real_subdirs(dir: &std::path::Path, dev: u64) -> Vec<std::path::PathBuf> {
    let mut out: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_real_dir(p, dev))
        .collect();
    out.sort();
    out
}

fn newest(paths: impl Iterator<Item = std::path::PathBuf>) -> Option<std::path::PathBuf> {
    paths
        .filter_map(|p| {
            let at = std::fs::symlink_metadata(&p)
                .and_then(|m| m.modified())
                .ok()?;
            Some((at, p))
        })
        .max_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|(_, p)| p)
}

/// Cargo target directories (they carry [`CARGO_TARGET_MARKER`]), `node_modules`, and the
/// framework caches of [`BUILD_CACHE_NAMES`], under `dir`, never through a link, never into one
/// already found or into `skip`. Each is paired with whether it was found by its name alone.
fn build_dirs(
    dir: &std::path::Path,
    dev: u64,
    depth: usize,
    skip: &[std::path::PathBuf],
    found: &mut Vec<(std::path::PathBuf, bool)>,
) {
    if depth == 0 || !is_real_dir(dir, dev) {
        return;
    }
    for path in real_subdirs(dir, dev) {
        if skip.iter().any(|s| path.starts_with(s)) {
            continue;
        }
        if is_node_install(&path, dev) {
            continue;
        }
        let is_build = path.file_name().is_some_and(|n| n == "node_modules")
            || std::fs::symlink_metadata(path.join(CARGO_TARGET_MARKER)).is_ok_and(|m| m.is_file());
        let by_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| BUILD_CACHE_NAMES.contains(&n));
        match (is_build, by_name) {
            (true, _) => found.push((path, false)),
            (false, true) => found.push((path, true)),
            (false, false) => build_dirs(&path, dev, depth - 1, skip, found),
        }
    }
}

/// The cargo target directories under `dir`, found by [`build_dirs`]: never through a link and
/// never off the device `dev`. `fleet::orphaned_builds` and `fleet::stale_builds` search with
/// this, so a build directory is found by one rule wherever it is reported. Their own search
/// followed links, so a box's link to a directory outside the box put that directory in a
/// `find … -delete` printed under the box's name.
pub(super) fn cargo_targets(
    dir: &std::path::Path,
    dev: u64,
    depth: usize,
) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    build_dirs(dir, dev, depth, &[], &mut found);
    found
        .into_iter()
        .filter(|(path, by_name)| {
            !by_name
                && std::fs::symlink_metadata(path.join(CARGO_TARGET_MARKER))
                    .is_ok_and(|m| m.is_file())
        })
        .map(|(path, _)| path)
        .collect()
}

/// Whether `dir` is the packages of a Node install, `<prefix>/lib/node_modules` beside a
/// `<prefix>/bin` (SKEIN-1609): Node's own, wherever it was unpacked (`~/opt/node-*`,
/// `~/.nvm/versions/node/*`, `~/.local`), and npm's global prefix, where `npm install -g` puts the
/// tools the box runs. They are the toolchain, not a build's output, whatever PATH the box has
/// now: removing one broke the box's local CI with exit 127. A project's `node_modules` sits
/// beside its `package.json`, never in a `lib` beside a `bin`.
fn is_node_install(dir: &Path, dev: u64) -> bool {
    if dir.file_name().is_none_or(|n| n != "node_modules") {
        return false;
    }
    let Some(lib) = dir
        .parent()
        .filter(|l| l.file_name().is_some_and(|n| n == "lib"))
    else {
        return false;
    };
    lib.parent()
        .is_some_and(|prefix| is_real_dir(&prefix.join("bin"), dev))
}

/// Box `name`'s [`box_cleanables`] and, for each cargo build directory on it, its
/// [`OLD_BUILD_COPIES_KIND`] items: what a box is told it may clean. The box's settings list only [`box_cleanables`], so a person choosing
/// everything is not shown one build directory twice.
pub fn box_cleanables_with_parts(
    name: &str,
    procs: &BoxProcesses,
) -> Result<Vec<Cleanable>, String> {
    let mut out = box_cleanables(name, procs)?;
    let box_dir = Path::new(&fleet_root()).join(name);
    let dev = {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(&box_dir)
            .map(|m| m.dev())
            .map_err(|e| format!("{name} has no directory in this fleet ({e})"))?
    };
    let targets: Vec<std::path::PathBuf> = out
        .iter()
        .filter(|c| c.kind == "build output")
        .map(|c| std::path::PathBuf::from(&c.path))
        .filter(|p| {
            std::fs::symlink_metadata(p.join(CARGO_TARGET_MARKER)).is_ok_and(|m| m.is_file())
        })
        .collect();
    for target in targets {
        for profile in real_subdirs(&target, dev) {
            let parts = old_build_copies(&profile, dev);
            let bytes: u64 = parts.iter().map(|p| part_bytes(p, dev)).sum();
            if bytes == 0 || !real_all_the_way(&box_dir, &profile, dev) {
                continue;
            }
            out.push(Cleanable {
                shown: shown(&box_dir, &profile),
                path: profile.display().to_string(),
                kind: OLD_BUILD_COPIES_KIND,
                bytes,
                parts: parts.iter().map(|p| p.display().to_string()).collect(),
                repo_covers: 0,
            });
        }
    }
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
    Ok(out)
}

/// What removing `part` frees: [`freed_bytes`] for a directory; a file's blocks, or nothing when
/// it has another link (cargo links the newest binary up into the profile directory).
fn part_bytes(part: &Path, dev: u64) -> u64 {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(part) {
        Ok(m) if m.is_dir() => freed_bytes(part, Some(dev)),
        Ok(m) if m.is_file() && m.nlink() <= 1 && m.dev() == dev => m.blocks() * 512,
        _ => 0,
    }
}

/// What removing every one of an [`OLD_BUILD_COPIES_KIND`] item's `parts` would free now: the
/// figure the item was listed with, for the parts still there.
pub fn parts_bytes(parts: &[String]) -> u64 {
    use std::os::unix::fs::MetadataExt;
    parts
        .iter()
        .map(Path::new)
        .filter_map(|p| Some((p, std::fs::symlink_metadata(p).ok()?.dev())))
        .map(|(p, dev)| part_bytes(p, dev))
        .sum()
}

/// The old copies in the cargo profile directory `profile` (`<target>/debug`), absolute: in
/// `deps/`, every file of a workspace crate's build hash written more than [`OLD_COPY_WINDOW`]
/// before that crate's newest; in `incremental/`, every crate directory as old as that, and in each
/// one kept, every session but the newest, with its lock file.
///
/// **Only the workspace's own crates.** cargo writes a crate under a new hash whenever its flags,
/// features or dependencies change and never deletes the old one, and for a workspace crate that
/// happens with every change of how it is built. A third-party crate's copies differ by features,
/// each still used, so they are left alone. The workspace's crates are named two ways, since a
/// release build keeps no incremental state: the crates `incremental/` holds (cargo keeps it for
/// path crates only), and the crates whose dep-info (`deps/<name>-<hash>.d`) names no source
/// under a registry or a git checkout.
///
/// Nothing is read through a link or off `dev`, and a session still being written
/// (`s-…-working`) is never listed.
fn old_build_copies(profile: &Path, dev: u64) -> Vec<std::path::PathBuf> {
    use std::collections::{BTreeMap, BTreeSet};
    let mtime = |p: &Path| std::fs::symlink_metadata(p).and_then(|m| m.modified()).ok();
    let deps = profile.join("deps");
    let incremental = profile.join("incremental");
    let mut out = Vec::new();

    // incremental/<crate>-<hash>/
    let mut inc: BTreeMap<String, Vec<std::path::PathBuf>> = BTreeMap::new();
    if is_real_dir(&incremental, dev) {
        for dir in real_subdirs(&incremental, dev) {
            let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Some((krate, hash)) = name.rsplit_once('-') {
                if !krate.is_empty()
                    && !hash.is_empty()
                    && hash.bytes().all(|b| b.is_ascii_alphanumeric())
                {
                    inc.entry(krate.to_string()).or_default().push(dir.clone());
                }
            }
        }
    }
    let mut ours: BTreeSet<String> = inc.keys().cloned().collect();

    // deps/: (crate, hash) -> files
    let mut copies: BTreeMap<String, BTreeMap<String, Vec<std::path::PathBuf>>> = BTreeMap::new();
    let mut foreign: BTreeSet<String> = BTreeSet::new();
    let mut local: BTreeSet<String> = BTreeSet::new();
    if is_real_dir(&deps, dev) {
        for entry in std::fs::read_dir(&deps).into_iter().flatten().flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let Some(file) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let (stem, ext) = file.split_once('.').unwrap_or((file, ""));
            let Some((mut krate, hash)) = stem.rsplit_once('-') else {
                continue;
            };
            if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            if matches!(ext, "rlib" | "rmeta" | "so" | "a" | "dylib") {
                krate = krate.strip_prefix("lib").unwrap_or(krate);
            }
            if krate.is_empty() {
                continue;
            }
            if ext == "d" {
                let text =
                    crate::boxfile::read_text(&path, super::disk::DEP_FILE_CAP).unwrap_or_default();
                if text.contains("/registry/src/") || text.contains("/git/checkouts/") {
                    foreign.insert(krate.to_string());
                } else if !text.is_empty() {
                    local.insert(krate.to_string());
                }
            }
            copies
                .entry(krate.to_string())
                .or_default()
                .entry(hash.to_string())
                .or_default()
                .push(path);
        }
    }
    ours.extend(local.difference(&foreign).cloned());

    let old = |newest: std::time::SystemTime, at: Option<std::time::SystemTime>| {
        at.is_some_and(|at| newest.duration_since(at).is_ok_and(|d| d > OLD_COPY_WINDOW))
    };
    for (krate, hashes) in &copies {
        if !ours.contains(krate) {
            continue;
        }
        let when: Vec<(Option<std::time::SystemTime>, &Vec<std::path::PathBuf>)> = hashes
            .values()
            .map(|files| (files.iter().filter_map(|f| mtime(f)).max(), files))
            .collect();
        let Some(newest) = when.iter().filter_map(|(t, _)| *t).max() else {
            continue;
        };
        for (at, files) in when {
            if old(newest, at) {
                out.extend(files.iter().cloned());
            }
        }
    }
    for dirs in inc.values() {
        let Some(newest) = dirs.iter().filter_map(|d| mtime(d)).max() else {
            continue;
        };
        for dir in dirs {
            if old(newest, mtime(dir)) {
                out.push(dir.clone());
                continue;
            }
            let mut sessions: Vec<(std::time::SystemTime, std::path::PathBuf)> =
                real_subdirs(dir, dev)
                    .into_iter()
                    .filter(|s| {
                        s.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with("s-") && !n.ends_with("-working"))
                    })
                    .filter_map(|s| Some((mtime(&s)?, s)))
                    .collect();
            sessions.sort();
            sessions.pop();
            for (_, s) in sessions {
                let lock = s.with_extension("lock");
                out.push(s);
                if std::fs::symlink_metadata(&lock).is_ok_and(|m| m.is_file()) {
                    out.push(lock);
                }
            }
        }
    }
    out.sort();
    out
}

/// Whether `build` sits inside a git checkout that would keep it: true unless git says the path
/// is ignored there. Outside every checkout this is false — nothing there is anybody's tracked work.
///
/// git runs here at fleet scope over a checkout a box wrote, so it runs with nothing but that box's
/// own directory to read ([`crate::boxgit`]). Any answer but "ignored" keeps the directory, and so
/// does a git that could not be run.
fn inside_a_checkout_and_kept(box_dir: &std::path::Path, build: &std::path::Path) -> bool {
    ignored_in_a_checkout(box_dir, build) == Some(false)
}

/// Whether the git checkout `build` sits in says it is ignored there: `None` outside every
/// checkout, `Some(false)` for any answer but "ignored". How git is run is
/// [`inside_a_checkout_and_kept`]'s note.
fn ignored_in_a_checkout(box_dir: &std::path::Path, build: &std::path::Path) -> Option<bool> {
    let mut at = build.parent();
    while let Some(dir) = at {
        if !dir.starts_with(box_dir) || dir == box_dir {
            return None;
        }
        if std::fs::symlink_metadata(dir.join(".git")).is_ok() {
            let Ok(rel) = build.strip_prefix(dir) else {
                return Some(false);
            };
            let ignored = crate::boxgit::reading(box_dir, dir).and_then(|mut git| {
                git.args(["check-ignore", "-q", "--"]).arg(rel);
                crate::util::bounded_output(&mut git, "git", std::time::Duration::from_secs(60))
            });
            return Some(ignored.is_ok_and(|out| out.status.success()));
        }
        at = dir.parent();
    }
    None
}

fn shown(box_dir: &std::path::Path, path: &std::path::Path) -> String {
    let home = box_dir.join("home");
    if let Ok(rel) = path.strip_prefix(&home) {
        return format!("~/{}", rel.display());
    }
    let name = box_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match path.strip_prefix(box_dir) {
        Ok(rel) => format!("{name}/{}", rel.display()),
        Err(_) => path.display().to_string(),
    }
}

/// A process table and a box written as plain files (SKEIN-1461), so [`BoxProcesses`] can be
/// tested on a machine with no fleet: `fleet/web-main` is the box's directory as skein sees it,
/// `view` is the box as its processes see it — its `home` at `/home/agent`, its `vartmp` at
/// `/var/tmp` and the box directory at its own path, each a link where the launcher has a bind —
/// and `proc/<pid>` is a process, whose `root` is `view`.
#[cfg(test)]
pub(crate) struct FakeProc {
    _dir: crate::testutil::TempDir,
    /// `fleet/web-main`.
    pub box_dir: std::path::PathBuf,
    pub proc: std::path::PathBuf,
    view: std::path::PathBuf,
}

#[cfg(test)]
impl FakeProc {
    pub fn new() -> FakeProc {
        let dir = crate::testutil::tempdir();
        let box_dir = dir.join("fleet/web-main");
        let view = dir.join("view");
        for d in ["home", "tree", "vartmp"] {
            std::fs::create_dir_all(box_dir.join(d)).unwrap();
        }
        let bind = |seen: &Path, real: &Path| {
            let at = view.join(seen.strip_prefix("/").unwrap());
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(real, at).unwrap();
        };
        bind(Path::new("/home/agent"), &box_dir.join("home"));
        bind(Path::new("/var/tmp"), &box_dir.join("vartmp"));
        bind(&box_dir, &box_dir);
        let proc = dir.join("proc");
        std::fs::create_dir_all(&proc).unwrap();
        FakeProc {
            _dir: dir,
            box_dir,
            proc,
            view,
        }
    }

    /// A directory `rel` under the box, as skein lists it.
    pub fn item(&self, rel: &str) -> String {
        let p = self.box_dir.join(rel);
        std::fs::create_dir_all(&p).unwrap();
        p.display().to_string()
    }

    /// Process `pid` in cgroup `cgroup` (`/skein/web-main/box`), running `exe`, working in `cwd`
    /// and holding `fds` open, each spelled as the process would: links whose targets are those
    /// strings, as the kernel's are. Its root is the box's view.
    pub fn process(&self, pid: u32, cgroup: &str, exe: &str, cwd: &str, fds: &[&str]) {
        let at = self.proc.join(pid.to_string());
        std::fs::create_dir_all(at.join("fd")).unwrap();
        std::fs::create_dir_all(at.join("ns")).unwrap();
        std::fs::write(at.join("cgroup"), format!("0::{cgroup}\n")).unwrap();
        let link = |to: &str, at: std::path::PathBuf| std::os::unix::fs::symlink(to, at).unwrap();
        link("mnt:[4026532001]", at.join("ns/mnt"));
        link(&self.view.display().to_string(), at.join("root"));
        link(exe, at.join("exe"));
        link(cwd, at.join("cwd"));
        for (n, fd) in fds.iter().enumerate() {
            link(fd, at.join("fd").join(n.to_string()));
        }
    }

    /// Give process `pid` the environment `vars`, as `/proc/<pid>/environ` holds it.
    pub fn environ(&self, pid: u32, vars: &[&str]) {
        let line: Vec<u8> = vars
            .iter()
            .flat_map(|v| v.bytes().chain(std::iter::once(0)))
            .collect();
        std::fs::write(self.proc.join(pid.to_string()).join("environ"), line).unwrap();
    }

    /// Give process `pid` a parent, a `comm` and arguments, as `/proc/<pid>/stat`, `comm` and
    /// `cmdline` hold them. It started at `pid * 1000` clock ticks.
    pub fn started(&self, pid: u32, ppid: u32, comm: &str, args: &[&str]) {
        let at = self.proc.join(pid.to_string());
        std::fs::write(
            at.join("stat"),
            format!(
                "{pid} ({comm}) S {ppid} {pid}{} {}\n",
                " 0".repeat(16),
                u64::from(pid) * 1000
            ),
        )
        .unwrap();
        std::fs::write(at.join("comm"), format!("{comm}\n")).unwrap();
        let line: Vec<u8> = args
            .iter()
            .flat_map(|a| a.bytes().chain(std::iter::once(0)))
            .collect();
        std::fs::write(at.join("cmdline"), line).unwrap();
    }

    /// Which of `items` box `web-main`'s processes have in use, read from this process table.
    pub fn in_use(&self, items: &[&str]) -> Vec<String> {
        box_processes_under(&self.proc)
            .in_use("web-main", items)
            .into_iter()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use std::path::{Path, PathBuf};

    /// **A name that cannot be a box's is refused with what a box name is** (SKEIN-1823, under
    /// SKEIN-752), in the one wording `util::box_name_refusal` gives every such refusal, rather
    /// than only that it is not one.
    ///
    /// What would make it fail: the refusal going back to `"{name:?} is not a box name"`, or
    /// losing the grammar or the `skein ls` step.
    #[test]
    fn a_name_that_cannot_be_a_box_is_told_what_a_box_name_is() {
        let why = box_cleanables("../web-main", &BoxProcesses::default())
            .expect_err("`..` is never a box name");
        assert_eq!(why, crate::util::box_name_refusal("../web-main"));
        assert!(why.contains("a box name is at most 128 letters"), "{why}");
        assert!(why.contains("The rail lists the boxes"), "{why}");
    }

    // --------------------------------------------------------------------------------------------
    // An item is live while one of its own box's processes uses it (SKEIN-1461).
    // --------------------------------------------------------------------------------------------

    const IN_BOX: &str = "/skein/web-main/box";

    /// **A build directory a box's process runs from is live with no cargo lock held**: the
    /// synapse-master CI run, an `enclave` test binary executed from `~/.cache/synapse-target-ci`.
    /// The process spells it `/home/agent/…`, as it sees it, and skein lists it as
    /// `<fleet>/web-main/home/…`; the two are one directory only through the process's root.
    ///
    /// What would make it fail: dropping `exe` from `process_paths` (nothing else names the
    /// target), or matching the process's spelling against the fleet's path as a string (they
    /// never agree). Watched: with `exe` dropped from the links read, this failed with `[]`.
    #[test]
    fn a_build_a_box_process_runs_from_is_live_without_a_lock() {
        let f = FakeProc::new();
        let target = f.item("home/.cache/synapse-target-ci");
        let other = f.item("tree/target");
        f.process(
            4242,
            IN_BOX,
            "/home/agent/.cache/synapse-target-ci/debug/deps/enclave-1f2e3d",
            "/home/agent",
            &["/dev/null"],
        );
        let dirs = [target.as_str(), other.as_str()];
        assert!(
            live_builds_in("", &dirs).is_empty(),
            "no lock is held: what is live here is the process alone"
        );
        assert_eq!(f.in_use(&dirs), vec![target.clone()]);
    }

    /// **`node_modules` a box's process works in is live**: node's working directory, in a
    /// checkout the launcher binds at its own path.
    ///
    /// What would make it fail: dropping `cwd` from `process_paths`. Watched: with `cwd` dropped
    /// from the links read, this failed with `[]`.
    #[test]
    fn node_modules_a_box_process_works_in_is_live() {
        let f = FakeProc::new();
        let modules = f.item("tree/fts-370/node_modules");
        f.process(
            4243,
            IN_BOX,
            "/usr/bin/node",
            &format!("{modules}/.bin"),
            &["/dev/null"],
        );
        assert_eq!(f.in_use(&[modules.as_str()]), vec![modules.clone()]);
    }

    /// **A download cache a box's process holds a file in open is live**: an open Chromium's
    /// `icudtl.dat` in `~/.cache/ms-playwright`, and `/var/tmp` spelled the box's way too.
    ///
    /// What would make it fail: not reading `/proc/<pid>/fd`. Watched: with the `fd` loop in
    /// `process_paths` skipped, this failed with `[]`.
    #[test]
    fn a_cache_a_box_process_holds_open_is_live() {
        let f = FakeProc::new();
        let browsers = f.item("home/.cache/ms-playwright");
        let scratch = f.item("vartmp/wt/target");
        f.process(
            4244,
            IN_BOX,
            "/usr/bin/bash",
            "/home/agent",
            &[
                "socket:[991]",
                "/home/agent/.cache/ms-playwright/chromium-1140/chrome-linux/icudtl.dat",
                "/var/tmp/wt/target/debug/.fingerprint/x (deleted)",
            ],
        );
        assert_eq!(
            f.in_use(&[browsers.as_str(), scratch.as_str()]),
            vec![browsers.clone(), scratch.clone()]
        );
    }

    /// **Another box's process at the same path does not make this box's item live, and neither
    /// does a process in no box.** Both run from the very spelling of `web-main`'s target and see it
    /// through the same root, the worst case: only the cgroup tells them apart. One of the box's
    /// containers, under `CONTAINER_CGROUP/web-main`, is the box's.
    ///
    /// What would make it fail: taking every process on the machine rather than the box's
    /// (`in_use` reading all of `by_box`), or not knowing a container's cgroup for its box's (the
    /// second assertion). Watched: with `in_use` taking every box's processes, the first assertion
    /// failed with the target live.
    #[test]
    fn another_boxs_process_at_the_same_path_is_not_this_box() {
        let f = FakeProc::new();
        let target = f.item("home/.cache/synapse-target-ci");
        let exe = "/home/agent/.cache/synapse-target-ci/debug/deps/enclave-1f2e3d";
        f.process(5001, "/skein/web-two/box", exe, "/", &[]);
        f.process(5002, "/skein/web-two/job-7", exe, "/", &[]);
        f.process(5003, "/user.slice/user-1000.slice", exe, "/", &[]);
        f.process(5004, "/skein/containers/web-two/abc", exe, "/", &[]);
        assert_eq!(f.in_use(&[target.as_str()]), Vec::<String>::new());

        f.process(5005, "/skein/containers/web-main/abc", exe, "/", &[]);
        assert_eq!(f.in_use(&[target.as_str()]), vec![target.clone()]);
    }

    /// **Nothing in use leaves every item not live**, a directory of the same name elsewhere in the
    /// box included: it is the directory, by device and inode, not its name.
    ///
    /// What would make it fail: matching an ancestor by its last name alone. Watched: with the
    /// device and inode comparison made `true`, this failed with `node_modules` live.
    #[test]
    fn nothing_in_use_is_not_live() {
        let f = FakeProc::new();
        let modules = f.item("tree/web/node_modules");
        let browsers = f.item("home/.cache/ms-playwright");
        f.item("home/elsewhere/node_modules");
        f.process(
            4245,
            IN_BOX,
            "/usr/bin/node",
            "/home/agent/elsewhere/node_modules",
            &[
                "/home/agent/.cache/pip/x",
                "/home/agent/ms-playwright-notes.txt",
            ],
        );
        assert_eq!(
            f.in_use(&[modules.as_str(), browsers.as_str()]),
            Vec::<String>::new()
        );
    }

    fn put(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![7u8; 16 * 1024]).unwrap();
    }

    fn git(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-C",
            ])
            .arg(dir)
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("git")
            .success();
        assert!(ok, "git {args:?} failed in {}", dir.display());
    }

    /// Where `web-main`'s chats are, under the `SKEIN_HOME` that [`planted`] pins in `base`.
    fn chats_of(base: &Path) -> PathBuf {
        crate::state::boxes::projects(&base.join("skein"), "web-main")
    }

    /// A stopped box laid out the way a real one is, with one of each thing that must be offered
    /// and one of each that must not. Returns (fleet root, box dir, pins).
    fn planted(dir: &TempDir) -> (PathBuf, PathBuf, EnvPins) {
        let base: &Path = dir.as_ref();
        let root = base.join("fleet");
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &root);
        pins.set("SKEIN_HOME", base.join("skein"));
        let b = root.join("web-main");
        let home = b.join("home");
        // offered: a download cache, an ignored build directory in the checkout, a build
        // directory outside every checkout, and the scratchpad of an ended session
        put(&home.join(".cache/pip/wheels/w.whl"));
        put(&b.join("tree/target/.rustc_info.json"));
        put(&b.join("tree/target/debug/big"));
        put(&b.join("vartmp/lane/target/.rustc_info.json"));
        put(&home.join(".cache/skein/claude/claude-1000/-proj/old-session/scratchpad/notes"));
        // kept: what the agent put in ~/.cache, the scratchpad of the chat last written to, a
        // tracked build directory, untracked node_modules, and a build directory behind a link
        put(&home.join(".cache/agent-notes.log"));
        put(&home.join(".cache/skein/claude/claude-1000/-proj/live-session/scratchpad/lane-rules"));
        // the home's own `.claude/projects` is the empty mount point it is outside the box, and
        // the ended session's scratchpad is the newer directory of the two
        std::fs::create_dir_all(home.join(".claude/projects")).unwrap();
        let chats = chats_of(base).join("-proj");
        put(&chats.join("old-session.jsonl"));
        put(&chats.join("live-session.jsonl"));
        aged(&chats.join("old-session.jsonl"), 86_400);
        aged(
            &home.join(".cache/skein/claude/claude-1000/-proj/live-session"),
            2 * 86_400,
        );
        put(&b.join("tree/vendor-build/.rustc_info.json"));
        put(&b.join("tree/web/node_modules/left-pad/index.js"));
        std::fs::write(b.join("tree/.gitignore"), "target/\n").unwrap();
        git(&b.join("tree"), &["init", "-q"]);
        git(
            &b.join("tree"),
            &["add", ".gitignore", "vendor-build/.rustc_info.json"],
        );
        git(&b.join("tree"), &["commit", "-q", "-m", "fixture"]);
        let store = base.join("store");
        put(&store.join("target/.rustc_info.json"));
        std::os::unix::fs::symlink(&store, home.join("shared")).unwrap();
        (root, b, pins)
    }

    /// **A clean offers only what can be made again** (SKEIN-1341).
    ///
    /// What would make it fail: dropping the git check (the tracked `vendor-build` and the
    /// untracked `node_modules` are then offered), following links (the store's `target` is then
    /// offered), offering all of `~/.cache` (the agent's log), or keeping no scratchpad (the live
    /// session's goes). Watched: with `inside_a_checkout_and_kept` returning false always, the
    /// offered set gained both checkout paths and this failed.
    #[test]
    fn a_stopped_box_offers_only_what_can_be_made_again() {
        let _lock = env_lock();
        let dir = tempdir();
        let (_root, _b, _pins) = planted(&dir);
        let offered = box_cleanables("web-main", &BoxProcesses::default())
            .expect("a box with a directory is answerable");
        let mut shown: Vec<(&str, &str)> =
            offered.iter().map(|c| (c.kind, c.shown.as_str())).collect();
        shown.sort();
        assert_eq!(
            shown,
            vec![
                ("build output", "web-main/tree/target"),
                ("build output", "web-main/vartmp/lane/target"),
                ("download cache", "~/.cache/pip"),
                (
                    "scratchpad",
                    "~/.cache/skein/claude/claude-1000/-proj/old-session"
                ),
            ],
            "the clean offered the wrong set: {offered:?}"
        );
        assert!(offered.iter().all(|c| c.bytes >= 16 * 1024), "{offered:?}");
    }

    /// **The scratchpad kept is the one of the chat a restart continues, and one is always kept**
    /// (SKEIN-2054). Both scratchpads of [`planted`] are there throughout; `live-session` is the
    /// older directory and has the newer chat.
    ///
    /// What would make it fail: the chats looked for in the box's home, or not read at all (the
    /// first row keeps `old-session`); a chat with no scratchpad taken for the one to keep (nothing
    /// is kept); a link or a directory taken for a chat, or a link followed on the way to them.
    #[test]
    fn the_scratchpad_kept_is_the_one_whose_chat_a_restart_continues() {
        let _lock = env_lock();
        type Change = fn(&Path, &Path);
        // What is done to the box's chats, given the project's directory and one outside the box.
        let cases: [(&str, Change, &str); 7] = [
            ("both chats there", |_, _| {}, "live-session"),
            (
                "the last chat has no scratchpad",
                |chats, _| put(&chats.join("other-session.jsonl")),
                "live-session",
            ),
            (
                "only the older chat there",
                |chats, _| std::fs::remove_file(chats.join("live-session.jsonl")).unwrap(),
                "old-session",
            ),
            (
                "no chats: the newest directory",
                |chats, _| std::fs::remove_dir_all(chats).unwrap(),
                "old-session",
            ),
            (
                "a link for a chat",
                |chats, out| {
                    std::fs::rename(chats.join("live-session.jsonl"), out.join("c")).unwrap();
                    std::os::unix::fs::symlink(out.join("c"), chats.join("live-session.jsonl"))
                        .unwrap();
                },
                "old-session",
            ),
            (
                "a directory for a chat",
                |chats, _| {
                    std::fs::remove_file(chats.join("live-session.jsonl")).unwrap();
                    std::fs::create_dir(chats.join("live-session.jsonl")).unwrap();
                },
                "old-session",
            ),
            (
                "a link for the project",
                |chats, out| {
                    std::fs::rename(chats, out.join("p")).unwrap();
                    std::os::unix::fs::symlink(out.join("p"), chats).unwrap();
                },
                "old-session",
            ),
        ];
        for (what, change, kept) in cases {
            let dir = tempdir();
            let (_root, b, _pins) = planted(&dir);
            let out = dir.join("outside");
            std::fs::create_dir_all(&out).unwrap();
            change(&chats_of(dir.as_ref()).join("-proj"), &out);
            let pads = b.join("home/.cache/skein/claude/claude-1000/-proj");
            let offered: Vec<String> = box_cleanables("web-main", &BoxProcesses::default())
                .unwrap()
                .into_iter()
                .filter(|c| c.kind == "scratchpad")
                .map(|c| c.path)
                .collect();
            let want: Vec<String> = ["live-session", "old-session"]
                .iter()
                .filter(|s| **s != kept)
                .map(|s| pads.join(s).display().to_string())
                .collect();
            assert_eq!(offered, want, "{what}");
        }
    }

    /// **What a checkout ignores is answered from that box's own files** (SKEIN-2039), so an offer
    /// tells a box nothing about a file outside it.
    ///
    /// What would make it fail: git asked with the rest of the disk in reach, where the checkout's
    /// config can name a file of patterns anywhere.
    #[test]
    fn a_checkout_ignores_by_its_own_files_only() {
        let _lock = env_lock();
        let dir = tempdir();
        let (_root, b, _pins) = planted(&dir);
        let build = b.join("tree/web/node_modules");
        for (patterns, ignored) in [(b.join("home/ignore"), true), (dir.join("ignore"), false)] {
            std::fs::write(&patterns, "node_modules/\n").unwrap();
            let named = patterns.to_str().unwrap();
            git(&b.join("tree"), &["config", "core.excludesFile", named]);
            assert_eq!(ignored_in_a_checkout(&b, &build), Some(ignored), "{named}");
        }
    }

    /// **A tool the box installed and skein's browser links are never offered**, though one is
    /// a `node_modules` and the other a download cache's name. Reported from synapse boxes: a
    /// hand-installed Node's `~/opt/node-*/lib/node_modules` was listed as build output, and
    /// removing it broke local CI with exit 127; `~/.cache/ms-playwright`, which the kit fills
    /// with links into `<fleet root>/.skein/browsers`, was listed as a download cache, and
    /// removing it broke e2e. A `node_modules` elsewhere is still offered, so the walk ran.
    ///
    /// What would make it fail: dropping the `~/opt` skip (`~/opt/node-22.11.0/lib/node_modules`
    /// is offered), or dropping `holds_skeins_links` (`~/.cache/ms-playwright` is offered).
    /// Watched: with each of the two removed in turn, this failed with that path in the list.
    #[test]
    fn an_installed_tool_and_skeins_browser_links_are_never_offered() {
        let _lock = env_lock();
        let dir = tempdir();
        let base: &Path = dir.as_ref();
        let root = base.join("fleet");
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &root);
        pins.set("SKEIN_HOME", base.join("skein"));
        let home = root.join("web-main/home");
        put(&home.join("opt/node-22.11.0/lib/node_modules/npm/index.js"));
        put(&home.join("opt/node-22.11.0/bin/node"));
        let store = root.join(".skein/browsers/chromium-1140");
        put(&store.join("chrome-linux/chrome"));
        let pw = home.join(".cache/ms-playwright");
        std::fs::create_dir_all(&pw).unwrap();
        std::os::unix::fs::symlink(&store, pw.join("chromium-1140")).unwrap();
        put(&pw.join(".links/marker"));
        put(&root.join("web-main/vartmp/lane/node_modules/left-pad/index.js"));

        let offered: Vec<String> = box_cleanables("web-main", &BoxProcesses::default())
            .expect("a box with a directory is answerable")
            .into_iter()
            .map(|c| c.shown)
            .collect();
        assert_eq!(
            offered,
            vec!["web-main/vartmp/lane/node_modules".to_string()],
            "an installed tool or skein's browser links were offered"
        );
    }

    /// **Build output under a part of the home a mount covers inside the box is not offered**: the
    /// box sees the mount there and cannot remove what is under it. Beside those, and in the box's
    /// own `~/.local/state`, which is mounted back from its home, it is.
    ///
    /// What would make it fail: `box_cleanables` not skipping `binds::covered_in_home` (each path
    /// under a cover is offered), or skipping `~/.local` whole (the one in `~/.local/state` is not).
    #[test]
    fn build_output_a_mount_hides_from_the_box_is_not_offered() {
        let _lock = env_lock();
        let dir = tempdir();
        let base: &Path = dir.as_ref();
        let root = base.join("fleet");
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &root);
        pins.set("SKEIN_HOME", base.join("skein"));
        let home = root.join("web-main/home");
        for at in [
            ".local/share/tool",
            ".claude/projects/-proj",
            ".claude/sessions/x",
            ".repo-tools/x",
            ".skein-bin/x",
            ".cargo/bin/x",
            ".rustup/x",
            ".cargo/mine",
            ".local/state/tool",
            "work",
        ] {
            put(&home.join(at).join("node_modules/left-pad/index.js"));
        }
        let mut offered: Vec<String> = box_cleanables("web-main", &BoxProcesses::default())
            .unwrap()
            .into_iter()
            .map(|c| c.shown)
            .collect();
        offered.sort();
        assert_eq!(
            offered,
            [
                "~/.cargo/mine/node_modules",
                "~/.local/state/tool/node_modules",
                "~/work/node_modules",
            ]
        );
    }

    /// **The CLI's own directories beside the projects are not scratchpads.** `claude-<uid>/`
    /// holds each project's scratchpads under a directory named for its working directory, which
    /// starts with `-`, and beside them `bash-edit-diff`, with ninety-odd small directories that
    /// were each listed as a scratchpad and buried the real items, and `bundled-skills`.
    ///
    /// What would make it fail: `session_scratchpads` taking every directory under `claude-<uid>/`
    /// as a project (the `is_project_slug` check dropped). Watched: with that check removed, this
    /// failed with `bash-edit-diff/one` and `bash-edit-diff/three` listed (`two`, the newest, was
    /// kept as if it were the live session).
    #[test]
    fn the_clis_own_directories_are_not_scratchpads() {
        let _lock = env_lock();
        let dir = tempdir();
        let (_root, b, _pins) = planted(&dir);
        let cli = b.join("home/.cache/skein/claude/claude-1000");
        for rel in [
            "bash-edit-diff/one/a.diff",
            "bash-edit-diff/two/a.diff",
            "bash-edit-diff/three/a.diff",
            "bundled-skills/review/SKILL.md",
        ] {
            put(&cli.join(rel));
        }
        let scratch: Vec<String> = box_cleanables("web-main", &BoxProcesses::default())
            .unwrap()
            .into_iter()
            .filter(|c| c.kind == "scratchpad")
            .map(|c| c.shown)
            .collect();
        assert_eq!(
            scratch,
            vec!["~/.cache/skein/claude/claude-1000/-proj/old-session".to_string()],
            "only the real project's ended session is a scratchpad"
        );
    }

    /// **The size offered is what removing it frees**: a file hard linked from pnpm's store
    /// outside the item counts nothing, and one whose every link is inside the item counts once.
    /// A worktree's `node_modules`, all links into `<box>/pnpm-store`, read 0.85 GB on a box and
    /// removing it freed little.
    ///
    /// What would make it fail: sizing items with `tree_bytes` (the store's file counts, the first
    /// assertion), or counting a linked file never (the second). Watched: with `box_cleanables`
    /// back on `tree_bytes`, the first failed; with the `met >= links` filter made `false`, the
    /// second failed.
    #[test]
    fn a_file_linked_from_outside_an_item_is_not_counted_as_freed() {
        let _lock = env_lock();
        let dir = tempdir();
        let base: &Path = dir.as_ref();
        let root = base.join("fleet");
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &root);
        pins.set("SKEIN_HOME", base.join("skein"));
        let b = root.join("web-main");
        let store = b.join("pnpm-store/v10/files/00");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join("big"), vec![7u8; 64 * 1024]).unwrap();
        let shared = b.join("vartmp/wt/node_modules/big-pkg");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::hard_link(store.join("big"), shared.join("index.js")).unwrap();
        put(&b.join("vartmp/wt/node_modules/own-pkg/index.js"));
        let inside = b.join("vartmp/both/node_modules/pkg");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::write(inside.join("a.js"), vec![7u8; 64 * 1024]).unwrap();
        std::fs::hard_link(inside.join("a.js"), inside.join("b.js")).unwrap();

        let offered = box_cleanables("web-main", &BoxProcesses::default()).unwrap();
        let size = |shown: &str| {
            offered
                .iter()
                .find(|c| c.shown == shown)
                .unwrap_or_else(|| panic!("{shown} not offered: {offered:?}"))
                .bytes
        };
        let wt = size("web-main/vartmp/wt/node_modules");
        assert!(
            tree_bytes(&b.join("vartmp/wt/node_modules"), None) >= 80 * 1024,
            "the fixture's link is not inside the item"
        );
        assert!(
            (16 * 1024..64 * 1024).contains(&wt),
            "the store's file was counted as freed: {wt}"
        );
        let both = size("web-main/vartmp/both/node_modules");
        assert!(
            both >= 64 * 1024,
            "a file whose every link is in the item was not counted: {both}"
        );
    }

    /// **Nothing reached through a link anywhere in its path is offered.**
    ///
    /// A box owns its home, so it can make `~/.cache` a link to another box's home, or
    /// `~/.cache/skein` a link to somewhere else. Both targets are on the same device.
    ///
    /// What would make it fail: checking only the last component of a candidate, which is what
    /// `symlink_metadata` alone does — it follows every component before the last. Watched: with
    /// `real_all_the_way` reduced to `is_real_dir(path, dev)`, the other box's `pip` and its
    /// scratchpad were offered.
    #[test]
    fn nothing_behind_a_link_in_the_path_is_offered() {
        let _lock = env_lock();
        let dir = tempdir();
        let base: &Path = dir.as_ref();
        let root = base.join("fleet");
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &root);
        pins.set("SKEIN_HOME", base.join("skein"));
        let victim = root.join("other-main").join("home").join(".cache");
        put(&victim.join("pip/wheel"));
        put(&victim.join("ms-playwright/chromium-1/chrome"));
        put(&victim.join("skein/claude/claude-1000/-proj/older/scratchpad/notes"));
        put(&victim.join("skein/claude/claude-1000/-proj/newer/scratchpad/notes"));
        let older = victim.join("skein/claude/claude-1000/-proj/older");
        std::fs::File::open(&older)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(86_400))
            .unwrap();

        // `~/.cache` itself is a link to the other box's.
        let whole = root.join("whole-main/home");
        std::fs::create_dir_all(&whole).unwrap();
        std::os::unix::fs::symlink(&victim, whole.join(".cache")).unwrap();
        // `~/.cache` is real, and `~/.cache/skein` is a link to the other box's.
        let part = root.join("part-main").join("home").join(".cache");
        std::fs::create_dir_all(&part).unwrap();
        std::os::unix::fs::symlink(victim.join("skein"), part.join("skein")).unwrap();

        for name in ["whole-main", "part-main"] {
            let offered = box_cleanables(name, &BoxProcesses::default())
                .expect("a box with a directory is answerable");
            assert!(
                offered.is_empty(),
                "{name} offered what a link in its path leads to: {offered:?}"
            );
        }
    }

    /// A fleet with two repos, `web` and `webapp`, each with a managed store and a shared download
    /// cache holding something of every kind, and boxes `web-main`, `web-two` and `webapp-main`.
    /// Returns (skein home, web's cache dir, pins).
    fn repo_caches(dir: &TempDir) -> (PathBuf, PathBuf, EnvPins) {
        let base: &Path = dir.as_ref();
        let home = base.join("skein");
        let root = base.join("fleet");
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &root);
        pins.set("SKEIN_HOME", &home);
        let mut repos = Vec::new();
        for id in ["web", "webapp"] {
            let store = home.join(format!("repos/{id}/store/data"));
            std::fs::create_dir_all(&store).unwrap();
            repos.push(crate::repos::Repo {
                id: id.into(),
                store: store.display().to_string(),
                ..Default::default()
            });
            let cache = home.join(format!("repos/{id}/store/cache"));
            for rel in [
                "cargo/registry/cache/x.crate",
                "cargo/git/db/x/pack",
                "npm/_cacache/index-v5/x",
                "npm/_npx/0123/node_modules/x/cli.js",
                "pip/http/x",
                "uv/wheels/x",
                "pnpm/v10/files/x",
            ] {
                put(&cache.join(rel));
            }
            // cargo's part is a whole CARGO_HOME, so it can hold what a tool never downloads again
            put(&cache.join("cargo/credentials.toml"));
            put(&cache.join("cargo/config.toml"));
        }
        crate::repos::save_repos(&repos).unwrap();
        for b in ["web-main", "web-two", "webapp-main"] {
            std::fs::create_dir_all(root.join(b).join("home")).unwrap();
        }
        (
            home.clone(),
            crate::state::home::repo_store(&home, "web").join("cache"),
            pins,
        )
    }

    fn live(pairs: &[(&str, bool)]) -> std::collections::HashMap<String, bool> {
        pairs.iter().map(|(n, b)| (n.to_string(), *b)).collect()
    }

    /// **Nothing reached through a link is offered, from a box or from the repo cache**
    /// (SKEIN-1350). A box of the repo can write the repo's cache, so it can put a link
    /// there; and a box owns its home, so it can make `~/.npm` or `~/.cargo/registry` a link into
    /// the repo cache. Neither may lead a clean out of the place it was asked to clean: a box's
    /// clean must never remove the cache every box of the repo reads, and the repo's clean must
    /// never remove what a link in the cache points at.
    ///
    /// What would make it fail: `real_all_the_way` checking only the last component (the box's
    /// `~/.cargo/registry` link is then offered as its own), or the repo listing skipping that
    /// check (the `pip` link is then offered). Watched:
    /// with `real_all_the_way` returning true, the box's clean offered both links into the repo
    /// cache and the first `assert` failed.
    #[test]
    fn no_clean_follows_a_link_into_or_out_of_the_repo_cache() {
        use std::os::unix::fs::symlink;
        let _lock = env_lock();
        let dir = tempdir();
        let (_home, cache, _pins) = repo_caches(&dir);
        let base: &Path = dir.as_ref();
        let home = base.join("fleet/web-main/home");
        symlink(cache.join("npm"), home.join(".npm")).unwrap();
        std::fs::create_dir_all(home.join(".cargo")).unwrap();
        symlink(cache.join("cargo/registry"), home.join(".cargo/registry")).unwrap();
        let offered = box_cleanables("web-main", &BoxProcesses::default()).unwrap();
        assert!(
            offered.is_empty(),
            "a box's clean offered a path through a link into the repo cache: {offered:?}"
        );

        // A link inside the repo cache, to something that is nobody's cache.
        let elsewhere = base.join("elsewhere");
        put(&elsewhere.join("keep"));
        std::fs::remove_dir_all(cache.join("pip")).unwrap();
        symlink(&elsewhere, cache.join("pip")).unwrap();
        let all = live(&[("web-main", false), ("web-two", false)]);
        let seen = repo_cache_given("web", &all).unwrap().unwrap();
        assert!(
            seen.items.iter().all(|c| c.shown != "pip"),
            "the repo cache offered a link: {seen:?}"
        );
    }

    /// A process that takes an exclusive `flock` on the file it is given and holds it itself, as cargo
    /// does. Not `flock(1)` handing its descriptor to a child: `/proc/locks` lists a lock under the pid
    /// that took it, and hides it once that pid is gone, so a lock `flock(1)` took and then left to
    /// `sleep` is held and not listed (measured: `fdinfo` showed it under pid 0).
    const HOLD_A_LOCK: &str = "import fcntl, sys, time\n\
                               f = open(sys.argv[1], 'w')\n\
                               fcntl.flock(f, fcntl.LOCK_EX)\n\
                               time.sleep(60)\n";

    /// A child holding a lock, killed and reaped however the test ends.
    struct Holder(std::process::Child);

    impl Drop for Holder {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// `path` as `/proc/locks` writes it: `fd:01:5678`.
    fn as_proc_locks(path: &Path) -> String {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(path).unwrap();
        let (major, minor) = dev_pair(m.dev());
        format!("{major:02x}:{minor:02x}:{}", m.ino())
    }

    /// Whether `/proc/locks` lists `file`, waiting up to ten seconds for it to read `want`.
    fn proc_locks_lists(file: &str, want: bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let text = std::fs::read_to_string("/proc/locks").unwrap_or_default();
            let listed = text.split_whitespace().any(|w| w == file);
            if listed == want || std::time::Instant::now() > deadline {
                return listed;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// **A build is live while something holds the `flock` on its profile directory's
    /// `.cargo-lock`, and not live once that ends** (SKEIN-1391), read from the real `/proc/locks`
    /// of a real lock: a child process takes an exclusive `flock` on `target/debug/.cargo-lock` and
    /// holds it, as cargo does ([`HOLD_A_LOCK`]).
    ///
    /// The lock is asserted present in `/proc/locks` before `live_builds` is asked, and absent
    /// after the child is killed before it is asked again: an absence never seen as a presence
    /// proves nothing. A second target directory with an unlocked `.cargo-lock` is never live.
    ///
    /// What would make it fail: looking for the lock in the target directory's root
    /// (`<target>/.cargo-lock`) rather than one level down in each profile directory; or a
    /// `live_builds` that answers from anything but the lock (the second tick would still say live).
    /// Watched: with `p.path().join(CARGO_BUILD_LOCK)` made `Path::new(dir).join(CARGO_BUILD_LOCK)`,
    /// the first assertion on `live_builds` failed.
    #[test]
    fn a_build_is_live_exactly_while_its_cargo_lock_is_held() {
        let dir = tempdir();
        let base: &Path = dir.as_ref();
        let target = base.join("target");
        let idle = base.join("idle-target");
        for t in [&target, &idle] {
            std::fs::create_dir_all(t.join("debug")).unwrap();
            std::fs::write(t.join(CARGO_TARGET_MARKER), "{}").unwrap();
            std::fs::write(t.join("debug").join(CARGO_BUILD_LOCK), "").unwrap();
        }
        let lock = target.join("debug").join(CARGO_BUILD_LOCK);
        let named = as_proc_locks(&lock);
        let dirs = [target.to_str().unwrap(), idle.to_str().unwrap()];
        assert!(
            !proc_locks_lists(&named, false),
            "{named} was locked before the test locked it"
        );

        let child = std::process::Command::new("python3")
            .arg("-c")
            .arg(HOLD_A_LOCK)
            .arg(&lock)
            .stdin(std::process::Stdio::null())
            .spawn()
            .expect("python3");
        let mut holder = Holder(child);
        assert!(
            proc_locks_lists(&named, true),
            "the child's flock on {} never appeared in /proc/locks as {named}",
            lock.display()
        );
        let live = live_builds(&dirs);
        assert_eq!(
            live.into_iter().collect::<Vec<_>>(),
            vec![target.display().to_string()],
            "a build holding its cargo lock was not live, or an idle one was"
        );

        let _ = holder.0.kill();
        let _ = holder.0.wait();
        assert!(
            !proc_locks_lists(&named, false),
            "the lock outlived the child that held it"
        );
        assert!(
            live_builds(&dirs).is_empty(),
            "a build whose lock was released is still live"
        );
    }

    /// **A lock is matched by device and inode together**, so a lock on another filesystem's file
    /// with the same inode number is not this build's.
    ///
    /// What would make it fail: matching the inode alone in `live_builds_in` (the line naming
    /// device `ff:ff` would make the build live). Watched: with the device dropped from the match
    /// and from `held_locks`' key, the first assertion failed.
    #[test]
    fn a_lock_on_another_device_with_the_same_inode_is_not_this_build() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempdir();
        let target = Path::new(dir.as_ref() as &Path).join("target");
        std::fs::create_dir_all(target.join("release")).unwrap();
        let lock = target.join("release").join(CARGO_BUILD_LOCK);
        std::fs::write(&lock, "").unwrap();
        let ino = std::fs::metadata(&lock).unwrap().ino();
        let (major, minor) = dev_pair(std::fs::metadata(&lock).unwrap().dev());
        assert_ne!(
            (major, minor),
            (0xff, 0xff),
            "the fixture's own device is ff:ff"
        );
        let dirs = [target.to_str().unwrap()];
        let other = format!("1: FLOCK  ADVISORY  WRITE 4242 ff:ff:{ino} 0 EOF\n");
        assert!(
            live_builds_in(&other, &dirs).is_empty(),
            "a lock on another device's inode {ino} made this build live"
        );
        let this = format!("1: FLOCK  ADVISORY  WRITE 4242 {major:02x}:{minor:02x}:{ino} 0 EOF\n");
        assert_eq!(live_builds_in(&this, &dirs).len(), 1, "{this}");
    }

    // --------------------------------------------------------------------------------------------
    // SKEIN-1609: part of a build directory, a measured figure, the toolchain, a queued job.
    // --------------------------------------------------------------------------------------------

    fn aged(path: &Path, secs: u64) {
        std::fs::File::open(path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(secs))
            .unwrap();
    }

    /// A stopped box with one cargo build directory, `tree/target`, holding two builds of the
    /// workspace crate `app` five hours apart and two of the registry crate `serde`. Returns (box
    /// dir, profile dir, what must go, what must stay, pins).
    fn two_builds(dir: &TempDir) -> (PathBuf, PathBuf, Vec<PathBuf>, Vec<PathBuf>, EnvPins) {
        let base: &Path = dir.as_ref();
        let root = base.join("fleet");
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &root);
        pins.set("SKEIN_HOME", base.join("skein"));
        let b = root.join("web-main");
        let target = b.join("tree/target");
        put(&target.join(".rustc_info.json"));
        let debug = target.join("debug");
        let deps = debug.join("deps");
        let inc = debug.join("incremental");
        let local = "/w/tree/target/debug/deps/x: /w/tree/src/lib.rs\n";
        let foreign =
            "/w/x: /home/agent/.cargo/registry/src/index.crates.io-1/serde-1.0.0/src/lib.rs\n";
        let file = |rel: &str, text: &str| {
            let p = deps.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, format!("{text}{}", "x".repeat(8192))).unwrap();
            p
        };
        let old_app = vec![
            file("libapp-00000000000000aa.rlib", ""),
            file("libapp-00000000000000aa.rmeta", ""),
            file("app-00000000000000aa.d", local),
            file("app-00000000000000ab", ""),
        ];
        let new_app = vec![
            file("libapp-00000000000000bb.rlib", ""),
            file("app-00000000000000bb.d", local),
        ];
        let old_serde = vec![
            file("libserde-00000000000000cc.rlib", ""),
            file("serde-00000000000000cc.d", foreign),
        ];
        let new_serde = vec![
            file("libserde-00000000000000dd.rlib", ""),
            file("serde-00000000000000dd.d", foreign),
        ];
        put(&inc.join("app-1old/s-a1-x/dep-graph.bin"));
        put(&inc.join("app-2new/s-b1-x/dep-graph.bin"));
        put(&inc.join("app-2new/s-b2-x/dep-graph.bin"));
        put(&inc.join("app-2new/s-b3-x-working/dep-graph.bin"));
        std::fs::write(inc.join("app-2new/s-b1-x.lock"), "").unwrap();
        std::fs::write(inc.join("app-2new/s-b2-x.lock"), "").unwrap();
        let hour = 3600;
        // `app-00000000000000ab`, a test binary of the old build, is the old build's too.
        for f in old_app.iter().chain(&old_serde) {
            aged(f, 5 * hour);
        }
        aged(&inc.join("app-2new/s-b1-x"), 2 * hour);
        aged(&inc.join("app-1old"), 5 * hour);
        let mut gone = old_app;
        gone.push(inc.join("app-1old"));
        gone.push(inc.join("app-2new/s-b1-x"));
        gone.push(inc.join("app-2new/s-b1-x.lock"));
        gone.sort();
        let mut kept = new_app;
        kept.extend(old_serde);
        kept.extend(new_serde);
        kept.push(inc.join("app-2new/s-b2-x/dep-graph.bin"));
        kept.push(inc.join("app-2new/s-b2-x.lock"));
        kept.push(inc.join("app-2new/s-b3-x-working/dep-graph.bin"));
        (b, debug, gone, kept, pins)
    }

    /// **Part of a build directory is offered: the workspace's old copies, and nothing of the
    /// newest build** (SKEIN-1609). cargo writes a workspace crate under a new hash whenever it is
    /// built another way and never deletes the old one, so `deps/` and `incremental/` grow with
    /// every build. The item is `target/debug`, kind `old build copies`, its `parts` the old
    /// hash's files, the old incremental directory and the older session of the newer one with its
    /// lock. A registry crate's older copy stays (its
    /// copies differ by features, each still used), as do the newest session, the session being
    /// written and the newest build. The box's settings are not shown it.
    ///
    /// What would make it fail: old copies of every crate (serde's goes); the newest session not
    /// kept, or a working one listed; the item on the settings' list too. Watched: with the
    /// workspace filter dropped, the newest session not kept, or the `-working` filter dropped,
    /// each in turn, this failed.
    #[test]
    fn a_builds_old_copies_are_offered_without_its_newest_build() {
        let _lock = env_lock();
        let dir = tempdir();
        let (_b, debug, gone, _kept, _pins) = two_builds(&dir);
        let offered = box_cleanables_with_parts("web-main", &BoxProcesses::default()).unwrap();
        let part = offered
            .iter()
            .find(|c| c.kind == OLD_BUILD_COPIES_KIND)
            .unwrap_or_else(|| panic!("no old build copies offered: {offered:?}"));
        assert_eq!(part.path, debug.display().to_string());
        assert_eq!(part.shown, "web-main/tree/target/debug");
        let want: Vec<String> = gone.iter().map(|p| p.display().to_string()).collect();
        assert_eq!(part.parts, want, "the wrong parts");
        assert!(part.bytes >= 4 * 8192, "{part:?}");
        assert!(
            box_cleanables("web-main", &BoxProcesses::default())
                .unwrap()
                .iter()
                .all(|c| c.kind != OLD_BUILD_COPIES_KIND),
            "the box's settings list old build copies beside the whole directory"
        );
    }

    /// **A framework's build cache is found by its kind under a worktree, and only where the
    /// checkout's git says it is output; browsers a test pinned inside one are never offered**
    /// (SKEIN-1507). A linked worktree under the checkout's `.worktrees/` holds one of each
    /// cache by name (`.next`, `.turbo`, `.parcel-cache`, `dist`, and a `target` with no cargo
    /// marker), all ignored by the checkout's `.gitignore`. Beside them, a `dist` the checkout
    /// tracks, a `dist` outside every checkout, and two `node_modules` that hold a test's
    /// browsers (`PLAYWRIGHT_BROWSERS_PATH=0`'s `.local-browsers`, and a `.cache/ms-playwright`
    /// a CI setup points it at) are not offered. A plain ignored `node_modules` is, so the walk
    /// reached that far.
    ///
    /// What would make it fail: [`BUILD_CACHE_NAMES`] emptied (none of the five is offered); a
    /// cache found by name offered outside a checkout as a marked build is (`~/dist` is offered);
    /// [`holds_pinned_browsers`] answering false (both browser-holding `node_modules` are).
    #[test]
    fn framework_build_caches_are_found_by_kind_and_pinned_browsers_are_not() {
        let _lock = env_lock();
        let dir = tempdir();
        let base: &Path = dir.as_ref();
        let root = base.join("fleet");
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &root);
        pins.set("SKEIN_HOME", base.join("skein"));
        let b = root.join("web-main");
        let tree = b.join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(
            tree.join(".gitignore"),
            ".next/\n.turbo/\n.parcel-cache/\ndist/\ntarget/\nnode_modules/\n.worktrees/\n",
        )
        .unwrap();
        put(&tree.join("docs/dist/index.html"));
        git(&tree, &["init", "-q"]);
        git(&tree, &["add", ".gitignore"]);
        git(&tree, &["add", "-f", "docs/dist/index.html"]);
        git(&tree, &["commit", "-q", "-m", "fixture"]);
        git(
            &tree,
            &["worktree", "add", "-q", ".worktrees/a", "-b", "lane/a"],
        );
        let lane = tree.join(".worktrees/a");
        put(&lane.join("apps/web/.next/cache/webpack/x.pack"));
        put(&lane.join(".turbo/cache/x"));
        put(&lane.join(".parcel-cache/x"));
        put(&lane.join("packages/ui/dist/index.js"));
        put(&lane.join("java/target/classes/X.class"));
        put(&lane.join("node_modules/left-pad/index.js"));
        put(&lane.join("e2e/node_modules/playwright-core/.local-browsers/chromium-1140/chrome"));
        put(&lane.join("ci/node_modules/.cache/ms-playwright/chromium-1140/chrome"));
        put(&b.join("home/dist/notes.txt"));

        let mut offered: Vec<String> = box_cleanables("web-main", &BoxProcesses::default())
            .unwrap()
            .into_iter()
            .map(|c| c.shown)
            .collect();
        offered.sort();
        assert_eq!(
            offered,
            vec![
                "web-main/tree/.worktrees/a/.parcel-cache".to_string(),
                "web-main/tree/.worktrees/a/.turbo".to_string(),
                "web-main/tree/.worktrees/a/apps/web/.next".to_string(),
                "web-main/tree/.worktrees/a/java/target".to_string(),
                "web-main/tree/.worktrees/a/node_modules".to_string(),
                "web-main/tree/.worktrees/a/packages/ui/dist".to_string(),
            ],
            "the wrong caches were offered"
        );
    }

    /// **No Node install is offered, wherever it is, and no browsers, even the box's own**
    /// (SKEIN-1609). Node unpacked by nvm and npm's global prefix (where `npm install -g` puts the
    /// tools a box runs) are each a `lib/node_modules` beside a `bin`; removing one broke a box's
    /// CI with exit 127. `~/.cache/ms-playwright` holding only the box's own download is not
    /// fetched again by any build or test. A project's `node_modules` is still offered, so the
    /// walk ran.
    ///
    /// What would make it fail: `is_node_install` dropped (both installs are offered), or
    /// ms-playwright off [`NEVER_OFFERED`]. Watched: with `is_node_install` always false, and with [`NEVER_OFFERED`] emptied, each in turn, this failed.
    #[test]
    fn no_node_install_and_no_browsers_are_offered() {
        let _lock = env_lock();
        let dir = tempdir();
        let base: &Path = dir.as_ref();
        let root = base.join("fleet");
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &root);
        pins.set("SKEIN_HOME", base.join("skein"));
        let home = root.join("web-main/home");
        put(&home.join(".nvm/versions/node/v22.11.0/bin/node"));
        put(&home.join(".nvm/versions/node/v22.11.0/lib/node_modules/npm/index.js"));
        put(&home.join(".npm-global/bin/claude"));
        put(&home.join(".npm-global/lib/node_modules/@anthropic-ai/claude-code/cli.js"));
        put(&home.join(".cache/ms-playwright/chromium-1140/chrome-linux/chrome"));
        put(&root.join("web-main/tree/web/lib/node_modules/left-pad/index.js"));
        put(&root.join("web-main/vartmp/lane/node_modules/left-pad/index.js"));
        let offered: Vec<String> = box_cleanables("web-main", &BoxProcesses::default())
            .unwrap()
            .into_iter()
            .map(|c| c.shown)
            .collect();
        assert_eq!(
            offered,
            vec![
                "web-main/tree/web/lib/node_modules".to_string(),
                "web-main/vartmp/lane/node_modules".to_string(),
            ],
            "a Node install or the browsers were offered"
        );
    }

    /// **An item holding a queued or running skein-job's working directory is in use**, named as
    /// the job (SKEIN-1609): removing it pulls the directory out from under a command the box has
    /// queued. The job's directory is spelled as the box spells it and looked up through its
    /// wrapper's root. A finished job, and a job whose pid is not one of this box's processes,
    /// hold nothing.
    ///
    /// What would make it fail: the queue not read (`tree/app` is not held), a finished job or
    /// another box's pid counted. Watched: with `job_holders` not called, with every state counted, and with the pid check dropped, each in turn, this failed.
    #[test]
    fn an_item_holding_a_queued_jobs_directory_is_in_use() {
        let f = FakeProc::new();
        let app = f.item("tree/app");
        let lane = f.item("vartmp/lane");
        let done = f.item("vartmp/done");
        let elsewhere = f.item("vartmp/elsewhere");
        f.process(4242, IN_BOX, "/usr/bin/python3", "/home/agent", &[]);
        f.process(5151, "/skein/other-main/box", "/usr/bin/python3", "/", &[]);
        let job = |pid: u32, cwd: &str, state: &str| crate::jobs::Job {
            id: format!("j-{pid}-{state}"),
            box_name: "web-main".into(),
            command: "cargo test".into(),
            cwd: cwd.into(),
            pid,
            state: state.into(),
            ..Default::default()
        };
        let jobs = vec![
            job(
                4242,
                &format!("{}/tree/app/crates/x", f.box_dir.display()),
                "waiting",
            ),
            job(4242, "/var/tmp/lane", "granted"),
            job(4242, "/var/tmp/done", "done"),
            job(5151, "/var/tmp/elsewhere", "waiting"),
        ];
        let held = box_processes_under(&f.proc)
            .with_jobs(jobs)
            .holders("web-main", &[&app, &lane, &done, &elsewhere]);
        assert_eq!(
            held.by.into_iter().collect::<Vec<_>>(),
            vec![
                (
                    app.clone(),
                    "a skein-job waiting to run in it (cargo test)".to_string()
                ),
                (
                    lane.clone(),
                    "a skein-job running in it (cargo test)".to_string()
                ),
            ]
        );
    }

    /// **Browsers a box put elsewhere by a variable are never offered** (SKEIN-1861): one of the
    /// box's processes carries `PLAYWRIGHT_BROWSERS_PATH` naming a directory inside an otherwise
    /// cleanable `node_modules`, spelled as the box spells it (`/var/tmp/…`), and that
    /// `node_modules` is not offered. The same `node_modules` with no process naming it is, so the
    /// variable is what keeps it; another box's process naming a second one keeps nothing.
    ///
    /// What would make it fail: the variables not read ([`BoxProcesses::browser_dirs`] empty, or
    /// [`BROWSER_DIR_VARS`] without Playwright's), only the directory itself matched and not the
    /// item above it, or another box's processes read. Watched: with Playwright's variable renamed
    /// in [`BROWSER_DIR_VARS`], with the ancestors cut to the directory itself, and with every
    /// box's pids read, each in turn, this failed.
    #[test]
    fn an_item_holding_browsers_a_variable_names_is_not_offered() {
        let _lock = env_lock();
        let f = FakeProc::new();
        let skein = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", f.box_dir.parent().unwrap());
        pins.set("SKEIN_HOME", &skein);
        put(&f.box_dir.join("vartmp/e2e/node_modules/left-pad/index.js"));
        put(&f
            .box_dir
            .join("vartmp/e2e/node_modules/.pw/chromium-1140/chrome"));
        put(&f.box_dir.join("vartmp/web/node_modules/left-pad/index.js"));
        put(&f
            .box_dir
            .join("vartmp/web/node_modules/.pw/chromium-1140/chrome"));
        f.process(4242, IN_BOX, "/usr/bin/node", "/var/tmp/e2e", &[]);
        f.environ(
            4242,
            &[
                "PLAYWRIGHT_BROWSERS_PATH=/var/tmp/e2e/node_modules/.pw",
                "HOME=/home/agent",
            ],
        );
        f.process(5151, "/skein/other-main/box", "/usr/bin/node", "/", &[]);
        f.environ(
            5151,
            &["PLAYWRIGHT_BROWSERS_PATH=/var/tmp/web/node_modules/.pw"],
        );
        let offered = |procs: &BoxProcesses| -> Vec<String> {
            box_cleanables("web-main", procs)
                .unwrap()
                .into_iter()
                .map(|c| c.shown)
                .collect()
        };
        assert_eq!(
            offered(&BoxProcesses::default()),
            vec![
                "web-main/vartmp/e2e/node_modules".to_string(),
                "web-main/vartmp/web/node_modules".to_string(),
            ],
            "with no process naming them, both node_modules are offered"
        );
        assert_eq!(
            offered(&box_processes_under(&f.proc)),
            vec!["web-main/vartmp/web/node_modules".to_string()],
            "the node_modules holding the browsers PLAYWRIGHT_BROWSERS_PATH names was offered"
        );
    }

    /// **One of the box's own processes skein may not read is named, not read as holding
    /// nothing; one that ended, or one of the box's containers, is passed over** (SKEIN-1899).
    /// Listing pid 4242's `fd` is EACCES (mode 000), as for a process this reader may not look
    /// into, and so is reading its environment; pid 4244 is listed and then gone (ENOENT); pid
    /// 5005, a container's, is refused too, and runs as another user, which skein never can read.
    ///
    /// What would make it fail: `process_paths` skipping a refused read (`unreadable` empty), a
    /// refusal for a process that ended (4244 named), or containers held to it (5005 named).
    /// Watched: with `refused` made `false`, the first assertion failed with `""`; with the
    /// container check dropped from `holders`, the last failed with `a process (pid 5005)`.
    #[test]
    fn a_box_process_skein_may_not_read_is_named_not_cleared() {
        use std::os::unix::fs::PermissionsExt;
        struct Locked(Vec<PathBuf>);
        impl Drop for Locked {
            fn drop(&mut self) {
                for p in &self.0 {
                    let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
                }
            }
        }
        let f = FakeProc::new();
        let modules = f.item("tree/web/node_modules");
        let free = f.item("home/.cache/pip");
        f.process(
            4243,
            IN_BOX,
            "/usr/bin/node",
            &format!("{modules}/.bin"),
            &[],
        );
        f.process(4242, IN_BOX, "/usr/sbin/sshd", "/", &[]);
        f.started(4242, 1, "sshd", &["sshd"]);
        f.environ(4242, &["HOME=/root"]);
        f.process(4244, IN_BOX, "/usr/bin/bash", "/", &[]);
        f.process(
            5005,
            "/skein/containers/web-main/abc",
            "/usr/bin/postgres",
            "/",
            &[],
        );
        let lock = |p: PathBuf| {
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
            p
        };
        let sshd = Locked(vec![
            lock(f.proc.join("4242/fd")),
            lock(f.proc.join("4242/environ")),
        ]);
        let _container = Locked(vec![lock(f.proc.join("5005/fd"))]);
        assert!(
            std::fs::read_dir(f.proc.join("4242/fd")).is_err(),
            "a directory of mode 000 was listed: this test cannot run as root, which reads anything"
        );
        let table = box_processes_under(&f.proc);
        std::fs::remove_dir_all(f.proc.join("4244")).unwrap();

        let held = table.holders("web-main", &[modules.as_str(), free.as_str()]);
        assert_eq!(held.unreadable, "sshd (pid 4242)", "{held:?}");
        assert_eq!(
            held.by.keys().collect::<Vec<_>>(),
            vec![&modules],
            "{held:?}"
        );
        assert_eq!(table.sessions("web-main").unreadable, "sshd (pid 4242)");

        // The same table once pid 4242 has ended too: the vanished pids and the container name
        // nothing.
        drop(sshd);
        std::fs::remove_dir_all(f.proc.join("4242")).unwrap();
        let held = table.holders("web-main", &[modules.as_str(), free.as_str()]);
        assert_eq!(held.unreadable, "", "{held:?}");
        assert_eq!(table.sessions("web-main").unreadable, "");
    }

    /// **Only skein's own terminal on a box is told to the box as one** (SKEIN-2045): the `tmux`
    /// client whose parent is outside every box. Not a `tmux` the box started, one left to pid 1,
    /// another program from outside that names itself `tmux: client`, or a client skein itself
    /// may not read.
    ///
    /// What would make it fail: a process taken for a terminal by its `comm`, by its program
    /// alone, or by its parent alone. Watched: with the program, the parent's cgroup and
    /// `process_paths` all left unasked, 4246, 4243 and 4247 were listed too.
    #[test]
    fn only_skeins_own_terminal_is_told_to_the_box_as_one() {
        use std::os::unix::fs::PermissionsExt;
        let f = FakeProc::new();
        let programs = tempdir();
        let program = |n: &str| {
            let at = programs.join(n);
            std::fs::write(&at, n).unwrap();
            at
        };
        let (tmux, cargo) = (program("tmux"), program("cargo"));
        let (tmux, cargo) = (tmux.display().to_string(), cargo.display().to_string());
        let start = |pid: u32, ppid: u32, exe: &str, comm: &str| {
            f.process(pid, IN_BOX, exe, "/", &[]);
            f.started(pid, ppid, comm, &[]);
        };
        f.process(20, "/docker/abc", "/boxes/.skein/skein-server", "/", &[]);
        f.process(1, "/docker/abc", "/usr/bin/tini", "/", &[]);
        start(4240, 1, "/usr/bin/bash", "bash");
        start(4242, 20, &tmux, "tmux: client");
        start(4243, 4240, &tmux, "tmux: client");
        start(4244, 1, &tmux, "tmux: server");
        start(4246, 20, &cargo, "tmux: client");
        start(4247, 20, &tmux, "tmux: client");
        let fds = f.proc.join("4247/fd");
        std::fs::set_permissions(&fds, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert!(
            std::fs::read_dir(&fds).is_err(),
            "a directory of mode 000 was listed: this test cannot run as root, which reads anything"
        );
        let got = box_processes_under(&f.proc).terminals_of("web-main", Path::new(&tmux));
        std::fs::set_permissions(&fds, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            got,
            vec![Terminal {
                pid: 4242,
                started: 4_242_000,
                comm: "tmux: client".into()
            }]
        );
    }

    /// **The sessions a box runs are read from its processes' environments** (SKEIN-1814): every
    /// process the agent's CLI starts carries `CLAUDE_CODE_SESSION_ID`, and a session that
    /// carries it is running, named with the first process found carrying it. Another box's
    /// process, and a value that is not a plain name, say nothing.
    ///
    /// What would make it fail: `environ` not read, or the key matched loosely
    /// (`XCLAUDE_CODE_SESSION_ID`); another box's pids read. Watched: with `strip_prefix(KEY)`
    /// made to look for `CLAUDE_SESSION_ID=`, the map came back empty and this failed.
    #[test]
    fn the_sessions_a_box_runs_are_read_from_its_processes() {
        let f = FakeProc::new();
        f.process(4242, IN_BOX, "/usr/bin/python3", "/home/agent", &[]);
        f.started(4242, 1, "python3", &["python3"]);
        f.environ(
            4242,
            &["HOME=/home/agent", "CLAUDE_CODE_SESSION_ID=live-session"],
        );
        f.process(4243, IN_BOX, "/usr/bin/bash", "/home/agent", &[]);
        f.environ(4243, &["XCLAUDE_CODE_SESSION_ID=not-a-session"]);
        f.process(4244, IN_BOX, "/usr/bin/bash", "/home/agent", &[]);
        f.environ(4244, &["CLAUDE_CODE_SESSION_ID=../escape"]);
        f.process(5151, "/skein/other-main/box", "/usr/bin/bash", "/", &[]);
        f.environ(5151, &["CLAUDE_CODE_SESSION_ID=other-boxs-session"]);
        let got = box_processes_under(&f.proc).sessions("web-main");
        assert_eq!(
            got.by.into_iter().collect::<Vec<_>>(),
            vec![("live-session".to_string(), "python3 (pid 4242)".to_string())]
        );
    }

    /// **A box's process table is read as the idle test needs it** (SKEIN-1654): each process
    /// with its parent and arguments, a job's and a container's marked as apart from the box's
    /// own, and no other box's.
    ///
    /// What would make it fail: reading the parent from a fixed field of `stat` (a `comm` with a
    /// space in it shifts every field: the tmux server's is `tmux: server`, and the agent's shell
    /// would then have no parent the test knows); splitting `cmdline` on spaces (`--name` and the
    /// box would be one argument and no agent found); marking the leaf as apart (every process
    /// would hold a restart back) or a job's cgroup as the box's own (a granted job the agent
    /// started would read as a watcher); or listing another box's processes.
    #[test]
    fn the_process_table_gives_each_process_its_parent_arguments_and_cgroup() {
        let f = FakeProc::new();
        let cwd = "/boxes/web-main/tree";
        for (pid, cgroup) in [
            (10, "/skein/web-main/box"),
            (12, "/skein/web-main/box"),
            (13, "/skein/web-main/box"),
            (40, "/skein/web-main/job-j-1"),
            (50, "/skein/containers/web-main/abc"),
            (60, "/skein/web-main"),
            (70, "/skein/web-other/box"),
        ] {
            f.process(pid, cgroup, "/usr/bin/x", cwd, &[]);
        }
        f.started(10, 1, "tmux: server", &["/usr/bin/tmux", "-S", "s.sock"]);
        f.started(12, 10, "bash", &["bash", "-c", "claude --name 'web-main'"]);
        f.started(13, 12, "claude", &["claude", "--name", "web-main"]);
        f.started(40, 13, "cargo", &["cargo", "test"]);
        f.started(50, 1, "postgres", &["postgres"]);
        f.started(60, 1, "sleep", &["sleep", "9"]);
        f.started(70, 1, "node", &["node"]);
        let mut table = box_processes_under(&f.proc).table("web-main");
        table.sort_by_key(|p| p.pid);
        let row = |pid: u32| table.iter().find(|p| p.pid == pid).cloned().unwrap();
        assert_eq!(
            table.iter().map(|p| p.pid).collect::<Vec<_>>(),
            [10, 12, 13, 40, 50, 60]
        );
        assert_eq!((row(10).ppid, row(10).comm.as_str()), (1, "tmux: server"));
        assert_eq!(row(12).ppid, 10);
        assert_eq!(row(13).args, ["claude", "--name", "web-main"]);
        assert_eq!(
            table.iter().map(|p| p.apart).collect::<Vec<_>>(),
            [false, false, false, true, true, false]
        );
        // The whole reading: the session and the agent are the agent's, the job and the
        // container are not, and neither is the process that left the tree.
        assert_eq!(
            crate::fleet::idle::others("web-main", 10, &table),
            Ok(vec![
                "cargo (pid 40)".to_string(),
                "postgres (pid 50)".to_string(),
                "sleep (pid 60)".to_string(),
            ])
        );
    }
}

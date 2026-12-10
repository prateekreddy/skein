//! What in one box can be made again — build output, download caches, the scratchpads of ended
//! sessions — how big it is, and the one place skein removes it, when the person asks (SKEIN-1341).
//!
//! `disk.rs` beside this reports and offers and never deletes, and that stays true. This is the
//! other half the owner asked for on 2026-10-26: a per-box clean behind a confirmation that names
//! every path and its size. So the rules here are about what may never be on that list:
//!
//!   * **Build output and scratchpads only from a stopped box.** A running box may be using them —
//!     a build in its target directory, the scratchpad of a session that is still going.
//!     [`clean_box`] refuses them unless the board's own liveness sweep says the box is stopped,
//!     and "cannot tell" is a refusal too. Download caches may be cleaned from a running box (the
//!     owner's answer, 2026-10-26): the tool downloads again what it needs.
//!   * **Nothing a symlink leads to.** The walks read `symlink_metadata` and never descend through
//!     a link, so `~/shared` (a link into the repo's store) and anything else a box linked in is
//!     neither measured nor offered. Every candidate is also checked to be on the box directory's
//!     own device and under it.
//!   * **No work in a checkout.** A build directory inside a git checkout is offered only when git
//!     says the path is ignored, which is false for a tracked path and for untracked work.
//!   * **No conversation.** Scratchpads are offered, transcripts never; and the scratchpad of the
//!     conversation a restart would continue is kept.
//!   * **What is removed is what was shown.** The clean takes the paths the person confirmed and
//!     removes only those that are still on a list worked out again at that moment.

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
/// `volume::plan` counts these as a box's tool caches; a clean offers them less [`NEVER_OFFERED`].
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

/// Where a box installs a tool for itself (the box guide: "for example in `~/opt/node-22.11.0`").
/// Nothing under it is offered: a hand-installed Node's `lib/node_modules` is the tool, not a
/// build's output, and removing it broke the box's local CI with exit 127.
const INSTALLED_TOOLS: &str = "opt";

/// Everything in box `name` that [`clean_box`] would remove, biggest first.
///
/// Reading only; a running box is measured like any other, so the person can see what a clean
/// would free before deciding to stop it.
pub fn box_cleanables(name: &str) -> Result<Vec<Cleanable>, String> {
    if !crate::util::valid_name(name) {
        return Err(format!("{name:?} is not a box name"));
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
    for d in exempt_ci_dirs(name) {
        let path = std::path::PathBuf::from(&d.path);
        if !inside_a_checkout_and_kept(&box_dir, &path) {
            found.push((path, CI_OUTPUT_KIND));
        }
    }
    found.extend(
        ended_scratchpads(&box_dir, &home, dev)
            .into_iter()
            .map(|p| (p, "scratchpad")),
    );
    let mut skip: Vec<std::path::PathBuf> = found.iter().map(|(p, _)| p.clone()).collect();
    skip.push(home.join(INSTALLED_TOOLS));
    skip.extend(NEVER_OFFERED.iter().map(|rel| home.join(rel)));
    let mut builds = Vec::new();
    for top in ["home", "tree", "vartmp"] {
        build_dirs(&box_dir.join(top), dev, BUILD_DEPTH, &skip, &mut builds);
    }
    for build in builds {
        if !inside_a_checkout_and_kept(&box_dir, &build) {
            found.push((build, "build output"));
        }
    }

    let mut out: Vec<Cleanable> = found
        .into_iter()
        .map(|(path, kind)| Cleanable {
            shown: shown(&box_dir, &path),
            bytes: freed_bytes(&path, Some(dev)),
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

/// A `st_dev` as the kernel's (major, minor), decoded the way glibc's `major` and `minor` do.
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
/// **What cannot be read is skipped**: a process that ended between the listing and the read, or
/// one this reader may not look into, is a process that holds nothing.
#[derive(Debug, Clone, Default)]
pub struct BoxProcesses {
    proc_root: std::path::PathBuf,
    /// Each box's pids.
    by_box: std::collections::HashMap<String, Vec<String>>,
    /// The skein-jobs waiting or running, from the queue: what [`Self::holders`] holds an item
    /// for when it contains the job's working directory (SKEIN-1609).
    jobs: Vec<crate::jobs::Job>,
}

/// [`BoxProcesses`] read from this machine's `/proc`, with the job queue.
pub fn box_processes() -> BoxProcesses {
    box_processes_under(Path::new("/proc"))
        .with_jobs(crate::jobs::read_queue(&crate::jobs::queue_path()).jobs)
}

/// [`BoxProcesses`] over the process table at `proc_root`.
pub(crate) fn box_processes_under(proc_root: &Path) -> BoxProcesses {
    let mut by_box: std::collections::HashMap<String, Vec<String>> = Default::default();
    for entry in std::fs::read_dir(proc_root).into_iter().flatten().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
            .map(str::to_string)
        else {
            continue;
        };
        let Some(name) = std::fs::read_to_string(proc_root.join(&pid).join("cgroup"))
            .ok()
            .and_then(|t| box_of_cgroup(&t))
        else {
            continue;
        };
        by_box.entry(name).or_default().push(pid);
    }
    BoxProcesses {
        proc_root: proc_root.to_path_buf(),
        by_box,
        jobs: Vec::new(),
    }
}

/// The box a `/proc/<pid>/cgroup` puts its process in, by its cgroup v2 line (`0::<path>`), or
/// `None` for a process in no box's cgroup. The paths are [`box_cgroup`]'s and
/// [`box_container_cgroup`]'s, below the cgroup file system's mount.
fn box_of_cgroup(text: &str) -> Option<String> {
    const MOUNT: &str = "/sys/fs/cgroup";
    let path = text.lines().find_map(|l| l.strip_prefix("0::"))?.trim();
    let first = |rest: &str| -> Option<String> {
        let name = rest.split('/').next()?;
        crate::util::valid_name(name).then(|| name.to_string())
    };
    let containers = box_container_cgroup("");
    if let Some(rest) = containers
        .strip_prefix(MOUNT)
        .and_then(|c| path.strip_prefix(c))
    {
        return first(rest);
    }
    let boxes = box_cgroup("");
    let rest = path.strip_prefix(boxes.strip_prefix(MOUNT)?)?;
    let parent = containers.strip_prefix(&boxes)?.trim_end_matches('/');
    first(rest).filter(|name| name != parent)
}

/// Items by their last name, each with its (device, inode): what [`BoxProcesses::in_use`] looks
/// an ancestor up in.
type ByLastName<'a> = std::collections::HashMap<std::ffi::OsString, Vec<((u64, u64), &'a str)>>;

impl BoxProcesses {
    /// The same table, with `jobs` as the queue's jobs.
    pub(crate) fn with_jobs(mut self, jobs: Vec<crate::jobs::Job>) -> BoxProcesses {
        self.jobs = jobs;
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
        let own = box_cgroup(name);
        let own = own.strip_prefix("/sys/fs/cgroup").unwrap_or(&own);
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
        self.holders(name, items).into_keys().collect()
    }

    /// [`Self::in_use`], with what holds each item: the first of the box's processes found using
    /// it, as `cargo (pid 1234)` from its `comm`, or `a process (pid 1234)` when that cannot be
    /// read or is not plain characters (SKEIN-1475). The words `skein-mcp`'s `holders()` gives inside the box.
    pub fn holders(
        &self,
        name: &str,
        items: &[&str],
    ) -> std::collections::BTreeMap<String, String> {
        use std::os::unix::fs::MetadataExt;
        let mut out = std::collections::BTreeMap::new();
        let Some(pids) = self.by_box.get(name) else {
            return out;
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
            return out;
        }
        out = self.job_holders(name, &wanted);
        let mut seen: std::collections::HashMap<(String, String), (u64, u64)> = Default::default();
        for pid in pids {
            let at = self.proc_root.join(pid);
            // Processes in one mount namespace see every path the same way; one whose namespace
            // cannot be read is asked about on its own.
            let mnt = std::fs::read_link(at.join("ns/mnt"))
                .map(|l| l.to_string_lossy().into_owned())
                .unwrap_or_else(|_| format!("pid {pid}"));
            let root = at.join("root");
            for raw in &process_paths(&at) {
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
                        out.entry(item.to_string()).or_insert_with(|| {
                            let comm = std::fs::read_to_string(at.join("comm")).unwrap_or_default();
                            // A box names its own processes: only plain characters are said.
                            let c = comm.trim_end_matches('\n');
                            let plain = c
                                .chars()
                                .all(|ch| ch.is_ascii_alphanumeric() || "._+-".contains(ch));
                            match c {
                                c if !c.is_empty() && plain => format!("{c} (pid {pid})"),
                                _ => format!("a process (pid {pid})"),
                            }
                        });
                        break;
                    }
                }
            }
        }
        out
    }
}

/// What [`clean_box`] did: what it removed and freed, and what it could not remove and why.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Cleaned {
    pub removed: Vec<String>,
    /// What the clean freed, measured (SKEIN-1609): the filesystem's free space after the removals
    /// less before, by `statvfs`, and never more than the removed items held. Not the sizes the
    /// list gave them, which a box saw as "0.1G" for a `node_modules` whose removal freed 1M. Other
    /// work writing to the same disk meanwhile makes it read low, never high. 0 when free space
    /// could not be read.
    pub freed: u64,
    /// What the list said the removed items would free, the figure `freed` used to be.
    pub listed: u64,
    pub failed: Vec<(String, String)>,
}

/// The free bytes on the filesystem holding `dir`, read after `syncfs` so that a filesystem which
/// frees a removed file's blocks in the background (XFS, btrfs) has counted them.
pub(crate) fn free_bytes_at(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: a NUL-terminated path and flags; the descriptor is closed below.
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd >= 0 {
        // SAFETY: a live descriptor this function opened, closed once.
        unsafe {
            libc::syncfs(fd);
            libc::close(fd);
        }
    }
    // SAFETY: an all-zero `statvfs` is a valid value to be overwritten.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a NUL-terminated path and a buffer of the right type.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    Some((st.f_bfree as u64).saturating_mul(st.f_frsize as u64))
}

/// What a clean freed, from the free space `before` and `after` it and the most it could have
/// freed (`held`, every removed item's allocated bytes before it went): see [`Cleaned::freed`].
fn measured(before: Option<u64>, after: Option<u64>, held: u64) -> u64 {
    match (before, after) {
        (Some(b), Some(a)) => a.saturating_sub(b).min(held),
        _ => 0,
    }
}

/// Remove `paths` from box `name`, when the box is stopped and every one of them is still on
/// [`box_cleanables_with_parts`]' list.
pub fn clean_box(name: &str, paths: &[String]) -> Result<Cleaned, String> {
    let running = crate::fleet::fleet_liveness().get(name).copied();
    clean_box_given(name, paths, running)
}

/// [`clean_box`] with the liveness answer passed in, so each refusal can be tested on a machine
/// with no fleet.
pub(crate) fn clean_box_given(
    name: &str,
    paths: &[String],
    running: Option<bool>,
) -> Result<Cleaned, String> {
    let box_dir = Path::new(&fleet_root()).join(name);
    clean_box_between(name, paths, running, &|| {}, &|| free_bytes_at(&box_dir))
}

/// [`clean_box_given`] with `between` run after the last check and before each removal: the
/// window a running box could use to swap a directory in the path for a link. Tests put a swap
/// there; production passes nothing.
///
/// `free` reads the free space on the box's filesystem, before the first removal and after the
/// last, which is what [`Cleaned::freed`] is measured from; tests pass their own.
fn clean_box_between(
    name: &str,
    paths: &[String],
    running: Option<bool>,
    between: &dyn Fn(),
    free: &dyn Fn() -> Option<u64>,
) -> Result<Cleaned, String> {
    if paths.is_empty() {
        return Err("nothing was chosen to remove".to_string());
    }
    let now = box_cleanables_with_parts(name)?;
    let stale: Vec<&String> = paths
        .iter()
        .filter(|p| !now.iter().any(|c| &c.path == *p))
        .collect();
    if !stale.is_empty() {
        return Err(format!(
            "{name} changed since you looked, so skein removed nothing. Open its settings again \
             to see what can be cleaned now. (No longer on the list: {})",
            stale
                .iter()
                .map(|p| p.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    // The owner's answer (2026-10-26): a download cache may be cleaned while the box runs, since
    // the tool downloads it again; build output and scratchpads need the box stopped, since a
    // build or a session may be using them right now.
    let needs_stop = now
        .iter()
        .any(|c| paths.contains(&c.path) && c.kind != "download cache");
    if needs_stop {
        match running {
            Some(false) => {}
            Some(true) => {
                return Err(format!(
                    "{name} is running, so skein removed nothing. Its download caches can be \
                     cleaned now; build output and scratchpads need it stopped. Stop it, then \
                     clean again."
                ))
            }
            None => {
                return Err(format!(
                    "skein cannot tell whether {name} is running, so it removed nothing. Its \
                     download caches can be cleaned anyway; for build output and scratchpads, try \
                     again in a moment."
                ))
            }
        }
    }
    let box_dir = Path::new(&fleet_root()).join(name);
    let dev = {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(&box_dir)
            .map(|m| m.dev())
            .map_err(|e| format!("{name} has no directory in this fleet ({e})"))?
    };
    let mut done = Cleaned::default();
    let mut held = 0u64;
    let before = free();
    for c in now.iter().filter(|c| paths.contains(&c.path)) {
        // Part of a build directory chosen whole as well: the whole one, bigger, went first.
        if done
            .removed
            .iter()
            .any(|r| Path::new(&c.path).starts_with(r))
        {
            continue;
        }
        // Again, at the moment of removal: a link put into the chain since the list was made
        // must not lead the removal out of this box.
        if !real_all_the_way(&box_dir, Path::new(&c.path), dev) {
            done.failed.push((
                c.path.clone(),
                "part of this path is now a link, so skein left it alone".to_string(),
            ));
            continue;
        }
        between();
        let removed = match c.kind {
            OLD_BUILD_COPIES_KIND => c.parts.iter().try_for_each(|part| {
                let part = Path::new(part);
                held += tree_bytes(part, Some(dev));
                remove_part_without_following(&box_dir, part, dev)
            }),
            _ => {
                held += tree_bytes(Path::new(&c.path), Some(dev));
                remove_without_following(&box_dir, Path::new(&c.path), dev)
            }
        };
        match removed {
            Ok(()) => {
                done.removed.push(c.path.clone());
                done.listed += c.bytes;
            }
            Err(e) => done.failed.push((c.path.clone(), e.to_string())),
        }
    }
    done.freed = measured(before, free(), held);
    Ok(done)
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
/// elsewhere, so its boxes keep their own caches.
///
/// Reading only. Its size is counted toward the repo and toward no box, because it is on the
/// store's disk and outside every box's directory, which is all a box's allowance measures.
pub fn repo_cache(id: &str) -> Result<Option<RepoCache>, String> {
    repo_cache_given(id, &crate::fleet::fleet_liveness())
}

/// [`repo_cache`] with the liveness answer passed in.
fn repo_cache_given(
    id: &str,
    liveness: &std::collections::HashMap<String, bool>,
) -> Result<Option<RepoCache>, String> {
    let repo = crate::repos::load_repos()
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
                    });
                }
            }
        }
    }
    items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
    let (mut running, mut unknown) = (Vec::new(), Vec::new());
    for name in boxes_of_repo(id) {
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
pub(super) fn boxes_of_repo(id: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(fleet_root()) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| crate::util::valid_name(n))
        .filter(|n| crate::repos::repo_for_box(n).is_some_and(|r| r.id == id))
        .collect();
    out.sort();
    out
}

/// Remove `paths` from repo `id`'s shared download cache, when none of its boxes is running and
/// every one of them is still on [`repo_cache`]'s list.
///
/// **Only with every box of the repo stopped**, which is the stricter of the two rules the item
/// allowed. A box's own download cache may go while it runs, since only that box reads it; this
/// one is read by every box of the repo, a removal does not take cargo's lock, and a build in a
/// sibling may be compiling out of `cargo/registry/src` at that moment.
pub fn clean_repo_cache(id: &str, paths: &[String]) -> Result<Cleaned, String> {
    clean_repo_cache_given(id, paths, &crate::fleet::fleet_liveness())
}

/// [`clean_repo_cache`] with the liveness answer passed in, so each refusal can be tested on a
/// machine with no fleet.
pub(crate) fn clean_repo_cache_given(
    id: &str,
    paths: &[String],
    liveness: &std::collections::HashMap<String, bool>,
) -> Result<Cleaned, String> {
    if paths.is_empty() {
        return Err("nothing was chosen to remove".to_string());
    }
    let Some(now) = repo_cache_given(id, liveness)? else {
        return Err(format!(
            "{id} has no shared download cache: its store is kept elsewhere, so its boxes keep \
             their own. Clean them in each box's settings."
        ));
    };
    let stale: Vec<&String> = paths
        .iter()
        .filter(|p| !now.items.iter().any(|c| &c.path == *p))
        .collect();
    if !stale.is_empty() {
        return Err(format!(
            "{id}'s download cache changed since you looked, so skein removed nothing. Open the \
             repo again to see what can be cleaned now."
        ));
    }
    if !now.running.is_empty() {
        return Err(format!(
            "skein removed nothing: {} {} running, and every box of {id} shares this cache. \
             Stop {}, then clean again.",
            now.running.join(", "),
            if now.running.len() == 1 { "is" } else { "are" },
            if now.running.len() == 1 { "it" } else { "them" },
        ));
    }
    if !now.unknown.is_empty() {
        return Err(format!(
            "skein cannot tell whether {} {} running, so it removed nothing. Try again in a \
             moment.",
            now.unknown.join(", "),
            if now.unknown.len() == 1 { "is" } else { "are" },
        ));
    }
    let dir = Path::new(&now.path);
    let dev = {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(dir)
            .map(|m| m.dev())
            .map_err(|e| format!("{id}'s download cache is gone ({e})"))?
    };
    let mut done = Cleaned::default();
    let mut held = 0u64;
    let before = free_bytes_at(dir);
    for c in now.items.iter().filter(|c| paths.contains(&c.path)) {
        if !real_all_the_way(dir, Path::new(&c.path), dev) {
            done.failed.push((
                c.path.clone(),
                "part of this path is now a link, so skein left it alone".to_string(),
            ));
            continue;
        }
        held += tree_bytes(Path::new(&c.path), Some(dev));
        match remove_without_following(dir, Path::new(&c.path), dev) {
            Ok(()) => {
                done.removed.push(c.path.clone());
                done.listed += c.bytes;
            }
            Err(e) => done.failed.push((c.path.clone(), e.to_string())),
        }
    }
    done.freed = measured(before, free_bytes_at(dir), held);
    Ok(done)
}

/// The shared download cache of box `name`'s repo, as [`repo_cache`] measures it, for the box's own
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
    let Some(repo) = crate::repos::repo_for_box(name) else {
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
        let (running, unknown) = others_of_box(name, liveness);
        rc.running = running;
        rc.unknown = unknown;
    }
    Ok(found)
}

/// The other boxes of box `name`'s repo that are running, and those skein cannot tell about, by
/// the rule [`clean_repo_cache`] uses. Cheap: a directory listing and a liveness map, no walk.
pub fn others_of_box(
    name: &str,
    liveness: &std::collections::HashMap<String, bool>,
) -> (Vec<String>, Vec<String>) {
    let (mut running, mut unknown) = (Vec::new(), Vec::new());
    let Some(repo) = crate::repos::repo_for_box(name) else {
        return (running, unknown);
    };
    for other in boxes_of_repo(&repo.id) {
        if other == name {
            continue;
        }
        match liveness.get(&other) {
            Some(false) => {}
            Some(true) => running.push(other),
            None => unknown.push(other),
        }
    }
    (running, unknown)
}

/// Remove the directory `path` under `box_dir` in a way that cannot follow a link anywhere in it.
///
/// Checking the path and then removing it by name is not enough once a running box may be cleaned:
/// the box can swap `~/.cache` for a link between the check and the removal, and a removal by path
/// resolves every component again and follows the link into another box. So each component is
/// opened from the one before it with `O_NOFOLLOW`, checked to be on the box's device, and the
/// leaf is removed through the held parent descriptor by [`remove_tree_at`], which never follows a
/// link either.
fn remove_without_following(box_dir: &Path, path: &Path, dev: u64) -> std::io::Result<()> {
    remove_leaf_without_following(box_dir, path, dev, false)
}

/// [`remove_without_following`] for one part of an [`OLD_BUILD_COPIES_KIND`] item, which may be a
/// plain file (`deps/libx-<hash>.rlib`) as well as a directory. Never a link, and already gone is
/// done.
fn remove_part_without_following(box_dir: &Path, path: &Path, dev: u64) -> std::io::Result<()> {
    match remove_leaf_without_following(box_dir, path, dev, true) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn remove_leaf_without_following(
    box_dir: &Path,
    path: &Path,
    dev: u64,
    files_too: bool,
) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let refused = |why: &str| std::io::Error::other(why.to_string());
    let rel = path
        .strip_prefix(box_dir)
        .map_err(|_| refused("not inside this box"))?;
    let parts: Vec<std::ffi::CString> = rel
        .components()
        .map(|c| match c {
            std::path::Component::Normal(p) => std::ffi::CString::new(p.as_bytes())
                .map_err(|_| refused("a path component holds a NUL")),
            _ => Err(refused("not a plain path")),
        })
        .collect::<Result<_, _>>()?;
    let Some((leaf, chain)) = parts.split_last() else {
        return Err(refused("refusing to remove the box directory itself"));
    };
    let top = std::ffi::CString::new(box_dir.as_os_str().as_bytes())
        .map_err(|_| refused("the box path holds a NUL"))?;
    // SAFETY: a NUL-terminated path and flags; the result is checked before it is owned.
    let mut at = owned(unsafe {
        libc::open(
            top.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    })?;
    on_device(&at, dev)?;
    for part in chain {
        at = open_dir_at(&at, part)
            .map_err(|_| refused("part of this path is now a link, so skein left it alone"))?;
        on_device(&at, dev)?;
    }
    let st = stat_at(&at, leaf)?;
    let file = files_too && st.st_mode & libc::S_IFMT == libc::S_IFREG;
    if st.st_mode & libc::S_IFMT != libc::S_IFDIR && !file {
        return Err(refused("this is now a link, so skein left it alone"));
    }
    remove_tree_at(&at, leaf, dev)
}

fn owned(fd: libc::c_int) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` is a descriptor this process just opened and nothing else owns.
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
}

fn open_dir_at(
    parent: &std::os::fd::OwnedFd,
    name: &std::ffi::CStr,
) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::AsRawFd;
    // SAFETY: a live descriptor, a NUL-terminated name, and flags.
    owned(unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    })
}

fn stat_at(parent: &std::os::fd::OwnedFd, name: &std::ffi::CStr) -> std::io::Result<libc::stat> {
    use std::os::fd::AsRawFd;
    // SAFETY: an all-zero `stat` is a valid value to be overwritten.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: a live descriptor, a NUL-terminated name, and a buffer of the right type.
    let rc = unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(st)
}

fn on_device(fd: &std::os::fd::OwnedFd, dev: u64) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: as in `stat_at`.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: a live descriptor and a buffer of the right type.
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    if st.st_dev as u64 != dev {
        return Err(std::io::Error::other(
            "part of this path is on another filesystem, so skein left it alone",
        ));
    }
    Ok(())
}

/// Remove `name` under the directory `parent`, recursively, never following a link: a link is
/// unlinked as itself, a directory is opened with `O_NOFOLLOW` from its parent's descriptor, and
/// a directory on another device (a mount point) is left alone.
fn remove_tree_at(
    parent: &std::os::fd::OwnedFd,
    name: &std::ffi::CStr,
    dev: u64,
) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let st = stat_at(parent, name)?;
    if st.st_mode & libc::S_IFMT == libc::S_IFDIR {
        let dir = open_dir_at(parent, name)?;
        on_device(&dir, dev)?;
        for kid in entries(&dir)? {
            remove_tree_at(&dir, &kid, dev)?;
        }
        // SAFETY: a live descriptor and a NUL-terminated name.
        if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
    } else {
        // SAFETY: as above; without AT_REMOVEDIR a link is removed as itself.
        if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// The names in the directory `dir`, without `.` and `..`.
fn entries(dir: &std::os::fd::OwnedFd) -> std::io::Result<Vec<std::ffi::CString>> {
    use std::os::fd::AsRawFd;
    // SAFETY: `dup` of a live descriptor; `fdopendir` takes ownership of the copy.
    let copy = unsafe { libc::dup(dir.as_raw_fd()) };
    if copy < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `copy` is a directory descriptor this process owns.
    let stream = unsafe { libc::fdopendir(copy) };
    if stream.is_null() {
        let e = std::io::Error::last_os_error();
        // SAFETY: `fdopendir` failed, so `copy` is still ours to close.
        unsafe { libc::close(copy) };
        return Err(e);
    }
    let mut out = Vec::new();
    loop {
        // SAFETY: `stream` is open until the `closedir` below.
        let ent = unsafe { libc::readdir(stream) };
        if ent.is_null() {
            break;
        }
        // SAFETY: `d_name` is NUL-terminated within the entry `readdir` returned.
        let name = unsafe { std::ffi::CStr::from_ptr((*ent).d_name.as_ptr()) };
        if name.to_bytes() != b"." && name.to_bytes() != b".." {
            out.push(name.to_owned());
        }
    }
    // SAFETY: closes the stream and the copy it owns.
    unsafe { libc::closedir(stream) };
    Ok(out)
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
/// are at [`MODEL_SCRATCH`]`/claude-<uid>/<project>/<session>/`.
///
/// The kept one is named by the conversation itself: the newest transcript in the same project
/// under `~/.claude/projects/` is what `--continue` resumes, and its file name is the session id
/// the scratchpad directory is named for. Where no transcript can be read, the newest scratchpad
/// directory is kept instead, so an unreadable conversation never costs the live one its files.
fn ended_scratchpads(box_dir: &Path, home: &Path, dev: u64) -> Vec<std::path::PathBuf> {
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
            let slug = project
                .file_name()
                .map(|n| n.to_owned())
                .unwrap_or_default();
            let keep = newest(
                std::fs::read_dir(home.join(".claude/projects").join(&slug))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "jsonl")),
            )
            .and_then(|p| p.file_stem().map(|s| s.to_owned()))
            .or_else(|| {
                newest(sessions.iter().cloned()).and_then(|p| p.file_name().map(|s| s.to_owned()))
            });
            out.extend(
                sessions
                    .into_iter()
                    .filter(|s| s.file_name().map(|n| n.to_owned()) != keep),
            );
        }
    }
    out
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

/// Cargo target directories (they carry [`CARGO_TARGET_MARKER`]) and `node_modules`, under `dir`,
/// never through a link, never into one already found or into `skip`.
fn build_dirs(
    dir: &std::path::Path,
    dev: u64,
    depth: usize,
    skip: &[std::path::PathBuf],
    found: &mut Vec<std::path::PathBuf>,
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
        match is_build {
            true => found.push(path),
            false => build_dirs(&path, dev, depth - 1, skip, found),
        }
    }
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
/// [`OLD_BUILD_COPIES_KIND`] items: what a box is told it may clean, and what [`clean_box`] checks a
/// chosen path against. The box's settings list only [`box_cleanables`], so a person choosing
/// everything is not shown one build directory twice.
pub fn box_cleanables_with_parts(name: &str) -> Result<Vec<Cleanable>, String> {
    let mut out = box_cleanables(name)?;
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
                let text = std::fs::read_to_string(&path).unwrap_or_default();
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
/// git runs here at fleet scope over a checkout a box wrote, so it is told to read nothing from
/// that checkout that could run a program: no fsmonitor, no hooks, and only `check-ignore`, which
/// runs no filter, diff driver or credential helper. Any answer but "ignored" keeps the directory.
fn inside_a_checkout_and_kept(box_dir: &std::path::Path, build: &std::path::Path) -> bool {
    let mut at = build.parent();
    while let Some(dir) = at {
        if !dir.starts_with(box_dir) || dir == box_dir {
            return false;
        }
        if std::fs::symlink_metadata(dir.join(".git")).is_ok() {
            let Ok(rel) = build.strip_prefix(dir) else {
                return true;
            };
            let ignored = std::process::Command::new("git")
                .args([
                    "-c",
                    "core.fsmonitor=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "--no-optional-locks",
                    "-C",
                ])
                .arg(dir)
                .args(["check-ignore", "-q", "--"])
                .arg(rel)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            return !ignored;
        }
        at = dir.parent();
    }
    false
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

    /// Give process `pid` a parent, a `comm` and arguments, as `/proc/<pid>/stat`, `comm` and
    /// `cmdline` hold them.
    pub fn started(&self, pid: u32, ppid: u32, comm: &str, args: &[&str]) {
        let at = self.proc.join(pid.to_string());
        std::fs::write(
            at.join("stat"),
            format!("{pid} ({comm}) S {ppid} {pid} 0\n"),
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
        // kept: what the agent put in ~/.cache, the live session's scratchpad and its transcript,
        // a tracked build directory, untracked node_modules, and a build directory behind a link
        put(&home.join(".cache/agent-notes.log"));
        put(&home.join(".cache/skein/claude/claude-1000/-proj/live-session/scratchpad/lane-rules"));
        put(&home.join(".claude/projects/-proj/old-session.jsonl"));
        put(&home.join(".claude/projects/-proj/live-session.jsonl"));
        let now = std::time::SystemTime::now();
        std::fs::File::options()
            .write(true)
            .open(home.join(".claude/projects/-proj/old-session.jsonl"))
            .unwrap()
            .set_modified(now - std::time::Duration::from_secs(86_400))
            .unwrap();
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

    /// **A clean offers only what can be made again, and removes only that** (SKEIN-1341).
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
        let (_root, b, _pins) = planted(&dir);
        let offered = box_cleanables("web-main").expect("a box with a directory is answerable");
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

        let paths: Vec<String> = offered.iter().map(|c| c.path.clone()).collect();
        let done = clean_box_given("web-main", &paths, Some(false)).expect("a stopped box cleans");
        assert_eq!(done.removed.len(), 4, "{done:?}");
        assert!(done.failed.is_empty(), "{done:?}");
        for gone in &paths {
            assert!(!Path::new(gone).exists(), "{gone} is still there");
        }
        let home = b.join("home");
        for kept in [
            home.join(".cache/agent-notes.log"),
            home.join(".cache/skein/claude/claude-1000/-proj/live-session/scratchpad/lane-rules"),
            home.join(".claude/projects/-proj/old-session.jsonl"),
            b.join("tree/vendor-build/.rustc_info.json"),
            b.join("tree/web/node_modules/left-pad/index.js"),
            home.join("shared/target/.rustc_info.json"),
        ] {
            assert!(kept.exists(), "the clean removed {}", kept.display());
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

        let offered: Vec<String> = box_cleanables("web-main")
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

    /// **The CLI's own directories beside the projects are not scratchpads.** `claude-<uid>/`
    /// holds each project's scratchpads under a directory named for its working directory, which
    /// starts with `-`, and beside them `bash-edit-diff`, with ninety-odd small directories that
    /// were each listed as a scratchpad and buried the real items, and `bundled-skills`.
    ///
    /// What would make it fail: `ended_scratchpads` taking every directory under `claude-<uid>/`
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
        let scratch: Vec<String> = box_cleanables("web-main")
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

        let offered = box_cleanables("web-main").unwrap();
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

    /// **Nothing reached through a link anywhere in its path is offered or removed.**
    ///
    /// A box owns its home, so it can make `~/.cache` a link to another box's home, or
    /// `~/.cache/skein` a link to somewhere else. Both targets are on the same device.
    ///
    /// What would make it fail: checking only the last component of a candidate, which is what
    /// `symlink_metadata` alone does — it follows every component before the last. Watched: with
    /// `real_all_the_way` reduced to `is_real_dir(path, dev)`, the other box's `pip` and its
    /// scratchpad were offered, and the clean removed them.
    #[test]
    fn nothing_behind_a_link_in_the_path_is_offered_or_removed() {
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
            let offered = box_cleanables(name).expect("a box with a directory is answerable");
            assert!(
                offered.is_empty(),
                "{name} offered what a link in its path leads to: {offered:?}"
            );
        }
        for (name, path) in [
            ("whole-main", whole.join(".cache/pip")),
            ("whole-main", whole.join(".cache/ms-playwright")),
            (
                "part-main",
                part.join("skein/claude/claude-1000/-proj/older"),
            ),
        ] {
            let asked = vec![path.display().to_string()];
            let refused = clean_box_given(name, &asked, Some(false));
            assert!(
                refused.is_err(),
                "{name}: a clean of {path:?} went ahead: {refused:?}"
            );
        }
        for kept in [
            victim.join("pip/wheel"),
            victim.join("ms-playwright/chromium-1/chrome"),
            victim.join("skein/claude/claude-1000/-proj/older/scratchpad/notes"),
        ] {
            assert!(
                kept.exists(),
                "a clean through a link removed {}",
                kept.display()
            );
        }
    }

    /// **A link swapped into the path after the last check does not lead the removal out of
    /// the box.**
    ///
    /// A running box may have its download caches cleaned, and it can swap `~/.cache` for a link
    /// to another box's between the check and the removal. The hook does that swap in exactly
    /// that window.
    ///
    /// What would make it fail: removing by path (`std::fs::remove_dir_all(&c.path)`), which
    /// resolves `~/.cache` again and follows the new link. Watched: with that in place of
    /// `remove_without_following`, the other box's `pip/wheel` was removed and this failed.
    #[test]
    fn a_link_swapped_in_before_the_removal_is_not_followed() {
        let _lock = env_lock();
        let dir = tempdir();
        let (root, b, _pins) = planted(&dir);
        let home = b.join("home");
        put(&home.join(".cache/pip/mine"));
        let other = root.join("other-main").join("home").join(".cache");
        put(&other.join("pip/wheel"));
        let target = home.join(".cache/pip");
        let asked = vec![target.display().to_string()];
        let swap = || {
            std::fs::rename(home.join(".cache"), home.join(".cache-moved")).unwrap();
            std::os::unix::fs::symlink(&other, home.join(".cache")).unwrap();
        };
        let done = clean_box_between("web-main", &asked, Some(true), &swap, &|| None)
            .expect("a download cache may be cleaned from a running box");
        assert!(
            other.join("pip/wheel").exists(),
            "the removal followed the link into another box: {done:?}"
        );
        assert!(done.removed.is_empty(), "{done:?}");
        assert_eq!(
            done.failed
                .iter()
                .map(|(p, _)| p.clone())
                .collect::<Vec<_>>(),
            asked,
            "the path is not reported under Could not remove: {done:?}"
        );
    }

    /// **Build output and scratchpads are refused from a running box, or one skein cannot see;
    /// download caches are not; and a list that moved removes nothing.**
    ///
    /// What would make it fail: a clean that removes build output or a scratchpad when the box is
    /// running or its state is unknown, one that refuses a download cache from a running box, or
    /// one that removes the paths still on the list when one asked for is not. Watched: with
    /// `needs_stop` forced false, the running box's build output was removed and this failed.
    #[test]
    fn a_clean_refuses_rather_than_removing_what_might_be_in_use() {
        let _lock = env_lock();
        let dir = tempdir();
        let (_root, b, _pins) = planted(&dir);
        let paths: Vec<String> = box_cleanables("web-main")
            .unwrap()
            .into_iter()
            .map(|c| c.path)
            .collect();
        let running = clean_box_given("web-main", &paths, Some(true)).unwrap_err();
        assert!(running.contains("Stop it, then clean again"), "{running}");
        let unknown = clean_box_given("web-main", &paths, None).unwrap_err();
        assert!(unknown.contains("removed nothing"), "{unknown}");
        for alone in [
            b.join("tree/target"),
            b.join("home/.cache/skein/claude/claude-1000/-proj/old-session"),
        ] {
            let one = vec![alone.display().to_string()];
            for state in [Some(true), None] {
                assert!(
                    clean_box_given("web-main", &one, state).is_err(),
                    "{} was removed from a box that is running or unknown ({state:?})",
                    alone.display()
                );
            }
        }
        let mut moved = paths.clone();
        moved.push(b.join("tree/vendor-build").display().to_string());
        let changed = clean_box_given("web-main", &moved, Some(false)).unwrap_err();
        assert!(changed.contains("changed since you looked"), "{changed}");
        for p in &paths {
            assert!(Path::new(p).exists(), "a refused clean removed {p}");
        }
        let cache = b.join("home/.cache/pip").display().to_string();
        let done = clean_box_given("web-main", std::slice::from_ref(&cache), Some(true))
            .expect("a download cache is cleaned from a running box");
        assert_eq!(done.removed, vec![cache.clone()], "{done:?}");
        assert!(!Path::new(&cache).exists());
        assert!(b.join("tree/target/debug/big").exists());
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
        (home.clone(), home.join("repos/web/store/cache"), pins)
    }

    fn live(pairs: &[(&str, bool)]) -> std::collections::HashMap<String, bool> {
        pairs.iter().map(|(n, b)| (n.to_string(), *b)).collect()
    }

    /// **A repo's shared download cache is cleaned only with every box of that repo stopped, and
    /// only of what a tool downloads again** (SKEIN-1350).
    ///
    /// What would make it fail: letting a running box through (the first refusal is then `Ok`),
    /// treating "cannot tell" as stopped (the second), counting a box of `webapp` as one of `web`'s
    /// (`starts_with("web")` without the dash; the stopped-`web` clean is then refused for
    /// `webapp-main`), or listing all of `cargo/` (its `credentials.toml` is then removed).
    /// Watched: with the running check removed, the first `expect_err` panicked on `Ok`.
    #[test]
    fn a_repo_cache_is_cleaned_only_with_all_its_boxes_stopped() {
        let _lock = env_lock();
        let dir = tempdir();
        let (_home, cache, _pins) = repo_caches(&dir);
        let all = live(&[
            ("web-main", false),
            ("web-two", false),
            ("webapp-main", true),
        ]);
        let seen = repo_cache_given("web", &all)
            .unwrap()
            .expect("web has a repo cache");
        let mut shown: Vec<&str> = seen.items.iter().map(|c| c.shown.as_str()).collect();
        shown.sort();
        assert_eq!(
            shown,
            vec![
                "cargo/git",
                "cargo/registry",
                "npm/_cacache",
                "npm/_npx",
                "pip",
                "pnpm",
                "uv"
            ]
        );
        assert!(
            seen.running.is_empty() && seen.unknown.is_empty(),
            "{seen:?}"
        );
        let paths: Vec<String> = seen.items.iter().map(|c| c.path.clone()).collect();

        let one_running = live(&[("web-main", false), ("web-two", true)]);
        let err = clean_repo_cache_given("web", &paths, &one_running).expect_err("a box runs");
        assert!(
            err.contains("web-two is running") && err.contains("Stop it"),
            "{err}"
        );
        let untold = live(&[("web-main", false)]);
        let err = clean_repo_cache_given("web", &paths, &untold).expect_err("cannot tell");
        assert!(
            err.contains("cannot tell whether web-two is running"),
            "{err}"
        );
        assert!(cache.join("npm/_npx/0123/node_modules/x/cli.js").exists());

        let done = clean_repo_cache_given("web", &paths, &all).expect("all of web's boxes stopped");
        assert_eq!(done.removed.len(), 7, "{done:?}");
        assert!(done.failed.is_empty(), "{done:?}");
        for gone in &paths {
            assert!(!Path::new(gone).exists(), "{gone} is still there");
        }
        assert!(cache.join("cargo/credentials.toml").exists());
        assert!(cache.join("cargo/config.toml").exists());
        let other = cache
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("webapp/store/cache");
        assert!(
            other.join("npm/_npx/0123/node_modules/x/cli.js").exists(),
            "cleaning web's cache touched webapp's"
        );
    }

    /// **Nothing reached through a link is offered or removed, from a box or from the repo
    /// cache** (SKEIN-1350). A box of the repo can write the repo's cache, so it can put a link
    /// there; and a box owns its home, so it can make `~/.npm` or `~/.cargo/registry` a link into
    /// the repo cache. Neither may lead a clean out of the place it was asked to clean: a box's
    /// clean must never remove the cache every box of the repo reads, and the repo's clean must
    /// never remove what a link in the cache points at.
    ///
    /// What would make it fail: `real_all_the_way` checking only the last component (the box's
    /// `~/.cargo/registry` link is then offered as its own and removed into the repo cache), or
    /// the repo listing skipping that check (the `pip` link's target is then removed). Watched:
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
        let offered = box_cleanables("web-main").unwrap();
        assert!(
            offered.is_empty(),
            "a box's clean offered a path through a link into the repo cache: {offered:?}"
        );
        let through = vec![
            home.join(".npm/_cacache").display().to_string(),
            home.join(".cargo/registry").display().to_string(),
        ];
        let err = clean_box_given("web-main", &through, Some(false)).expect_err("not on the list");
        assert!(err.contains("removed nothing"), "{err}");
        assert!(cache.join("npm/_cacache/index-v5/x").exists());
        assert!(cache.join("cargo/registry/cache/x.crate").exists());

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
        let err = clean_repo_cache_given("web", &[cache.join("pip").display().to_string()], &all)
            .expect_err("not on the list");
        assert!(err.contains("removed nothing"), "{err}");
        assert!(elsewhere.join("keep").exists());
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
    /// lock; the clean removes those and nothing else. A registry crate's older copy stays (its
    /// copies differ by features, each still used), as do the newest session, the session being
    /// written and the newest build. The box's settings are not shown it.
    ///
    /// What would make it fail: old copies of every crate (serde's goes); the newest session not
    /// kept, or a working one listed; the clean removing `path` whole (the new build goes); the
    /// item on the settings' list too. Watched: with the workspace filter dropped, the newest session not kept, the `-working` filter dropped or the parts' arm skipped (the whole directory removed), each in turn, this failed.
    #[test]
    fn a_builds_old_copies_are_offered_and_cleaned_without_its_newest_build() {
        let _lock = env_lock();
        let dir = tempdir();
        let (b, debug, gone, kept, _pins) = two_builds(&dir);
        let offered = box_cleanables_with_parts("web-main").unwrap();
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
            box_cleanables("web-main")
                .unwrap()
                .iter()
                .all(|c| c.kind != OLD_BUILD_COPIES_KIND),
            "the box's settings list old build copies beside the whole directory"
        );

        let done = clean_box_given("web-main", std::slice::from_ref(&part.path), Some(false))
            .expect("a stopped box cleans");
        assert_eq!(done.removed, vec![part.path.clone()], "{done:?}");
        assert!(done.failed.is_empty(), "{done:?}");
        for p in &gone {
            assert!(
                std::fs::symlink_metadata(p).is_err(),
                "{} is still there",
                p.display()
            );
        }
        for p in &kept {
            assert!(p.exists(), "the clean removed {}", p.display());
        }
        assert!(b.join("tree/target/.rustc_info.json").exists());
    }

    /// **A clean reports what it measured freeing, not what the list said** (SKEIN-1609): a box
    /// was told "0.1G" for a `node_modules` whose removal freed 1M. `freed` is the free space
    /// after less before; it is never more than the removed items held, since other work on the
    /// disk can free space meanwhile; and it is 0 when free space cannot be read. `listed` keeps
    /// the list's figure.
    ///
    /// What would make it fail: `freed` summed from the list (the first assertion reads 16K, not
    /// 4K); no cap (the second reads 10G). Watched: with `freed` set to `listed`, the first assertion read 24576; with the cap dropped, the second read 10G.
    #[test]
    fn a_clean_reports_what_it_measured_freeing() {
        let _lock = env_lock();
        let dir = tempdir();
        let (_root, b, _pins) = planted(&dir);
        let pip = b.join("home/.cache/pip").display().to_string();
        let free_after = |after: Option<u64>| {
            let reads = std::cell::Cell::new(0);
            move || {
                reads.set(reads.get() + 1);
                match reads.get() {
                    1 => Some(1 << 30),
                    _ => after,
                }
            }
        };
        let listed = box_cleanables("web-main")
            .unwrap()
            .into_iter()
            .find(|c| c.path == pip)
            .unwrap()
            .bytes;
        assert!(listed >= 16 * 1024, "{listed}");
        let done = clean_box_between(
            "web-main",
            std::slice::from_ref(&pip),
            Some(true),
            &|| {},
            &free_after(Some((1 << 30) + 4096)),
        )
        .unwrap();
        assert_eq!((done.freed, done.listed), (4096, listed), "{done:?}");

        let wheels = b.join("home/.cache/pip/wheels/w.whl");
        put(&wheels);
        let held = tree_bytes(&b.join("home/.cache/pip"), None);
        let done = clean_box_between(
            "web-main",
            std::slice::from_ref(&pip),
            Some(true),
            &|| {},
            &free_after(Some((1 << 30) + (10 << 30))),
        )
        .unwrap();
        assert_eq!(done.freed, held, "more than the item held: {done:?}");

        put(&wheels);
        let done = clean_box_between(
            "web-main",
            std::slice::from_ref(&pip),
            Some(true),
            &|| {},
            &|| None,
        )
        .unwrap();
        assert_eq!(done.freed, 0, "{done:?}");
        assert_eq!(done.removed, vec![pip.clone()]);
    }

    /// **The real reading moves with a removal**: the free space `free_bytes_at` reads on a
    /// fixture's own filesystem goes up after a 64 MiB file is removed, and the measured figure is
    /// within reach of it. Loose on purpose: other work writes to this disk too.
    #[test]
    fn free_space_is_read_from_the_filesystem() {
        let dir = tempdir();
        let base: &Path = dir.as_ref();
        let f = base.join("big");
        std::fs::write(&f, vec![1u8; 64 << 20]).unwrap();
        let before = free_bytes_at(base).expect("statvfs reads a real directory");
        std::fs::remove_file(&f).unwrap();
        let after = free_bytes_at(base).unwrap();
        let got = measured(Some(before), Some(after), 64 << 20);
        assert!(
            got > 0,
            "removing 64 MiB freed nothing: {before} -> {after}"
        );
        assert_eq!(free_bytes_at(&base.join("missing")), None);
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
        let offered: Vec<String> = box_cleanables("web-main")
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
            held.into_iter().collect::<Vec<_>>(),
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

//! A granted job's own cgroup, under its box's (SKEIN-1419), so skein can weigh and measure that
//! one job.
//!
//! **The shape.** A box's cgroup is `<cgroups>/<box>` (`fleet::box_cgroup`), and it carries the
//! box's memory ceiling and floor. cgroup v2 lets a cgroup hand a controller to its children only
//! while it holds no processes itself, so the launcher puts the box's own processes in a leaf,
//! `<box>/box` ([`BOX_LEAF`]), and enables `cpu` and `memory` in `<box>/cgroup.subtree_control`
//! (`src/box-session.sh`, the per-box cgroup block). A granted job gets `<box>/job-<id>` beside that
//! leaf ([`job_cgroup`]). Everything the box's cgroup does for the whole box still holds, because a
//! cgroup's limits, counters and `cgroup.kill` all cover its descendants: the ceiling bounds the box
//! and its jobs together, `memory.current` and `cpu.stat` count them together, and a stop kills
//! them together.
//!
//! **Moved before it runs.** skein-server moves the wrapper's pid into the job's cgroup
//! ([`place`]) in the same tick that grants the job and before it writes `granted` into the box's
//! view, and the wrapper starts its command only once it reads `granted` (`src/plugin/bin/skein-job`).
//! The command is the wrapper's child, so it starts in the job's cgroup, and so does everything it
//! forks. Boxes share the sandbox's pid namespace (`fleet::boxstart` runs bwrap without
//! `--unshare-pid`), so the pid the wrapper writes in its request is the pid skein writes into
//! `cgroup.procs`.
//!
//! **Either a whole job cgroup or none.** [`place`] refuses before it makes anything when the box
//! has no leaf (a box with no cgroup delegation, or one started before this) or when its cgroup does
//! not hand on the `cpu` controller, and the job then runs in the box's own cgroup, as every job did
//! before, with the reason in its view. The weight and the memory floor are written before the pid
//! is moved, so a job never runs for a moment in a cgroup of its own without them.
//!
//! **A weight always, a cap only beside another job** (SKEIN-1469, SKEIN-1586). A job's weight
//! shares the CPU out when jobs contend for it, and costs nothing when they do not. A job alone in
//! the queue gets no cap: a two-core job capped at two cores peaked at 2.1 with the fleet idle,
//! which was cores left unused while nothing waited on them. While any other job is running or
//! waiting, each tick caps every running job at the cores it was granted ([`cap`], `cpu.max`), so
//! one job cannot take the cores the queue gave another; the cap follows the grant, not the ask,
//! and comes off again the tick the job is alone. A run that was ever capped is kept out of what
//! the history learns a command's cores from (`history::Run::capped`): capped, it could never show
//! wanting more. The cores it was granted also reach its tools as `CARGO_BUILD_JOBS` and the rest,
//! as a request for that much parallelism.
//!
//! **Measured at the end, then removed.** [`finish`] reads `cpu.stat`'s `usage_usec` and
//! `memory.peak` from the job's cgroup and removes it. A job whose wrapper is gone, killed with `-9`
//! while its command ran on, has its cgroup killed first: the job has ended, so what it left
//! running goes with it. A job that ended `done` or `cancelled` with its wrapper still there is
//! left alone until the wrapper has left the box, and then whatever is still in its cgroup is
//! killed, measured and the cgroup removed ([`stop_leftovers`], SKEIN-1438). [`Rates`] turns two readings of a running job into the cores it is using
//! now, and the readings it keeps into what it used on average over the last minutes and its whole
//! run, for the cockpit's jobs list.
//!
//! **Shared between boxes by what they were granted.** A job's weight only splits the CPU its box's
//! cgroup gets. Which box gets how much is the box cgroups' own `cpu.weight`, which [`weigh_boxes`]
//! sets each tick from the cores each box's running jobs were granted ([`box_weight`]).
//!
//! **Written as skein-server, through `sudo` where it must.** The box cgroups are root's, made by the
//! launcher with `sudo`, and skein-server runs in the sandbox where `sudo -n` works, as
//! `fleet::box_cgroup_kill` does. A write is tried directly first, so a cgroup tree a test owns is
//! written without `sudo`, and `sudo -n` is only asked when the direct write is refused.

use chrono::{DateTime, Utc};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The leaf a box's own processes live in: its agent, its shells, its tmux server.
pub const BOX_LEAF: &str = "box";

/// The box leaf's `cpu.weight`, against its own jobs. A weight only decides anything among siblings,
/// so these numbers share out the CPU that the box's cgroup gets, and never the fleet's.
///
/// **50 for the box's own processes, 100 a granted core for a job, so a job always outweighs the
/// box's ordinary shells** (owner decision 8, SKEIN-1522). The leaf is where everything a box runs
/// by hand lands: its agent, its shells, and any build or test run there without `skein-job`. Heavy
/// work run that way competes with the box's granted jobs for the box's share, and the owner's call
/// is that `skein-job` is the fast path, without skein rewriting anybody's build commands: with the
/// leaf at 50 and a one-core job at 100, the job gets two thirds of the box's CPU whenever both
/// want it, and a four-core job eight ninths. An agent turn and an idle shell use a sliver of a
/// core, and a weight costs nothing while the CPU is not contended, so the person at the terminal
/// loses nothing until the box's own unwrapped work fights its jobs, which is the case this weight
/// is for. The launcher writes it at every box start (`src/box-session.sh`), and [`weigh_boxes`]
/// writes it again each tick, so a box started under an older weight moves without a restart.
pub const BOX_LEAF_WEIGHT: u32 = 50;

/// A job's `cpu.weight` for each core it was granted. See [`BOX_LEAF_WEIGHT`].
pub const WEIGHT_PER_CORE: f64 = 100.0;

/// The least `cpu.weight` a job gets, one core's, above [`BOX_LEAF_WEIGHT`].
pub const JOB_WEIGHT_MIN: u32 = 100;
const _: () = assert!(JOB_WEIGHT_MIN > BOX_LEAF_WEIGHT);

/// A box cgroup's `cpu.weight` before any of its jobs is granted cores: the kernel's default, which
/// every box has from the launcher. See [`box_weight`].
pub const BOX_WEIGHT: u32 = 100;

/// What each core granted to one of a box's running jobs adds to the box cgroup's `cpu.weight`.
pub const BOX_WEIGHT_PER_CORE: u32 = 100;

/// The largest `cpu.weight` the kernel takes.
pub const CPU_WEIGHT_MAX: u32 = 10_000;

/// The `cpu.max` period, in microseconds: the kernel's default.
pub const PERIOD_USEC: u64 = 100_000;

/// `cpu.max` for a job capped at `cores`, or uncapped (`max`) for `None`.
pub fn cpu_max_for(cores: Option<u32>) -> String {
    match cores {
        // The kernel refuses a quota under 1 ms; no grant is below one core.
        Some(c) => format!("{} {PERIOD_USEC}", (c.max(1) as u64) * PERIOD_USEC),
        None => format!("max {PERIOD_USEC}"),
    }
}

/// Where box `box_name`'s job `id` has its cgroup.
pub fn job_cgroup(cgroups: &Path, box_name: &str, id: &str) -> PathBuf {
    cgroups.join(box_name).join(format!("job-{id}"))
}

/// The `cpu.weight` for a job granted `cores`, or one core's weight when no cores were given: never
/// below [`JOB_WEIGHT_MIN`], so never at or below the box's own processes, and never above what the
/// kernel takes.
pub fn weight_for(cores: Option<f64>) -> u32 {
    let want = (cores.unwrap_or(1.0).max(0.0) * WEIGHT_PER_CORE).round();
    (want.min(CPU_WEIGHT_MAX as f64) as u32).clamp(JOB_WEIGHT_MIN, CPU_WEIGHT_MAX)
}

/// What a job's cgroup counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    /// CPU time, every process of the job together: `cpu.stat`'s `usage_usec`.
    pub cpu_usec: u64,
    /// The most memory the job held at once: `memory.peak`. `None` where the box's cgroup does not
    /// hand on the `memory` controller, or the kernel is older than `memory.peak` (5.19).
    pub memory_peak: Option<u64>,
}

impl Usage {
    /// The cores used on average over `secs` seconds of running.
    pub fn average_cores(&self, secs: i64) -> Option<f64> {
        (secs > 0).then_some(self.cpu_usec as f64 / 1e6 / secs as f64)
    }
}

/// What a cgroup directory has counted so far. `None` when there is no `cpu.stat` to read.
pub fn usage(dir: &Path) -> Option<Usage> {
    let stat = std::fs::read_to_string(dir.join("cpu.stat")).ok()?;
    let cpu_usec = stat
        .lines()
        .find_map(|l| l.strip_prefix("usage_usec "))
        .and_then(|v| v.trim().parse().ok())?;
    let memory_peak = std::fs::read_to_string(dir.join("memory.peak"))
        .ok()
        .and_then(|v| v.trim().parse().ok());
    Some(Usage {
        cpu_usec,
        memory_peak,
    })
}

/// The cores a running job is using now, from two readings of its `usage_usec`. `None` when the
/// readings are not in order, or the counter went backwards (a cgroup made again under the same
/// name).
pub fn cores_between(
    then_usec: u64,
    then: DateTime<Utc>,
    now_usec: u64,
    now: DateTime<Utc>,
) -> Option<f64> {
    let micros = (now - then).num_microseconds()?;
    (micros > 0 && now_usec >= then_usec).then(|| (now_usec - then_usec) as f64 / micros as f64)
}

/// The spans the cockpit's jobs list averages CPU over besides now, in seconds: 1, 5 and 15
/// minutes, the owner's choice beside now and a job's whole run (SKEIN-1422). A build is bursty, so
/// the rate between two readings two seconds apart swings, and read alone it showed a busy machine's
/// jobs using little.
pub const AVERAGE_OVER: [i64; 3] = [60, 300, 900];

/// One counter's readings, kept to average over each span of [`AVERAGE_OVER`]: every reading,
/// oldest first, back to the newest one at or before the longest span ago. One a tick is 451 at
/// most, so none is thinned.
#[derive(Debug, Clone)]
pub struct Readings<T> {
    kept: std::collections::VecDeque<(T, DateTime<Utc>)>,
}

impl<T> Default for Readings<T> {
    fn default() -> Self {
        Readings {
            kept: Default::default(),
        }
    }
}

impl<T: Copy> Readings<T> {
    /// Keep `value`, read at `at`, and forget what no span needs any more.
    pub fn push(&mut self, value: T, at: DateTime<Utc>) {
        self.kept.push_back((value, at));
        let longest = chrono::Duration::seconds(AVERAGE_OVER[AVERAGE_OVER.len() - 1]);
        while self.kept.len() > 1 && self.kept[1].1 <= at - longest {
            self.kept.pop_front();
        }
    }

    /// Forget every reading: the counter started again.
    pub fn clear(&mut self) {
        self.kept.clear();
    }

    /// The newest reading.
    pub fn latest(&self) -> Option<(T, DateTime<Utc>)> {
        self.kept.back().copied()
    }

    /// `rate` from the newest reading at or before each span of [`AVERAGE_OVER`] ago to the newest
    /// of all, keyed by the span's seconds. A span with no reading that old is not covered yet, and
    /// left out.
    pub fn over(
        &self,
        rate: impl Fn((T, DateTime<Utc>), (T, DateTime<Utc>)) -> Option<f64>,
    ) -> BTreeMap<String, f64> {
        let mut out = BTreeMap::new();
        let Some(latest) = self.latest() else {
            return out;
        };
        for secs in AVERAGE_OVER {
            let from = latest.1 - chrono::Duration::seconds(secs);
            let then = self.kept.iter().rev().find(|(_, at)| *at <= from).copied();
            if let Some(r) = then.and_then(|then| rate(then, latest)) {
                out.insert(secs.to_string(), r);
            }
        }
        out
    }
}

/// The live CPU rate of each running job, kept between ticks by whoever ticks: each job's cgroup
/// readings ([`Readings`]), the rate between the last two, and the highest rate seen so far.
#[derive(Debug, Default, Clone)]
pub struct Rates {
    kept: BTreeMap<(String, String), Readings<u64>>,
    peak: BTreeMap<(String, String), f64>,
}

impl Rates {
    /// Read box `box_name`'s job `id` at `now`, and return the cores it used since the last reading.
    /// `None` on the first reading, and for a job with no cgroup of its own.
    pub fn observe(
        &mut self,
        cgroups: &Path,
        box_name: &str,
        id: &str,
        now: DateTime<Utc>,
    ) -> Option<f64> {
        let key = (box_name.to_string(), id.to_string());
        let Some(read) = usage(&job_cgroup(cgroups, box_name, id)) else {
            self.kept.remove(&key);
            return None;
        };
        let kept = self.kept.entry(key.clone()).or_default();
        let prev = kept.latest();
        // A counter that went backwards is a cgroup made again under the same name: what was kept
        // counted another one.
        if prev.is_some_and(|(usec, _)| read.cpu_usec < usec) {
            kept.clear();
        }
        kept.push(read.cpu_usec, now);
        let rate = prev.and_then(|(usec, at)| cores_between(usec, at, read.cpu_usec, now))?;
        let peak = self.peak.entry(key).or_insert(rate);
        *peak = peak.max(rate);
        Some(rate)
    }

    /// The cores box `box_name`'s job `id` used on average over each span of [`AVERAGE_OVER`] its
    /// readings cover, keyed by the span's seconds, and over its whole run as `run`: what its
    /// cgroup had counted at the last reading over the time since `granted`, its cgroup having been
    /// made at its grant ([`place`]). Empty for a job not read.
    pub fn averages(
        &self,
        box_name: &str,
        id: &str,
        granted: Option<DateTime<Utc>>,
    ) -> BTreeMap<String, f64> {
        let Some(kept) = self.kept.get(&(box_name.to_string(), id.to_string())) else {
            return BTreeMap::new();
        };
        let mut out = kept.over(|(was, then), (is, now)| cores_between(was, then, is, now));
        let run = kept
            .latest()
            .zip(granted)
            .and_then(|((usec, at), granted)| cores_between(0, granted, usec, at));
        if let Some(run) = run {
            out.insert("run".into(), run);
        }
        out
    }

    /// The most cores box `box_name`'s job `id` was seen using between two readings: `None` until
    /// it has been read twice.
    pub fn peak(&self, box_name: &str, id: &str) -> Option<f64> {
        self.peak
            .get(&(box_name.to_string(), id.to_string()))
            .copied()
    }

    /// Stop following a job that ended.
    pub fn forget(&mut self, box_name: &str, id: &str) {
        let key = (box_name.to_string(), id.to_string());
        self.kept.remove(&key);
        self.peak.remove(&key);
    }

    /// Stop following every job `running` does not name, so a job that left the queue without
    /// being seen to end is not followed for ever.
    pub fn retain(&mut self, running: &dyn Fn(&str, &str) -> bool) {
        self.kept.retain(|(b, id), _| running(b, id));
        self.peak.retain(|(b, id), _| running(b, id));
    }
}

// ───────────────────────────── writing cgroupfs ─────────────────────────────

/// The three writes this module makes. [`Kernel`] in skein; a test of the logic names its own.
pub(crate) trait Cgroupfs {
    fn mkdir(&self, dir: &Path) -> io::Result<()>;
    fn write(&self, file: &Path, value: &str) -> io::Result<()>;
    fn rmdir(&self, dir: &Path) -> io::Result<()>;
}

/// The real cgroupfs: a direct write first, and `sudo -n` only when that is refused.
pub(crate) struct Kernel;

fn sudo(args: &[&str]) -> io::Result<()> {
    let out = Command::new("sudo").arg("-n").args(args).output()?;
    match out.status.success() {
        true => Ok(()),
        false => Err(io::Error::other(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        )),
    }
}

fn denied(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::PermissionDenied
}

impl Cgroupfs for Kernel {
    fn mkdir(&self, dir: &Path) -> io::Result<()> {
        match std::fs::create_dir(dir) {
            Err(e) if denied(&e) => sudo(&["mkdir", "--", &dir.to_string_lossy()]),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            r => r,
        }
    }

    fn write(&self, file: &Path, value: &str) -> io::Result<()> {
        match std::fs::write(file, format!("{value}\n")) {
            Err(e) if denied(&e) => sudo(&[
                "sh",
                "-c",
                "printf '%s\\n' \"$1\" > \"$2\"",
                "_",
                value,
                &file.to_string_lossy(),
            ]),
            r => r,
        }
    }

    fn rmdir(&self, dir: &Path) -> io::Result<()> {
        match std::fs::remove_dir(dir) {
            Err(e) if denied(&e) => sudo(&["rmdir", "--", &dir.to_string_lossy()]),
            r => r,
        }
    }
}

// ───────────────────────────── a job's cgroup ─────────────────────────────

/// Move box `box_name`'s wrapper `pid`, for job `id`, into a cgroup of the job's own, with a
/// `cpu.weight` for `cores` (one core's when none are given). Its `cpu.max` is the tick's, written
/// by [`cap`] in the same tick, before the job's view says `granted`. Returns the
/// job's cgroup, or why the job runs in its box's cgroup instead, in words for the job's view.
pub fn place(
    cgroups: &Path,
    box_name: &str,
    id: &str,
    pid: u32,
    cores: Option<f64>,
) -> Result<PathBuf, String> {
    place_with(&Kernel, cgroups, box_name, id, pid, cores)
}

pub(crate) fn place_with(
    fs: &dyn Cgroupfs,
    cgroups: &Path,
    box_name: &str,
    id: &str,
    pid: u32,
    cores: Option<f64>,
) -> Result<PathBuf, String> {
    let boxcg = cgroups.join(box_name);
    if !boxcg.is_dir() {
        return Err(
            "this box has no cgroup, because this sandbox does not delegate cgroups".into(),
        );
    }
    if !boxcg.join(BOX_LEAF).is_dir() {
        return Err(
            "this box was started before jobs had cgroups of their own; restarting the box gives \
             them one"
                .into(),
        );
    }
    let handed_on =
        std::fs::read_to_string(boxcg.join("cgroup.subtree_control")).unwrap_or_default();
    let has = |c: &str| handed_on.split_whitespace().any(|w| w == c);
    if !has("cpu") {
        return Err("this box's cgroup does not hand the cpu controller on to its jobs".into());
    }
    let dir = job_cgroup(cgroups, box_name, id);
    let made = |e: io::Error| format!("could not make its cgroup: {e}");
    fs.mkdir(&dir).map_err(made)?;
    let mut writes = vec![("cpu.weight", weight_for(cores).to_string())];
    // The box's memory floor reaches its children only through theirs: with the controller handed
    // on, a child's `memory.min` of 0 is protected by none of its parent's (unless cgroupfs is mounted
    // with recursive memory protection). `max` takes all of the parent's, shared out by usage when
    // the children together want more than it, which is the box's floor covering its jobs as it did
    // when they ran in its own cgroup.
    if has("memory") {
        writes.push(("memory.min", "max".into()));
    }
    writes.push(("cgroup.procs", pid.to_string()));
    for (file, value) in writes {
        if let Err(e) = fs.write(&dir.join(file), &value) {
            let _ = fs.rmdir(&dir);
            return Err(format!("could not set {file} on its cgroup: {e}"));
        }
    }
    Ok(dir)
}

/// Cap box `box_name`'s running job `id` at `cores`, or take its cap off for `None` (SKEIN-1586):
/// its cgroup's `cpu.max`, written only when it does not already read so, so a quiet fleet costs
/// no `sudo` each tick. Returns whether the job is capped now, or `None` when it has no cgroup of
/// its own with a `cpu.max` (the `cpu` controller not handed on), or the write was refused, and
/// then it runs as it was.
pub fn cap(cgroups: &Path, box_name: &str, id: &str, cores: Option<u32>) -> Option<bool> {
    cap_with(&Kernel, cgroups, box_name, id, cores)
}

pub(crate) fn cap_with(
    fs: &dyn Cgroupfs,
    cgroups: &Path,
    box_name: &str,
    id: &str,
    cores: Option<u32>,
) -> Option<bool> {
    let file = job_cgroup(cgroups, box_name, id).join("cpu.max");
    let now = std::fs::read_to_string(&file).ok()?;
    let want = cpu_max_for(cores);
    if now.trim() != want {
        fs.write(&file, &want).ok()?;
    }
    Some(cores.is_some())
}

/// Read what box `box_name`'s job `id` used, then remove its cgroup. `None` when the job had no
/// cgroup of its own.
///
/// With `kill`, every process still in the job's cgroup is killed first (`cgroup.kill`): the
/// caller passes it when the job's wrapper is gone, so what is left is the command the wrapper
/// started, running on with no one to wait for it, and holding cores the queue has already given
/// back. Killed before it is read, so the reading is of a job that has stopped. The cgroup is left
/// where the kernel refuses to remove it, which is while a process is still in it, as a killed one
/// is for a moment; [`sweep`] tries again once it is empty.
pub fn finish(cgroups: &Path, box_name: &str, id: &str, kill: bool) -> Option<Usage> {
    finish_with(&Kernel, cgroups, box_name, id, kill)
}

pub(crate) fn finish_with(
    fs: &dyn Cgroupfs,
    cgroups: &Path,
    box_name: &str,
    id: &str,
    kill: bool,
) -> Option<Usage> {
    let dir = job_cgroup(cgroups, box_name, id);
    if !dir.is_dir() {
        return None;
    }
    if kill {
        let _ = fs.write(&dir.join("cgroup.kill"), "1");
    }
    let used = usage(&dir);
    let _ = fs.rmdir(&dir);
    used
}

/// Kill box `box_name`'s running job `id` for the owner's stop, leaving its wrapper `wrapper`
/// (SKEIN-1422).
///
/// The wrapper is in the job's cgroup, where [`place`] put it, so a `cgroup.kill` alone would take
/// it with its command, and its caller would see a bare `SIGKILL`. It is moved back into the box's
/// leaf first, and the kill then takes the command and everything it forked, which cannot have
/// left the cgroup. The kill is written even when the move was refused: the stop is what the owner
/// asked for, and the error then says the wrapper went too.
pub fn stop(cgroups: &Path, box_name: &str, id: &str, wrapper: u32) -> Result<(), String> {
    stop_with(&Kernel, cgroups, box_name, id, wrapper)
}

pub(crate) fn stop_with(
    fs: &dyn Cgroupfs,
    cgroups: &Path,
    box_name: &str,
    id: &str,
    wrapper: u32,
) -> Result<(), String> {
    let dir = job_cgroup(cgroups, box_name, id);
    let moved = fs.write(
        &cgroups.join(box_name).join(BOX_LEAF).join("cgroup.procs"),
        &wrapper.to_string(),
    );
    fs.write(&dir.join("cgroup.kill"), "1")
        .map_err(|e| format!("its cgroup could not be killed: {e}"))?;
    moved
        .map_err(|e| format!("its wrapper could not be moved out first, so it was killed too: {e}"))
}

/// The memory a cgroup holds now, in MiB: `memory.current`. `None` where it cannot be read.
pub fn memory_now(dir: &Path) -> Option<u64> {
    std::fs::read_to_string(dir.join("memory.current"))
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|b| b >> 20)
}

// ───────────────────────────── a box's share ─────────────────────────────

/// The `cpu.weight` of a box cgroup whose running jobs were granted `granted` cores in all.
///
/// **[`BOX_WEIGHT`] for the box, [`BOX_WEIGHT_PER_CORE`] more for each core granted, and never
/// above [`CPU_WEIGHT_MAX`].** Weights only decide anything among siblings, and the box cgroups are
/// siblings under the fleet's (with the boxes' containers beside them at 50, half a box: the
/// `fleet::boxcgroup`). Without this every box weighs 100, so when the machine is
/// full a box running a granted four-core job gets the same share as a box whose agent is only
/// thinking, and the job runs at a fraction of the cores the queue gave it. With it, that box
/// weighs 500 and the other 100: under contention the CPU splits five to one, as the grants did,
/// and inside the box [`BOX_LEAF_WEIGHT`] and the job weights split the box's part again. The 100
/// for the box itself keeps a box with nothing granted at the weight every box had before, so its
/// person's terminal is never weighed below an equal share of what is not granted. The cap is the
/// kernel's: 99 cores granted to one box reach it.
pub fn box_weight(granted: u32) -> u32 {
    let w = BOX_WEIGHT as u64 + BOX_WEIGHT_PER_CORE as u64 * granted as u64;
    w.min(CPU_WEIGHT_MAX as u64) as u32
}

/// Set each box cgroup's `cpu.weight` to [`box_weight`] of `granted`, its running jobs' cores (a
/// box absent from it has none), and its leaf's to [`BOX_LEAF_WEIGHT`]. The boxes are every cgroup
/// under `cgroups` with the launcher's [`BOX_LEAF`], so the containers' cgroup beside them is never
/// touched. The leaf is written here as well as by the launcher so that a box started while the
/// leaf weighed more than a job (400, before SKEIN-1522) takes the new weight on the next tick,
/// without a restart.
///
/// Best-effort, as the launcher's writes are: a box whose cgroup has no `cpu.weight` (the `cpu`
/// controller not handed to it) is left alone, a refused write is not an error, and a weight that
/// already reads right is not written again, so a quiet fleet costs no `sudo` each tick.
pub fn weigh_boxes(cgroups: &Path, granted: &BTreeMap<String, u32>) {
    weigh_boxes_with(&Kernel, cgroups, granted)
}

pub(crate) fn weigh_boxes_with(fs: &dyn Cgroupfs, cgroups: &Path, granted: &BTreeMap<String, u32>) {
    let Ok(entries) = std::fs::read_dir(cgroups) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !entry.file_type().is_ok_and(|t| t.is_dir()) || !dir.join(BOX_LEAF).is_dir() {
            continue;
        }
        let Ok(now) = std::fs::read_to_string(dir.join("cpu.weight")) else {
            continue;
        };
        let want = box_weight(granted.get(&name).copied().unwrap_or(0));
        if now.trim() != want.to_string() {
            let _ = fs.write(&dir.join("cpu.weight"), &want.to_string());
        }
        let leaf = dir.join(BOX_LEAF).join("cpu.weight");
        if let Ok(now) = std::fs::read_to_string(&leaf) {
            if now.trim() != BOX_LEAF_WEIGHT.to_string() {
                let _ = fs.write(&leaf, &BOX_LEAF_WEIGHT.to_string());
            }
        }
    }
}

/// How many processes are in box `box_name`'s job `id`'s cgroup, by its `cgroup.procs`: zero when
/// there is no such cgroup.
pub fn members(cgroups: &Path, box_name: &str, id: &str) -> u32 {
    std::fs::read_to_string(job_cgroup(cgroups, box_name, id).join("cgroup.procs"))
        .map(|t| t.lines().filter(|l| !l.trim().is_empty()).count() as u32)
        .unwrap_or(0)
}

/// Stop what an ended job left running in its cgroup (SKEIN-1438): every process still in it is
/// killed, then the cgroup is read and removed, as [`finish`] does for a job whose wrapper is
/// gone. The caller passes only a job whose wrapper has left the box, so nothing killed here is
/// the wrapper handing its command's status back. Returns how many processes there were and the
/// reading, or `None` when the job has no cgroup or nothing is left in it.
pub fn stop_leftovers(cgroups: &Path, box_name: &str, id: &str) -> Option<(u32, Option<Usage>)> {
    stop_leftovers_with(&Kernel, cgroups, box_name, id)
}

pub(crate) fn stop_leftovers_with(
    fs: &dyn Cgroupfs,
    cgroups: &Path,
    box_name: &str,
    id: &str,
) -> Option<(u32, Option<Usage>)> {
    let left = members(cgroups, box_name, id);
    (left > 0).then(|| (left, finish_with(fs, cgroups, box_name, id, true)))
}

/// Remove box `box_name`'s job cgroups that name no job in `active` and that the kernel says are
/// empty: left by a job whose processes outlived its wrapper, or by a tick that never saw it end.
/// A cgroup that does not say it is empty (`cgroup.events` `populated 0`) is not tried, so a
/// populated one costs no `sudo` every tick.
pub fn sweep(cgroups: &Path, box_name: &str, active: &dyn Fn(&str) -> bool) {
    sweep_with(&Kernel, cgroups, box_name, active)
}

pub(crate) fn sweep_with(
    fs: &dyn Cgroupfs,
    cgroups: &Path,
    box_name: &str,
    active: &dyn Fn(&str) -> bool,
) {
    let Ok(entries) = std::fs::read_dir(cgroups.join(box_name)) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.strip_prefix("job-"))
            .map(str::to_string)
        else {
            continue;
        };
        if active(&id) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let empty = std::fs::read_to_string(entry.path().join("cgroup.events"))
            .is_ok_and(|t| t.lines().any(|l| l.trim() == "populated 0"));
        if empty {
            let _ = fs.rmdir(&entry.path());
        }
    }
}

/// Whether `pid` is anywhere in the cgroup at `dir` or in one under it. `None` when `dir`'s own
/// `cgroup.procs` cannot be read.
pub fn pid_in_subtree(dir: &Path, pid: u32) -> Option<bool> {
    let procs = std::fs::read_to_string(dir.join("cgroup.procs")).ok()?;
    let want = pid.to_string();
    if procs.lines().any(|l| l.trim() == want) {
        return Some(true);
    }
    let found = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .any(|e| pid_in_subtree(&e.path(), pid) == Some(true));
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A cgroup tree in a scratch directory, written as plain files, where `rmdir` takes the
    /// directory and what the fixture wrote in it, as cgroupfs's own `rmdir` does.
    #[derive(Default)]
    struct Fake {
        refuse: Option<&'static str>,
        wrote: RefCell<Vec<(PathBuf, String)>>,
    }

    impl Cgroupfs for Fake {
        fn mkdir(&self, dir: &Path) -> io::Result<()> {
            std::fs::create_dir_all(dir)
        }
        fn write(&self, file: &Path, value: &str) -> io::Result<()> {
            if self.refuse.is_some_and(|r| file.ends_with(r)) {
                return Err(io::Error::other("refused by the fixture"));
            }
            self.wrote
                .borrow_mut()
                .push((file.to_path_buf(), value.to_string()));
            std::fs::write(file, format!("{value}\n"))
        }
        fn rmdir(&self, dir: &Path) -> io::Result<()> {
            std::fs::remove_dir_all(dir)
        }
    }

    /// A box `web-main` under `<tmp>/skein`, with its leaf and with `handed_on` in its
    /// `cgroup.subtree_control`.
    fn tree(handed_on: &str, leaf: bool) -> (crate::testutil::TempDir, PathBuf) {
        let dir = crate::testutil::tempdir();
        let cgroups = PathBuf::from(dir.as_ref() as &Path).join("skein");
        let boxcg = cgroups.join("web-main");
        std::fs::create_dir_all(&boxcg).unwrap();
        std::fs::write(boxcg.join("cgroup.subtree_control"), handed_on).unwrap();
        std::fs::write(boxcg.join("cgroup.procs"), "").unwrap();
        if leaf {
            std::fs::create_dir_all(boxcg.join(BOX_LEAF)).unwrap();
            std::fs::write(boxcg.join(BOX_LEAF).join("cgroup.procs"), "4242\n").unwrap();
        }
        (dir, cgroups)
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p)
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    /// **A granted job gets its own cgroup, weighted for the cores it was granted, with its weight
    /// and floor set before its pid is moved** (SKEIN-1469). Placing it caps nothing: whether it is
    /// capped is the tick's, by whether another job is running or waiting ([`cap`], SKEIN-1586).
    ///
    /// What would make it fail: any `cpu.max` written by placing the job (the sabotage that was
    /// run, before SKEIN-1586: the `cpu.max` write put back into `place_with`, and the list of
    /// writes then names it); the
    /// weight not following the cores; the pid written into the box's cgroup or leaf instead of the
    /// job's; the pid moved before the weight (the order is asserted, because a job moved first
    /// runs unweighted until the weight lands); the box's floor not reaching the job
    /// (`memory.min`).
    #[test]
    fn a_placed_job_is_weighted_for_its_cores_and_placing_it_caps_nothing() {
        let (_d, cgroups) = tree("cpu memory", true);
        let fs = Fake::default();
        let dir = place_with(&fs, &cgroups, "web-main", "j-1", 4242, Some(1.5)).unwrap();
        assert_eq!(dir, cgroups.join("web-main/job-j-1"));
        let capped: Vec<String> = fs
            .wrote
            .borrow()
            .iter()
            .filter(|(p, _)| p.ends_with("cpu.max"))
            .map(|(p, v)| format!("{} = {v}", p.display()))
            .collect();
        assert!(capped.is_empty(), "a job was capped: {capped:?}");
        assert!(!dir.join("cpu.max").exists(), "a job was capped");
        assert_eq!(read(&dir.join("cpu.weight")), "150");
        assert_eq!(read(&dir.join("memory.min")), "max");
        assert_eq!(read(&dir.join("cgroup.procs")), "4242");
        let order: Vec<String> = fs
            .wrote
            .borrow()
            .iter()
            .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        // The FIRST move, not the last: a pid moved early and again at the end still ran
        // unweighted in between.
        assert_eq!(
            order.iter().position(|f| f == "cgroup.procs"),
            Some(order.len() - 1),
            "the pid was moved before its weight was set: {order:?}"
        );
    }

    /// **A cap is `cpu.max` at the cores given, `max` for none, written only when it does not
    /// already read so; a job with no `cpu.max` of its own, or whose write is refused, is not
    /// capped** (SKEIN-1586).
    ///
    /// What would make it fail: the quota not the cores times the period (the sabotage that was
    /// run: `c` periods written as `c`, and the file reads `2 100000`); a cap taken off as anything
    /// but `max`; a write every tick though the file already reads right; a missing `cpu.max`
    /// invented, or a refused write reported as capped.
    #[test]
    fn a_cap_is_cpu_max_at_the_cores_given_and_max_for_none() {
        let (_d, cgroups) = tree("cpu memory", true);
        let dir = job_cgroup(&cgroups, "web-main", "j-1");
        let fs = Fake::default();
        assert_eq!(cap_with(&fs, &cgroups, "web-main", "j-1", Some(2)), None);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(cap_with(&fs, &cgroups, "web-main", "j-1", Some(2)), None);
        assert!(!dir.join("cpu.max").exists(), "a cpu.max was invented");

        std::fs::write(dir.join("cpu.max"), "max 100000\n").unwrap();
        assert_eq!(
            cap_with(&fs, &cgroups, "web-main", "j-1", Some(2)),
            Some(true)
        );
        assert_eq!(read(&dir.join("cpu.max")), "200000 100000");
        assert_eq!(
            cap_with(&fs, &cgroups, "web-main", "j-1", Some(2)),
            Some(true)
        );
        assert_eq!(
            fs.wrote.borrow().len(),
            1,
            "a cap already set was written again"
        );
        assert_eq!(
            cap_with(&fs, &cgroups, "web-main", "j-1", None),
            Some(false)
        );
        assert_eq!(read(&dir.join("cpu.max")), "max 100000");

        let refusing = Fake {
            refuse: Some("cpu.max"),
            ..Fake::default()
        };
        assert_eq!(
            cap_with(&refusing, &cgroups, "web-main", "j-1", Some(1)),
            None
        );
    }

    /// With no cores given, one core's weight.
    #[test]
    fn a_job_with_no_cores_given_is_weighted_as_one_core() {
        let (_d, cgroups) = tree("cpu", true);
        let dir = place_with(&Fake::default(), &cgroups, "web-main", "j-2", 7, None).unwrap();
        assert_eq!(read(&dir.join("cpu.weight")), "100");
        assert!(
            !dir.join("memory.min").exists(),
            "memory.min written where the memory controller is not handed on"
        );
    }

    /// **No job cgroup, and the reason, wherever the box cannot have one**; and nothing made.
    ///
    /// What would make it fail: placing a job in a box with no leaf (its processes are in the box's
    /// own cgroup, and cgroup v2 refuses a child controller there), or with no `cpu` handed on (a
    /// `cpu.weight` that cannot be written), or leaving a half-made cgroup behind a refused write.
    #[test]
    fn a_box_that_cannot_have_job_cgroups_says_why_and_makes_none() {
        let (_d, cgroups) = tree("cpu memory", false);
        let why = place_with(&Fake::default(), &cgroups, "web-main", "j", 1, None).unwrap_err();
        assert!(why.contains("restarting the box"), "{why}");
        let why = place_with(&Fake::default(), &cgroups, "api-main", "j", 1, None).unwrap_err();
        assert!(why.contains("does not delegate"), "{why}");
        let (_d2, cgroups) = tree("memory pids", true);
        let why = place_with(&Fake::default(), &cgroups, "web-main", "j", 1, None).unwrap_err();
        assert!(why.contains("cpu controller"), "{why}");
        assert!(!job_cgroup(&cgroups, "web-main", "j").exists());

        let (_d3, cgroups) = tree("cpu", true);
        let refusing = Fake {
            refuse: Some("cgroup.procs"),
            ..Fake::default()
        };
        let why = place_with(&refusing, &cgroups, "web-main", "j", 1, Some(2.0)).unwrap_err();
        assert!(why.contains("cgroup.procs"), "{why}");
        assert!(
            !job_cgroup(&cgroups, "web-main", "j").exists(),
            "a cgroup the pid never reached was left behind"
        );
    }

    /// **What the job used is read before its cgroup is removed.**
    ///
    /// What would make it fail: the cgroup removed before it is read (the sabotage: the two lines
    /// swapped, and the usage is `None`), or `usage_usec` read from the wrong line of `cpu.stat`.
    #[test]
    fn a_finished_job_is_measured_and_then_removed() {
        let (_d, cgroups) = tree("cpu memory", true);
        let fs = Fake::default();
        let dir = place_with(&fs, &cgroups, "web-main", "j-3", 9, Some(2.0)).unwrap();
        std::fs::write(
            dir.join("cpu.stat"),
            "usage_usec 6000000\nuser_usec 5000000\nsystem_usec 1000000\n",
        )
        .unwrap();
        std::fs::write(dir.join("memory.peak"), "1073741824\n").unwrap();
        let used = finish_with(&fs, &cgroups, "web-main", "j-3", false).expect("no usage read");
        assert_eq!(
            used,
            Usage {
                cpu_usec: 6_000_000,
                memory_peak: Some(1 << 30)
            }
        );
        assert_eq!(used.average_cores(4), Some(1.5));
        assert!(!dir.exists(), "the job's cgroup was not removed");
        assert_eq!(finish_with(&fs, &cgroups, "web-main", "j-3", false), None);
    }

    /// The sweep removes an empty job cgroup that names no running job, and nothing else.
    #[test]
    fn the_sweep_removes_only_empty_cgroups_of_jobs_that_are_not_running() {
        let (_d, cgroups) = tree("cpu", true);
        let fs = Fake::default();
        for (id, populated) in [("j-old", "0"), ("j-busy", "1"), ("j-live", "0")] {
            let dir = place_with(&fs, &cgroups, "web-main", id, 1, None).unwrap();
            std::fs::write(
                dir.join("cgroup.events"),
                format!("populated {populated}\n"),
            )
            .unwrap();
        }
        sweep_with(&fs, &cgroups, "web-main", &|id| id == "j-live");
        assert!(!job_cgroup(&cgroups, "web-main", "j-old").exists());
        assert!(job_cgroup(&cgroups, "web-main", "j-busy").exists());
        assert!(job_cgroup(&cgroups, "web-main", "j-live").exists());
        assert!(cgroups.join("web-main").join(BOX_LEAF).exists());
    }

    /// **A pid in a job's cgroup is still in its box.**
    ///
    /// What would make it fail: reading only the box's own `cgroup.procs`, which is empty once every
    /// process is in the leaf or a job.
    #[test]
    fn a_pid_in_a_job_cgroup_is_in_its_box() {
        let (_d, cgroups) = tree("cpu", true);
        place_with(&Fake::default(), &cgroups, "web-main", "j", 5150, None).unwrap();
        let boxcg = cgroups.join("web-main");
        assert_eq!(
            read(&boxcg.join("cgroup.procs")),
            "",
            "the pid was put in the box itself"
        );
        assert_eq!(pid_in_subtree(&boxcg, 5150), Some(true));
        assert_eq!(pid_in_subtree(&boxcg, 4242), Some(true), "the leaf's pid");
        assert_eq!(pid_in_subtree(&boxcg, 77), Some(false));
        assert_eq!(pid_in_subtree(&cgroups.join("nobox"), 5150), None);
    }

    #[test]
    fn weights_follow_the_cores_and_stay_above_the_box() {
        assert_eq!(weight_for(None), 100);
        assert_eq!(weight_for(Some(0.5)), JOB_WEIGHT_MIN);
        assert_eq!(weight_for(Some(2.0)), 200);
        assert_eq!(weight_for(Some(16.0)), 1600);
        assert_eq!(weight_for(Some(500.0)), CPU_WEIGHT_MAX);
        assert_eq!(weight_for(Some(0.0)), JOB_WEIGHT_MIN);
    }

    /// **The live rate is the cores used between two readings**, and the first reading has none.
    ///
    /// What would make it fail: the rate divided by the wrong unit (seconds where the counter is
    /// microseconds), a rate given on the first reading, or a reading of a removed cgroup kept.
    #[test]
    fn the_live_rate_is_cores_between_two_readings() {
        let (_d, cgroups) = tree("cpu", true);
        let dir = place_with(&Fake::default(), &cgroups, "web-main", "j", 1, None).unwrap();
        let t0 = DateTime::parse_from_rfc3339("2026-10-31T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut rates = Rates::default();
        std::fs::write(dir.join("cpu.stat"), "usage_usec 1000000\n").unwrap();
        assert_eq!(rates.observe(&cgroups, "web-main", "j", t0), None);
        std::fs::write(dir.join("cpu.stat"), "usage_usec 7000000\n").unwrap();
        let t2 = t0 + chrono::Duration::seconds(2);
        assert_eq!(rates.observe(&cgroups, "web-main", "j", t2), Some(3.0));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(rates.observe(&cgroups, "web-main", "j", t2), None);
        assert_eq!(
            cores_between(10, t2, 5, t2 + chrono::Duration::seconds(1)),
            None
        );
    }

    /// **What a job used on average over the last minute and over its whole run, from readings at
    /// known times; a span its readings do not reach yet is left out.**
    ///
    /// Granted at 0 and read every two seconds: four cores for 20 seconds, then one. At 70 s the
    /// last minute runs from the reading at 10 s (40 core-seconds counted) to 130, so 1.5 cores;
    /// the whole run is 130 over 70 seconds; now is 1. Five and 15 minutes are not covered. Read on
    /// to 1,000 seconds at one core, 15 minutes is covered and reads 1, so the reading it needs is
    /// still kept.
    ///
    /// What would make it fail: a span averaged from the oldest reading rather than the one at its
    /// start (the minute reads 1.79), a span not yet covered given anyway, the whole run counted
    /// from the first reading rather than the grant (it reads 1.79 too), or readings dropped before
    /// the longest span is done with them (15 minutes missing at 1,000 s).
    #[test]
    fn readings_at_known_times_give_each_spans_average_and_leave_out_one_not_covered() {
        let (_d, cgroups) = tree("cpu", true);
        let dir = place_with(&Fake::default(), &cgroups, "web-main", "j", 1, None).unwrap();
        let granted = DateTime::parse_from_rfc3339("2026-11-06T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let counted = |t: i64| match t <= 20 {
            true => 4_000_000 * t,
            false => 80_000_000 + 1_000_000 * (t - 20),
        };
        let mut rates = Rates::default();
        let read_to = |rates: &mut Rates, from: i64, to: i64| {
            let mut now = None;
            for t in (from..=to).step_by(2) {
                std::fs::write(dir.join("cpu.stat"), format!("usage_usec {}\n", counted(t)))
                    .unwrap();
                now = rates.observe(
                    &cgroups,
                    "web-main",
                    "j",
                    granted + chrono::Duration::seconds(t),
                );
            }
            now
        };
        read_to(&mut rates, 2, 58);
        let early = rates.averages("web-main", "j", Some(granted));
        assert!(
            !early.contains_key("60"),
            "a minute given at 58 s: {early:?}"
        );
        let now = read_to(&mut rates, 60, 70);
        assert_eq!(now, Some(1.0));
        let avg = rates.averages("web-main", "j", Some(granted));
        let near = |k: &str, want: f64| {
            let got = avg.get(k).copied();
            assert!(
                got.is_some_and(|g| (g - want).abs() < 1e-9),
                "{k}: {got:?}, want {want}: {avg:?}"
            );
        };
        near("60", 1.5);
        near("run", 130.0 / 70.0);
        assert!(
            !avg.contains_key("300") && !avg.contains_key("900"),
            "{avg:?}"
        );
        read_to(&mut rates, 72, 1000);
        let late = rates.averages("web-main", "j", Some(granted));
        assert_eq!(late.get("900").copied(), Some(1.0), "{late:?}");
        assert_eq!(late.get("60").copied(), Some(1.0), "{late:?}");
        assert!(rates
            .averages("web-main", "other", Some(granted))
            .is_empty());
    }

    // ─────────── through the scheduler's tick, on a cgroup tree written as plain files ───────────

    /// A fleet of one box, `web-main`, for [`crate::jobs::tick`]: `leaf` says whether the box has
    /// the launcher's leaf and hands on `cpu` and `memory`, as a box started by this launcher does.
    fn fleet(leaf: bool) -> (crate::testutil::TempDir, crate::jobs::Places) {
        let (dir, cgroups) = tree(if leaf { "cpu memory" } else { "" }, leaf);
        let root = PathBuf::from(dir.as_ref() as &Path);
        let places = crate::jobs::Places {
            requests: root.join("fleet/.skein/jobs/requests"),
            states: root.join("home/boxes"),
            queue: root.join("home/jobs/queue.json"),
            cgroups,
        };
        std::fs::create_dir_all(places.requests.join("web-main")).unwrap();
        std::fs::create_dir_all(places.states.join("web-main/signals")).unwrap();
        (dir, places)
    }

    /// Job `id` of two cores, its wrapper `pid`, in state `state`.
    fn submit(places: &crate::jobs::Places, id: &str, pid: u32, state: &str) {
        submit_asking(places, id, pid, state, Some(2));
    }

    /// Job `id` asking for `cores`, or naming none.
    fn submit_asking(
        places: &crate::jobs::Places,
        id: &str,
        pid: u32,
        state: &str,
        cores: Option<u32>,
    ) {
        let body = serde_json::json!({"id": id, "class": "test", "argv": ["cargo", "test"],
                                      "cwd": "/w", "pid": pid, "state": state, "cores": cores});
        std::fs::write(
            places.requests.join("web-main").join(format!("{id}.json")),
            body.to_string(),
        )
        .unwrap();
    }

    fn tick(places: &crate::jobs::Places, secs: i64) -> crate::jobs::Queue {
        tick_with(places, secs, &mut Rates::default())
    }

    /// A tick at `secs` with the readings `rates` kept from the ticks before, as `watch_jobs`
    /// keeps them.
    fn tick_with(places: &crate::jobs::Places, secs: i64, rates: &mut Rates) -> crate::jobs::Queue {
        let at = DateTime::parse_from_rfc3339("2026-10-31T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            + chrono::Duration::seconds(secs);
        let limits = crate::jobs::Limits {
            cores: 4,
            max_cores_per_job: crate::jobs::DEFAULT_MAX_CORES_PER_JOB,
            oversubscribe: 1.5,
            mem_free_mib: None,
        };
        let idle = crate::jobs::machine::Busy::default();
        crate::jobs::tick(places, limits, &|b: &str| b.to_string(), at, rates, &idle)
            .unwrap()
            .0
    }

    fn job<'a>(q: &'a crate::jobs::Queue, id: &str) -> &'a crate::jobs::Job {
        q.jobs.iter().find(|j| j.id == id).expect("no such job")
    }

    /// **The tick that grants a job moves its wrapper into the job's own cgroup, weighted for the
    /// cores it was granted, and the job holds them from there.**
    ///
    /// The wrapper's pid starts in the box's leaf, as a process the box's shell started does. After
    /// the granting tick it is in `job-<id>/cgroup.procs`, and the fixture then takes it out of the
    /// leaf as the kernel's move would: the next tick must still find it in the box.
    ///
    /// What would make it fail: no `place` in the tick's grant path (no job cgroup is made); the
    /// grant's cores not passed to it (the sabotage that was run: `None` in their place, and the
    /// weight is one core's 100); or `pid_in_box` reading only the
    /// box's own `cgroup.procs` (the job reads `gone` on the second tick, because its pid is only in
    /// the job's cgroup).
    #[test]
    fn the_granting_tick_moves_the_job_into_its_own_cgroup_and_it_stays_alive_there() {
        let (_d, places) = fleet(true);
        let leaf = places.cgroups.join("web-main").join(BOX_LEAF);
        std::fs::write(leaf.join("cgroup.procs"), "4242\n31337\n").unwrap();
        submit(&places, "j-a", 31337, "waiting");
        let q = tick(&places, 0);
        assert_eq!(job(&q, "j-a").state, "granted", "{q:#?}");
        assert_eq!(job(&q, "j-a").reason, "", "{q:#?}");
        let cg = job_cgroup(&places.cgroups, "web-main", "j-a");
        assert_eq!(read(&cg.join("cgroup.procs")), "31337");
        assert_eq!(job(&q, "j-a").granted_cores, 2, "{q:#?}");
        assert_eq!(read(&cg.join("cpu.weight")), "200");

        std::fs::write(leaf.join("cgroup.procs"), "4242\n").unwrap();
        let q = tick(&places, 2);
        assert_eq!(
            job(&q, "j-a").state,
            "granted",
            "a job whose wrapper is in its own cgroup read as gone: {q:#?}"
        );
    }

    /// **A running job is capped at the cores it was granted while another job is running, and
    /// uncapped again once it is alone; its run is then kept as capped, and teaches its command no
    /// default cores** (SKEIN-1586).
    ///
    /// `j-a` runs alone on two cores: no cap. `j-b` arrives and is granted: `j-a` is capped at
    /// `200000 100000`. `j-b` ends: `j-a` is uncapped, and says it was capped. It finishes having
    /// used 3 cores on average, and its run is in the history as capped, so the next `cargo test`
    /// still asks for the default two rather than 3.
    ///
    /// What would make it fail: no cap written in the tick (the sabotage that was run: the cap
    /// pass given `None` for every job, and `j-a` reads `max` beside `j-b`); the job itself counted
    /// as the other job, so a job alone is capped; the cap not taken off when the other ends; the
    /// run not kept as capped, or a capped run counted (the next ask reads 3).
    #[test]
    fn a_running_job_is_capped_at_its_grant_beside_another_and_uncapped_alone() {
        let (_d, places) = fleet(true);
        let leaf = places.cgroups.join("web-main").join(BOX_LEAF);
        std::fs::write(leaf.join("cgroup.procs"), "31337\n31338\n31339\n").unwrap();
        submit(&places, "j-a", 31337, "waiting");
        tick(&places, 0);
        let cg = job_cgroup(&places.cgroups, "web-main", "j-a");
        // What the kernel gives a new cgroup.
        std::fs::write(cg.join("cpu.max"), "max 100000\n").unwrap();
        let q = tick(&places, 2);
        assert_eq!(
            read(&cg.join("cpu.max")),
            "max 100000",
            "a job alone was capped"
        );
        assert!(!job(&q, "j-a").capped, "{q:#?}");

        submit(&places, "j-b", 31338, "waiting");
        let q = tick(&places, 4);
        assert_eq!(job(&q, "j-b").state, "granted", "{q:#?}");
        assert_eq!(read(&cg.join("cpu.max")), "200000 100000", "{q:#?}");
        assert!(job(&q, "j-a").capped, "{q:#?}");

        submit(&places, "j-b", 31338, "done");
        let q = tick(&places, 6);
        assert_eq!(read(&cg.join("cpu.max")), "max 100000", "{q:#?}");
        assert!(job(&q, "j-a").capped, "a job capped once stopped saying so");

        std::fs::write(cg.join("cpu.stat"), "usage_usec 30000000\n").unwrap();
        submit(&places, "j-a", 31337, "done");
        tick(&places, 10);
        let h = crate::jobs::history::History::read(&places.history());
        let runs = h.runs("web-main", "cargo test");
        assert_eq!(runs.len(), 1, "{h:#?}");
        assert!(runs[0].capped, "{h:#?}");
        submit_asking(&places, "j-n", 31339, "waiting", None);
        let q = tick(&places, 12);
        assert_eq!(
            job(&q, "j-n").min,
            2,
            "a capped run set the default: {q:#?}"
        );
    }

    /// **A job whose wrapper waits for its own box's lock does not cap the box's running job**
    /// (SKEIN-1522). It cannot start until a job of its box ends, so it competes for no core, and
    /// capping the running job only makes it wait longer, on an otherwise idle machine.
    ///
    /// `j-a` runs alone, uncapped. The same box files `j-q` behind its own lock (`box_lock`, as
    /// `skein-job` files a second job while the first holds the box's lock, SKEIN-1608): `j-a`
    /// stays uncapped. Once `j-q` is filed again without the lock, it is a job waiting for cores,
    /// and `j-a` is capped at its two.
    ///
    /// What would make it fail: a job behind its box's lock counted as another job (the sabotage
    /// that was run: `!j.box_lock` taken out of the tick's count, and `j-a` reads `200000 100000`
    /// while `j-q` is behind the lock).
    #[test]
    fn a_job_behind_its_own_boxs_lock_does_not_cap_the_boxs_running_job() {
        let (_d, places) = fleet(true);
        let leaf = places.cgroups.join("web-main").join(BOX_LEAF);
        std::fs::write(leaf.join("cgroup.procs"), "31337\n31338\n").unwrap();
        submit(&places, "j-a", 31337, "waiting");
        tick(&places, 0);
        let cg = job_cgroup(&places.cgroups, "web-main", "j-a");
        std::fs::write(cg.join("cpu.max"), "max 100000\n").unwrap();
        let behind = serde_json::json!({"id": "j-q", "class": "test", "argv": ["cargo", "test"],
                                        "cwd": "/w", "pid": 31338, "state": "waiting",
                                        "cores": 2, "box_lock": true});
        let file = places.requests.join("web-main/j-q.json");
        std::fs::write(&file, behind.to_string()).unwrap();
        let q = tick(&places, 2);
        assert_eq!(job(&q, "j-q").state, "waiting", "{q:#?}");
        assert_eq!(
            read(&cg.join("cpu.max")),
            "max 100000",
            "a job behind its own box's lock capped the box's running job: {q:#?}"
        );
        assert!(!job(&q, "j-a").capped, "{q:#?}");

        submit(&places, "j-q", 31338, "waiting");
        let q = tick(&places, 4);
        assert_eq!(read(&cg.join("cpu.max")), "200000 100000", "{q:#?}");
    }

    /// **A granted job outweighs its box's own processes** (owner decision 8, SKEIN-1522): heavy
    /// work run in a box without `skein-job` is in the box's leaf, and a job beside it must get the
    /// larger share of the box's CPU, so `skein-job` is the fast path.
    ///
    /// A box started while the leaf weighed 400. Through the tick, a two-core job is granted: its
    /// cgroup weighs 200, the leaf is written down to [`BOX_LEAF_WEIGHT`], 50, and the box's own
    /// cgroup weighs 300 against other boxes. A one-core job, the least weight a job has, still
    /// weighs more than the leaf.
    ///
    /// What would make it fail: the leaf left at a weight above its jobs, as before (the sabotage
    /// that was run: [`weigh_boxes_with`] not writing the leaf, which stays at 400 against the
    /// job's 200), or a job's weight at or below the leaf's.
    #[test]
    fn a_granted_job_outweighs_its_boxs_own_processes() {
        let (_d, places) = fleet(true);
        let boxcg = places.cgroups.join("web-main");
        let leaf = boxcg.join(BOX_LEAF);
        std::fs::write(boxcg.join("cpu.weight"), "100\n").unwrap();
        std::fs::write(leaf.join("cpu.weight"), "400\n").unwrap();
        std::fs::write(leaf.join("cgroup.procs"), "31337\n").unwrap();
        submit(&places, "j-w", 31337, "waiting");
        let q = tick(&places, 0);
        assert_eq!(job(&q, "j-w").granted_cores, 2, "{q:#?}");
        let job_weight: u32 =
            read(&job_cgroup(&places.cgroups, "web-main", "j-w").join("cpu.weight"))
                .parse()
                .unwrap();
        let leaf_weight: u32 = read(&leaf.join("cpu.weight")).parse().unwrap();
        assert_eq!((job_weight, leaf_weight), (200, BOX_LEAF_WEIGHT));
        assert!(
            job_weight > leaf_weight,
            "the job weighs {job_weight} against its box's shells' {leaf_weight}"
        );
        assert_eq!(read(&boxcg.join("cpu.weight")), "300");
        assert!(weight_for(Some(1.0)) > BOX_LEAF_WEIGHT);
    }

    /// **A job that ends is measured into its `used` field, and its view says what it used.**
    ///
    /// What would make it fail: no `finish` in the tick's end path (`used` stays `None`), the end
    /// path looking only at jobs that were waiting rather than running, or the view not putting
    /// `used` into words (the sabotage that was run: `view_for` passing `reason` through, and the
    /// view's reason is empty).
    #[test]
    fn a_job_that_ends_says_what_it_used() {
        let (_d, places) = fleet(true);
        let leaf = places.cgroups.join("web-main").join(BOX_LEAF);
        std::fs::write(leaf.join("cgroup.procs"), "31337\n").unwrap();
        submit(&places, "j-b", 31337, "waiting");
        tick(&places, 0);
        let cg = job_cgroup(&places.cgroups, "web-main", "j-b");
        std::fs::write(cg.join("cpu.stat"), "usage_usec 12000000\n").unwrap();
        std::fs::write(cg.join("memory.peak"), format!("{}\n", 3u64 << 29)).unwrap();
        submit(&places, "j-b", 31337, "done");
        let q = tick(&places, 4);
        let b = job(&q, "j-b");
        assert_eq!(b.state, "done");
        assert_eq!(
            b.used,
            Some(crate::jobs::Usage {
                avg_cores: 3.0,
                peak_mem_mib: Some(1536),
                secs: 4,
                peak_cores: None,
            }),
            "{q:#?}"
        );
        assert_eq!(
            b.reason, "",
            "the usage went into the reason as text: {q:#?}"
        );
        let view = crate::jobs::read_view(&places.states.join("web-main")).expect("no view");
        assert_eq!(
            view.jobs[0].reason, "used 3.0 cores on average, at most 1.5 GB",
            "{view:#?}"
        );
        assert_eq!(view.jobs[0].used, b.used);
    }

    /// **A wrapper killed with `-9` while its command runs on: the job's cgroup is killed, then
    /// measured, then removed. A job whose wrapper is still there is not killed.**
    ///
    /// The fixture's kernel is plain files, so the kill is the `1` written into `cgroup.kill`; that
    /// the write kills every member is the kernel's (`sandbox.rs`'s scratch-cgroup tests). The
    /// wrapper is gone from the job's `cgroup.procs` and its command's pid is still there.
    ///
    /// What would make it fail: the end path never passing `kill` (the sabotage that was run:
    /// `false` in place of `wrapper_gone`, and no `cgroup.kill` is written), or passing it for a job
    /// that said `done` while its wrapper still runs, which would kill the wrapper before it could
    /// hand its command's status back to its caller.
    #[test]
    fn a_wrapper_killed_under_its_command_has_its_job_cgroup_killed_then_measured() {
        let (_d, places) = fleet(true);
        let leaf = places.cgroups.join("web-main").join(BOX_LEAF);
        std::fs::write(
            leaf.join("cgroup.procs"),
            "31337
31338
",
        )
        .unwrap();
        submit(&places, "j-k", 31337, "waiting");
        submit(&places, "j-d", 31338, "waiting");
        tick(&places, 0);
        let killed = job_cgroup(&places.cgroups, "web-main", "j-k");
        let done = job_cgroup(&places.cgroups, "web-main", "j-d");
        for cg in [&killed, &done] {
            std::fs::write(
                cg.join("cpu.stat"),
                "usage_usec 2000000
",
            )
            .unwrap();
        }
        // j-k's wrapper killed: only its command's pid is left. j-d's wrapper says done and is
        // still there.
        std::fs::write(
            killed.join("cgroup.procs"),
            "40001
",
        )
        .unwrap();
        std::fs::write(leaf.join("cgroup.procs"), "").unwrap();
        submit(&places, "j-d", 31338, "done");
        let q = tick(&places, 2);
        assert_eq!(job(&q, "j-k").state, "gone", "{q:#?}");
        assert_eq!(
            read(&killed.join("cgroup.kill")),
            "1",
            "the leftovers were not killed"
        );
        assert!(job(&q, "j-k").used.is_some(), "not measured: {q:#?}");
        assert_eq!(job(&q, "j-d").state, "done", "{q:#?}");
        assert!(
            !done.join("cgroup.kill").exists(),
            "a job whose wrapper is still running was killed"
        );

        // And the order, on the fixture that removes a directory with what is in it: the kill is
        // written while the cgroup is still there, and the reading is still made.
        let fs = Fake::default();
        let cg = place_with(&fs, &places.cgroups, "web-main", "j-o", 9, Some(1.0)).unwrap();
        std::fs::write(
            cg.join("cpu.stat"),
            "usage_usec 5
",
        )
        .unwrap();
        let used = finish_with(&fs, &places.cgroups, "web-main", "j-o", true);
        assert_eq!(used.map(|u| u.cpu_usec), Some(5));
        assert!(fs
            .wrote
            .borrow()
            .iter()
            .any(|(p, v)| p.ends_with("cgroup.kill") && v == "1"));
        assert!(!cg.exists());
    }

    /// **The owner's stop of a running job moves its wrapper back into the box's leaf, then kills
    /// the job's cgroup, so the command dies and the wrapper lives to say who stopped it**
    /// (SKEIN-1422).
    ///
    /// Through the tick: the job is granted and placed; the fixture's kernel then holds the wrapper
    /// and its command in the job's cgroup. The owner stops it. The next tick reads it `stopped`,
    /// has written the wrapper's pid into the leaf, and `1` into the job's `cgroup.kill`. On the
    /// recording fixture, the move is written before the kill.
    ///
    /// What would make it fail: the tick not stopping a running job (the sabotage that was run: the
    /// `stop_running` call removed from the end path, and no `cgroup.kill` is written), or the kill
    /// written before the move (the sabotage that was run: the two writes swapped in `stop_with`,
    /// and the order assertion fails), which on a real kernel kills the wrapper too.
    #[test]
    fn the_owners_stop_of_a_running_job_kills_its_cgroup_but_not_its_wrapper() {
        let (_d, places) = fleet(true);
        let leaf = places.cgroups.join("web-main").join(BOX_LEAF);
        std::fs::write(leaf.join("cgroup.procs"), "4242\n31337\n").unwrap();
        submit(&places, "j-s", 31337, "waiting");
        let q = tick(&places, 0);
        assert_eq!(job(&q, "j-s").state, "granted", "{q:#?}");
        let cg = job_cgroup(&places.cgroups, "web-main", "j-s");
        std::fs::write(cg.join("cgroup.procs"), "31337\n40001\n").unwrap();
        std::fs::write(leaf.join("cgroup.procs"), "4242\n").unwrap();
        std::fs::write(cg.join("cpu.stat"), "usage_usec 1000000\n").unwrap();

        crate::jobs::ask_owner_stop(&places, "web-main", "j-s").unwrap();
        let q = tick(&places, 2);
        assert_eq!(job(&q, "j-s").state, "stopped", "{q:#?}");
        assert_eq!(
            job(&q, "j-s").reason,
            crate::jobs::STOPPED_BY_OWNER,
            "{q:#?}"
        );
        assert_eq!(
            read(&cg.join("cgroup.kill")),
            "1",
            "the job's processes were not killed"
        );
        assert_eq!(
            read(&leaf.join("cgroup.procs")),
            "31337",
            "the wrapper was not moved out of the job's cgroup before the kill"
        );
        assert!(job(&q, "j-s").used.is_some(), "not measured: {q:#?}");

        let fs = Fake::default();
        let other = place_with(&fs, &places.cgroups, "web-main", "j-o", 9, Some(1.0)).unwrap();
        fs.wrote.borrow_mut().clear();
        stop_with(&fs, &places.cgroups, "web-main", "j-o", 9).unwrap();
        let wrote: Vec<(PathBuf, String)> = fs.wrote.borrow().clone();
        assert_eq!(
            wrote,
            [
                (leaf.join("cgroup.procs"), "9".to_string()),
                (other.join("cgroup.kill"), "1".to_string()),
            ]
        );
    }

    /// **A done job whose command left a process running is stopped once its wrapper has gone,
    /// and not while the wrapper is still exiting** (SKEIN-1438).
    ///
    /// The job says `done` while its wrapper, 31337, and a daemon its command started, 40001, are
    /// both in its cgroup. The tick that sees it end and the tick after both leave the cgroup alone:
    /// the wrapper is still there. Once the wrapper has left the box, the next tick kills the
    /// cgroup (the fixture's kernel is plain files, so the kill is the `1` in `cgroup.kill`),
    /// measures it again, and the view says what it stopped.
    ///
    /// What would make it fail: no later-tick pass over ended jobs (the sabotage that was run: the
    /// pass's loop made to skip every job, and `cgroup.kill` is never written), the pass not
    /// waiting for the wrapper to leave (also run: the `alive` check taken out, and the cgroup is
    /// killed on the tick the wrapper is still exiting), or the count kept out of the view.
    #[test]
    fn a_done_jobs_leftover_processes_are_stopped_once_its_wrapper_has_gone() {
        let (_d, places) = fleet(true);
        let leaf = places.cgroups.join("web-main").join(BOX_LEAF);
        std::fs::write(leaf.join("cgroup.procs"), "31337\n").unwrap();
        submit(&places, "j-l", 31337, "waiting");
        tick(&places, 0);
        let cg = job_cgroup(&places.cgroups, "web-main", "j-l");
        std::fs::write(leaf.join("cgroup.procs"), "").unwrap();
        std::fs::write(cg.join("cgroup.procs"), "31337\n40001\n").unwrap();
        std::fs::write(cg.join("cpu.stat"), "usage_usec 2000000\n").unwrap();
        submit(&places, "j-l", 31337, "done");
        for secs in [2, 4] {
            let q = tick(&places, secs);
            assert_eq!(job(&q, "j-l").state, "done", "{q:#?}");
            assert!(
                !cg.join("cgroup.kill").exists(),
                "a job whose wrapper is still exiting was killed, at {secs}s"
            );
        }

        std::fs::write(cg.join("cgroup.procs"), "40001\n").unwrap();
        std::fs::write(cg.join("cpu.stat"), "usage_usec 3000000\n").unwrap();
        let q = tick(&places, 6);
        assert_eq!(
            read(&cg.join("cgroup.kill")),
            "1",
            "the leftovers were not stopped: {q:#?}"
        );
        let l = job(&q, "j-l");
        assert_eq!(l.leftovers, 1, "{q:#?}");
        assert_eq!(
            l.used.map(|u| u.avg_cores),
            Some(1.5),
            "not measured again: {q:#?}"
        );
        let view = crate::jobs::read_view(&places.states.join("web-main")).expect("no view");
        assert_eq!(
            view.jobs[0].reason, "used 1.5 cores on average; stopped 1 leftover process",
            "{view:#?}"
        );
    }

    /// **A job the owner stopped has what survived in its cgroup stopped too, once its wrapper has
    /// gone** (SKEIN-1422, with SKEIN-1438's pass).
    ///
    /// The owner stops a running job, and the fixture's kernel then has a process, 40001, left in
    /// the job's cgroup, as if the stop's kill had missed it (the kill file is taken away so the
    /// pass's own kill can be seen). While the wrapper, moved back to the box's leaf, is still
    /// there, nothing more is done. Once it has left the box, the next tick kills the cgroup and
    /// counts what it stopped.
    ///
    /// What would make it fail: the leftover pass taking only `done` and `cancelled` (the sabotage
    /// that was run: `"stopped"` taken out of its `matches!`, and `cgroup.kill` is never written
    /// again), or the pass not waiting for the stopped job's wrapper to leave.
    #[test]
    fn a_stopped_jobs_leftover_processes_are_stopped_once_its_wrapper_has_gone() {
        let (_d, places) = fleet(true);
        let leaf = places.cgroups.join("web-main").join(BOX_LEAF);
        std::fs::write(leaf.join("cgroup.procs"), "31337\n").unwrap();
        submit(&places, "j-p", 31337, "waiting");
        tick(&places, 0);
        let cg = job_cgroup(&places.cgroups, "web-main", "j-p");
        std::fs::write(leaf.join("cgroup.procs"), "").unwrap();
        std::fs::write(cg.join("cgroup.procs"), "31337\n40001\n").unwrap();
        std::fs::write(cg.join("cpu.stat"), "usage_usec 1000000\n").unwrap();
        crate::jobs::ask_owner_stop(&places, "web-main", "j-p").unwrap();
        let q = tick(&places, 2);
        assert_eq!(job(&q, "j-p").state, "stopped", "{q:#?}");
        assert_eq!(read(&leaf.join("cgroup.procs")), "31337");

        // The stop's kill missed 40001; the wrapper is still in the leaf.
        std::fs::remove_file(cg.join("cgroup.kill")).unwrap();
        std::fs::write(cg.join("cgroup.procs"), "40001\n").unwrap();
        let q = tick(&places, 4);
        assert!(
            !cg.join("cgroup.kill").exists(),
            "a stopped job whose wrapper is still there was killed again: {q:#?}"
        );

        std::fs::write(leaf.join("cgroup.procs"), "").unwrap();
        let q = tick(&places, 6);
        assert_eq!(
            read(&cg.join("cgroup.kill")),
            "1",
            "what the stopped job left was not stopped: {q:#?}"
        );
        assert_eq!(job(&q, "j-p").leftovers, 1, "{q:#?}");
        assert_eq!(job(&q, "j-p").state, "stopped", "{q:#?}");
    }

    /// **Measured use reaches admission, through readings kept from one tick to the next.**
    ///
    /// A four-core job runs on a four-core machine allowed half as much again, using half a core.
    /// A two-core job waits behind it while the first job has only one reading (a rate needs two),
    /// and starts on the tick after, when its use is measured.
    ///
    /// What would make it fail: the tick not reading the running jobs' cgroups, or not handing what
    /// it read to `schedule` (the sabotage that was run: `in_use` answering `None`, and `j-two`
    /// still waits on the third tick); or a reading not kept between ticks.
    #[test]
    fn measured_use_from_the_jobs_cgroup_lets_another_job_start() {
        let (_d, places) = fleet(true);
        let leaf = places.cgroups.join("web-main").join(BOX_LEAF);
        std::fs::write(
            leaf.join("cgroup.procs"),
            "31337
31338
",
        )
        .unwrap();
        let ask = |id: &str, pid: u32, cores: u32| {
            let body = serde_json::json!({"id": id, "class": "test", "argv": ["cargo", "test"],
                                          "cwd": "/w", "pid": pid, "state": "waiting",
                                          "cores": cores});
            std::fs::write(
                places.requests.join("web-main").join(format!("{id}.json")),
                body.to_string(),
            )
            .unwrap();
        };
        let mut rates = Rates::default();
        ask("j-four", 31337, 4);
        let q = tick_with(&places, 0, &mut rates);
        assert_eq!(job(&q, "j-four").granted_cores, 4, "{q:#?}");
        let cg = job_cgroup(&places.cgroups, "web-main", "j-four");
        std::fs::write(
            cg.join("cpu.stat"),
            "usage_usec 0
",
        )
        .unwrap();
        ask("j-two", 31338, 2);
        let q = tick_with(&places, 2, &mut rates);
        assert_eq!(
            job(&q, "j-two").state,
            "waiting",
            "admitted unmeasured: {q:#?}"
        );
        std::fs::write(
            cg.join("cpu.stat"),
            "usage_usec 1000000
",
        )
        .unwrap();
        let q = tick_with(&places, 4, &mut rates);
        assert_eq!(
            job(&q, "j-two").state,
            "granted",
            "half a core measured did not let it in: {q:#?}"
        );
    }

    /// **A job's end says the most cores it was seen using, from the readings kept between
    /// ticks.** A job read at 0, then 3 cores, then 1 core, ends with a peak of 3 and its average.
    ///
    /// What would make it fail: the peak read after the job is forgotten (the sabotage that was
    /// run: `rates.peak` moved below `rates.forget` in the tick, and the peak is `None`), a later
    /// lower rate replacing the highest, or the peak not passed into the job's usage.
    #[test]
    fn a_finished_job_says_the_most_cores_it_was_seen_using() {
        let (_d, places) = fleet(true);
        let leaf = places.cgroups.join("web-main").join(BOX_LEAF);
        std::fs::write(leaf.join("cgroup.procs"), "31337\n").unwrap();
        let mut rates = Rates::default();
        submit(&places, "j-p", 31337, "waiting");
        tick_with(&places, 0, &mut rates);
        let cg = job_cgroup(&places.cgroups, "web-main", "j-p");
        for (secs, usec) in [(2, 0u64), (4, 6_000_000), (6, 8_000_000)] {
            std::fs::write(cg.join("cpu.stat"), format!("usage_usec {usec}\n")).unwrap();
            tick_with(&places, secs, &mut rates);
        }
        assert_eq!(rates.peak("web-main", "j-p"), Some(3.0));
        submit(&places, "j-p", 31337, "done");
        let q = tick_with(&places, 8, &mut rates);
        let used = job(&q, "j-p").used.expect("not measured");
        assert_eq!(used.peak_cores, Some(3.0), "{q:#?}");
        assert_eq!(used.avg_cores, 1.0, "{q:#?}");
        assert_eq!(
            rates.peak("web-main", "j-p"),
            None,
            "an ended job is still followed"
        );
    }

    /// **A run that finished teaches the next run of its command the cores to ask for and the
    /// memory to expect; a cancelled one teaches nothing** (SKEIN-1421).
    ///
    /// Two `cargo test` jobs of two cores are granted them and expected at the class's 2 GB. One
    /// finishes having used 12 CPU-seconds in 4 s (3 cores) and held 4 GB at most; the other is
    /// cancelled having used 4 cores and 8 GB. A third `cargo test`, naming no cores, then asks for
    /// the cap of 4 and will start with no fewer than 3 (SKEIN-1522), and is expected at 4 GB plus
    /// a quarter, 5 GB, which 4 GB free does not hold.
    ///
    /// What would make it fail: the end path not recording the run (the sabotage that was run: the
    /// `record` branch made unreachable, and no history file is written), the history not read for
    /// a waiting job's ask or estimate, the schedule's memory gate ignoring the estimate, or a
    /// cancelled run recorded (also run: the ask reads 4 and the estimate 10 GB).
    #[test]
    fn a_finished_run_sets_the_next_runs_default_cores_and_memory() {
        let (_d, places) = fleet(true);
        let leaf = places.cgroups.join("web-main").join(BOX_LEAF);
        std::fs::write(leaf.join("cgroup.procs"), "31337\n31338\n31339\n").unwrap();
        submit(&places, "j-1", 31337, "waiting");
        submit(&places, "j-c", 31338, "waiting");
        let q = tick(&places, 0);
        for id in ["j-1", "j-c"] {
            let j = job(&q, id);
            assert_eq!(
                (j.state.as_str(), j.cores, j.memory_need_mib),
                ("granted", 2, 2048),
                "before any history the defaults hold: {q:#?}"
            );
        }
        for (id, usec, gib) in [("j-1", 12_000_000u64, 4u64), ("j-c", 16_000_000, 8)] {
            let cg = job_cgroup(&places.cgroups, "web-main", id);
            std::fs::write(cg.join("cpu.stat"), format!("usage_usec {usec}\n")).unwrap();
            std::fs::write(cg.join("memory.peak"), format!("{}\n", gib << 30)).unwrap();
        }
        submit(&places, "j-1", 31337, "done");
        submit(&places, "j-c", 31338, "cancelled");
        let q = tick(&places, 4);
        assert_eq!(job(&q, "j-1").state, "done", "{q:#?}");
        assert_eq!(job(&q, "j-c").state, "cancelled", "{q:#?}");
        assert!(places.history().is_file(), "no history was written");

        submit_asking(&places, "j-2", 31339, "waiting", None);
        let limits = crate::jobs::Limits {
            cores: 4,
            max_cores_per_job: crate::jobs::DEFAULT_MAX_CORES_PER_JOB,
            oversubscribe: 1.5,
            mem_free_mib: Some(4096),
        };
        let at = DateTime::parse_from_rfc3339("2026-10-31T12:00:06Z")
            .unwrap()
            .with_timezone(&Utc);
        let q = crate::jobs::tick(
            &places,
            limits,
            &|b: &str| b.to_string(),
            at,
            &mut Rates::default(),
            &crate::jobs::machine::Busy::default(),
        )
        .unwrap()
        .0;
        let next = job(&q, "j-2");
        assert_eq!(
            (next.cores, next.min, next.memory_need_mib),
            (4, 3, 5120),
            "the finished run did not set the next run's ask and estimate: {q:#?}"
        );
        assert_eq!(next.state, "waiting", "{q:#?}");
        assert_eq!(next.reason, "memory: needs ~5 GB, 4 GB free", "{q:#?}");
    }

    /// **Boxes share the machine by the cores their running jobs were granted.**
    ///
    /// Two boxes and the containers' cgroup beside them. The box with a four-core job weighs 500,
    /// the box with none stays at 100 and is not written, and the containers' 50 is not touched.
    /// Through the tick: a box whose two-core job is granted weighs 300, and 100 again once it
    /// ends.
    ///
    /// What would make it fail: the tick never weighing the boxes (the sabotage that was run: the
    /// `weigh_boxes` call taken out of the tick, and the box stays at 100), a weight not following
    /// the grant, a box with nothing granted left at its old weight, or `containers` counted as a
    /// box.
    #[test]
    fn a_box_cgroup_weighs_what_its_running_jobs_were_granted() {
        let (_d, cgroups) = tree("cpu memory", true);
        for (name, leaf, weight) in [("api-main", true, "100"), ("containers", false, "50")] {
            std::fs::create_dir_all(cgroups.join(name)).unwrap();
            if leaf {
                std::fs::create_dir_all(cgroups.join(name).join(BOX_LEAF)).unwrap();
            }
            std::fs::write(cgroups.join(name).join("cpu.weight"), weight).unwrap();
        }
        std::fs::write(cgroups.join("web-main/cpu.weight"), "100").unwrap();
        let fs = Fake::default();
        let granted = BTreeMap::from([("web-main".to_string(), 4)]);
        weigh_boxes_with(&fs, &cgroups, &granted);
        assert_eq!(read(&cgroups.join("web-main/cpu.weight")), "500");
        assert_eq!(read(&cgroups.join("api-main/cpu.weight")), "100");
        assert_eq!(read(&cgroups.join("containers/cpu.weight")), "50");
        assert_eq!(fs.wrote.borrow().len(), 1, "{:?}", fs.wrote.borrow());
        assert_eq!(box_weight(0), 100);
        assert_eq!(box_weight(99), CPU_WEIGHT_MAX);
        assert_eq!(box_weight(500), CPU_WEIGHT_MAX);

        let (_d, places) = fleet(true);
        let boxcg = places.cgroups.join("web-main");
        std::fs::write(
            boxcg.join("cpu.weight"),
            "100
",
        )
        .unwrap();
        std::fs::write(
            boxcg.join(BOX_LEAF).join("cgroup.procs"),
            "31337
",
        )
        .unwrap();
        submit(&places, "j-w", 31337, "waiting");
        tick(&places, 0);
        assert_eq!(read(&boxcg.join("cpu.weight")), "300");
        submit(&places, "j-w", 31337, "done");
        tick(&places, 2);
        assert_eq!(read(&boxcg.join("cpu.weight")), "100");
    }

    /// **A box with no cgroup delegation still runs its jobs, unweighted as before, and says so.**
    ///
    /// What would make it fail: a refused placement holding the grant back (the job waits for
    /// ever on a box that can never have a job cgroup), or the refusal kept out of the view.
    #[test]
    fn a_box_without_delegation_still_runs_its_jobs_and_says_they_are_unmeasured() {
        let (_d, places) = fleet(false);
        std::fs::write(places.cgroups.join("web-main/cgroup.procs"), "31337\n").unwrap();
        submit(&places, "j-c", 31337, "waiting");
        tick(&places, 0);
        let view = crate::jobs::read_view(&places.states.join("web-main")).expect("no view");
        assert_eq!(view.jobs[0].state, "granted", "{view:#?}");
        assert!(
            view.jobs[0].reason.contains("unmeasured")
                && view.jobs[0].reason.contains("restarting"),
            "{view:#?}"
        );
        assert!(!job_cgroup(&places.cgroups, "web-main", "j-c").exists());

        // And with no box cgroup at all, liveness falls back to /proc: this test's own pid.
        let (_d2, places) = fleet(false);
        std::fs::remove_dir_all(places.cgroups.join("web-main")).unwrap();
        submit(&places, "j-d", std::process::id(), "waiting");
        let q = tick(&places, 0);
        assert_eq!(job(&q, "j-d").state, "granted", "{q:#?}");
        assert!(
            job(&q, "j-d").reason.contains("does not delegate"),
            "{q:#?}"
        );
    }

    /// **An idle job's cores go to a waiting job, and once it is busy again it holds them, and
    /// nothing more is granted until the busy jobs fit** (SKEIN-1469). Four cores, a ceiling of
    /// six. `j-idle` is granted four and is read using nothing; `j-wait`, asking four, waits with
    /// two free by the ceiling. Before [`crate::jobs::IDLE_AFTER`] it still waits; after it, the
    /// idle job's cores are lent and `j-wait` starts with four, eight granted in all, and both
    /// views say the idle job's cores are lent. Then `j-idle` uses half a core: it is not idle,
    /// still granted its four, the pool is eight held against a ceiling of six, and a one-core job
    /// that fits by use waits with nothing free.
    ///
    /// What would make it fail: idleness never counted (the sabotage that was run: `idle_secs`
    /// returning `None` always, and `j-wait` waits at 184 s, three minutes after the reading at
    /// 4 s); `IDLE_AFTER` not waited for (it starts at 100 s); a busy reading not ending the spell
    /// (the sabotage that was run: the `Some(_)` arm left empty, and the job still reads idle once
    /// busy; were that not asserted, it stays lent and `j-one` gets the two the ceiling has left);
    /// an idle job's grant taken back; the views saying nothing of it.
    #[test]
    fn an_idle_jobs_cores_are_lent_until_it_is_busy_again() {
        let (_d, places) = fleet(true);
        let leaf = places.cgroups.join("web-main").join(BOX_LEAF);
        std::fs::write(leaf.join("cgroup.procs"), "41001\n41002\n41003\n").unwrap();
        let ask = |id: &str, pid: u32, cores: u32| {
            let body = serde_json::json!({"id": id, "class": "test", "argv": ["cargo", "test"],
                                          "cwd": "/w", "pid": pid, "state": "waiting",
                                          "cores": cores});
            std::fs::write(
                places.requests.join("web-main").join(format!("{id}.json")),
                body.to_string(),
            )
            .unwrap();
        };
        let stat = |id: &str, usec: u64| {
            std::fs::write(
                job_cgroup(&places.cgroups, "web-main", id).join("cpu.stat"),
                format!("usage_usec {usec}\n"),
            )
            .unwrap();
        };
        let mut rates = Rates::default();
        ask("j-idle", 41001, 4);
        let q = tick_with(&places, 0, &mut rates);
        assert_eq!(job(&q, "j-idle").granted_cores, 4, "{q:#?}");
        stat("j-idle", 5_000);
        ask("j-wait", 41002, 4);
        // Its first reading, at 2 s, has no rate; the second, at 4 s, reads it idle.
        tick_with(&places, 2, &mut rates);
        let q = tick_with(&places, 4, &mut rates);
        assert_eq!(
            job(&q, "j-idle").idle_since,
            "2026-10-31T12:00:04Z",
            "{q:#?}"
        );
        let q = tick_with(&places, 100, &mut rates);
        assert_eq!(job(&q, "j-wait").state, "waiting", "lent too soon: {q:#?}");
        assert_eq!(job(&q, "j-wait").reason, "waiting for 4 cores (2 free)");

        let q = tick_with(&places, 184, &mut rates);
        assert_eq!(
            job(&q, "j-wait").state,
            "granted",
            "the idle job's cores were not lent: {q:#?}"
        );
        assert_eq!(job(&q, "j-wait").granted_cores, 4, "{q:#?}");
        assert_eq!(job(&q, "j-idle").state, "granted", "{q:#?}");
        assert_eq!(job(&q, "j-idle").granted_cores, 4, "{q:#?}");
        let view = crate::jobs::read_view(&places.states.join("web-main")).expect("no view");
        let idle = view.jobs.iter().find(|j| j.id == "j-idle").unwrap();
        assert_eq!(idle.reason, "idle 3m, its cores lent", "{view:#?}");
        let listed = || -> crate::jobs::FleetView {
            let list = std::fs::read_to_string(crate::jobs::fleet_view_path(&places)).unwrap();
            serde_json::from_str(&list).unwrap()
        };
        let fleet = listed();
        assert_eq!((fleet.granted, fleet.lent), (8, 4), "{fleet:#?}");
        let rows: Vec<(&str, Option<i64>)> = fleet
            .jobs
            .iter()
            .map(|j| (j.id.as_str(), j.idle_secs))
            .collect();
        assert_eq!(rows, [("j-idle", Some(180)), ("j-wait", None)]);

        // `j-wait` read once at nothing, then both jobs at half a core: busy, and the pool is
        // held past its ceiling.
        stat("j-wait", 0);
        tick_with(&places, 186, &mut rates);
        stat("j-idle", 1_005_000);
        stat("j-wait", 1_000_000);
        ask("j-one", 41003, 1);
        let q = tick_with(&places, 188, &mut rates);
        assert_eq!(job(&q, "j-idle").state, "granted", "{q:#?}");
        assert_eq!(
            job(&q, "j-idle").granted_cores,
            4,
            "its grant was taken back: {q:#?}"
        );
        assert_eq!(
            job(&q, "j-idle").idle_since,
            "",
            "still idle when busy: {q:#?}"
        );
        assert_eq!(
            job(&q, "j-one").state,
            "waiting",
            "granted past the ceiling while the busy jobs do not fit: {q:#?}"
        );
        assert_eq!(job(&q, "j-one").reason, "waiting for 1 core (0 free)");
        let view = crate::jobs::read_view(&places.states.join("web-main")).expect("no view");
        let busy = view.jobs.iter().find(|j| j.id == "j-idle").unwrap();
        assert_eq!(busy.reason, "", "{view:#?}");
        let fleet = listed();
        let pool = (fleet.granted, fleet.lent, fleet.free);
        assert_eq!(pool, (8, 0, 0), "{fleet:#?}");
        assert!(
            fleet.jobs.iter().all(|j| j.idle_secs.is_none()),
            "{fleet:#?}"
        );
    }
}

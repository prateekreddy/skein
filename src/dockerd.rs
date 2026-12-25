//! The Docker daemon coming back is a blip, not a fleet restart — and what the kernel says about
//! memory pressure while it runs.
//!
//! **Why skein owns this at all.** `dockerd` runs in the fleet sandbox with pid 1 for a parent and
//! nothing supervising it, so a container that gets it killed costs a rebuild of the *whole fleet*
//! to recover one process. Something long-lived inside the sandbox has to watch it.
//!
//! **Why in the server.** `skein-server` is the long-lived in-sandbox process, so the watchdog and
//! [`counters`] live with it (docs/decisions/five-nouns-replace-the-primitives.md §13a,
//! SKEIN-521): no separate agent survives a host-to-guest hop that does not happen.
//!
//! ## The decisions, and why each is the way it is
//!
//! Every collaborator is injected ([`World`]) so the behaviour can be driven without a daemon:
//! finding it, reading its argv, spawning it, the clock, the sleep, and the shield. What is left in
//! [`Watch::look`] is the decision, which is the part worth asserting — `tests/docker_watchdog.rs`
//! drives all seven of them.
//!
//! **The daemon is known by who started it, not by its name** ([`pids_named`]). Boxes share the
//! process list, and a restart runs what it read there as root.
//!
//! **The argv is refreshed on every pass, not remembered once.** If something else restarts dockerd
//! with different arguments, the truth is whatever is running now.
//!
//! **A daemon that was never seen is reported, not guessed at.** There is no default command line
//! worth inventing: a wrong one starts a daemon nobody configured.
//!
//! **The grace before a restart is what lets another supervisor win.** `PPID 1` says nothing about
//! whether init spawned dockerd or merely reaped it, so something unseen may be supervising it, and
//! two dockerds is a worse failure than none.
//!
//! **The backoff doubles on success as well as on failure.** A daemon that starts and dies
//! immediately would otherwise be respawned every grace period for ever, which is the busy loop
//! this exists to avoid.

use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often a pass runs when nothing is wrong.
pub const POLL: Duration = Duration::from_secs(5);

/// How long anything else that supervises the daemon has to win the race.
pub const GRACE: Duration = Duration::from_secs(20);

/// The ceiling the backoff doubles towards.
pub const BACKOFF_MAX: Duration = Duration::from_secs(300);

/// What the daemon's `oom_score_adj` is lowered to. Halves its badness to the global killer.
pub const OOM_SCORE: i32 = -500;

/// The processes worth shielding: the daemon and the runtime it drives.
pub const PROCESSES: [&str; 2] = ["dockerd", "containerd"];

/// The cgroups whose pressure is worth reading, and what each one answers.
///
///   * `skein` — the whole workload's ceiling: the boxes and the containers they start.
///   * `skein/containers` — a runaway container, once it has a ceiling of its own to hit.
///   * `docker` — the daemon itself, which is uncapped, so only its kills matter here.
pub const WATCHED: [&str; 3] = ["skein", "skein/containers", "docker"];

/// What one pass did. The word a test asserts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The daemon is there. Its argv was refreshed and its shield renewed.
    Alive,
    /// It was gone and this brought it back.
    Restarted,
    /// It was gone and something else brought it back during the grace.
    Recovered,
    /// It was gone, this tried, and the spawn failed.
    Failed,
    /// It is gone and no command line was ever seen, so there is nothing to bring back.
    Unknown,
}

impl Verdict {
    /// The word, for a test and for a log line.
    pub fn word(self) -> &'static str {
        match self {
            Verdict::Alive => "alive",
            Verdict::Restarted => "restarted",
            Verdict::Recovered => "recovered",
            Verdict::Failed => "failed",
            Verdict::Unknown => "unknown",
        }
    }
}

/// Find the running daemon, or say there is none.
pub type Find = Box<dyn FnMut() -> Option<u32> + Send>;
/// Read one pid's command line.
pub type ArgvOf = Box<dyn FnMut(u32) -> Option<Vec<String>> + Send>;
/// Start the daemon again. `Err` is a restart that did not happen.
pub type Spawn = Box<dyn FnMut(&[String]) -> Result<(), String> + Send>;
/// Every pid of the fleet's own whose `comm` is one of these names.
pub type Kin = Box<dyn FnMut(&[&str]) -> Vec<u32> + Send>;
/// Lower one pid's `oom_score_adj`, and say whether it took.
pub type Shield = Box<dyn FnMut(u32) -> bool + Send>;

/// Everything [`Watch`] reaches outside itself, so a test can be the outside.
pub struct World {
    /// The running daemon's pid, or `None`.
    pub find: Find,
    /// The command line that pid was started with.
    pub argv_of: ArgvOf,
    /// Start it again, detached. `Err` is a restart that did not happen.
    pub spawn: Spawn,
    /// The clock, for the restart stamp.
    pub now: Box<dyn FnMut() -> String + Send>,
    /// The grace, and the backoff. Shared, so it can be called while nothing holds the [`Watch`].
    pub sleep: Arc<dyn Fn(Duration) + Send + Sync>,
    /// Where a line a person should read goes.
    pub log: Box<dyn FnMut(&str) + Send>,
    /// Every pid of the fleet's own whose `comm` is one of these.
    pub kin: Kin,
    /// Lower one pid's `oom_score_adj`. `true` when it now reads what was asked.
    pub shield: Shield,
}

impl World {
    /// The real one: `/proc`, `sudo` and the wall clock.
    pub fn real() -> World {
        World {
            find: Box::new(|| daemon_pid("/proc")),
            argv_of: Box::new(|pid| daemon_argv(pid, "/proc")),
            spawn: Box::new(start_detached),
            now: Box::new(|| chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()),
            sleep: Arc::new(std::thread::sleep),
            log: Box::new(|line| eprintln!("{line}")),
            kin: Box::new(|names| pids_named(names, "/proc")),
            shield: Box::new(|pid| shield(pid, OOM_SCORE, "/proc")),
        }
    }
}

/// The watchdog: watch the daemon, remember how it was started, and bring it back when nothing else
/// does.
pub struct Watch {
    world: World,
    /// The last command line seen, which is what a restart uses.
    pub argv: Option<Vec<String>>,
    /// How many times *this* watchdog has brought it back.
    pub restarts: u64,
    /// When it last did, in UTC.
    pub last_restart: String,
    /// How many of [`PROCESSES`] are shielded as of the last pass.
    pub shielded: usize,
    /// One line about the current state, for the reading below.
    pub note: String,
    /// Why the last restart this watchdog tried did not happen, while that is still the state:
    /// empty once the daemon is back by any hand. What the health report reads (SKEIN-1591), so a
    /// repair that failed is a sentence in the Inbox and not only a line in a log.
    pub failed: String,
    /// Whether it is gone and the wait before starting it again is running.
    pub waiting: bool,
    /// Whether [`USER_UNIT`] is what runs the daemon here, so that it can be started by name when no
    /// command line was ever seen.
    pub by_unit: bool,
    /// Whether this started it and has not seen it running since.
    unproven: bool,
    backoff: Duration,
    complained: bool,
}

impl Watch {
    /// A watchdog over the given world.
    pub fn over(world: World) -> Watch {
        Watch {
            world,
            argv: None,
            restarts: 0,
            last_restart: String::new(),
            shielded: 0,
            note: "watching".into(),
            failed: String::new(),
            waiting: false,
            by_unit: false,
            unproven: false,
            backoff: GRACE,
            complained: false,
        }
    }

    /// A watchdog over the real `/proc`.
    pub fn real() -> Watch {
        Watch::over(World::real())
    }

    /// What the reading carries. Small on purpose — this is a fact, not a diagnosis.
    pub fn snapshot(&mut self) -> serde_json::Value {
        json!({
            "pid": (self.world.find)(),
            "restarts": self.restarts,
            "last_restart": self.last_restart,
            "argv_known": self.argv.is_some(),
            "shielded": self.shielded,
            "note": self.note,
            "failed": self.failed,
            "waiting": self.waiting,
        })
    }

    /// One pass, waiting where it stands: [`Watch::begin`], the wait it asks for, and
    /// [`Watch::finish`].
    pub fn look(&mut self) -> Verdict {
        match self.begin() {
            Step::Done(verdict) => verdict,
            Step::Wait(how_long) => {
                (self.world.sleep)(how_long);
                self.finish()
            }
        }
    }

    /// The part of a pass before its wait: all of it, unless the daemon is gone and can be started.
    fn begin(&mut self) -> Step {
        if let Some(pid) = (self.world.find)() {
            // Refreshed rather than remembered once: if something else restarts dockerd with
            // different arguments, the truth is whatever is running now.
            if let Some(argv) = (self.world.argv_of)(pid) {
                self.argv = Some(argv);
            }
            self.note = "watching".into();
            self.failed.clear();
            self.unproven = false;
            self.backoff = GRACE;
            self.complained = false;
            // Every pass, not once. A restarted daemon is a new pid, and a shield that does not
            // survive the restart it exists for is not one. Cheap: two `/proc` reads that return
            // early once the value is already what was asked for.
            let kin = (self.world.kin)(&PROCESSES);
            self.shielded = kin.into_iter().filter(|p| (self.world.shield)(*p)).count();
            return Step::Done(Verdict::Alive);
        }

        if self.argv.is_none() && !self.by_unit {
            // Nothing to bring back. Said once, because a line every five seconds is noise and the
            // condition does not change on its own.
            if !self.complained {
                self.complained = true;
                (self.world.log)(
                    "skein: dockerd is not running and skein never saw it, so it has no command \
                     line to restart it with. Rebuild or restart the fleet.",
                );
            }
            self.note = "gone, and no command line was ever seen".into();
            return Step::Done(Verdict::Unknown);
        }

        // The grace. Anything else that supervises this daemon gets to win, because two dockerds is
        // a worse failure than none — and a `PPID 1` says nothing about whether such a thing exists.
        self.note = "gone, and waiting for something else to start it".into();
        self.waiting = true;
        // A start that was accepted is not a daemon that runs: one that exits at once, or a unit
        // whose start fails after `systemctl` has answered, is told by its absence here.
        if self.unproven {
            self.failed = "it was started, and is not running".into();
        }
        Step::Wait(self.backoff)
    }

    /// The part of a pass after its wait: start the daemon, unless something else has.
    fn finish(&mut self) -> Verdict {
        self.waiting = false;
        let argv = self.argv.clone().unwrap_or_default();
        let unproven = self.unproven;
        if (self.world.find)().is_some() {
            self.note = "something else restarted it".into();
            self.failed.clear();
            self.unproven = false;
            return Verdict::Recovered;
        }

        if let Err(e) = (self.world.spawn)(&argv) {
            self.note = format!("restart failed: {e}");
            self.failed = e.clone();
            (self.world.log)(&format!("skein: could not restart dockerd: {e}"));
            self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
            return Verdict::Failed;
        }

        self.restarts += 1;
        self.unproven = true;
        self.last_restart = (self.world.now)();
        self.note = "restarted by skein".into();
        // The one before it did not come up, so this one is not believed until it is seen.
        if !unproven {
            self.failed.clear();
        }
        let said = format!(
            "skein: dockerd was gone; restarted it ({} so far)",
            self.restarts
        );
        (self.world.log)(&said);
        // Backed off even on success: a daemon that starts and dies immediately would otherwise be
        // respawned every grace period for ever, which is the busy loop this exists to avoid.
        self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
        Verdict::Restarted
    }
}

/// What the first part of a pass came to.
enum Step {
    /// The pass is over.
    Done(Verdict),
    /// The daemon is gone: wait this long, then [`Watch::finish`].
    Wait(Duration),
}

/// A [`Watch`] that one thread runs and others read. **No reader waits out a pass's sleep**, up to
/// five minutes: the state is held for the parts of a pass on either side of it and not across it.
/// `pass` is held for all of it, so two passes never run at once.
pub struct Watchdog {
    pass: Mutex<()>,
    watch: Mutex<Option<Watch>>,
}

impl Watchdog {
    /// One that has not looked yet, and watches the real `/proc` when it does.
    pub const fn new() -> Watchdog {
        Watchdog {
            pass: Mutex::new(()),
            watch: Mutex::new(None),
        }
    }

    /// One over the given watch.
    pub fn over(watch: Watch) -> Watchdog {
        Watchdog {
            pass: Mutex::new(()),
            watch: Mutex::new(Some(watch)),
        }
    }

    /// One pass, `by_unit` as [`Watch::by_unit`] says. `Err` is a state another pass panicked over.
    pub fn look(&self, by_unit: bool) -> Result<Verdict, String> {
        // It guards no state, so a pass that panicked leaves nothing wrong behind it here.
        let _one = self.pass.lock().unwrap_or_else(|e| e.into_inner());
        let poisoned = || "the docker watchdog's state is poisoned".to_string();
        let (how_long, sleep) = {
            let mut held = self.watch.lock().map_err(|_| poisoned())?;
            let watch = held.get_or_insert_with(Watch::real);
            watch.by_unit = by_unit;
            match watch.begin() {
                Step::Done(verdict) => return Ok(verdict),
                Step::Wait(how_long) => (how_long, watch.world.sleep.clone()),
            }
        };
        sleep(how_long);
        let mut held = self.watch.lock().map_err(|_| poisoned())?;
        Ok(held.get_or_insert_with(Watch::real).finish())
    }

    /// What the last pass, or the one running, found. `null` before the first.
    pub fn snapshot(&self) -> serde_json::Value {
        match self.watch.lock() {
            Ok(mut held) => match held.as_mut() {
                Some(watch) => watch.snapshot(),
                None => serde_json::Value::Null,
            },
            Err(_) => serde_json::Value::Null,
        }
    }
}

impl Default for Watchdog {
    fn default() -> Watchdog {
        Watchdog::new()
    }
}

/// The one watchdog this process runs, so the reading and the loop are the same state.
static WATCH: Watchdog = Watchdog::new();

/// What the watchdog last found about the daemon, for the health report's repairs.
///
/// `null` until the loop has started, which is honest: a snapshot from a watchdog that has never
/// looked would be a fact nobody established.
pub fn snapshot() -> serde_json::Value {
    WATCH.snapshot()
}

/// One look at the daemon, as a pass: what `skein-server`'s watchdog thread runs every [`POLL`]
/// and records on the reconciler registry beside its reason for running by itself (SKEIN-1523).
/// Gone and brought back, or back by itself, is a gap closed; gone with the restart failed is a
/// failure. Gone with no command line ever seen is nothing to keep, as on a fleet with no Docker,
/// unless `by_unit`: there the daemon is [`USER_UNIT`], which is started by name.
///
/// A stumble is reported and the next look runs: a watchdog that dies of one bad pass is no
/// watchdog, which is the same reasoning the daemon's own restart is built on.
///
/// **`ours` false, and it does not look**: the daemon it would shield, and start again when it is
/// gone, is this machine's and not the caller's to keep. A server a test started says so. Handed in
/// rather than asked for, as `by_unit` is, so this module keeps its empty depends-on row.
pub fn look_once(ours: bool, by_unit: bool) -> Result<Vec<String>, String> {
    if !ours {
        return Ok(Vec::new());
    }
    match WATCH.look(by_unit)? {
        Verdict::Alive | Verdict::Unknown => Ok(Vec::new()),
        Verdict::Restarted => Ok(vec!["dockerd was gone, and was started again".into()]),
        Verdict::Recovered => Ok(vec!["dockerd was gone, and came back by itself".into()]),
        Verdict::Failed => Err("dockerd is gone, and starting it again failed".into()),
    }
}

/// The running dockerd's pid, or `None`.
///
/// Read from `/proc` rather than from `/run/docker.pid`, because the pidfile is exactly what a
/// crash leaves behind: a number naming a process that is gone, or worse, one since reused.
pub fn daemon_pid(proc: &str) -> Option<u32> {
    pids_named(&["dockerd"], proc).into_iter().next()
}

/// Every pid whose `comm` is one of `names` and which is the fleet's own daemon's ([`is_the_fleets`]).
///
/// The name alone says nothing: boxes share the process list, and a process chooses its own name.
/// What this returns is what a restart copies its command line from and what is shielded from the
/// out-of-memory killer, so a box's process is never in it.
pub fn pids_named(names: &[&str], proc: &str) -> Vec<u32> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(proc) else {
        return found;
    };
    let me = effective_uid();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        // It exited between the listing and the read, which is ordinary.
        if let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) {
            if names.contains(&comm.trim()) && is_the_fleets(&entry.path(), me) {
                found.push(pid);
            }
        }
    }
    found.sort_unstable();
    found
}

/// Whether the process at `/proc/<pid>` was started by the sandbox and not by a box, by one of two
/// things a box's own processes cannot choose: they run as skein's user, `me`, and cannot write the
/// cgroup tree (`fleet::walls`).
///
/// **It does not hold against a container a box starts through the Docker socket**, which every box
/// but a visiting one has by decision (docs/threat-model.md). In an sbx sandbox a root container in
/// the host's PID namespace passes, and it is root in the sandbox already. In the VM a container
/// given the cgroup tree can move itself into the unit's cgroup; it is still only skein's user, and
/// passing gets it shielded and nothing run, since the unit is started by name.
///
/// - **Root's.** The daemon runs as root in an sbx sandbox. A daemon run in an
///   ordinary container is root's too, and is told apart by its PID namespace: `NSpid` gives it a
///   second number.
/// - **In [`USER_UNIT`]'s cgroup.** A rootless daemon runs as skein's user, and the user manager
///   started it there, with its containerd.
fn is_the_fleets(process: &std::path::Path, me: Option<u32>) -> bool {
    let read = |file: &str| std::fs::read_to_string(process.join(file)).unwrap_or_default();
    let status = read("status");
    let field = |name: &str| -> Vec<&str> {
        status
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .map(|v| v.split_whitespace().collect())
            .unwrap_or_default()
    };
    if field("Uid:") == ["0"; 4] && field("NSpid:").len() == 1 {
        return true;
    }
    let Some(me) = me else { return false };
    let unit = format!("0::/user.slice/user-{me}.slice/user@{me}.service/app.slice/{USER_UNIT}");
    read("cgroup").lines().any(|line| {
        line.strip_prefix(&unit)
            .is_some_and(|below| below.is_empty() || below.starts_with('/'))
    })
}

/// The command line dockerd was started with, while there is still a dockerd to ask.
///
/// This is the whole reason the watchdog polls rather than waiting to be told: `/proc/<pid>/cmdline`
/// is readable now and gone the moment it matters. Remembering it while the daemon is healthy is
/// what makes bringing it back an option — and not remembering it is a fact to report rather than a
/// reason to guess at a command line.
pub fn daemon_argv(pid: u32, proc: &str) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("{proc}/{pid}/cmdline")).ok()?;
    let argv: Vec<String> = raw
        .split(|b| *b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect();
    (!argv.is_empty()).then_some(argv)
}

/// Make the global OOM killer look elsewhere first. `true` if it now reads what was asked.
///
/// Lowering `oom_score_adj` needs privilege, so this falls back to `sudo` exactly as the restart
/// does — and **reads the value back rather than trusting the write**, because the failure is
/// silent: a refused write and a successful one both return without complaint through a shell.
pub fn shield(pid: u32, score: i32, proc: &str) -> bool {
    let path = format!("{proc}/{pid}/oom_score_adj");
    let reads =
        |path: &str| -> Option<i32> { std::fs::read_to_string(path).ok()?.trim().parse().ok() };
    match reads(&path) {
        // Already shielded, by us or by whoever started it.
        Some(had) if had <= score => return true,
        // Not readable at all is a pid that has gone, not a shield that failed to take.
        None => return false,
        Some(_) => {}
    }
    if std::fs::write(&path, score.to_string()).is_err() {
        let _ = std::process::Command::new("sudo")
            .args(["-n", "sh", "-c", &format!("echo {score} > {path}")])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    reads(&path).is_some_and(|now| now <= score)
}

/// Spawn it detached, so it outlives this process as a daemon started any other way would.
///
/// `sudo` only when skein is not already root — dockerd needs root, and asking for it when it is
/// already held would fail on a sandbox with no sudo rather than work.
///
/// No `argv` is a daemon never seen that a unit runs: only the unit can start it, so its manager is
/// asked whatever it says of the unit, and a manager that cannot be reached is the error.
fn start_detached(argv: &[String]) -> Result<(), String> {
    let root = effective_uid() == Some(0);
    // Rootless (SKEIN-2016, SKEIN-2017): the daemon is a unit of this user's own manager, so the
    // manager starts it, with no `sudo`, rather than a second copy beside the unit it would fight.
    if !root && (argv.is_empty() || user_manager_runs_docker()) {
        return user_systemctl(&["start", "--no-block", USER_UNIT]);
    }
    if argv.is_empty() {
        return Err("no command line to start it with was ever seen".into());
    }
    let (program, rest): (&str, Vec<&str>) = match root {
        true => (
            argv[0].as_str(),
            argv[1..].iter().map(String::as_str).collect(),
        ),
        false => (
            "sudo",
            std::iter::once("-n")
                .chain(argv.iter().map(String::as_str))
                .collect(),
        ),
    };
    std::process::Command::new(program)
        .args(rest)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The user unit a rootless daemon runs as (the fleet image's `/etc/systemd/user/docker.service`).
pub const USER_UNIT: &str = "docker.service";

/// Whether this user's own systemd manager has [`USER_UNIT`]: the daemon is rootless, and the
/// manager is what starts it. Asked of the manager rather than of a file, so a sandbox whose user
/// has no manager at all, as an sbx one, says no.
fn user_manager_runs_docker() -> bool {
    user_systemctl(&["cat", USER_UNIT]).is_ok()
}

/// `systemctl --user <args>`, which returns at once (`cat`, `start --no-block`), with the runtime directory the manager's bus is in: a
/// process started outside a login session, as skein-server is, may not have it set.
fn user_systemctl(args: &[&str]) -> Result<(), String> {
    let runtime = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| format!("/run/user/{}", effective_uid().unwrap_or(u32::MAX)));
    let out = std::process::Command::new("systemctl")
        .arg("--user")
        .args(args)
        .env("XDG_RUNTIME_DIR", &runtime)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    match out.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

/// This process's **effective** uid, read from `/proc/self/status` rather than through a C call.
///
/// The field is `Uid: <real> <effective> <saved> <fs>`, and the effective one is what decides
/// whether `sudo` is needed — which is the question, since asking for privilege already held fails
/// on a sandbox with no sudo rather than working. `None` is "could not tell", and the caller treats
/// that as not-root: reaching for `sudo` unnecessarily fails loudly, while skipping it when it was
/// needed fails silently at the daemon.
fn effective_uid() -> Option<u32> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// What the kernel says about memory pressure, read straight out of the filesystem.
///
/// **Free, and that is the property that matters.** These are file reads with no subprocess, which
/// is what lets skein ask for them without the board's tick paying for it — see
/// `tests/board_cost.rs`, which measures exactly that, and `signal::cost`, which declares it.
///
/// Everything here is a counter **since this boot**. Nothing is interpreted: a rate is
/// `fleet::pressure`'s business, because only it knows when it last looked.
pub fn counters(cgroup: &str, vmstat: &str) -> serde_json::Value {
    counters_with(cgroup, vmstat, "skein", "skein/containers")
}

/// [`counters`], with the fleet's and the containers' cgroups where this fleet has them: `fleet`
/// is read for `skein` and `containers` for `skein/containers`, and the reading keeps those keys.
/// Under rootless Docker the containers are in agent's user manager's `skein-containers.slice`
/// (`fleet::containers_cgroup_rel`), and the fleet's ceiling may be on its `skein.slice`
/// (`fleet::fleet_cgroup_rel`, SKEIN-2020).
pub fn counters_with(
    cgroup: &str,
    vmstat: &str,
    fleet: &str,
    containers: &str,
) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    for name in WATCHED {
        let rel = match name {
            "skein" => fleet,
            "skein/containers" => containers,
            _ => name,
        };
        let base = format!("{cgroup}/{rel}");
        let mut here = serde_json::Map::new();
        let Ok(events) = std::fs::read_to_string(format!("{base}/memory.events")) else {
            // A fleet without this cgroup is not a fleet with a problem to report.
            continue;
        };
        for line in events.lines() {
            if let Some((key, value)) = line.split_once(' ') {
                if let Ok(n) = value.trim().parse::<u64>() {
                    here.insert(key.to_string(), json!(n));
                }
            }
        }
        // `memory.events` is HIERARCHICAL — every field counts the whole subtree, so a container's
        // OOM appears in `skein/containers`, again in `skein`, and again in the VM-wide vmstat.
        // `memory.events.local` is the same fields for THIS cgroup alone, which is the only shape a
        // per-cgroup figure can honestly be built from (FLEET-9).
        //
        // Its absence is tolerated rather than fatal: this file is newer than `memory.events`
        // (Linux 5.2), and a kernel without it is a fleet whose subtree totals are still worth
        // reporting rather than one to drop from the reading.
        if let Ok(local) = std::fs::read_to_string(format!("{base}/memory.events.local")) {
            for line in local.lines() {
                if let Some((key, value)) = line.split_once(' ') {
                    if let Ok(n) = value.trim().parse::<u64>() {
                        here.insert(format!("local_{key}"), json!(n));
                    }
                }
            }
        }
        for field in ["memory.current", "memory.max"] {
            if let Ok(v) = std::fs::read_to_string(format!("{base}/{field}")) {
                here.insert(field.to_string(), json!(v.trim()));
            }
        }
        out.insert(name.to_string(), serde_json::Value::Object(here));
    }
    // The kernel's own tally, which is what says whether anything was killed OUTSIDE the cgroups
    // skein wrote — the case that took the daemon down and left no trace in any of them.
    if let Ok(text) = std::fs::read_to_string(vmstat) {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("oom_kill ") {
                if let Ok(n) = rest.trim().parse::<u64>() {
                    out.insert("vmstat_oom_kill".into(), json!(n));
                }
                break;
            }
        }
    }
    serde_json::Value::Object(out)
}

/// The whole reading `fleet::pressure` rates: the daemon, and what the kernel says.
///
/// The same two halves the deleted agent's `/machine` answered with, under the same two keys, so
/// `fleet::rate_between` reads it unchanged.
///
/// `cgroups` is the cgroup mount, handed in by the caller from `util::cgroup_root`, whose guard a
/// test must pin (SKEIN-1840) — handed in rather than asked for, so this module keeps its empty
/// depends-on row. `containers` is the containers' cgroup below it, [`counters_with`]'s.
pub fn reading(cgroups: &str, fleet: &str, containers: &str) -> serde_json::Value {
    json!({
        "docker": snapshot(),
        "pressure": counters_with(cgroups, "/proc/vmstat", fleet, containers),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The counters are read for what the kernel writes, and the hierarchical trap is not fallen
    /// into.
    ///
    /// `memory.events` in cgroup v2 counts the whole SUBTREE, so a container's OOM lands in
    /// `skein/containers`, again in `skein`, and again in `/proc/vmstat`. Summing them reported one
    /// kill as three, and the number is what the board shows somebody deciding whether to raise a
    /// ceiling (FLEET-9). `memory.events.local` is the per-cgroup half, kept under a `local_`
    /// prefix so a reader can tell which it has.
    ///
    /// **What makes this fail**: adding the per-cgroup figures together, or dropping the vmstat
    /// tally that `fleet::rate_between` reads `killed` from — which is the one number that needs no
    /// assumption about which cgroup a process was in when the kernel took it.
    #[test]
    fn the_counters_are_read_per_cgroup_and_the_kernels_own_tally_is_kept() {
        let dir = crate::testutil::tempdir();
        for name in WATCHED {
            let base = dir.join("cgroup").join(name);
            std::fs::create_dir_all(&base).unwrap();
            std::fs::write(
                base.join("memory.events"),
                "low 0\nhigh 7\nmax 1\noom 2\noom_kill 3\n",
            )
            .unwrap();
            std::fs::write(base.join("memory.current"), "1234\n").unwrap();
        }
        // Only one of them has the newer per-cgroup file, which is the tolerance the reading needs:
        // it is Linux 5.2+, and a kernel without it still has subtree totals worth reporting.
        std::fs::write(
            dir.join("cgroup/skein/memory.events.local"),
            "high 2\noom_kill 1\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("vmstat"),
            "nr_free_pages 100\noom_kill 5\npgfault 9\n",
        )
        .unwrap();

        let got = counters(
            &dir.join("cgroup").to_string_lossy(),
            &dir.join("vmstat").to_string_lossy(),
        );

        // The three cgroups `fleet::rate_between` names, each with its own figure rather than a sum.
        assert_eq!(got["skein"]["high"], 7);
        assert_eq!(got["skein/containers"]["high"], 7);
        assert_eq!(got["docker"]["oom_kill"], 3);
        // Per-cgroup, kept apart from the subtree total under its own prefix.
        assert_eq!(got["skein"]["local_high"], 2);
        assert!(
            got["skein/containers"].get("local_high").is_none(),
            "a cgroup with no local file grew one: {got}"
        );
        // A string, because it may be the literal `max` — a number would have to invent something
        // for that, and `max` is what an uncapped cgroup actually says.
        assert_eq!(got["skein"]["memory.current"], "1234");
        // The kernel's own tally, which is what `killed` is derived from.
        assert_eq!(got["vmstat_oom_kill"], 5);
    }

    /// A fleet without these cgroups is not a fleet with a problem to report.
    #[test]
    fn a_missing_cgroup_contributes_nothing_rather_than_failing_the_reading() {
        let got = counters("/skein-no-such-cgroup-root", "/skein-no-such-vmstat");
        assert_eq!(
            got,
            serde_json::json!({}),
            "an absent cgroup tree produced something other than an empty reading: {got}"
        );
    }
}

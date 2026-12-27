//! The heavy-work wrapper, `skein-job` (SKEIN-1388), run as an agent runs it: the shipped bytes,
//! by `python3`, against skein's real scheduler (`skein::jobs::tick`) looping beside it as
//! skein-server's loop would, and the kernel's real `/proc` and cgroup files.
//!
//! Nothing here touches a live fleet: the drop-box, the box's state and the queue are a scratch
//! directory, and the box's heavy lock is a file of the test's own (`SKEIN_JOB_LOCK`), never the
//! `/var/tmp/skein-lanes-heavy.lock` the lanes running this suite hold.

// Every test here is Linux's, and the helpers are theirs: the wrapper reads /proc/<pid>/status
// and /proc/locks, one test reads the job's /proc/self/cgroup and the box's cgroup.procs (cgroup
// v2), and one holds the lock with util-linux `flock`. `tests/platform_gates.rs`' `GATED` list
// covers the library's tests, not this binary's, so the reasons are here.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

mod common;

use common::{cgroups_delegable, skip, Scratch};
use std::fs;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WRAPPER: &str = include_str!("../src/plugin/bin/skein-job");

/// A fleet of one box in a scratch directory, with the scheduler ticking over it.
struct Fleet {
    dir: Scratch,
    name: String,
    places: skein::jobs::Places,
    /// The memory the scheduler reads as free, in MiB; `None`, as made, for unread.
    mem_free: Arc<Mutex<Option<u64>>>,
    stop: Arc<AtomicBool>,
    ticking: Option<std::thread::JoinHandle<()>>,
}

/// A box name no other test here has, in this run or in another at the same time.
///
/// Every fleet here takes its name from this one place. A stop ends the processes marked with its
/// job's box and id, wherever on the machine they run, and the tests run beside each other with ids
/// they choose themselves (`j-hold`): the box is what keeps one test's stop off another's job.
fn box_of_its_own() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("web-{}-{n}", std::process::id())
}

impl Fleet {
    /// A box of its own ([`box_of_its_own`]), whose cgroups are under `cgroups`, on a machine of
    /// `cores` cores with no oversubscription and memory unread.
    fn new(prefix: &str, cgroups: PathBuf, cores: u32) -> Fleet {
        Fleet::of_box(prefix, &box_of_its_own(), cgroups, cores)
    }

    /// [`Fleet::new`] for a box that already has a name: one whose cgroup was made first.
    fn of_box(prefix: &str, name: &str, cgroups: PathBuf, cores: u32) -> Fleet {
        // A test that fails while a job waits leaves its wrapper and the job, some of them for ever:
        // the file a job waits for is then never made.
        let dir = Scratch::temp(prefix).quiesce_with(common::end_everything_under);
        fs::write(dir.path().join("skein-job"), WRAPPER).unwrap();
        let places = skein::jobs::Places {
            requests: dir.path().join("fleet/.skein/jobs/requests"),
            states: dir.path().join("home/boxes"),
            queue: dir.path().join("home/jobs/queue.json"),
            cgroups,
        };
        fs::create_dir_all(places.requests.join(name)).unwrap();
        fs::create_dir_all(places.states.join(name).join("signals")).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let mem_free = Arc::new(Mutex::new(None));
        let ticking = {
            let (places, stop, mem_free) = (places.clone(), stop.clone(), mem_free.clone());
            std::thread::spawn(move || {
                // Held across ticks, as skein-server's loop holds it.
                let mut rates = skein::jobs::cgroup::Rates::default();
                while !stop.load(Ordering::Relaxed) {
                    let limits = skein::jobs::Limits {
                        cores,
                        max_cores_per_job: skein::jobs::DEFAULT_MAX_CORES_PER_JOB,
                        oversubscribe: 1.0,
                        mem_free_mib: *mem_free.lock().unwrap(),
                    };
                    let _ = skein::jobs::tick(
                        &places,
                        limits,
                        &|b| b.to_string(),
                        chrono::Utc::now(),
                        &mut rates,
                        &skein::jobs::machine::Busy::default(),
                    );
                    std::thread::sleep(Duration::from_millis(100));
                }
            })
        };
        Fleet {
            dir,
            name: name.to_string(),
            places,
            mem_free,
            stop,
            ticking: Some(ticking),
        }
    }

    /// `skein-job` as box `self.name` would run it, with its own lock and no inherited job.
    fn wrapper(&self) -> Command {
        let mut c = Command::new("python3");
        c.arg(self.dir.path().join("skein-job"))
            .env("SKEIN_BOX", &self.name)
            .env("SKEIN_FLEET_ROOT", self.dir.path().join("fleet"))
            // Not read by the wrapper; pinned so nothing it starts could reach the real ~/.skein.
            .env("SKEIN_HOME", self.dir.path().join("home"))
            .env("SKEIN_STATE", self.places.states.join(&self.name))
            .env("SKEIN_JOB_LOCK", self.lock())
            // Long enough that a fallback cannot pass for a grant inside any bound asserted here.
            .env("SKEIN_JOB_UNANSWERED_SECONDS", "30")
            .env_remove("SKEIN_JOB_ID")
            // A covered box unless a test says otherwise: run from the workshop box, this suite
            // would inherit its `SKEIN_BOX_PRIVILEGED=1` and hear the workshop box's reason.
            .env_remove("SKEIN_BOX_PRIVILEGED")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    /// Stop the scheduler, as a skein-server that has gone away stops answering.
    fn stop_ticking(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.ticking.take() {
            let _ = t.join();
        }
    }

    fn lock(&self) -> PathBuf {
        self.dir.path().join("heavy.lock")
    }

    fn queue(&self) -> skein::jobs::Queue {
        skein::jobs::read_queue(&self.places.queue).unwrap()
    }
}

impl Drop for Fleet {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.ticking.take() {
            let _ = t.join();
        }
    }
}

/// Wait at most `bound` for `child`; kill it and say so if it is still running.
fn finish_within(
    mut child: std::process::Child,
    bound: Duration,
) -> Result<(String, String), String> {
    let started = Instant::now();
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if started.elapsed() > bound {
            // The whole group: a wrapper stuck behind a killed `flock` is its grandchild, and
            // killing only the child would leave it waiting for ever.
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{}", child.id())])
                .status();
            let _ = child.kill();
            let _ = child.wait();
            let mut err = String::new();
            let _ = child.stderr.take().unwrap().read_to_string(&mut err);
            return Err(format!("still running after {bound:?}; it said:\n{err}"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let (mut out, mut err) = (String::new(), String::new());
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    Ok((out, err))
}

/// This process's cgroup, as the kernel says: `0::/skein/<box>` in a box.
fn own_cgroup() -> String {
    fs::read_to_string("/proc/self/cgroup")
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .unwrap_or("")
        .to_string()
}

/// **A job runs in the cgroup of the box that submitted it, as the wrapper's own child.**
///
/// Real all the way: the wrapper files its job, skein's scheduler grants it only after reading the
/// wrapper's pid in the box's real `cgroup.procs`, and the command then reports, from inside
/// itself, its parent's pid, its `/proc/self/cgroup`, and whether its own pid is in that cgroup's
/// `cgroup.procs`. "The box" here is the cgroup this test runs in, which on a fleet box is
/// `/skein/<box>`, the one that carries the box's memory ceiling and floor.
///
/// What would make it fail: the wrapper handing the command to anything that is not its own child,
/// such as a detached `setsid` double fork (the sabotage that was run: the parent pid is 1 or a
/// subreaper, not the wrapper), or skein running it from outside by a crossing, which enters the
/// box's namespaces and not its cgroup. **That second shape cannot be made to fail here**: every
/// process this box can start is in this one cgroup, and no cgroup is writable from inside it, so
/// the cgroup assertions are true of any child this test can produce. They are kept because they
/// are the property, and on a host where a test can create cgroups they become the strong half.
#[cfg(target_os = "linux")]
#[test]
fn a_job_runs_in_the_submitting_boxs_cgroup() {
    let cgroup = own_cgroup();
    let Some((parent, name)) = cgroup.rsplit_once('/').filter(|(_, n)| !n.is_empty()) else {
        return skip(
            "this test runs in the root cgroup, so there is no box cgroup to run a job in, and \
             the job's cgroup was NOT checked",
        );
    };
    let procs = format!("/sys/fs/cgroup{cgroup}/cgroup.procs");
    if fs::read_to_string(&procs).is_err() {
        return skip(&format!(
            "{procs} cannot be read here, so the job's cgroup was NOT checked"
        ));
    }
    let fleet = Fleet::of_box(
        "skein-job-cgroup",
        name,
        PathBuf::from(format!("/sys/fs/cgroup{parent}")),
        2,
    );
    let probe = format!(
        "echo \"pid $$\"; echo \"ppid $PPID\"; cat /proc/self/cgroup; \
         grep -qx \"$$\" {procs} && echo in-procs; true",
    );
    let child = fleet
        .wrapper()
        .args(["run", "--class", "test", "--", "sh", "-c", &probe])
        .process_group(0)
        .spawn()
        .unwrap();
    let wrapper_pid = child.id();
    let (out, err) = finish_within(child, Duration::from_secs(20)).unwrap();

    assert!(
        !err.contains("has not answered") && !err.contains("could not file"),
        "the job ran without the scheduler, so this proves nothing about a granted job:\n{err}"
    );
    let line = |key: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix(key))
            .unwrap_or_else(|| panic!("no {key:?} in what the job said:\n{out}\n{err}"))
            .to_string()
    };
    assert_eq!(
        line("ppid "),
        wrapper_pid.to_string(),
        "the job is not the wrapper's own child:\n{out}"
    );
    assert_eq!(
        line("0::"),
        cgroup,
        "the job ran outside the box's cgroup:\n{out}"
    );
    assert!(
        out.lines().any(|l| l == "in-procs"),
        "the job's pid is not in the box's cgroup.procs:\n{out}"
    );
    // And the scheduler saw it end, by the box's own done file or by the pid leaving the cgroup.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let q = fleet.queue();
        if q.jobs
            .iter()
            .any(|j| j.state == "done" || j.state == "gone")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the job never ended in the queue: {q:#?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// **A `skein-job` inside a job runs at once.** SYNAP-517 was the deadlock this prevents: the
/// outer job holds the box's lock and every core of the fleet, and an inner one that queued for
/// either would wait for ever behind its own parent.
///
/// The machine here has two cores, all the outer job's, and the scheduler is running, so an inner
/// call that asked for cores would be queued behind the outer job and wait the full 30 s before
/// giving up; the bound is 5 s.
///
/// What would make it fail: the wrapper ignoring `SKEIN_JOB_ID` (the sabotage that was run: the
/// inner job files a request, reads that it waits for cores, and the run is killed at 5 s), or
/// the child not being given `SKEIN_JOB_ID`.
#[cfg(target_os = "linux")]
#[test]
fn a_nested_skein_job_runs_without_waiting() {
    // No cgroup to read: liveness falls back to the pid existing, which is the real pid here.
    let fleet = Fleet::new(
        "skein-job-nested",
        PathBuf::from("/nonexistent-cgroup-root"),
        2,
    );
    let inner = format!(
        "python3 {} run --class test -- echo nested-ran",
        fleet.dir.path().join("skein-job").display()
    );
    let started = Instant::now();
    let child = fleet
        .wrapper()
        .args(["run", "--class", "build", "--", "sh", "-c", &inner])
        .process_group(0)
        .spawn()
        .unwrap();
    let (out, err) = finish_within(child, Duration::from_secs(5)).unwrap_or_else(|e| {
        panic!("a nested skein-job waited behind its own parent: {e}");
    });
    assert!(out.contains("nested-ran"), "{out}\n{err}");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(
        !err.contains("has not answered"),
        "the outer job was never granted, so nothing nested was tested:\n{err}"
    );
    let filed = fs::read_dir(fleet.places.requests.join(&fleet.name))
        .unwrap()
        .count();
    assert_eq!(filed, 1, "the inner call filed a job of its own:\n{err}");
}

/// **`flock <the box's lock> skein-job run -- …` does not wait on itself.** A lane that wraps the
/// wrapper in the raw `flock` it used before holds the lock in an ancestor of the wrapper, and a
/// wrapper that then asked for the same lock would wait for its own grandparent.
///
/// What would make it fail: the wrapper's ancestor check on the lock removed or always false (the sabotage that was
/// run: the run is killed at 5 s), or reading the lock's device in decimal where `/proc/locks`
/// writes hex.
#[cfg(target_os = "linux")]
#[test]
fn a_skein_job_under_a_raw_flock_of_the_same_lock_does_not_wait_on_itself() {
    let fleet = Fleet::new(
        "skein-job-flock",
        PathBuf::from("/nonexistent-cgroup-root"),
        2,
    );
    fs::write(fleet.lock(), "").unwrap();
    let c = fleet.wrapper();
    let wrapper = c.get_args().next().unwrap().to_owned();
    let mut flocked = Command::new("flock");
    flocked.arg(fleet.lock()).arg("python3").arg(wrapper).args([
        "run",
        "--",
        "echo",
        "under-flock",
    ]);
    for (k, v) in c.get_envs() {
        match v {
            Some(v) => flocked.env(k, v),
            None => flocked.env_remove(k),
        };
    }
    let child = flocked
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let (out, err) = finish_within(child, Duration::from_secs(5))
        .unwrap_or_else(|e| panic!("the wrapper waited on the lock its own ancestor holds: {e}"));
    assert!(out.contains("under-flock"), "{out}\n{err}");
}

/// **A granted job's tools are told its cores, except where the caller asked for fewer.**
///
/// The wrapper asks for three cores on a four-core machine and is granted three, and the
/// command prints what it was given. The caller had set `CARGO_BUILD_JOBS=8` (more than the
/// grant: replaced), `RUST_TEST_THREADS=1` (fewer: kept), `MAKEFLAGS="-k -j16"` (replaced, its
/// other flag kept), and no `NEXTEST_TEST_THREADS` (set).
///
/// What would make it fail: the wrapper not handing the grant to the child (the sabotage that
/// was run: the wrapper's environment step returning before its loop, and `CARGO_BUILD_JOBS`
/// stays 8), or a value the caller set lower overwritten by the grant.
#[cfg(target_os = "linux")]
#[test]
fn a_granted_job_is_told_its_cores_unless_the_caller_set_fewer() {
    let fleet = Fleet::new(
        "skein-job-cores",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    let probe = "for v in CARGO_BUILD_JOBS RUST_TEST_THREADS NEXTEST_TEST_THREADS MAKEFLAGS; do \
                 printf '%s=%s\\n' \"$v\" \"$(printenv \"$v\")\"; done";
    let child = fleet
        .wrapper()
        .env("CARGO_BUILD_JOBS", "8")
        .env("RUST_TEST_THREADS", "1")
        .env("MAKEFLAGS", "-k -j16")
        .env_remove("NEXTEST_TEST_THREADS")
        .args(["run", "--cores", "3", "--", "sh", "-c", probe])
        .process_group(0)
        .spawn()
        .unwrap();
    let (out, err) = finish_within(child, Duration::from_secs(20)).unwrap();
    assert!(
        !err.contains("has not answered") && !err.contains("could not file"),
        "the job ran without the scheduler, so no grant was handed on:\n{err}"
    );
    let q = fleet.queue();
    assert!(
        q.jobs.iter().any(|j| j.granted_cores == 3),
        "the job was not granted three cores, so the grant was not what was tested:\n{q:#?}"
    );
    let got: Vec<&str> = out.lines().collect();
    assert_eq!(
        got,
        [
            "CARGO_BUILD_JOBS=3",
            "RUST_TEST_THREADS=1",
            "NEXTEST_TEST_THREADS=3",
            "MAKEFLAGS=-k -j3",
        ],
        "{err}"
    );
}

/// **A job skein never answered is still told its cores: the `--cores` it asked for, or two.**
///
/// Twice, with nothing the caller set: once in a box whose scheduler has stopped, asking for
/// three, and once with no drop-box at all and no ask, which is run with the queue's default two.
/// Each run's stderr must say it fell back, so it is the fallback that is tested.
///
/// What would make it fail: the fallback run handing the child no count (the sabotage that was
/// run: `cores = None` in the wrapper's fallback branch, and every variable prints empty), or
/// the asked `--cores` ignored there.
#[cfg(target_os = "linux")]
#[test]
fn a_job_skein_never_answered_is_still_told_its_cores() {
    let probe = "for v in CARGO_BUILD_JOBS RUST_TEST_THREADS NEXTEST_TEST_THREADS MAKEFLAGS; do \
                 printf '%s=%s\\n' \"$v\" \"$(printenv \"$v\")\"; done";
    let mut fleet = Fleet::new(
        "skein-job-fallback",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    fleet.stop_ticking();
    let run = |mut c: Command, args: &[&str]| -> (String, String) {
        for v in [
            "CARGO_BUILD_JOBS",
            "RUST_TEST_THREADS",
            "NEXTEST_TEST_THREADS",
            "MAKEFLAGS",
        ] {
            c.env_remove(v);
        }
        let child = c
            .env("SKEIN_JOB_UNANSWERED_SECONDS", "1")
            .args(args)
            .args(["--", "sh", "-c", probe])
            .process_group(0)
            .spawn()
            .unwrap();
        finish_within(child, Duration::from_secs(20)).unwrap()
    };

    let (out, err) = run(fleet.wrapper(), &["run", "--cores", "3"]);
    assert!(
        err.contains("has not answered"),
        "it did not fall back:\n{err}"
    );
    assert!(
        err.lines()
            .any(|l| l.starts_with("skein-job: used ") && !l.contains("GB")),
        "a run skein never measured did not end with the wrapper's own count:\n{err}"
    );
    assert_eq!(
        out.lines().collect::<Vec<_>>(),
        [
            "CARGO_BUILD_JOBS=3",
            "RUST_TEST_THREADS=3",
            "NEXTEST_TEST_THREADS=3",
            "MAKEFLAGS=-j3",
        ],
        "{err}"
    );

    let mut no_queue = fleet.wrapper();
    no_queue
        .env("SKEIN_FLEET_ROOT", fleet.dir.path().join("no-fleet-here"))
        .env("SKEIN_HOME", fleet.dir.path().join("home"));
    let (out, err) = run(no_queue, &["run"]);
    assert!(
        !err.contains("granted"),
        "a run with no drop-box was scheduled:\n{err}"
    );
    assert_eq!(
        out.lines().collect::<Vec<_>>(),
        [
            "CARGO_BUILD_JOBS=2",
            "RUST_TEST_THREADS=2",
            "NEXTEST_TEST_THREADS=2",
            "MAKEFLAGS=-j2",
        ],
        "{err}"
    );
}

/// This process's niceness, as the kernel keeps it: field 19 of `/proc/self/stat`, read after the
/// command name's closing parenthesis, since a name may hold spaces.
#[cfg(target_os = "linux")]
fn own_niceness() -> i32 {
    let stat = fs::read_to_string("/proc/self/stat").unwrap();
    let after = &stat[stat.rfind(')').unwrap() + 1..];
    after.split_whitespace().nth(16).unwrap().parse().unwrap()
}

/// **A job skein never scheduled runs at its caller's niceness, not below it (SKEIN-1928).**
///
/// With no drop-box the job has no cgroup of its own: it runs in the box's leaf, beside the agent's
/// shells, and niceness is what orders it against them there. The wrapper ran every command at
/// `nice -n 19`, so this was the one place the nice acted, and it made the job lose to an ordinary
/// shell, where SKEIN-1522 promised it would outweigh one. The command here is `nice` itself, which
/// prints the niceness it runs at; the wrapper is started three above this test, so a command that
/// came back to zero would not pass for its caller's either.
///
/// What would make it fail: `preexec_fn=lambda: os.nice(19)` put back on the `Popen` that starts
/// the command, so the command prints 19 where its caller ran at 3 (the sabotage that was run, on
/// CI and here).
#[cfg(target_os = "linux")]
#[test]
fn a_job_skein_never_scheduled_is_not_niced_below_its_caller() {
    let caller = (own_niceness() + 3).min(19);
    // Nothing above 19 exists, so a caller already there cannot be told from a niced command. The
    // old wrapper ran every job there, so this suite run inside one cannot prove anything here.
    assert!(
        caller < 19,
        "this test runs at niceness {}, too near 19 for a niced command to show: run it outside a \
         `skein-job` from before SKEIN-1928, which ran every job at nice 19",
        caller - 3
    );
    let fleet = Fleet::new(
        "skein-job-nice",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    let mut c = fleet.wrapper();
    c.env("SKEIN_FLEET_ROOT", fleet.dir.path().join("no-fleet-here"))
        .env("SKEIN_HOME", fleet.dir.path().join("home"))
        .args(["run", "--", "nice"])
        .process_group(0);
    // SAFETY: `nice(2)` is async-signal-safe, and it is all that runs between fork and exec. Its
    // answer is not read: -1 is both a niceness and its error, and the command's output says it.
    unsafe {
        c.pre_exec(|| {
            libc::nice(3);
            Ok(())
        });
    }
    let (out, err) = finish_within(c.spawn().unwrap(), Duration::from_secs(20)).unwrap();
    assert!(
        err.contains("not waiting for a fleet slot"),
        "it was not the unscheduled path:\n{err}"
    );
    assert_eq!(
        out.trim(),
        caller.to_string(),
        "the job's command ran at another niceness than its caller's {caller}:\n{err}"
    );
}

// ─────────── a job the queue never saw says so (SKEIN-1459) ───────────

/// What the wrapper says before a job it runs without the fleet's queue.
const UNQUEUED: &str = "skein-job: not waiting for a fleet slot: ";

/// `echo ran` under the wrapper, with `edit` applied to its command first; what it printed.
fn ran_with(fleet: &Fleet, edit: impl FnOnce(&mut Command)) -> (String, String) {
    let mut c = fleet.wrapper();
    edit(&mut c);
    let child = c
        .args(["run", "--cores", "3", "--", "echo", "ran"])
        .process_group(0)
        .spawn()
        .unwrap();
    // Well inside the 30 s a filed job waits for an answer, so a run that filed one fails here.
    finish_within(child, Duration::from_secs(10)).unwrap()
}

/// **A box with no job drop-box says, before its job runs, that the job is not waiting for a fleet
/// slot, why, and what fixes it; and its last line does not say what it asked for.** That box is
/// one started before the queue shipped: the launcher makes the drop-box when a box starts.
///
/// What would make it fail: the line not said (the sabotage that was run: the `say` of the reason
/// taken out, and no line starts `not waiting for a fleet slot`), said after the command ran, or the
/// last line still reading `asked 3 cores` (the sabotage that was run: `asked` set to the cores
/// the tools were told again, as before SKEIN-1459).
#[cfg(target_os = "linux")]
#[test]
fn a_box_with_no_drop_box_says_its_job_is_not_queued_and_why() {
    let fleet = Fleet::new(
        "skein-job-no-drop",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    fs::remove_dir(fleet.places.requests.join(&fleet.name)).unwrap();
    let (out, err) = ran_with(&fleet, |_| {});
    assert_eq!(out.trim(), "ran", "{err}");
    let lines: Vec<&str> = err.lines().collect();
    let said = lines
        .iter()
        .position(|l| {
            *l == format!(
                "{UNQUEUED}this box has no job drop-box, because it started before skein's job \
                 queue; restarting the box fixes that"
            )
        })
        .unwrap_or_else(|| panic!("it did not say why the job was not queued:\n{err}"));
    let last = lines
        .iter()
        .position(|l| l.starts_with("skein-job: used ") && l.ends_with('s'))
        .unwrap_or_else(|| panic!("no last line of what it used:\n{err}"));
    assert!(said < last, "the reason came after the run:\n{err}");
    assert!(
        !err.contains("asked"),
        "a job nothing was asked of says it asked:\n{err}"
    );
}

/// **The workshop box with no job drop-box says why in its own words, not a covered box's.** The
/// launcher makes every box's drop-boxes now (SKEIN-1463), so a workshop box without one was
/// started by a launcher from before that, and "it started before skein's job queue" is not true
/// of it: it can have started a minute ago.
///
/// What would make it fail: the `SKEIN_BOX_PRIVILEGED` branch taken out of `drop_box()`, so the
/// workshop box hears the covered box's reason (the sabotage that was run).
#[cfg(target_os = "linux")]
#[test]
fn the_workshop_box_with_no_drop_box_says_its_own_reason() {
    let fleet = Fleet::new(
        "skein-job-no-drop-workshop",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    fs::remove_dir(fleet.places.requests.join(&fleet.name)).unwrap();
    let (out, err) = ran_with(&fleet, |c| {
        c.env("SKEIN_BOX_PRIVILEGED", "1");
    });
    assert_eq!(out.trim(), "ran", "{err}");
    assert!(
        err.lines().any(|l| l
            == format!(
            "{UNQUEUED}this is skein's developer box, and the launcher that started it made job \
                 drop-boxes only for the other boxes; restarting the box after updating skein \
                 fixes that"
        )),
        "the workshop box did not say its own reason:\n{err}"
    );
    assert!(
        !err.contains("started before skein's job queue"),
        "the workshop box was told it started before the queue:\n{err}"
    );
    assert_eq!(err.matches(UNQUEUED).count(), 1, "not one reason:\n{err}");
}

/// One way to take something away from the wrapper's environment.
type Edit<'a> = Box<dyn FnOnce(&mut Command) + 'a>;

/// **Each other way the queue is skipped says its own reason**: no `SKEIN_BOX`, no fleet at
/// `SKEIN_FLEET_ROOT`, and no `SKEIN_STATE` to read skein's answer from. The last of these used to
/// file the job and wait 30 s for a view it could not find; the bound here is 10 s.
///
/// What would make it fail: the reasons worded alike, or one of the three checks gone (the
/// sabotage that was run: the `SKEIN_STATE` check taken out, and that run files its job and is
/// killed at 10 s waiting for an answer it cannot read).
#[cfg(target_os = "linux")]
#[test]
fn each_way_a_job_skips_the_queue_says_its_own_reason() {
    let fleet = Fleet::new(
        "skein-job-skips",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    let nowhere = fleet.dir.path().join("no-fleet-here");
    let home = fleet.dir.path().join("home");
    let cases: [(&str, Edit); 3] = [
        (
            "SKEIN_BOX is not set, so skein cannot tell which box this is",
            Box::new(|c| {
                c.env_remove("SKEIN_BOX");
            }),
        ),
        (
            &format!("there is no skein fleet at {}", nowhere.display()),
            Box::new(|c| {
                c.env("SKEIN_FLEET_ROOT", &nowhere).env("SKEIN_HOME", &home);
            }),
        ),
        (
            "SKEIN_STATE is not set, so skein's answer could not be read",
            Box::new(|c| {
                c.env_remove("SKEIN_STATE");
            }),
        ),
    ];
    for (why, edit) in cases {
        let (out, err) = ran_with(&fleet, edit);
        assert_eq!(out.trim(), "ran", "{err}");
        assert!(
            err.lines().any(|l| l == format!("{UNQUEUED}{why}")),
            "not {why:?}:\n{err}"
        );
        assert_eq!(err.matches(UNQUEUED).count(), 1, "not one reason:\n{err}");
    }
    let filed = fs::read_dir(fleet.places.requests.join(&fleet.name))
        .unwrap()
        .count();
    assert_eq!(filed, 0, "a job that skipped the queue filed in it");
}

/// **A job the queue granted says nothing of skipping it**, and still ends saying what it asked.
///
/// What would make it fail: the line said whatever the drop-box (the sabotage that was run: the
/// `say` made unconditional, and the granted run says `not waiting for a fleet slot: None`).
#[cfg(target_os = "linux")]
#[test]
fn a_queued_job_does_not_say_it_skipped_the_queue() {
    let fleet = Fleet::new(
        "skein-job-queued",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    let (out, err) = ran_with(&fleet, |_| {});
    assert_eq!(out.trim(), "ran", "{err}");
    assert!(
        err.lines()
            .any(|l| l.starts_with("skein-job: asked 3 cores, used ")),
        "the job was not granted, so this proves nothing about a queued one:\n{err}"
    );
    assert!(!err.contains(UNQUEUED), "{err}");
}

/// **A job that asked for more cores than one job may have ends saying what it asked for and what
/// it was granted** (SKEIN-1522: `--cores 8` printed "asked 4 cores", the queue's copy of the ask,
/// which it holds to the per-job cap).
///
/// Four cores, so the per-job cap is four. A job run with `--cores 8` must be told four and end on
/// `asked 8 cores, granted 4, used …`. One run with `--cores 3` on the same machine is granted all
/// three and says only `asked 3 cores` (`a_queued_job_…` above).
///
/// What would make it fail: the line reading the ask from the queue's view (the sabotage that was
/// run: `asked = granted.get("cores")` again, and the line reads `asked 4 cores, used`), or the
/// grant left out of the line when it differs from the ask.
#[cfg(target_os = "linux")]
#[test]
fn a_job_that_asked_past_the_cap_says_what_it_asked_and_what_it_was_granted() {
    let fleet = Fleet::new(
        "skein-job-asked",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    let child = fleet
        .wrapper()
        .env_remove("CARGO_BUILD_JOBS")
        .args(["run", "--cores", "8", "--", "printenv", "CARGO_BUILD_JOBS"])
        .process_group(0)
        .spawn()
        .unwrap();
    let (out, err) = finish_within(child, Duration::from_secs(20)).unwrap();
    assert_eq!(out.trim(), "4", "its tools were not told the grant:\n{err}");
    assert!(
        err.lines()
            .any(|l| l.starts_with("skein-job: asked 8 cores, granted 4, used ")),
        "the last line does not say the ask and the grant:\n{err}"
    );
}

/// **A nested call says, in one line, that it is nested, and nothing about the queue, even in a
/// box with no drop-box** (SKEIN-1608). It runs on its parent's cores by design (SYNAP-517), so it
/// skipped no queue: the outer call already said it if there was anything to say.
///
/// What would make it fail: the drop-box check made before the nested call's early `exec` (the
/// sabotage that was run: the `drop_box()` call and its `say` moved above it, and the nested call
/// says `not waiting for a fleet slot`), or no line saying it is nested (also run: the `say`
/// taken out, and stderr is empty).
#[cfg(target_os = "linux")]
#[test]
fn a_nested_call_says_it_is_nested_and_nothing_about_the_queue() {
    let fleet = Fleet::new(
        "skein-job-nested-quiet",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    fs::remove_dir(fleet.places.requests.join(&fleet.name)).unwrap();
    let (out, err) = ran_with(&fleet, |c| {
        c.env("SKEIN_JOB_ID", "j-outer");
    });
    assert_eq!(out.trim(), "ran", "{err}");
    assert_eq!(
        err,
        "skein-job: inside heavy job j-outer, so this runs now on that job's cores, without \
         queueing\n",
        "a nested call did not say just that it is nested"
    );
}

/// **A second job in a box whose own job holds the box's lock is filed in the queue before it
/// waits for that lock, shows there behind this box's own job, and runs once the first ends**
/// (SKEIN-1608). Before, it waited on the lock unfiled, and the queue showed nothing of it.
///
/// What would make it fail: the lock taken before the job is filed (the sabotage that was run:
/// `behind` not passed where the wrapper takes the box's lock, and no second job reaches the
/// queue), the file not saying `box_lock` (skein grants it cores its wrapper cannot use yet), or
/// the wrapper not filing
/// it again once it has the lock (it waits for ever).
#[cfg(target_os = "linux")]
#[test]
fn a_second_job_in_a_box_is_filed_before_it_waits_for_the_boxs_lock() {
    let fleet = Fleet::new(
        "skein-job-box-lock",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    let gate = fleet.dir.path().join("gate");
    let first = fleet
        .wrapper()
        .args(["run", "--cores", "1", "--", "sh", "-c"])
        .arg(format!(
            "while [ ! -e {} ]; do sleep 0.1; done",
            gate.display()
        ))
        .process_group(0)
        .spawn()
        .unwrap();
    let held = job_in(&fleet, "granted");
    let second = fleet
        .wrapper()
        .args(["run", "--cores", "1", "--", "echo", "second-ran"])
        .process_group(0)
        .spawn()
        .unwrap();
    let behind = job_in(&fleet, "waiting");
    assert_ne!(held.id, behind.id);
    assert!(behind.box_lock, "{behind:#?}");
    let reason = eventually(Duration::from_secs(10), "no reason given", || {
        fleet
            .queue()
            .jobs
            .into_iter()
            .find(|j| j.id == behind.id && !j.reason.is_empty())
            .map(|j| j.reason)
    });
    assert_eq!(reason, skein::jobs::BEHIND_OWN_BOX);

    fs::write(&gate, "").unwrap();
    let (out, err) = finish_within(second, Duration::from_secs(20)).unwrap();
    assert_eq!(out.trim(), "second-ran", "{err}");
    assert!(
        err.contains("waiting for this box's own heavy job to finish"),
        "{err}"
    );
    finish_within(first, Duration::from_secs(10)).unwrap();
}

/// **A job filed past its box's limit is told that is why it waits, and runs once one of the box's
/// jobs ends** (SKEIN-2076). The box's other jobs are requests held by this test's own process.
///
/// What would make it fail: the job left out of the box's view (its wrapper hears nothing of it,
/// says after 30 s that the queue is not running, and runs the command outside it).
#[cfg(target_os = "linux")]
#[test]
fn a_job_past_its_boxs_limit_waits_and_is_told_why() {
    let most = skein::jobs::PER_BOX;
    let fleet = Fleet::new(
        "skein-job-limit",
        PathBuf::from("/nonexistent-cgroup-root"),
        2 * most as u32,
    );
    let file = |n: usize, state: &str| {
        let id = format!("j-{n:02}");
        let request = serde_json::json!({
            "id": id, "argv": ["true"], "cwd": "/", "pid": std::process::id(), "cores": 1,
            "state": state,
        });
        let path = fleet.places.requests.join(&fleet.name);
        fs::write(path.join(format!("{id}.json")), request.to_string()).unwrap();
    };
    (0..most).for_each(|n| file(n, "waiting"));
    eventually(
        Duration::from_secs(10),
        "the box is not at its limit",
        || (fleet.queue().jobs.len() == most).then_some(()),
    );
    let child = fleet
        .wrapper()
        .args(["run", "--id", "j-over", "--cores", "1", "--", "echo", "ran"])
        .process_group(0)
        .spawn()
        .unwrap();
    let state = fleet.places.states.join(&fleet.name);
    let told = eventually(Duration::from_secs(10), "it is not told", || {
        let view = skein::jobs::read_view(&state)?;
        view.jobs.into_iter().find(|j| j.id == "j-over")
    });
    assert_eq!(told.state, "waiting");
    let why = format!("this box already has {most} jobs waiting or running");
    assert!(told.reason.starts_with(&why), "{}", told.reason);
    assert_eq!(fleet.queue().jobs.len(), most, "it was queued all the same");
    // Long enough for the wrapper, which looks once a second, to say it.
    std::thread::sleep(Duration::from_secs(3));
    file(0, "done");
    let (out, err) = finish_within(child, Duration::from_secs(20)).unwrap();
    assert_eq!(out, "ran\n", "{err}");
    assert!(err.contains(&why), "{err}");
    let ran = fleet.queue().jobs.into_iter().find(|j| j.id == "j-over");
    assert!(ran.is_some_and(|j| j.granted_cores == 1), "{err}");
}

/// **A job ends with one line saying what it asked for and what it used, as skein measured it
/// from the job's own cgroup** (SKEIN-1421).
///
/// The box's cgroups are plain files in a scratch directory, laid out as the launcher lays them
/// out (a leaf, `cpu` and `memory` handed on), so skein's real tick makes the job's cgroup and
/// reads it back. The kernel's counters are what the job writes into that cgroup itself before it
/// ends: 6 CPU-seconds and 1.5 GB at most. The wrapper must print the line from skein's reading,
/// with the 1.5 GB in it, which its own count of its children cannot know.
///
/// It names no cores, so it is granted every core one job may have on this idle machine, four, and
/// its line says so without claiming an ask it never made (SKEIN-1522).
///
/// What would make it fail: the wrapper not printing the line (the sabotage that was run: the
/// `say(said_used(…))` call taken out, and no line starts `granted 4 cores`), not waiting for
/// skein's measurement (the line has no `GB peak`: the wrapper's own count has no memory), or
/// skein's view of an ended job without `used`.
#[cfg(target_os = "linux")]
#[test]
fn a_job_ends_with_what_it_asked_for_and_what_it_used() {
    let cgroups = Scratch::temp("skein-job-used-cg");
    let name = box_of_its_own();
    let boxcg = cgroups.path().join(&name);
    fs::create_dir_all(boxcg.join("box")).unwrap();
    fs::write(boxcg.join("cgroup.subtree_control"), "cpu memory\n").unwrap();
    fs::write(boxcg.join("cgroup.procs"), "").unwrap();
    fs::write(boxcg.join("box/cgroup.procs"), "").unwrap();
    let fleet = Fleet::of_box("skein-job-used", &name, cgroups.path().to_path_buf(), 4);
    // The job writes what the kernel would have counted into its own cgroup, found by its job id.
    let probe = format!(
        "cg={}/job-$SKEIN_JOB_ID; printf 'usage_usec 6000000\\n' > \"$cg/cpu.stat\" && \
         printf '%s\\n' {} > \"$cg/memory.peak\" && echo wrote",
        boxcg.display(),
        3u64 << 29
    );
    let child = fleet
        .wrapper()
        .args(["run", "--class", "test", "--", "sh", "-c", &probe])
        .process_group(0)
        .spawn()
        .unwrap();
    // In the box, as the kernel would say once its shell started it.
    fs::write(boxcg.join("box/cgroup.procs"), format!("{}\n", child.id())).unwrap();
    let (out, err) = finish_within(child, Duration::from_secs(20)).unwrap();
    assert_eq!(
        out.trim(),
        "wrote",
        "the job did not run in a cgroup of its own:\n{err}"
    );
    let line = err
        .lines()
        .find_map(|l| l.strip_prefix("skein-job: granted 4 cores, used "))
        .unwrap_or_else(|| panic!("no line of what it used:\n{err}"));
    assert!(
        line.contains(" avg") && line.contains(", 1.5 GB peak, ") && line.ends_with('s'),
        "the line is not skein's measurement: {line:?}\n{err}"
    );
}

/// A cgroup subtree of the test's own, `/sys/fs/cgroup/skein-jobcg-test-<pid>`, at the top of the
/// cgroup v2 hierarchy and never under `/sys/fs/cgroup/skein`, where a fleet's boxes are. It stands
/// in for `skein`: under it is one box, `demo`, laid out as the launcher lays a box out, its own
/// processes in the leaf `demo/box` and `cpu` and `memory` handed on to its children. Everything in
/// it is killed and removed on drop.
///
/// Made with `sudo -n`, as the launcher and skein-server make theirs; `Err` with the reason where it
/// cannot be, which is everywhere a test cannot write cgroupfs: inside a box (a user namespace in
/// which `sudo` cannot work), and on a host without passwordless `sudo`.
struct OwnCgroups {
    root: PathBuf,
    /// The one box in it.
    name: String,
}

fn sudo_sh(script: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new("sudo")
        .args(["-n", "sh", "-c", script, "_"])
        .args(args)
        .output()
        .map_err(|e| format!("sudo: {e}"))?;
    match out.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&out.stderr)
            .lines()
            .next()
            .unwrap_or("")
            .to_string()),
    }
}

impl OwnCgroups {
    fn make() -> Result<OwnCgroups, String> {
        let top = PathBuf::from("/sys/fs/cgroup");
        let controllers = fs::read_to_string(top.join("cgroup.subtree_control"))
            .map_err(|e| format!("no cgroup v2 hierarchy at /sys/fs/cgroup ({e})"))?;
        for want in ["cpu", "memory"] {
            if !controllers.split_whitespace().any(|c| c == want) {
                return Err(format!(
                    "the cgroup hierarchy's root does not hand on `{want}` ({controllers:?})"
                ));
            }
        }
        let root = top.join(format!("skein-jobcg-test-{}", std::process::id()));
        let name = box_of_its_own();
        let boxcg = root.join(&name);
        // Made before the first write, so a make that fails half way is removed on the way out.
        let made = OwnCgroups {
            root: root.clone(),
            name,
        };
        sudo_sh(
            "mkdir -p \"$1/box\" && echo +cpu > \"$2/cgroup.subtree_control\" \
             && echo +memory > \"$2/cgroup.subtree_control\" \
             && echo +cpu > \"$1/cgroup.subtree_control\" \
             && echo +memory > \"$1/cgroup.subtree_control\"",
            &[&boxcg.to_string_lossy(), &root.to_string_lossy()],
        )
        .map_err(|e| format!("cannot make a cgroup of this test's own with `sudo -n`: {e}"))?;
        Ok(made)
    }

    fn leaf(&self) -> PathBuf {
        self.root.join(&self.name).join("box")
    }
}

impl Drop for OwnCgroups {
    fn drop(&mut self) {
        let root = self.root.to_string_lossy().to_string();
        let _ = sudo_sh("echo 1 > \"$1/cgroup.kill\"", &[&root]);
        for _ in 0..50 {
            let _ = sudo_sh(
                "find \"$1\" -depth -type d -exec rmdir {} + 2>/dev/null",
                &[&root],
            );
            if !self.root.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Wait at most `bound` for `ok`, saying `what` if it never holds.
fn eventually<T>(bound: Duration, what: &str, mut ok: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + bound;
    loop {
        if let Some(v) = ok() {
            return v;
        }
        assert!(Instant::now() < deadline, "{what}, within {bound:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// **A granted job runs in a cgroup of its own under its box's, weighted, and uncapped while
/// alone; a kill of the box's cgroup still ends it; and once it has ended, what it used is read
/// back and its cgroup removed** (SKEIN-1419). On real cgroups, through the real scheduler and the
/// shipped wrapper.
///
/// The wrapper starts in the box's leaf, as one a box's shell started does. The job's command
/// reports its own `/proc/self/cgroup` before it does anything else, so where it says it is is
/// where the tick put the wrapper **before** the wrapper read `granted`. The kernel's own `cpu.max`
/// for the job's cgroup is read back, and must be the uncapped `max` it makes every cgroup with:
/// the job is alone in the queue, and only a job beside another is capped (SKEIN-1469,
/// SKEIN-1586). The box's cgroup is killed as `fleet::box_cgroup_kill` kills it, at the box's
/// level and not the job's, and the job's processes must be gone. The scheduler then sees the
/// wrapper gone, reads what the job used, and removes its cgroup.
///
/// What would make it fail: no placement in the tick's grant path, or one after the view says
/// `granted` (the command reports the leaf: `/…/<box>/box`); a cap written for a job alone;
/// a job cgroup made outside the box's (the kill misses it and `sleep` survives); the end path not
/// reading the job's cgroup or not removing it. **Not run inside a box**, which has no cgroup it
/// can write: there it skips and says so, and CI's runner, which has `sudo`, is where it runs.
#[cfg(target_os = "linux")]
#[test]
fn a_granted_job_has_its_own_cgroup_is_killed_with_its_box_and_is_measured_at_the_end() {
    // Asked of the machine first, so that where it CAN make a cgroup of its own a `make` that
    // fails is this test failing, not a reason to excuse it (SKEIN-898).
    if !cgroups_delegable() {
        return skip(
            "this run cannot make a cgroup of its own at the top of /sys/fs/cgroup with `sudo -n` \
             (a box cannot), so a job's own cgroup was NOT checked on real cgroups",
        );
    }
    let cgroups = OwnCgroups::make().unwrap_or_else(|why| {
        panic!("this machine can make a cgroup of its own and the fixture could not: {why}")
    });
    let fleet = Fleet::of_box(
        "skein-job-own-cgroup",
        &cgroups.name,
        cgroups.root.clone(),
        1,
    );
    let said = fleet.dir.path().join("job-said");
    let probe = format!(
        "{{ echo \"pid $$\"; cat /proc/self/cgroup; }} > {}.tmp && mv {0}.tmp {0}; exec sleep 120",
        said.display()
    );
    // The wrapper as `fleet.wrapper()` would run it, started from a shell that first moves itself
    // into the box's leaf, so the wrapper begins where a box's own process does.
    let c = fleet.wrapper();
    let wrapper = c.get_args().next().unwrap().to_owned();
    let mut into_leaf = Command::new("sh");
    into_leaf
        .arg("-c")
        .arg(
            "echo $$ | sudo -n tee \"$1/cgroup.procs\" >/dev/null || exit 97; shift; \
             exec python3 \"$@\"",
        )
        .arg("_")
        .arg(cgroups.leaf())
        .arg(wrapper)
        .args(["run", "--class", "test", "--", "sh", "-c", &probe]);
    for (k, v) in c.get_envs() {
        match v {
            Some(v) => into_leaf.env(k, v),
            None => into_leaf.env_remove(k),
        };
    }
    let mut child = into_leaf
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();

    let report = eventually(Duration::from_secs(20), "the job never ran", || {
        fs::read_to_string(&said).ok()
    });
    let id = fleet
        .queue()
        .jobs
        .iter()
        .find(|j| j.state == "granted")
        .map(|j| j.id.clone())
        .unwrap_or_else(|| panic!("no granted job: {:#?}", fleet.queue()));
    let job_cg = skein::jobs::cgroup::job_cgroup(&cgroups.root, &cgroups.name, &id);
    let rel = job_cg.strip_prefix("/sys/fs/cgroup").unwrap();
    assert!(
        report
            .lines()
            .any(|l| l == format!("0::/{}", rel.display())),
        "the job did not start in a cgroup of its own, {}:\n{report}",
        job_cg.display()
    );
    let job_pid: u32 = report
        .lines()
        .find_map(|l| l.strip_prefix("pid "))
        .and_then(|p| p.parse().ok())
        .expect("the job said no pid");

    // (a) no cap, though the one-core machine granted one core: the job is alone in the queue, so
    // its cgroup keeps the kernel's own `max`.
    assert_eq!(
        fs::read_to_string(job_cg.join("cpu.max"))
            .unwrap()
            .split_whitespace()
            .next(),
        Some("max"),
        "the job's cgroup was capped"
    );
    let procs = fs::read_to_string(job_cg.join("cgroup.procs")).unwrap();
    assert!(procs.lines().any(|l| l == job_pid.to_string()), "{procs}");
    assert!(Path::new(&format!("/proc/{job_pid}")).exists());

    // (b) the box's cgroup killed, as a stop kills it.
    sudo_sh(
        "echo 1 > \"$1/cgroup.kill\"",
        &[&cgroups.root.join(&cgroups.name).to_string_lossy()],
    )
    .unwrap();
    eventually(
        Duration::from_secs(5),
        "the wrapper survived its box's kill",
        || child.try_wait().unwrap(),
    );
    eventually(
        Duration::from_secs(5),
        "the job's process survived its box's kill",
        || (!Path::new(&format!("/proc/{job_pid}")).exists()).then_some(()),
    );

    // (c) measured, then removed.
    let ended = eventually(
        Duration::from_secs(10),
        "the scheduler never measured the job's end",
        || {
            fleet
                .queue()
                .jobs
                .into_iter()
                .find(|j| j.id == id && j.state == "gone" && j.used.is_some())
        },
    );
    assert!(
        !job_cg.exists(),
        "the job's cgroup was left behind: {:?}",
        ended.used
    );
}

// ─────────── the owner's stop (SKEIN-1422) ───────────

/// The job of the given state, once the scheduler shows one.
fn job_in(fleet: &Fleet, state: &str) -> skein::jobs::Job {
    eventually(
        Duration::from_secs(20),
        &format!("no job read `{state}`"),
        || fleet.queue().jobs.into_iter().find(|j| j.state == state),
    )
}

/// What a finished wrapper said and how it ended.
fn ended(child: std::process::Child, bound: Duration) -> (Option<i32>, String) {
    let mut child = child;
    let started = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if started.elapsed() > bound {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{}", child.id())])
                .status();
            let _ = child.wait();
            panic!("the wrapper was still running after {bound:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut err = String::new();
    let _ = child.stderr.take().unwrap().read_to_string(&mut err);
    (status.code(), err)
}

/// **A waiting job the owner stops leaves the queue, and its wrapper says the owner stopped it and
/// exits non-zero, without running its command.**
///
/// One core. The first wrapper holds it with a `sleep`; the second waits behind it. The owner
/// stops the second, as the cockpit's press does (`jobs::ask_owner_stop`), and its wrapper must end
/// within a few ticks, exit 137, and say `stopped by you (the owner) from the cockpit` on stderr.
/// Its command, which would write a file, never ran.
///
/// What would make it fail: the wrapper not reading `stopped` in its view (the sabotage that was
/// run: its `state == "stopped"` branch removed, and it says "skein ended this job before it
/// started (stopped)" and exits 75); or the tick not ending the job (it waits on to the bound).
#[cfg(target_os = "linux")]
#[test]
fn a_waiting_job_the_owner_stops_says_so_and_never_runs() {
    let fleet = Fleet::new(
        "skein-job-stop-waiting",
        PathBuf::from("/nonexistent-cgroup-root"),
        1,
    );
    let holder = fleet
        .wrapper()
        .args(["run", "--cores", "1", "--", "sleep", "60"])
        .process_group(0)
        .spawn()
        .unwrap();
    let first = job_in(&fleet, "granted");
    let ran = fleet.dir.path().join("it-ran");
    // A lock of its own: on the box's one lock it would wait behind the first before it ever
    // reached the queue.
    let waiter = fleet
        .wrapper()
        .env("SKEIN_JOB_LOCK", fleet.dir.path().join("second.lock"))
        .args(["run", "--cores", "1", "--", "touch"])
        .arg(&ran)
        .process_group(0)
        .spawn()
        .unwrap();
    let second = job_in(&fleet, "waiting");
    assert_ne!(first.id, second.id);

    skein::jobs::ask_owner_stop(&fleet.places, &fleet.name, &second.id).unwrap();
    let (code, err) = ended(waiter, Duration::from_secs(15));
    assert_eq!(code, Some(137), "{err}");
    assert!(
        err.contains("stopped by you (the owner) from the cockpit; the command did not run"),
        "{err}"
    );
    assert!(!ran.exists(), "the stopped job's command ran");

    skein::jobs::ask_owner_stop(&fleet.places, &fleet.name, &first.id).unwrap();
    let (code, err) = ended(holder, Duration::from_secs(20));
    assert_eq!(code, Some(137), "{err}");
}

/// **A running job the owner stops has its command killed, and its wrapper lives to say the owner
/// stopped it, and exits non-zero.**
///
/// A box with no cgroup of its own (the root does not exist), so the stop takes the path a box
/// without job cgroups has: every process under the shipped wrapper, which skein confirms is that
/// box's `skein-job` by its environment and command. The command reports its pid and sleeps; after
/// the stop that pid is gone, and the wrapper exits 137 saying `stopped by you (the owner) from the
/// cockpit; its processes were killed`.
///
/// What would make it fail: the stop killing nothing (the command sleeps on and the wrapper runs
/// to the bound), killing the wrapper as well (it exits by a signal and says nothing: the sabotage
/// that was run was `kill_under` taking the wrapper's pid too, and the code is `None`), or the
/// wrapper not looking for skein's mark after its command was killed (the sabotage that was run:
/// the wrapper's look at its view after a SIGKILL removed, and it exits 137 with no line saying
/// who stopped it).
#[cfg(target_os = "linux")]
#[test]
fn a_running_job_the_owner_stops_is_killed_and_its_wrapper_says_so() {
    let fleet = Fleet::new(
        "skein-job-stop-running",
        PathBuf::from("/nonexistent-cgroup-root"),
        2,
    );
    let said = fleet.dir.path().join("job-said");
    let probe = format!(
        "echo $$ > {0}.tmp && mv {0}.tmp {0}; exec sleep 120",
        said.display()
    );
    let wrapper = fleet
        .wrapper()
        .args(["run", "--cores", "1", "--", "sh", "-c", &probe])
        .process_group(0)
        .spawn()
        .unwrap();
    let pid: u32 = eventually(Duration::from_secs(20), "the job never ran", || {
        fs::read_to_string(&said).ok()?.trim().parse().ok()
    });
    let job = job_in(&fleet, "granted");
    assert!(Path::new(&format!("/proc/{pid}")).exists());

    skein::jobs::ask_owner_stop(&fleet.places, &fleet.name, &job.id).unwrap();
    let (code, err) = ended(wrapper, Duration::from_secs(20));
    assert_eq!(code, Some(137), "{err}");
    assert!(
        err.contains("stopped by you (the owner) from the cockpit; its processes were killed"),
        "{err}"
    );
    eventually(
        Duration::from_secs(5),
        "the job's command survived the stop",
        || (!Path::new(&format!("/proc/{pid}")).exists()).then_some(()),
    );
    // A few of the scheduler's 100 ms ticks, so the `done` the wrapper wrote as it exited has
    // been read.
    std::thread::sleep(Duration::from_millis(500));
    let q = fleet.queue();
    let stopped = q.jobs.iter().find(|j| j.id == job.id).unwrap();
    assert_eq!(stopped.state, "stopped", "{q:#?}");
    // Its wrapper wrote `done` with 137 as it exited, after the stop had ended the job: a stop is
    // never read as a command that failed (SKEIN-1633).
    assert_eq!(stopped.exit, None, "{q:#?}");
}

/// Python's own start-up hook, put before `skein-job` in its process: the command a granted job
/// runs is held back until `go` is there, after `starting` is written. A busy machine puts the
/// same wait between the wrapper reading its grant and its command running.
const START_HELD: &str = "\
import os, subprocess, time
real, here = subprocess.Popen, os.path.dirname(os.path.abspath(__file__))
def held(argv, *a, **k):
    if 'SKEIN_JOB_ID' in (k.get('env') or {}):
        open(os.path.join(here, 'starting'), 'w').close()
        while not os.path.exists(os.path.join(here, 'go')):
            time.sleep(0.02)
    return real(argv, *a, **k)
subprocess.Popen = held
";

/// **A job stopped after its wrapper read the grant and before its command started does not run to
/// its end**: the stop finds nothing to kill then, and a later tick kills the command that started
/// since. Its wrapper says who stopped it and exits 137, as for any running job.
///
/// The command starts only once the queue reads `stopped`, and would write a file after 5 s.
///
/// What would make it fail: `tick` killing a stopped job's processes only on the tick that stops
/// it (the command runs to its end, the wrapper exits 0 and the file is there).
#[cfg(target_os = "linux")]
#[test]
fn a_job_stopped_as_its_command_starts_is_killed_and_does_not_finish() {
    let fleet = Fleet::new(
        "skein-job-stop-starting",
        PathBuf::from("/nonexistent-cgroup-root"),
        1,
    );
    let hook = fleet.dir.path().join("hook");
    fs::create_dir_all(&hook).unwrap();
    fs::write(hook.join("sitecustomize.py"), START_HELD).unwrap();
    let ran = fleet.dir.path().join("ran");
    let wrapper = fleet
        .wrapper()
        .env("PYTHONPATH", &hook)
        .args(["run", "--id", "j-late", "--cores", "1", "--", "sh", "-c"])
        .arg(format!("sleep 5; touch {}", ran.display()))
        .process_group(0)
        .spawn()
        .unwrap();
    eventually(
        Duration::from_secs(20),
        "the wrapper never went to start its command",
        || hook.join("starting").exists().then_some(()),
    );
    skein::jobs::ask_owner_stop(&fleet.places, &fleet.name, "j-late").unwrap();
    job_in(&fleet, "stopped");
    fs::write(hook.join("go"), "").unwrap();

    let (code, err) = ended(wrapper, Duration::from_secs(20));
    assert_eq!(code, Some(137), "{err}");
    assert!(
        err.contains("stopped by you (the owner) from the cockpit; its processes were killed"),
        "{err}"
    );
    assert!(!ran.exists(), "the stopped job's command ran to its end");
    assert_eq!(job_in(&fleet, "stopped").id, "j-late");
}

/// **A job is not run under an id another job of its box is running under**, since the two would
/// share a request, a grant and a stop: it says so, exits 2, and the first runs on.
///
/// What would make it fail: the wrapper not looking (the second runs, and its request replaces the
/// first's).
#[cfg(target_os = "linux")]
#[test]
fn a_job_is_not_run_under_the_id_of_one_still_running() {
    let fleet = Fleet::new(
        "skein-job-same-id",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    let first = fleet
        .wrapper()
        .args(["run", "--id", "j-one", "--cores", "1", "--", "sleep", "60"])
        .process_group(0)
        .spawn()
        .unwrap();
    let job = job_in(&fleet, "granted");
    let again = || {
        let out = fleet
            .wrapper()
            // Its own lock, so what stops it is the id and not the box's lock.
            .env("SKEIN_JOB_LOCK", fleet.dir.path().join("again.lock"))
            .args(["run", "--id", "j-one", "--cores", "1", "--", "echo", "ran"])
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let (code, said, err) = again();
    let still = job_in(&fleet, "granted");

    skein::jobs::ask_owner_stop(&fleet.places, &fleet.name, "j-one").unwrap();
    let (stopped, first_err) = ended(first, Duration::from_secs(20));
    assert_eq!((code, said.as_str()), (Some(2), ""), "{err}");
    assert!(err.contains("job j-one is already running here"), "{err}");
    assert_eq!((still.pid, still.started), (job.pid, job.started));
    assert_eq!(stopped, Some(137), "{first_err}");
}

/// **A finished job's queue entry says the status its command exited with** (SKEIN-1633): `true`
/// ends with 0, `exit 3` with 3, and a command that killed itself with SIGKILL with 137, as a
/// shell says it, still `done`. That one is a failure of its command, not the owner's stop, which
/// ends `stopped` with no status (the test above, and `jobs`'
/// `a_finished_job_says_whether_its_command_passed_and_a_stop_is_not_a_failure`).
///
/// What would make it fail: the wrapper not writing `exit` beside `done` (every status `None`),
/// or writing Python's negative status for a signal (`-9`, which the queue does not take as a
/// status, so the SIGKILL row reads `None`).
#[cfg(target_os = "linux")]
#[test]
fn a_finished_job_says_the_status_its_command_exited_with() {
    let fleet = Fleet::new(
        "skein-job-exit",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    let runs: [(&[&str], i32); 3] = [
        (&["true"], 0),
        (&["sh", "-c", "exit 3"], 3),
        (&["sh", "-c", "kill -9 $$"], 137),
    ];
    for (argv, code) in runs {
        let child = fleet
            .wrapper()
            .args(["run", "--cores", "1", "--"])
            .args(argv)
            .process_group(0)
            .spawn()
            .unwrap();
        let (got, err) = ended(child, Duration::from_secs(20));
        assert_eq!(got, Some(code), "{err}");
    }
    let exits: Vec<(String, String, Option<u8>)> =
        eventually(Duration::from_secs(10), "not every job ended", || {
            let q = fleet.queue();
            let all: Vec<_> = q
                .jobs
                .iter()
                .map(|j| (j.command.clone(), j.state.clone(), j.exit))
                .collect();
            (all.len() == 3 && all.iter().all(|(_, s, _)| s == "done")).then_some(all)
        });
    assert_eq!(
        exits,
        vec![
            ("true".to_string(), "done".to_string(), Some(0)),
            ("sh -c exit 3".to_string(), "done".to_string(), Some(3)),
            (
                "sh -c kill -9 $$".to_string(),
                "done".to_string(),
                Some(137)
            ),
        ]
    );
}

/// **A waiting job stays in the queue when the computer it is on has slept**: the first look after it
/// finds a view as old as the sleep, which skein, asleep too, has had no time to write again.
///
/// What would make it fail: the view's age by the clock on the wall taken for how long skein has not
/// answered. Every waiting job then starts at once, beside those that hold the cores.
#[cfg(target_os = "linux")]
#[test]
fn a_waiting_job_keeps_its_place_after_the_computer_slept() {
    let mut fleet = Fleet::new(
        "skein-job-slept",
        PathBuf::from("/nonexistent-cgroup-root"),
        1,
    );
    let go = fleet.dir.path().join("go");
    let holder = fleet
        .wrapper()
        .args(["run", "--cores", "1", "--", "sh", "-c"])
        .arg(format!(
            "until [ -e '{}' ]; do sleep 0.1; done",
            go.display()
        ))
        .process_group(0)
        .spawn()
        .unwrap();
    job_in(&fleet, "granted");
    let waiter = fleet
        .wrapper()
        .env("SKEIN_JOB_LOCK", fleet.dir.path().join("second.lock"))
        .env("SKEIN_JOB_UNANSWERED_SECONDS", "15")
        .args(["run", "--cores", "1", "--", "echo", "second-ran"])
        .process_group(0)
        .spawn()
        .unwrap();
    let id = job_in(&fleet, "waiting").id;
    // From here the test is skein: a view from before the sleep, and then one from after it.
    fleet.stop_ticking();
    let path = (fleet.places.states.join(&fleet.name)).join("signals/jobs.json");
    let view = |at: chrono::DateTime<chrono::Utc>, state: &str| {
        let mut view: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        view["at"] = at.to_rfc3339().into();
        for job in view["jobs"].as_array_mut().unwrap() {
            if job["id"] == *id {
                job["state"] = state.into();
            }
        }
        let new = path.with_extension("new");
        fs::write(&new, view.to_string()).unwrap();
        fs::rename(&new, &path).unwrap();
    };
    view(chrono::Utc::now() - chrono::Duration::hours(1), "waiting");
    // Three of the wrapper's looks.
    std::thread::sleep(Duration::from_secs(3));
    view(chrono::Utc::now(), "granted");
    let (out, err) = finish_within(waiter, Duration::from_secs(40)).unwrap();
    assert_eq!(out, "second-ran\n", "{err}");
    assert!(
        !err.contains("has not answered") && err.contains("; starting"),
        "it left the queue:\n{err}"
    );
    fs::write(&go, "").unwrap();
    finish_within(holder, Duration::from_secs(40)).unwrap();
}

/// Play the sending half of skein for one job asked onto another machine: wait for the queue to
/// hold it as `sending` with the box's list of its files beside its request, then leave `outcome`
/// where the tick reads it. Answers the job's id and the list the box wrote.
fn answer_the_send(fleet: &Fleet, outcome: &skein::jobs::remote::Outcome) -> (String, Vec<u8>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    let id = loop {
        if let Some(j) = fleet.queue().jobs.iter().find(|j| j.state == "sending") {
            break j.id.clone();
        }
        assert!(
            Instant::now() < deadline,
            "no job was held as sending:\n{:#?}",
            fleet.queue()
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let list = fs::read(
        fleet
            .places
            .requests
            .join(&fleet.name)
            .join(format!("{id}.files")),
    )
    .expect("the wrapper filed its list of files beside its request");
    let dir = skein::jobs::remote::results_dir(&fleet.places).join(&fleet.name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!("{id}.json")),
        serde_json::to_string(outcome).unwrap(),
    )
    .unwrap();
    (id, list)
}

/// Play the follower for job `id` of `fleet`'s box: what came back from the other machine, written
/// where the wrapper reads it, its output first and then its end.
fn bring_back(fleet: &Fleet, id: &str, output: &[u8], end: &skein::remotejob::End) {
    let dir = skein::jobs::remote::remote_dir(&fleet.places, &fleet.name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{id}.out")), output).unwrap();
    fs::write(
        dir.join(format!("{id}.end")),
        serde_json::to_string(end).unwrap(),
    )
    .unwrap();
}

/// **`skein-job run --on <machine>` files its checkout's list with its request and is held for
/// the send; when the send says it runs here, it says why and runs here in the queue; when the
/// send says it went, it says what crossed and where, runs nothing here, prints the output that
/// comes back (the far wrapper's own lines on stderr as `skein-job: on mini-01: …`, the command's on
/// stdout untouched, a last line with no newline included), and exits with the status that came
/// back (SKEIN-1744).**
///
/// The real wrapper against the real tick, with this test standing in for the send itself
/// (`remotejob::send`, whose own tests cover its reasons). What would make it fail: a wrapper
/// that does not file `on` or the list (no job is ever `sending`), one that runs the command after
/// its job was sent (the marker appears), one that does not say the reason it runs here, a tick
/// that grants the job while it is being sent, a wrapper that exits before the end comes back or
/// with another status than it says (the exit is 75, not 3), one that prints the far wrapper's
/// lines as the command's or drops the prefix, or one that holds a last partial line.
#[cfg(target_os = "linux")]
#[test]
fn a_job_asked_onto_another_machine_runs_here_with_the_reason_or_says_where_it_went() {
    if Command::new("git").arg("--version").output().is_err() {
        return skip("git is not here, so a checkout's files cannot be listed");
    }
    let fleet = Fleet::new("skein-job-on", PathBuf::from("/nonexistent-cgroup-root"), 2);
    let tree = fleet.dir.path().join("tree");
    fs::create_dir_all(&tree).unwrap();
    let git = |args: &[&str]| {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&tree)
            .output()
            .unwrap()
            .status
            .success());
    };
    git(&["init", "-q"]);
    fs::write(tree.join("tracked.rs"), "fn main() {}\n").unwrap();
    fs::write(tree.join(".gitignore"), "target/\n").unwrap();
    fs::create_dir_all(tree.join("target")).unwrap();
    fs::write(tree.join("target/ignored"), "x").unwrap();
    git(&["add", "tracked.rs", ".gitignore"]);
    fs::write(tree.join("untracked.rs"), "\n").unwrap();
    let marker = fleet.dir.path().join("ran-here");
    let command = format!("touch {}", marker.display());

    // Sent there: nothing runs here.
    let child = fleet
        .wrapper()
        .current_dir(&tree)
        .args(["run", "--on", "mini-01", "--", "sh", "-c", &command])
        .process_group(0)
        .spawn()
        .unwrap();
    let sent = skein::jobs::remote::Sent {
        machine: "mini-01".into(),
        files: 3,
        bytes: 20,
        changed: 2,
        not_deleted: "it cannot read the list of what your last job left".into(),
        visiting_box: "visiting-f1ee7abc-web-main".into(),
        window: "@7".into(),
        ..Default::default()
    };
    let (id, list) = answer_the_send(&fleet, &skein::jobs::remote::Outcome::Sent(sent));
    let request = fleet.places.requests.join(&fleet.name);
    let request = fs::read_to_string(request.join(format!("{id}.json"))).unwrap();
    let request: skein::jobs::Request = serde_json::from_str(&request).unwrap();
    assert_eq!(
        Path::new(&request.top),
        tree.canonicalize().unwrap(),
        "it does not say which checkout the list is of"
    );
    let output = b"skein-job: 1st in the fleet's heavy-work queue: waiting for 4 cores (2 free)\n\
                   compiling skein\nskein-job: granted 4 cores; starting\nhello, no newline";
    bring_back(
        &fleet,
        &id,
        output,
        &skein::remotejob::End {
            exit: 3,
            said: None,
            size: output.len() as u64,
        },
    );
    let mut listed: Vec<&[u8]> = list.split(|b| *b == 0).filter(|p| !p.is_empty()).collect();
    listed.sort();
    assert_eq!(
        listed,
        [&b".gitignore"[..], b"tracked.rs", b"untracked.rs"],
        "the list is the checkout's tracked and unignored files"
    );
    let status = {
        let mut child = child;
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(s) = child.try_wait().unwrap() {
                break (s, child);
            }
            assert!(
                Instant::now() < deadline,
                "the wrapper did not end once its job was sent"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let (exit, mut child) = status;
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    assert_eq!(exit.code(), Some(3), "{err}");
    assert_eq!(
        out, "compiling skein\nhello, no newline",
        "the command's output, and only it, on stdout"
    );
    assert!(
        err.contains("skein-job: on mini-01: 1st in the fleet's heavy-work queue")
            && err.contains("skein-job: on mini-01: granted 4 cores; starting\n"),
        "{err}"
    );
    assert!(
        err.contains("sent 3 files") && err.contains("to mini-01"),
        "{err}"
    );
    assert!(
        err.contains("mini-01 deleted nothing: it cannot read the list of what your last job left"),
        "{err}"
    );
    // Its wrapper wrote the status that came back, so the queue ends it as any job.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fleet
        .queue()
        .jobs
        .iter()
        .any(|j| j.id == id && j.state == "done" && j.exit == Some(3))
    {
        assert!(
            Instant::now() < deadline,
            "the sent job did not end done with 3:\n{:#?}",
            fleet.queue()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        err.contains("visiting-f1ee7abc-web-main, window @7"),
        "{err}"
    );
    assert!(
        !marker.exists(),
        "a job sent to another machine also ran here:\n{err}"
    );

    // Refused there: it says why, then runs here, granted by this machine's queue.
    let child = fleet
        .wrapper()
        .current_dir(&tree)
        .args(["run", "--on", "mini-01", "--", "sh", "-c", &command])
        .process_group(0)
        .spawn()
        .unwrap();
    let why = "mini-01 does not take jobs from other machines now; running here";
    let _ = answer_the_send(&fleet, &skein::jobs::remote::Outcome::Here(why.to_string()));
    let (_, err) = finish_within(child, Duration::from_secs(20)).unwrap();
    assert!(
        err.contains(&format!("not sent to mini-01: {why}")),
        "{err}"
    );
    assert!(
        marker.exists(),
        "the job that could not be sent did not run here:\n{err}"
    );
    assert!(
        fleet
            .queue()
            .jobs
            .iter()
            .any(|j| j.on_said == why && j.granted_cores > 0),
        "it ran here without this machine's queue granting it:\n{:#?}",
        fleet.queue()
    );
}

/// **A job sent to another machine does not wait for this box's own heavy job; one that comes back
/// to run here does, and is granted no cores until it has this box's lock** (SKEIN-2076). The first
/// job holds the lock all along.
///
/// What would make it fail: the box's lock taken before the job is sent (nothing is held as
/// `sending`), or a job sent back filed as if it had the lock (it is `granted` cores here while the
/// first job runs).
#[cfg(target_os = "linux")]
#[test]
fn a_job_sent_away_does_not_wait_for_this_boxs_own_job() {
    if Command::new("git").arg("--version").output().is_err() {
        return skip("git is not here, so a checkout's files cannot be listed");
    }
    let fleet = Fleet::new(
        "skein-job-on-busy",
        PathBuf::from("/nonexistent-cgroup-root"),
        4,
    );
    let tree = a_checkout(&fleet);
    let gate = fleet.dir.path().join("gate");
    let first = fleet
        .wrapper()
        .args(["run", "--cores", "1", "--", "sh", "-c"])
        .arg(format!(
            "while [ ! -e {} ]; do sleep 0.1; done",
            gate.display()
        ))
        .process_group(0)
        .spawn()
        .unwrap();
    job_in(&fleet, "granted");
    let away = || {
        fleet
            .wrapper()
            .current_dir(&tree)
            .args([
                "run", "--cores", "1", "--on", "mini-01", "--", "echo", "ran-here",
            ])
            .process_group(0)
            .spawn()
            .unwrap()
    };

    let sent = away();
    let there = skein::jobs::remote::Sent {
        machine: "mini-01".into(),
        ..Default::default()
    };
    let (id, _) = answer_the_send(&fleet, &skein::jobs::remote::Outcome::Sent(there));
    bring_back(
        &fleet,
        &id,
        b"ran-there\n",
        &skein::remotejob::End {
            exit: 0,
            said: None,
            size: 10,
        },
    );
    let (out, err) = finish_within(sent, Duration::from_secs(20)).unwrap();
    assert_eq!(out, "ran-there\n", "{err}");

    let back = away();
    let why = "mini-01 does not take jobs from other machines now; running here";
    let (id, _) = answer_the_send(&fleet, &skein::jobs::remote::Outcome::Here(why.into()));
    let mine = || fleet.queue().jobs.into_iter().find(|j| j.id == id).unwrap();
    eventually(Duration::from_secs(10), "it was not sent back", || {
        (!mine().on_said.is_empty()).then_some(())
    });
    for _ in 0..20 {
        let job = mine();
        assert_eq!(
            (job.state.as_str(), job.box_lock),
            ("waiting", true),
            "{job:#?}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    fs::write(&gate, "").unwrap();
    let (out, err) = finish_within(back, Duration::from_secs(20)).unwrap();
    assert_eq!(out, "ran-here\n", "{err}");
    assert!(
        err.contains(&format!("not sent to mini-01: {why}")),
        "{err}"
    );
    finish_within(first, Duration::from_secs(10)).unwrap();
}

/// **A job the owner stops while it is being sent says that it may have arrived there, ends 137,
/// and is told to stop there once its send says it went** (SKEIN-2076). What would make it fail:
/// the wrapper saying the command did not run, which it cannot know, or the send's outcome dropped
/// because the job is no longer being sent (`sent` stays empty, so nobody tells that machine).
#[cfg(target_os = "linux")]
#[test]
fn a_job_stopped_while_it_is_being_sent_is_stopped_there_too() {
    if Command::new("git").arg("--version").output().is_err() {
        return skip("git is not here, so a checkout's files cannot be listed");
    }
    let fleet = Fleet::new(
        "skein-job-stop-sending",
        PathBuf::from("/nonexistent-cgroup-root"),
        2,
    );
    let child = fleet
        .wrapper()
        .current_dir(a_checkout(&fleet))
        .args(["run", "--on", "mini-01", "--", "true"])
        .process_group(0)
        .spawn()
        .unwrap();
    let id = job_in(&fleet, "sending").id;
    skein::jobs::ask_owner_stop(&fleet.places, &fleet.name, &id).unwrap();
    let (code, err) = ended(child, Duration::from_secs(20));
    assert_eq!(code, Some(137), "{err}");
    assert!(
        err.contains("while it was being sent to mini-01")
            && err.contains("if it arrived there skein stops it there"),
        "{err}"
    );
    let went = skein::jobs::remote::Outcome::Sent(skein::jobs::remote::Sent::default());
    let sent = skein::jobs::remote::results_dir(&fleet.places);
    skein::jobs::remote::write_outcome(&sent, &fleet.name, &id, &went).unwrap();
    let told = eventually(Duration::from_secs(10), "nobody tells mini-01", || {
        let told = skein::jobs::remote::to_send(&fleet.queue());
        (!told.is_empty()).then_some(told)
    });
    assert!(told[0].follow && told[0].id == id, "{told:?}");
}

/// A checkout with one tracked file, for a job asked onto another machine to list.
fn a_checkout(fleet: &Fleet) -> PathBuf {
    let tree = fleet.dir.path().join("tree");
    fs::create_dir_all(&tree).unwrap();
    for args in [&["init", "-q"][..], &["add", "a.rs"][..]] {
        if args[0] == "add" {
            fs::write(tree.join("a.rs"), "\n").unwrap();
        }
        assert!(Command::new("git")
            .args(args)
            .current_dir(&tree)
            .output()
            .unwrap()
            .status
            .success());
    }
    tree
}

/// **A job sent to another machine whose output stops coming, with skein here not answering
/// either, is given up after `SKEIN_JOB_LOST_SECONDS`: the output so far is printed, the wrapper
/// says the job may still be running there, and exits 75** (SKEIN-1744, the design's "mini-01
/// stops answering mid-job"). What would make it fail: a wrapper that waits for an end for ever
/// (the bound trips), one that exits before printing what had come back, or one that exits with
/// anything but 75.
#[cfg(target_os = "linux")]
#[test]
fn a_followed_job_whose_machine_goes_quiet_ends_75_with_its_output_so_far() {
    if Command::new("git").arg("--version").output().is_err() {
        return skip("git is not here, so a checkout's files cannot be listed");
    }
    let mut fleet = Fleet::new(
        "skein-job-lost",
        PathBuf::from("/nonexistent-cgroup-root"),
        2,
    );
    let tree = a_checkout(&fleet);
    let child = fleet
        .wrapper()
        .current_dir(&tree)
        .env("SKEIN_JOB_LOST_SECONDS", "2")
        .args(["run", "--on", "mini-01", "--", "true"])
        .process_group(0)
        .spawn()
        .unwrap();
    let (id, _) = answer_the_send(
        &fleet,
        &skein::jobs::remote::Outcome::Sent(skein::jobs::remote::Sent {
            machine: "mini-01".into(),
            ..Default::default()
        }),
    );
    let dir = skein::jobs::remote::remote_dir(&fleet.places, &fleet.name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{id}.out")), "half way\n").unwrap();
    // Wait for the wrapper to be following, then skein here goes away.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !fleet
        .queue()
        .jobs
        .iter()
        .any(|j| j.id == id && j.state == "sent")
    {
        assert!(Instant::now() < deadline, "the job was never sent");
        std::thread::sleep(Duration::from_millis(50));
    }
    fleet.stop_ticking();
    let started = Instant::now();
    let mut child = child;
    let exit = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(
            started.elapsed() < Duration::from_secs(40),
            "the wrapper waited for an end that will never come"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    let (mut out, mut err) = (String::new(), String::new());
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    assert_eq!(exit.code(), Some(75), "{err}");
    assert_eq!(out, "half way\n", "{err}");
    assert!(err.contains("may still be running on mini-01"), "{err}");
}

/// **A job that was being sent when skein here stopped answering is not run here, since the other
/// machine may have it: it ends 75, saying so, and is cancelled, which is what has skein stop it
/// there; and what skein does not know of a send is said while it lasts** (SKEIN-2076).
///
/// What would make it fail: the wrapper running the command after 30 s without skein, as it does
/// for a job that was never being sent (`ran-here` is printed), or its request left asking.
#[cfg(target_os = "linux")]
#[test]
fn a_job_being_sent_when_skein_goes_quiet_is_not_run_here_as_well() {
    if Command::new("git").arg("--version").output().is_err() {
        return skip("git is not here, so a checkout's files cannot be listed");
    }
    let mut fleet = Fleet::new(
        "skein-job-quiet-send",
        PathBuf::from("/nonexistent-cgroup-root"),
        2,
    );
    let child = fleet
        .wrapper()
        .current_dir(a_checkout(&fleet))
        .env("SKEIN_JOB_UNANSWERED_SECONDS", "4")
        .args(["run", "--on", "mini-01", "--", "echo", "ran-here"])
        .process_group(0)
        .spawn()
        .unwrap();
    let id = job_in(&fleet, "sending").id;
    let notes = skein::jobs::remote::results_dir(&fleet.places).join(&fleet.name);
    fs::create_dir_all(&notes).unwrap();
    let note = notes.join(format!("{id}{}", skein::jobs::remote::UNSURE));
    fs::write(note, "mini-01 may have it: asking again").unwrap();
    let state = fleet.places.states.join(&fleet.name);
    eventually(Duration::from_secs(10), "the note is not shown", || {
        let view = skein::jobs::read_view(&state)?;
        view.jobs
            .iter()
            .any(|j| j.reason.contains("may have it"))
            .then_some(())
    });
    // Long enough for the wrapper, which looks once a second, to say it.
    std::thread::sleep(Duration::from_secs(2));
    fleet.stop_ticking();
    let (code, err) = ended(child, Duration::from_secs(30));
    assert_eq!(code, Some(75), "{err}");
    assert!(
        err.contains("mini-01 may have it: asking again")
            && err.contains("it may be running there, so it was not run here"),
        "{err}"
    );
    let request = fleet.places.requests.join(&fleet.name);
    let request = fs::read_to_string(request.join(format!("{id}.json"))).unwrap();
    assert!(request.contains("cancelled"), "{request}");
}

/// **`--id ID --keep-output`, as skein starts a job in a visiting box, runs under that id in the
/// queue, keeps every line, the wrapper's and the command's on both streams, in `<id>.out` in its
/// drop-box, and writes the status to `<id>.exit` only after the output** (SKEIN-1744). What would
/// make it fail: the id ignored (no queue entry under it, so the sending machine's Stop finds
/// nothing), output left on the terminal (nothing for the sending machine to read), stderr not
/// kept, or the status not written (the sending machine never sees the job end).
#[cfg(target_os = "linux")]
#[test]
fn a_job_with_its_output_kept_writes_its_output_then_its_status_in_its_drop_box() {
    let fleet = Fleet::new(
        "skein-job-kept",
        // Not a visiting box's name: the tick's jobs list would then look up skein's record of
        // it under $SKEIN_HOME, which this process does not have. The wrapper reads no name.
        PathBuf::from("/nonexistent-cgroup-root"),
        2,
    );
    let child = fleet
        .wrapper()
        .args([
            "run",
            "--id",
            "j-kept0001",
            "--keep-output",
            "--",
            "sh",
            "-c",
            "echo to-stdout; echo to-stderr >&2; exit 4",
        ])
        .process_group(0)
        .spawn()
        .unwrap();
    let (out, err) = finish_within(child, Duration::from_secs(30)).unwrap();
    assert!(
        out.is_empty() && err.is_empty(),
        "kept output went to the terminal:\n{out}\n{err}"
    );
    let drop = fleet.places.requests.join(&fleet.name);
    let kept = fs::read_to_string(drop.join("j-kept0001.out")).unwrap_or_default();
    assert!(
        kept.contains("to-stdout\n") && kept.contains("to-stderr\n"),
        "{kept}"
    );
    assert!(
        kept.contains("skein-job: "),
        "the wrapper's own lines were not kept: {kept}"
    );
    assert_eq!(
        fs::read_to_string(drop.join("j-kept0001.exit"))
            .unwrap_or_default()
            .trim(),
        "4"
    );
    assert!(
        fleet.queue().jobs.iter().any(|j| j.id == "j-kept0001"),
        "the job did not run under the id it was given:\n{:#?}",
        fleet.queue()
    );
    let refused = fleet
        .wrapper()
        .args(["run", "--id", "../x", "--", "true"])
        .output()
        .unwrap();
    assert_eq!(
        refused.status.code(),
        Some(2),
        "an id that is a path was taken"
    );
}

/// **Of a command that prints more than is kept, the first part is kept as it comes, and the last once
/// it ends, with a line at each that says so**; one that prints less is kept whole.
///
/// What would make it fail: the output written on without end (the file is as long as what was
/// printed), its last lines lost, or nothing said where the rest is missing.
#[cfg(target_os = "linux")]
#[test]
fn a_kept_job_that_prints_without_end_keeps_its_first_and_last_output() {
    let fleet = Fleet::new(
        "skein-job-prints",
        PathBuf::from("/nonexistent-cgroup-root"),
        2,
    );
    let drop = fleet.places.requests.join(&fleet.name);
    let kept = |id: &str, lines: u32| {
        let child = fleet
            .wrapper()
            .env("SKEIN_JOB_KEPT_FIRST", "10000")
            .env("SKEIN_JOB_KEPT_LAST", "2000")
            .args(["run", "--id", id, "--keep-output", "--"])
            .args(["seq", "-f", "line %06g", &lines.to_string()])
            .process_group(0)
            .spawn()
            .unwrap();
        finish_within(child, Duration::from_secs(60)).unwrap();
        fs::read_to_string(drop.join(format!("{id}.out"))).unwrap()
    };
    let printed = |said: &str| -> Vec<u32> {
        let lines = said.lines().filter_map(|l| l.strip_prefix("line "));
        lines.filter_map(|n| n.parse().ok()).collect()
    };
    let whole = kept("j-prints1", 900);
    assert_eq!(printed(&whole), (1..=900).collect::<Vec<_>>());

    let long = kept("j-prints2", 200_000);
    assert!(long.len() < 14_000, "{} bytes were kept", long.len());
    let numbers = printed(&long);
    assert_eq!(numbers[..800], (1..=800).collect::<Vec<_>>());
    assert_eq!(
        numbers[numbers.len() - 100..],
        (199_901..=200_000).collect::<Vec<_>>()
    );
    let at = |what: &str| long.find(what).unwrap_or_else(|| panic!("{what}: {long}"));
    assert!(
        at("\nskein-job: this command has printed 10000 bytes")
            < at("\nskein-job: 2 MB of this command's output is left out here"),
        "{long}"
    );
}

/// **A job whose output is kept reads as running while its wrapper runs and as lost once it is
/// killed, and a second wrapper of its id does not run its command** (SKEIN-2076): the shipped
/// wrapper against what the machine that sent the job is answered.
///
/// What would make it fail: the output's lock not taken by the wrapper (lost while it runs), let
/// go of before it exits, or held by its command (never lost); or `<id>.out` opened again by the
/// second one.
#[cfg(target_os = "linux")]
#[test]
fn a_kept_job_whose_wrapper_is_killed_reads_as_lost_and_never_runs_twice() {
    use skein::remotejob::{read_output, FarJob, State};
    let fleet = Fleet::new(
        "skein-job-lost",
        PathBuf::from("/nonexistent-cgroup-root"),
        2,
    );
    let run = |command: &str| {
        fleet
            .wrapper()
            .args(["run", "--id", "j-kept0002", "--keep-output", "--"])
            .args(["sh", "-c", command])
            .process_group(0)
            .spawn()
            .unwrap()
    };
    let drop = fleet.places.requests.join(&fleet.name);
    let read = || {
        let mut job = FarJob {
            id: "j-kept0002".into(),
            ..FarJob::default()
        };
        job.catch_up(&drop, 0).unwrap();
        (job, read_output(&drop, "j-kept0002", 0).unwrap())
    };
    let mut first = run("echo begun; exec sleep 60");
    eventually(Duration::from_secs(20), "it did not start", || {
        let (job, bytes) = read();
        assert_ne!(job.state, State::Lost, "lost while its wrapper runs");
        String::from_utf8_lossy(&bytes)
            .contains("begun")
            .then_some(())
    });
    first.kill().unwrap();
    first.wait().unwrap();
    let (job, _) = read();
    assert_eq!(job.state, State::Lost);
    // SAFETY: the group this test made for the wrapper and its command.
    unsafe { libc::kill(-(first.id() as i32), libc::SIGKILL) };

    let (_, err) = finish_within(run("echo again"), Duration::from_secs(20)).unwrap();
    assert!(err.contains("here already; not run again"), "{err}");
    let (job, bytes) = read();
    let kept = String::from_utf8_lossy(&bytes);
    assert!(
        job.state == State::Lost && !kept.contains("again"),
        "{job:?}: {kept}"
    );
}

/// **The wait line offers the paired machine with the most free cores, when one has the cores the
/// waiting job needs, as the command to run there; never a machine without them, and nothing when
/// what skein wrote is stale** (SKEIN-1744, the design's "The agent's wait line"). The wrapper's
/// own `wait_line`, loaded from the shipped file. What would make it fail: the offer not read
/// (no clause), a machine offered with fewer free cores than the job needs (`mini-02` named), the
/// clause's command not this job's (`--on mini-01 -- cargo test` absent), or a stale file offered.
#[test]
fn the_wait_line_offers_a_machine_with_the_cores_and_only_then() {
    let dir = Scratch::temp("skein-job-offer");
    fs::write(dir.path().join("skein-job"), WRAPPER).unwrap();
    let state = dir.path().join("state");
    fs::create_dir_all(state.join("signals")).unwrap();
    let now = chrono::Utc::now();
    let secs = now.timestamp() as u64;
    let offers = |at: chrono::DateTime<chrono::Utc>| skein::remotejob::Offers {
        at: at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        machines: vec![
            skein::remotejob::Offer {
                name: "mini-02".into(),
                free: 2,
                heard_at: secs,
            },
            skein::remotejob::Offer {
                name: "mini-01".into(),
                free: 7,
                heard_at: secs - 12,
            },
        ],
    };
    let line = |needs: u32| -> String {
        let script = format!(
            "import importlib.machinery, importlib.util, sys\n\
             l = importlib.machinery.SourceFileLoader('skein_job', sys.argv[1])\n\
             m = importlib.util.module_from_spec(importlib.util.spec_from_loader('skein_job', l))\n\
             l.exec_module(m)\n\
             m.ARGV[:] = ['cargo', 'test', 'a b']\n\
             print(m.wait_line({{'position': 2, 'reason': 'waiting for {needs} cores (1 free)', \
             'cores': {needs}}}, []))\n"
        );
        let out = Command::new("python3")
            .arg("-c")
            .arg(script)
            .arg(dir.path().join("skein-job"))
            .env("SKEIN_STATE", &state)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let write = |o: &skein::remotejob::Offers| {
        fs::write(
            state.join("signals/machines.json"),
            serde_json::to_string(o).unwrap(),
        )
        .unwrap()
    };
    write(&offers(now));
    let said = line(4);
    assert!(
        // 12 s, or 13 when the second turned between writing and reading.
        said.contains("; mini-01 has 7 cores free (seen 1")
            && said.ends_with(" s ago): skein-job run --on mini-01 -- cargo test 'a b'"),
        "{said}"
    );
    assert!(!said.contains("mini-02"), "{said}");
    let said = line(8);
    assert!(
        !said.contains("--on"),
        "a machine without the cores was offered: {said}"
    );
    write(&offers(now - chrono::Duration::seconds(300)));
    let said = line(4);
    assert!(!said.contains("--on"), "a stale offer was offered: {said}");
}

/// **A job waiting behind one whose command has run before says roughly when it is likely to
/// start: `likely to start in about 10m`** (SKEIN-1608, pinned by SKEIN-1891). Through the real
/// scheduler and the shipped wrapper, as an agent hears it.
///
/// One core. `sleep 60` has run before in this repo, for 600 s by the history the tick reads, and
/// holds the core; a second job of one core files behind it. Its wait line must be its place and
/// reason, and end with the guess, said in minutes: 600 s less the second or so the holder has run
/// rounds to 10. What would make it fail: the wrapper not saying `start_secs` (the sabotage that
/// was run: no line with the clause is ever written, and the wait for it fails), the tick not
/// guessing (`rough_start` answering `None`, also run: the same), or the line worded otherwise
/// (`around 10m` for `about 10m`, and `1st in the queue`, each run and each failed).
#[cfg(target_os = "linux")]
#[test]
fn a_waiting_job_says_when_it_is_likely_to_start() {
    let fleet = Fleet::new(
        "skein-job-eta",
        PathBuf::from("/nonexistent-cgroup-root"),
        1,
    );
    // The repo of a box is its own name here (`Fleet::new`'s `repo_of`).
    let history = serde_json::json!({"schema": 1, "commands": [{
        "repo": fleet.name, "command": "sleep 60",
        "runs": [{"ended": "2026-12-15T09:00:00Z", "asked": 1, "avg_cores": 1.0, "secs": 600}],
    }]});
    fs::create_dir_all(fleet.places.queue.parent().unwrap()).unwrap();
    fs::write(fleet.places.history(), history.to_string()).unwrap();
    let holder = fleet
        .wrapper()
        .args(["run", "--id", "j-hold", "--cores", "1", "--", "sleep", "60"])
        .process_group(0)
        .spawn()
        .unwrap();
    let held = job_in(&fleet, "granted");
    assert_eq!(
        held.expect_secs,
        Some(600),
        "the history was not read for the holder: {held:#?}"
    );
    let said = fleet.dir.path().join("waiter.err");
    let waiter = fleet
        .wrapper()
        // A lock of its own, or it waits behind the holder before it reaches the queue.
        .env("SKEIN_JOB_LOCK", fleet.dir.path().join("j-wait.lock"))
        .args(["run", "--id", "j-wait", "--cores", "1", "--", "true"])
        .stderr(fs::File::create(&said).unwrap())
        .process_group(0)
        .spawn()
        .unwrap();
    let line = eventually(
        Duration::from_secs(20),
        "the waiting job never said when it is likely to start",
        || {
            fs::read_to_string(&said)
                .unwrap_or_default()
                .lines()
                .find(|l| l.contains("likely to start"))
                .map(str::to_string)
        },
    );
    assert!(
        line.starts_with("skein-job: 1st in the fleet's heavy-work queue: waiting for "),
        "{line}"
    );
    assert!(line.ends_with("; likely to start in about 10m"), "{line}");

    skein::jobs::ask_owner_stop(&fleet.places, &fleet.name, "j-hold").unwrap();
    let (code, err) = ended(holder, Duration::from_secs(20));
    assert_eq!(code, Some(137), "{err}");
    // Its stderr is the file, not a pipe `ended` could read.
    let mut waiter = waiter;
    let status = eventually(Duration::from_secs(20), "the waiting job never ran", || {
        waiter.try_wait().unwrap()
    });
    assert_eq!(
        status.code(),
        Some(0),
        "{}",
        fs::read_to_string(&said).unwrap_or_default()
    );
}

/// The place and reason lines a waiting wrapper has written to `said` so far, each cut before the
/// jobs running now.
fn wait_lines(said: &Path) -> Vec<String> {
    fs::read_to_string(said)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains("in the fleet's heavy-work queue"))
        .map(|l| l.split("; running now").next().unwrap().to_string())
        .collect()
}

/// A one-core fleet whose core `j-hold` has, and `j-wait` waiting on it, short of memory, with
/// its stderr in the file returned.
///
fn a_job_short_of_memory(
    prefix: &str,
    say_again: Option<&str>,
) -> (Fleet, std::process::Child, std::process::Child, PathBuf) {
    let fleet = Fleet::new(prefix, PathBuf::from("/nonexistent-cgroup-root"), 1);
    let holder = fleet
        .wrapper()
        .args([
            "run", "--id", "j-hold", "--cores", "1", "--", "sleep", "120",
        ])
        .process_group(0)
        .spawn()
        .unwrap();
    job_in(&fleet, "granted");
    *fleet.mem_free.lock().unwrap() = Some(1024);
    let said = fleet.dir.path().join("waiter.err");
    let mut waiter = fleet.wrapper();
    waiter
        // A lock of its own, or it waits behind the holder before it reaches the queue.
        .env("SKEIN_JOB_LOCK", fleet.dir.path().join("j-wait.lock"))
        .env_remove("SKEIN_JOB_SAY_AGAIN_SECONDS")
        .args(["run", "--id", "j-wait", "--cores", "1", "--", "true"])
        .stderr(fs::File::create(&said).unwrap())
        .process_group(0);
    if let Some(secs) = say_again {
        waiter.env("SKEIN_JOB_SAY_AGAIN_SECONDS", secs);
    }
    let waiter = waiter.spawn().unwrap();
    (fleet, holder, waiter, said)
}

/// Stop `j-hold`, and wait for `j-wait` to be granted and to end 0.
fn let_the_waiter_run(
    fleet: &Fleet,
    holder: std::process::Child,
    mut waiter: std::process::Child,
    said: &Path,
) {
    *fleet.mem_free.lock().unwrap() = None;
    skein::jobs::ask_owner_stop(&fleet.places, &fleet.name, "j-hold").unwrap();
    let (code, err) = ended(holder, Duration::from_secs(20));
    assert_eq!(code, Some(137), "{err}");
    let status = eventually(Duration::from_secs(20), "the waiting job never ran", || {
        waiter.try_wait().unwrap()
    });
    let err = fs::read_to_string(said).unwrap();
    assert_eq!(status.code(), Some(0), "{err}");
    assert!(err.contains("skein-job: granted 1 core; starting"), "{err}");
}

/// **A queued job says why it waits once, however the free memory moves, and again when it comes
/// to wait for cores instead** (SKEIN-2032).
///
/// The free memory takes four values, and each is left standing until the box's view gives it as
/// the reason and the wrapper, which looks once a second, has had time to read it. What would make
/// it fail: the reason compared with its figures in it (a line for each value), the kind of
/// reason not compared (no second line), or a kind already said said again as soon as the reason
/// goes back to it (a third line), as it does by the second for a job short of both.
#[cfg(target_os = "linux")]
#[test]
fn a_queued_job_says_why_it_waits_once_until_the_kind_of_reason_changes() {
    let (fleet, holder, waiter, said) = a_job_short_of_memory("skein-job-quiet", None);
    let view = fleet
        .places
        .states
        .join(&fleet.name)
        .join("signals/jobs.json");
    let mut reasons = Vec::new();
    for free in [1024, 512, 1536, 205] {
        *fleet.mem_free.lock().unwrap() = Some(free);
        let reason = eventually(
            Duration::from_secs(20),
            "the view never gave the new free memory as the reason",
            || {
                let v: serde_json::Value =
                    serde_json::from_str(&fs::read_to_string(&view).ok()?).ok()?;
                let job = v["jobs"].as_array()?.iter().find(|j| j["id"] == "j-wait")?;
                let reason = job["reason"].as_str()?.to_string();
                (reason.starts_with("memory: ") && !reasons.contains(&reason)).then_some(reason)
            },
        );
        reasons.push(reason);
        std::thread::sleep(Duration::from_millis(2500));
    }
    let lines = wait_lines(&said);
    assert_eq!(
        lines,
        [format!(
            "skein-job: 1st in the fleet's heavy-work queue: {}",
            reasons[0]
        )],
        "the reasons it was given in turn: {reasons:#?}"
    );

    *fleet.mem_free.lock().unwrap() = Some(64 * 1024);
    let lines = eventually(
        Duration::from_secs(20),
        "no second line once the job waited for cores",
        || Some(wait_lines(&said)).filter(|l| l.len() > 1),
    );
    assert_eq!(
        lines[1..],
        ["skein-job: 1st in the fleet's heavy-work queue: waiting for 1 core (0 free)"],
    );
    // Back to memory, and to cores.
    for free in [1024, 64 * 1024] {
        *fleet.mem_free.lock().unwrap() = Some(free);
        std::thread::sleep(Duration::from_millis(2500));
    }
    let_the_waiter_run(&fleet, holder, waiter, &said);
    let lines = wait_lines(&said);
    assert_eq!(lines.len(), 2, "{lines:#?}");
}

/// **A job still waiting for the same reason says so again after a while, and says its new place
/// at once** (SKEIN-2032).
///
/// Said again after 3 s here, where a box waits five minutes. Then a job filed with `--first`
/// takes its place, with the wait set past the test's length. What would make it fail: the time
/// or the place left out of what a line is said again for.
#[cfg(target_os = "linux")]
#[test]
fn a_queued_job_says_its_reason_again_after_a_while_and_when_its_place_changes() {
    let (fleet, holder, waiter, said) = a_job_short_of_memory("skein-job-again", Some("3"));
    let lines = eventually(
        Duration::from_secs(20),
        "the line was not said again",
        || Some(wait_lines(&said)).filter(|l| l.len() > 1),
    );
    assert_eq!(lines[0], lines[1]);
    let_the_waiter_run(&fleet, holder, waiter, &said);

    let (fleet, holder, waiter, said) = a_job_short_of_memory("skein-job-place", None);
    eventually(Duration::from_secs(20), "no first line", || {
        wait_lines(&said).pop()
    });
    let first = fleet
        .wrapper()
        .env("SKEIN_JOB_LOCK", fleet.dir.path().join("j-first.lock"))
        .args(["run", "--first", "--id", "j-first", "--cores", "1", "--"])
        .arg("true")
        .process_group(0)
        .spawn()
        .unwrap();
    let lines = eventually(
        Duration::from_secs(20),
        "its new place was not said",
        || Some(wait_lines(&said)).filter(|l| l.len() > 1),
    );
    assert!(
        lines[1].starts_with("skein-job: 2nd in the fleet's heavy-work queue: memory: "),
        "{lines:#?}"
    );
    skein::jobs::ask_owner_stop(&fleet.places, &fleet.name, "j-first").unwrap();
    let (code, err) = ended(first, Duration::from_secs(20));
    assert_eq!(code, Some(137), "{err}");
    let_the_waiter_run(&fleet, holder, waiter, &said);
}

/// **`skein-job bump ID` moves the box's waiting job ahead of its other one, says its new place,
/// and that job runs first; `skein-job bump` alone lists the waiting jobs in order.**
///
/// One core, held by a `sleep`. `j-b` files, then `j-c`; each command appends its name to one
/// file. The list says `j-b` 1st and `j-c` 2nd. `skein-job bump j-c` says `j-c is now 1st in the
/// fleet's heavy-work queue, ahead of this box's other waiting jobs` and exits 0; a bump of an id
/// the box has not filed exits 1 and says so. The owner stops the holder, and the file reads `c`
/// then `b`.
///
/// What would make it fail: skein not reading the ask (`take_bumps` not called from `tick`, the
/// sabotage that was run: the bump waits out its 30 s and exits 75, so the bound and the line
/// both fail); the wrapper saying the place from the view it read before skein moved the job
/// (it says 2nd); the list in file order rather than by place (after the bump it would still
/// start with `j-b`, which the second list asserts).
#[cfg(target_os = "linux")]
#[test]
fn a_bumped_job_says_its_new_place_and_runs_before_the_boxs_earlier_one() {
    let fleet = Fleet::new(
        "skein-job-bump",
        PathBuf::from("/nonexistent-cgroup-root"),
        1,
    );
    let holder = fleet
        .wrapper()
        .args(["run", "--id", "j-hold", "--cores", "1", "--", "sleep", "60"])
        .process_group(0)
        .spawn()
        .unwrap();
    job_in(&fleet, "granted");
    let order = fleet.dir.path().join("order");
    let waiter = |id: &str, word: &str| {
        let script = format!("echo {word} >> {}", order.display());
        fleet
            .wrapper()
            // A lock of its own, or it waits behind the holder before it reaches the queue.
            .env(
                "SKEIN_JOB_LOCK",
                fleet.dir.path().join(format!("{id}.lock")),
            )
            .args(["run", "--id", id, "--cores", "1", "--", "sh", "-c", &script])
            .process_group(0)
            .spawn()
            .unwrap()
    };
    let waiting = |id: &str| {
        eventually(
            Duration::from_secs(20),
            &format!("{id} never waited"),
            || {
                fleet
                    .queue()
                    .jobs
                    .into_iter()
                    .find(|j| j.id == id && j.state == "waiting")
            },
        )
    };
    let b = waiter("j-b", "b");
    waiting("j-b");
    let c = waiter("j-c", "c");
    waiting("j-c");
    let list = || {
        // The view is written in the tick after the queue; wait for it to show both.
        eventually(
            Duration::from_secs(10),
            "the list never showed both",
            || {
                let out = fleet.wrapper().arg("bump").output().unwrap();
                let said = String::from_utf8_lossy(&out.stdout).into_owned();
                (said.lines().count() == 2).then_some(said)
            },
        )
    };
    let before = list();
    let lines: Vec<&str> = before.lines().collect();
    assert!(lines[0].starts_with("j-b  1st  sh -c"), "{before}");
    assert!(lines[1].starts_with("j-c  2nd  sh -c"), "{before}");

    let started = Instant::now();
    let out = fleet.wrapper().args(["bump", "j-c"]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    assert!(
        err.contains(
            "j-c is now 1st in the fleet's heavy-work queue, ahead of this box's other waiting jobs"
        ),
        "{err}"
    );
    assert!(started.elapsed() < Duration::from_secs(10), "{err}");
    let after = list();
    assert!(after.starts_with("j-c  1st"), "{after}");

    let out = fleet.wrapper().args(["bump", "j-zzz"]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("this box has no job j-zzz"), "{err}");

    skein::jobs::ask_owner_stop(&fleet.places, &fleet.name, "j-hold").unwrap();
    let (code, err) = ended(holder, Duration::from_secs(20));
    assert_eq!(code, Some(137), "{err}");
    let (code, err) = ended(c, Duration::from_secs(20));
    assert_eq!(code, Some(0), "{err}");
    let (code, err) = ended(b, Duration::from_secs(20));
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(fs::read_to_string(&order).unwrap(), "c\nb\n");
}

/// **`skein-job run --first` files its job ahead of this box's jobs already waiting, and it runs
/// before them** (SKEIN-1891): the bump `skein-job bump` asks, left by the wrapper itself.
///
/// One core, held by a `sleep`. `j-b` files and waits; `j-c` files with `--first`. The queue must
/// record `j-c` as bumped, and once the owner stops the holder the order file reads `c` then `b`.
/// What would make it fail: `--first` not leaving the ask (the sabotage that was run: `j-c` is
/// never bumped and the wait for it fails), or the flag refused as an unknown option (the wrapper
/// prints its usage and exits 2 without filing anything).
#[cfg(target_os = "linux")]
#[test]
fn a_job_run_first_goes_ahead_of_the_boxs_waiting_ones() {
    let fleet = Fleet::new(
        "skein-job-first",
        PathBuf::from("/nonexistent-cgroup-root"),
        1,
    );
    let holder = fleet
        .wrapper()
        .args(["run", "--id", "j-hold", "--cores", "1", "--", "sleep", "60"])
        .process_group(0)
        .spawn()
        .unwrap();
    job_in(&fleet, "granted");
    let order = fleet.dir.path().join("order");
    let waiter = |id: &str, word: &str, first: bool| {
        let script = format!("echo {word} >> {}", order.display());
        let mut c = fleet.wrapper();
        // A lock of its own, or it waits behind the holder before it reaches the queue.
        c.env(
            "SKEIN_JOB_LOCK",
            fleet.dir.path().join(format!("{id}.lock")),
        )
        .args(["run", "--id", id, "--cores", "1"]);
        if first {
            c.arg("--first");
        }
        c.args(["--", "sh", "-c", &script])
            .process_group(0)
            .spawn()
            .unwrap()
    };
    let b = waiter("j-b", "b", false);
    eventually(Duration::from_secs(20), "j-b never waited", || {
        fleet
            .queue()
            .jobs
            .into_iter()
            .find(|j| j.id == "j-b" && j.state == "waiting")
    });
    let c = waiter("j-c", "c", true);
    eventually(Duration::from_secs(20), "j-c was never bumped", || {
        fleet
            .queue()
            .jobs
            .into_iter()
            .find(|j| j.id == "j-c" && j.state == "waiting" && !j.bumped.is_empty())
    });

    skein::jobs::ask_owner_stop(&fleet.places, &fleet.name, "j-hold").unwrap();
    let (code, err) = ended(holder, Duration::from_secs(20));
    assert_eq!(code, Some(137), "{err}");
    let (code, err) = ended(c, Duration::from_secs(20));
    assert_eq!(code, Some(0), "{err}");
    let (code, err) = ended(b, Duration::from_secs(20));
    assert_eq!(code, Some(0), "{err}");
    assert_eq!(fs::read_to_string(&order).unwrap(), "c\nb\n");
}

/// **A job waiting while skein cannot read the queue is told so, and runs under its box's own lock
/// rather than wait for ever; the running job carries on, and the file is left as it is.**
///
/// One core, held by a job that ends when the test lets it; a second waits; then the queue file is
/// damaged.
///
/// What would make it fail: the tick reading the damaged file as empty (the second is granted the
/// core the first still holds, says nothing of why, and the file is written over), or the wrapper
/// not reading `unread` in its view (it says skein has not answered).
#[cfg(target_os = "linux")]
#[test]
fn a_waiting_job_is_told_the_queue_cannot_be_read_and_does_not_wait_for_ever() {
    let fleet = Fleet::new(
        "skein-job-unread",
        PathBuf::from("/nonexistent-cgroup-root"),
        1,
    );
    let go = fleet.dir.path().join("go");
    let holder = fleet
        .wrapper()
        .args(["run", "--cores", "1", "--", "sh", "-c"])
        .arg(format!(
            "until [ -e '{}' ]; do sleep 0.1; done; echo first-ran",
            go.display()
        ))
        .process_group(0)
        .spawn()
        .unwrap();
    job_in(&fleet, "granted");
    let waiter = fleet
        .wrapper()
        .env("SKEIN_JOB_LOCK", fleet.dir.path().join("second.lock"))
        .env("SKEIN_JOB_UNANSWERED_SECONDS", "3")
        .args(["run", "--cores", "1", "--", "echo", "second-ran"])
        .process_group(0)
        .spawn()
        .unwrap();
    job_in(&fleet, "waiting");

    // A tick that read the queue before this may still write it, so again until it stays.
    let damaged = b"{\"schema\":1,\"jobs\":[{\"id\":";
    let good = eventually(Duration::from_secs(10), "the damage to stay", || {
        let good = fs::read(&fleet.places.queue).unwrap();
        fs::write(&fleet.places.queue, damaged).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        (fs::read(&fleet.places.queue).unwrap() == damaged && good != damaged).then_some(good)
    });

    let (out, err) = finish_within(waiter, Duration::from_secs(20)).unwrap();
    assert_eq!(out, "second-ran\n", "{err}");
    assert_eq!(
        err.matches(skein::jobs::UNREAD_IN_A_BOX).count(),
        1,
        "{err}"
    );
    assert!(
        err.contains("skein still cannot read the fleet's queue; running under this box's lock"),
        "{err}"
    );
    // That it runs beside whatever the queue holds is said, not left to be worked out.
    assert!(
        err.contains("outside the queue: other boxes' jobs may be running at the same time"),
        "{err}"
    );
    assert_eq!(fs::read(&fleet.places.queue).unwrap(), damaged);

    fs::write(&fleet.places.queue, good).unwrap();
    fs::write(&go, "").unwrap();
    let (out, err) = finish_within(holder, Duration::from_secs(20)).unwrap();
    assert_eq!(out, "first-ran\n", "{err}");
}

//! The Docker daemon coming back is a blip, not a fleet restart.
//!
//! `dockerd` runs in the fleet sandbox with pid 1 for a parent and nothing supervising it, so a
//! container that gets it killed costs a rebuild of the whole fleet to recover one process. The
//! watchdog is `src/dockerd.rs`, and this drives it.
//!
//! **It used to be Python, and this used to run the shipped file.** The watchdog lived in
//! `src/fleet-agent.py` on the correct grounds that the agent was already the long-lived in-sandbox
//! process; the agent is deleted (docs/decisions/five-nouns-replace-the-primitives.md §13a, SKEIN-521) and `skein-server` is that process
//! now, so the watchdog moved rather than going with it. Every scenario below is the one that was
//! there — a daemon that dies, another supervisor winning the race, a daemon never seen, one that
//! will not start, the shield, and the snapshot's shape — because what moved is where the code
//! lives, not what it decides.
//!
//! **Every collaborator is injected** ([`skein::dockerd::World`]), so none of this needs a daemon,
//! a `/proc` that says what the test wants, or a sleep that really sleeps. What is left is the
//! decision, which is the part worth asserting.

mod common;

use skein::dockerd::{Verdict, Watch, Watchdog, World, BACKOFF_MAX, GRACE, OOM_SCORE, PROCESSES};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the watchdog saw and did, recorded so a test can read it back.
#[derive(Default)]
struct Seen {
    spawned: Vec<Vec<String>>,
    slept: Vec<Duration>,
    said: Vec<String>,
    shielded: Vec<u32>,
}

/// A watchdog over a scripted world.
///
/// `pids` is **one answer per `find()` call**, not a state: `look()` asks twice in a pass where the
/// daemon is missing — once at the top, once after the grace — and the second ask is what lets
/// another supervisor win. So `[9, None, 4242]` reads as "alive, then gone, then back by itself".
fn watching(pids: Vec<Option<u32>>, argv: Option<Vec<String>>) -> (Watch, Arc<Mutex<Seen>>) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let answers = Arc::new(Mutex::new(pids.into_iter()));
    let (find, spawn, sleep, log) = (answers.clone(), seen.clone(), seen.clone(), seen.clone());
    let world = World {
        find: Box::new(move || find.lock().unwrap().next().flatten()),
        argv_of: Box::new(move |_| argv.clone()),
        spawn: Box::new(move |argv| {
            spawn.lock().unwrap().spawned.push(argv.to_vec());
            Ok(())
        }),
        now: Box::new(|| "2026-01-01T00:00:00Z".to_string()),
        sleep: Arc::new(move |d| sleep.lock().unwrap().slept.push(d)),
        log: Box::new(move |line| log.lock().unwrap().said.push(line.to_string())),
        kin: Box::new(|_| Vec::new()),
        shield: Box::new(|_| true),
    };
    (Watch::over(world), seen)
}

#[test]
fn a_daemon_that_dies_is_restarted_with_the_command_line_it_had() {
    // Alive on the first look — which is when the argv is learned — then gone, and gone again after
    // the grace. The restart uses what was remembered, not a guess.
    let argv = vec![
        "/usr/bin/dockerd".to_string(),
        "--host=unix:///run/docker.sock".to_string(),
    ];
    let (mut watch, seen) = watching(vec![Some(9), None, None], Some(argv.clone()));
    assert_eq!(watch.look(), Verdict::Alive);
    assert_eq!(watch.look(), Verdict::Restarted);
    assert_eq!(watch.restarts, 1);
    assert_eq!(
        seen.lock().unwrap().spawned,
        vec![argv],
        "the daemon was not brought back with its own command line"
    );
}

#[test]
fn another_supervisor_that_wins_the_race_is_left_alone() {
    // The grace is the whole point: `PPID 1` does not say whether init spawned dockerd or merely
    // reaped it, so something unseen may be supervising it. Two dockerds is a worse failure than
    // none, so a daemon that comes back during the grace is not restarted again.
    let (mut watch, seen) = watching(
        vec![Some(9), None, Some(4242)],
        Some(vec!["/usr/bin/dockerd".to_string()]),
    );
    watch.look();
    assert_eq!(
        watch.look(),
        Verdict::Recovered,
        "the watchdog started a second daemon beside one that was already coming back"
    );
    let seen = seen.lock().unwrap();
    assert!(seen.spawned.is_empty());
    assert_eq!(watch.restarts, 0);
    // **And the race was actually given time to be won.** Asserted because the rest of this test
    // passes without it: the second `find` is consulted whether or not anything waited, so a
    // watchdog that had dropped the grace entirely still read as "recovered" here. Proved by
    // deleting the sleep — only the backoff test failed, which is one test too few for a property
    // whose whole content is that something else got a chance.
    assert_eq!(
        seen.slept,
        vec![GRACE],
        "nothing waited, so another supervisor had no window to win in"
    );
}

#[test]
fn a_watchdog_that_never_saw_the_daemon_says_so_instead_of_guessing() {
    // There is no safe default command line for dockerd, and inventing one is how a fleet ends up
    // with a daemon configured differently from the one it had — cgroup-parent included, which is
    // the setting the whole memory plan rests on.
    let (mut watch, seen) = watching(vec![None, None, None], None);
    assert_eq!(watch.look(), Verdict::Unknown);
    assert_eq!(watch.look(), Verdict::Unknown);
    let seen = seen.lock().unwrap();
    assert!(seen.spawned.is_empty(), "it guessed a command line");
    // Said exactly once — a line every five seconds would be noise about a condition that cannot
    // change on its own.
    assert_eq!(seen.said.len(), 1, "it repeated itself: {:?}", seen.said);
}

#[test]
fn a_daemon_that_will_not_start_is_not_respawned_in_a_loop() {
    // The failure mode of a watchdog: a dockerd that dies immediately, respawned every grace period
    // for ever, on a sandbox that is already unwell. The wait grows instead.
    let mut pids = vec![Some(9)];
    pids.extend(std::iter::repeat_n(None, 12));
    let (mut watch, seen) = watching(pids, Some(vec!["/usr/bin/dockerd".to_string()]));
    for _ in 0..6 {
        watch.look();
    }
    let seen = seen.lock().unwrap();
    assert_eq!(seen.spawned.len(), 5);
    assert_eq!(seen.slept[0], GRACE, "the first wait is the grace");
    assert!(
        seen.slept[seen.slept.len() - 1] > seen.slept[0],
        "the wait between attempts did not grow: {:?}",
        seen.slept
    );
    assert!(
        seen.slept[seen.slept.len() - 1] <= BACKOFF_MAX,
        "the wait grew without a ceiling: {:?}",
        seen.slept
    );
}

#[test]
fn the_daemon_is_shielded_from_the_global_killer_on_every_pass() {
    // Per process, so it has to be re-applied: a restarted dockerd is a new pid, and a shield that
    // does not survive the restart it exists for is not one. `-500` rather than `-1000`, because an
    // OOM-immune daemon on a sandbox with nothing left to kill is a wedged machine.
    let seen = Arc::new(Mutex::new(Seen::default()));
    let recording = seen.clone();
    let answers = Arc::new(Mutex::new(vec![Some(9), Some(9)].into_iter()));
    let world = World {
        find: Box::new(move || answers.lock().unwrap().next().flatten()),
        argv_of: Box::new(|_| Some(vec!["/usr/bin/dockerd".to_string()])),
        spawn: Box::new(|_| Ok(())),
        now: Box::new(String::new),
        sleep: Arc::new(|_| {}),
        log: Box::new(|_| {}),
        kin: Box::new(|names| match names.contains(&"dockerd") {
            true => vec![11, 12],
            false => Vec::new(),
        }),
        shield: Box::new(move |pid| {
            recording.lock().unwrap().shielded.push(pid);
            true
        }),
    };
    let mut watch = Watch::over(world);
    watch.look();
    watch.look();
    assert_eq!(
        seen.lock().unwrap().shielded,
        vec![11, 12, 11, 12],
        "the shield is not re-applied on every pass"
    );
    assert_eq!(watch.shielded, 2);
    assert_eq!(OOM_SCORE, -500);
    let mut covers = PROCESSES.to_vec();
    covers.sort_unstable();
    assert_eq!(
        covers,
        vec!["containerd", "dockerd"],
        "the shield covers the wrong processes"
    );
}

/// Reading it back is the point: a refused write and a successful one look the same through a shell.
#[test]
fn a_shield_that_did_not_take_is_reported_as_not_taken() {
    let dir = std::env::temp_dir().join(format!("skein-shield-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("7")).unwrap();

    // A refusal has to be MADE here, not assumed of the machine.
    //
    // `shield` falls back to `sudo -n` when the direct write is refused, which is its documented job
    // — lowering oom_score_adj needs privilege. So on any host with passwordless sudo, and that is
    // every GitHub runner, root ignores the 0444 below and the write TAKES. This test then failed on
    // CI while passing in a box, where sudo is a stub that cannot escalate: green for an
    // environmental reason rather than a correct one, and red where the environment differed.
    //
    // Closing both paths explicitly makes the assertion mean the same thing everywhere, and covers
    // the branch nothing else reaches: sudo present, and refusing.
    let stub = dir.join("bin");
    std::fs::create_dir_all(&stub).unwrap();
    crate::common::write_executable(stub.join("sudo"), "#!/bin/sh\nexit 1\n");
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{path}", stub.display()));

    // Present and readable, but its value never changes — which is what a refused write looks like.
    let score = dir.join("7/oom_score_adj");
    std::fs::write(&score, "0").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&score, std::fs::Permissions::from_mode(0o444)).unwrap();
    }
    let took = skein::dockerd::shield(7, -500, &dir.to_string_lossy());
    // And a process that is gone between the listing and the write.
    let missing = skein::dockerd::shield(99999, -500, &dir.to_string_lossy());

    std::env::set_var("PATH", path);
    let _ = std::fs::remove_dir_all(&dir);

    assert!(!took, "a shield that did not take was reported as taken");
    assert!(!missing, "a pid that is gone reported a shield");
}

#[test]
fn what_the_reading_carries_is_a_fact_rather_than_a_diagnosis() {
    let (mut watch, _) = watching(
        vec![Some(9), Some(9)],
        Some(vec!["/usr/bin/dockerd".to_string()]),
    );
    watch.look();
    let snap = watch.snapshot();
    let mut keys: Vec<&str> = snap
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.as_str())
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "argv_known",
            // Why the last restart did not happen, while that is still so: a fact, the spawn's own
            // error, which the health report's `repairs` check says in a sentence (SKEIN-1591).
            "failed",
            "last_restart",
            "note",
            "pid",
            "restarts",
            "shielded",
            // The daemon is gone and the wait before starting it is running.
            "waiting"
        ],
        "the reading the board shows changed shape"
    );
    assert_eq!(snap["argv_known"], true);
    assert_eq!(snap["restarts"], 0);
    assert_eq!(
        snap["failed"], "",
        "a daemon that is running has no failed restart"
    );
}

/// **A daemon that is down when the server starts is started where a unit runs it**, with no command
/// line ever seen: it is started by name. And a start that comes to nothing is said, since
/// `systemctl` answers before the daemon has come up.
///
/// What would make it fail: a daemon never seen left alone whatever runs it, or an accepted start
/// taken for a daemon that runs.
#[test]
fn a_daemon_never_seen_is_started_where_a_unit_runs_it_and_one_that_stays_down_is_said() {
    let (mut watch, seen) = watching(vec![None, None, None, None, Some(7)], None);
    watch.by_unit = true;
    assert_eq!(watch.look(), Verdict::Restarted);
    assert_eq!(seen.lock().unwrap().spawned, vec![Vec::<String>::new()]);
    assert_eq!(watch.failed, "", "the start has had no time to come up");
    watch.look();
    assert!(
        watch.failed.contains("is not running"),
        "a daemon that never came up was not said: {:?}",
        watch.failed
    );
    assert_eq!(watch.look(), Verdict::Alive);
    assert_eq!(
        watch.failed, "",
        "it is running, and is still said to have failed"
    );
}

/// **Whoever reads the watchdog's state does not wait for its sleep, and a second pass does.** The
/// health report, the Inbox and the board all read it, and the sleep is up to five minutes.
///
/// What would make it fail: the state held across the sleep, when the snapshot is not answered
/// until the sleep is let go; or a pass that does not wait for the one running, when a second sleep
/// begins beside the first.
#[test]
fn the_state_is_read_while_a_pass_sleeps_and_a_second_pass_waits_for_it() {
    use std::sync::mpsc::channel;
    let running = Arc::new(Mutex::new(Some(9)));
    let (find, spawn) = (running.clone(), running.clone());
    let (asleep, sleeping) = channel::<()>();
    let (wake, woken) = channel::<()>();
    let woken = Mutex::new(woken);
    let dog = Arc::new(Watchdog::over(Watch::over(World {
        find: Box::new(move || *find.lock().unwrap()),
        argv_of: Box::new(|_| Some(vec!["/usr/bin/dockerd".to_string()])),
        spawn: Box::new(move |_| {
            *spawn.lock().unwrap() = Some(4242);
            Ok(())
        }),
        now: Box::new(String::new),
        sleep: Arc::new(move |_| {
            asleep.send(()).unwrap();
            let _ = woken.lock().unwrap().recv();
        }),
        log: Box::new(|_| {}),
        kin: Box::new(|_| Vec::new()),
        shield: Box::new(|_| true),
    })));
    assert_eq!(dog.look(false), Ok(Verdict::Alive));
    *running.lock().unwrap() = None;

    let pass = |dog: &Arc<Watchdog>| {
        let dog = dog.clone();
        std::thread::spawn(move || dog.look(false))
    };
    let first = pass(&dog);
    sleeping.recv().unwrap();

    let (answer, answered) = channel();
    let reader = dog.clone();
    std::thread::spawn(move || answer.send(reader.snapshot()));
    let read = answered.recv_timeout(Duration::from_secs(10));

    let second = pass(&dog);
    let beside = sleeping.recv_timeout(Duration::from_millis(500));

    // Dropped, so that no sleep waits for anything any more, whatever the above found.
    drop(wake);
    let ended = (first.join().unwrap(), second.join().unwrap());
    let snap = read.expect("the reader waited for the watchdog's sleep");
    assert_eq!(snap["pid"], serde_json::Value::Null, "{snap}");
    assert_eq!(snap["waiting"], true, "{snap}");
    assert!(beside.is_err(), "two passes ran at once");
    assert_eq!(ended, (Ok(Verdict::Restarted), Ok(Verdict::Alive)));
    assert_eq!(dog.snapshot()["waiting"], false);
}

/// A `/proc` of made-up processes: each one's entry, name, uid, `NSpid` and cgroup.
fn made_up_proc(tag: &str, processes: &[(&str, &str, u32, &str, &str)]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("skein-proc-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (entry, comm, uid, nspid, cgroup) in processes {
        let at = dir.join(entry);
        std::fs::create_dir_all(&at).unwrap();
        std::fs::write(at.join("comm"), format!("{comm}\n")).unwrap();
        std::fs::write(
            at.join("status"),
            format!("Name:\t{comm}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nNSpid:\t{nspid}\n"),
        )
        .unwrap();
        std::fs::write(at.join("cgroup"), format!("0::{cgroup}\n")).unwrap();
        std::fs::write(at.join("cmdline"), format!("/{entry}/{comm}\0--flag\0")).unwrap();
        std::fs::write(at.join("oom_score_adj"), "0").unwrap();
    }
    dir
}

/// What a box's processes run as here: skein's user, who is not root.
const BOX_UID: u32 = 1000;

/// This process's uid, whose user manager's unit is the one looked for.
fn my_uid() -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").unwrap().uid()
}

/// `/proc` is read for what it is, and a pid that is not a number is not a pid.
///
/// Its own test because the Python this replaced got it for free from `str.isdigit()`, and the port
/// has to do it deliberately: `/proc` holds `self`, `net`, `meminfo` and a hundred other names
/// beside the numeric ones, and a parse that accepted them would ask `comm` of a directory that has
/// none — cheap, but it is the kind of thing that turns into a wrong pid rather than no pid.
#[test]
fn only_the_numbered_entries_of_proc_are_pids() {
    let dir = made_up_proc(
        "numbered",
        &["12", "34", "self", "meminfo"].map(|n| (n, "dockerd", 0, n, "/docker")),
    );
    let found = skein::dockerd::pids_named(&["dockerd"], &dir.to_string_lossy());
    let pid = skein::dockerd::daemon_pid(&dir.to_string_lossy());
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(found, vec![12, 34], "a non-numeric entry was read as a pid");
    assert_eq!(
        pid,
        Some(12),
        "the daemon's pid is the lowest numbered match, deterministically"
    );
}

/// **A process of a box's, or of a container's, is not the daemon, whatever it is called**: boxes
/// share the process list and run as skein's user.
///
/// What would make it fail: the daemon picked by name, which answers 50; `Uid` not asked, or
/// `NSpid`, or a cgroup that only resembles the unit's taken for it.
#[test]
fn the_daemon_is_known_by_who_started_it_and_not_by_its_name() {
    let me = my_uid();
    let manager = format!("/user.slice/user-{me}.slice/user@{me}.service");
    let a_box = format!("{manager}/skein.slice/skein-boxes.service/boxes/web-main");
    let nested = format!("{a_box}{manager}/app.slice/docker.service");
    let beside = format!("{manager}/app.slice/docker.service-of-mine");
    let boxes = [
        ("50", "dockerd", BOX_UID, "50", a_box.as_str()),
        ("51", "containerd", BOX_UID, "51", "/skein/web-main/box"),
        ("52", "dockerd", BOX_UID, "52", nested.as_str()),
        ("53", "dockerd", BOX_UID, "53", beside.as_str()),
        // Root's, inside a container: Docker run in Docker.
        ("60", "dockerd", 0, "60 1", "/skein/containers/abc"),
    ];
    let names = ["dockerd", "containerd"];

    let dir = made_up_proc("boxes", &boxes);
    let at = dir.to_string_lossy().into_owned();
    assert_eq!(skein::dockerd::pids_named(&names, &at), Vec::<u32>::new());
    assert_eq!(skein::dockerd::daemon_pid(&at), None);
    let _ = std::fs::remove_dir_all(&dir);

    // An sbx sandbox's, root's.
    let mut with_root = boxes.to_vec();
    with_root.push(("900", "dockerd", 0, "900", "/docker"));
    with_root.push(("901", "containerd", 0, "901", "/docker"));
    let dir = made_up_proc("root", &with_root);
    let at = dir.to_string_lossy().into_owned();
    assert_eq!(skein::dockerd::pids_named(&names, &at), vec![900, 901]);
    assert_eq!(skein::dockerd::daemon_pid(&at), Some(900));
    let _ = std::fs::remove_dir_all(&dir);

    // The VM's, rootless, in the user manager's unit.
    let unit = format!("{manager}/app.slice/docker.service");
    let below = format!("{unit}/daemon");
    let mut with_unit = boxes.to_vec();
    with_unit.push(("900", "dockerd", BOX_UID, "900", unit.as_str()));
    with_unit.push(("901", "containerd", BOX_UID, "901", below.as_str()));
    let dir = made_up_proc("unit", &with_unit);
    let at = dir.to_string_lossy().into_owned();
    assert_eq!(skein::dockerd::pids_named(&names, &at), vec![900, 901]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// **When the daemon goes, what is started is its own command line, though a box's process has its
/// name by then**, and only the daemon was shielded.
///
/// What would make it fail: `find` or `kin` answering a box's process.
#[test]
fn a_restart_never_runs_a_command_line_from_a_box() {
    let dir = made_up_proc(
        "restart",
        &[
            ("50", "dockerd", BOX_UID, "50", "/skein/web-main/box"),
            ("900", "dockerd", 0, "900", "/docker"),
        ],
    );
    let proc = dir.to_string_lossy().into_owned();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (spawned, shielded) = (seen.clone(), seen.clone());
    let (a, b, c) = (proc.clone(), proc.clone(), proc.clone());
    let mut watch = Watch::over(World {
        find: Box::new(move || skein::dockerd::daemon_pid(&a)),
        argv_of: Box::new(move |pid| skein::dockerd::daemon_argv(pid, &b)),
        spawn: Box::new(move |argv| {
            spawned.lock().unwrap().spawned.push(argv.to_vec());
            Ok(())
        }),
        now: Box::new(String::new),
        sleep: Arc::new(|_| {}),
        log: Box::new(|_| {}),
        kin: Box::new(move |names| skein::dockerd::pids_named(names, &c)),
        shield: Box::new(move |pid| {
            shielded.lock().unwrap().shielded.push(pid);
            true
        }),
    });
    assert_eq!(watch.look(), Verdict::Alive);
    std::fs::remove_dir_all(dir.join("900")).unwrap();
    assert_eq!(watch.look(), Verdict::Restarted);
    let _ = std::fs::remove_dir_all(&dir);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.spawned, vec![vec!["/900/dockerd", "--flag"]]);
    assert_eq!(seen.shielded, vec![900]);
}

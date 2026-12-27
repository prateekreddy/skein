//! The cockpit inside the fleet sandbox, on this machine: skein-server started
//! behind a socket that was opened first, reloaded across it, stopped without letting it go, and
//! installed by the real `bootstrap.sh`.
//!
//! Same shape as `tests/fleet_launch/` and for the same reason: skein runs inside the sandbox, a
//! sandbox is a Linux machine with `tmux` and `python3`, and so is this one. Nothing here runs `sbx`
//! — a fleet-scope command is the `nsenter` alone, and installing the cockpit is `bootstrap.sh`'s
//! job since `skein fleet-serve` was deleted (7b390149) — so everything is genuinely exercised: a
//! real doorway process holding a real listening socket, a real fork-and-exec handover checked from
//! the inheriting side, and `bootstrap.sh` fed on stdin the way `sbx exec -i` feeds it.
//!
//! What no test here can claim, said plainly: the sandbox lifecycle itself. `sbx create` with the
//! volume mounted, the published mapping reaching the sandbox's address, and a real skein-server
//! answering through it need a live fleet — the runnable checklist for that lives with SKEIN-109.
//!
//! Four more that need a live fleet, added with SKEIN-105 (the door at create, and the doorway
//! surviving its own restart). Each is a line to run on a real one, not a claim made here:
//!
//!   1. **Look at who holds the port.** Create the fleet through the warden, start a box, and
//!      inside the sandbox check `ss -ltnp | grep :7878` names `python3 …/server-doorway.py` — the
//!      doorway holds the cockpit's port, and no box does.
//!   2. **Upgrade with the door open.** With the cockpit serving and a browser tab on it, run
//!      `bootstrap.sh` again; note the doorway's pid before and after
//!      (`pgrep -f server-doorway.py`) and `readlink /proc/<pid>/fd/3` — both unchanged, and the
//!      tab reconnects without the URL changing.
//!   3. **The port survives a killed doorway.** `kill -9` the doorway inside the sandbox and,
//!      from the host, connect to the published port in a loop: it should refuse for well under a
//!      second. `PR_SET_PDEATHSIG` is a Linux syscall the sandbox image has to honour, and the
//!      symptom if it does not is an orphaned `skein-server` still on :7878 that nothing replaces.
//!   4. **The squat refusal on a real image.** Bind :7878 inside the sandbox from a box, then
//!      restart `skein-server` with a warden answering: its log must carry the refusal naming
//!      docs/decisions/the-cockpit-port-is-never-free.md, and the warden must be asked nothing — `sbx ports <fleet>` unchanged, because skein
//!      never calls `--unpublish` (the argument is carried once, at `fleet::stop_serving`).

mod common;

use common::{env_lock, env_pins, free_port, have, refusing, skip, EnvPins, Scratch};
use skein::fleet::{
    door_holds_port, ensure_fleet, ensure_fleet_door, fleet_serve_mounts, reload_server,
    server_door_stamp_path, server_path, server_tmux_sock, server_tmux_sock_in, start_server,
    stop_server, stop_serving,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const FLEET: &str = "test-fleet";

/// **What skein ran at fleet scope, recorded — through the execution seam, not a fake on `$PATH`.**
///
/// The recorder used to be an `sbx` shell script: skein's every crossing went through `sbx exec`,
/// so a fake there saw the whole transcript. There is no hop to intercept (SKEIN-576), and a fake
/// `sbx` is simply never invoked — so the log stayed empty and the assertions over it became
/// assertions about nothing. `place::seam` is where a test says what a fleet-scope command runs, and
/// nothing outside this process can select it (SKEIN-592).
///
/// `run` decides whether the command is also PERFORMED. `false` is for the tests whose claim is an
/// order of operations rather than an effect: `ensure_fleet` runs apt through the substrate and
/// writes `/etc/docker` through `install_docker_config`, and performing those would do both to the
/// machine running the suite. Stdin is still drained in that mode rather than ignored — an install
/// writes megabytes down this pipe, and a reader that exits first turns the write into EPIPE, which
/// the caller reports as its own failure.
fn record_fleet_scope(log: PathBuf, run: bool) -> skein::place::seam::Installed {
    skein::place::seam::install(Box::new(move |argv: &[String]| {
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .expect("the transcript");
        writeln!(f, "{}", argv.join(" ")).expect("record the crossing");
        match run {
            true => skein::place::seam::as_asked(argv),
            false => skein::place::seam::nothing(
                argv,
                &[common::crossings::FLEET, common::crossings::INSTALL],
            ),
        }
    }))
}

/// Not under `/tmp` for the same reason as `fleet_launch`'s scratch, and per-pid so two cargo
/// invocations cannot collide. The prefix is unchanged on purpose: the leaked-process gate counts
/// `ps` lines matching `skein-move-it-`.
///
/// **A teardown that outlives a panic**, which is what `common::Scratch` is for — and this file is
/// where the need was found. Every test here ended by removing its root, and a failing assertion
/// unwinds straight past that. What is left behind is not an idle directory: the supervisor these
/// tests start is `while [ -f <root>/boxes/.skein/server-doorway.py ]; do … done`, so its exit
/// condition is a file inside the very directory the teardown was going to remove. It keeps
/// restarting itself, and the server with it, for as long as that file survives. Four such
/// processes were found by the leaked-process gate on 2026-08-31, after an intermittent failure
/// here — and that gate reports a NUMBER rather than pass or fail, so a leak nobody clears makes
/// every later run's count wrong: the leak does not merely persist, it hides the next one.
///
/// So the quiesce below runs on **every** path, panic included, while only the directory's removal
/// is skipped when the test failed. **The order is load-bearing**: the doorway script first,
/// because removing it is the loop's own exit condition; then the tmux server; then a beat for the
/// supervisor to notice. Killing tmux while the script is still on disk is how a supervisor started
/// by an `sbx exec` somewhere else comes back.
///
/// Both paths are derived from the root rather than from `$SKEIN_FLEET_ROOT`, because by the time
/// this runs the environment is whatever the test last set — and a teardown that reads a variable
/// the failure may have left wrong is a teardown that cleans up somebody else's fleet.
///
/// **Derived from `fleet::server_tmux_sock_in` and not spelled here** (SKEIN-529). This was
/// `skein.join("server.tmux")`, which is the shape that makes a socket move a silent leak rather
/// than a failure: a `kill-server` aimed at a path nothing listens on exits non-zero into a `let _`,
/// and every test in this file then leaves a tmux server, a supervisor shell and a python behind.
/// The parameter exists so there is one definition of the path and this is not a second one.
fn scratch() -> Scratch {
    Scratch::boxes("skein-move-it").quiesce_with(|root| {
        let fleet_root = root.join("boxes");
        let skein = fleet_root.join(".skein");
        let _ = fs::remove_file(skein.join("server-doorway.py"));
        let _ = Command::new("tmux")
            .args([
                "-S",
                &server_tmux_sock_in(fleet_root.to_string_lossy().as_ref()),
                "kill-server",
            ])
            .status();
        std::thread::sleep(Duration::from_millis(250));
    })
}

fn connects(port: u16) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok()
}

/// The server behind the door is handed the doorway's own socket, and the door stays open while
/// that server never accepts.
///
/// **This used to be two tests in one body** (SKEIN-576). The first half drove `install_server` —
/// a 1 MiB payload down a stdin pipe, landing 0755, then an install → start → publish ordering —
/// and every part of that belonged to a skein OUTSIDE the sandbox carrying a binary in. There is
/// no such skein now: `bootstrap.sh` builds the server where it runs, and the publish is a
/// person's. That half is gone with the thing it tested.
///
/// This half is the handover, and it survives untouched because it was never about the installer:
/// the observer adopts descriptor 3 exactly as `doorway.rs` would, records what it was handed, and
/// then sleeps without ever accepting — so the connect at the end succeeding is proof the DOORWAY
/// holds the socket and not the server. The binary arrives by being written to `server_path()`,
/// which is what an install does from inside and what the neighbouring reload tests already do.
#[test]
fn the_server_behind_the_door_inherits_the_doorways_socket() {
    let _env = env_lock();
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot hold the door");
    }
    let root = scratch();
    let (port, pins) = stage(&root);
    let _teardown = Staged(pins, skein::place::seam::real_crossings());
    let home = root.join("skein");

    ensure_fleet_door(FLEET).expect("the door opens before there is a server to put behind it");
    assert!(wait_for_door(port), "the door never opened");

    // ---- the handover, checked from the inheriting side ----
    stop_server(FLEET);
    let obs = format!("{}/obs.json", root.join("boxes").join(".skein").display());
    crate::common::write_executable(
        server_path(),
        "#!/usr/bin/env python3\n\
         import json, os, socket, sys, time\n\
         s = socket.socket(fileno=3)\n\
         out = os.path.join(os.path.dirname(sys.argv[0]), 'obs.json')\n\
         json.dump({\n\
             'listen_fds': os.environ.get('LISTEN_FDS'),\n\
             'listen_pid': os.environ.get('LISTEN_PID'),\n\
             'pid': os.getpid(),\n\
             'inherited_only': os.environ.get('SKEIN_LISTEN_INHERITED_ONLY'),\n\
             'skein_home': os.environ.get('SKEIN_HOME'),\n\
             'bound': s.getsockname()[1],\n\
         }, open(out, 'w'))\n\
         time.sleep(120)\n",
    );
    start_server(FLEET).expect("start behind the held door");
    let mut open = false;
    for _ in 0..100 {
        if connects(port) {
            open = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        open,
        "the cockpit's door is not open: the server was started without the doorway opening the \
         socket first, which is the docs/decisions/the-cockpit-port-is-never-free.md race run by the process meant to close it"
    );
    let mut report = String::new();
    for _ in 0..100 {
        report = fs::read_to_string(&obs).unwrap_or_default();
        if !report.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!report.is_empty(), "the server behind the door never ran");
    let v: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(v["listen_fds"], "1", "the convention names one descriptor");
    assert_eq!(
        v["listen_pid"].as_str().unwrap().parse::<i64>().unwrap(),
        v["pid"].as_i64().unwrap(),
        "LISTEN_PID must be the server's own pid — exec keeps it — or doorway.rs refuses the \
         descriptor as somebody else's"
    );
    assert_eq!(
        v["inherited_only"], "1",
        "a fleet server that lost its descriptor must refuse to bind, not run the race itself"
    );
    assert_eq!(
        v["skein_home"].as_str().unwrap(),
        home.to_string_lossy(),
        "the server reads the volume at its mounted path"
    );
    assert_eq!(
        v["bound"].as_u64().unwrap(),
        port as u64,
        "descriptor 3 is the cockpit's socket, not some other fd"
    );

    // While the observer sleeps, the door still answers: the socket belongs to the doorway.
    assert!(
        connects(port),
        "the door must stay open while the server never accepts — the doorway holds the socket"
    );
}

/// Mounting the volume is the move's one create-time difference: the volume root, and then only
/// the mounts it does not already contain.
///
/// It was a stated grant until SKEIN-219 — the launcher skipped covering ancestors of its own
/// binds, so a volume-mounted fleet was readable from every box, and `--uncovered-volume` was the
/// only way to take that. The launcher covers ancestors first now, and
/// `tests/isolation_bwrap/cover.rs::a_box_on_a_mounted_volume_cannot_read_the_fleets_credentials` is
/// where that is proved against a real namespace; here the claim is only about the mount SET.
#[test]
fn the_volume_mount_is_the_volume_root_plus_the_strays_outside_it() {
    let _env = env_lock();
    let root = scratch();
    let home = root.join("skein");
    fs::create_dir_all(&home).unwrap();
    // After `root`, so the pin goes back before the directory it names is removed.
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", &home);
    pins.set("SKEIN_FLEET_ROOT", root.join("boxes"));

    let mounts = fleet_serve_mounts().unwrap();
    assert_eq!(
        mounts.first().map(String::as_str),
        Some(home.to_string_lossy().as_ref()),
        "the volume root is the mount"
    );
    assert!(
        mounts
            .iter()
            .skip(1)
            .all(|m| !m.starts_with(&*home.to_string_lossy())),
        "everything under the volume is already visible through it; mounting a path twice is not \
         obviously harmless: {mounts:?}"
    );
}

// --- SKEIN-105: the port is never free ------------------------------------------------------
//
// Two things the doorway did not do when it landed, and each is a way the port stands empty with
// boxes already running. It opened at `skein fleet-serve` — so a box created before that could
// take the port, become the cockpit, and be handed the fleet token on the browser's first request
// (architecture §3). And it did not survive its own restart: an upgrade was a stop and a start,
// which closes the socket and re-binds it, running the race from the process that exists to close
// it.

/// The doorway's pid, read the way skein reads it: off the stamp it writes once it holds the port.
fn door_pid() -> Option<u32> {
    let stamp = fs::read_to_string(server_door_stamp_path()).ok()?;
    stamp.split_whitespace().next()?.parse().ok()
}

/// Which socket descriptor 3 of `pid` is. Identical before and after an upgrade means the listener
/// was carried across rather than closed and re-opened — the one observation that distinguishes a
/// handover from a fast re-bind, and it is available because the "sandbox" here is this machine.
fn door_socket(pid: u32) -> String {
    fs::read_link(format!("/proc/{pid}/fd/3"))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Put a server at the installed path, the way an install leaves one.
fn write_server(body: &str) {
    let path = PathBuf::from(server_path());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    crate::common::write_executable(&path, body);
}

/// Did a server tagged `tag` run behind the door? The doorway polls for a missing binary, so this
/// waits rather than asking once.
fn ran_says(tag: &str, out: &Path) -> bool {
    for _ in 0..100 {
        if fs::read_to_string(out).unwrap_or_default().contains(tag) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn wait_for_door(port: u16) -> bool {
    for _ in 0..100 {
        if connects(port) && door_pid().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Takes a staged fleet down **on the way out of the test, however it leaves**.
///
/// `unstage` used to be the last line of each test, which is precisely where cleanup does not
/// happen: a failing test panics before it and leaves a doorway holding a socket against a fixture
/// nobody will ever delete. door.sh's `skein_door_pane` does not reach these and cannot — the doorway is
/// *healthy*, so its loop never comes back round to notice its fleet is gone. Two sabotage runs
/// while writing the test above left six such processes alive, which is how this was noticed.
///
/// Declared after the two locks in each test and so dropped before them: the fleet comes down and
/// the environment is unset while this test still holds the turn.
///
/// **The second field says this suite's crossings are real** (SKEIN-530). `Place::spawning` refuses
/// a fleet-scope command in a test process that has installed no stand-in, and this is one of the
/// two suites whose subject is the command itself: the door tests below assert that a doorway keeps
/// its socket across a re-exec, and no substitution can demonstrate that. What keeps it inside the
/// fixture is `stage`'s `$SKEIN_FLEET_ROOT`, at the scratch tree this drop removes.
///
/// It rides on the staging rather than on each test because `unstage` crosses too — `stop_server`
/// is a fleet-scope command — and a declaration held by the test body alone would already be gone
/// by the time this ran, on the unwind path where it matters most. The field is dropped after the
/// body, which is what makes that true. A test that wants a stand-in still installs one:
/// [`record_fleet_scope`] is consulted first, so it wins wherever it is asked for.
///
/// The pins are held, never read: they are here for their drop, which puts the environment back
/// after `unstage` has used it.
struct Staged(#[allow(dead_code)] EnvPins, skein::place::seam::Real);

impl Drop for Staged {
    fn drop(&mut self) {
        // The body runs before the field, so the environment is still staged while `unstage` uses
        // it — `stop_server` reads `$SKEIN_HOME` and `$SKEIN_FLEET_ROOT` to find what it is
        // stopping. The pins go back on the line after, before the scratch directory they name is
        // removed.
        unstage();
    }
}

/// Stage a fleet on this machine: an empty transcript for [`record_fleet_scope`], a scratch
/// volume, and a free cockpit port.
///
/// No `sbx` is put on `$PATH`. It used to be a recording fake here, and nothing in this file's
/// paths runs `sbx` any more: a fleet-scope command is the `nsenter` alone (9545e959), the
/// `sbx ls` listing is gone (SKEIN-1513), and the cockpit's port is a line a person runs
/// (7b390149) — so what it recorded was nothing.
fn stage(root: &Path) -> (u16, EnvPins) {
    fs::write(root.join("fleet-scope.log"), "").unwrap();
    let mut pins = env_pins();
    let home = root.join("skein");
    fs::create_dir_all(&home).unwrap();
    pins.set("SKEIN_HOME", &home);
    pins.set("SKEIN_FLEET_ROOT", root.join("boxes"));
    // **Which fleet this skein is standing in.** In-fleet, `Place` refuses to address any sandbox
    // but its own — `sbx` is host-only, so there is no second hop to reach another with — and it
    // decides that by comparing the address against `config.fleet_sandbox`. Without this the
    // fixture asks an in-fleet skein to reach a sandbox called `test-fleet` from inside a sandbox
    // it believes is called something else, and every door test fails on the refusal rather than
    // on what it is about. Written to the staged config rather than assumed, because that is where
    // production reads it from.
    fs::write(
        home.join("config.json"),
        format!("{{\n  \"fleet_sandbox\": \"{FLEET}\"\n}}\n"),
    )
    .unwrap();
    let port = free_port();
    pins.set("SKEIN_SERVER_PORT", port.to_string());
    (port, pins)
}

fn unstage() {
    stop_server(FLEET);
    let _ = Command::new("tmux")
        .args(["-S", &server_tmux_sock(), "kill-server"])
        .status();
    std::env::remove_var("SKEIN_SERVER_PORT");
}

/// An observer that adopts descriptor 3 the way `doorway.rs` does, records which socket it was
/// handed, and then holds it — so what ran behind the door is readable afterwards.
fn observer(tag: &str, out: &Path) -> String {
    format!(
        "#!/usr/bin/env python3\n\
         import os, socket, time\n\
         s = socket.socket(fileno=3)\n\
         open({out:?}, 'a').write('{tag} %d %d\\n' % (os.getpid(), s.getsockname()[1]))\n\
         time.sleep(300)\n",
        out = out.to_string_lossy(),
    )
}

/// The door is open with nothing behind it — which is what makes opening it at fleet **create**
/// possible at all, since the binary does not arrive until `bootstrap.sh` has built it.
#[test]
fn the_door_opens_before_there_is_a_server_to_put_behind_it() {
    let _env = env_lock();
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot hold the door");
    }
    let root = scratch();
    let (port, pins) = stage(&root);
    let _teardown = Staged(pins, skein::place::seam::real_crossings());

    // No `install_server`, and no binary anywhere: `server_path()` does not exist.
    ensure_fleet_door(FLEET).expect("the door opens with no server installed");
    assert!(
        wait_for_door(port),
        "the cockpit's port is free on a fleet that exists — the first box to bind :{port} \
         becomes the cockpit (architecture §3)"
    );
    assert!(
        !Path::new(&server_path()).exists(),
        "the point of this test is that nothing was installed behind the door"
    );
    let pid = door_pid().expect("the doorway stamps the port it holds");
    assert!(
        door_socket(pid).starts_with("socket:"),
        "the stamped process is not holding a socket at descriptor 3"
    );

    // And a second ensure is a no-op rather than a restart: the launch path must not close the
    // door it is there to keep open.
    ensure_fleet_door(FLEET).expect("a second ensure");
    assert_eq!(
        door_pid(),
        Some(pid),
        "an ensure on an open door replaced the doorway, which closes the port to re-open it"
    );
}

/// A doorway whose stamp went missing is repaired by the next box start, not only by a serve
/// (SKEIN-226).
///
/// The stamp is how `door_holds_port` tells "the doorway holds the port" from "something does",
/// and without it every publish refuses — correctly, since a squatter accepts a connect too. But
/// `start_server` cannot put it back: the tmux session is already there, so it returns having done
/// nothing. A re-exec re-stamps across the same descriptor, so the repair costs neither the socket
/// nor the port.
#[test]
fn a_door_that_lost_its_stamp_is_re_stamped_without_closing() {
    let _env = env_lock();
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot hold the door");
    }
    let root = scratch();
    let (port, pins) = stage(&root);
    let _teardown = Staged(pins, skein::place::seam::real_crossings());

    ensure_fleet_door(FLEET).expect("the door opens");
    assert!(wait_for_door(port), "the door never opened");
    let pid = door_pid().expect("the doorway stamps the port it holds");
    // The socket the door is holding, by identity. A re-exec keeps the PID — that is what `exec`
    // means — so the pid says nothing about whether the descriptor survived, and the inode says
    // everything: same socket, never closed.
    let socket = door_socket(pid);

    // The stamp, and only the stamp, goes. The doorway is still alive and still holding :port.
    fs::remove_file(server_door_stamp_path()).expect("the stamp was there to remove");
    assert!(
        connects(port),
        "removing the stamp closed the port, which is not what this test is about"
    );

    ensure_fleet_door(FLEET).expect("a box start repairs the door");
    assert!(
        wait_for_door(port),
        "the door was left unstamped, so every later publish refuses until somebody serves twice"
    );
    let after = door_pid().expect("the repair re-stamped");
    assert_eq!(
        after, pid,
        "the repair replaced the doorway instead of re-execing it, which closes the port to \
         re-open it — the squat window itself"
    );
    assert_eq!(
        door_socket(after),
        socket,
        "descriptor 3 is a different socket after the repair, so the door was closed and re-bound"
    );
    assert!(connects(port), "the port is not answering after the repair");
}

/// `ensure_fleet` opens the door **before** it installs the launcher — and the launcher is what
/// makes a box in this sandbox possible at all, so that ordering is the whole item: there is no
/// interval in which a box and a free cockpit port coexist.
///
/// Driven with a crossing that records and runs nothing, because what is under test is an order of
/// operations and not their effects — `ensure_fleet` otherwise runs apt and writes `/etc/docker`.
#[test]
fn the_door_is_open_before_the_launcher_that_makes_boxes_possible() {
    let _env = env_lock();
    let root = scratch();
    let (port, pins) = stage(&root);
    let _teardown = Staged(pins, skein::place::seam::real_crossings());
    // Recording only: every fleet-scope command is logged and nothing is run.
    let _recorder = record_fleet_scope(root.join("fleet-scope.log"), false);

    let _ = ensure_fleet(FLEET);

    let seq = fs::read_to_string(root.join("fleet-scope.log")).unwrap();
    let door = seq
        .lines()
        .position(|l| l.contains("server-doorway.py"))
        .unwrap_or_else(|| panic!("the door was never opened by ensure_fleet:\n{seq}"));
    let launcher = seq
        .lines()
        // The install, not a mention: the substrate script names `box-session.sh` in a comment,
        // and matching that would find the launcher before anything installed it.
        .position(|l| l.contains("cat >") && l.contains("box-session.sh"))
        .unwrap_or_else(|| panic!("the launcher was never installed:\n{seq}"));
    assert!(
        door < launcher,
        "the launcher was installed before the cockpit's port was held: a box started in that \
         window binds :{port} and becomes the cockpit (architecture §3)\n{seq}"
    );
    // Nothing reached for `sbx` at all — which subsumes the `create` this used to look for, and
    // catches the rest of the host tool with it. `sbx` is host-only and skein is not on the host.
    assert!(
        !seq.split_whitespace().any(|w| w == "sbx"),
        "skein reached for `sbx`, which is host-only and not here:\n{seq}"
    );
}

/// A reload upgrades the server **across the same listening socket**. The doorway keeps its pid
/// (an `exec` replaces the image, not the process) and descriptor 3 keeps its socket — which is
/// the difference between a handover and a fast re-bind, and only the first leaves no window.
///
/// The observers are `#!` scripts rather than the carried ELF, so they are written straight to the
/// installed path: what is under test is the *socket* across an upgrade, and running two
/// distinguishable servers is the only way to see that the second one got the first one's.
#[test]
fn a_reload_upgrades_the_server_without_ever_closing_the_door() {
    let _env = env_lock();
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot hold the door");
    }
    let root = scratch();
    let (port, pins) = stage(&root);
    let _teardown = Staged(pins, skein::place::seam::real_crossings());
    let ran = root.join("ran.txt");

    ensure_fleet_door(FLEET).expect("the door opens with no server behind it");
    assert!(wait_for_door(port), "the door never opened");
    let pid = door_pid().expect("the doorway stamps the port it holds");
    let socket = door_socket(pid);

    // The binary arrives after the door, which is the create-then-serve order in miniature.
    write_server(&observer("first", &ran));
    assert!(
        ran_says("first", &ran),
        "the first server never ran behind the door"
    );

    write_server(&observer("second", &ran));
    assert!(
        reload_server(FLEET),
        "there was no doorway to reload, so a re-serve would have to start one from nothing"
    );
    assert!(
        ran_says("second", &ran),
        "the reload did not replace the server behind the door"
    );

    // A *second* reload, because the first one re-execs and could rewrite the command line skein
    // finds this process by. src/door.sh takes a pid as the doorway only when one of its arguments
    // is the doorway's path, so a re-exec that dropped it would leave a doorway nothing can signal
    // — and the symptom would be a re-serve that silently starts a second one.
    write_server(&observer("third", &ran));
    assert!(
        reload_server(FLEET),
        "the reloaded doorway is no longer findable by the pattern skein signals it with"
    );
    assert!(
        ran_says("third", &ran),
        "the second reload did not replace the server behind the door"
    );

    assert_eq!(
        door_pid(),
        Some(pid),
        "the doorway was replaced rather than reloaded — a new process means a new bind, and the \
         gap between the old close and it is architecture §3's window"
    );
    assert_eq!(
        door_socket(pid),
        socket,
        "descriptor 3 is a different socket after the upgrade: the listener was closed and \
         re-opened, which is the race the doorway exists to close"
    );
    // Both were handed the same port, so the second is serving through the first's socket.
    let who = fs::read_to_string(&ran).unwrap();
    assert!(
        who.lines().all(|l| l.ends_with(&format!(" {port}"))),
        "a server behind the door was handed a socket that is not the cockpit's: {who:?}"
    );
}

/// An upgrade against a live fleet takes that path: it reloads the running doorway rather than
/// stopping and starting one, which is what makes an upgrade windowless.
///
/// **The driver changed and the property did not** (SKEIN-576). It used to be `ensure_fleet_server`
/// — a skein outside the sandbox carrying a new binary in — and it is now the binary arriving on
/// disk and `reload_server` being asked to swap it, which is what `bootstrap.sh` does from inside.
/// The transcript is the assertion rather than the outcome: `skein_door_reload` of the doorway that
/// is already there, and no `skein_door_start` or `new-session`, because a second doorway can only
/// mean the first gave up its socket. Read with src/door.sh's definitions taken out, since every
/// script carries them.
///
/// **What would make it fail:** `reload_server` starting a supervisor (its script calling
/// `skein_door_start`) — the second assertion; or not reloading — the first.
#[test]
fn an_upgrade_reloads_the_running_doorway_rather_than_restarting_it() {
    let _env = env_lock();
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot hold the door");
    }
    let root = scratch();
    let (port, pins) = stage(&root);
    let _teardown = Staged(pins, skein::place::seam::real_crossings());
    let ran = root.join("ran.txt");

    // The door first, as `ensure_fleet` opens it at create.
    ensure_fleet_door(FLEET).expect("the door opens");
    assert!(wait_for_door(port), "the door never opened");
    let pid = door_pid().expect("a doorway");
    let socket = door_socket(pid);

    // Logged AND run: this test's doorway is a real process and the reload has to reach it.
    let _recorder = record_fleet_scope(root.join("fleet-scope.log"), true);
    let before = fs::read_to_string(root.join("fleet-scope.log"))
        .unwrap()
        .len();
    write_server(&observer("upgraded", &ran));
    assert!(
        reload_server(FLEET),
        "there was no doorway to reload, so an upgrade would have to start one from nothing"
    );
    let log = fs::read_to_string(root.join("fleet-scope.log")).unwrap();
    // Every script that reaches the doorway carries src/door.sh's definitions in front of the one
    // call it makes, and those define the start and the reload alike — so the transcript is read
    // with them taken out, or it names `new-session` and `-USR1` whatever was called
    // (SKEIN-1202, which added `skein_door_start` to that file and turned this red).
    const DOOR_SH: &str = include_str!("../src/door.sh");
    let serve = &log[before..];
    assert!(
        serve.contains(DOOR_SH),
        "the reload no longer carries src/door.sh whole, so what is left below is not what it \
         called:\n{serve}"
    );
    let called = serve.replace(DOOR_SH, "");
    assert!(
        called.contains("skein_door_reload "),
        "the upgrade did not reload the running doorway:\n{called}"
    );
    assert!(
        !called.contains("new-session") && !called.contains("skein_door_start"),
        "the upgrade started a second doorway, which can only mean the first one gave up its \
         socket:\n{called}"
    );
    assert_eq!(
        door_pid(),
        Some(pid),
        "the doorway did not survive the upgrade"
    );
    assert_eq!(
        door_socket(pid),
        socket,
        "the cockpit's socket was closed and re-opened by the upgrade"
    );
}

/// A doorway that dies is replaced *at once*, because the gap is the port standing empty. The
/// supervisor used to sleep two seconds unconditionally before re-running it.
///
/// With a server behind the door, because that is what makes the death interesting: the server
/// inherited the listener, so a doorway killed on its own would leave an orphan still holding the
/// port — and then no replacement could ever bind it. The server's death is part of the doorway's.
#[test]
fn a_doorway_that_dies_takes_the_server_with_it_and_is_replaced_at_once() {
    let _env = env_lock();
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot hold the door");
    }
    let root = scratch();
    let (port, pins) = stage(&root);
    let _teardown = Staged(pins, skein::place::seam::real_crossings());
    let ran = root.join("ran.txt");

    ensure_fleet_door(FLEET).expect("the door opens");
    assert!(wait_for_door(port), "the door never opened");
    let first = door_pid().expect("a doorway");
    write_server(&observer("first", &ran));
    assert!(ran_says("first", &ran), "no server ran behind the door");
    let served: u32 = fs::read_to_string(&ran)
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();

    // Past the supervisor's crash-loop threshold, which is what tells "this one was working" from
    // "this one cannot start at all" — the second still backs off, deliberately.
    std::thread::sleep(Duration::from_secs(6));

    let killed = std::time::Instant::now();
    let _ = Command::new("kill")
        .args(["-9", &first.to_string()])
        .status();
    let mut back = None;
    let mut orphan = true;
    while killed.elapsed() < Duration::from_secs(10) {
        orphan = Path::new(&format!("/proc/{served}")).exists();
        match door_pid() {
            Some(pid) if pid != first && !orphan && connects(port) => {
                back = Some(killed.elapsed());
                break;
            }
            _ => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    assert!(
        !orphan,
        "the server outlived the doorway that forked it and still holds the inherited listener — \
         no replacement doorway can ever bind :{port} again"
    );
    let took =
        back.unwrap_or_else(|| panic!("the door never came back after the doorway was killed"));
    eprintln!("the door was re-opened after {took:?}");
    assert!(
        took < Duration::from_millis(1500),
        "{}",
        common::unless_starved_at(
            &common::loadavg_file(),
            format!(
                "the cockpit's port stood empty for {took:?} after the doorway died — every \
                 millisecond of that is a box's chance to bind it (architecture §3)"
            ),
            "how soon the door is opened again"
        )
    );
}

/// The other end of the supervisor: a doorway that dies is replaced, and a doorway that **cannot**
/// be replaced ends the loop instead of retrying it for ever.
///
/// Found rather than reasoned about. Every fixture here and in `tests/ui/onboarding.mjs` deletes
/// its fleet root on the way out and none of them stopped the supervisor first, so each run left a
/// bash restarting a python script that no longer existed, twice a second, until the box was
/// rebooted: 105 of them were alive when somebody finally looked at `ps`. A fleet a person destroys
/// leaks one the same way — the fixtures only made the rate visible.
///
/// The doorway is killed as well as deleted, and both halves are the point. Killing it is what
/// makes the loop take another turn at all (a live doorway holds its socket and never returns), and
/// deleting the fleet is what that turn finds. Under `while true` the session survives both.
#[test]
fn a_supervisor_whose_fleet_is_gone_stops_rather_than_restarting_for_ever() {
    let _env = env_lock();
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot hold the door");
    }
    let root = scratch();
    let (port, pins) = stage(&root);
    let _teardown = Staged(pins, skein::place::seam::real_crossings());

    ensure_fleet_door(FLEET).expect("the door opens");
    assert!(wait_for_door(port), "the door never opened");
    let doorway = door_pid().expect("a doorway");
    // Asserted before the deletion, because an absence that was never a presence proves nothing —
    // and that is precisely how the first draft of this test passed against the bug.
    let before = supervisor_procs(&root);
    assert!(
        !before.is_empty(),
        "nothing on this machine names {}, so there is no supervisor to outlive its fleet",
        root.join("boxes").display()
    );

    // The fleet goes, doorway script and all — `remove_dir_all` is what every fixture's last line
    // does, and what `skein` does to a sandbox it destroys.
    fs::remove_dir_all(root.join("boxes")).expect("the fleet is deleted");
    let _ = Command::new("kill")
        .args(["-9", &doorway.to_string()])
        .status();

    let died = std::time::Instant::now();
    while died.elapsed() < Duration::from_secs(15) && !supervisor_procs(&root).is_empty() {
        std::thread::sleep(Duration::from_millis(50));
    }
    let left = supervisor_procs(&root);
    assert!(
        left.is_empty(),
        "{} of the {} process(es) supervising this fleet are still alive {:?} after it was \
         deleted (pids {left:?}) — each is a bash restarting a doorway that no longer exists, \
         twice a second, and nothing will ever reap it",
        left.len(),
        before.len(),
        died.elapsed()
    );
}

/// Every live process whose command line names this fixture's fleet — the tmux server holding the
/// session and the bash spinning inside it.
///
/// **Not `tmux has-session`**, which is how the first draft of this test passed against the bug it
/// was written for. The session's socket lives at `<fleet>/.skein/private/server.tmux`, *inside* the
/// directory the test deletes, so `has-session` answered "No such file or directory" — a missing
/// socket, read as a dead session, with the supervisor still spinning behind it. The leak is a
/// process, so a process is what has to be counted.
///
/// The fleet root is `/var/tmp/skein-move-it-<pid>`, so the needle cannot match another test's.
fn supervisor_procs(root: &Path) -> Vec<u32> {
    let needle = root.join("boxes").to_string_lossy().into_owned();
    let mut found = vec![];
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(raw) = fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        if String::from_utf8_lossy(&raw).contains(&needle) {
            found.push(pid);
        }
    }
    found
}

/// **A test that fails still takes its supervisor down.**
///
/// The leak of 2026-08-31, in a test. Every test here used to remove its fixture on the last line,
/// which is exactly where cleanup does not happen: a failing assertion panics and unwinds straight
/// past it. What survives is not an idle directory — the supervisor is
/// `while [ -f <root>/boxes/.skein/server-doorway.py ]; do … done`, so its exit condition is a file
/// inside the directory the teardown was going to remove, and it restarts itself and its server for
/// as long as that file lives. Four such processes were found by the leaked-process gate, which is
/// the one gate that reports a NUMBER: a leak nobody clears makes every later run's count wrong, so
/// it does not merely persist, it hides the next one.
///
/// The panic is real rather than simulated, because the thing under test is what `Drop` does while
/// unwinding — and a fixture that merely returned early would exercise the ordinary path instead.
///
/// **What would make this fail:** making `scratch` return a bare `PathBuf` again. The supervisor
/// then outlives the panic and the first assertion below counts it. The second assertion is the
/// one that says why it outlives it: with the doorway script still on disk, the loop has something
/// to come back to.
#[test]
fn a_test_that_panics_still_takes_its_supervisor_down() {
    let _env = env_lock();
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot hold the door");
    }
    // The same path `scratch` builds, named here because the fixture that owns it is about to be
    // destroyed by the panic and this has to outlive it.
    let path = PathBuf::from("/var/tmp").join(format!("skein-move-it-{}", std::process::id()));

    // The panic below is deliberate, and the default hook would print a backtrace that reads like
    // a real failure in a passing run.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let root = scratch();
        // The pins, but deliberately no `Staged`: `unstage` stops the server and kills the tmux
        // server, and this test is about the supervisor being taken down by `Scratch`'s quiesce.
        // Binding a teardown here would make it pass for the wrong reason.
        let (port, _pins) = stage(&root);
        ensure_fleet_door(FLEET).expect("the door opens");
        assert!(wait_for_door(port), "the door never opened");
        // **Asserted BEFORE the panic**, because an absence that was never a presence proves
        // nothing — the lesson from `a_supervisor_whose_fleet_is_gone_…`, which once passed in
        // 0.26s with 105 processes still spinning behind it.
        assert!(
            !supervisor_procs(&root).is_empty(),
            "the fixture never started a supervisor, so what this test asserts afterwards is \
             about nothing"
        );
        panic!("what a failing assertion does");
    }));
    std::panic::set_hook(hook);
    assert!(
        out.is_err(),
        "the fixture did not panic, so nothing was proved"
    );

    // The supervisor is a `while` loop with a two-second beat; give it the moment `Drop` gave it.
    std::thread::sleep(Duration::from_millis(750));
    let left = supervisor_procs(&path);
    assert!(
        left.is_empty(),
        "a failing test left {} supervisor process(es) alive: {left:?} — they restart themselves \
         and make every later leaked-process count wrong",
        left.len()
    );
    assert!(
        !path
            .join("boxes")
            .join(".skein")
            .join("server-doorway.py")
            .exists(),
        "the loop's own exit condition is still on disk, so anything that re-runs the supervisor \
         brings it back"
    );
}

/// `skein cockpit-stop` (`fleet::stop_serving`): the server goes and **the door stays open**.
///
/// The door is the whole assertion. Ending the tmux session would be the obvious stop and it is the
/// wrong one: skein never withdraws the host mapping (`fleet::stop_serving` carries the argument),
/// so it outlives whatever holds the port —
/// let go of it and the next box to bind :port inherits the browser and the fleet token with it
/// (architecture §3). A stop that costs you that is not a stop anybody would run twice.
///
/// So this asserts three things in the order they can each be false: the server stopped and stayed
/// stopped, the doorway is the *same process* it was (not a replacement that re-bound, which would
/// have left the window open however briefly), and the port still answers. Then it serves again,
/// because a stop you cannot come back from is a different bug.
#[test]
fn stopping_the_server_leaves_the_door_open_behind_it() {
    let _env = env_lock();
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot hold the door");
    }
    let root = scratch();
    let (port, pins) = stage(&root);
    let _teardown = Staged(pins, skein::place::seam::real_crossings());
    let ran = root.join("ran.txt");

    ensure_fleet_door(FLEET).expect("the door opens");
    assert!(wait_for_door(port), "the door never opened");
    let before = door_pid().expect("a doorway");
    write_server(&observer("serving", &ran));
    assert!(ran_says("serving", &ran), "no server ran behind the door");
    let served: u32 = fs::read_to_string(&ran)
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();

    assert_eq!(stop_serving(FLEET).expect("the stop"), "running");

    // Past the doorway's two-second restart, because asking once would pass against a stop that
    // killed the server without removing the binary it would be restarted from.
    std::thread::sleep(Duration::from_secs(4));
    assert!(
        !Path::new(&format!("/proc/{served}")).exists(),
        "the server behind the door is still running after the stop"
    );
    assert!(
        !Path::new(&server_path()).exists(),
        "the binary is still installed, so the doorway will put it back in two seconds — a stop \
         that kills without removing is a restart with extra steps"
    );

    // And the part that makes this the right stop at all.
    assert_eq!(
        door_pid(),
        Some(before),
        "the doorway was replaced rather than kept — whatever re-bound the port, there was an \
         interval in which it was free, and skein never unpublishes the mapping that points at \
         it (`fleet::stop_serving`; architecture §3)"
    );
    assert!(
        connects(port),
        "nothing answers on :{port} after the stop — the door was closed, and the next thing to \
         bind it inherits the browser and the fleet token"
    );

    // A second stop is not an error: the state afterwards is the same, and a stop that refuses on
    // an already stopped cockpit is a stop people stop trusting.
    assert_eq!(stop_serving(FLEET).expect("a second stop"), "stopped");

    // Serving again comes back, through the same door.
    write_server(&observer("again", &ran));
    assert!(
        ran_says("again", &ran),
        "the cockpit never came back after a stop"
    );
    assert_eq!(door_pid(), Some(before), "coming back re-opened the door");
}

/// Something already holds the cockpit's port inside the sandbox, and skein does not mistake it
/// for its own doorway.
///
/// **What changed here and what did not** (SKEIN-576). The publishing went: skein makes no host
/// mapping at all now, so "nothing is published to a squatter" is true by construction and would
/// be a test that cannot fail. What is left is the half that was always load-bearing — *the guard
/// cannot be a TCP connect*, because a squatter accepts exactly as the doorway does, and it is the
/// doorway's own stamp that tells them apart (`door_holds_port`).
///
/// The stakes moved rather than shrank. Nothing in skein publishes the port any more: the create
/// line does (SKEIN-1515). `door_holds_port` is still what tells the doorway from a squatter
/// wherever skein needs to know whose port it is, and it is asked here directly: the advice that
/// used to wrap it had no caller once the fleet-create route went (SKEIN-1835).
///
/// **What makes this fail**: judging the door by a connect — `door_holds_port` answering
/// `connects(port)` — which the squatter satisfies exactly as the doorway would.
#[test]
fn a_squatter_on_the_cockpits_port_is_not_mistaken_for_the_door() {
    let _env = env_lock();
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot hold the door");
    }
    let root = scratch();
    let (port, pins) = stage(&root);
    let _teardown = Staged(pins, skein::place::seam::real_crossings());

    // The squat: a box got there first and is answering on the cockpit's number.
    let squatter = std::net::TcpListener::bind(("0.0.0.0", port)).expect("the squatter binds");
    assert!(
        connects(port),
        "the squatter accepts, exactly as the doorway would"
    );

    // Opening the door is attempted and does not succeed against a bound port — but it does not
    // *report* failure either, which is exactly why the guard cannot live there: `start_server`
    // finds its tmux session started and returns, and the doorway inside it dies unheard.
    let _ = ensure_fleet_door(FLEET);
    assert!(
        !door_holds_port(FLEET, port),
        "a squatter on :{port} was judged to be the doorway, and the warden would be asked to \
         publish to it (architecture §3)"
    );
    // The stamp is what decided it, and the stamp is absent: nothing may report this door as held.
    assert_eq!(
        door_pid(),
        None,
        "a squatter's port was recorded as a doorway skein had stamped"
    );
    // Nothing here can run a `--publish`: skein spawns no `sbx` (SKEIN-1811), and the warden's ask
    // at a server start checks this same guard before it sends anything.

    drop(squatter);
}

// ---- bootstrap.sh over a running cockpit (SKEIN-1020) -------------------------------------------
//
// An install over a running cockpit once started a second supervisor beside it, and the first one
// kept the port and kept serving the build it was started with (SKEIN-1020, over the tmux socket
// SKEIN-529 moved, whose old place SKEIN-1513 stopped asking about). The install printed "built
// <sha>" and "listening on :7878", both true: nothing it said could tell an upgraded fleet from one
// serving the old build.
//
// So these run the real bootstrap.sh, fed on stdin the way `sbx exec -i … bash < bootstrap.sh`
// feeds it, against a real tmux and the real doorway. Only three things are stood in for: `git`
// and `cargo`, because a clone and a release build are the network and minutes; and the server
// behind the door, which is a python stand-in that adopts descriptor 3 as `doorway.rs` does and
// answers `/api/health` with the build the fake cargo baked into it — so a process started before
// an install goes on answering with the OLD build, exactly as the real one did.
//
// **Everything it touches is inside the scratch root.** The environment is cleared and rebuilt,
// the fleet root, the volume and `$HOME` are under it, and the port is a free one — never 7878 —
// because bootstrap.sh's defaults are the live fleet (`tests-can-reach-the-live-fleet`). `sudo` is
// a stub that fails, so nothing here can escalate either.

/// The token the stand-in server demands, so the install's question is asked the way the real
/// cockpit requires it — with the fleet's token — rather than of a server that answers anyone.
const TOKEN: &str = "fixture-token";

/// A stand-in skein-server: adopts the doorway's listener at descriptor 3 — or, run bare with no
/// `LISTEN_FDS`, binds `$STALE_PORT` itself, as a process no doorway started would — and answers
/// `/api/health` with `build`, refusing a request without the token as `apiauth::authorised` does.
/// `@BUILD@` is replaced by the fake cargo at "build" time, which is what makes an old process and
/// a new file answer differently.
const SERVER: &str = r#"#!/usr/bin/env python3
import http.server, json, os, socket
BUILD = "@BUILD@"
TOKEN = open(os.path.join(os.environ["SKEIN_HOME"], "private", "api-token")).read().strip()
class Health(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/api/health" or self.headers.get("Authorization") != "Bearer " + TOKEN:
            self.send_response(401)
            self.end_headers()
            return
        body = json.dumps({"build": BUILD}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *args):
        pass
# A build that will not start (SKEIN-1557): any revision named `broken…` exits before it serves.
if BUILD.startswith("broken"):
    print("stand-in " + BUILD + " refusing to start", flush=True)
    raise SystemExit(1)
# A build that answers that it is starting and never gets further (SKEIN-2120): `stuck…` hangs in its
# repairs, and says after a while that they take too long, and `dies…` exits in them.
if BUILD.startswith(("stuck", "dies")):
    import time
    began = time.monotonic()
    def starting(self):
        said = {"error": "skein is starting. It is mending.", "starting": True}
        if time.monotonic() - began > 10:
            said["slow"] = True
        body = json.dumps(said).encode()
        self.send_response(503)
        self.send_header("X-Skein-Starting", "1")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    Health.do_GET = starting
    if BUILD.startswith("dies"):
        import threading
        threading.Timer(2, os._exit, (1,)).start()
# A build that takes a while to stop, and answers meanwhile: `linger…`.
if BUILD.startswith("linger"):
    import signal, threading
    signal.signal(signal.SIGTERM, lambda *_: threading.Timer(3, os._exit, (0,)).start())
# Which doorway started this one (SKEIN-1877): the `# fixture-doorway:` line of the script its
# parent runs, or "as built" when it has none, appended to `$SKEIN_HOME/starts` with the build.
try:
    argv = open("/proc/%d/cmdline" % os.getppid()).read().split("\0")
    said = [l for l in open(argv[1]).read().splitlines() if l.startswith('# fixture-doorway: ')]
    under = said[0][len('# fixture-doorway: '):] if said else "as built"
except (OSError, IndexError):
    under = "unknown"
with open(os.path.join(os.environ["SKEIN_HOME"], "starts"), "a") as f:
    f.write(BUILD + " under " + under + "\n")
if os.environ.get("LISTEN_FDS") == "1":
    server = http.server.HTTPServer(("", 0), Health, bind_and_activate=False)
    server.socket.close()
    server.socket = socket.socket(fileno=3)
else:
    server = http.server.HTTPServer(("", int(os.environ["STALE_PORT"])), Health)
# One line on the way up, so a supervisor's log has something of the server's to keep (SKEIN-1317).
print("stand-in serving " + BUILD, flush=True)
server.serve_forever()
"#;

/// A fleet for bootstrap.sh to install into, built entirely under one scratch root.
///
/// **Its port is held for the fixture's whole life** ([`common::fixture_port`], SKEIN-1959):
/// `retire` reads "nothing answers on the port" as "this fleet's servers are gone", which is only
/// so while no other test can be listening there. The kernel's pick, released, was free between
/// this fixture's servers for any other test's server to take.
struct Install {
    root: PathBuf,
    fleet_root: PathBuf,
    home: PathBuf,
    port: u16,
    _held: common::FixturePort,
}

impl Install {
    fn new(root: &Path) -> Install {
        let fleet_root = root.join("boxes");
        let home = root.join("skein");
        let bin = root.join("bin");
        for dir in [
            &home,
            &bin,
            &root.join("container-home"),
            &root.join("cli-bin"),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        // The one line this whole fixture exists to keep true, checked rather than trusted.
        assert!(
            root.starts_with("/var/tmp/")
                && !fleet_root.starts_with(skein::util::DEFAULT_FLEET_ROOT),
            "the upgrade fixture is not under its scratch root: {}",
            root.display()
        );
        fs::create_dir_all(home.join("private")).unwrap();
        fs::write(home.join("private/api-token"), format!("{TOKEN}\n")).unwrap();
        fs::write(root.join("server.py.in"), SERVER).unwrap();
        // The doorway the fixture's checkout carries: the real one, until a test changes it.
        fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/server-doorway.py"),
            root.join("doorway.py"),
        )
        .unwrap();
        fs::write(root.join("meminfo"), "MemTotal: 4194304 kB\n").unwrap();

        let src = fleet_root.join(".skein/src");
        let stub = |name: &str, body: String| {
            let at = bin.join(name);
            crate::common::write_executable(&at, format!("#!/bin/sh\n{body}\n"));
        };
        // `git`: any call leaves a checkout carrying the doorway in `doorway.py` (the real one,
        // unless a test changed it) and, when a test wrote one, the fetched version's own
        // bootstrap.sh; and the two questions the script asks of it are answered
        // with the revision this run is "at".
        stub(
            "git",
            format!(
                "mkdir -p '{src}/.git' '{src}/src'\n\
                 cat '{doorway}' > '{src}/src/server-doorway.py'\n\
                 if [ -f '{script}' ]; then cat '{script}' > '{src}/bootstrap.sh'; fi\n\
                 case \"$*\" in *rev-parse*|*describe*) cat '{rev}' ;; esac\nexit 0",
                src = src.display(),
                doorway = root.join("doorway.py").display(),
                script = root.join("fetched-bootstrap.sh").display(),
                rev = root.join("rev").display(),
            ),
        );
        // `cargo`: "builds" the stand-in server with this run's revision baked in.
        stub(
            "cargo",
            format!(
                "case \"$*\" in *build*) ;; *) exit 0 ;; esac\n\
                 mkdir -p '{src}/target/release'\n\
                 sed \"s/@BUILD@/$(cat '{rev}')/\" '{tmpl}' > '{src}/target/release/skein-server'\n\
                 printf '#!/bin/sh\\n' > '{src}/target/release/skein'\n\
                 chmod 755 '{src}/target/release/skein-server' '{src}/target/release/skein'",
                src = src.display(),
                rev = root.join("rev").display(),
                tmpl = root.join("server.py.in").display(),
            ),
        );
        for present in ["cc", "curl", "jq"] {
            stub(present, "exit 0".into());
        }
        stub("nproc", "echo 2".into());
        stub(
            "sudo",
            "echo 'the upgrade fixture ran sudo' >&2; exit 1".into(),
        );
        let held = common::fixture_port();
        Install {
            root: root.to_path_buf(),
            fleet_root,
            home,
            port: held.port,
            _held: held,
        }
    }

    fn path(&self) -> String {
        format!(
            "{}:{}",
            self.root.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        )
    }

    /// Where start-door.sh puts `skein` on the PATH in this fixture: `/usr/local/bin` in a fleet.
    fn cli_bin(&self) -> PathBuf {
        self.root.join("cli-bin")
    }

    /// What the PATH's `skein` points at, or None when there is none.
    fn cli_link(&self) -> Option<PathBuf> {
        fs::read_link(self.cli_bin().join("skein")).ok()
    }

    fn new_sock(&self) -> String {
        server_tmux_sock_in(self.fleet_root.to_string_lossy().as_ref())
    }

    fn doorway(&self) -> PathBuf {
        self.fleet_root.join(".skein/server-doorway.py")
    }

    /// Run bootstrap.sh at revision `rev`, on stdin, in an environment built from nothing.
    fn bootstrap(&self, rev: &str, answer_wait: u32) -> (bool, String) {
        fs::write(self.root.join("rev"), rev).unwrap();
        let script = fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/bootstrap.sh"))
            .expect("bootstrap.sh");
        let out = Command::new("bash")
            .stdin(script)
            .env_clear()
            .env("PATH", self.path())
            .env("HOME", self.root.join("container-home"))
            .env("SKEIN_FLEET_ROOT", &self.fleet_root)
            .env("SKEIN_HOME", &self.home)
            .env("SKEIN_SERVER_PORT", self.port.to_string())
            .env("SKEIN_MEMINFO", self.root.join("meminfo"))
            .env("SKEIN_FLEET_MEMORY", "4g")
            .env("SKEIN_FLEET_CPUS", "2")
            .env("SKEIN_SOURCE_URL", "file:///nowhere")
            .env("SKEIN_BOOTSTRAP_ANSWER_WAIT", answer_wait.to_string())
            // Shorter than a real one's 45 s, and long for a stand-in, which answers at once.
            .env("SKEIN_DOORWAY_ANSWER_SECONDS", "15")
            .env("SKEIN_DOORWAY_STEP_SECONDS", "15")
            // Long, so that a test reads the page for a stopped cockpit between two tries.
            .env("SKEIN_DOORWAY_TRY_AGAIN_SECONDS", "600")
            .env("SKEIN_CLI_LINK_DIR", self.cli_bin())
            .output()
            .expect("bootstrap.sh ran");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// The cockpit supervisors running, by the socket each was started on, under `.skein` — so a
    /// failure says which, and an empty list says none.
    ///
    /// Every tmux server that names this fleet, found by process and not by asking a socket: one
    /// question put to one socket can never see a second supervisor on another.
    fn supervisors(&self) -> Vec<String> {
        let skein = format!("{}/", self.fleet_root.join(".skein").display());
        let mut on: Vec<String> = supervisor_procs(&self.root)
            .into_iter()
            .filter(|pid| {
                fs::read_to_string(format!("/proc/{pid}/comm"))
                    .is_ok_and(|comm| comm.starts_with("tmux: server"))
            })
            .filter_map(|pid| {
                let argv = fs::read_to_string(format!("/proc/{pid}/cmdline")).ok()?;
                let mut argv = argv.split('\0').skip_while(|a| *a != "-S");
                let sock = argv.nth(1)?;
                Some(sock.strip_prefix(&skein).unwrap_or(sock).to_string())
            })
            .collect();
        on.sort();
        on
    }

    fn start_supervisor(&self, sock: &str) {
        let skein = self.fleet_root.join(".skein");
        let supervise = format!(
            "while [ -f '{d}' ]; do began=$(date +%s); \
             SKEIN_HOME='{h}' python3 '{d}' '{p}' '{s}' '{st}'; \
             [ $(($(date +%s) - began)) -lt 5 ] && sleep 2; done",
            d = self.doorway().display(),
            h = self.home.display(),
            p = self.port,
            s = skein.join("skein-server").display(),
            st = skein.join("server.door").display(),
        );
        // A server just told to die still answers on its socket for a moment, and a client that
        // reaches it then gets this one message. Any other failure is real and ends the test.
        let mut said = String::new();
        for _ in 0..50 {
            let out = Command::new("tmux")
                .args([
                    "-S",
                    sock,
                    "new-session",
                    "-d",
                    "-s",
                    "skein-server",
                    &supervise,
                ])
                .env_clear()
                .env("PATH", self.path())
                .env("HOME", self.root.join("container-home"))
                .output()
                .expect("tmux runs");
            if out.status.success() {
                return;
            }
            said = String::from_utf8_lossy(&out.stderr).into_owned();
            if !said.contains("server exited unexpectedly") {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("could not start a supervisor on {sock}: {said}");
    }

    /// End the tmux server on `sock` and wait until nothing holds the port.
    fn retire(&self, sock: &str) {
        let _ = Command::new("tmux")
            .args(["-S", sock, "kill-server"])
            .status();
        for _ in 0..100 {
            if !connects(self.port) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the port was still held after the supervisor on {sock} was ended");
    }

    /// The doorway's pid, off its stamp.
    fn door_pid(&self) -> Option<u32> {
        let stamp = fs::read_to_string(self.fleet_root.join(".skein/server.door")).ok()?;
        stamp.split_whitespace().next()?.parse().ok()
    }

    /// What `/api/health` on the cockpit's port says its build is — asked with the token, as the
    /// install asks it.
    fn answering(&self) -> Option<String> {
        use std::io::{Read, Write};
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut s = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        write!(
            s,
            "GET /api/health HTTP/1.0\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"
        )
        .ok()?;
        let mut reply = String::new();
        s.read_to_string(&mut reply).ok()?;
        let body = reply.split("\r\n\r\n").nth(1)?;
        let json: serde_json::Value = serde_json::from_str(body).ok()?;
        json["build"].as_str().map(str::to_string)
    }

    fn wait_answering(&self, build: &str) -> bool {
        for _ in 0..150 {
            if self.answering().as_deref() == Some(build) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    /// Where a link in `.skein` points, as written — `releases/<build>`.
    fn link(&self, name: &str) -> String {
        fs::read_link(self.fleet_root.join(".skein").join(name))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The status line and body of `GET /` on the cockpit's port, asked with no token.
    fn page(&self) -> Option<String> {
        self.asked("GET / HTTP/1.0\r\n\r\n")
    }

    /// What the port answers to `request`, whole.
    fn asked(&self, request: &str) -> Option<String> {
        use std::io::{Read, Write};
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut s = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(2)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        write!(s, "{request}").ok()?;
        let mut reply = String::new();
        s.read_to_string(&mut reply).ok()?;
        Some(reply)
    }
}

/// The skip every test below shares: a real doorway needs tmux and python3.
fn cannot_hold_a_door() -> bool {
    if !have("tmux") || !have("python3") {
        skip("this machine lacks tmux/python3, so it cannot hold the door");
        return true;
    }
    false
}

/// **A first install** — nothing running anywhere — ends with one supervisor, on the cockpit's
/// socket, serving the build it installed.
///
/// What would make it fail: `start-door.sh` starting its session on any other socket, or the
/// closing check refusing a server that is in fact the new build.
#[test]
fn bootstrap_on_a_fresh_fleet_starts_one_supervisor_serving_what_it_built() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);

    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "a first install did not succeed:\n{said}");
    assert_eq!(
        fleet.supervisors(),
        vec!["private/server.tmux"],
        "a first install did not leave exactly one supervisor, on the cockpit's socket:\n{said}"
    );
    assert_eq!(
        fleet.answering().as_deref(),
        Some("aaaa111"),
        "the cockpit is not serving the build the install just made:\n{said}"
    );
    // **And it keeps what the server says** (SKEIN-1317). A door start-door.sh opened ran the
    // doorway bare, so a cockpit that had only ever been installed had no server.log at all. Fails
    // if start-door.sh's loop stops calling door.sh's `skein_logged`.
    let mut kept = String::new();
    for _ in 0..50 {
        kept = fs::read_to_string(fleet.home.join("server.log")).unwrap_or_default();
        if kept.contains("stand-in serving aaaa111") {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        kept.contains("stand-in serving aaaa111"),
        "the door a first install opened keeps no server.log of what its server printed: {kept:?}"
    );
    assert!(
        said.contains("answers as aaaa111"),
        "the install did not say which build answered, which is the line that tells an upgraded \
         fleet from one still serving the old build:\n{said}"
    );
}

/// **`skein` is on the PATH after an install, after an update, and after a sandbox restart**
/// (SKEIN-1989), so `sbx exec <sandbox> skein doctor` finds it. The link is to `.skein/skein`,
/// which an update points at its new release, so the PATH's `skein` is always the build the door
/// serves. A restart is start-door.sh run alone, as the fleet kit runs it, after the link was lost.
///
/// What would make it fail: start-door.sh not making the link (all three assertions), making it to
/// a release directory rather than `.skein/skein` (the update's), or only when it is first
/// installed (the restart's).
#[test]
fn skein_is_on_the_path_after_an_install_an_update_and_a_restart() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let cli = fleet.fleet_root.join(".skein/skein");

    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "a first install did not succeed:\n{said}");
    assert_eq!(
        fleet.cli_link(),
        Some(cli.clone()),
        "a first install left no skein on the PATH:\n{said}"
    );

    let (ok, said) = fleet.bootstrap("bbbb222", 20);
    assert!(ok, "the update did not succeed:\n{said}");
    assert_eq!(
        fleet.cli_link(),
        Some(cli.clone()),
        "the update moved the PATH's skein:\n{said}"
    );
    let through = fs::canonicalize(fleet.cli_bin().join("skein")).unwrap();
    assert!(
        through.to_string_lossy().contains("/releases/bbbb222"),
        "the PATH's skein is not the build the update installed: {}",
        through.display()
    );

    fs::remove_file(fleet.cli_bin().join("skein")).unwrap();
    let restarted = Command::new(fleet.fleet_root.join(".skein/start-door.sh"))
        .env_clear()
        .env("PATH", fleet.path())
        .env("HOME", fleet.root.join("container-home"))
        .env("SKEIN_FLEET_ROOT", &fleet.fleet_root)
        .env("SKEIN_HOME", &fleet.home)
        .env("SKEIN_SERVER_PORT", fleet.port.to_string())
        .env("SKEIN_CLI_LINK_DIR", fleet.cli_bin())
        .output()
        .expect("start-door.sh ran");
    assert_eq!(
        fleet.cli_link(),
        Some(cli),
        "a sandbox restart did not put skein back on the PATH:\n{}",
        String::from_utf8_lossy(&restarted.stderr)
    );
}

/// **A cockpit stopped with `skein cockpit-stop` is started again by `start-door.sh`**, which a
/// person runs by hand and every sandbox start runs (SKEIN-2077).
///
/// What would make it fail: `start-door.sh` leaving the server's link away, so the doorway holds the
/// port with nothing behind it until skein is installed again.
#[test]
fn a_stopped_cockpit_is_started_again_by_the_script_every_sandbox_start_runs() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");
    let door = fleet.door_pid();

    fs::write(
        fleet.home.join("config.json"),
        format!("{{\"fleet_sandbox\": \"{FLEET}\"}}\n"),
    )
    .unwrap();
    let was = {
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &fleet.fleet_root);
        pins.set("SKEIN_HOME", &fleet.home);
        pins.set("SKEIN_SERVER_PORT", fleet.port.to_string());
        let _real = skein::place::seam::real_crossings();
        stop_serving(FLEET).expect("the stop")
    };
    assert_eq!(was, "running");
    // Past the doorway's two-second restart: the stop holds until somebody undoes it.
    std::thread::sleep(Duration::from_secs(4));
    assert!(
        !fleet.fleet_root.join(".skein/skein-server").exists() && fleet.door_pid() == door,
        "the cockpit was not stopped with its door left open, so nothing here is undone"
    );

    let started = Command::new(fleet.fleet_root.join(".skein/start-door.sh"))
        .env_clear()
        .env("PATH", fleet.path())
        .env("HOME", fleet.root.join("container-home"))
        .env("SKEIN_FLEET_ROOT", &fleet.fleet_root)
        .env("SKEIN_HOME", &fleet.home)
        .env("SKEIN_SERVER_PORT", fleet.port.to_string())
        .output()
        .expect("start-door.sh ran");
    assert!(
        fleet.wait_answering("aaaa111"),
        "the stopped cockpit did not come back; it answers as {:?}:\n{}",
        fleet.answering(),
        String::from_utf8_lossy(&started.stderr)
    );
    assert_eq!(fleet.door_pid(), door, "the door was replaced to do it");
}

/// **An update to a build that will not start leaves the cockpit on the build before it, and the
/// install says so** (SKEIN-1557, TARGET.md outcome 1b). The second build exits at start; the
/// doorway swaps `current` and `previous` and starts the first build again, and the install's
/// closing check reports that rather than treating the doorway as a stale process of its own.
///
/// What would make it fail: the doorway restarting the broken build for ever (the old loop) — the
/// cockpit then answers nothing; bootstrap renaming over one directory again, with no `previous` to
/// go back to — same; or the closing check not reading `release-state`, in which case it stops the
/// doorway that did the fallback (the pid assertion) and says nothing about it (the wording).
#[test]
fn an_update_whose_build_will_not_start_leaves_the_cockpit_on_the_build_before_it() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);

    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");
    assert!(
        fleet.link("current").starts_with("releases/aaaa111"),
        "the first install did not put its build in a release of its own: current -> {:?}\n{said}",
        fleet.link("current")
    );
    let door = fleet.door_pid().expect("the first install opened a door");

    let (ok, said) = fleet.bootstrap("broken2", 30);
    assert!(
        !ok,
        "an update whose build exits at start was reported as a success:\n{said}"
    );
    assert!(
        fleet.wait_answering("aaaa111"),
        "the cockpit is not back on the build before the broken one; it answers as {:?}:\n{said}",
        fleet.answering()
    );
    assert!(
        said.contains(
            "the new build, broken2, did not start: it exited with status 1 before answering."
        ) && said.contains(
            "The cockpit went back to the build before it, aaaa111, which is answering now."
        ),
        "the install did not say the cockpit went back to the build before:\n{said}"
    );
    assert!(
        fleet.link("current").starts_with("releases/aaaa111")
            && fleet.link("previous").starts_with("releases/broken2"),
        "the doorway did not swap the links: current -> {:?}, previous -> {:?}",
        fleet.link("current"),
        fleet.link("previous")
    );
    assert_eq!(
        fleet.door_pid(),
        Some(door),
        "the doorway that went back to the old build was replaced, so the closing check treated \
         the fallback as a stale process and stopped it:\n{said}"
    );
}

/// **An update to a build that says it is starting and never gets further is rolled back**
/// (SKEIN-2120): one that hangs in its repairs and one that dies in them, each having answered HTTP
/// for as long as it ran.
///
/// The install waits for the stuck one past its own limit, here 5 rounds, since the doorway is the one
/// to give it up (SKEIN-2165).
///
/// What would make it fail: the doorway taking any answer for a build that works. It would then
/// keep each of them, starting the one that dies again for ever. Or the install counting its limit
/// while the build says that it is starting: it ends saying that nothing answered.
#[test]
fn an_update_whose_build_never_gets_past_starting_leaves_the_cockpit_on_the_build_before_it() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");
    for (build, why) in [
        (
            "stuck2",
            "its start did not get on for 15 seconds, and it last said: skein is starting. It is \
             mending.",
        ),
        ("dies3", "it exited with status 1 before answering."),
    ] {
        let (ok, said) = fleet.bootstrap(build, 5);
        assert!(!ok, "{build} was reported as a success:\n{said}");
        assert!(
            said.contains(&format!("the new build, {build}, did not start: {why}")),
            "the install did not say why {build} was given up:\n{said}"
        );
        assert!(
            fleet.wait_answering("aaaa111"),
            "the cockpit is not back on the build before {build}; it answers as {:?}:\n{said}",
            fleet.answering()
        );
    }
}

/// **When neither build answers, the doorway tells the owner both errors and the command that tries
/// again, and anybody else only that skein is stopped and where its owner finds that** (SKEIN-1557,
/// SKEIN-2135). Who is the owner is for the real `skein` to say, from either build; with none that
/// runs nobody is, and the log still ends with the command. The build before is made unable to start too, as a build would
/// be that refuses what the new one did to the volume.
///
/// Then the new build is mended and the retry the page names is run: it answers, and the `stopped`
/// record goes with it (SKEIN-1516), since nothing else would remove it before the next install.
///
/// What would make it fail: the doorway going back to restarting a server that never answers, so
/// the port accepts and says nothing (no page); the owner told of only one of the two builds; the
/// command, a build or the log's path in the page or in an answer to a stranger; two strangers told
/// different things; everybody the owner where the token is switched off; `skein` not asked, or only the new build's; the command not in the log; the
/// links left pointing at the old build, so the retry it names would not try the new one first;
/// the record naming the build before, which is the `previous` link's to say; or the `stopped`
/// record left after the retry answered.
#[test]
fn when_neither_build_answers_the_door_serves_a_page_with_both_errors() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);

    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");
    // The first build, made unable to start, renamed into place as an install would.
    let first = fs::canonicalize(fleet.fleet_root.join(".skein/current")).unwrap();
    let staged = first.join("skein-server.tmp");
    crate::common::write_executable(
        &staged,
        "#!/bin/sh\necho 'stand-in aaaa111 refusing to start' >&2\nexit 3\n",
    );
    fs::rename(&staged, first.join("skein-server")).unwrap();

    let (ok, said) = fleet.bootstrap("broken2", 30);
    assert!(
        !ok,
        "an update with nothing answering was reported as a success:\n{said}"
    );
    assert!(
        said.contains(
            "The build before it, aaaa111, did not start either: it exited with status 3 before \
             answering."
        ),
        "the install did not say the build before failed too:\n{said}"
    );
    let mut page = String::new();
    for _ in 0..50 {
        page = fleet.page().unwrap_or_default();
        if page.starts_with("HTTP/1.1 503") {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        page.starts_with("HTTP/1.1 503"),
        "the door did not answer with the page saying nothing is running:\n{page}\n{said}"
    );
    let ask = |headers: &str| {
        let request = format!("GET /api/fleet/owner HTTP/1.0\r\n{headers}\r\n");
        let raw = fleet.asked(&request).expect("the doorway answers");
        assert!(raw.starts_with("HTTP/1.1 503"), "{raw}");
        serde_json::from_str::<serde_json::Value>(raw.split_once("\r\n\r\n").unwrap().1).unwrap()
    };
    let token = skein::secret::Secret::new(TOKEN);
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let cookie = format!(
        "Cookie: {}={}\r\n",
        skein::apiauth::COOKIE,
        skein::apiauth::session_cookie(&token).expose()
    );
    let key = format!(
        "{}: {}\r\n",
        skein::apiauth::PAGE_HEADER,
        skein::apiauth::page_key(&token).expose()
    );
    let stranger = ask("");
    assert_eq!(stranger["stopped"], true);
    assert_eq!(stranger.as_object().unwrap().len(), 2, "{stranger}");
    let where_it_is = stranger["error"].as_str().unwrap();
    assert!(where_it_is.contains("server.log"), "{stranger}");
    assert!(page.contains(where_it_is), "{page}");
    for owners in ["broken2", "aaaa111", "start-door.sh", TOKEN] {
        assert!(!page.contains(owners), "the page says {owners:?}:\n{page}");
    }
    // The stand-in's `skein` says nothing, so there is no telling the owner; the log tells them.
    assert_eq!(ask(&bearer), stranger);
    let log = fs::read_to_string(fleet.home.join("server.log")).unwrap();
    let last = log.lines().last().unwrap();
    assert!(last.contains("start-door.sh"), "the log ends with: {last}");

    let real = |release: &str| {
        let at = fleet.fleet_root.join(".skein").join(release).join("skein");
        let staged = at.with_extension("new");
        fs::copy(env!("CARGO_BIN_EXE_skein"), &staged).unwrap();
        fs::rename(&staged, &at).unwrap();
    };
    for release in ["previous", "current"] {
        real(release);
        for owner in [bearer.clone(), format!("{cookie}{key}")] {
            let told = ask(&owner);
            assert_eq!(told["stopped"], true);
            assert_eq!(
                told["builds"],
                serde_json::json!([
                    {"build": "broken2", "why": "it exited with status 1 before answering"},
                    {"build": "aaaa111", "why": "it exited with status 3 before answering"},
                ]),
                "asked of {release}: {told}"
            );
            let command = told["command"].as_str().unwrap();
            assert!(command.contains("start-door.sh") && last.ends_with(command));
            assert!(!told.to_string().contains(TOKEN), "{told}");
        }
        let near = format!("Authorization: Bearer {}x\r\n", &TOKEN[..TOKEN.len() - 1]);
        for other in [
            near,
            "Authorization: Bearer no\r\n".into(),
            cookie.clone(),
            key.clone(),
        ] {
            assert_eq!(ask(&other), stranger, "told to {other:?}");
        }
    }
    let log = fs::read_to_string(fleet.home.join("server.log")).unwrap();
    assert!(!log.contains(TOKEN), "the token is in the log");
    // The switch that turns the token off makes nobody the owner here, as it does not in the server.
    let asks = "import runpy, sys\nd = runpy.run_path(sys.argv[1])\n\
                print(d['is_owners'](sys.argv[2], b'GET / HTTP/1.0\\r\\nCookie: a=b'))";
    let out = Command::new("python3")
        .args(["-c", asks])
        .arg(fleet.doorway())
        .arg(fleet.fleet_root.join(".skein"))
        .env("SKEIN_HOME", &fleet.home)
        .env("SKEIN_NO_API_AUTH", "1")
        .env_remove(skein::doorway::INHERITED_ONLY)
        .env_remove(skein::apiauth::IN_BOX)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "False\n", "{out:?}");
    assert!(
        fleet.link("current").starts_with("releases/broken2"),
        "the links were left on the old build, so the retry would not try the new one first: \
         current -> {:?}",
        fleet.link("current")
    );
    let state = release_state(&fleet);
    assert!(
        state.lines().any(|l| l == "state=stopped")
            && state.lines().any(|l| l.starts_with("previous_why="))
            && !state
                .lines()
                .any(|l| l.starts_with("previous=") || l.starts_with("previous_build=")),
        "release-state is not the stopped event alone:\n{state}"
    );

    // The new build mended, renamed into place as an install would, and the retry run.
    let new = fs::canonicalize(fleet.fleet_root.join(".skein/current")).unwrap();
    let mended = fs::read_to_string(new.join("skein-server"))
        .unwrap()
        .replace("if BUILD.startswith(\"broken\"):", "if False:");
    assert!(
        mended.contains("if False:"),
        "the stand-in has no refusal to mend"
    );
    crate::common::write_executable(new.join("skein-server.tmp"), &mended);
    fs::rename(new.join("skein-server.tmp"), new.join("skein-server")).unwrap();
    let retried = Command::new(fleet.fleet_root.join(".skein/start-door.sh"))
        .env_clear()
        .env("PATH", fleet.path())
        .env("HOME", fleet.root.join("container-home"))
        .env("SKEIN_FLEET_ROOT", &fleet.fleet_root)
        .env("SKEIN_HOME", &fleet.home)
        .env("SKEIN_SERVER_PORT", fleet.port.to_string())
        .output()
        .expect("start-door.sh ran");
    assert!(
        fleet.wait_answering("broken2"),
        "the retry did not bring the mended build up; it answers as {:?}:\n{}",
        fleet.answering(),
        String::from_utf8_lossy(&retried.stderr)
    );
    let mut state = release_state(&fleet);
    for _ in 0..50 {
        if state.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        state = release_state(&fleet);
    }
    assert_eq!(
        state, "",
        "the build answers, and release-state still says nothing serves"
    );
}

/// **After two updates in a row that never answered, the last build that did is still kept, and it
/// is the one started** (SKEIN-2077).
///
/// The first bad update ends with neither build answering, which leaves the bad one as `current`:
/// the good build is made unable to start for the length of it, as one would be that finds its port
/// or its volume busy. It is mended, and a second bad update follows.
///
/// What would make it fail: the swap making whatever was `current` the `previous` build, answered
/// or not. The second update then keeps `broken2`, deletes `aaaa111`, and nothing is left to serve.
#[test]
fn two_bad_updates_in_a_row_leave_the_last_build_that_answered() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);

    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");
    let good = fs::canonicalize(fleet.fleet_root.join(".skein/current")).unwrap();
    let serves = fs::read_to_string(good.join("skein-server")).unwrap();
    let put = |body: &str| {
        let staged = good.join("skein-server.tmp");
        crate::common::write_executable(&staged, body);
        fs::rename(&staged, good.join("skein-server")).unwrap();
    };

    put("#!/bin/sh\nexit 3\n");
    let (ok, said) = fleet.bootstrap("broken2", 30);
    assert!(
        !ok && fleet.link("current").starts_with("releases/broken2"),
        "the fixture is wrong: the first bad update did not end with neither build answering:\n{said}"
    );

    put(&serves);
    let (_, said) = fleet.bootstrap("broken3", 30);
    assert!(
        good.join("skein-server").is_file(),
        "the last build that answered was deleted by the second bad update:\n{said}"
    );
    assert!(
        fleet.wait_answering("aaaa111"),
        "the last build that answered was not started again; the cockpit answers as {:?}:\n{said}",
        fleet.answering()
    );
}

/// **An update to the build that serves, built once more, keeps the one before it to go back to, and is
/// done only when the new copy serves** (SKEIN-2165).
///
/// What would make it fail: `previous` made the same revision's copy (there is then nothing to go
/// back to), or the server from before the update, which takes its time to stop here, taken for the new
/// copy, since it says the same build: the new copy is then not marked as having answered when the
/// install ends.
#[test]
fn an_update_to_the_same_build_keeps_the_build_before_it() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    for rev in ["aaaa111", "linger2", "linger2", "linger2"] {
        let (ok, said) = fleet.bootstrap(rev, 60);
        assert!(ok, "the install of {rev} did not succeed:\n{said}");
        let current = fleet.fleet_root.join(".skein/current");
        assert!(current.join("answered").exists(), "{rev}:\n{said}");
    }
    assert_eq!(fleet.link("previous"), "releases/aaaa111");
    assert!(fleet.link("current").starts_with("releases/linger2"));
    assert_eq!(fleet.answering().as_deref(), Some("linger2"));
}

/// What `release-state` says, one `key=value` a line, or empty when there is none.
fn release_state(fleet: &Install) -> String {
    fs::read_to_string(fleet.fleet_root.join(".skein/release-state")).unwrap_or_default()
}

/// **Roll back, then forward, with the doorway serving each build in turn** (SKEIN-1877).
///
/// Two good builds installed, then the two calls `update::roll_back` makes once it has found this
/// server behind the doorway: `fleet::roll_releases` and `fleet::reload_server`. The test process
/// is no doorway's child, so the doorway check before them cannot pass here; that check, and the
/// route itself on a real server, are `tests/server/routes.rs`'s
/// `the_roll_back_route_refuses_a_server_no_doorway_started_and_moves_nothing`.
///
/// What would make it fail: a roll that does not swap the links (the doorway restarts the same
/// build, and the first wait fails); `release-state` not written as the person's roll back, or not
/// removed by the roll forward; the forward not recognised after a roll back (it would write
/// `rolled-back-by-person` again, naming the newer build as the one gone back to); a stale press
/// accepted (the `Moved` assertion); or the reload restarting the doorway rather than re-execing it
/// (the pid).
#[test]
fn rolling_back_and_forward_serves_each_build_in_turn() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");
    let (ok, said) = fleet.bootstrap("bbbb222", 20);
    assert!(ok, "the second install did not succeed:\n{said}");
    let door = fleet.door_pid().expect("the installs opened a door");

    // This process, pointed at the fixture fleet the way the server behind its doorway is.
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", &fleet.home);
    pins.set("SKEIN_FLEET_ROOT", &fleet.fleet_root);
    pins.set("SKEIN_SERVER_PORT", fleet.port.to_string());
    fs::write(
        fleet.home.join("config.json"),
        format!("{{\n  \"fleet_sandbox\": \"{FLEET}\"\n}}\n"),
    )
    .unwrap();
    let _real = skein::place::seam::real_crossings();

    assert_eq!(
        skein::fleet::previous_release().map(|r| r.name),
        Some("aaaa111".to_string()),
        "the build before is not what a Roll back would offer"
    );
    assert_eq!(
        skein::fleet::roll_releases("aaaa111"),
        Ok(skein::fleet::Rolled::Back)
    );
    assert!(
        skein::fleet::reload_server(FLEET),
        "no doorway took the reload"
    );
    assert!(
        fleet.wait_answering("aaaa111"),
        "after the roll back the cockpit answers as {:?}, not the build before",
        fleet.answering()
    );
    assert_eq!(
        (fleet.link("current"), fleet.link("previous")),
        (
            "releases/aaaa111".to_string(),
            "releases/bbbb222".to_string()
        ),
        "the roll back did not leave the newer build as previous, to roll forward to"
    );
    // The record keeps the event; which build serves and which one a roll forward starts are read
    // from the links, as the pane is given them (SKEIN-1516).
    assert_eq!(
        release_state(&fleet),
        "state=rolled-back-by-person\n",
        "release-state is not the person's roll back, and only that"
    );
    let shown = skein::fleet::release_shown("aaaa111").expect("the roll back is not shown");
    assert_eq!(
        (
            shown.state.as_str(),
            shown.serving.as_str(),
            shown.previous.as_str()
        ),
        ("rolled-back-by-person", "aaaa111", "bbbb222"),
        "the pane is not told the build gone back to and the one to roll forward to"
    );
    // A page read before the roll offers the old `previous`, which is the build now serving.
    assert_eq!(
        skein::fleet::roll_releases("aaaa111"),
        Err(skein::fleet::RollRefused::Moved),
        "a press naming a build that is no longer `previous` was accepted"
    );

    assert_eq!(
        skein::fleet::roll_releases("bbbb222"),
        Ok(skein::fleet::Rolled::Forward)
    );
    assert!(
        skein::fleet::reload_server(FLEET),
        "no doorway took the second reload"
    );
    assert!(
        fleet.wait_answering("bbbb222"),
        "after the roll forward the cockpit answers as {:?}, not the newer build",
        fleet.answering()
    );
    assert_eq!(
        (fleet.link("current"), fleet.link("previous")),
        (
            "releases/bbbb222".to_string(),
            "releases/aaaa111".to_string()
        )
    );
    assert_eq!(
        release_state(&fleet),
        "",
        "the roll forward left release-state, so the pane still says the cockpit was rolled back"
    );
    assert_eq!(
        fleet.door_pid(),
        Some(door),
        "a roll replaced the doorway rather than reloading it across its socket"
    );
}

/// **The new doorway goes live only after the new build answered, and the old one is kept**
/// (SKEIN-1877, choice b). The fixture's checkout carries a doorway marked `v2`; each stand-in
/// server records which doorway started it.
///
/// An update whose build never answers leaves the doorway that fell back where it is, with the new
/// one only staged. An update whose build answers starts it behind the doorway that was already
/// there, and only then reloads into `v2`, keeping the one it replaced as `.previous`.
///
/// What would make it fail: bootstrap.sh renaming the new doorway into place before the first
/// reload, as it did (the first `bbbb222` start is under `v2`, and after `broken2` the doorway on
/// disk is `v2`); no second reload (no start under `v2`); or the old file not kept (`.previous`).
#[test]
fn the_new_doorway_goes_live_only_after_the_new_build_answered() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");
    let first = fs::read_to_string(fleet.doorway()).unwrap();
    assert!(
        !first.contains("# fixture-doorway: v2"),
        "the first install's doorway is already marked"
    );
    let marked = format!("{first}\n# fixture-doorway: v2\n");
    fs::write(root.join("doorway.py"), &marked).unwrap();

    let (ok, said) = fleet.bootstrap("broken2", 30);
    assert!(
        !ok,
        "an update whose build exits at start succeeded:\n{said}"
    );
    assert!(
        fleet.wait_answering("aaaa111"),
        "the cockpit did not fall back to aaaa111:\n{said}"
    );
    assert_eq!(
        fs::read_to_string(fleet.doorway()).unwrap(),
        first,
        "the new doorway was put in place by an update whose build never answered"
    );

    let (ok, said) = fleet.bootstrap("bbbb222", 30);
    assert!(ok, "the update to a build that answers failed:\n{said}");
    let starts = || fs::read_to_string(fleet.home.join("starts")).unwrap_or_default();
    let mut seen = starts();
    for _ in 0..100 {
        if seen.lines().any(|l| l == "bbbb222 under v2") {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        seen = starts();
    }
    let mine: Vec<&str> = seen.lines().filter(|l| l.starts_with("bbbb222 ")).collect();
    assert_eq!(
        mine.first().copied(),
        Some("bbbb222 under as built"),
        "the new build was first started by the new doorway, so a doorway that never served \
         decided whether it answered:\n{seen}\n{said}"
    );
    assert_eq!(
        mine.last().copied(),
        Some("bbbb222 under v2"),
        "the new doorway never went live after the new build answered:\n{seen}\n{said}"
    );
    assert_eq!(
        fs::read_to_string(fleet.doorway()).unwrap(),
        marked,
        "the new doorway is not the one on disk"
    );
    assert_eq!(
        fs::read_to_string(fleet.fleet_root.join(".skein/server-doorway.py.previous"))
            .unwrap_or_default(),
        first,
        "the doorway it replaced was not kept as server-doorway.py.previous"
    );
    assert!(
        !fleet
            .fleet_root
            .join(".skein/server-doorway.py.staged")
            .exists(),
        "the staged doorway was left behind"
    );
    assert!(
        fleet.wait_answering("bbbb222"),
        "the cockpit is not on the new build under the new doorway: {:?}",
        fleet.answering()
    );
}

/// **A new doorway that does not start is replaced by the one it replaced** (SKEIN-1886). The
/// fixture's checkout carries a doorway marked `v2` that exits before it opens anything; the new
/// build answers behind the old doorway, the second reload puts `v2` live and nothing answers, so
/// bootstrap.sh renames `server-doorway.py.previous` back into place and reloads once more.
///
/// What would make it fail: no restore (nothing answers, and the install fails); the restore
/// without `release-state` saying `doorway-restored`; or the staged doorway left behind.
#[test]
fn a_new_doorway_that_does_not_start_is_replaced_by_the_one_before_it() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");
    let first = fs::read_to_string(fleet.doorway()).unwrap();
    let broken = format!(
        "raise SystemExit('fixture doorway v2 refusing to start')\n{first}\n# fixture-doorway: v2\n"
    );
    fs::write(root.join("doorway.py"), &broken).unwrap();

    let (ok, said) = fleet.bootstrap("bbbb222", 20);
    assert!(
        ok,
        "an update whose build answered failed because its new doorway did not start:\n{said}"
    );
    assert!(
        fleet.wait_answering("bbbb222"),
        "the cockpit is not serving the new build behind the old doorway: {:?}\n{said}",
        fleet.answering()
    );
    let starts = fs::read_to_string(fleet.home.join("starts")).unwrap_or_default();
    assert_eq!(
        starts.lines().last(),
        Some("bbbb222 under as built"),
        "the build answering was not started by the doorway from before the update:\n{starts}"
    );
    assert_eq!(
        fs::read_to_string(fleet.doorway()).unwrap(),
        first,
        "the doorway on disk is not the one from before the update"
    );
    // The event alone: the build serving is the `current` link's (SKEIN-1516).
    assert_eq!(
        release_state(&fleet),
        format!("state={}\n", skein::fleet::DOORWAY_RESTORED),
        "release-state is not the doorway put back, and only that:\n{said}"
    );
    assert!(
        fleet.link("current").starts_with("releases/bbbb222"),
        "the build serving is not the current release: current -> {:?}",
        fleet.link("current")
    );
    assert!(
        !fleet
            .fleet_root
            .join(".skein/server-doorway.py.staged")
            .exists(),
        "the staged doorway was left behind"
    );
    assert!(
        said.contains("behind the doorway from before this update"),
        "the install did not say the old doorway was put back:\n{said}"
    );
    // **And the restore does not read like a second failure** (SKEIN-1888). The new doorway has
    // exited by the time the old one is put back, so start-door.sh finds nothing to reload, which
    // is what the restore expects: the supervisor's loop runs the doorway on disk next time round.
    assert!(
        !said.contains("nothing to reload"),
        "the doorway restore printed start-door.sh's \"nothing to reload\" lines:\n{said}"
    );
}

/// **A normal upgrade** — a supervisor already running — reloads the running doorway in place:
/// same pid, same listening socket, and the new build answering.
///
/// What would make it fail: a `new-session` beside the running one (two supervisors), or a
/// restart instead of the reload (a new doorway pid, a re-bound socket).
#[test]
fn bootstrap_over_a_supervisor_on_the_new_socket_reloads_it_in_place() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");
    let pid = fleet
        .door_pid()
        .expect("the first install stamped a doorway");
    let socket = door_socket(pid);

    let (ok, said) = fleet.bootstrap("bbbb222", 20);
    assert_eq!(
        fleet.supervisors(),
        vec!["private/server.tmux"],
        "an upgrade did not leave exactly one supervisor:\n{said}"
    );
    assert_eq!(
        fleet.door_pid(),
        Some(pid),
        "the upgrade replaced the doorway instead of reloading it:\n{said}"
    );
    assert_eq!(
        door_socket(pid),
        socket,
        "the cockpit's listening socket was closed and re-opened by the upgrade:\n{said}"
    );
    assert_eq!(
        fleet.answering().as_deref(),
        Some("bbbb222"),
        "the upgrade left the old build answering:\n{said}"
    );
    assert!(ok, "the upgrade did not succeed:\n{said}");
}

/// Field 22 of `/proc/<pid>/stat`, or `None` for a process that is gone or a zombie — the same
/// "is it still that process" question bootstrap.sh asks before it signals anything.
fn started_at(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(") ")? + 2..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    if fields.first() == Some(&"Z") {
        return None;
    }
    fields.get(19)?.parse().ok()
}

/// Kills, on the way out of a test however it leaves, exactly the processes it recorded — each
/// only if it is still the process that was recorded (`BoxlikeNamespace`'s rule in
/// `src/testutil.rs`). Never by pattern: another lane's fixture can have the same shape.
struct Recorded(Vec<(u32, u64)>);

impl Drop for Recorded {
    fn drop(&mut self) {
        for &(pid, started) in &self.0 {
            if started_at(pid) == Some(started) {
                // SAFETY: `kill` has no memory effects; the pid was recorded by this test and
                // checked on the line above to still be the process it recorded.
                unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
            }
        }
    }
}

/// **A stale cockpit that is this install's own is FIXED, not reported.** A doorway from this same
/// fleet — started before the upgrade, supervised by nothing any more, still holding the port and
/// answering with the old build — is exactly what an upgrade exists to replace, and bootstrap.sh is
/// the one thing that can prove it is its own (its command line names this install's doorway). So
/// it stops it, lets the new supervisor's doorway take the port, and the new build answers.
///
/// What would make it fail: reporting instead of fixing — the install then exits 1 over a holder
/// it could have stopped, which is the first assertion.
#[test]
fn bootstrap_stops_its_own_stale_doorway_and_the_new_build_answers() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");

    // The stale cockpit: this fleet's own doorway, orphaned — started through `sh … &` so that it
    // is reparented and reaped as a leftover in a real sandbox is — with the old build behind it.
    fleet.retire(&fleet.new_sock());
    let skein = fleet.fleet_root.join(".skein");
    let out = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "SKEIN_HOME='{h}' python3 '{d}' '{p}' '{s}' '{st}' </dev/null >'{log}' 2>&1 & echo $!",
            h = fleet.home.display(),
            d = fleet.doorway().display(),
            p = fleet.port,
            s = skein.join("skein-server").display(),
            st = skein.join("server.door").display(),
            log = root.join("stale-door.log").display(),
        ))
        .env_clear()
        .env("PATH", fleet.path())
        .output()
        .expect("the stale doorway started");
    let door: u32 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("the stale doorway's pid");
    let mut recorded = Recorded(vec![]);
    if let Some(started) = started_at(door) {
        recorded.0.push((door, started));
    }
    assert!(
        fleet.wait_answering("aaaa111"),
        "the stale doorway never served — the fixture is wrong, not the install"
    );
    let server: Vec<u32> = fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_string_lossy().parse::<u32>().ok())
        .filter(|pid| {
            fs::read_to_string(format!("/proc/{pid}/status"))
                .unwrap_or_default()
                .lines()
                .any(|l| l.split_whitespace().collect::<Vec<_>>() == ["PPid:", &door.to_string()])
        })
        .collect();
    for &pid in &server {
        if let Some(started) = started_at(pid) {
            recorded.0.push((pid, started));
        }
    }
    assert_eq!(
        recorded.0.len(),
        2,
        "the fixture does not have a stale doorway with its server behind it: {:?}",
        recorded.0
    );

    let (ok, said) = fleet.bootstrap("bbbb222", 5);
    assert!(
        ok,
        "the install reported its own stale doorway instead of stopping it — the fix was one it \
         could prove was its own to make:\n{said}"
    );
    assert_eq!(
        fleet.answering().as_deref(),
        Some("bbbb222"),
        "the new build is not answering after the stale doorway was stopped:\n{said}"
    );
    for &(pid, started) in &recorded.0 {
        assert_ne!(
            started_at(pid),
            Some(started),
            "pid {pid} of the stale cockpit is still running:\n{said}"
        );
    }
    assert!(
        said.contains("stopping pid") && said.contains(&door.to_string()),
        "the install did not say what it stopped and why:\n{said}"
    );
    assert!(
        said.contains("answers as bbbb222"),
        "the install did not end by naming the build that answers:\n{said}"
    );
    assert_eq!(
        fleet.supervisors(),
        vec!["private/server.tmux"],
        "the fix did not leave exactly one supervisor:\n{said}"
    );
}

/// **A holder that is NOT provably this install's is left alone** — named, with the one command
/// that frees the port, and a sentence saying why the install did not run it itself. The holder is
/// a stale server from a DIFFERENT fleet root, which is the shape of the stranded fixture doorway
/// that took :7878 on the live fleet (SKEIN-1019): stopping it on a guess is the worse failure.
///
/// What would make it fail: judging a stranger to be ours — the install then stops it, which is
/// the first assertion; or trusting the file on disk, i.e. removing the closing check — the
/// install then reports success, which is the second.
#[test]
fn bootstrap_leaves_a_holder_that_is_not_its_own_and_names_the_command_that_frees_the_port() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);

    // Another fleet's server, from an older build, holding the port: its own fleet root, its own
    // volume, its own path — nothing about it names this install.
    let elsewhere = root.join("elsewhere");
    fs::create_dir_all(elsewhere.join("skein/private")).unwrap();
    fs::write(
        elsewhere.join("skein/private/api-token"),
        format!("{TOKEN}\n"),
    )
    .unwrap();
    let stale = elsewhere.join("stale-server");
    fs::write(&stale, SERVER.replace("@BUILD@", "0ld0000")).unwrap();
    let child = Command::new("python3")
        .arg(&stale)
        .env_clear()
        .env("PATH", fleet.path())
        .env("SKEIN_FLEET_ROOT", elsewhere.join("boxes"))
        .env("SKEIN_HOME", elsewhere.join("skein"))
        .env("STALE_PORT", fleet.port.to_string())
        .spawn()
        .expect("the stale server ran");
    struct Reap(std::process::Child);
    impl Drop for Reap {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let stranger = Reap(child);
    let pid = stranger.0.id();
    assert!(
        fleet.wait_answering("0ld0000"),
        "the stale server never answered — the fixture is wrong, not the install"
    );
    let started = started_at(pid).expect("the stale server is running");

    let (ok, said) = fleet.bootstrap("aaaa111", 3);
    assert_eq!(
        started_at(pid),
        Some(started),
        "the install stopped pid {pid}, a process from another fleet root that it could not prove \
         was its own:\n{said}"
    );
    assert!(
        !ok,
        "the install reported success while another fleet's older build answered on the \
         cockpit's port:\n{said}"
    );
    assert!(
        said.contains(&format!("    kill {pid}\n")),
        "the install did not give the one command that frees the port:\n{said}"
    );
    assert!(
        said.contains("did not stop") && said.contains("prove"),
        "the install did not say why it left the holder running:\n{said}"
    );
    assert!(
        said.contains("0ld0000") && said.contains(&format!("pid {pid}")),
        "the install did not say what answers and who holds the port:\n{said}"
    );
    assert!(
        !said.contains("answers as"),
        "the install claimed a build answered that did not:\n{said}"
    );
}

/// A doorway too old to reload: it ignores SIGUSR1, binds the port itself, stamps itself, and goes
/// on answering with the build it was started at. `@BUILD@` is that build.
fn deaf_doorway(build: &str) -> String {
    let deaf = SERVER.replace("@BUILD@", build).replace(
        "import http.server, json, os, socket\n",
        "import http.server, json, os, signal, socket, sys\n\
         signal.signal(signal.SIGUSR1, signal.SIG_IGN)\n\
         os.environ[\"STALE_PORT\"] = sys.argv[1]\n\
         open(sys.argv[3], \"w\").write(\"%d %s\\n\" % (os.getpid(), sys.argv[1]))\n",
    );
    assert!(
        deaf.contains("SIG_IGN"),
        "the stand-in server's imports changed, so the deaf doorway is not deaf"
    );
    deaf
}

/// **The reload did not take**: the supervisor on the cockpit's socket is the CURRENT one, and its
/// doorway ignored the SIGUSR1 and goes on serving the old build. This is the likeliest way a
/// real upgrade ends up here, and it is the one where fixing it ends the only supervisor there is
/// — so the install has to put one back, with `start-door.sh`, or it leaves the port unsupervised.
///
/// What would make it fail: dropping the step that puts the door back (the `has-session ||
/// start-door.sh` line). The stale doorway and its loop are still stopped, nothing replaces them,
/// nothing answers, and the install exits 1 — which is the first assertion.
#[test]
fn bootstrap_replaces_a_supervisor_whose_doorway_ignored_the_reload() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");

    // The current session, with a doorway in it that will not reload.
    fleet.retire(&fleet.new_sock());
    fs::write(fleet.doorway(), deaf_doorway("aaaa111")).unwrap();
    fleet.start_supervisor(&fleet.new_sock());
    assert!(
        fleet.wait_answering("aaaa111"),
        "the deaf doorway never served — the fixture is wrong, not the install"
    );
    let loop_pid: u32 = String::from_utf8_lossy(
        &Command::new("tmux")
            .args([
                "-S",
                &fleet.new_sock(),
                "list-panes",
                "-t",
                "skein-server",
                "-F",
                "#{pane_pid}",
            ])
            .output()
            .expect("tmux list-panes")
            .stdout,
    )
    .trim()
    .parse()
    .expect("the supervisor loop's pid");
    let door = fleet.door_pid().expect("the deaf doorway stamped");
    let mut recorded = Recorded(vec![]);
    for pid in [loop_pid, door] {
        if let Some(started) = started_at(pid) {
            recorded.0.push((pid, started));
        }
    }
    assert_eq!(
        recorded.0.len(),
        2,
        "the fixture does not have a live supervisor loop with a deaf doorway in it"
    );

    let (ok, said) = fleet.bootstrap("bbbb222", 5);
    assert!(
        ok,
        "the install stopped a doorway that ignored its reload, and the supervisor it stopped with \
         it was the only one — so nothing was put back behind the port:\n{said}"
    );
    assert_eq!(
        fleet.answering().as_deref(),
        Some("bbbb222"),
        "the new build is not answering after the deaf doorway was replaced:\n{said}"
    );
    assert_eq!(
        fleet.supervisors(),
        vec!["private/server.tmux"],
        "the install did not end with exactly one supervisor, on the cockpit's socket:\n{said}"
    );
    for &(pid, started) in &recorded.0 {
        assert_ne!(
            started_at(pid),
            Some(started),
            "pid {pid} of the stale supervisor is still running:\n{said}"
        );
    }
    assert!(
        said.contains("stopping pid") && said.contains(&door.to_string()),
        "the install did not say what it stopped and why:\n{said}"
    );
}

// ---- the Update button's own run: SKEIN-1031 and SKEIN-1032 ------------------------------------
//
// Everything above runs `bootstrap.sh` the way a person does, on stdin. The Update button does not:
// `update::start` hands `update::run_script` to a detached tmux pane, and those bytes are all of
// bootstrap wrapped in a subshell whose output goes to the log the pane tails, with a marker after.
// So these run THOSE bytes — the same call `update::launch` makes — rather than a copy of their
// shape, in the fixture fleet above. The one thing left out is the tmux detach, which is a
// launcher and not part of what the run does; in its place is a terminal of the run's own, because
// a prompt on a terminal nobody is watching is the failure SKEIN-1032 is about, and a test with no
// terminal cannot see one — git without a terminal fails at once, prompt setting or none.

/// Runs `argv` on a pseudo-terminal of its own, as a tmux pane would, and kills its whole process
/// group at the deadline. Prints `exit <status>` or `TIMEOUT`, then everything written to the
/// terminal — which is where a prompt goes, whatever the run's own output is redirected to.
const PTY_RUN: &str = r#"import os, pty, select, signal, sys, time
limit = float(sys.argv[1])
pid, fd = pty.fork()
if pid == 0:
    os.execvp(sys.argv[2], sys.argv[2:])
said, status, end = b"", None, time.time() + limit
while True:
    ready, _, _ = select.select([fd], [], [], 0.2)
    if ready:
        try:
            said += os.read(fd, 4096)
        except OSError:
            pass
    done, st = os.waitpid(pid, os.WNOHANG)
    if done:
        status = st
        break
    if time.time() > end:
        os.killpg(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
        break
print("exit %d" % os.waitstatus_to_exitcode(status) if status is not None else "TIMEOUT")
sys.stdout.write(said.decode(errors="replace"))
"#;

/// What one run of the Update button's script came to.
struct UpdateRun {
    /// It ended by itself before the deadline.
    finished: bool,
    /// Everything that reached its terminal — a prompt, if anything asked one.
    tty: String,
    /// The log the Update pane tails.
    log: String,
    /// The marker the pane stops at, when there is one.
    marker: Option<String>,
}

impl Install {
    /// Run the Update button's script — `skein::update::run_script`, exactly the bytes
    /// `update::launch` hands to tmux — at revision `rev`, on a terminal of its own, stopped at
    /// `limit`, with `env` added to the fixture's own. `under` is a command to run it beneath,
    /// standing in for whatever the pane's tmux server is.
    fn update_under(
        &self,
        rev: &str,
        limit: Duration,
        source_url: &str,
        env: &[(&str, String)],
        under: &[String],
    ) -> UpdateRun {
        fs::write(self.root.join("rev"), rev).unwrap();
        let log = self.home.join("update.log");
        let done = self.home.join("update.done");
        let _ = fs::remove_file(&done);
        fs::write(&log, "").unwrap();
        // The script reads these as it is assembled — `fleet::bootstrap_env` — so they are pinned
        // for exactly that call, and put back before anything runs.
        let script = {
            let mut pins = env_pins();
            pins.set("SKEIN_FLEET_ROOT", &self.fleet_root);
            pins.set("SKEIN_HOME", &self.home);
            pins.set("SKEIN_SERVER_PORT", self.port.to_string());
            pins.set("SKEIN_SOURCE_URL", source_url);
            pins.set("SKEIN_SOURCE_REF", "");
            skein::update::run_script(&log.to_string_lossy(), &done.to_string_lossy())
        };
        let at = self.root.join("update-run.sh");
        fs::write(&at, script).unwrap();
        let runner = self.root.join("pty-run.py");
        fs::write(&runner, PTY_RUN).unwrap();

        let mut argv: Vec<String> = under.to_vec();
        argv.extend([
            "python3".to_string(),
            runner.to_string_lossy().into_owned(),
            limit.as_secs().to_string(),
            "sh".to_string(),
            at.to_string_lossy().into_owned(),
        ]);
        let out = Command::new(&argv[0])
            .args(&argv[1..])
            .env_clear()
            .env("PATH", self.path())
            .env("HOME", self.root.join("container-home"))
            .env("SKEIN_MEMINFO", self.root.join("meminfo"))
            .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
            .output()
            .expect("the update's run started");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        let (head, tty) = said.split_once('\n').unwrap_or((&said, ""));
        UpdateRun {
            finished: head.starts_with("exit "),
            tty: tty.to_string(),
            log: fs::read_to_string(&log).unwrap_or_default(),
            marker: fs::read_to_string(&done).ok(),
        }
    }

    fn update(&self, rev: &str, limit: Duration, env: &[(&str, String)]) -> UpdateRun {
        self.update_under(rev, limit, "file:///nowhere", env, &[])
    }

    /// Swap the stub `git` for this machine's own, with a checkout whose `origin` is `origin` and
    /// skein's REAL credential helper configured the way a box's gitconfig configures it.
    ///
    /// The helper answers only for `https://github.com`, and this remote is `http://127.0.0.1`, so
    /// it is reached through a wrapper that re-addresses git's question to github.com and hands it
    /// to `src/git-credential-skein.sh` unchanged. The helper's lookup — which file, in what order —
    /// is therefore the real one, and nothing is ever sent to github.com: git's request goes to
    /// the address in `origin`, whatever the helper was told.
    fn with_real_git(&self, origin: &str) {
        self.use_real_git();
        let git = |args: &[&str]| {
            let ok = Command::new("git")
                .args(args)
                .env_clear()
                .env("PATH", self.path())
                .env("HOME", self.root.join("container-home"))
                .status()
                .is_ok_and(|s| s.success());
            assert!(ok, "git {args:?} failed in the fixture");
        };
        let src = self.fleet_root.join(".skein/src");
        fs::create_dir_all(&src).unwrap();
        git(&["init", "-q", &src.to_string_lossy()]);
        git(&[
            "-C",
            &src.to_string_lossy(),
            "remote",
            "add",
            "origin",
            origin,
        ]);
    }

    /// [`Install::with_real_git`] without the checkout: the stub `git` swapped for this machine's
    /// own and skein's real credential helper configured, so a run has to CLONE.
    fn use_real_git(&self) {
        fs::remove_file(self.root.join("bin/git")).expect("the stub git was there to remove");
        let helper_dir = self.root.join("helper");
        fs::create_dir_all(&helper_dir).unwrap();
        let wrapper = helper_dir.join("git-credential-skein");
        crate::common::write_executable(
            &wrapper,
            format!(
                "#!/bin/sh\n\
                 sed -e 's/^protocol=http$/protocol=https/' \
                 -e 's/^host=127\\.0\\.0\\.1:[0-9]*$/host=github.com/' \
                 | sh '{}' \"$@\"\n",
                concat!(env!("CARGO_MANIFEST_DIR"), "/src/git-credential-skein.sh")
            ),
        );
        fs::write(
            self.root.join("container-home/.gitconfig"),
            format!(
                "[credential]\n\thelper = {}\n\tuseHttpPath = true\n",
                wrapper.display()
            ),
        )
        .unwrap();
        fs::create_dir_all(self.root.join("tokens/read")).unwrap();
    }
}

/// A git remote that refuses everyone: every request is answered `401` with a Basic challenge, and
/// the `Authorization` header each one carried (or an empty string) is recorded.
fn refusing_remote() -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Write};
    let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = heard.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut auth = String::new();
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 0) {
                if line == "\r\n" {
                    break;
                }
                if let Some(v) = line.strip_prefix("Authorization: ") {
                    auth = v.trim().to_string();
                }
                line.clear();
            }
            seen.lock().unwrap().push(auth);
            let _ = reader.get_mut().write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"skein-test\"\r\n\
                  Content-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    (port, heard)
}

/// The fixture's size, stated: a fresh fleet records none until its first run passes the gate.
fn stated_size() -> Vec<(&'static str, String)> {
    vec![
        ("SKEIN_FLEET_MEMORY", "4g".to_string()),
        ("SKEIN_FLEET_CPUS", "2".to_string()),
    ]
}

/// The one line the log carries for a remote that wanted a login — the owner's sentence, verbatim
/// (SKEIN-1171), for the address that was being fetched.
fn refused_line(url: &str) -> String {
    format!(
        "skein: GitHub refused to let this sandbox fetch {url} without a login — the repository is \
         private, or the address is wrong"
    )
}

/// **The Update button's fetch, for a remote that wants a login, ends in seconds with the owner's
/// sentence in the pane's log — it does not sit at a password prompt nobody can see**
/// (SKEIN-1032, SKEIN-1171).
///
/// This is the path that stranded the owner on 2026-09-22 and again on 2026-09-26: GitHub refused
/// the fetch, and git printed `Username for 'https://github.com':` on the pane's terminal and
/// waited.
///
/// **What would make it fail:** removing `export GIT_TERMINAL_PROMPT=0` from bootstrap.sh. git then
/// prompts on the run's terminal, the runner kills it at the deadline, and the first assertion
/// fails by name with the prompt quoted — bounded, so the suite does not hang with it. Dropping the
/// sentence from remote_git fails the log assertion; dropping its `exit 1` the marker assertion.
#[test]
fn the_updates_fetch_for_a_remote_that_wants_a_login_fails_fast_instead_of_prompting() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (port, heard) = refusing_remote();
    let origin = format!("http://127.0.0.1:{port}/skein-test-owner/thing.git");
    fleet.with_real_git(&origin);
    let tokens = root.join("tokens");
    let mut env = stated_size();
    env.push(("SKEIN_GIT_TOKENS", tokens.to_string_lossy().into_owned()));

    let limit = Duration::from_secs(30);
    let ran = fleet.update("bbbb222", limit, &env);
    assert!(
        ran.finished,
        "the Update button's run was still going after {limit:?} — git is waiting at a prompt on a \
         terminal nobody can see, which is the 37-minute hang of SKEIN-1032. The terminal says:\n{}\n\
         and the log:\n{}",
        ran.tty, ran.log
    );
    assert!(
        !heard.lock().unwrap().is_empty(),
        "the refusing remote was never asked — the fixture is wrong, not the update:\n{}",
        ran.log
    );
    assert!(
        !ran.tty.contains("Username for"),
        "the run asked for a username on its terminal:\n{}",
        ran.tty
    );
    assert_eq!(
        ran.marker.as_deref(),
        Some("1"),
        "the run did not end as a failed update, so the pane would not show it finished:\n{}",
        ran.log
    );
    assert!(
        ran.log.lines().any(|l| l == refused_line(&origin)),
        "the pane's log does not carry the owner's sentence for {origin}:\n{}",
        ran.log
    );
}

/// **The fetch sends no credential, even when skein's helper has one to give** (SKEIN-1171).
///
/// A token sits in `read/<owner>`, the file a host places for a box, and skein's real credential
/// helper is configured to hand it out. The remote records the `Authorization` header of every
/// request, so this asserts what went on the wire rather than what the log says.
///
/// **What would make it fail:** dropping `-c credential.helper=` from remote_git. The helper then
/// answers, the remote hears `Basic …` for the stored token and the first assertion fails with it;
/// git ends in "Authentication failed", so the sentence assertion fails too.
#[test]
fn the_updates_fetch_sends_no_stored_token_even_when_a_helper_has_one() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (port, heard) = refusing_remote();
    let origin = format!("http://127.0.0.1:{port}/skein-test-owner/thing.git");
    fleet.with_real_git(&origin);
    let tokens = root.join("tokens");
    fs::write(
        tokens.join("read/skein-test-owner"),
        "skein-test-stored-token\n",
    )
    .unwrap();
    let mut env = stated_size();
    env.push(("SKEIN_GIT_TOKENS", tokens.to_string_lossy().into_owned()));

    let limit = Duration::from_secs(30);
    let ran = fleet.update("bbbb222", limit, &env);
    assert!(
        ran.finished,
        "the Update button's run was still going after {limit:?}; its terminal says:\n{}\nand the \
         log:\n{}",
        ran.tty, ran.log
    );
    let said = heard.lock().unwrap().clone();
    assert!(
        !said.is_empty() && said.iter().all(|a| a.is_empty()),
        "the fetch presented a credential to the remote (or never asked it): {said:?}\n{}",
        ran.log
    );
    assert!(
        ran.log.lines().any(|l| l == refused_line(&origin)),
        "the pane's log does not carry the owner's sentence for {origin}:\n{}",
        ran.log
    );
    assert!(
        !ran.log.contains("skein-test-stored-token"),
        "the log printed the token itself:\n{}",
        ran.log
    );
}

/// **A first install's clone, refused a login, names the address it was given** (SKEIN-1171).
///
/// **The page compares and Update fetches one address and branch, across a sandbox restart**
/// (SKEIN-2077): an install given a fork and a branch, then a server and an Update whose environment
/// carries neither, as after a restart, and then an install given another branch of another address.
///
/// **What would make it fail:** the page's address or branch read from the environment or the default
/// rather than what was built; bootstrap fetching the old `origin` when it is given another address,
/// or not recording the branch, or stopping for a lock that nobody holds.
#[test]
fn the_page_and_update_use_the_address_and_branch_last_built() {
    let _env = env_lock();
    let root = scratch();
    let fleet = Install::new(&root);
    fleet.use_real_git();
    let git = |dir: &Path, args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .env_clear()
            .env("PATH", fleet.path())
            .env("HOME", &root)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    // Two repositories, each with a default branch and another one step on.
    let source = |name: &str| {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "trunk"]);
        fs::write(dir.join(".gitignore"), "target\n").unwrap();
        git(&dir, &["add", ".gitignore"]);
        git(&dir, &["commit", "-qm", name]);
        git(&dir, &["checkout", "-qb", "next"]);
        git(&dir, &["commit", "-q", "--allow-empty", "-m", "next"]);
        git(&dir, &["checkout", "-q", "trunk"]);
        (
            format!("file://{}", dir.display()),
            git(&dir, &["rev-parse", "trunk"]),
            git(&dir, &["rev-parse", "next"]),
        )
    };
    let (fork, fork_trunk, fork_next) = source("fork");
    let (other, _, other_next) = source("other");

    // Bootstrap as far as the build, with only these two of its variables: `None` is unset.
    let install = |url: Option<&str>, reference: Option<&str>| {
        let script = fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/bootstrap.sh"));
        let mut run = Command::new("bash");
        run.stdin(script.expect("bootstrap.sh"))
            .env_clear()
            .env("PATH", fleet.path())
            .env("HOME", fleet.root.join("container-home"))
            .env("SKEIN_FLEET_ROOT", &fleet.fleet_root)
            .env("SKEIN_HOME", &fleet.home)
            .env("SKEIN_MEMINFO", fleet.root.join("meminfo"))
            .env("SKEIN_FLEET_MEMORY", "4g")
            .env("SKEIN_FLEET_CPUS", "2")
            .env("SKEIN_CLI_LINK_DIR", fleet.cli_bin())
            .env("SKEIN_BOOTSTRAP_STOP_AFTER", "build");
        if let Some(url) = url {
            run.env("SKEIN_SOURCE_URL", url);
        }
        if let Some(reference) = reference {
            run.env("SKEIN_SOURCE_REF", reference);
        }
        let out = run.output().expect("bootstrap.sh ran");
        assert!(
            out.status.success(),
            "the install failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        git(&fleet.fleet_root.join(".skein/src"), &["rev-parse", "HEAD"])
    };
    // What the page compares with, in a server whose environment names neither.
    let page = || {
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &fleet.fleet_root);
        pins.unset("SKEIN_SOURCE_URL");
        pins.unset("SKEIN_SOURCE_REF");
        (
            skein::fleet::skein_source_url(),
            skein::fleet::skein_source_ref(),
        )
    };

    assert_eq!(install(Some(&fork), Some("next")), fork_next);
    assert_eq!(
        page(),
        (fork.clone(), "next".to_string()),
        "the page compares with something else than the install built"
    );
    // Update passes both on, as the page has them, and a run by hand names neither. One that was
    // killed leaves git's locks behind, which do not stop the next (SKEIN-2165).
    let (url, reference) = page();
    for lock in ["index.lock", "shallow.lock"] {
        fs::write(fleet.fleet_root.join(".skein/src/.git").join(lock), "").unwrap();
    }
    assert_eq!(install(Some(&url), Some(&reference)), fork_next);
    assert_eq!(install(None, None), fork_next);

    // Another address given to an installed skein is the one fetched, and the page follows.
    assert_eq!(install(Some(&other), None), other_next);
    assert_eq!(page(), (other.clone(), "next".to_string()));
    // The remote's default is a choice too, and is kept.
    assert_eq!(install(Some(&fork), Some("")), fork_trunk);
    assert_eq!(page(), (fork, String::new()));
}

/// With no checkout yet, bootstrap clones `$SKEIN_SOURCE_URL` rather than fetching `origin`, and
/// the sentence names that address.
///
/// **What would make it fail:** calling the clone as a bare `git clone` rather than through
/// remote_git — the run then carries on past the failed clone, and the marker assertion fails
/// before the sentence one could; passing remote_git anything but `$url` fails the sentence.
#[test]
fn the_updates_clone_of_a_remote_that_wants_a_login_names_the_address_it_was_given() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (port, heard) = refusing_remote();
    fleet.use_real_git();
    let url = format!("http://127.0.0.1:{port}/skein-test-owner/fork.git");
    let env = stated_size();

    let limit = Duration::from_secs(30);
    let ran = fleet.update_under("bbbb222", limit, &url, &env, &[]);
    assert!(
        ran.finished && !heard.lock().unwrap().is_empty(),
        "the clone did not end by itself within {limit:?}, or never asked the remote; its \
         terminal says:\n{}\nand the log:\n{}",
        ran.tty,
        ran.log
    );
    assert!(
        ran.log.contains(&format!("cloning {url}")),
        "the run fetched instead of cloning — the fixture left a checkout behind:\n{}",
        ran.log
    );
    assert_eq!(ran.marker.as_deref(), Some("1"), "{}", ran.log);
    assert!(
        ran.log.lines().any(|l| l == refused_line(&url)),
        "the pane's log does not carry the owner's sentence for {url}:\n{}",
        ran.log
    );
}

/// **A failure that is not a login keeps git's own words, and gets no sentence it did not earn**
/// (SKEIN-1171).
///
/// A remote that is not there at all — nothing listening on the port — fails the fetch in git's
/// words ("Failed to connect"), and the log must not say GitHub refused a login.
///
/// **The port refuses for the whole test** ([`common::refusing`], SKEIN-1963). It was a number
/// bound and let go, which another test's server could take before git connected: git then heard
/// an answer, not a refusal, and "Failed to connect" was never written.
///
/// A refused connection is a failure of the network, which bootstrap.sh's source_git tries 3
/// times, pausing as long as the stall bound and then twice that (SKEIN-2034), so the bound is 3 s
/// here: the run ends in seconds rather than the three minutes the real bound would give it.
///
/// **What would make it fail:** printing the sentence for every failure of remote_git (or matching
/// on anything git says after "fatal:"); the second assertion then fails.
#[test]
fn the_updates_fetch_that_fails_for_another_reason_keeps_gits_own_error() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let nothing = refusing();
    let origin = format!(
        "http://127.0.0.1:{}/skein-test-owner/thing.git",
        nothing.port
    );
    fleet.with_real_git(&origin);
    let mut env = stated_size();
    env.push(("SKEIN_NET_STALL_SECS", "3".to_string()));

    let limit = Duration::from_secs(30);
    let ran = fleet.update("bbbb222", limit, &env);
    assert!(
        ran.finished && ran.marker.as_deref() == Some("1"),
        "a fetch from nothing did not end as a failed update within {limit:?}:\n{}",
        ran.log
    );
    assert!(
        ran.log.contains("Failed to connect") && !ran.log.contains("without a login"),
        "the log does not keep git's own error, or blames a login for it:\n{}",
        ran.log
    );
}

/// A git remote that accepts every connection and never says a word: no status line, no headers,
/// no close. Each connection is held open for the life of the test process, because a remote that
/// hung up would be a different failure — git reports a closed connection at once. Returns the
/// port and how many connections it has accepted.
fn silent_remote() -> (u16, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    let accepted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = accepted.clone();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming().flatten() {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            held.push(stream);
        }
    });
    (port, accepted)
}

/// **A fetch against a remote that accepts and never answers ends within a bound, and the log says
/// why** (SKEIN-1037).
///
/// Before this, git had no low-speed limit, so the Update button's fetch against such a remote sat
/// at "fetching" for as long as the connection stayed open — the pane said "updating…" and the
/// button stayed disabled until somebody found the tmux session. `SKEIN_NET_STALL_SECS=3` shortens
/// bootstrap's bound so the suite does not wait out the real minute; it is a skein variable that
/// only bootstrap.sh reads, so git is bounded here only if bootstrap passes the bound on. The fetch
/// is tried 3 times, 3 and then 6 s apart (bootstrap.sh's source_git, SKEIN-2034), so the run ends
/// in about 18 s and the remote has been asked 3 times.
///
/// **What would make each assertion fail:** deleting `export GIT_HTTP_LOW_SPEED_TIME` (or `_LIMIT`)
/// from bootstrap.sh leaves git waiting on the silent socket, the runner kills it at the deadline,
/// and the first assertion fails with `finished` false. source_git trying once (`net_tries_left=0`)
/// fails the count. Deleting the `"Operation too slow"` arm of bootstrap.sh's remote_git leaves
/// git's line alone in the log with no word of what it means or what to do, and the log assertion
/// fails.
#[test]
fn the_updates_fetch_from_a_remote_that_never_answers_ends_with_the_reason_in_the_log() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (port, accepted) = silent_remote();
    fleet.with_real_git(&format!(
        "http://127.0.0.1:{port}/skein-test-owner/thing.git"
    ));
    let mut env = stated_size();
    env.push(("SKEIN_NET_STALL_SECS", "3".to_string()));

    let limit = Duration::from_secs(30);
    let ran = fleet.update("bbbb222", limit, &env);
    assert!(
        ran.finished,
        "the Update button's fetch was still waiting on a remote that never answers after \
         {limit:?} — the pane would say \"updating…\" for as long as the connection stayed open. \
         The log:\n{}",
        ran.log
    );
    let asked = accepted.load(std::sync::atomic::Ordering::SeqCst);
    assert!(
        asked > 0,
        "the silent remote was never connected to, so nothing here waited on it — the fixture is \
         wrong, not the update:\n{}",
        ran.log
    );
    assert!(
        asked >= 3 && ran.log.contains("waiting 6 s before trying again"),
        "the fetch asked the silent remote {asked} time(s), not 3 with growing pauses between, so \
         one silence ends an update a try later could have finished:\n{}",
        ran.log
    );
    assert_eq!(
        ran.marker.as_deref(),
        Some("1"),
        "a fetch that gave up did not end the run as a failed update:\n{}",
        ran.log
    );
    assert!(
        ran.log.contains("Operation too slow")
            && ran
                .log
                .contains("stopped answering while the update was fetching skein-test-owner/thing")
            && ran.log.contains("press Update skein again"),
        "the pane's log does not carry git's reason, what it means in the owner's terms, and \
         what to do next:\n{}",
        ran.log
    );
}

/// **The toolchain rustup downloads during an install ends within a bound when its server stops
/// answering, and the log says why** (SKEIN-1090).
///
/// SKEIN-1037 bounded the curl that fetches the installer; the toolchain that installer then fetches
/// is rustup's own downloader, which bootstrap did not bound, so rustup's default of 180 seconds a
/// read — per attempt — was the only thing between a stalled mirror and an Update pane that says
/// "updating…". This runs the REAL rustup, as `rustup-init`, from bootstrap's own install block: the
/// stub `curl` answers sh.rustup.rs with a script that execs it with bootstrap's arguments, and
/// `RUSTUP_DIST_SERVER` is a local listener that accepts and never answers, so nothing leaves this
/// machine. `RUSTUP_USE_CURL=1` rides in the ambient environment because rustup's curl backend reads
/// the timeout as a connect timeout only, and that listener has already accepted.
///
/// **What would make each assertion fail:** deleting `export RUSTUP_DOWNLOAD_TIMEOUT` from
/// bootstrap.sh leaves rustup waiting out its own 180 seconds, the runner kills it at the deadline,
/// and the first assertion fails with `finished` false; so does deleting `unset RUSTUP_USE_CURL`,
/// which leaves the curl backend waiting with no read bound at all. Putting the install line back
/// to a bare pipeline under `set -e` ends the run with rustup's line as the last word, and the log
/// assertion fails.
#[test]
fn the_toolchain_download_from_a_server_that_never_answers_ends_with_the_reason_in_the_log() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    if !have("rustup") {
        skip("this machine has no rustup, so there is no real toolchain download to bound");
        return;
    }
    let rustup = Command::new("sh")
        .args(["-c", "command -v rustup"])
        .output()
        .expect("sh ran");
    let rustup = PathBuf::from(String::from_utf8_lossy(&rustup.stdout).trim());
    let root = scratch();
    let fleet = Install::new(&root);
    let bin = root.join("bin");
    // `rustup-init` is rustup itself, told by its own name which of the two it is.
    std::os::unix::fs::symlink(&rustup, bin.join("rustup-init")).unwrap();
    let stub = |name: &str, body: &str| {
        let at = bin.join(name);
        crate::common::write_executable(&at, format!("#!/bin/sh\n{body}\n"));
    };
    // No cargo that runs, so bootstrap goes to install one; and the installer it downloads is a
    // one-line script that hands bootstrap's own arguments to the real rustup.
    stub("cargo", "exit 1");
    stub(
        "curl",
        "case \"$*\" in *sh.rustup.rs*) echo 'exec rustup-init \"$@\"' ;; esac\nexit 0",
    );
    let (port, accepted) = silent_remote();
    let mut env = stated_size();
    env.push(("SKEIN_NET_STALL_SECS", "3".to_string()));
    env.push(("RUSTUP_DIST_SERVER", format!("http://127.0.0.1:{port}")));
    env.push((
        "RUSTUP_UPDATE_ROOT",
        format!("http://127.0.0.1:{port}/rustup"),
    ));
    env.push(("RUSTUP_USE_CURL", "1".to_string()));

    let limit = Duration::from_secs(60);
    let ran = fleet.update("bbbb222", limit, &env);
    assert!(
        ran.finished,
        "the install's toolchain download was still waiting on a server that never answers after \
         {limit:?} — the pane would say \"updating…\" for as long as rustup kept waiting. The \
         log:\n{}",
        ran.log
    );
    assert!(
        accepted.load(std::sync::atomic::Ordering::SeqCst) > 0,
        "the silent server was never connected to, so nothing here waited on it — the fixture is \
         wrong, not the install:\n{}",
        ran.log
    );
    assert_eq!(
        ran.marker.as_deref(),
        Some("1"),
        "a toolchain download that gave up did not end the run as a failed update:\n{}",
        ran.log
    );
    assert!(
        ran.log.contains("operation timed out")
            && ran
                .log
                .contains("rustup could not download the Rust toolchain")
            && ran.log.contains("press Update skein again"),
        "the pane's log does not carry rustup's reason, what it means in the owner's terms, and \
         what to do next:\n{}",
        ran.log
    );
}

/// **The Update button ends the way bootstrap does: with the new build answering, even over a
/// doorway that ignored the reload** (SKEIN-1031).
///
/// The same fixture as `bootstrap_replaces_a_supervisor_whose_doorway_ignored_the_reload` — the
/// current supervisor, with a doorway in it that will not reload — driven through the button's own
/// script instead of a hand run. The button used to send a bare `kill -USR1` after the marker and
/// trust it, so here it left the old build serving, said nothing, and marked the update a success.
///
/// **What would make it fail:** skipping the closing check on the button's path — for instance
/// `[ "$from" = update ] && exit 0` just before it in bootstrap.sh, or the update running bootstrap
/// under `SKEIN_BOOTSTRAP_STOP_AFTER=build` again. The deaf doorway then goes on answering
/// `aaaa111`, which the answering assertion names.
#[test]
fn the_update_button_ends_with_the_new_build_answering_over_a_doorway_that_ignored_the_reload() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");

    fleet.retire(&fleet.new_sock());
    fs::write(fleet.doorway(), deaf_doorway("aaaa111")).unwrap();
    fleet.start_supervisor(&fleet.new_sock());
    assert!(
        fleet.wait_answering("aaaa111"),
        "the deaf doorway never served — the fixture is wrong, not the update"
    );
    let loop_pid: u32 = String::from_utf8_lossy(
        &Command::new("tmux")
            .args([
                "-S",
                &fleet.new_sock(),
                "list-panes",
                "-t",
                "skein-server",
                "-F",
                "#{pane_pid}",
            ])
            .output()
            .expect("tmux list-panes")
            .stdout,
    )
    .trim()
    .parse()
    .expect("the supervisor loop's pid");
    let door = fleet.door_pid().expect("the deaf doorway stamped");
    let mut recorded = Recorded(vec![]);
    for pid in [loop_pid, door] {
        if let Some(started) = started_at(pid) {
            recorded.0.push((pid, started));
        }
    }
    assert_eq!(
        recorded.0.len(),
        2,
        "the fixture does not have a live supervisor loop with a deaf doorway in it"
    );

    let limit = Duration::from_secs(90);
    let ran = fleet.update(
        "bbbb222",
        limit,
        &[("SKEIN_BOOTSTRAP_ANSWER_WAIT", "5".to_string())],
    );
    assert!(
        ran.finished,
        "the Update button's run did not end within {limit:?}:\n{}",
        ran.log
    );
    assert_eq!(
        fleet.answering().as_deref(),
        Some("bbbb222"),
        "after the Update button's run the cockpit still answers as the old build — the button \
         trusted a reload the doorway ignored, and checked nothing:\n{}",
        ran.log
    );
    assert_eq!(
        ran.marker.as_deref(),
        Some("0"),
        "the new build answers but the run did not record a success, so the pane would say the \
         update failed:\n{}",
        ran.log
    );
    assert!(
        ran.log.contains("stopping pid") && ran.log.contains(&door.to_string()),
        "the pane's log does not say what the update stopped and why:\n{}",
        ran.log
    );
    assert!(
        ran.log.contains("answers as bbbb222"),
        "the pane's log does not end by naming the build that answers:\n{}",
        ran.log
    );
    assert!(
        !ran.log.contains("sbx ports"),
        "the button's log carries the first-install epilogue, which is for a person at a shell:\n{}",
        ran.log
    );
    assert_eq!(
        fleet.supervisors(),
        vec!["private/server.tmux"],
        "the update did not end with exactly one supervisor, on the cockpit's socket:\n{}",
        ran.log
    );
    for &(pid, started) in &recorded.0 {
        assert_ne!(
            started_at(pid),
            Some(started),
            "pid {pid} of the stale supervisor is still running:\n{}",
            ran.log
        );
    }
}

impl Install {
    /// The version the next update fetches cannot be built without the command `new-linker`, which
    /// its own bootstrap.sh installs and the running one has never heard of. `sudo` is what the
    /// fixture's `sudo` does for `apt-get install`, with the packages in `$*`.
    fn fetched_version_needs_a_new_package(&self, sudo: &str) {
        let ours = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/bootstrap.sh"));
        let ours = ours.expect("bootstrap.sh");
        let theirs = ours.replace(
            "\nbuilds='cc:build-essential git:git'\n",
            "\nbuilds='cc:build-essential git:git new-linker:new-linker-pkg'\n",
        );
        assert_ne!(ours, theirs, "bootstrap.sh's list of packages moved");
        fs::write(self.root.join("fetched-bootstrap.sh"), theirs).unwrap();

        let cargo = self.root.join("bin/cargo");
        let builds = fs::read_to_string(&cargo).unwrap();
        if !builds.contains("new-linker") {
            let needs = "#!/bin/sh\ncase \"$*\" in *build*) command -v new-linker >/dev/null || \
                         { echo 'error: linker new-linker not found' >&2; exit 101; } ;; esac\n";
            crate::common::write_executable(&cargo, builds.replacen("#!/bin/sh\n", needs, 1));
        }
        crate::common::write_executable(
            self.root.join("bin/sudo"),
            format!("#!/bin/sh\ncase \"$*\" in *'apt-get install'*) {sudo} ;; esac\nexit 1\n"),
        );
    }
}

/// **The Update button installs what the NEW version needs to be built** (SKEIN-2147), though the
/// script it starts is the running version's, whose list has not got it.
///
/// **What would make it fail:** taking the hand-over to the fetched bootstrap.sh out of
/// bootstrap.sh. The build then stops on the missing linker and the old build goes on answering.
#[test]
fn the_update_button_installs_a_package_only_the_new_version_asks_for() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");

    let tool = root.join("bin/new-linker");
    fleet.fetched_version_needs_a_new_package(&format!(
        "case \"$*\" in *new-linker-pkg*) printf '#!/bin/sh\\n' > '{0}'; chmod 755 '{0}'; exit 0 ;; esac",
        tool.display()
    ));
    let ran = fleet.update("bbbb222", Duration::from_secs(90), &[]);
    assert!(ran.finished, "the update did not end:\n{}", ran.log);
    assert_eq!(
        fleet.answering().as_deref(),
        Some("bbbb222"),
        "a version that needs one more package cannot be reached from the button:\n{}",
        ran.log
    );
    assert_eq!(ran.marker.as_deref(), Some("0"), "{}", ran.log);
    assert!(tool.exists());
}

/// **A package the new version needs and cannot have leaves the running skein as it was, and the
/// log says why, that nothing changed, and what to do** (SKEIN-2147): no network, no such package,
/// no rights.
///
/// **What would make it fail:** the fetched script's packages not in the check that ends the run
/// (the build is started and only cargo's words are left), or that check no longer saying what
/// stays and what to do.
#[test]
fn an_update_that_cannot_install_a_package_leaves_the_running_build() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");
    let before = fleet.link("current");

    for why in [
        "E: Could not resolve 'deb.debian.org'",
        "E: Unable to locate package new-linker-pkg",
        "sudo: a password is required",
    ] {
        fleet.fetched_version_needs_a_new_package(&format!("echo \"{why}\" >&2"));
        let ran = fleet.update("bbbb222", Duration::from_secs(90), &[]);
        assert!(ran.finished, "the update did not end:\n{}", ran.log);
        assert_eq!(ran.marker.as_deref(), Some("1"), "{}", ran.log);
        for said in [
            why,
            "missing new-linker and apt could not install it",
            "the skein that is running stays as it is",
            "sudo apt-get install -y new-linker-pkg",
            "press Update skein again",
        ] {
            assert!(ran.log.contains(said), "no {said:?} in:\n{}", ran.log);
        }
        assert_eq!(fleet.link("current"), before, "{}", ran.log);
        assert_eq!(fleet.answering().as_deref(), Some("aaaa111"), "{}", ran.log);
    }
}

/// **An update that cannot fit says so before it builds, and one that can is built** (SKEIN-2151).
///
/// **What would make it fail:** no look at the disk before the build (the first install and the first
/// update go through); a first build asked for as little as one over the last; or an update asked for
/// more than it takes, which is 116 MiB and two programs of 38 together.
#[test]
fn a_build_that_cannot_fit_is_said_before_it_starts() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let free = |mib: u64| {
        crate::common::write_executable(
            root.join("bin/df"),
            format!(
                "#!/bin/sh\necho Filesystem 1024-blocks Used Available Capacity Mounted on\n\
                 echo /dev/vda 9000000 0 {} 1% /\n",
                mib * 1024
            ),
        );
    };
    let built = fleet.fleet_root.join(".skein/src/target/release");

    free(500);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(!ok, "a first build was started with 500 MiB:\n{said}");
    assert!(
        said.contains("needs 700 MiB of free disk, and this sandbox has 500 MiB"),
        "{said}"
    );
    // The words a VM's first install knows a full disk by, and answers with the resize to run.
    assert!(said.contains("No space left on device"), "{said}");
    assert!(!built.exists(), "{said}");
    free(800);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");
    fs::create_dir_all(built.join("deps")).unwrap();

    free(150);
    let ran = fleet.update("bbbb222", Duration::from_secs(90), &[]);
    assert_eq!(ran.marker.as_deref(), Some("1"), "{}", ran.log);
    for said in [
        "needs 200 MiB of free disk, and this sandbox has 150 MiB",
        "the skein that is running stays as it is",
        "press Update skein again",
    ] {
        assert!(ran.log.contains(said), "no {said:?} in:\n{}", ran.log);
    }
    assert!(!ran.log.contains("building skein"), "{}", ran.log);
    assert_eq!(fleet.answering().as_deref(), Some("aaaa111"));

    free(250);
    let ran = fleet.update("bbbb222", Duration::from_secs(90), &[]);
    assert_eq!(ran.marker.as_deref(), Some("0"), "{}", ran.log);
    assert_eq!(fleet.answering().as_deref(), Some("bbbb222"));
}

/// Holds the cockpit's port as an old build, with this fleet's volume in its environment — both
/// halves of what bootstrap calls "provably ours" — and runs the update BENEATH itself, as the
/// tmux server hosting the Update pane does when the cockpit's own server started it and it
/// inherited the listening socket. Writes `survived <status>` when the run below it ends.
const HOLDING_PARENT: &str = r#"import http.server, json, os, subprocess, sys, threading
class Old(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = json.dumps({"build": "0ld0000"}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *args):
        pass
held = http.server.HTTPServer(("", int(os.environ["STALE_PORT"])), Old)
threading.Thread(target=held.serve_forever, daemon=True).start()
status = subprocess.call(sys.argv[2:])
open(sys.argv[1], "w").write("survived %d\n" % status)
"#;

/// **The closing check never stops the process the update is running under**, however much it
/// looks like this install's own stale cockpit.
///
/// Now that the Update button runs bootstrap's fix, the fix can meet its own ancestry: skein-server
/// hands its children the listening socket (its descriptor 3 is not close-on-exec), so a tmux
/// server it started holds :port with this install's `SKEIN_HOME` in its environment — and the
/// Update pane runs inside that tmux server. Stopping it would end the update with no status
/// recorded, the stranded pane of SKEIN-1032 by another road.
///
/// **What would make it fail:** bootstrap.sh's stoppable without its is_ancestor half. The fix then TERMs the
/// parent, which never writes `survived`, and the first assertion names that.
#[test]
fn the_closing_check_never_stops_the_process_the_update_is_running_under() {
    let _env = env_lock();
    if cannot_hold_a_door() {
        return;
    }
    let root = scratch();
    let fleet = Install::new(&root);
    let (ok, said) = fleet.bootstrap("aaaa111", 20);
    assert!(ok, "the first install did not succeed:\n{said}");
    fleet.retire(&fleet.new_sock());

    let parent = root.join("holding-parent.py");
    fs::write(&parent, HOLDING_PARENT).unwrap();
    let survived = root.join("survived");
    let ran = fleet.update_under(
        "bbbb222",
        Duration::from_secs(60),
        "file:///nowhere",
        &[
            ("SKEIN_BOOTSTRAP_ANSWER_WAIT", "3".to_string()),
            ("STALE_PORT", fleet.port.to_string()),
            ("SKEIN_HOME", fleet.home.to_string_lossy().into_owned()),
        ],
        &[
            "python3".to_string(),
            parent.to_string_lossy().into_owned(),
            survived.to_string_lossy().into_owned(),
        ],
    );
    assert!(
        fs::read_to_string(&survived).is_ok_and(|s| s.starts_with("survived")),
        "the update stopped the process it was running under — the Update pane's own tmux server, \
         in a real fleet — so the run ended without recording how:\n{}",
        ran.log
    );
    assert!(
        ran.finished,
        "the Update button's run did not end:\n{}",
        ran.log
    );
    assert_eq!(
        ran.marker.as_deref(),
        Some("1"),
        "the old build still answers, and the run did not say the update failed:\n{}",
        ran.log
    );
    assert!(
        ran.log
            .contains("is the process this update is running under"),
        "the log does not say why the holder of the port was left running:\n{}",
        ran.log
    );
}

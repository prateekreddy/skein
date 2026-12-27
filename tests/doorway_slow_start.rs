//! The real doorway (`src/server-doorway.py`) over a build that has just been installed and is slow to
//! start, or never does, and the build before it (SKEIN-2165): which it waits for, which it gives up,
//! and that it goes on trying by itself. The servers behind it are stand-ins that do as a file says.
//!
//! Linux only, as the doorway is.
#![cfg(target_os = "linux")]

mod common;

use common::Scratch;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// `<home>/<its build>` says what it does, a word and seconds at a time: `step N` it says that it is
/// starting, `long N` that this step has taken too long as well, and `silent N` it takes connections and
/// says nothing. Then it works, unless the last word is `dies`. Each start is a line in `<home>/starts`.
const SERVER: &str = r#"#!/usr/bin/env python3
import json, os, socket, sys, time
home = os.environ["SKEIN_HOME"]
name = os.path.basename(os.path.dirname(os.path.realpath(__file__)))
with open(home + "/starts", "a") as f:
    f.write(name + "\n")
door = socket.socket(fileno=3)
def say(status, head, body, until=None):
    while until is None or time.monotonic() < until:
        door.settimeout(None if until is None else max(0.01, until - time.monotonic()))
        try:
            s, _ = door.accept()
        except OSError:
            continue
        s.settimeout(2)
        try:
            s.recv(65536)
            if status:
                s.sendall(("HTTP/1.1 %s\r\n%sConnection: close\r\nContent-Length: %d\r\n\r\n%s" % (status, head, len(body), body)).encode())
        except OSError:
            pass
        s.close()
words = open(home + "/" + name).read().split()
while words:
    what = words.pop(0)
    if what == "dies":
        sys.exit(3)
    until = time.monotonic() + float(words.pop(0))
    if what == "silent":
        time.sleep(until - time.monotonic())
        continue
    said = {"error": "skein is starting. It is mending.", "starting": True}
    if what == "long":
        said["slow"] = True
    say("503 X", "x-skein-starting: 1\r\n", json.dumps(said), until)
say("200 OK", "", json.dumps({"build": name}))
"#;

struct Door {
    home: Scratch,
    port: common::FixturePort,
    doorway: Child,
}

impl Drop for Door {
    fn drop(&mut self) {
        // Its server dies with it (`die_with_parent`).
        let _ = self.doorway.kill();
        let _ = self.doorway.wait();
    }
}

impl Door {
    /// A doorway over the build `new`, just installed, and `old`, which has answered before, each
    /// doing as said.
    fn open(name: &str, new: &str, old: &str, env: &[(&str, &str)]) -> Door {
        let home = Scratch::temp(name);
        let dot = home.join("fleet/.skein");
        for (build, does) in [("new", new), ("old", old)] {
            let dir = dot.join("releases").join(build);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("build"), format!("{build}1111\n")).unwrap();
            common::write_executable(dir.join("skein-server"), SERVER);
            fs::write(home.join(build), does).unwrap();
        }
        fs::write(dot.join("releases/old/answered"), "").unwrap();
        symlink("releases/new", dot.join("current")).unwrap();
        symlink("releases/old", dot.join("previous")).unwrap();
        symlink("current/skein-server", dot.join("skein-server")).unwrap();
        let script = dot.join("server-doorway.py");
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/src/server-doorway.py");
        fs::copy(source, &script).unwrap();
        let port = common::fixture_port();
        let said = fs::File::create(home.join("said")).unwrap();
        let doorway = Command::new("python3")
            .arg(&script)
            .arg(port.port.to_string())
            .arg(dot.join("skein-server"))
            .arg(dot.join("server.door"))
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", home.join("fleet"))
            .env("SKEIN_DOORWAY_ANSWER_SECONDS", "3")
            .env("SKEIN_DOORWAY_STEP_SECONDS", "4")
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(said)
            .spawn()
            .unwrap();
        Door {
            home,
            port,
            doorway,
        }
    }

    fn until(&self, what: &str, secs: u64, mut is: impl FnMut() -> bool) {
        let start = Instant::now();
        while !is() {
            assert!(
                start.elapsed() < Duration::from_secs(secs),
                "not within {secs} s: {what}; the doorway said:\n{}",
                self.said()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The build that works, or `None` while none does.
    fn serving(&self) -> Option<String> {
        let mut s = TcpStream::connect(("127.0.0.1", self.port.port)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write!(s, "GET /api/health HTTP/1.0\r\n\r\n").ok()?;
        let mut raw = String::new();
        s.read_to_string(&mut raw).ok()?;
        let said: serde_json::Value = serde_json::from_str(raw.split_once("\r\n\r\n")?.1).ok()?;
        said["build"].as_str().map(str::to_string)
    }

    fn does(&self, build: &str, what: &str) {
        fs::write(self.home.join("next"), what).unwrap();
        fs::rename(self.home.join("next"), self.home.join(build)).unwrap();
    }

    fn dot(&self, name: &str) -> PathBuf {
        self.home.join("fleet/.skein").join(name)
    }

    fn state(&self) -> String {
        fs::read_to_string(self.dot("release-state")).unwrap_or_default()
    }

    /// The builds started, in order.
    fn starts(&self) -> Vec<String> {
        let starts = fs::read_to_string(self.home.join("starts")).unwrap_or_default();
        starts.lines().map(str::to_string).collect()
    }

    fn said(&self) -> String {
        fs::read_to_string(self.home.join("said")).unwrap_or_default()
    }
}

/// **A new build that says it is starting, and gets on, is waited for however long that takes**, one
/// step that took too long among them.
///
/// What would make it fail: a limit on the whole start (it is given up after 3 s or after 4 s, and the
/// build before serves); or a step said to be too slow counted from the start, not from when the last
/// one was still in time.
#[test]
fn a_slow_start_that_gets_on_is_waited_for() {
    let door = Door::open(
        "skein-slowstart-it",
        "step 5 long 2 step 1 long 2 step 1",
        "step 0",
        &[],
    );
    door.until("a build that works", 40, || door.serving().is_some());
    assert_eq!(door.serving().as_deref(), Some("new"), "{}", door.said());
    assert_eq!(door.starts(), ["new"]);
    assert_eq!(door.state(), "");
}

/// **One that stays at one step is given up in the end, and so is one that says nothing**, and the
/// build before is started and serves; why is written down.
///
/// What would make it fail: a server that says it is starting waited for as long as it says so.
#[test]
fn a_start_that_does_not_get_on_is_given_up_for_the_build_before() {
    for (does, why) in [
        (
            "step 1 long 600",
            "its start did not get on for 4 seconds, and it last said: skein is starting. It is mending",
        ),
        ("silent 600", "it did not answer within 3 seconds"),
    ] {
        let door = Door::open("skein-stuckstart-it", does, "step 0", &[]);
        door.until("the build before", 40, || door.serving().is_some());
        assert_eq!(door.serving().as_deref(), Some("old"), "{does}");
        door.until("why", 10, || door.state().contains("state=rolled-back"));
        assert!(door.state().contains(&format!("failed_why={why}\n")), "{}", door.state());
    }
}

/// **The build before may say nothing for as long as a step may take**: one from before a server said
/// that it is starting says nothing until it has.
///
/// What would make it fail: it given the time of a new build that says nothing (3 s), so that neither
/// serves.
#[test]
fn an_earlier_build_that_says_nothing_while_it_starts_is_waited_for() {
    let door = Door::open(
        "skein-olderstart-it",
        "dies",
        "silent 6",
        &[("SKEIN_DOORWAY_STEP_SECONDS", "30")],
    );
    door.until("the build before", 40, || door.serving().is_some());
    door.until("why", 10, || door.state().contains("state=rolled-back"));
    assert_eq!(door.starts(), ["new", "old"], "{}", door.said());
}

/// **When neither answers, both are tried again by themselves**, the new one first, and the one that
/// then answers serves.
///
/// What would make it fail: the page that says skein is stopped ended by nothing but a reload.
#[test]
fn when_neither_answers_both_are_tried_again() {
    let again = [("SKEIN_DOORWAY_TRY_AGAIN_SECONDS", "2")];
    let door = Door::open("skein-neitherstart-it", "dies", "dies", &again);
    door.until("stopped", 20, || door.state().contains("state=stopped"));
    door.until("another try", 20, || door.starts().len() >= 4);
    assert_eq!(door.starts()[..4], ["new", "old", "new", "old"]);
    door.does("new", "step 0");
    door.until("a build that works", 20, || door.serving().is_some());
    assert_eq!(door.serving().as_deref(), Some("new"), "{}", door.said());
    door.until("nothing left that says stopped", 10, || {
        door.state().is_empty()
    });
}

/// **A reload while the build before is being tried begins again with the new one**, as the install
/// left them.
///
/// What would make it fail: the two links left exchanged, with nothing written of it: the build before is
/// then the first to be tried, and is taken for the new one.
#[test]
fn a_reload_during_the_build_before_begins_with_the_new_one() {
    let door = Door::open("skein-reloadstart-it", "dies", "step 600", &[]);
    door.until("the build before tried", 20, || door.starts().len() == 2);
    door.does("new", "step 0");
    std::thread::sleep(Duration::from_millis(500));
    let doorway = door.doorway.id().to_string();
    let sent = Command::new("kill").args(["-USR1", &doorway]).status();
    assert!(sent.unwrap().success());
    door.until("a build that works", 20, || door.serving().is_some());
    assert_eq!(door.starts(), ["new", "old", "new"], "{}", door.said());
}

/// **A reload that arrives while a server is being started ends that server too**: there is no process
/// to signal yet when it arrives.
///
/// What would make it fail: the signal's handler left to do it alone, so that the old server is
/// waited on for ever and the reload never happens.
#[test]
fn a_reload_while_a_server_is_being_started_is_not_lost() {
    let script = r#"
import importlib.util, os, signal, subprocess, sys
spec = importlib.util.spec_from_file_location("doorway", sys.argv[1])
doorway = importlib.util.module_from_spec(spec)
spec.loader.exec_module(doorway)
state = {"child": 0, "reload": False}
servers = []
def spawn(door, server):
    servers.append(subprocess.Popen(["sleep", "600"]))
    state["reload"] = True  # what the handler does, with nothing to signal
    return servers[0].pid
doorway.spawn = spawn
doorway.start(state, None, "")
try:
    ended = servers[0].wait(timeout=10)
except subprocess.TimeoutExpired:
    servers[0].kill()
    sys.exit("the server went on")
assert ended == -signal.SIGTERM, ended
"#;
    let out = Command::new("python3")
        .args(["-c", script])
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/server-doorway.py"
        ))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
}

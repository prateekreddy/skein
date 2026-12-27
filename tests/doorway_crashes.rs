//! The real doorway (`src/server-doorway.py`) over a build that worked and then keeps stopping
//! (SKEIN-2141): what it does with one crash and with one after another, and what it tells whoever
//! asks meanwhile. The server behind it is a stand-in that does as a file says; who is the owner is
//! for the real `skein`.
//!
//! Linux only, as the doorway is.
#![cfg(target_os = "linux")]

mod common;

use common::Scratch;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const TOKEN: &str = "fixture-token";

/// Answers every request with its pid while `<home>/broken` is not there, and exits while it is.
/// Each start is a line in `<home>/starts`.
const SERVER: &str = r#"#!/usr/bin/env python3
import http.server, os, socket, sys
home = os.environ["SKEIN_HOME"]
with open(home + "/starts", "a") as f:
    f.write("%d\n" % os.getpid())
if os.path.exists(home + "/broken"):
    print("the stand-in says why", flush=True)
    sys.exit(3)
class Answers(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = b'{"pid": %d}' % os.getpid()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *args):
        pass
server = http.server.HTTPServer(("", 0), Answers, bind_and_activate=False)
server.socket.close()
server.socket = socket.socket(fileno=3)
server.serve_forever()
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
    /// A doorway whose one release answers, over the seams in `env`.
    fn open(name: &str, env: &[(&str, &str)]) -> Door {
        let home = Scratch::temp(name);
        let dot = home.join("fleet/.skein");
        let build = dot.join("releases/one");
        fs::create_dir_all(&build).unwrap();
        fs::create_dir_all(home.join("private")).unwrap();
        fs::write(home.join("private/api-token"), TOKEN).unwrap();
        fs::write(build.join("build"), "one1111\n").unwrap();
        common::write_executable(build.join("skein-server"), SERVER);
        fs::copy(env!("CARGO_BIN_EXE_skein"), build.join("skein")).unwrap();
        std::os::unix::fs::symlink("releases/one", dot.join("current")).unwrap();
        std::os::unix::fs::symlink("current/skein-server", dot.join("skein-server")).unwrap();
        let script = dot.join("server-doorway.py");
        fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/server-doorway.py"),
            &script,
        )
        .unwrap();
        let port = common::fixture_port();
        let said = fs::File::create(home.join("said")).unwrap();
        let doorway = Command::new("python3")
            .arg(&script)
            .arg(port.port.to_string())
            .arg(dot.join("skein-server"))
            .arg(dot.join("server.door"))
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", home.join("fleet"))
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(said)
            .spawn()
            .unwrap();
        let door = Door {
            home,
            port,
            doorway,
        };
        door.until("the first answer", 20, || door.serving().is_some());
        door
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

    /// `None` until the doorway has its port.
    fn connect(&self) -> Option<TcpStream> {
        let s = TcpStream::connect(("127.0.0.1", self.port.port)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        Some(s)
    }

    /// The status and the JSON of what answers with `headers`, or `None` when nothing does.
    fn ask(&self, headers: &str) -> Option<(String, serde_json::Value)> {
        let mut s = self.connect()?;
        write!(s, "GET /api/fleet/owner HTTP/1.0\r\n{headers}\r\n").ok()?;
        let mut raw = String::new();
        s.read_to_string(&mut raw).ok()?;
        let (head, body) = raw.split_once("\r\n\r\n")?;
        Some((head.get(9..12)?.into(), serde_json::from_str(body).ok()?))
    }

    fn owner(&self) -> Option<(String, serde_json::Value)> {
        self.ask(&format!("Authorization: Bearer {TOKEN}\r\n"))
    }

    /// The server answering, by its pid.
    fn serving(&self) -> Option<i64> {
        self.owner()?.1["pid"].as_i64()
    }

    fn stopped(&self) -> bool {
        self.owner()
            .is_some_and(|(_, said)| said["stopped"] == true)
    }

    /// End the server that answers, as a crash does.
    fn crash(&self) -> i64 {
        let pid = self.serving().expect("a server to end");
        let ended = Command::new("kill").args(["-9", &pid.to_string()]).status();
        assert!(ended.unwrap().success());
        pid
    }

    fn broken(&self) -> PathBuf {
        self.home.join("broken")
    }

    fn starts(&self) -> usize {
        let starts = fs::read_to_string(self.home.join("starts")).unwrap();
        starts.lines().count()
    }

    fn said(&self) -> String {
        fs::read_to_string(self.home.join("said")).unwrap_or_default()
    }
}

/// **A server that ends once is started again, and nobody is told**; and so is one that ends often,
/// each time after it had run for a while.
///
/// What would make it fail: the page after one crash; or crashes counted however long each server
/// ran before it.
#[test]
fn a_crash_now_and_then_is_a_quiet_restart() {
    let door = Door::open(
        "skein-crash-once-it",
        &[("SKEIN_DOORWAY_CRASH_WINDOW_SECONDS", "5")],
    );
    for _ in 0..4 {
        std::thread::sleep(Duration::from_millis(1100));
        let ended = door.crash();
        door.until("another server", 10, || {
            let (status, said) = door.owner().unwrap_or_default();
            assert_ne!(status, "503", "{said}");
            said["pid"].as_i64().is_some_and(|pid| pid != ended)
        });
    }
}

/// **A server that keeps ending is said to its owner, with why, the log and the command, and to
/// anybody else as a stopped skein is; it goes on being tried, and serves again by itself once it
/// can.**
///
/// What would make it fail: the doorway starting it again for ever with nothing said (no answer); a
/// stranger told the build or the command; the log not ending with the command; no try while the page
/// is up; or tries as fast as before it.
#[test]
fn a_server_that_keeps_crashing_is_said_and_tried_until_it_works() {
    let door = Door::open(
        "skein-crash-loop-it",
        &[("SKEIN_DOORWAY_TRY_AGAIN_SECONDS", "3")],
    );
    fs::write(door.broken(), "").unwrap();
    door.crash();
    door.until("the owner told", 20, || door.stopped());
    assert_eq!(door.starts(), 3, "one that worked, and two that did not");
    let (status, told) = door.owner().unwrap();
    assert_eq!(status, "503", "{told}");
    assert_eq!(told["builds"][0]["build"], "one1111", "{told}");
    let why = told["builds"][0]["why"].as_str().unwrap();
    assert!(why.starts_with("it exited with status 3"), "{told}");
    let command = told["command"].as_str().unwrap();
    assert!(command.contains("start-door.sh"), "{told}");
    assert!(told["log"].as_str().unwrap().ends_with("server.log"));
    let said = door.said();
    assert!(said.trim_end().ends_with(command), "{said}");
    let (_, stranger) = door.ask("").unwrap();
    assert_eq!(stranger.as_object().unwrap().len(), 2, "{stranger}");
    assert_eq!(stranger["stopped"], true, "{stranger}");

    door.until("another try", 10, || door.starts() == 4);
    door.until("the page after it", 3, || door.stopped());
    fs::remove_file(door.broken()).unwrap();
    door.until("the server, by itself", 10, || door.serving().is_some());
}

/// **A reload ends the page at once**, however long until the next try.
///
/// What would make it fail: the page waiting out the time between two tries.
#[test]
fn a_reload_ends_the_page_of_a_server_that_kept_crashing() {
    let door = Door::open("skein-crash-reload-it", &[]);
    fs::write(door.broken(), "").unwrap();
    door.crash();
    door.until("the owner told", 20, || door.stopped());
    fs::remove_file(door.broken()).unwrap();
    let doorway = door.doorway.id().to_string();
    let sent = Command::new("kill").args(["-USR1", &doorway]).status();
    assert!(sent.unwrap().success());
    door.until("the server", 5, || door.serving().is_some());
}

/// **Connections that say nothing do not hold the owner up, and only so many are held**: past that the
/// one that has waited longest is closed.
///
/// What would make it fail: one connection read at a time (the owner waits two seconds behind each),
/// or each new one held beside all the others.
#[test]
fn idle_connections_do_not_hold_the_owner_up() {
    let door = Door::open("skein-crash-idle-it", &[]);
    fs::write(door.broken(), "").unwrap();
    door.crash();
    door.until("the owner told", 20, || door.stopped());

    let mut idle: Vec<TcpStream> = (0..100).map(|_| door.connect().unwrap()).collect();
    let asked = Instant::now();
    assert!(door.stopped(), "the owner was not answered");
    let took = asked.elapsed();
    assert!(
        took < Duration::from_millis(1500),
        "the owner waited {took:?}"
    );
    let mut held = |n: usize| {
        let s: &mut TcpStream = &mut idle[n];
        s.set_nonblocking(true).unwrap();
        s.read(&mut [0; 1])
            .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
    };
    assert!(
        !held(0) && held(99),
        "the first is held, or the last is not"
    );
}

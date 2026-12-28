//! The real doorway (`src/server-doorway.py`) over a build that worked and then keeps stopping
//! (SKEIN-2141): what it does with one crash and with one after another, and what it tells whoever
//! asks meanwhile; and over one that stops answering with its process alive (SKEIN-2151), which it
//! ends, and one that is only busy or waiting for the disk, which it never does. The server behind it
//! is a stand-in that does as a file says; who is the owner is for the real `skein`.
//!
//! Linux only, as the doorway is.
#![cfg(target_os = "linux")]

mod common;

use common::Scratch;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const TOKEN: &str = "fixture-token";

/// Answers every request with its pid while `<home>/broken` is not there, and exits while it is.
/// Each start is a line in `<home>/starts`.
///
/// A second thread only waits, as most of a server's do. It takes one request at a time. Once it has
/// answered the doorway (`HEAD`), so that it is no longer starting, the next one holds it up while
/// `<home>/hold` is there: on a lock nobody gives back (`lock`, whose process also has a `box` of its
/// own); by work, until the file is gone (`work`); or in a sleep nothing interrupts, as a read from a
/// slow disk is, until something opens `<home>/fifo` (`disk`: a spawn waits so for its child, which
/// waits to open it).
const SERVER: &str = r#"#!/usr/bin/env python3
import http.server, os, socket, subprocess, sys, threading
home = os.environ["SKEIN_HOME"]
with open(home + "/starts", "a") as f:
    f.write("%d\n" % os.getpid())
if os.path.exists(home + "/broken"):
    print("the stand-in says why", flush=True)
    sys.exit(3)
seen = threading.Event()
def held():
    if not seen.is_set():
        return
    try:
        how = open(home + "/hold").read()
    except OSError:
        return
    if how == "lock":
        box = subprocess.Popen(["sleep", "600"], start_new_session=True)
        with open(home + "/box", "a") as f:
            f.write("%d\n" % box.pid)
        lock = threading.Lock()
        lock.acquire()
        lock.acquire()
    if how == "work":
        while os.path.exists(home + "/hold"):
            pass
    if how == "disk":
        os.posix_spawn("/bin/true", ["true"], {}, file_actions=[(os.POSIX_SPAWN_OPEN, 0, home + "/fifo", os.O_RDONLY, 0)])
class Answers(http.server.BaseHTTPRequestHandler):
    def handle(self):
        held()
        super().handle()
    def do_GET(self):
        body = b'{"pid": %d}' % os.getpid()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def do_HEAD(self):
        self.do_GET()
        seen.set()
    def log_message(self, *args):
        pass
threading.Thread(target=threading.Event().wait, daemon=True).start()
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
        // The stand-in for a disk that does not answer lets go, or its server could not be ended.
        let _ = fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(self.home.join("fifo"));
        let _ = self.doorway.wait();
        for pid in self.boxes() {
            let _ = Command::new("kill").args(["-9", &pid]).status();
        }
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

    /// Keep a build from before this one beside it, one that does not break when this one does.
    fn keep_the_build_before(&self) {
        let dot = self.home.join("fleet/.skein");
        let build = dot.join("releases/before");
        fs::create_dir_all(&build).unwrap();
        fs::write(build.join("build"), "before0\n").unwrap();
        let server = build.join("skein-server");
        common::write_executable(&server, SERVER.replace("/broken", "/never"));
        let file = fs::File::options().write(true).open(&server).unwrap();
        file.set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        fs::copy(env!("CARGO_BIN_EXE_skein"), build.join("skein")).unwrap();
        std::os::unix::fs::symlink("releases/before", dot.join("previous")).unwrap();
    }

    fn current(&self) -> PathBuf {
        fs::read_link(self.home.join("fleet/.skein/current")).unwrap()
    }

    /// Press Roll back to `to`, with `headers`: the status and the answer. The body comes after its
    /// headers, as a browser may send it.
    fn press(&self, headers: &str, to: &str) -> (String, serde_json::Value) {
        let body = serde_json::json!({ "to": to }).to_string();
        let mut s = self.connect().unwrap();
        let n = body.len();
        write!(
            s,
            "POST /api/update/rollback HTTP/1.0\r\n{headers}Content-Length: {n}\r\n\r\n"
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        s.write_all(body.as_bytes()).unwrap();
        let mut raw = String::new();
        s.read_to_string(&mut raw).unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        (head[9..12].into(), serde_json::from_str(body).unwrap())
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

    /// Hold the server up as `how` says.
    fn hold(&self, how: &str) {
        fs::write(self.home.join("hold.new"), how).unwrap();
        fs::rename(self.home.join("hold.new"), self.home.join("hold")).unwrap();
    }

    fn let_go(&self) {
        fs::remove_file(self.home.join("hold")).unwrap();
    }

    /// What the servers held by a lock left running, by pid.
    fn boxes(&self) -> Vec<String> {
        let boxes = fs::read_to_string(self.home.join("box")).unwrap_or_default();
        boxes.lines().map(str::to_string).collect()
    }

    fn signal(&self, what: &str) {
        let doorway = self.doorway.id().to_string();
        let sent = Command::new("kill").args([what, &doorway]).status();
        assert!(sent.unwrap().success());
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
    assert!(
        told["roll"].is_null(),
        "an earlier build, and there is none: {told}"
    );
    let (_, stranger) = door.ask("").unwrap();
    assert_eq!(stranger.as_object().unwrap().len(), 2, "{stranger}");
    assert_eq!(stranger["stopped"], true, "{stranger}");

    door.until("another try", 10, || door.starts() == 4);
    door.until("the page after it", 3, || door.stopped());
    fs::remove_file(door.broken()).unwrap();
    door.until("the server, by itself", 10, || door.serving().is_some());
}

/// **The build before one that keeps crashing is offered to the owner, and the press does what Roll back
/// does** (SKEIN-2181): the links change places, it is recorded as a person's, and that build serves.
/// Should it crash too, the way back is forward.
///
/// What would make it fail: the build before not named; a press taken from somebody without the
/// token, or with the cookie alone, which a browser sends for any page; one for a build the page no
/// longer shows; the links moved with no reload; or the newer build called the earlier one.
#[test]
fn a_build_that_keeps_crashing_is_left_for_the_one_before_it() {
    let door = Door::open("skein-crash-roll-it", &[]);
    door.keep_the_build_before();
    fs::write(door.broken(), "").unwrap();
    door.crash();
    door.until("the owner told", 20, || door.stopped());
    let (_, told) = door.owner().unwrap();
    assert_eq!(
        told["roll"],
        serde_json::json!({ "to": "before", "build": "before0", "forward": false })
    );
    let owner = format!("Authorization: Bearer {TOKEN}\r\n");
    for (who, headers, to, status) in [
        ("nobody", "", "before", "503"),
        (
            "a cookie alone",
            &*format!("Cookie: skein_api={TOKEN}\r\n"),
            "before",
            "503",
        ),
        ("another build", &*owner, "gone", "409"),
    ] {
        let (got, said) = door.press(headers, to);
        assert_eq!(got, status, "{who}: {said}");
        assert_eq!(door.current(), PathBuf::from("releases/one"), "{who}");
    }
    assert_eq!(door.press(&owner, "before").0, "200", "{}", door.said());
    door.until("the build before", 10, || door.serving().is_some());
    assert_eq!(door.current(), PathBuf::from("releases/before"));
    let record = fs::read_to_string(door.home.join("fleet/.skein/release-state")).unwrap();
    assert_eq!(record, "state=rolled-back-by-person\n");

    for _ in 0..3 {
        door.until("a server to end", 10, || door.serving().is_some());
        door.crash();
    }
    door.until("the owner told again", 10, || door.stopped());
    let (_, told) = door.owner().unwrap();
    assert_eq!(told["roll"]["to"], "one", "{told}");
    assert_eq!(told["roll"]["forward"], true, "{told}");
}

/// **Whoever asked before the page's time was up is answered**, though the rest of what they send comes
/// after it: it may be a press of Roll back (SKEIN-2181).
///
/// What would make it fail: the connections held when the time is up closed with no answer.
#[test]
fn a_request_under_way_when_the_page_ends_is_answered() {
    let door = Door::open(
        "skein-crash-late-it",
        &[("SKEIN_DOORWAY_TRY_AGAIN_SECONDS", "3")],
    );
    fs::write(door.broken(), "").unwrap();
    door.crash();
    door.until("the owner told", 20, || door.stopped());
    std::thread::sleep(Duration::from_millis(1800));
    let mut s = door.connect().unwrap();
    write!(s, "GET /api/fleet/owner HTTP/1.0\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    write!(s, "\r\n").unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).unwrap();
    assert!(raw.starts_with("HTTP/1.1 503"), "no answer: {raw:?}");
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

/// A question a second, so a server is hung after ten.
const FAST: (&str, &str) = ("SKEIN_DOORWAY_ASK_SECONDS", "1");

/// **A server that answered and then hangs is ended and started again, what its threads stood in is in
/// the log, and what it had started goes on running** (SKEIN-2151).
///
/// What would make it fail: the doorway only waiting for the server to exit (the browser then waits
/// for ever); nothing said of where it stood; the server ended with everything below it.
#[test]
fn a_server_that_hangs_is_ended_and_started_again() {
    let door = Door::open("skein-hung-it", &[FAST]);
    let first = door.serving().unwrap();
    door.hold("lock");
    door.until("the server held up", 20, || !door.boxes().is_empty());
    door.let_go();
    door.until("another server", 60, || {
        door.serving().is_some_and(|pid| pid != first)
    });
    assert_eq!(door.starts(), 2);
    let said = door.said();
    assert!(said.contains("has not answered for"), "{said}");
    assert!(said.contains("futex"), "where it stood: {said}");
    for pid in door.boxes() {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        assert!(stat.contains("(sleep) S"), "its box: {stat:?}");
    }
}

/// **One that keeps hanging is said to its owner like one that keeps crashing**, though each hang
/// takes longer to be sure of than crashes may be apart.
///
/// What would make it fail: the time a hung server said nothing counted as time it ran, or why it
/// ended given as the signal it was ended with.
#[test]
fn a_server_that_keeps_hanging_is_said_to_its_owner() {
    let door = Door::open(
        "skein-hung-again-it",
        &[FAST, ("SKEIN_DOORWAY_CRASH_WINDOW_SECONDS", "20")],
    );
    door.hold("lock");
    door.until("the owner told", 120, || door.stopped());
    let (_, told) = door.owner().unwrap();
    let why = told["builds"][0]["why"].as_str().unwrap();
    assert!(why.contains("stopped answering"), "{told}");
}

/// Hold the server up as `how` for longer than a hung one is given, let it go, and see that it is the
/// same one, that the doorway said it left it, and that it answers again.
fn is_left_alone(name: &str, how: &str, let_go: impl FnOnce(&Door)) {
    let door = Door::open(name, &[FAST]);
    let made = Command::new("mkfifo").arg(door.home.join("fifo")).status();
    assert!(made.unwrap().success());
    let first = door.serving().unwrap();
    door.hold(how);
    door.until("said to be left", 60, || {
        assert_eq!(door.starts(), 1, "it was ended: {}", door.said());
        door.said().contains("It is left running")
    });
    // As long again as it had: the count begins anew each time.
    std::thread::sleep(Duration::from_secs(12));
    assert_eq!(door.starts(), 1, "{}", door.said());
    let_go(&door);
    door.until("an answer", 20, || door.serving().is_some());
    assert_eq!(door.serving(), Some(first), "{}", door.said());
    assert_eq!(door.starts(), 1, "{}", door.said());
}

/// **A server too busy to answer is never ended, however long it is** (SKEIN-2151).
///
/// What would make it fail: silence taken for a hang with no look at what the server is doing.
#[test]
fn a_busy_server_is_never_ended() {
    is_left_alone("skein-busy-it", "work", Door::let_go);
}

/// **Nor one that waits for a disk that does not answer**, which the next would wait for too.
///
/// What would make it fail: a thread in a wait nothing interrupts not read as at work.
#[test]
fn a_server_waiting_for_the_disk_is_never_ended() {
    is_left_alone("skein-slowdisk-it", "disk", |door| {
        door.let_go();
        drop(
            fs::OpenOptions::new()
                .write(true)
                .open(door.home.join("fifo")),
        );
    });
}

/// **Nor any while an update is under way**, and a hung one is once that is over.
///
/// What would make it fail: `update.log` not looked at, or an update that ended still counted as one.
#[test]
fn no_server_is_ended_while_an_update_is_under_way() {
    let door = Door::open("skein-hung-update-it", &[FAST]);
    fs::write(door.home.join("update.log"), "skein: building\n").unwrap();
    door.hold("lock");
    door.until("said to be left", 60, || {
        assert_eq!(door.starts(), 1, "it was ended: {}", door.said());
        door.said().contains("It is left running")
    });
    std::thread::sleep(Duration::from_secs(12));
    assert_eq!(door.starts(), 1, "{}", door.said());
    door.let_go();
    fs::write(door.home.join("update.done"), "1").unwrap();
    door.until("another server", 60, || door.starts() == 2);
}

/// **A machine that slept starts the count again**: a server that woke with it has all its time.
///
/// The doorway stopped for a while is what a sleep is to it. What would make it fail: the questions
/// before the sleep, or the one it fell into, counted with those after it.
#[test]
fn a_sleep_starts_the_count_again() {
    let door = Door::open("skein-hung-sleep-it", &[FAST]);
    door.hold("lock");
    door.until("the server held up", 20, || !door.boxes().is_empty());
    door.let_go();
    std::thread::sleep(Duration::from_secs(5));
    door.signal("-STOP");
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(
        door.starts(),
        1,
        "ended before the sleep: this proves nothing"
    );
    door.signal("-CONT");
    // Five more questions would have been the tenth.
    std::thread::sleep(Duration::from_secs(9));
    assert_eq!(door.starts(), 1, "{}", door.said());
    door.until("another server", 60, || door.starts() == 2);
}

/// **A server that waits for a folder of the computer skein runs on is at work, and so is one that
/// nobody can tell of** (SKEIN-2151). Linux shows the first asleep like any other.
///
/// What would make it fail: only the state looked at, and not what a thread waits in.
#[test]
fn a_wait_for_a_shared_folder_is_told_from_a_hang() {
    let doorway = concat!(env!("CARGO_MANIFEST_DIR"), "/src/server-doorway.py");
    let script = r#"
import runpy, sys
at_work = runpy.run_path(sys.argv[1])["at_work"]
idle = ("w", "S", "futex_do_wait", "202")
for want, seen in [
    (False, [idle, ("w", "S", "do_epoll_wait", "22")]),
    (True, [idle, ("w", "S", "request_wait_answer", "56")]),
    (True, [idle, ("w", "S", "fuse_direct_io", "63")]),
    (True, [("w", "S", "0", "202"), ("w", "S", "", "?")]),
    (True, []),
]:
    assert at_work(seen) == want, (want, seen)
"#;
    let out = Command::new("python3")
        .args(["-c", script, doorway])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
}

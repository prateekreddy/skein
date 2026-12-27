//! What `skein box-start --launch` decides before the launcher runs (SKEIN-1518): the launches it
//! refuses and in what words, a box that is already running, two starts of one box at once, and the
//! start's id. The launcher here is a stub that says it ran, or starts the session with no namespace
//! round it; a whole start is every other file here, and two whole starts at once are at the end.

use super::realbox::RealFleet;
use super::*;
use std::process::{Child, Output, Stdio};

/// A box root and a launcher for it, whose server, if any, is ended when this goes.
struct Launch {
    dir: Scratch,
}

impl Launch {
    fn new(tag: &str, launcher: &str) -> Launch {
        let dir = scratch_named(tag);
        for d in ["boxes", "home", "state"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        crate::common::write_executable(dir.join("launcher"), launcher);
        Launch { dir }
    }

    fn root(&self) -> PathBuf {
        self.dir.join("boxes/web-main")
    }

    fn sock(&self) -> PathBuf {
        self.root().join("session.sock")
    }

    fn command(&self, name: &str, root: &Path, pane: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_skein"));
        cmd.args(["box-start", "--launch"])
            .arg(self.dir.join("launcher"))
            .arg(name)
            .arg(root)
            .arg(root.join("run/pid"))
            .arg("skein-agent")
            .arg(self.dir.join("state"))
            .arg("")
            .args(pane)
            .env_clear()
            // Not the PATH any command is looked for on, and with no tmux or bwrap in it.
            .env("PATH", "/nonexistent")
            .env("HOME", self.dir.join("home"))
            .env("SKEIN_FLEET_ROOT", self.dir.join("boxes"))
            .env_remove("SKEIN_HOME")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    fn start(&self) -> Child {
        self.command("web-main", &self.root(), &["sleep", "300"])
            .spawn()
            .expect("run skein box-start --launch")
    }

    fn start_id(&self) -> String {
        fs::read_to_string(self.root().join("tmp/skein-start-id")).unwrap_or_default()
    }

    fn tmux(&self, args: &[&str]) -> Output {
        Command::new("tmux")
            .arg("-S")
            .arg(self.sock())
            .args(args)
            .output()
            .expect("tmux")
    }
}

impl Drop for Launch {
    fn drop(&mut self) {
        let _ = self.tmux(&["kill-server"]);
    }
}

fn said(out: &Output) -> (Option<i32>, String, String) {
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).trim().to_string(),
    )
}

/// The launcher's own part left out: the session started by the skein that holds the start, as
/// bwrap would run it.
const NO_NAMESPACE: &str = r#"#!/bin/bash
export PATH=/usr/local/bin:/usr/bin:/bin
sleep 0.5 || exit 9
exec "$SKEIN_BOX_EXEC" box-start --session "$1" "$2" "$(command -v tmux)" "$4" "$3" '' '' '' -- "${@:7}"
"#;

/// **A launch no box may have is refused in words, with its exit code, and nothing is made for it**
/// (SKEIN-1518).
///
/// What makes it fail: a name that is more than one path component let through; a root or a state
/// the box would bind over; a refusal that has already made the box's directories; the launcher run
/// anyway.
#[test]
fn a_launch_no_box_may_have_is_refused_before_anything_is_made() {
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so which launches are refused was NOT checked",
        );
    }
    let l = Launch::new("before-refused", "#!/bin/sh\necho ran\n");
    let refused = |name: &str, root: &Path, pane: &[&str], code: i32, why: &str| {
        let out = l.command(name, root, pane).output().unwrap();
        assert_eq!(
            said(&out),
            (Some(code), String::new(), format!("skein: {why}")),
            "{name} at {}",
            root.display()
        );
        assert!(!root.exists(), "{} was made", root.display());
    };
    let root = l.root();
    refused("a/b", &root, &["true"], 2, "refusing box name: a/b");
    refused("a..b", &root, &["true"], 2, "refusing box name: a..b");
    refused("web-main", &root, &[], 2, "no command to run");
    let under = l.dir.join("home/web-main");
    refused(
        "web-main",
        &under,
        &["true"],
        2,
        &format!(
            "{} is under a path this box binds over; it would be unreadable from outside",
            under.display()
        ),
    );
    refused(
        "web-main",
        Path::new("boxes/web-main"),
        &["true"],
        2,
        "boxes/web-main must be an absolute path",
    );
}

/// **A box that is running is refused with exit 4, and keeps the start it is on** (SKEIN-1221): its
/// start's id, its socket, everything in its home, and what it says of its turn (SKEIN-2164). A box
/// whose server is gone starts, over the socket it left, with an id of its own and no turn yet.
///
/// What makes it fail: the check asked of the session and not the server; the id written, the home
/// touched or the turn taken away, before the refusal; the old turn left to a new session; a running box's socket unlinked, which strands it; a dead one's
/// left.
#[test]
fn a_running_box_is_refused_and_left_as_it_is() {
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so a second start of a box was NOT tried",
        );
    }
    let l = Launch::new("before-running", "#!/bin/sh\necho ran\n");
    fs::create_dir_all(l.root()).unwrap();
    let turn = l.dir.join("boxes/.skein/reports/web-main/turn.json");
    fs::create_dir_all(turn.parent().unwrap()).unwrap();
    fs::write(&turn, r#"{"status":"working"}"#).unwrap();
    // Another session than the one asked for: any server is the box.
    assert!(l
        .tmux(&["new-session", "-d", "-s", "other", "sleep 300"])
        .status
        .success());
    let out = l.start().wait_with_output().unwrap();
    assert_eq!(
        said(&out),
        (
            Some(4),
            String::new(),
            "skein: box web-main is already running; open it with: skein attach web-main"
                .to_string()
        )
    );
    assert_eq!(l.start_id(), "", "the refused start gave the box a new id");
    assert!(
        !l.root().join("home").exists(),
        "the refused start wrote into the running box's home"
    );
    assert!(turn.exists(), "the refused start took the box's turn away");
    assert!(l.tmux(&["ls"]).status.success(), "the box was stranded");

    // Ended, its socket left behind.
    assert!(l.tmux(&["kill-server"]).status.success());
    let until = Instant::now() + Duration::from_secs(20);
    while l.tmux(&["ls"]).status.success() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::os::unix::net::UnixListener::bind(l.sock());
    assert!(l.sock().exists(), "there is no dead socket to clear");
    let out = l.start().wait_with_output().unwrap();
    assert_eq!(said(&out), (Some(0), "ran\n".to_string(), String::new()));
    assert!(!l.sock().exists(), "a dead box's socket was left");
    assert!(!turn.exists(), "the new session has the dead one's turn");
    let id = l.start_id();
    let (at, pid) = id.trim().split_once('-').expect("<time>-<pid>");
    assert!(
        at.len() == 14 && at.bytes().all(|b| b.is_ascii_digit()) && pid.parse::<u32>().is_ok(),
        "{id:?}"
    );
    assert!(l.root().join("tree").is_dir() && l.root().join("run").is_dir());
}

/// **Two starts of one box at once end with one box** (SKEIN-1518): one start goes through, and the
/// other waits for it and finds the box running. The start's lock is held from the check to the
/// server being up, through every program between, and not after.
///
/// What makes it fail: no lock, or one closed when the launcher is exec'd (both then find no server
/// and both start one); one the box's server keeps, which stops every later start.
#[test]
fn two_starts_of_a_box_at_once_end_with_one() {
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so two starts at once were NOT tried",
        );
    }
    let l = Launch::new("before-two", NO_NAMESPACE);
    let (one, two) = (l.start(), l.start());
    let outs = [one, two].map(|c| said(&c.wait_with_output().unwrap()));
    let mut codes = outs.clone().map(|(code, ..)| code);
    codes.sort();
    assert_eq!(codes, [Some(0), Some(4)], "{outs:?}");
    let anchor = outs
        .iter()
        .find_map(|(_, out, _)| out.strip_prefix("SKEIN_ANCHOR "))
        .expect("the start that went through says its anchor")
        .trim();
    let at_the_socket = l.tmux(&["display", "-p", "#{pid}"]);
    assert_eq!(
        String::from_utf8_lossy(&at_the_socket.stdout).trim(),
        anchor,
        "the box at the socket is not the one the start said it made"
    );
    // The lock ended with the start: the next is refused at once, for the box that is running.
    let since = Instant::now();
    let out = said(&l.start().wait_with_output().unwrap());
    assert_eq!(out.0, Some(4), "{out:?}");
    assert!(
        since.elapsed() < Duration::from_secs(15),
        "the running box holds its start's lock, so the next start waited for it"
    );
}

/// **Two whole starts of one box at once, namespace and all, end with one box** and one server
/// (SKEIN-1518): the lock crosses bwrap too.
///
/// What makes it fail: as above, and a bwrap that closes the lock before the server is up.
#[test]
fn two_whole_starts_of_a_box_at_once_end_with_one() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux");
    }
    let f = RealFleet::realbox("before-whole");
    let name = skein::util::Name::new("web-main").unwrap();
    let script = session_script(&name, "skein-agent", "exec sleep 300");
    let start = || sandbox_itself(FLEET).exec(&script, Duration::from_secs(60));
    let (one, two) = std::thread::scope(|s| {
        let one = s.spawn(start);
        let two = s.spawn(start);
        (one.join().unwrap(), two.join().unwrap())
    });
    let sock = box_sock(&name);
    let servers = common::processes_under(&f.root)
        .into_iter()
        .filter(|p| {
            fs::read_to_string(format!("/proc/{}/comm", p.0))
                .is_ok_and(|c| c.starts_with("tmux: server"))
        })
        .count();
    let _ = Command::new("tmux")
        .args(["-S", &sock, "kill-server"])
        .status();
    let (up, refused) = match (one, two) {
        (Ok(up), Err(why)) | (Err(why), Ok(up)) => (up, why),
        other => panic!("one start was to go through and one to be refused: {other:?}"),
    };
    assert!(refused.contains("web-main is already running"), "{refused}");
    let anchor = anchor_from_launch(&up).expect("the start says its anchor");
    anchor_gone(anchor);
    assert_eq!(servers, 1, "the two starts left more than one server");
}

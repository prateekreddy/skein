//! A box's side of "Restart them all" (SKEIN-1428), run as a box runs it: the shipped plugin scripts,
//! by `python3`, over a notice in skein's own words (`state::notice::told`).
//!
//! Nothing here touches a live fleet: every path is in a scratch directory.

mod common;

use chrono::{Duration, Utc};
use common::Scratch;
use skein::state::notice::{self, End, Notice, Run};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const HOOKS: &str = include_str!("../src/plugin/bin/skein-resources");
const MORE_TIME: &str = include_str!("../src/plugin/bin/skein-more-time");

/// The standing run over one box, `web`, due `left` from now, changed by `f`, as its file.
fn give(dir: &Path, left: Duration, f: impl FnOnce(&mut Run)) {
    let now = Utc::now();
    let web = Notice {
        given: Some(now),
        due: Some(now + left),
        ..Notice::default()
    };
    let mut run = Run {
        id: "r1".into(),
        begun: now,
        cancelled: None,
        ended: None,
        boxes: [("web".to_string(), web)].into(),
    };
    f(&mut run);
    fs::create_dir_all(dir.join("home/boxes/web")).unwrap();
    let told = notice::told(Some(&run), "web", now);
    notice::tell(&dir.join("home"), "web", told.as_ref()).unwrap();
}

fn python(dir: &Path, script: &str, args: &[&str]) -> Command {
    let at = dir.join("script.py");
    fs::write(&at, script).unwrap();
    let mut cmd = Command::new("python3");
    cmd.arg(at)
        .args(args)
        .env("SKEIN_BOX", "web")
        .env("SKEIN_STATE", dir.join("home/boxes/web"))
        .env("SKEIN_FLEET_ROOT", dir.join("fleet"))
        .env("SKEIN_HOME", dir.join("home"))
        .env("HOME", dir.join("agent"))
        .env("CLAUDE_CODE_SESSION_ID", "monitored")
        .env_remove("XDG_STATE_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn hook(dir: &Path, args: &[&str], session: &str) -> String {
    let mut child = python(dir, HOOKS, args).spawn().unwrap();
    let input = format!(r#"{{"session_id":"{session}","tool_name":"Bash"}}"#);
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// **An agent hears of a restart once, by whichever hook speaks first, with the time left and what
/// it can do; and that it was called off only if it was told.**
///
/// What would make it fail: any one of the three hooks not reading the notice; one repeating what
/// another said, or holding a second call; the time left not filled in; a restart that has begun
/// still said; or a session that was never told of it told it was called off.
#[test]
fn an_agent_hears_of_a_restart_once() {
    let scratch = Scratch::temp("skein-restart-notice");
    let dir = scratch.path();
    let monitor = ["monitor", "--passes", "1"];
    assert_eq!(hook(dir, &["pre-tool-use"], "a"), "", "no notice");

    give(dir, Duration::seconds(119), |_| {});
    let held = hook(dir, &["pre-tool-use"], "a");
    assert!(held.contains(r#""permissionDecision": "deny""#), "{held}");
    assert!(held.contains("restart this box in 2 minutes: "), "{held}");
    assert!(held.contains("skein-more-time <minutes>"), "{held}");
    assert!(held.contains("the next will run"), "{held}");
    assert_eq!(hook(dir, &["pre-tool-use"], "a"), "", "a second call held");
    assert_eq!(hook(dir, &["prompt"], "a"), "", "said again");

    give(dir, Duration::seconds(61), |_| {});
    let prompt = hook(dir, &["prompt"], "b");
    assert!(prompt.contains(" seconds: the person"), "{prompt}");
    assert!(!prompt.contains("{left}"), "{prompt}");
    let line = hook(dir, &monitor, "");
    assert!(line.starts_with("skein will restart this box"), "{line}");
    assert_eq!(hook(dir, &monitor, ""), "", "the monitor said it twice");

    give(dir, Duration::zero(), |r| {
        r.boxes.get_mut("web").unwrap().going = Some(r.begun);
    });
    assert_eq!(hook(dir, &["pre-tool-use"], "c"), "", "it has begun");

    give(dir, Duration::zero(), |r| {
        r.cancelled = Some(r.begun);
        r.boxes.get_mut("web").unwrap().end = Some(End::Cancelled);
    });
    assert_eq!(hook(dir, &["prompt"], "c"), "", "it was never told");
    let off = hook(dir, &["prompt"], "a");
    assert!(off.contains("called off. Carry on."), "{off}");
    assert_eq!(hook(dir, &["prompt"], "a"), "");
}

/// **The monitor follows the box's engine to the session a `/clear` starts** (SKEIN-2167): the mark
/// that the old session's turn is over keeps it quiet about the old one only. A session the engine
/// never named, a `claude -p` in the box, is not moved.
///
/// What would make it fail: the monitor's session read once, from its environment (nothing is
/// printed, as `monitored` sits idle), or moved to whatever the engine names first (the second
/// monitor prints).
#[test]
fn the_monitor_follows_the_engine_to_the_next_session() {
    let scratch = Scratch::temp("skein-monitor-follows");
    let dir = scratch.path();
    let reports = dir.join("fleet/.skein/reports/web");
    fs::create_dir_all(&reports).unwrap();
    let names = |session: &str| {
        let m = serde_json::json!({"from": "mod", "box": "web", "session": session});
        fs::write(reports.join("mod.json"), m.to_string()).unwrap();
    };
    give(dir, Duration::seconds(119), |_| {});
    hook(dir, &["stop"], "monitored");

    // Its first look finds its own session named; the engine then names the next.
    let run = |first: &str, then: &str| {
        names(first);
        let args = ["monitor", "--every", "3", "--passes", "2"];
        let child = python(dir, HOOKS, &args).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(2));
        names(then);
        let out = child.wait_with_output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let headless = run("the-boxs-own", "another");
    assert_eq!(headless, "", "a session the engine never named was left");
    let line = run("monitored", "cleared");
    assert!(line.starts_with("skein will restart this box"), "{line}");
}

/// Run `skein-more-time args` with a host that answers its envelope with `state` and `why`, and
/// return what it said and the envelope's body.
fn ask(dir: &Path, args: &[&str], state: &str, why: &str) -> (Output, serde_json::Value) {
    let outbox = dir.join("fleet/.skein/outbox/web");
    let inbox = dir.join("home/boxes/web/inbox");
    fs::create_dir_all(&outbox).unwrap();
    fs::create_dir_all(&inbox).unwrap();
    let mut child = python(dir, MORE_TIME, args).spawn().unwrap();
    let mut body = serde_json::Value::Null;
    while child.try_wait().unwrap().is_none() {
        for file in fs::read_dir(&outbox).unwrap().flatten() {
            let name = file.file_name().into_string().unwrap();
            if name.starts_with('.') {
                continue;
            }
            let envelope: serde_json::Value =
                serde_json::from_slice(&fs::read(file.path()).unwrap()).unwrap();
            assert_eq!(envelope["kind"], "more-time");
            body = envelope["body"].clone();
            let answer = serde_json::json!({"kind": "answer", "answers": {
                "schema": 1, "request": envelope["id"], "queue": "more-time",
                "state": state, "why": why}});
            fs::write(inbox.join(".new"), answer.to_string()).unwrap();
            fs::rename(inbox.join(".new"), inbox.join(name)).unwrap();
            fs::remove_file(file.path()).unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    (child.wait_with_output().unwrap(), body)
}

/// **`skein-more-time` files the ask skein reads and prints skein's answer.**
///
/// What would make it fail: an envelope `self_asks::more_time` would refuse, a refusal reported as
/// time given, its reason left out, or an ask filed for something that is not a number of minutes.
#[test]
fn more_time_says_what_skein_answered() {
    let scratch = Scratch::temp("skein-more-time");
    let dir = scratch.path();
    give(dir, Duration::minutes(9), |_| {});
    let (out, body) = ask(dir, &["7", "tests are\nfinishing"], "granted", "");
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{out:?}");
    assert!(
        said.contains("given 7 more minutes. It restarts in about 9 minutes"),
        "{said}"
    );
    assert_eq!(
        body,
        serde_json::json!({"minutes": 7, "why": "tests are finishing"})
    );

    let (out, _) = ask(dir, &["7", "again"], "refused", "you already asked once");
    let said = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(1));
    assert!(said.contains("not given: you already asked once"), "{said}");

    let (out, body) = ask(dir, &["soon", "tests"], "granted", "");
    assert!(!out.status.success());
    assert_eq!(body, serde_json::Value::Null, "something was filed");
}

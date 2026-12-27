//! `skein-fleet wait`, the host's wait for the VM's cockpit, run as the shipped script against a
//! made-up host: `curl`, `systemctl` and `journalctl` on the PATH are stand-ins that answer from
//! files in the scratch home, and the release's `skein-krun` says the guest is booting
//! (SKEIN-2034).
//!
//! A VM whose boot stalls must not be waited on for an hour. Install run 50983827577 waited 50
//! minutes on a VM that had taken a network address and then said nothing the waiter could see,
//! and it ended in a cancel with no log kept.

mod common;

use common::Scratch;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    common::write_executable(path, format!("#!/bin/sh\n{body}\n"));
}

/// A home with skein-fleet installed in it, and the stand-ins on a PATH of their own. The console
/// is the file `console` returns, where macOS's launch agent writes it and where the stand-in
/// `journalctl` reads it on Linux; `<home>/answers` makes the cockpit answer HTTP 200, and `<home>/starting`
/// makes it say it is still starting (SKEIN-2120). The VM's
/// service has started: `systemctl` says when, and on macOS the console has [`STARTED`] first.
fn host(root: &Path) -> std::path::PathBuf {
    let home = root.join("home");
    let current = home.join(".local/share/skein-fleet/current");
    fs::create_dir_all(&current).unwrap();
    let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("krunboot/install/skein-fleet");
    common::write_executable(current.join("skein-fleet"), fs::read(&shipped).unwrap());
    script(
        &current.join("skein-krun"),
        "[ \"$1\" = status ] && echo 'ok state=booting boot_ms=0 uptime_ms=1000'",
    );
    let bin = root.join("bin");
    let h = home.display();
    script(
        &bin.join("curl"),
        &format!(
            "if [ -e {h}/starting ]; then printf 'HTTP/1.1 200 OK\\r\\nx-skein-starting: 1\\r\\n\\r\\n200'\n\
             elif [ -e {h}/answers ]; then printf 'HTTP/1.1 200 OK\\r\\n\\r\\n200'\n\
             else printf 000; exit 7; fi"
        ),
    );
    script(
        &bin.join("systemctl"),
        "case $* in *' show '*ActiveEnterTimestamp*) echo 'Thu 2026-01-01 00:00:00 UTC' ;; esac",
    );
    script(
        &bin.join("journalctl"),
        &format!("cat {}", console(&home).display()),
    );
    fs::create_dir_all(console(&home).parent().unwrap()).unwrap();
    fs::write(console(&home), STARTED).unwrap();
    home
}

/// What skein-fleet writes first in the console at each start on macOS.
const STARTED: &str = "skein-fleet: the VM's service starts, Thu Jan  1 00:00:00 UTC 2026\n";

fn console(home: &Path) -> std::path::PathBuf {
    home.join("Library/Logs/skein-fleet.log")
}

fn wait(root: &Path, home: &Path, args: &[&str]) -> (Output, Duration) {
    fleet(root, home, "wait", args)
}

fn fleet(root: &Path, home: &Path, command: &str, args: &[&str]) -> (Output, Duration) {
    let path = format!(
        "{}:{}",
        root.join("bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let began = Instant::now();
    let out = Command::new("sh")
        .arg(home.join(".local/share/skein-fleet/current/skein-fleet"))
        .arg(command)
        .args(args)
        .env("HOME", home)
        .env("PATH", path)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .output()
        .unwrap();
    (out, began.elapsed())
}

/// **A VM that writes nothing is given up on after `--quiet` seconds, with the last thing it said
/// and what to do**, rather than waited on until `--timeout`.
///
/// What would make it fail: the quiet check dropped from skein-fleet's watch (the wait runs to its 120 s
/// timeout and says the VM is still writing); the cockpit's silence taken for the VM's, or the time it
/// last wrote lost (it is given up on at once, SKEIN-2120); the console read by unit (`journalctl -u`, which
/// files none of the VM's console under skein-fleet.service), so the last line is not shown.
#[test]
fn a_vm_that_says_nothing_is_given_up_on_with_its_last_line() {
    let root = Scratch::temp("skein-fleet-wait-quiet");
    let home = host(&root);
    fs::write(
        console(&home),
        format!(
            "{STARTED}[  OK  ] Started systemd-networkd.service - Network Configuration.\n\
             [ ***  ] A start job is running for docker.service (4min 10s / no limit)\n"
        ),
    )
    .unwrap();
    let (out, took) = wait(&root, &home, &["--quiet", "12", "--timeout", "120"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(took < Duration::from_secs(60), "waited {took:?}: {said}");
    assert!(
        took >= Duration::from_secs(10),
        "waited only {took:?}: {said}"
    );
    assert!(said.contains("has written nothing for 12 s"), "{said}");
    assert!(
        said.contains("A start job is running for docker.service"),
        "{said}"
    );
    assert!(said.contains("skein-fleet log"), "{said}");
}

/// **A VM that keeps writing is waited on, and the wait ends when the cockpit answers**, saying
/// what the VM last said while it waited.
///
/// What would make it fail: progress read from anything but the console's length (a writing VM is
/// given up on at `--quiet`); the cockpit's answer not checked first in each round; or an answer that
/// it is still starting, which it gives here until the last line, taken for one.
#[test]
fn a_vm_that_keeps_writing_is_waited_on_until_its_cockpit_answers() {
    let root = Scratch::temp("skein-fleet-wait-writes");
    let home = host(&root);
    let console = console(&home);
    let answers = home.join("answers");
    let starting = home.join("starting");
    fs::write(&starting, "").unwrap();
    let writer = std::thread::spawn(move || {
        for i in 0..8 {
            let mut text = fs::read_to_string(&console).unwrap();
            text.push_str(&format!("   Compiling crate-{i} v0.1.0\n"));
            fs::write(&console, text).unwrap();
            std::thread::sleep(Duration::from_secs(2));
        }
        fs::write(answers, "").unwrap();
        fs::remove_file(starting).unwrap();
    });
    let (out, took) = wait(&root, &home, &["--quiet", "6", "--timeout", "120"]);
    writer.join().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        took > Duration::from_secs(15),
        "a cockpit that was starting ended it: {said}"
    );
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(said.contains("the cockpit answered HTTP 200"), "{said}");
    assert!(said.contains("it last said:    Compiling crate-"), "{said}");
}

/// **A cockpit that says it is starting is heard, however little the VM writes meanwhile**
/// (SKEIN-2165), and is waited for until it is ready or for `--timeout`.
///
/// What would make it fail: only the console counted, so that a long start is given up on at `--quiet`
/// as a VM that has written nothing.
#[test]
fn a_cockpit_that_is_starting_is_waited_on_while_the_vm_writes_nothing() {
    let root = Scratch::temp("skein-fleet-wait-starting");
    let home = host(&root);
    let starting = home.join("starting");
    fs::write(&starting, "").unwrap();
    fs::write(home.join("answers"), "").unwrap();
    let ready = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(14));
        fs::remove_file(starting).unwrap();
    });
    let (out, took) = wait(&root, &home, &["--quiet", "5", "--timeout", "120"]);
    ready.join().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(took >= Duration::from_secs(12), "waited {took:?}: {said}");
}

/// **A first install that has stopped is given up on at once, with what the VM said and the
/// command it named**, and `skein-fleet status` says the same; one that is trying again is waited
/// on, and so is a stop that a later open door has overtaken.
///
/// What would make it fail: watch_vm not reading the verdict (the wait runs to `--quiet`, 20 s,
/// and says the VM has written nothing); install_verdict keeping a verdict from before the door
/// opened (the second wait gives up); status not printing it.
#[test]
fn a_first_install_that_stopped_ends_the_wait_with_its_reason_and_what_to_run() {
    let root = Scratch::temp("skein-fleet-wait-stopped");
    let home = host(&root);
    fs::write(
        console(&home),
        format!(
            "{STARTED}[  20.1] skein-cockpit[700]: skein-cockpit: the first install tries again in 0 s: it was killed for want of memory (the VM has 984 MiB), so it builds one crate at a time\n\
             [ 400.2] skein-cockpit[700]: skein-cockpit: the first install stopped: it was killed for want of memory again, building one crate at a time; the VM has 984 MiB\n\
             [ 400.2] skein-cockpit[700]: skein-cockpit: to go on: skein-fleet resize --memory 4096\n"
        ),
    )
    .unwrap();
    let (out, took) = wait(&root, &home, &["--quiet", "20", "--timeout", "120"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(took < Duration::from_secs(15), "waited {took:?}: {said}");
    assert!(
        said.contains("the VM's first install has stopped"),
        "{said}"
    );
    assert!(
        said.contains("killed for want of memory again, building one crate at a time"),
        "{said}"
    );
    assert!(
        said.contains("to go on: skein-fleet resize --memory 4096"),
        "{said}"
    );

    let (out, _) = fleet(&root, &home, "status", &[]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("the VM's first install said:"), "{said}");
    assert!(
        said.contains("to go on: skein-fleet resize --memory 4096"),
        "{said}"
    );

    let mut text = fs::read_to_string(console(&home)).unwrap();
    text.push_str("[ 500.0] skein-cockpit[900]: skein: the cockpit's door is open on :7878\n");
    fs::write(console(&home), text).unwrap();
    fs::write(home.join("answers"), "").unwrap();
    let (out, _) = wait(&root, &home, &["--quiet", "20", "--timeout", "120"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{said}");
}

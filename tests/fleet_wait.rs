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
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A home with skein-fleet installed in it, and the stand-ins on a PATH of their own. The console
/// is the file `console` returns, where macOS's launch agent writes it and where the stand-in
/// `journalctl` reads it on Linux; `<home>/answers` makes the cockpit answer HTTP 200.
fn host(root: &Path) -> std::path::PathBuf {
    let home = root.join("home");
    let current = home.join(".local/share/skein-fleet/current");
    fs::create_dir_all(&current).unwrap();
    let shipped = Path::new(env!("CARGO_MANIFEST_DIR")).join("krunboot/install/skein-fleet");
    fs::copy(&shipped, current.join("skein-fleet")).unwrap();
    script(
        &current.join("skein-krun"),
        "[ \"$1\" = status ] && echo 'ok state=booting boot_ms=0 uptime_ms=1000'",
    );
    let bin = root.join("bin");
    let h = home.display();
    script(
        &bin.join("curl"),
        &format!("if [ -e {h}/answers ]; then printf 200; else printf 000; exit 7; fi"),
    );
    script(&bin.join("systemctl"), "exit 0");
    script(
        &bin.join("journalctl"),
        &format!("cat {}", console(&home).display()),
    );
    fs::create_dir_all(console(&home).parent().unwrap()).unwrap();
    fs::write(console(&home), "").unwrap();
    home
}

fn console(home: &Path) -> std::path::PathBuf {
    home.join("Library/Logs/skein-fleet.log")
}

fn wait(root: &Path, home: &Path, args: &[&str]) -> (Output, Duration) {
    let path = format!(
        "{}:{}",
        root.join("bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let began = Instant::now();
    let out = Command::new("sh")
        .arg(home.join(".local/share/skein-fleet/current/skein-fleet"))
        .arg("wait")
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
/// timeout and says the VM is still writing); the console read by unit (`journalctl -u`, which
/// files none of the VM's console under skein-fleet.service), so the last line is not shown.
#[test]
fn a_vm_that_says_nothing_is_given_up_on_with_its_last_line() {
    let root = Scratch::temp("skein-fleet-wait-quiet");
    let home = host(&root);
    fs::write(
        console(&home),
        "[  OK  ] Started systemd-networkd.service - Network Configuration.\n\
         [ ***  ] A start job is running for docker.service (4min 10s / no limit)\n",
    )
    .unwrap();
    let (out, took) = wait(&root, &home, &["--quiet", "6", "--timeout", "120"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(took < Duration::from_secs(60), "waited {took:?}: {said}");
    assert!(said.contains("has written nothing for 6 s"), "{said}");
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
/// given up on at `--quiet`); the cockpit's answer not checked first in each round.
#[test]
fn a_vm_that_keeps_writing_is_waited_on_until_its_cockpit_answers() {
    let root = Scratch::temp("skein-fleet-wait-writes");
    let home = host(&root);
    let console = console(&home);
    let answers = home.join("answers");
    let writer = std::thread::spawn(move || {
        for i in 0..8 {
            let mut text = fs::read_to_string(&console).unwrap();
            text.push_str(&format!("   Compiling crate-{i} v0.1.0\n"));
            fs::write(&console, text).unwrap();
            std::thread::sleep(Duration::from_secs(2));
        }
        fs::write(answers, "").unwrap();
    });
    let (out, _) = wait(&root, &home, &["--quiet", "6", "--timeout", "120"]);
    writer.join().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(said.contains("the cockpit answered HTTP 200"), "{said}");
    assert!(said.contains("it last said:    Compiling crate-"), "{said}");
}

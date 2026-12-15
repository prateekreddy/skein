//! The port claim, `skein-port` (SKEIN-1872), run as a box runs it: the shipped bytes, by
//! `python3`, against a scratch fleet's port drop-boxes (SKEIN-1880) and the kernel's real
//! `/proc/net/tcp`.
//!
//! Every box shares the fleet's one network namespace (no `--unshare-net` in `src/box-session.sh`),
//! so whoever bound Vite's 4173 first was every box's test server. These tests hold the claim to the
//! item's bar: two boxes asking for one port get different ports, and the second is told who holds it.
//!
//! Nothing here touches a live fleet: `SKEIN_FLEET_ROOT` and `SKEIN_HOME` are a scratch directory.

// Linux's: the helper reads `/proc/net/tcp`, which a test below fills with a real listener.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

mod common;

use common::{fixture_port, free_port, Scratch};
use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

const HELPER: &str = include_str!("../src/plugin/bin/skein-port");

/// Where the launcher puts every box's port drop-box (`ports::box_requests_dir`).
const QUEUE: &str = "fleet/.skein/ports/requests";

/// A fleet whose boxes each have the port drop-box the launcher makes for every box.
fn fleet(prefix: &str, boxes: &[&str]) -> Scratch {
    let dir = Scratch::temp(prefix);
    fs::write(dir.path().join("skein-port"), HELPER).unwrap();
    for b in boxes {
        fs::create_dir_all(dir.path().join(QUEUE).join(b)).unwrap();
    }
    dir
}

fn ask(dir: &Path, box_name: &str, port: u16) -> Command {
    let mut c = Command::new("python3");
    c.arg(dir.join("skein-port"))
        .arg(port.to_string())
        .env("SKEIN_BOX", box_name)
        .env("SKEIN_FLEET_ROOT", dir.join("fleet"))
        .env("SKEIN_HOME", dir.join("home"));
    c
}

/// (port printed, stderr), asserting the helper succeeded.
fn granted(out: Output) -> (u16, String) {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "skein-port failed: {stdout}{stderr}");
    let port = stdout
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("skein-port printed no port: {stdout:?} {stderr}"));
    (port, stderr)
}

/// **The item's bar.** Box `a` asks for a free port and gets it; box `b` asks for the same one,
/// before anything has bound it, and gets another, told on stderr that `a` holds it. `a` asking
/// again gets its own port back, so a suite run twice in one box keeps its server's port.
///
/// What would make it fail: the helper not reading other boxes' drop-boxes (`b` gets `a`'s port), or
/// its message leaving out the holder (no `box a`). Both proved by doing them.
#[cfg(target_os = "linux")]
#[test]
fn two_boxes_asking_for_one_port_get_different_ones_and_the_second_hears_who_holds_it() {
    let dir = fleet("skein-port-two", &["a", "b"]);
    // Below the ephemeral range and locked: no sibling's `bind(0)` lands on it before `a` asks.
    let held = fixture_port();
    let asked = held.port;

    let (first, _) = granted(ask(dir.path(), "a", asked).output().unwrap());
    assert_eq!(first, asked, "box a was not given a port nothing held");

    let (second, said) = granted(ask(dir.path(), "b", asked).output().unwrap());
    assert_ne!(second, first, "box b was handed the port box a holds");
    assert!(
        said.contains(&format!("{asked} is held by box a")),
        "box b was not told who holds {asked}: {said}"
    );

    let (again, _) = granted(ask(dir.path(), "a", asked).output().unwrap());
    assert_eq!(again, first, "box a lost its own port to its own claim");
}

/// **A port something listens on is never handed out, claimed or not**: the kernel's table is read,
/// so a server started by hand, or by a box before this helper existed, still counts.
///
/// What would make it fail: the helper not reading `/proc/net/tcp` (it hands out the bound port).
/// Proved by doing it.
#[cfg(target_os = "linux")]
#[test]
fn a_port_something_listens_on_is_not_handed_out_even_unclaimed() {
    let dir = fleet("skein-port-bound", &["a"]);
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let bound = server.local_addr().unwrap().port();

    let (got, said) = granted(ask(dir.path(), "a", bound).output().unwrap());
    assert_ne!(got, bound, "box a was handed a port a server listens on");
    assert!(
        said.contains("no box claimed"),
        "box a was not told why {bound} was passed over: {said}"
    );
    drop(server);
}

/// **Boxes asking at the same moment still get different ports.** The check and the claim are one
/// step under an flock on the shared `requests/` directory.
///
/// What would make it fail: the lock removed, so two boxes both read the port free before either
/// writes. Proved by doing it, with a sleep put between the helper's read and its write for that
/// run alone: the race is too short to lose reliably without one.
#[cfg(target_os = "linux")]
#[test]
fn boxes_asking_at_once_get_different_ports() {
    let names: Vec<String> = (0..8).map(|i| format!("box{i}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let dir = fleet("skein-port-race", &refs);
    // Whoever takes this number, the eight answers must still differ: its taker does not matter.
    let asked = free_port();

    let children: Vec<_> = names
        .iter()
        .map(|n| ask(dir.path(), n, asked).output_spawn())
        .collect();
    let mut ports: Vec<u16> = children
        .into_iter()
        .map(|c| granted(c.wait_with_output().unwrap()).0)
        .collect();
    ports.sort_unstable();
    let before = ports.len();
    ports.dedup();
    assert_eq!(
        ports.len(),
        before,
        "boxes asking at once were handed one port twice: {ports:?}"
    );
}

/// **A claim an hour old on a port nothing listens on holds nothing**, so a box that went away, or
/// a suite that finished, does not keep its port for ever.
///
/// What would make it fail: the age check removed, so the stale claim still holds. Proved by doing
/// it.
#[cfg(target_os = "linux")]
#[test]
fn an_hour_old_claim_on_a_port_nothing_serves_holds_nothing() {
    let dir = fleet("skein-port-stale", &["a", "b"]);
    let held = fixture_port();
    let asked = held.port;
    let claim = dir.path().join(QUEUE).join("a").join(asked.to_string());
    fs::create_dir_all(claim.parent().unwrap()).unwrap();
    fs::write(&claim, "{}").unwrap();
    fs::File::options()
        .write(true)
        .open(&claim)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3601))
        .unwrap();

    let (got, said) = granted(ask(dir.path(), "b", asked).output().unwrap());
    assert_eq!(
        got, asked,
        "an hour-old claim on an idle port still held it: {said}"
    );
}

/// **A claim lands in the box's own port queue and nowhere else, and one left in the jobs
/// drop-box, where claims were kept before SKEIN-1880, holds nothing.**
///
/// What would make it fail: the helper still writing under `.skein/jobs/requests/<box>/ports`
/// (*"box a's claim is not in its port queue"*), or still reading claims there (*"a claim in the
/// jobs drop-box still held"*). Both proved by doing them.
#[cfg(target_os = "linux")]
#[test]
fn a_claim_lands_in_the_boxs_own_port_queue_and_the_jobs_drop_box_is_not_read() {
    let dir = fleet("skein-port-queue", &["a", "b"]);
    let jobs = dir.path().join("fleet/.skein/jobs/requests");
    for b in ["a", "b"] {
        fs::create_dir_all(jobs.join(b)).unwrap();
    }
    let held = fixture_port();
    let asked = held.port;

    let (got, said) = granted(ask(dir.path(), "a", asked).output().unwrap());
    assert_eq!(got, asked, "{said}");
    let claim = dir.path().join(QUEUE).join("a").join(asked.to_string());
    assert!(
        claim.is_file(),
        "box a's claim is not in its port queue at {}: {said}",
        claim.display()
    );
    let filed: serde_json::Value = serde_json::from_str(&fs::read_to_string(&claim).unwrap())
        .expect("a claim is the helper's JSON");
    assert_eq!(filed["box"], "a", "{filed}");
    assert!(
        !jobs.join("a/ports").exists(),
        "box a's claim was also written into its jobs drop-box"
    );

    // A claim of the old shape, fresh, on a port nothing serves: not read, so not held.
    let held_other = fixture_port();
    let other = held_other.port;
    let old = jobs.join("a/ports").join(other.to_string());
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, "{}").unwrap();
    let (got, said) = granted(ask(dir.path(), "b", other).output().unwrap());
    assert_eq!(
        got, other,
        "a claim in the jobs drop-box still held: {said}"
    );
}

trait SpawnPiped {
    fn output_spawn(&mut self) -> std::process::Child;
}

impl SpawnPiped for Command {
    fn output_spawn(&mut self) -> std::process::Child {
        self.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    }
}

//! The shared-file claim, `skein-claim` (SKEIN-1873), run as a box runs it: the shipped bytes, by
//! `python3`, against a scratch fleet's claims drop-boxes (`src/claims.rs`).
//!
//! `~/shared` is one directory for every box of a repo and the last write wins, so two boxes
//! editing one file lose each other's work. These tests hold the claim to the item's bar: two boxes
//! claiming one file see each other's claim, a released claim frees the file, and a claim nobody
//! renewed for an hour holds nothing.
//!
//! Nothing here touches a live fleet: `SKEIN_FLEET_ROOT` and `SKEIN_HOME` are a scratch directory.

mod common;

use common::Scratch;
use std::fs;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime};

const HELPER: &str = include_str!("../src/plugin/bin/skein-claim");
/// The claims queue under the scratch fleet root, as the launcher (`fleet::binds`) spells it.
const QUEUE: &str = "fleet/.skein/claims/requests";

/// A fleet whose boxes each have the claims drop-box the launcher makes for every box, and a shared
/// file for them to edit.
fn fleet(prefix: &str, boxes: &[&str]) -> Scratch {
    let dir = Scratch::temp(prefix);
    fs::write(dir.path().join("skein-claim"), HELPER).unwrap();
    for b in boxes {
        fs::create_dir_all(dir.path().join(QUEUE).join(b)).unwrap();
    }
    fs::create_dir_all(dir.path().join("shared")).unwrap();
    fs::write(dir.path().join("shared/notes.md"), "notes\n").unwrap();
    dir
}

fn command(dir: &Path, box_name: &str, args: &[&str]) -> Command {
    let mut c = Command::new("python3");
    c.arg(dir.join("skein-claim"))
        .args(args)
        .env("SKEIN_BOX", box_name)
        .env("SKEIN_FLEET_ROOT", dir.join("fleet"))
        .env("SKEIN_HOME", dir.join("home"));
    c
}

fn claim(dir: &Path, box_name: &str, args: &[&str]) -> Output {
    command(dir, box_name, args).output().unwrap()
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// **The item's bar.** Box `a` claims a shared file and gets it; box `b` claims the same file, by
/// another spelling of its path, and is refused and told that `a` holds it. `a` claiming again keeps
/// its own claim.
///
/// What would make it fail: the helper not reading other boxes' drop-boxes (`b` gets the file), its
/// message leaving out the holder (no `box a`), or the key taken from the path as typed rather than
/// resolved (`b`'s spelling is another claim). All three proved by doing them.
#[test]
fn two_boxes_claiming_one_file_see_each_others_claim() {
    let dir = fleet("skein-claim-two", &["a", "b"]);
    let file = dir.path().join("shared/notes.md");
    let other_spelling = dir.path().join("shared/../shared/./notes.md");

    let first = claim(dir.path(), "a", &[file.to_str().unwrap()]);
    assert!(
        first.status.success(),
        "box a could not claim a free file: {}",
        said(&first)
    );

    let second = claim(dir.path(), "b", &[other_spelling.to_str().unwrap()]);
    assert_eq!(
        second.status.code(),
        Some(1),
        "box b was given a file box a holds: {}",
        said(&second)
    );
    assert!(
        said(&second).contains("is held by box a"),
        "box b was not told who holds the file: {}",
        said(&second)
    );

    let again = claim(dir.path(), "a", &[file.to_str().unwrap()]);
    assert!(
        again.status.success(),
        "box a lost the file to its own claim: {}",
        said(&again)
    );
}

/// **A released claim frees the file**: once `a` releases, `b`'s claim succeeds.
///
/// What would make it fail: release leaving the claim in place. Proved by doing it.
#[test]
fn a_released_claim_frees_the_file() {
    let dir = fleet("skein-claim-release", &["a", "b"]);
    let file = dir.path().join("shared/notes.md");
    let file = file.to_str().unwrap();

    assert!(claim(dir.path(), "a", &[file]).status.success());
    assert_eq!(
        claim(dir.path(), "b", &[file]).status.code(),
        Some(1),
        "a's claim did not hold"
    );

    let released = claim(dir.path(), "a", &["--release", file]);
    assert!(
        released.status.success(),
        "a could not release: {}",
        said(&released)
    );

    let after = claim(dir.path(), "b", &[file]);
    assert!(
        after.status.success(),
        "box b was still refused after box a released: {}",
        said(&after)
    );
}

/// **Two boxes claiming one file at once: the second waits for the first, and is told of it.** The
/// check and the claim are one step under an flock on the shared `requests/` directory. This test
/// is the first box: it holds the lock, writes `b`'s claim, and lets go.
///
/// What would make it fail: the lock removed, so `a` reads the file free and claims it while `b` is
/// still claiming, and both are told it is theirs. Proved by doing it.
#[test]
fn a_claim_waits_for_one_being_made_and_is_then_refused() {
    let dir = fleet("skein-claim-race", &["a", "b"]);
    let file = dir.path().join("shared/notes.md");
    let file = file.to_str().unwrap();

    // `b`'s claim as `b` writes it, put aside until its moment.
    assert!(claim(dir.path(), "b", &[file]).status.success());
    let made = fs::read_dir(dir.path().join(QUEUE).join("b"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let aside = dir.path().join("b-claim");
    fs::rename(&made, &aside).unwrap();

    let queue = fs::File::open(dir.path().join(QUEUE)).unwrap();
    // SAFETY: `flock` on a descriptor `queue` owns, which outlives both calls.
    assert_eq!(unsafe { libc::flock(queue.as_raw_fd(), libc::LOCK_EX) }, 0);
    let mut a = command(dir.path(), "a", &[file])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Long for a claim nothing holds up, which takes a few hundredths of a second. A machine too
    // busy to start python in this time hides the fault; it cannot make one.
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until && a.try_wait().unwrap().is_none() {
        std::thread::sleep(Duration::from_millis(20));
    }
    let waited = a.try_wait().unwrap().is_none();
    fs::rename(&aside, &made).unwrap();
    // SAFETY: as above.
    assert_eq!(unsafe { libc::flock(queue.as_raw_fd(), libc::LOCK_UN) }, 0);
    let out = a.wait_with_output().unwrap();
    assert!(
        waited,
        "box a claimed the file while another claim was being made: {}",
        said(&out)
    );
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert!(said(&out).contains("is held by box b"), "{}", said(&out));
}

/// **A claim nobody renewed for an hour holds nothing**, so a box that went away without releasing
/// does not keep the file for ever.
///
/// What would make it fail: the age check removed, so the stale claim still holds. Proved by doing
/// it.
#[test]
fn a_claim_an_hour_old_holds_nothing() {
    let dir = fleet("skein-claim-stale", &["a", "b"]);
    let file = dir.path().join("shared/notes.md");
    let file = file.to_str().unwrap();

    assert!(claim(dir.path(), "a", &[file]).status.success());
    let claims = dir.path().join(QUEUE).join("a");
    let entries: Vec<_> = fs::read_dir(&claims).unwrap().collect();
    assert_eq!(
        entries.len(),
        1,
        "box a's claim was not one file in its drop-box"
    );
    let held = entries.into_iter().next().unwrap().unwrap().path();
    assert_eq!(
        claim(dir.path(), "b", &[file]).status.code(),
        Some(1),
        "a's fresh claim did not hold"
    );

    fs::File::options()
        .write(true)
        .open(&held)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3601))
        .unwrap();
    let after = claim(dir.path(), "b", &[file]);
    assert!(
        after.status.success(),
        "an hour-old claim still held the file: {}",
        said(&after)
    );
}

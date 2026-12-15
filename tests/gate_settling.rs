//! An act settles every remembered answer it makes wrong, whichever gate holds it.
//!
//! `tests/fleet_launch/` covers the liveness gate for the three box acts. This covers the wrapper
//! itself, `fleet::disturbing`, on its unhappy paths, against the disk gate. It was written against
//! the sandbox listing, for the two *sandbox* acts; both are gone from skein — the resize with
//! SKEIN-1811, the create with the route that was its only caller (SKEIN-1826) — and with them the
//! last act that declared that listing, so the listing left `Remembered` (SKEIN-1835). The disk
//! gate is the one every box act still declares (`act::Act::disturbs`), and the one whose
//! remembered answer lasts longest: five minutes.
//!
//! **Through `tests/` for the same reason as the others.** `cfg!(test)` is false for the library
//! these tests link, so the gates are live here and disabled in unit tests — a missing settle is
//! invisible inside the crate.
//!
//! **Read exactly once after the act.** A `Gate` serves its last good answer while refreshing behind
//! the caller, so a second read can be answered by the refresh the first one started — which hides
//! precisely the staleness under test. Every assertion here is one read.

mod common;

use common::{env_lock, env_pins, EnvPins, Scratch};
use skein::fleet::{disturbing, ensure_box_session, fleet_disk_usage, fleet_liveness, Remembered};
use std::path::PathBuf;

const BOX: &str = "gate-box";

/// Set up a scratch fleet holding one box with something on its disk, and the disk gate warm and
/// right about it.
///
/// The pins come back **last** in the tuple so they drop **first**: bindings from one `let` are
/// dropped in reverse, so the variables stop naming the scratch root before the scratch root is
/// removed.
fn stage(what: &str) -> (Scratch, PathBuf, EnvPins) {
    let root = Scratch::boxes(&format!("skein-gate-{what}"));
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"));
    let tree = root.join("boxes").join(BOX).join("tree");
    std::fs::create_dir_all(&tree).unwrap();
    std::fs::write(tree.join("file"), vec![b'x'; 4096]).unwrap();
    // The gate is process-global and these tests run in one process, so the previous test's answer
    // is exactly the kind of remembered value they are about. Each starts from nothing remembered —
    // which is the one thing a test may do that production must not: the world it is about to warm
    // the gate with is the world it just built.
    disturbing(&[Remembered::BoxDisk], || {});
    let box_dir = root.join("boxes").join(BOX);
    (root, box_dir, pins)
}

/// An act that **fails** settles what it disturbed, which is the path a call at the end would miss.
///
/// This is the wrapper itself, against a real gate and a real change in the world — not a
/// particular act, because the acts are the thing that keeps changing: the fleet create and
/// `resize_fleet` were both wrapped, and both are deleted (SKEIN-1826, SKEIN-1811). What the
/// wrapper buys is every path out that is not the happy one — and a test that passes either way is
/// not a test.
///
/// **What makes this fail**: `Remembered::BoxDisk` forgetting anything but the disk gate, or
/// nothing. The box's figure then outlives the box.
#[test]
fn an_act_that_fails_still_settles_what_it_disturbed() {
    let _env = env_lock();
    let (_root, box_dir, _pins) = stage("failing");

    assert!(
        fleet_disk_usage().contains_key(BOX),
        "the gate must start warm and right: the box is on the disk"
    );

    // The world changes and the act then fails — a removal that got as far as the disk and then
    // could not finish its bookkeeping. The remembered figure is wrong from this moment and
    // nothing else is going to notice for five minutes.
    let failed: Result<(), String> = disturbing(&[Remembered::BoxDisk], || {
        std::fs::remove_dir_all(&box_dir).unwrap();
        Err("it fell over after doing the thing".into())
    });
    assert!(failed.is_err());

    // One read, and no forget in between.
    let after = fleet_disk_usage();
    assert!(
        !after.contains_key(BOX),
        "an act that failed left the disk gate remembering a box that is gone: {after:?}"
    );
}

/// A panic settles it too. A `?` is the common path and a panic is the one a pair of calls loses.
///
/// **What makes this fail**: settling after `act()` returns instead of in the guard's `Drop`, which
/// is the only code an unwinding panic still runs. The failing act above stays green under that
/// change, since an `Err` is a return; this is the test that tells the two apart.
#[test]
fn a_panic_inside_an_act_still_settles_what_it_disturbed() {
    let _env = env_lock();
    let (_root, box_dir, _pins) = stage("panicking");
    assert!(fleet_disk_usage().contains_key(BOX));

    let fell_over = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        disturbing(&[Remembered::BoxDisk], || {
            std::fs::remove_dir_all(&box_dir).unwrap();
            panic!("the doer fell over mid-act");
        })
    }));
    assert!(fell_over.is_err());

    let after = fleet_disk_usage();
    assert!(
        !after.contains_key(BOX),
        "a panic left the disk gate remembering a box that is gone: {after:?}"
    );
}

/// A relaunch that fails **after its launch** still settles liveness (SKEIN-1893).
///
/// `ensure_box_session` brings back a box whose tmux server is gone. Its settle used to be a bare
/// invalidate after the placement record was written, so the `?`s between the launch and the record
/// — the anchor unread, the stamp refused, the record unwritten — all left before it, with a new
/// server running that the sweep had last seen dead. The next board read then served "stopped",
/// and the next attach went through the relaunch again.
///
/// The launch here is the seam's: it brings up a listener on the box's socket, which is what the
/// sweep asks for a box with no stamped anchor, and then prints no `SKEIN_ANCHOR`, so the step after
/// it fails. **What makes this fail**: the settle after the record instead of around the stretch
/// from the launch on — the read below is then the warm "dead" answer from before.
#[test]
fn a_relaunch_that_fails_after_its_launch_still_settles_liveness() {
    const RELAUNCHED: &str = "relaunch-box";
    let _env = env_lock();
    let root = Scratch::temp("skein-gate-relaunch");
    let fleet = root.join("boxes");
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", &fleet)
        // Docker and the cgroup tree are not what this asserts, and the launch names both.
        .set("SKEIN_TEST_DOCKER", "/dev/null/docker")
        .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
    std::fs::create_dir_all(root.join("skein")).unwrap();
    std::fs::write(
        root.join("skein").join("config.json"),
        r#"{ "fleet_sandbox": "skein-fleet" }"#,
    )
    .unwrap();
    let dir = fleet.join(RELAUNCHED);
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("session.sock");
    // No stamp, so the sweep decides this box by its socket, which nothing is listening on yet.
    skein::place::record_place(
        RELAUNCHED,
        &skein::place::PlaceRecord {
            sandbox: "skein-fleet".into(),
            home: dir.join("home").to_string_lossy().into_owned(),
            tree: dir.join("tree").to_string_lossy().into_owned(),
            sock: sock.to_string_lossy().into_owned(),
            ..Default::default()
        },
    )
    .unwrap();
    // It belongs to no repository, and an uncovered box is refused a relaunch unless allowed.
    let name = skein::util::Name::new(RELAUNCHED).unwrap();
    skein::fleet::allow_uncovered(&name, true).unwrap();

    let listening = std::sync::Arc::new(std::sync::Mutex::new(None));
    let held = listening.clone();
    let launched_at = sock.clone();
    let _stood_in = skein::place::seam::install(Box::new(move |argv: &[String]| {
        let all = argv.join(" ");
        let answer = if all.contains("tree=0; sess=0") {
            // A tree and no session: the relaunch is owed.
            "echo 10"
        } else if all.contains("SKEIN_FLEET_LIMITS") {
            // The launch: a server comes up, and the launcher's report never names its anchor.
            *held.lock().unwrap() =
                Some(std::os::unix::net::UnixListener::bind(&launched_at).expect("a listener"));
            "echo launched"
        } else {
            ":"
        };
        Some(vec![
            "sh".to_string(),
            "-c".into(),
            format!("cat >/dev/null; {answer}"),
        ])
    }));

    // Nothing remembered from the previous test, then warm and right: the box is down.
    disturbing(&[Remembered::BoxLiveness], || {});
    assert_eq!(
        fleet_liveness().get(RELAUNCHED),
        Some(&false),
        "the gate must start warm and right: nothing is listening on the box's socket"
    );

    let failed = ensure_box_session(&name);
    assert!(
        failed.is_err(),
        "the step after the launch was meant to fail: {failed:?}"
    );
    assert!(
        listening.lock().unwrap().is_some(),
        "the launch never ran, so nothing below is about a step after it: {failed:?}"
    );

    // One read, and no forget in between.
    assert_eq!(
        fleet_liveness().get(RELAUNCHED),
        Some(&true),
        "a relaunch that failed after its launch left the gate saying the box is down"
    );
}

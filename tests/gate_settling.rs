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
use skein::fleet::{disturbing, fleet_disk_usage, Remembered};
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

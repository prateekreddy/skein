//! An act settles every remembered answer it makes wrong, whichever gate holds it.
//!
//! `tests/fleet_launch/` covers the liveness gate for the three box acts. This covers the wrapper
//! itself, `fleet::disturbing`, on its unhappy paths, against the disk gate. It was written against
//! the sandbox listing, for the two *sandbox* acts; both are gone from skein — the resize with
//! SKEIN-1811, the create with the route that was its only caller (SKEIN-1826) — and with them the
//! last act that declared that listing, so the listing left `Remembered` (SKEIN-1835). The disk
//! gate is the one whose remembered answer lasts longest: five minutes.
//!
//! **And each box path's declaration** (SKEIN-1893): a start, a stop, a destroy and a relaunch
//! settle what `operation::BoxLifecycle` declares, through `fleet::performing`, so a gate dropped
//! from a row is a gate that path stops settling. One test per path, each reading the gate once.
//!
//! **Through `tests/` for the same reason as the others.** `cfg!(test)` is false for the library
//! these tests link, so the gates are live here and disabled in unit tests — a missing settle is
//! invisible inside the crate.
//!
//! **Read exactly once after the act.** A `Gate` serves its last good answer while refreshing behind
//! the caller, so a second read can be answered by the refresh the first one started — which hides
//! precisely the staleness under test. Every assertion here is one read.

mod common;

use common::{env_lock, env_pins, EnvPins, Scratch, NO_WARDEN};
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
/// from the launch on, or `BoxLiveness` dropped from `BoxLifecycle::Relaunch` — the read below is
/// then the warm "dead" answer from before.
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
            return skein::place::seam::nothing(
                argv,
                &[
                    common::crossings::FLEET,
                    common::crossings::INSTALL,
                    common::crossings::START,
                    common::crossings::READINGS,
                ],
            );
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

/// A placed box with a tree on the disk and, when `live`, a listener on its socket, which is what
/// the sweep asks for a box whose record has no stamped anchor. The listener is handed back in a
/// slot the seam can empty, so a stand-in stop or destroy can end the "server".
///
/// The pins come back **last** so they drop first, as in [`stage`].
fn place_one(
    what: &str,
    name: &str,
    live: bool,
) -> (
    Scratch,
    std::sync::Arc<std::sync::Mutex<Option<std::os::unix::net::UnixListener>>>,
    EnvPins,
) {
    let root = Scratch::temp(&format!("skein-gate-{what}"));
    let fleet = root.join("boxes");
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", &fleet)
        .set("SKEIN_WARDEN", NO_WARDEN)
        // Docker and the cgroup tree are not what this asserts, and the box scripts name both.
        .set("SKEIN_TEST_DOCKER", "/dev/null/docker")
        .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
    std::fs::create_dir_all(root.join("skein")).unwrap();
    std::fs::write(
        root.join("skein").join("config.json"),
        r#"{ "fleet_sandbox": "skein-fleet" }"#,
    )
    .unwrap();
    let dir = fleet.join(name);
    std::fs::create_dir_all(dir.join("tree")).unwrap();
    std::fs::write(dir.join("tree").join("file"), vec![b'x'; 4096]).unwrap();
    let sock = dir.join("session.sock");
    skein::place::record_place(
        name,
        &skein::place::PlaceRecord {
            sandbox: "skein-fleet".into(),
            home: dir.join("home").to_string_lossy().into_owned(),
            tree: dir.join("tree").to_string_lossy().into_owned(),
            sock: sock.to_string_lossy().into_owned(),
            ..Default::default()
        },
    )
    .unwrap();
    let listener = live.then(|| std::os::unix::net::UnixListener::bind(&sock).expect("a listener"));
    // Nothing remembered from the previous test: the world these gates are about to be warmed with
    // is the one just built.
    disturbing(&[Remembered::BoxLiveness, Remembered::BoxDisk], || {});
    (
        root,
        std::sync::Arc::new(std::sync::Mutex::new(listener)),
        pins,
    )
}

/// A stop settles liveness, because `BoxLifecycle::Stop` declares it (SKEIN-1893).
///
/// `sandbox::stop_box` used to name its own list to the wrapper; it now reads the declaration, so
/// the declaration is what this exercises. The stop is the seam's: it ends the listener the sweep
/// was answering from. **What makes this fail**: `BoxLiveness` dropped from `BoxLifecycle::Stop` —
/// the read below is then the warm "running" answer from before the stop.
#[test]
fn a_stop_settles_what_its_declaration_names() {
    const STOPPED: &str = "stop-box";
    let _env = env_lock();
    let (_root, listening, _pins) = place_one("stop", STOPPED, true);
    let held = listening.clone();
    let _stood_in = skein::place::seam::install(Box::new(move |argv: &[String]| {
        if argv.join(" ").contains("cgroup.kill") {
            held.lock().unwrap().take();
        }
        skein::place::seam::nothing(argv, &[common::crossings::STOP])
    }));
    assert_eq!(
        fleet_liveness().get(STOPPED),
        Some(&true),
        "the gate must start warm and right: the box's socket is listening"
    );

    skein::sandbox::stop_box(
        &skein::util::Name::new(STOPPED).unwrap(),
        skein::reports::StopReason::Cockpit,
    )
    .expect("the stop");
    assert!(
        listening.lock().unwrap().is_none(),
        "the stop script never reached the seam, so nothing below is about a stop"
    );

    assert_eq!(
        fleet_liveness().get(STOPPED),
        Some(&false),
        "a stop left the liveness gate saying the box is running"
    );
}

/// A destroy settles liveness and the disk, both of which `BoxLifecycle::Destroy` declares
/// (SKEIN-1893).
///
/// The destroy script is the seam's: it ends the listener and removes the box's directory, which is
/// what the real one does to the tree. **What makes this fail**: either gate dropped from
/// `BoxLifecycle::Destroy`. Without `BoxLiveness` the first read is the warm "running"; without
/// `BoxDisk` the second still charges the gone box its 4 KiB.
#[test]
fn a_destroy_settles_what_its_declaration_names() {
    const DESTROYED: &str = "destroy-box";
    let _env = env_lock();
    let (root, listening, _pins) = place_one("destroy", DESTROYED, true);
    let held = listening.clone();
    let dir = root.join("boxes").join(DESTROYED);
    let _stood_in = skein::place::seam::install(Box::new(move |argv: &[String]| {
        if argv.join(" ").contains("; rm -rf ") {
            held.lock().unwrap().take();
            std::fs::remove_dir_all(&dir).unwrap();
        }
        skein::place::seam::nothing(argv, &[common::crossings::DELETE])
    }));
    assert_eq!(fleet_liveness().get(DESTROYED), Some(&true));
    assert!(
        fleet_disk_usage().contains_key(DESTROYED),
        "the gate must start warm and right: the box is on the disk"
    );

    skein::sandbox::destroy_box(&skein::util::Name::new(DESTROYED).unwrap()).expect("the destroy");
    assert!(
        listening.lock().unwrap().is_none(),
        "the destroy script never reached the seam, so nothing below is about a destroy"
    );

    // One read of each gate.
    assert_ne!(
        fleet_liveness().get(DESTROYED),
        Some(&true),
        "a destroy left the liveness gate saying the box is running"
    );
    assert!(
        !fleet_disk_usage().contains_key(DESTROYED),
        "a destroy left the disk gate charging a box that is gone"
    );
}

/// **The board does not wait for the walk of the fleet's disk that a start owes** (SKEIN-2059): it
/// is served at once with the last walk's figures, and the walk runs behind it. Every start and
/// every delete owes one, and it takes as long as the fleet is large.
///
/// A box made since the last walk tells the two apart. The one read after the start settles has no
/// figure for it, and a read that had waited for the walk would have; it has one soon after.
/// **What makes this fail**: `load_views` reading `fleet_disk_measured`, or `fleet_disk_shown`
/// waiting for an answer skein has dropped; or the walk not being asked for behind it, when the
/// figure never comes.
#[test]
fn the_board_after_a_start_does_not_wait_for_the_walk_it_owes() {
    const OLD: &str = "shown-old";
    const NEW: &str = "shown-new";
    let _env = env_lock();
    let (root, _none, _pins) = place_one("shown", OLD, false);
    // The board also reads the sandbox's figures, which are not what this asserts.
    let _stood_in = skein::place::seam::expecting(&[common::crossings::READINGS]);
    let boxes = root.join("boxes");
    assert!(
        fleet_disk_usage().contains_key(OLD),
        "the gate must start warm and right: the box is on the disk"
    );
    let figure = |name: &str| {
        skein::board::load_views()
            .into_iter()
            .find(|v| v.name == name)
            .unwrap_or_else(|| panic!("{name} is not on the board"))
            .disk_mb
    };

    let made = |name: &str| {
        let dir = boxes.join(name);
        std::fs::create_dir_all(dir.join("tree")).unwrap();
        std::fs::write(dir.join("tree").join("file"), vec![b'x'; 4096]).unwrap();
        let old = skein::place::shared_record(OLD).unwrap();
        skein::place::record_place(name, &old).unwrap();
    };
    made(NEW);
    skein::fleet::settle(skein::operation::BoxLifecycle::Start);

    assert_eq!(
        figure(NEW),
        None,
        "the board waited for a walk of the whole fleet"
    );
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while figure(NEW).is_none() {
        assert!(
            std::time::Instant::now() < until,
            "the walk the start owed never came"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(figure(OLD).is_some());
}

/// The cockpit's create settles what `BoxLifecycle::Start` declares, in the server, when the child
/// `skein start` has ended (SKEIN-1887, SKEIN-1893).
///
/// `fleet::settle` is the server's half: the child's own `performing` settled the child's gates,
/// which are not the ones the board reads. Here the "child" is the box appearing between the warm
/// reads and the settle. `tests/fleet_launch/start.rs` covers `start_box` itself, on a real
/// namespace. **What makes this fail**: either gate dropped from `BoxLifecycle::Start`.
#[test]
fn a_create_another_process_ran_is_settled_by_its_declaration() {
    const CREATED: &str = "create-box";
    let _env = env_lock();
    let (root, _none, _pins) = place_one("create", CREATED, false);
    // Before the create: nothing of it on the disk, and nothing listening.
    let dir = root.join("boxes").join(CREATED);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(fleet_liveness().get(CREATED), None);
    assert!(
        !fleet_disk_usage().contains_key(CREATED),
        "the gate must start warm and right: nothing of the box is on the disk yet"
    );

    // What the child did.
    std::fs::create_dir_all(dir.join("tree")).unwrap();
    std::fs::write(dir.join("tree").join("file"), vec![b'x'; 4096]).unwrap();
    let _server = std::os::unix::net::UnixListener::bind(dir.join("session.sock")).unwrap();

    skein::fleet::settle(skein::operation::BoxLifecycle::Start);

    assert_eq!(
        fleet_liveness().get(CREATED),
        Some(&true),
        "a create left the liveness gate without the box it made"
    );
    assert!(
        fleet_disk_usage().contains_key(CREATED),
        "a create left the disk gate without a figure for the tree it cloned"
    );
}

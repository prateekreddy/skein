//! Whether the fleet is up, remembered behind a gate, and what a disturbing act forgets.

use super::*;

/// Micro-cache over the fleet's liveness sweep: the board asks per box, and a refresh must not become one `sbx exec` per box per tick. A
/// [`crate::util::Gate`] for the same reason too — see the note there — since this is the `sbx exec` skein
/// runs most often, and the one that kept a slow daemon slow.
pub(super) static LIVENESS_GATE: crate::util::Gate<std::collections::HashMap<String, bool>> =
    crate::util::Gate::new();

/// Forget the remembered sweep, so the next caller waits for the truth instead of being handed the
/// last picture.
///
/// Every act that changes what the sweep would see goes through [`performing`] rather than calling
/// this at the end of its own body — see the note there for why the end of an act turned out not to
/// be one place.
///
/// That serve-stale behaviour is deliberate and worth keeping — it is what stops the board blanking
/// on a slow tick — which is exactly why the caller who knows better has to say so. It is also the
/// one property that couples acting to observing: without it the board shows the value from before
/// the act, which is the thing anybody who just pressed a button is looking straight at.
///
/// Restarting the *agent* inside a box is deliberately not one of these: the tmux server is what
/// liveness reads, and it survives — the box was running before and is running after.
///
/// Public for the case that is outside skein: something *else* stopped a box, so the gate is
/// holding an answer that is not merely stale but wrong.
///
/// The integration test needs it because `cfg!(test)` is false from `tests/`: the library it links
/// was built without it, so the "no gate under test" escape inside this module does not apply there,
/// and one test was being served the previous test's fleet.
pub fn forget_fleet_liveness() {
    LIVENESS_GATE.invalidate();
}

impl Remembered {
    fn forget(self) {
        use crate::reconcile::{happened, Happened};
        match self {
            Remembered::BoxLiveness => LIVENESS_GATE.invalidate(),
            Remembered::BoxDisk => DISK_GATE.invalidate(),
            Remembered::FleetResources => RESOURCE_GATE.invalidate(),
        }
        happened(match self {
            Remembered::BoxLiveness => Happened::Boxes,
            Remembered::BoxDisk | Remembered::FleetResources => Happened::Disk,
        });
    }
}

/// Run an act, and settle everything it makes wrong however it ends.
///
/// General over the gates, and the reason it is general: a wrapper per gate is the shape that lets
/// a third gate be forgotten. An act says what it disturbs, in one place, and the guard settles all
/// of it on `Drop` — so early return, `?` and a panic are all covered, and adding a branch to an act
/// cannot reintroduce the bug. Production reaches it through [`performing`], which takes the list
/// from a declaration rather than the call site.
pub fn disturbing<T>(what: &[Remembered], act: impl FnOnce() -> T) -> T {
    struct Settle<'a>(&'a [Remembered]);
    impl Drop for Settle<'_> {
        fn drop(&mut self) {
            for remembered in self.0 {
                remembered.forget();
            }
        }
    }
    let _settle = Settle(what);
    act()
}

/// Run what performs `act`, and settle what it declares it disturbs however it ends (SKEIN-1887).
///
/// [`disturbing`] with the list taken from the declaration rather than written at the call site, so
/// the declaration is the mechanism: drop a gate from a row and that act stops settling it, which
/// `tests/gate_settling.rs` reads back for each box path. `act` is an Act (`act::Act`) or an
/// Operation's doer (`operation::BoxLifecycle`), because settling belongs to acting in general
/// (SKEIN-1893): before this, a start read its declaration while a stop, a destroy and a relaunch
/// each wrote their own list here, and the relaunch's was two bare invalidates.
///
/// A wrapper rather than a line at the end of each act, because **the end of an act is not one
/// place**. Every box path had a return the invalidation sat after: `stop_box` left by two branches
/// and only the shared one said anything, `destroy_box` by three, `start_box` carries a `?` on
/// nearly every line of its inner half, and the relaunch one on each step between its launch and
/// its settle. A guard that settles on `Drop` is passed through by all of them — early return, `?`,
/// and a panic alike.
///
/// Deliberately settles on failure too. A half-run act is the case where the remembered answer is
/// *most* likely wrong: a start that died after its session came up leaves a box the sweep has never
/// seen, and the gate would keep saying so.
pub fn performing<T>(act: impl crate::signal::Disturbs, run: impl FnOnce() -> T) -> T {
    disturbing(act.disturbs(), run)
}

/// Settle what `act` declares it disturbs, in this process, for an act some other process performed.
///
/// A gate is one process's memory. The cockpit's create runs `skein start` as a child (`act::begin`),
/// and the child's own [`performing`] settles the child's gates and not the server's, so the server
/// says this when the child has ended.
pub fn settle(act: impl crate::signal::Disturbs) {
    performing(act, || ())
}

/// Which boxes in the fleet sandbox have a live session, in one pass over the whole fleet.
///
/// A shared box's liveness *is* its tmux server: box alive ⇔ server alive ⇔ namespace joinable. That
/// question cannot be answered from the host. The anchor pid belongs to the sandbox's pid namespace,
/// so `/proc/<pid>` on the host asks about an unrelated process — and on macOS there is no `/proc`
/// at all, which reported every running box as stopped. Skein runs in the fleet now, where that
/// `/proc` is the local one, so the sweep is a read rather than the `sbx exec` it used to choose
/// between (SKEIN-521, SKEIN-615).
///
/// Every box at once because the board refreshes all of them, and a stopped sandbox answers for none
/// of them: an empty map means "cannot tell", which the caller reports rather than inventing.
pub fn fleet_liveness() -> std::collections::HashMap<String, bool> {
    let sandbox = fleet_sandbox();
    let fresh = if cfg!(test) {
        Duration::ZERO
    } else {
        Duration::from_millis(1500)
    };
    LIVENESS_GATE
        .get(fresh, move || {
            // The anchors skein holds, so the sweep can ask `/proc` about the process it recorded
            // rather than asking each box's socket whether *something* is listening on it.
            //
            // **A census that failed costs anchors, not boxes** (SKEIN-360). A box with no anchor
            // is asked by its socket in `local_liveness`, which lists the fleet root itself — so a
            // record that could not be read, or a `places` that could not be listed, puts those
            // boxes (or all of them) on the older question rather than off the map. The socket is
            // the less exact answer, never the absent one, so there is nothing to refuse here.
            let anchors: Vec<(String, u32, String, u64)> = crate::place::placed_boxes(&sandbox)
                .map(|placed| placed.boxes)
                .unwrap_or_default()
                .into_iter()
                .map(|(name, record)| {
                    let name = name.to_string();
                    (name, record.ns_pid, record.generation, record.ns_start)
                })
                .collect();
            // In-fleet `/proc` and the boxes' sockets are local, so the sweep is a read and a
            // connect rather than an exec (SKEIN-60). Still one pass for the whole fleet: the
            // anchors are gathered once above and the undecided boxes come from one directory
            // listing, so this stays `Scale::PerPass`.
            Some(crate::place::local_liveness(&fleet_root(), &anchors))
        })
        .unwrap_or_default()
}

/// **Whether skein knows that box `name` is not running** (SKEIN-2095): the sweep says so, or
/// skein never placed it. `false` is a box that runs or one the sweep could not tell about, and the
/// two are never the same as stopped: whoever says "it is not running", or acts on it, asks this.
pub fn known_stopped(name: &str) -> bool {
    is_up(name) == Some(false)
}

/// **Whether box `name` is running**, or `None` when skein cannot tell. A box that was never placed,
/// or was deleted, is not running.
pub fn is_up(name: &str) -> Option<bool> {
    up_in(&fleet_liveness(), name)
}

/// [`is_up`] over one sweep. The record is asked for by its file being there, since one that does not
/// read is of a box that may be working.
fn up_in(live: &std::collections::HashMap<String, bool>, name: &str) -> Option<bool> {
    let gone = || crate::place::place_recorded_at(name).is_none();
    live.get(name).copied().or_else(|| gone().then_some(false))
}

/// **Which of `names` an act that must leave none of them running has to stop** (an archive, a
/// move, a rollback): each not [`known_stopped`] (SKEIN-2070). Passing over one skein could not tell
/// about would archive or pack a box that is still writing; stopping one that was already stopped
/// ends nothing.
///
/// Looked at now, not remembered: a box that came up since the last look would be passed over, and its
/// own start asks whether its repo was archived only once it is up (`Start::unless_archived`).
pub fn may_be_running(names: impl IntoIterator<Item = String>) -> Vec<String> {
    forget_fleet_liveness();
    let live = fleet_liveness();
    names
        .into_iter()
        .filter(|name| up_in(&live, name) != Some(false))
        .collect()
}

/// [`may_be_running`] of every box of this fleet, for an act on the whole of it (a move, a rollback).
/// A box whose placement record cannot be read is one of them, since it may be this fleet's and
/// working. `Err` when the records cannot be listed at all.
pub fn fleet_may_be_running() -> Result<Vec<String>, String> {
    let mut names: std::collections::BTreeSet<String> = fleet_liveness().into_keys().collect();
    let placed = crate::place::placed_boxes(&crate::place::fleet_sandbox())?;
    names.extend(placed.names().map(|name| name.to_string()));
    Ok(may_be_running(names))
}

/// Whether a box was placed, started or removed at `since` or later, by the records kept of each.
pub fn placed_or_started_since(since: std::time::SystemTime) -> bool {
    let written = |dir: std::path::PathBuf| crate::util::written_since(&dir, since);
    written(crate::state::places::dir(&crate::config::skein_home()))
        || written(crate::state::starts::dir(&crate::config::skein_home()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A placed box skein could not look at is one an archive or a move stops** (SKEIN-2070), and
    /// one it knows to be stopped is not. The first has a socket this process may not connect to.
    ///
    /// What would make it fail: only the boxes the sweep calls running listed, which passes over a
    /// box that may still be writing; or every box with no answer, one skein never placed included.
    #[test]
    fn a_box_skein_could_not_look_at_is_one_to_stop() {
        use std::os::unix::fs::PermissionsExt as _;
        // SAFETY: takes nothing and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            crate::testutil::skip("root may connect to any socket");
            return;
        }
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        let root = dir.join("fleet");
        pins.set("SKEIN_HOME", dir.join("skein"))
            .set("SKEIN_FLEET_ROOT", &root);
        let mut config = load_config();
        config.fleet_sandbox = "skein-fleet".into();
        save_config(&config).unwrap();
        for name in ["barred", "stopped"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
            let record = crate::place::PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 4242,
                ..Default::default()
            };
            crate::place::record_place(name, &record).unwrap();
        }
        let sock = root.join("barred/session.sock");
        let _listening = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o000)).unwrap();

        let asked = ["barred", "stopped", "never-placed"].map(String::from);
        assert_eq!(may_be_running(asked), ["barred"]);
    }

    /// **A move or rollback of the whole fleet stops a box whose placement record cannot be read, and
    /// goes no further when no record can be listed** (SKEIN-2174).
    ///
    /// What would make it fail: only the boxes with a readable record listed, or a `places` that
    /// cannot be listed read as a fleet of none.
    #[test]
    fn a_box_with_an_unreadable_record_is_one_a_fleet_move_stops() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        let home = dir.join("skein");
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        // No directory of its own, so the sweep has no answer about it.
        std::fs::create_dir_all(dir.join("fleet")).unwrap();
        let places = crate::state::places::dir(&home);
        std::fs::create_dir_all(&places).unwrap();
        std::fs::write(crate::state::places::record(&home, "web-main"), "{ \"sandb").unwrap();
        assert_eq!(fleet_may_be_running().unwrap(), ["web-main"]);

        std::fs::remove_dir_all(&places).unwrap();
        std::fs::write(&places, "not a directory").unwrap();
        assert!(fleet_may_be_running().is_err());
    }
}

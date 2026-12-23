//! `heal_fleet`: the repairs a running fleet gets on every tick.

use super::*;

/// Bring a fleet that already exists into line with the skein that has just started.
///
/// A fleet sandbox is long-lived and skein is not: the sandbox keeps the launcher and the cgroup
/// ceilings it was last given, and nothing about restarting the server replaced either. So an
/// upgrade landed in a state where the *host* had one skein and the *sandbox* had the last one's
/// idea of how to start a box — and where the two disagree about the spec they pass between them,
/// every box in that fleet stops starting until something reinstalls the launcher. That happened:
/// a launcher that could not read `docker=max/max` exited before tmux, so each reconnect found no
/// session, and the stale anchor pid it then entered read as `nsenter: cannot open
/// /proc/<pid>/ns/user` — an error about namespaces, for a fleet that needed a file copied.
///
/// Repairing it on server start rather than on the settings save that changed the number, because
/// the mismatch is not caused by a setting: it is caused by *this binary* being newer than the copy
/// out there, which is exactly what a restart means and nothing else observes.
///
/// Both halves are idempotent — the launcher is written whole, and the ceilings are values, not
/// deltas — so a fleet that was already current pays two `sbx exec` calls and changes nothing.
///
/// **Only a sandbox already awake.** Waking one costs a VM boot, and starting the cockpit is not a
/// request to run the fleet — `sbx ls` is asked instead of the sandbox itself, so a sleeping fleet
/// is left asleep. It is not left stale either: [`ensure_box_session`] reinstalls the launcher on
/// the path that wakes it, so the repair happens when the fleet is next actually used.
///
/// A fleet that is asleep and a fleet that could not be *asked* are handled the same way and said
/// differently. The second is reported, because everything below this point is skipped on a
/// question that timed out, and a skipped repair that says nothing is indistinguishable from one
/// that succeeded.
pub fn heal_fleet() -> Result<(), String> {
    let sandbox = fleet_sandbox();
    // "Asleep" and "sbx did not answer" both mean *don't touch it*, and they used to be the same
    // branch. They are not the same thing to say. Leaving a sleeping fleet asleep is the intent
    // above; a fleet skein could not *see* is a repair that quietly did not happen — and this gate
    // stands in front of the launcher, the agent and the docker config alike, so a daemon too busy
    // to answer within the listing's budget skips all three and reports nothing. That is the same
    // stall the in-sandbox agent exists to survive, deciding whether the agent gets installed.
    // **In-fleet the question does not arise, and asking it skipped every repair.** `sbx ls` asks
    // about the HOST's machine, which an in-fleet process cannot reach, so the listing returned
    // `None` with a reason — and the arm below reads that as "could not see the
    // fleet" and returns. On every server start (`serve`, in `skein-server`) that skipped the
    // launcher, the in-sandbox agent and the docker config, and said so to a terminal nobody reads.
    //
    // Whether the fleet is awake is not something this process has to ask about: it is *running
    // inside it*. Same shape and same reason as `ensure_fleet`'s `in_fleet => Some(true)` above —
    // the deployment answers a question the transport cannot.
    // **Always awake** (SKEIN-576). The sandbox this process is inside is running by definition,
    // so the question has one answer and the early return it guarded is unreachable. The host arm
    // asked `sbx ls` and treated "asleep" and "sbx did not answer" alike — both meaning *do not
    // touch it* — and neither state can be observed from in here: a fleet that is asleep is not
    // one this process is running in.
    // Before the launcher, the same ordering and for the same reason as in `ensure_fleet`: the
    // cockpit's port must be held before anything that can make a box is in place. Here as well as
    // there because a fleet that has been up for days is otherwise repaired only at the next box
    // start — the argument the deleted agent's own repair tick made, applied to the door.
    //
    // **The socket file the cockpit's session had before SKEIN-529, removed** (SKEIN-1513). It sat
    // directly in `.skein`, where every box can connect to it, until the session moved under
    // `private/`; `start-door.sh` renamed a live one across, and nothing asks the old place any
    // more. What a fleet still has there is the file a stopped tmux server left, so this is the
    // migration that ends it, and a no-op once it is gone. Spelled from the fleet root rather than
    // through `skein_dir()`, so `substrate_names_the_code_spells_are_all_accounted_for` reads it as
    // the name it accounts for, as `review-github.token`'s removal is.
    let _ = std::fs::remove_file(format!("{}/.skein/server.tmux", fleet_root()));
    if let Err(e) = ensure_fleet_door(&sandbox) {
        eprintln!("{}", door_not_open(&sandbox, &e));
    }
    install_launcher(&sandbox)?;
    // Best-effort and reported rather than fatal: this only decides where the *next* dockerd puts
    // its containers, so failing it costs the merged pool its enforcement, not the fleet its boxes.
    if let Err(e) = install_docker_config(&sandbox) {
        eprintln!("{}", docker_not_pointed(&sandbox, &e));
    }
    // The same call the cockpit's "apply now" makes, and for the same reason it is handed back to
    // the launcher rather than written from here: these numbers are a share of the *configured*
    // fleet size, and only the sandbox knows what it really got (see `fleet_limits`).
    //
    // The error names the skein it ran and the cgroup tree it writes, because that skein's
    // own words may name neither (SKEIN-1905).
    sandbox_itself(&sandbox)
        .exec(&ceilings_command(), Duration::from_secs(30))
        .map(|_| ())
        .map_err(|e| {
            format!(
                "reapplying the shared ceilings in {sandbox}: the fleet's skein at {} should write \
                 them under the cgroup tree {} when run as `{} --ceilings`, and it failed: {}",
                super::boxstart::box_start_bin(),
                crate::util::cgroup_root(),
                super::boxcgroup::VERB,
                e.trim()
            )
        })
}

/// The fleet's door would not open, at a server start or a box start (SKEIN-752). Both of those
/// run [`ensure_fleet_door`] again, so either is the retry; what the line lacked was where to look
/// first, and that is the doorway's own pane.
pub(super) fn door_not_open(sandbox: &str, e: &str) -> String {
    format!(
        "skein: the cockpit's door is not open in {sandbox} ({e}); a box in this fleet can bind \
         :{port} before skein does, which is architecture \u{a7}9.4's squat. `{look}` in the \
         sandbox shows why the doorway did not start, and it needs python3 there; the next box \
         start, or a restart of skein's server, opens it again.",
        port = server_sandbox_port(),
        look = doorway_pane_command(),
    )
}

/// dockerd's config could not be written, at a server start or a box start (SKEIN-752). Both write
/// it again ([`install_docker_config`]), and it only governs the *next* dockerd, which is why the
/// line names the restart of dockerd as well as the retry.
pub(super) fn docker_not_pointed(sandbox: &str, e: &str) -> String {
    format!(
        "skein: could not point dockerd at the workload cgroup ({e}); containers in {sandbox} stay \
         outside the ceiling. The next box start, or a restart of skein's server, writes it again, \
         and the dockerd that starts after that keeps its containers inside."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// **A test's skein leaves the machine as it was**, whatever it pinned: Docker's `daemon.json`,
    /// the cockpit's port, and the logins in a home the test did not name.
    ///
    /// No stand-in is installed, so a crossing any of them made would be refused with a panic by
    /// `Place::spawning` before it ran.
    ///
    /// What makes it fail: any of the five no longer asking `place::may_change_this_machine`.
    #[test]
    fn a_tests_skein_changes_nothing_of_the_machines() {
        let _env = env_lock();
        let (home, fleet) = (tempdir(), tempdir());
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", &fleet);
        pins.unset("SKEIN_SERVER_PORT").unset("HOME");
        let sandbox = fleet_sandbox();

        assert_eq!(install_docker_config(&sandbox), Ok(()));
        assert_eq!(ensure_fleet_door(&sandbox), Ok(()));
        assert_eq!(super::super::login::heal_logins(), Ok(Vec::new()));
        sync_fleet_login(&sandbox);
        let shared = super::super::login::share_login_with_boxes().unwrap();
        assert!(shared.reached.is_empty() && shared.left.is_empty());
    }

    /// **The home of the person running the suite is told from one a test made**, by any name for it.
    ///
    /// What makes it fail: the two compared by name alone, or a home that is not known taken for a
    /// test's.
    #[test]
    fn the_persons_home_is_told_from_a_tests() {
        let (person, test) = (tempdir(), tempdir());
        let (person, test): (&std::path::Path, &std::path::Path) = (person.as_ref(), test.as_ref());
        let link = test.join("link");
        std::os::unix::fs::symlink(person, &link).unwrap();
        assert!(is_not_the_persons(Some(test), Some(person)));
        assert!(!is_not_the_persons(Some(person), Some(person)));
        assert!(!is_not_the_persons(Some(&link), Some(person)));
        assert!(!is_not_the_persons(None, Some(person)));
        assert!(!is_not_the_persons(Some(test), None));
    }
}

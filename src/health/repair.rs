//! Did skein's own repairs work? The `repairs` check (SKEIN-1591).
//!
//! skein repairs two things without being asked (DECISIONS A10, A11): at every server start it
//! brings the fleet sandbox's box launcher and shared ceilings up to date with this build
//! ([`crate::fleet::heal_fleet`]), and while it runs it restarts the Docker daemon when that dies
//! ([`crate::dockerd`]). Each used to say it had failed only on the server's stderr, which nobody
//! reads, so a repair that did not happen looked exactly like one that did. This check is where
//! each says so instead, in one sentence of what it tried and what happened, with what clears it —
//! and, being a check, it reaches the Inbox as a failed-check item (`queue::who_needs_you`).
//!
//! **Read where the repairs keep their outcome, never re-run.** The fleet repair runs once per
//! start and its outcome is recorded here by the server ([`record_fleet_heal`]); the watchdog keeps
//! its own state, which [`crate::dockerd::snapshot`] reads. A process that runs neither — `skein
//! doctor` — has nothing to report, and says so as `unknown` rather than `satisfied`: it did not
//! look.

use super::*;
use std::sync::Mutex;

/// What the last fleet repair this process ran came to: `Err` carries its own words.
static FLEET_HEAL: Mutex<Option<Result<(), String>>> = Mutex::new(None);

/// Record what [`crate::fleet::heal_fleet`] returned, for [`repairs_health`] to report. Called by
/// the server beside the call, once per start.
pub fn record_fleet_heal(outcome: &Result<(), String>) {
    if let Ok(mut held) = FLEET_HEAL.lock() {
        *held = Some(outcome.clone());
    }
}

/// The check, from what this process's repairs recorded.
pub fn repairs_health() -> HealthCheck {
    let heal = FLEET_HEAL.lock().ok().and_then(|held| held.clone());
    repairs_from(heal.as_ref(), &crate::dockerd::snapshot())
}

/// The check, from the fleet repair's outcome (`None`: not run in this process) and the docker
/// watchdog's snapshot (`null`: not running in this process).
///
/// Each failure is one sentence that says what skein tried and what happened, in that order,
/// followed by what it costs; the fix says what clears it. Both can fail at once, and then both
/// are said, the fleet repair first because it ran first.
pub(crate) fn repairs_from(
    heal: Option<&Result<(), String>>,
    docker: &serde_json::Value,
) -> HealthCheck {
    let docker_failed = docker
        .get("failed")
        .and_then(|f| f.as_str())
        .map(str::trim)
        .filter(|f| !f.is_empty());
    let docker_watched = !docker.is_null();
    let mut faults: Vec<(String, &str)> = Vec::new();
    if let Some(Err(e)) = heal {
        faults.push((
            format!(
                "When skein started, it tried to bring the fleet sandbox's box launcher and \
                 shared memory ceilings up to date with this build, and that failed: {}. Boxes \
                 may start with the old launcher or run under the old ceilings until it works.",
                e.trim().trim_end_matches('.')
            ),
            "restart skein's server, which runs this repair again as it starts; until then, \
             starting a box reinstalls the launcher for that box",
        ));
    }
    if let Some(e) = docker_failed {
        faults.push((
            format!(
                "The fleet's Docker daemon stopped, and skein tried to start it again with the \
                 command line it last ran with, but that failed: {}. No box can run a container \
                 until the daemon is back.",
                e.trim_end_matches('.')
            ),
            "skein tries again by itself, waiting longer each time up to five minutes, and this \
             clears the moment the daemon is running; if it keeps failing, the reason above is \
             what to fix (skein starts it with `sudo -n` unless it is already root)",
        ));
    }
    if !faults.is_empty() {
        let detail = faults
            .iter()
            .map(|(d, _)| d.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let fix = faults
            .iter()
            .map(|(_, f)| *f)
            .collect::<Vec<_>>()
            .join("; and ");
        return HealthCheck::unsatisfied(detail, fix);
    }
    let restarts = docker.get("restarts").and_then(|n| n.as_u64()).unwrap_or(0);
    let said: Vec<String> = [
        heal.map(|_| {
            "the fleet sandbox was brought up to date with this build when skein started"
                .to_string()
        }),
        docker_watched.then(|| match restarts {
            0 => "the Docker daemon is watched and has not needed restarting".to_string(),
            1 => "the Docker daemon is watched, and skein has restarted it once".to_string(),
            n => format!("the Docker daemon is watched, and skein has restarted it {n} times"),
        }),
    ]
    .into_iter()
    .flatten()
    .collect();
    match said.is_empty() {
        true => HealthCheck::unknown(
            "no repair has run in this process: skein's server makes them, and this report was \
             not built by it",
        ),
        false => HealthCheck::satisfied(said.join("; ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn watched(failed: &str, restarts: u64) -> serde_json::Value {
        json!({ "pid": null, "restarts": restarts, "last_restart": "", "argv_known": true,
                "shielded": 0, "note": "", "failed": failed })
    }

    /// **A repair that failed is a fault that says what was tried and what happened** (SKEIN-1591).
    ///
    /// What would make this fail: the fleet repair's error not reaching the check (it went only to
    /// stderr before), the watchdog's failed restart not read, either sentence losing the error's
    /// own words, or a fault with no fix.
    #[test]
    fn a_failed_repair_says_what_it_tried_and_what_happened() {
        let heal = Err("reapplying the shared ceilings in fleet: exit 1".to_string());
        let check = repairs_from(Some(&heal), &watched("", 0));
        assert!(
            check.is_fault(),
            "a failed fleet repair is not a fault: {check:?}"
        );
        assert!(
            check
                .detail
                .starts_with("When skein started, it tried to bring the fleet sandbox's")
                && check
                    .detail
                    .contains("and that failed: reapplying the shared ceilings in fleet: exit 1."),
            "{}",
            check.detail
        );
        assert!(
            check.fix.contains("restart skein's server"),
            "{}",
            check.fix
        );

        let check = repairs_from(Some(&Ok(())), &watched("sudo: a password is required", 2));
        assert!(
            check.is_fault(),
            "a failed docker restart is not a fault: {check:?}"
        );
        assert!(
            check.detail.starts_with(
                "The fleet's Docker daemon stopped, and skein tried to start it again"
            ) && check
                .detail
                .contains("but that failed: sudo: a password is required."),
            "{}",
            check.detail
        );
        assert!(!check.fix.is_empty());

        // Both at once: both said, each with its own way out.
        let check = repairs_from(Some(&heal), &watched("no such file", 0));
        assert!(check.detail.contains("exit 1.") && check.detail.contains("no such file."));
        assert!(
            check.fix.contains("restart skein's server")
                && check.fix.contains("tries again by itself")
        );
    }

    /// **A repair that worked, or that nobody ran here, is not a fault.**
    ///
    /// What would make this fail: a recorded success read as a failure, a daemon skein restarted
    /// successfully read as one it could not, or `skein doctor` — which runs neither repair —
    /// reporting `satisfied` for something it never looked at.
    #[test]
    fn a_repair_that_worked_or_never_ran_here_is_not_a_fault() {
        let check = repairs_from(Some(&Ok(())), &watched("", 3));
        assert_eq!(check.level, Level::Satisfied, "{check:?}");
        assert!(
            check.detail.contains("restarted it 3 times"),
            "{}",
            check.detail
        );
        assert!(check.fix.is_empty());

        let check = repairs_from(None, &serde_json::Value::Null);
        assert_eq!(check.level, Level::Unknown, "{check:?}");
    }

    /// The watchdog's snapshot carries the failure under the name this check reads, and clears it
    /// once the daemon is back — read through the watchdog itself, not a hand-written snapshot.
    ///
    /// What would make this fail: `dockerd::Watch` not setting `failed` on a spawn that failed, not
    /// clearing it when the daemon is found again, or the snapshot not serialising it.
    #[test]
    fn the_watchdogs_failed_restart_reaches_the_check_and_clears() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let alive = Arc::new(AtomicBool::new(true));
        let spawn_ok = Arc::new(AtomicBool::new(false));
        let (a, b, c) = (alive.clone(), alive.clone(), spawn_ok.clone());
        let mut watch = crate::dockerd::Watch::over(crate::dockerd::World {
            find: Box::new(move || a.load(Ordering::SeqCst).then_some(7)),
            argv_of: Box::new(|_| Some(vec!["dockerd".into()])),
            spawn: Box::new(move |_| match c.load(Ordering::SeqCst) {
                true => {
                    b.store(true, Ordering::SeqCst);
                    Ok(())
                }
                false => Err("sudo: a password is required".into()),
            }),
            now: Box::new(|| "2026-12-10T00:00:00Z".into()),
            sleep: Box::new(|_| {}),
            log: Box::new(|_| {}),
            kin: Box::new(|_| Vec::new()),
            shield: Box::new(|_| true),
        });
        watch.look();
        alive.store(false, Ordering::SeqCst);
        watch.look();
        let check = repairs_from(None, &watch.snapshot());
        assert!(
            check.is_fault() && check.detail.contains("sudo: a password is required"),
            "{check:?}"
        );
        spawn_ok.store(true, Ordering::SeqCst);
        watch.look();
        let check = repairs_from(None, &watch.snapshot());
        assert!(
            !check.is_fault(),
            "a daemon brought back still reads as failed: {check:?}"
        );
    }
}

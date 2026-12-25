//! Did skein's own repairs work? The `repairs` check (SKEIN-1591).
//!
//! skein repairs three things without being asked (DECISIONS A10, A11): at every server start it
//! brings the fleet sandbox's box launcher and shared ceilings up to date with this build
//! ([`crate::fleet::heal_fleet`]), while it runs it restarts the Docker daemon when that dies
//! ([`crate::dockerd`]), and at each box start it installs the approved packages the sandbox lacks
//! ([`crate::fleet::ensure_substrate`], whose record of those it could not is read here). The server's stderr is read by nobody, so a repair that failed only there
//! would look exactly like one that worked. This check is where each says so instead, in one sentence of what it tried and what happened, with what clears it —
//! and, being a check, it reaches the Inbox as a failed-check item (`queue::who_needs_you`).
//!
//! **Read where the repairs keep their outcome, never re-run.** The fleet repair runs once per
//! start and its outcome is recorded here by the server ([`record_fleet_heal`]); the watchdog keeps
//! its own state, which [`crate::dockerd::snapshot`] reads. A process that ran no fleet repair —
//! `skein doctor` — reads the last server start's from [`START_RECORD`] instead, and says when it
//! was and whether that server is the one running now (SKEIN-1905); with no record to read it says
//! `unknown` rather than `satisfied`: it did not look.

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

/// The file a server start writes under `$SKEIN_HOME`, which `state::home` names.
pub use crate::state::home::START_RECORD;

/// Write [`START_RECORD`] for this start, from the fleet repair [`record_fleet_heal`] recorded.
///
/// **A server that answers is not a server whose repair worked** (SKEIN-795). `heal_fleet` runs
/// before a request is let in and a failure does not stop the start — rightly: the `repairs` check
/// below is how the person hears of it, and that needs a cockpit; the doorway's release fallback
/// would read a server that never answered as a broken build and roll a good upgrade back over an
/// `sbx` hiccup; and the doorway restarts an exited server every two seconds, for ever. So the
/// failure was said on stderr and in the health report, and anything that only waited for an
/// answer — every test that spawns a server — could not tell a repaired start from one that was
/// not. This is the one place both are said together, written before the first request is
/// let in, so whoever saw an answer other than "skein is starting" can read it.
///
/// Nothing is written by a start that ran no repair, which is the fenced cockpit: it writes
/// nothing to a volume another fleet owns.
pub fn record_start(addr: &str) -> Result<(), String> {
    let Some(heal) = FLEET_HEAL.lock().ok().and_then(|held| held.clone()) else {
        return Ok(());
    };
    use crate::state::server_start::{Repair, StartRecord};
    let record = StartRecord {
        pid: Some(std::process::id()),
        addr: addr.to_string(),
        build: BUILD_REVISION.to_string(),
        fleet_repair: Some(match heal {
            Ok(()) => Repair {
                ok: Some(true),
                error: None,
            },
            Err(e) => Repair {
                ok: Some(false),
                error: Some(e),
            },
        }),
    };
    crate::state::server_start::write(&crate::config::skein_home(), &record)
}

/// The check, from what this process's repairs recorded.
pub fn repairs_health() -> HealthCheck {
    let heal = FLEET_HEAL.lock().ok().and_then(|held| held.clone());
    // Only a process that ran no repair of its own reads the record: the server's own report is
    // about the repair it ran, which is the one the record says too.
    let last = heal.is_none().then(last_start);
    let check = repairs_from(heal.as_ref(), last.as_ref(), &crate::dockerd::snapshot());
    // state-paths: named in what the person reads
    let approved = crate::state::home::substrate(&crate::config::skein_home());
    with_packages(check, &crate::fleet::packages_not_installed(), &approved)
}

/// `check`, and a fault as well for the approved packages the last box start could not install:
/// each by name, with what apt or npm said of it, and `approved`, the file that lists them.
pub(crate) fn with_packages(
    check: HealthCheck,
    failed: &[crate::fleet::NotInstalled],
    approved: &Path,
) -> HealthCheck {
    if failed.is_empty() {
        return check;
    }
    let named = failed
        .iter()
        .map(|f| format!("{} from {} ({})", f.name, f.kind, f.why))
        .collect::<Vec<_>>()
        .join("; ");
    let detail = format!(
        "When a box last started, skein tried to install the packages you approved, and could not \
         install: {named}. Boxes start without them."
    );
    let fix = format!(
        "nothing needs restarting: the next box start tries again. To stop skein trying one, take \
         its name out of {}",
        approved.display()
    );
    let cost =
        "a box that needs one of these packages does not have it, and each box start spends \
                time trying it again";
    match check.is_fault() {
        true => HealthCheck::unsatisfied(
            format!("{} {detail}", check.detail),
            format!("{}; and {fix}", check.fix),
            format!("{}; and {cost}", check.if_declined),
        ),
        false => HealthCheck::unsatisfied(detail, fix, cost),
    }
}

/// The last server start's fleet repair, as [`record_start`] wrote it: for a process that ran none
/// of its own, which is `skein doctor` (SKEIN-1905).
#[derive(Debug, Clone)]
pub(crate) struct LastStart {
    /// What the repair came to, in the server's words.
    pub outcome: Result<(), String>,
    /// When the record was written, as `2026-12-15 09:41 UTC, 3m ago`.
    pub when: String,
    /// The server process that wrote it.
    pub pid: u32,
    /// Whether that process is a skein server running now; `None` where this machine has no
    /// `/proc` to ask.
    pub running: Option<bool>,
}

impl LastStart {
    /// `at 2026-12-15 09:41 UTC, 3m ago, by pid 812, the server running now`.
    fn said(&self) -> String {
        let whose = match self.running {
            Some(true) => "the server running now",
            Some(false) => "a server that is no longer running",
            None => "and whether it is still running could not be read here",
        };
        format!("at {}, by pid {}, {whose}", self.when, self.pid)
    }
}

/// Read [`START_RECORD`] under `$SKEIN_HOME`. `Err` says why there is nothing to report, in words
/// that finish "…and {err}".
pub(crate) fn last_start() -> Result<LastStart, String> {
    use crate::state::server_start::Unread;
    // state-paths: named in what the person reads, and asked for its time
    let at = crate::state::home::start_record(&crate::config::skein_home());
    let unreadable = |what: &str, text: &str| {
        format!(
            "the record of the last start, {}, {what}: {}",
            at.display(),
            text.trim()
        )
    };
    let (record, text) = crate::state::server_start::read(&crate::config::skein_home()).map_err(
        |why| match why {
            Unread::Io(e) if e.kind() == std::io::ErrorKind::NotFound => {
                format!("no server start has recorded one at {}", at.display())
            }
            Unread::Io(e) => format!(
                "the record of the last start, {}, could not be read ({e})",
                at.display()
            ),
            Unread::NotARecord(text, e) => unreadable(&format!("is not JSON ({e})"), &text),
        },
    )?;
    let unreadable = |what: &str| unreadable(what, &text);
    let pid = record.pid.ok_or_else(|| unreadable("names no process"))?;
    let repair = record.fleet_repair.unwrap_or_default();
    let outcome = match repair.ok {
        Some(true) => Ok(()),
        Some(false) => Err(repair
            .error
            .unwrap_or_else(|| "the server recorded no reason".to_string())),
        None => return Err(unreadable("says nothing about the fleet repair")),
    };
    let written = fs::metadata(&at)
        .and_then(|m| m.modified())
        .map_err(|e| unreadable(&format!("has no time it was written ({e})")))?;
    let stamp: chrono::DateTime<chrono::Utc> = written.into();
    let age = std::time::SystemTime::now()
        .duration_since(written)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Ok(LastStart {
        outcome,
        when: format!("{}, {}", stamp.format("%Y-%m-%d %H:%M UTC"), ago(age)),
        pid,
        running: a_server_runs_as(pid),
    })
}

/// Whether `pid` is a skein server running now: a process by that number whose name is
/// `skein-server`. A pid alone is not enough, since a number is reused once its process is gone.
fn a_server_runs_as(pid: u32) -> Option<bool> {
    if !Path::new("/proc/self/comm").exists() {
        return None;
    }
    Some(
        fs::read_to_string(format!("/proc/{pid}/comm"))
            .is_ok_and(|name| name.trim().starts_with("skein-server")),
    )
}

/// The check, from the fleet repair's outcome (`None`: not run in this process), the last server
/// start's record of it (read only when this process ran none; `Err` says why there is none), and
/// the docker watchdog's snapshot (`null`: not running in this process).
///
/// Each failure is one sentence that says what skein tried and what happened, in that order,
/// followed by what it costs; the fix says what clears it. Both can fail at once, and then both
/// are said, the fleet repair first because it ran first.
pub(crate) fn repairs_from(
    heal: Option<&Result<(), String>>,
    last: Option<&Result<LastStart, String>>,
    docker: &serde_json::Value,
) -> HealthCheck {
    // The repair this process ran, or else the one the last server start recorded, with when and
    // whose to say beside it.
    let recorded = match (heal, last) {
        (None, Some(Ok(l))) => Some(l),
        _ => None,
    };
    let heal = heal.or(recorded.map(|l| &l.outcome));
    let docker_failed = docker
        .get("failed")
        .and_then(|f| f.as_str())
        .map(str::trim)
        .filter(|f| !f.is_empty());
    let docker_watched = !docker.is_null();
    // Each failure's diagnosis, its way out, and what leaving it costs.
    let mut faults: Vec<(String, String, String)> = Vec::new();
    if let Some(Err(e)) = heal {
        let started = match recorded {
            None => "When skein started, it tried to bring the fleet sandbox's box launcher and \
                     shared memory ceilings up to date with this build"
                .to_string(),
            Some(l) => format!(
                "When skein's server last started ({}), it tried to bring the fleet sandbox's \
                 box launcher and shared memory ceilings up to date with its build",
                l.said()
            ),
        };
        faults.push((
            format!(
                "{started}, and that failed: {}. Boxes may start with the old launcher or run \
                 under the old ceilings until it works.",
                e.trim().trim_end_matches('.')
            ),
            "restart skein's server, which runs this repair again as it starts; until then, \
             starting a box reinstalls the launcher for that box"
                .to_string(),
            "boxes already running keep the old launcher, and every box runs under the old \
             memory ceilings, until the server's next start repairs it"
                .to_string(),
        ));
    }
    if let Some(e) = docker_failed {
        faults.push((
            format!(
                "The fleet's Docker daemon is not running, and skein tried to start it, but that \
                 failed: {}. No box can run a container until the daemon is back.",
                e.trim_end_matches('.')
            ),
            "skein tries again by itself, waiting longer each time up to five minutes, and this \
             clears the moment the daemon is running; if it keeps failing, the reason above is \
             what to fix (skein starts it with `sudo -n` unless it is already root, or as the \
             user's own `docker.service` where that is what runs it)"
                .to_string(),
            "no box can run a container while the daemon is down, so builds and tests that use \
             Docker fail in every box"
                .to_string(),
        ));
    }
    if !faults.is_empty() {
        let detail = faults
            .iter()
            .map(|(d, _, _)| d.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let fix = faults
            .iter()
            .map(|(_, f, _)| f.as_str())
            .collect::<Vec<_>>()
            .join("; and ");
        let if_declined = faults
            .iter()
            .map(|(_, _, c)| c.as_str())
            .collect::<Vec<_>>()
            .join("; and ");
        return HealthCheck::unsatisfied(detail, fix, if_declined);
    }
    let restarts = docker.get("restarts").and_then(|n| n.as_u64()).unwrap_or(0);
    let said: Vec<String> = [
        heal.map(|_| match recorded {
            None => "the fleet sandbox was brought up to date with this build when skein started"
                .to_string(),
            Some(l) => format!(
                "the fleet sandbox was brought up to date when skein's server last started ({})",
                l.said()
            ),
        }),
        docker_watched.then(|| match restarts {
            _ if docker["waiting"] == true => "the Docker daemon is not running, and skein is \
                 waiting a moment for something else to start it before it does"
                .to_string(),
            0 => "the Docker daemon is watched and has not needed restarting".to_string(),
            1 => "the Docker daemon is watched, and skein has restarted it once".to_string(),
            n => format!("the Docker daemon is watched, and skein has restarted it {n} times"),
        }),
    ]
    .into_iter()
    .flatten()
    .collect();
    match said.is_empty() {
        true => HealthCheck::unknown(match last {
            Some(Err(why)) => format!(
                "no repair has run in this process: skein's server makes them as it starts, and \
                 {why}"
            ),
            _ => "no repair has run in this process: skein's server makes them, and this report \
                  was not built by it"
                .to_string(),
        }),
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
        let check = repairs_from(Some(&heal), None, &watched("", 0));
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

        let check = repairs_from(
            Some(&Ok(())),
            None,
            &watched("sudo: a password is required", 2),
        );
        assert!(
            check.is_fault(),
            "a failed docker restart is not a fault: {check:?}"
        );
        assert!(
            check.detail.starts_with(
                "The fleet's Docker daemon is not running, and skein tried to start it"
            ) && check
                .detail
                .contains("but that failed: sudo: a password is required."),
            "{}",
            check.detail
        );
        assert!(!check.fix.is_empty());

        // Both at once: both said, each with its own way out.
        let check = repairs_from(Some(&heal), None, &watched("no such file", 0));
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
        let check = repairs_from(Some(&Ok(())), None, &watched("", 3));
        assert_eq!(check.level, Level::Satisfied, "{check:?}");
        assert!(
            check.detail.contains("restarted it 3 times"),
            "{}",
            check.detail
        );
        assert!(check.fix.is_empty());

        // Gone, with the wait before a restart still running: neither a fault yet nor fine.
        let mut gone = watched("", 0);
        gone["waiting"] = json!(true);
        let check = repairs_from(Some(&Ok(())), None, &gone);
        assert!(
            check.detail.contains("the Docker daemon is not running"),
            "{}",
            check.detail
        );

        let check = repairs_from(None, None, &serde_json::Value::Null);
        assert_eq!(check.level, Level::Unknown, "{check:?}");
    }

    /// **`skein doctor` reports the last server start's repair from its record: when, what it came
    /// to, and whether that server is the one running now** (SKEIN-1905), never `unknown` for a
    /// repair the server recorded.
    ///
    /// The "server" is a shell script named `skein-server` that waits on its stdin, so its process
    /// name is the one a real server has; it ends when its stdin closes or it is killed, and the
    /// guard does both on every way out. What would make this fail: the record not read (the
    /// check stays `unknown`), its error, time or pid not said, the liveness not read (the ended
    /// server still reads as running), liveness read from the pid alone (this test's own process,
    /// alive and no server, reads as running), or a missing record not naming its path.
    #[test]
    fn doctor_reports_the_last_starts_repair_and_whose_it_was() {
        struct Server(std::process::Child);
        impl Drop for Server {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let script = home.join("skein-server");
        crate::testutil::write_executable(&script, "#!/bin/sh\nread x\n");
        let server = Server(
            std::process::Command::new(&script)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let pid = server.0.id();
        let record_by = |pid: u32, repair: serde_json::Value| {
            std::fs::write(
                crate::state::home::start_record(&home),
                json!({ "pid": pid, "addr": "127.0.0.1:7878", "build": "b", "fleet_repair": repair })
                    .to_string(),
            )
            .unwrap();
        };
        let record = |repair: serde_json::Value| record_by(pid, repair);
        let error = "/x/.skein/box-session.sh should be a file of mode 755 that skein installs in \
                     the directory /x/.skein, but /x/.skein is not a directory (mkdir: Already exists)";
        record(json!({ "ok": false, "error": error }));
        // The script has to be running, not just spawned, for its name to be read.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while a_server_runs_as(pid) != Some(true) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        let check = repairs_health();
        assert!(check.is_fault(), "{check:?}");
        assert!(
            check
                .detail
                .starts_with("When skein's server last started (at ")
                && check.detail.contains(&format!(
                    "s ago, by pid {pid}, the server running now), it tried to bring"
                ))
                && check
                    .detail
                    .contains(&format!("and that failed: {error}. Boxes")),
            "{}",
            check.detail
        );

        // A process by the recorded number that is not a server: this test's own.
        let ours = std::process::id();
        record_by(ours, json!({ "ok": false, "error": error }));
        let check = repairs_health();
        assert!(
            check.detail.contains(&format!(
                "by pid {ours}, a server that is no longer running)"
            )),
            "{}",
            check.detail
        );

        record(json!({ "ok": false, "error": error }));
        drop(server);
        let check = repairs_health();
        assert!(
            check.detail.contains(&format!(
                "by pid {pid}, a server that is no longer running)"
            )),
            "{}",
            check.detail
        );

        record(json!({ "ok": true }));
        let check = repairs_health();
        assert_eq!(check.level, Level::Satisfied, "{check:?}");
        assert!(
            check.detail.starts_with(
                "the fleet sandbox was brought up to date when skein's server last started (at "
            ),
            "{}",
            check.detail
        );

        std::fs::remove_file(crate::state::home::start_record(&home)).unwrap();
        let check = repairs_health();
        assert_eq!(check.level, Level::Unknown, "{check:?}");
        assert!(
            check.detail.contains(&format!(
                "no server start has recorded one at {}",
                crate::state::home::start_record(&home).display()
            )),
            "{}",
            check.detail
        );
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
            sleep: std::sync::Arc::new(|_| {}),
            log: Box::new(|_| {}),
            kin: Box::new(|_| Vec::new()),
            shield: Box::new(|_| true),
        });
        watch.look();
        alive.store(false, Ordering::SeqCst);
        watch.look();
        let check = repairs_from(None, None, &watch.snapshot());
        assert!(
            check.is_fault() && check.detail.contains("sudo: a password is required"),
            "{check:?}"
        );
        spawn_ok.store(true, Ordering::SeqCst);
        watch.look();
        let check = repairs_from(None, None, &watch.snapshot());
        assert!(
            !check.is_fault(),
            "a daemon brought back still reads as failed: {check:?}"
        );
    }
}

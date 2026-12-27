//! The reconcilers `skein-server` runs, each registered by name, and what each last did
//! (`docs/architecture.md` §2.5, SKEIN-1516, SKEIN-1523).
//!
//! A [`Reconciler`] is one pass that compares what is with what should be and closes the gap, and
//! the period between passes. [`start`] runs it on a task of its own, one pass at a time, on the
//! blocking pool, and records every pass in a [`Registry`]: when it last started and ended, whether
//! it closed anything and what, or why it failed. A pass that errs or panics is recorded and the
//! next one runs at its time; nothing a pass does can end its loop. [`Registry::view`] is what
//! `/api/reconcilers` answers, so every unattended job is listed with its last run and result in
//! one place, instead of as a line in the server's log, or nothing.
//!
//! A pass is one method rather than observe, diff and act: the loops moved onto this already do
//! all three in one call, and splitting them changes no behaviour.

use serde::Serialize;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// One reconciler: what it keeps true, how often it looks, and one pass.
pub trait Reconciler: Send + Sync + 'static {
    /// A short stable name, unique in its registry: `logins`, `browsers`.
    fn name(&self) -> &'static str;
    /// What it keeps true, as a person reads it.
    fn keeps(&self) -> &'static str;
    /// The wait between the end of one pass and the start of the next.
    fn every(&self) -> Duration;
    /// The wait before the first pass, after the server starts. [`Reconciler::every`] unless said.
    fn first(&self) -> Duration {
        self.every()
    }
    /// What it does not wait out its period for: any of these having happened has it run at once.
    fn on(&self) -> &'static [Happened] {
        &[]
    }
    /// One pass: a line for each gap it closed, empty when there was none, or why it could not.
    fn pass(&self) -> Result<Vec<String>, String>;
}

/// Something skein did or saw that a reconciler may be waiting for ([`Reconciler::on`]), said with
/// [`happened`] by whatever did it, which knows none of them by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Happened {
    /// A box was started, stopped, restarted or removed here.
    Boxes,
    /// A row of the board changed, whoever changed it.
    Board,
    /// Something here freed or took disk.
    Disk,
    /// A GitHub credential was stored, replaced, forgotten or tried again.
    Credentials,
    /// A GitHub identity was added, changed or removed.
    Identities,
    /// An agent login was made, or reached a place that had none.
    Logins,
    /// The settings were saved.
    Settings,
    /// The list of repos was saved.
    Repos,
    /// A pairing with another machine ended.
    Unpaired,
    /// The reconciler of this name ended a pass.
    Pass(&'static str),
}

/// The longest list of closed gaps a status keeps from one pass.
const CLOSED_KEPT: usize = 20;

/// What a reconciler last did, as `/api/reconcilers` shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    pub name: &'static str,
    pub keeps: &'static str,
    pub every_secs: u64,
    /// Passes started since the server started.
    pub runs: u64,
    /// A pass is under way now.
    pub running: bool,
    /// When the last pass started and ended, RFC 3339; `None` before the first.
    pub last_started: Option<String>,
    pub last_ended: Option<String>,
    /// `ok` or `failed`; `None` before the first pass ends.
    pub last: Option<&'static str>,
    /// Why the last pass failed; `None` when it did not.
    pub error: Option<String>,
    /// What the last pass closed, at most [`CLOSED_KEPT`] lines.
    pub closed: Vec<String>,
    /// Passes failed in a row; 0 after one that did not.
    pub failures: u64,
    /// Why this loop runs by itself rather than on the registry's clock, for one that does
    /// ([`Registry::outside`]); `None` for a reconciler [`start`] runs.
    pub why: Option<&'static str>,
}

/// One registered reconciler and its status.
pub struct Entry {
    reconciler: Box<dyn Reconciler>,
    status: Mutex<Status>,
    /// Ends the wait before the next pass.
    wake: tokio::sync::Notify,
    asked: Mutex<Asked>,
}

/// How far a reconciler is behind what it was asked to look at.
struct Asked {
    /// How many times it was asked, its start being the first, and how many of them a pass that
    /// began afterwards has answered.
    times: u64,
    answered: u64,
    /// When the oldest one not answered came.
    since: std::time::Instant,
}

impl Entry {
    fn asked(&self) -> std::sync::MutexGuard<'_, Asked> {
        self.asked.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn status(&self) -> std::sync::MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The reconcilers one server runs.
#[derive(Default)]
pub struct Registry {
    entries: Mutex<Vec<Arc<Entry>>>,
    acted: Mutex<Option<std::time::Instant>>,
}

impl Registry {
    /// Register `reconciler`. A second one of the same name is refused: two loops would then share
    /// one row, and the row would say whichever ran last.
    pub fn add(&self, reconciler: impl Reconciler) -> Result<Arc<Entry>, String> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let name = reconciler.name();
        if entries.iter().any(|e| e.reconciler.name() == name) {
            return Err(format!("a reconciler named {name} is already registered"));
        }
        let entry = Arc::new(Entry {
            status: Mutex::new(Status {
                name,
                keeps: reconciler.keeps(),
                every_secs: reconciler.every().as_secs(),
                ..Default::default()
            }),
            reconciler: Box::new(reconciler),
            wake: tokio::sync::Notify::new(),
            asked: Mutex::new(Asked {
                times: 1,
                answered: 0,
                since: std::time::Instant::now(),
            }),
        });
        entries.push(entry.clone());
        Ok(entry)
    }

    /// List a loop that runs by itself, on a clock or thread of its own, so that its passes are
    /// recorded here as a reconciler's are: it calls [`begin`] and [`end`] around each one. `why`
    /// is the reason it is not run by [`start`], said beside its row. A name already registered is
    /// refused, as [`Registry::add`] refuses one.
    pub fn outside(
        &self,
        name: &'static str,
        keeps: &'static str,
        every: Duration,
        why: &'static str,
    ) -> Result<Arc<Entry>, String> {
        let entry = self.add(RunsItself { name, keeps, every })?;
        entry.status().why = Some(why);
        Ok(entry)
    }

    fn entries(&self) -> Vec<Arc<Entry>> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Have every reconciler that waits for `what` run at once, and once more when its pass is
    /// already under way, since that one may have looked too early.
    pub fn happened(&self, what: Happened) {
        // Before anything is woken, so a pass that this wakes finds it said.
        if !matches!(what, Happened::Board | Happened::Pass(_)) {
            *self.acted.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
        }
        for entry in self.entries() {
            if entry.reconciler.on().contains(&what) {
                let mut asked = entry.asked();
                if asked.times == asked.answered {
                    asked.since = std::time::Instant::now();
                }
                asked.times += 1;
                drop(asked);
                entry.wake.notify_one();
            }
        }
    }

    /// When something was last done here, and not only seen to have changed: a reading begun before
    /// it may not show it.
    pub fn acted(&self) -> Option<std::time::Instant> {
        *self.acted.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Wait for the reconcilers `which` says to have answered what they were asked, each no longer
    /// than `within` from when it was asked: one that hangs is waited for that once.
    pub async fn caught_up(&self, which: impl Fn(&str) -> bool, within: Duration) {
        let behind = |e: &Arc<Entry>| {
            let asked = e.asked();
            which(e.reconciler.name())
                && asked.times != asked.answered
                && asked.since.elapsed() < within
        };
        while self.entries().iter().any(behind) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Every reconciler's status, in the order they were registered.
    pub fn view(&self) -> Vec<Status> {
        self.entries().iter().map(|e| e.status().clone()).collect()
    }
}

/// The server's one registry.
pub fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(Registry::default)
}

/// Say on the server's registry that `what` happened. Nothing in a process that runs no loops.
pub fn happened(what: Happened) {
    registry().happened(what);
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The reconciler of a loop listed with [`Registry::outside`]: its name, what it keeps and how
/// often, and no pass, since the loop runs its own.
struct RunsItself {
    name: &'static str,
    keeps: &'static str,
    every: Duration,
}

impl Reconciler for RunsItself {
    fn name(&self) -> &'static str {
        self.name
    }
    fn keeps(&self) -> &'static str {
        self.keeps
    }
    fn every(&self) -> Duration {
        self.every
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        Err(format!("{} runs its own passes", self.name))
    }
}

/// A pass of `entry` has started: what [`tick`] records first, and what a loop that runs by itself
/// calls before each pass.
pub fn begin(entry: &Entry) {
    let mut s = entry.status();
    s.runs += 1;
    s.running = true;
    s.last_started = Some(now());
}

/// The pass [`begin`] started has ended with `got`: what [`tick`] records after it, and what a loop
/// that runs by itself calls after each pass.
pub fn end(entry: &Entry, got: &Result<Vec<String>, String>) {
    let mut s = entry.status();
    s.running = false;
    s.last_ended = Some(now());
    match got {
        Ok(closed) => {
            s.last = Some("ok");
            s.error = None;
            s.failures = 0;
            s.closed = closed.iter().take(CLOSED_KEPT).cloned().collect();
        }
        Err(why) => {
            s.last = Some("failed");
            s.error = Some(why.clone());
            s.failures += 1;
            s.closed = Vec::new();
        }
    }
}

/// Run one pass of `entry` and record it. A panic in the pass is caught and recorded as a failure,
/// so the caller's loop goes on. Returns what the pass returned.
pub fn tick(entry: &Entry) -> Result<Vec<String>, String> {
    begin(entry);
    let _name = crate::util::thread_named(entry.reconciler.name());
    let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| entry.reconciler.pass()))
        .unwrap_or_else(|panic| {
            Err(format!(
                "the pass panicked: {}",
                crate::util::panic_said(&*panic)
            ))
        });
    end(entry, &got);
    got
}

/// [`tick`], then what follows it: the reconcilers waiting for this one's pass are asked, and only
/// then does it count as having answered what it was asked before it began, so that nobody waiting
/// for both sees a moment with neither behind ([`Registry::caught_up`]).
fn turn(registry: &Registry, entry: &Entry) -> Result<Vec<String>, String> {
    let asked = entry.asked().times;
    let got = tick(entry);
    registry.happened(Happened::Pass(entry.reconciler.name()));
    entry.asked().answered = asked;
    got
}

/// Register `reconciler` in `registry` and run it on a task of its own for as long as the runtime
/// runs: [`Reconciler::first`], then a pass, then [`Reconciler::every`] after each pass ends, so a
/// long pass is never overlapped by the next. Either wait ends early when something it runs on
/// happens ([`Reconciler::on`]). Each closed gap is a line in the server's log; a
/// failure is a line when its reason differs from the last one's, so a fleet that is down for an
/// hour is said once, not sixty times.
pub fn start(registry: &'static Registry, reconciler: impl Reconciler) -> Result<(), String> {
    let entry = registry.add(reconciler)?;
    tokio::spawn(async move {
        let name = entry.reconciler.name();
        let wait = |time: Duration| tokio::time::timeout(time, entry.wake.notified());
        let _ = wait(entry.reconciler.first()).await;
        let mut said: Option<String> = None;
        loop {
            let pass = entry.clone();
            match tokio::task::spawn_blocking(move || turn(registry, &pass)).await {
                Ok(Ok(closed)) => {
                    said = None;
                    for line in closed {
                        eprintln!("skein: {line}");
                    }
                }
                Ok(Err(why)) => {
                    if said.as_deref() != Some(why.as_str()) {
                        eprintln!("skein: {name}: {why}");
                    }
                    said = Some(why);
                }
                // `tick` catches a panic in the pass; this is the blocking pool refusing the task.
                Err(e) => eprintln!("skein: {name}: the pass did not run: {e}"),
            }
            let _ = wait(entry.reconciler.every()).await;
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A reconciler that fails its first pass, panics in its second, and closes one gap in each
    /// after.
    struct Flaky(Arc<AtomicU64>);

    impl Reconciler for Flaky {
        fn name(&self) -> &'static str {
            "flaky"
        }
        fn keeps(&self) -> &'static str {
            "nothing, for a test"
        }
        fn every(&self) -> Duration {
            Duration::from_millis(5)
        }
        fn first(&self) -> Duration {
            Duration::ZERO
        }
        fn pass(&self) -> Result<Vec<String>, String> {
            match self.0.fetch_add(1, Ordering::SeqCst) {
                0 => Err("the fleet did not answer".into()),
                1 => panic!("a pass that panics"),
                n => Ok(vec![format!("closed gap {n}")]),
            }
        }
    }

    /// **A loop that runs by itself is listed with its last run and result, and why it runs by
    /// itself** (SKEIN-1523): registered with [`Registry::outside`], a pass recorded with [`begin`]
    /// and [`end`] reads in [`Registry::view`] as a reconciler's does, beside its reason.
    ///
    /// What would make it fail: the reason not kept (`why` empty), a pass under way not said
    /// (`running` after [`begin`]), a failure not recorded with its words or its count, a success not
    /// clearing them, or a second loop of the same name let in.
    #[test]
    fn a_loop_that_runs_by_itself_is_listed_with_its_last_run_and_why() {
        let registry: &'static Registry = Box::leak(Box::default());
        let entry = registry
            .outside(
                "beat",
                "the owner",
                Duration::from_secs(5),
                "it stops the server",
            )
            .unwrap();
        let row = || registry.view().remove(0);
        assert_eq!(
            (row().name, row().why, row().last, row().runs),
            ("beat", Some("it stops the server"), None, 0)
        );
        begin(&entry);
        assert!(row().running, "a pass under way is not said");
        end(&entry, &Err("the volume did not answer".into()));
        let failed = row();
        assert_eq!(
            (
                failed.running,
                failed.last,
                failed.error.as_deref(),
                failed.failures,
                failed.runs
            ),
            (
                false,
                Some("failed"),
                Some("the volume did not answer"),
                1,
                1
            )
        );
        assert!(failed.last_ended.is_some());
        begin(&entry);
        end(&entry, &Ok(vec!["dockerd started again".into()]));
        let ok = row();
        assert_eq!(
            (ok.last, ok.error, ok.failures, ok.runs, ok.closed),
            (
                Some("ok"),
                None,
                0,
                2,
                vec!["dockerd started again".to_string()]
            )
        );
        assert!(
            registry
                .outside("beat", "again", Duration::from_secs(1), "twice")
                .is_err(),
            "two loops on one row"
        );
    }

    /// **A failing pass is recorded, and the next pass runs** (SKEIN-1516). The loop is started on
    /// a runtime as the server starts it; its first pass errs and its second panics, and passes go
    /// on after both, the last one's success clearing the failure count.
    ///
    /// What would make it fail: [`start`]'s loop ending on an error or a panic (the run count stops
    /// at one or two); [`tick`] not catching the panic; a failure not recorded (no `error` while
    /// the count of failures climbs).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failing_pass_is_recorded_and_the_next_pass_runs() {
        let registry: &'static Registry = Box::leak(Box::default());
        let calls = Arc::new(AtomicU64::new(0));
        start(registry, Flaky(calls.clone())).unwrap();
        let mut seen = Vec::new();
        for _ in 0..400 {
            let s = registry.view().remove(0);
            if seen.last() != Some(&(s.runs, s.last, s.failures)) && !s.running {
                seen.push((s.runs, s.last, s.failures));
            }
            if s.runs >= 4 && !s.running && s.last == Some("ok") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let s = registry.view().remove(0);
        assert!(
            s.runs >= 4 && s.last == Some("ok") && s.failures == 0,
            "the loop did not go on past a failed and a panicked pass: {s:?}, seen {seen:?}"
        );
        assert!(
            calls.load(Ordering::SeqCst) >= 4,
            "fewer passes ran than the status counts"
        );
    }

    /// **Each pass's start, end, result and what it closed or why it failed are what the view
    /// shows**, one pass at a time, in the shape `/api/reconcilers` serves (SKEIN-1523).
    ///
    /// What would make it fail: [`tick`] not recording a field (the JSON after each pass differs),
    /// a failure's reason not shown, a success not clearing the reason or the count, or two
    /// reconcilers of one name registered.
    #[test]
    fn the_view_shows_each_reconcilers_last_run_and_result() {
        let registry = Registry::default();
        let calls = Arc::new(AtomicU64::new(0));
        let entry = registry.add(Flaky(calls.clone())).unwrap();
        assert!(
            registry.add(Flaky(calls)).is_err(),
            "a second reconciler of the same name was registered"
        );
        let shown = |r: &Registry| serde_json::to_value(r.view()).unwrap()[0].clone();
        let before = shown(&registry);
        assert_eq!(
            (before["runs"].clone(), before["last"].clone()),
            (0.into(), serde_json::Value::Null)
        );
        assert_eq!(before["name"], "flaky");
        assert_eq!(before["every_secs"], 0);

        assert!(tick(&entry).is_err());
        let failed = shown(&registry);
        assert_eq!(failed["last"], "failed");
        assert_eq!(failed["error"], "the fleet did not answer");
        assert_eq!(failed["failures"], 1);
        assert_eq!(failed["running"], false);
        assert!(failed["last_started"].is_string() && failed["last_ended"].is_string());

        let panicked = tick(&entry).unwrap_err();
        assert!(panicked.contains("a pass that panics"), "{panicked}");
        assert_eq!(shown(&registry)["failures"], 2);

        assert!(tick(&entry).is_ok());
        let ok = shown(&registry);
        assert_eq!(
            (
                ok["runs"].clone(),
                ok["last"].clone(),
                ok["error"].clone(),
                ok["failures"].clone(),
                ok["closed"].clone()
            ),
            (
                3.into(),
                "ok".into(),
                serde_json::Value::Null,
                0.into(),
                serde_json::json!(["closed gap 2"])
            )
        );
    }
}

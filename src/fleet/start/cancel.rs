//! **Stopping a start that is under way** (SKEIN-2066).
//!
//! A stop leaves a word on the box's start records ([`crate::state::starts::stop_asked`]) and waits
//! for the box's start lock. A start that finds the word changed since it was asked for ends: at its
//! next step, or in the middle of the clone, the launch or the provisioning, whose processes are
//! ended with it. A file, because the start may be in another process than the stop.
//!
//! What other boxes use too is not ended: bringing the fleet into line and making or fetching the
//! repo's mirror each run on a thread of their own ([`Shared`]), which a stopped start leaves to finish.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The word the last stop asked of this box left, if any.
fn stop_asked(name: &str) -> Option<String> {
    std::fs::read_to_string(crate::state::starts::stop_asked(&skein_home(), name)).ok()
}

/// Ask every start of the box that was asked for before now to end.
fn ask_to_stop(name: &str) -> Result<(), String> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = crate::state::starts::stop_asked(&skein_home(), name);
    let dir = crate::state::starts::dir(&skein_home());
    let word = format!(
        "{} {} {}",
        Utc::now().to_rfc3339(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    std::fs::create_dir_all(&dir)
        .map_err(|e| e.to_string())
        .and_then(|()| crate::util::write_atomic(&path, &dir, word.as_bytes()))
        .map_err(|why| format!("{name}'s start could not be told to stop: {why}"))
}

/// What was asked of the box when a start of it was asked for.
#[derive(Clone)]
pub(in crate::fleet) struct Since {
    name: String,
    word: Option<String>,
}

impl Since {
    pub(super) fn now(name: &str) -> Since {
        Since {
            name: name.to_string(),
            word: stop_asked(name),
        }
    }

    /// Whether a stop of the box was asked for since.
    pub(super) fn stopped(&self) -> bool {
        stop_asked(&self.name) != self.word
    }

    /// Run `run`, whose commands are ended once the box is stopped.
    pub(super) fn ending<T>(&self, run: impl FnOnce() -> T) -> T {
        let since = self.clone();
        crate::util::ended_when(move || since.stopped(), run)
    }
}

/// What a start that a stop ended fails with. It is not a failed start, and is not kept as one.
pub fn stopped_meanwhile(name: &str) -> String {
    format!("{name} was stopped, so its start did not go on")
}

/// Keep that the start of a box that was never placed was stopped, which is then all there is of it:
/// its row on the board is a stopped box's, and it can be started again or deleted. A box that is
/// placed says so by itself.
pub(super) fn remember_first_start_stopped(name: &str) {
    forget_start_failure(name);
    if shared_record(name).is_some() {
        return;
    }
    let dir = crate::state::starts::dir(&skein_home());
    let path = crate::state::starts::stopped(&skein_home(), name);
    let kept = std::fs::create_dir_all(&dir)
        .map_err(|e| e.to_string())
        .and_then(|()| crate::util::write_atomic(&path, &dir, b""));
    if let Err(why) = kept {
        eprintln!(
            "skein: {name} was stopped before it was made, and that could not be kept: {why}"
        );
    }
}

/// Whether the box was never made because its first start was stopped.
pub fn first_start_stopped(name: &str) -> bool {
    valid_name(name)
        && crate::state::starts::stopped(&skein_home(), name).exists()
        && shared_record(name).is_none()
        && !start_in_progress(name)
        && start_failure_now(name).is_none()
}

/// Whether the box's last start did not bring it up and is over: it failed, or was stopped.
pub fn first_start_ended(name: &str) -> bool {
    start_failure_now(name).is_some() || first_start_stopped(name)
}

/// How long a stop waits for a start it asked to end. The start ends in moments, but for one that is
/// in a command it has to let finish, each of which has a time limit of its own.
const STOP_WAITS: Duration = Duration::from_secs(120);

/// [`hold_start`] for a stop: any start of the box ends first, one still waiting for the box or whose
/// command has not begun included. Held until the box is stopped, so none begins meanwhile.
pub(crate) fn hold_to_stop(name: &Name) -> Result<Option<crate::state::locks::Held>, String> {
    let lock = crate::state::locks::box_start(&skein_home(), name);
    let until = std::time::Instant::now() + STOP_WAITS;
    loop {
        // Again each time: a start that began since has read the last one as from before it.
        let told = ask_to_stop(name);
        match crate::state::locks::take_within(&lock, Duration::from_millis(200)) {
            Ok(held @ Some(_)) if !start_in_progress(name) => return Ok(held),
            Ok(_) => {}
            Err(why) => {
                eprintln!(
                    "skein: could not check whether {name} is being started ({why}), so going on"
                );
                return Ok(None);
            }
        }
        told?;
        if std::time::Instant::now() >= until {
            return Err(format!(
                "{name} is still being started, restarted or deleted, so it was not stopped yet. A \
                 start ends at its next step. Stop it again then"
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Have whoever waited for the box while it was being stopped not start it now that it is.
pub(crate) fn stop_is_done(name: &Name) {
    if let Err(why) = ask_to_stop(name) {
        eprintln!("skein: {why}");
    }
}

/// How many [`Shared`] threads run in this process.
static SHARED: AtomicUsize = AtomicUsize::new(0);

/// A step of a start that others use too, on a thread of its own: a start that is stopped leaves it.
pub(in crate::fleet) struct Shared<T>(std::thread::JoinHandle<T>);

struct Counted;

impl Drop for Counted {
    fn drop(&mut self) {
        SHARED.fetch_sub(1, Ordering::SeqCst);
    }
}

impl<T: Send + 'static> Shared<T> {
    pub(super) fn begin(
        thread: &str,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> std::io::Result<Shared<T>> {
        SHARED.fetch_add(1, Ordering::SeqCst);
        let counted = Counted;
        std::thread::Builder::new()
            .name(thread.into())
            .spawn(move || {
                let _counted = counted;
                work()
            })
            .map(Shared)
    }

    pub(super) fn is_finished(&self) -> bool {
        self.0.is_finished()
    }

    /// Its answer, or `None` when the start it is for was stopped first. `Err` is a panic in it.
    /// `meanwhile` is called while it is waited for.
    pub(super) fn unless_stopped(
        self,
        since: &Since,
        mut meanwhile: impl FnMut(),
    ) -> Option<std::thread::Result<T>> {
        while !self.0.is_finished() {
            meanwhile();
            if since.stopped() {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        meanwhile();
        Some(self.0.join())
    }
}

/// Run `work`, which others use too, for the start `since` is of: its answer, or [`stopped_meanwhile`]
/// once that start is stopped, which leaves it to finish. `meanwhile` is called while it runs.
pub(super) fn shared<T: Send + 'static>(
    thread: &str,
    since: &Since,
    meanwhile: impl FnMut(),
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let running = Shared::begin(thread, work)
        .map_err(|e| format!("skein could not start a thread for a step of the start: {e}"))?;
    match running.unless_stopped(since, meanwhile) {
        None => Err(stopped_meanwhile(&since.name)),
        Some(Ok(done)) => Ok(done),
        Some(Err(panic)) => std::panic::resume_unwind(panic),
    }
}

/// Wait for what a stopped start left to finish, for a process that would end it by exiting.
pub fn finish_shared_steps() {
    while SHARED.load(Ordering::SeqCst) > 0 {
        std::thread::sleep(Duration::from_millis(50));
    }
}

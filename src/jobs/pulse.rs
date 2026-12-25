//! **A paused or stalled sandbox is noticed** (SKEIN-1613), on the queue's own two-second look
//! ([`super::watch_jobs`]), and said on the Fleet page.
//!
//! skein runs inside the sandbox, so it cannot ask anything outside whether the sandbox is paused:
//! `sbx ls` is a question about the host, which only the warden can put. What it can observe from
//! inside is its own look, which should start every [`super::LOOK_EVERY`] and take milliseconds:
//!
//! - **Paused**: the sandbox did not run at all for a while. Seen two ways, because a guest kernel
//!   either stops its monotonic clock while it is paused or lets it run on. When it stops, the wall
//!   clock (corrected from the host on resume) moved further than the monotonic one between two
//!   marks: on 2026-12-03 a box measured `uptime` advancing at about 9% of `date` for hours. When it
//!   runs on, the gap between one look's end and the next look's start is far past the interval,
//!   since nothing in the sandbox, skein included, ran to take the look on time. Either is a pause
//!   of the lost seconds, recorded once [`Pulse`]'s `paused_after` is passed.
//! - **Stalled**: a look started and has not come back: something it reads (the drop-boxes and
//!   the queue on the disk the boxes share, the kernel's cgroup counters) did not answer. That is a
//!   read that does not answer in time, which is different from one that answers with an error:
//!   an error comes back and is printed by the loop as it always was. A stall is noticed while it
//!   lasts, by a bounded wait on the look ([`timed`]), and when the look comes back it is recorded
//!   as having lasted that long.
//!
//! What skein cannot tell apart, and so does not claim to: why the sandbox paused (the computer
//! slept, the app running the sandbox paused it, or the host was too busy to give it time), and
//! which read a stalled look is stuck on. A wall clock set forward by hand reads as a pause.
//!
//! The board asks it too ([`Pulse::paused_since`], SKEIN-2070): a box's heartbeat is judged by the
//! time the sandbox ran since it, so a computer that slept is not a fleet that stopped reporting.
//!
//! Nothing here touches the sandbox: [`Pulse::seen`] is a lock and some arithmetic, so the route
//! that shows it can never hang on the stall it reports.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::future::Future;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How many seconds past the interval the sandbox must have lost before it reads as paused: five
/// looks missed. Shorter gaps are ordinary scheduling on a loaded machine, and saying "paused for
/// 3 s" every few minutes would be noise.
pub const PAUSED_AFTER: Duration = Duration::from_secs(10);

/// How long a look may go without coming back before it reads as stalled. A look takes
/// milliseconds; the queue's own view is called out of date after 20 s (`VIEW_FRESH`), so this
/// waits past that rather than say the same thing twice for a slow disk.
pub const STALLED_AFTER: Duration = Duration::from_secs(30);

/// How long what happened stays on the Fleet page: an hour, as finished jobs do.
pub const KEEP: Duration = Duration::from_secs(3600);

/// The most happenings kept, however many an hour holds. A sandbox paused every 12 s for an hour
/// is 300; past this the oldest go first.
const MOST: usize = 400;

/// The skein-server's own: the queue's loop marks it, `/api/fleet/jobs` reads it.
pub static PULSE: Pulse = Pulse::new(super::LOOK_EVERY, PAUSED_AFTER, STALLED_AFTER);

/// Both clocks at one moment: the monotonic one the look is scheduled on, and the wall clock the
/// host corrects.
#[derive(Clone, Copy, Debug)]
pub struct Clocks {
    pub mono: Instant,
    pub wall: DateTime<Utc>,
}

impl Clocks {
    pub fn now() -> Clocks {
        Clocks {
            mono: Instant::now(),
            wall: Utc::now(),
        }
    }
}

/// What happened to the sandbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Paused,
    Stalled,
}

/// One thing that happened and is over: what, for how long, and how long ago it ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Happened {
    pub kind: Kind,
    pub secs: u64,
    /// RFC3339, when it ended.
    pub until: String,
    pub ago_secs: u64,
}

/// What `/api/fleet/jobs` carries as `sandbox`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Seen {
    /// How long the look now running has gone without coming back, once that is a stall; `None`
    /// while the sandbox answers.
    pub stalled_secs: Option<u64>,
    /// What happened in the last [`KEEP`], newest first.
    pub recent: Vec<Happened>,
}

#[derive(Clone, Debug)]
struct Past {
    kind: Kind,
    secs: u64,
    until: DateTime<Utc>,
}

/// One pause of the sandbox, as `pauses.json` holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pause {
    pub secs: u64,
    /// RFC3339, when it ended.
    pub until: String,
}

struct Inner {
    /// The last mark, a look's start or its end.
    last: Option<Clocks>,
    /// The last look's end.
    ended: Option<Clocks>,
    /// The look now running began here.
    looking: Option<Clocks>,
    past: VecDeque<Past>,
}

impl Inner {
    fn pauses(&self) -> Vec<Pause> {
        self.past
            .iter()
            .filter(|p| p.kind == Kind::Paused)
            .map(|p| Pause {
                secs: p.secs,
                until: p.until.to_rfc3339(),
            })
            .collect()
    }

    /// The time lost between the last mark and `at`: what the wall clock moved past the monotonic
    /// one, and, between two looks, how late `at` is for the next, which comes `every` after the
    /// last ended.
    fn lost(&self, every: Duration, at: Clocks) -> Duration {
        let late = match (self.looking, self.ended) {
            (None, Some(end)) => at
                .mono
                .saturating_duration_since(end.mono)
                .saturating_sub(every),
            _ => Duration::ZERO,
        };
        self.last.map(|p| uncounted(p, at)).unwrap_or_default() + late
    }
}

/// The queue's look, marked at each start and end.
pub struct Pulse {
    every: Duration,
    paused_after: Duration,
    stalled_after: Duration,
    inner: Mutex<Inner>,
}

/// The seconds the wall clock moved past the monotonic one between two marks: the time the
/// sandbox's own clock did not count. A wall clock that went back counts nothing.
fn uncounted(from: Clocks, to: Clocks) -> Duration {
    let wall = (to.wall - from.wall).to_std().unwrap_or_default();
    wall.saturating_sub(to.mono.saturating_duration_since(from.mono))
}

impl Pulse {
    pub const fn new(every: Duration, paused_after: Duration, stalled_after: Duration) -> Pulse {
        Pulse {
            every,
            paused_after,
            stalled_after,
            inner: Mutex::new(Inner {
                last: None,
                ended: None,
                looking: None,
                past: VecDeque::new(),
            }),
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn keep(&self, s: &mut Inner, kind: Kind, lost: Duration, until: DateTime<Utc>) {
        let floor = match kind {
            Kind::Paused => self.paused_after,
            Kind::Stalled => self.stalled_after,
        };
        if lost < floor {
            return;
        }
        s.past.push_back(Past {
            kind,
            secs: lost.as_secs_f64().round() as u64,
            until,
        });
        while s.past.len() > MOST
            || s.past
                .front()
                .is_some_and(|p| (until - p.until).to_std().unwrap_or_default() >= KEEP)
        {
            s.past.pop_front();
        }
    }

    /// A look starts.
    pub fn began(&self, at: Clocks) {
        let mut s = self.inner();
        let lost = s.lost(self.every, at);
        self.keep(&mut s, Kind::Paused, lost, at.wall);
        s.last = Some(at);
        s.looking = Some(at);
    }

    /// A look came back. Answers how long it was out when that was a stall, so the loop can say
    /// the sandbox answers again.
    pub fn ended(&self, at: Clocks) -> Option<Duration> {
        let mut s = self.inner();
        let lost = s.lost(self.every, at);
        self.keep(&mut s, Kind::Paused, lost, at.wall);
        let out = s
            .looking
            .take()
            .map(|b| at.mono.saturating_duration_since(b.mono));
        if let Some(out) = out {
            self.keep(&mut s, Kind::Stalled, out, at.wall);
        }
        s.last = Some(at);
        s.ended = Some(at);
        out.filter(|d| *d >= self.stalled_after)
    }

    /// How much of the time from `since` to `at` the sandbox did not run: each pause kept that
    /// ended after `since`, as far as it reaches past it, and the one `at` is the first moment
    /// after, which no look has marked yet. Where no look is made, as in a command, the pauses are
    /// the ones skein-server kept at `kept` ([`Pulse::keep_at`]).
    pub fn paused_since(&self, kept: &Path, since: DateTime<Utc>, at: Clocks) -> Duration {
        let s = self.inner();
        let looks = s.last.is_some();
        let now = Some(s.lost(self.every, at)).filter(|lost| *lost >= self.paused_after);
        let mut pauses = s.pauses();
        drop(s);
        if !looks {
            pauses = crate::util::read_json_or_why(kept)
                .ok()
                .flatten()
                .unwrap_or_default();
        }
        pauses
            .into_iter()
            .filter_map(|p| Some((Duration::from_secs(p.secs), rfc3339(&p.until)?)))
            .chain(now.map(|lost| (lost, at.wall)))
            .map(|(lost, until)| lost.min((until - since).to_std().unwrap_or_default()))
            .sum()
    }

    /// Write the pauses seen at `path` (`state::home::pauses`), for the commands that read a box's signals beside
    /// skein-server and make no look of their own (SKEIN-2095). Only when they are not `kept`, what
    /// this wrote last, so a look that saw nothing new writes nothing.
    pub fn keep_at(&self, path: &Path, kept: &mut Vec<Pause>) -> Result<(), String> {
        let pauses = self.inner().pauses();
        if pauses.is_empty() || pauses == *kept {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&pauses).map_err(|e| e.to_string())?;
        let dir = path.parent().unwrap_or(path);
        crate::util::write_atomic(path, dir, &bytes)?;
        *kept = pauses;
        Ok(())
    }

    /// What the Fleet page is told, as of `at`.
    pub fn seen(&self, at: Clocks) -> Seen {
        let s = self.inner();
        let stalled_secs = s
            .looking
            .map(|b| at.mono.saturating_duration_since(b.mono))
            .filter(|d| *d >= self.stalled_after)
            .map(|d| d.as_secs());
        let recent = s
            .past
            .iter()
            .rev()
            .filter_map(|p| {
                let ago = (at.wall - p.until).to_std().unwrap_or_default();
                (ago < KEEP).then(|| Happened {
                    kind: p.kind,
                    secs: p.secs,
                    until: p.until.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    ago_secs: ago.as_secs(),
                })
            })
            .collect();
        Seen {
            stalled_secs,
            recent,
        }
    }
}

/// One look, marked on `pulse` and waited for in bounds of its `stalled_after`: when a bound
/// passes with no answer, `say` is told once that the sandbox is not answering, and once more
/// when it answers again. The look itself is never abandoned, because what it carries (the
/// queue's rates, the machine's readings) is wanted back.
pub async fn timed<T, F>(pulse: &Pulse, look: F, say: &mut (dyn FnMut(String) + Send)) -> T
where
    F: Future<Output = T>,
{
    pulse.began(Clocks::now());
    let mut look = std::pin::pin!(look);
    let mut said = false;
    let answer = loop {
        match tokio::time::timeout(pulse.stalled_after, &mut look).await {
            Ok(answer) => break answer,
            Err(_) if !said => {
                said = true;
                say(format!(
                    "skein: the sandbox has not answered the heavy-work queue's look for {}s; \
                     no job starts or ends until it does",
                    pulse.stalled_after.as_secs()
                ));
            }
            Err(_) => {}
        }
    };
    if let Some(out) = pulse.ended(Clocks::now()) {
        say(format!(
            "skein: the sandbox answers the heavy-work queue again, after {}s",
            out.as_secs()
        ));
    }
    answer
}

// ------------------------------------------------------------------------------------------------
// The host slept: what each box's agent is told (SKEIN-1874)
// ------------------------------------------------------------------------------------------------

/// How much time the sandbox must have lost to pauses, in one run of them, before its boxes are
/// told. Under it the pause is the Fleet page's alone: a lid closed for a minute moves nothing an
/// agent is waiting on far enough to misread.
pub const SLEPT_AFTER: Duration = Duration::from_secs(300);

/// How long the sandbox may run between two pauses for them to count as one sleep. A computer
/// asleep can wake for a moment and sleep again, and a sandbox the host barely schedules runs in
/// slivers (the 2026-12-03 box measured its `uptime` at about 9% of `date` for hours); either way
/// it is one sleep to the agent, told once, with the time lost in all of it.
pub const SLEEP_JOINS_WITHIN: Duration = Duration::from_secs(300);

/// How long after a sleep ends its boxes are still told of it: a session idle overnight hears it at
/// its owner's first prompt of the day.
pub const SLEPT_STANDS_FOR: Duration = Duration::from_secs(12 * 60 * 60);

/// One sleep of the host, as each box's signal file carries it (`resource_signal::Signals`'
/// `slept`). Worked out on the resource signal's minute from [`Seen`]'s pauses and the previous
/// file's, so it outlives the hour [`Pulse`] keeps a pause and a skein-server restart.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slept {
    /// RFC3339, when the first pause of the run began, as the wall clock reads it.
    pub from: String,
    /// RFC3339, when its last pause ended.
    pub until: String,
    /// Seconds lost to the run's pauses together.
    pub secs: u64,
    /// Minted once the run has lost [`SLEPT_AFTER`], and kept however long the run goes on: the
    /// plugin tells a session one sleep per id. Empty while the run is under the line.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub crossing_id: String,
    /// What the agent is told. Empty while `crossing_id` is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

fn rfc3339(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn since(then: DateTime<Utc>, at: DateTime<Utc>) -> Duration {
    (at - then).to_std().unwrap_or_default()
}

/// The sleep a box's file carries at `at`, from the previous file's and the pauses [`Pulse::seen`]
/// holds (newest first, as it gives them). A pause that ended no later than the previous run is
/// already in it. Pure: the clock is `at`.
pub fn slept(prev: Option<&Slept>, pauses: &[Happened], at: DateTime<Utc>) -> Option<Slept> {
    let mut run = prev
        .filter(|s| rfc3339(&s.until).is_some_and(|u| since(u, at) < SLEPT_STANDS_FOR))
        .cloned();
    for p in pauses.iter().rev().filter(|p| p.kind == Kind::Paused) {
        let Some(until) = rfc3339(&p.until) else {
            continue;
        };
        let began = until - chrono::Duration::seconds(p.secs as i64);
        let last = run.as_ref().and_then(|r| rfc3339(&r.until));
        if last.is_some_and(|l| until <= l) {
            continue;
        }
        match run.as_mut() {
            Some(r) if last.is_some_and(|l| since(l, began) <= SLEEP_JOINS_WITHIN) => {
                r.until = p.until.clone();
                r.secs += p.secs;
            }
            _ => {
                run = Some(Slept {
                    from: began.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    until: p.until.clone(),
                    secs: p.secs,
                    ..Default::default()
                })
            }
        }
    }
    let mut run = run?;
    if run.crossing_id.is_empty() {
        if run.secs < SLEPT_AFTER.as_secs() {
            // A run under the line that can no longer grow is dropped, never told.
            let ended = rfc3339(&run.until).map_or(SLEEP_JOINS_WITHIN, |u| since(u, at));
            return (ended <= SLEEP_JOINS_WITHIN).then_some(run);
        }
        let from = rfc3339(&run.from).map_or(0, |f| f.timestamp());
        run.crossing_id = format!("host-slept-{from}");
    }
    run.text = slept_words(run.secs, &run.until);
    Some(run)
}

/// What the agent is told of one sleep. skein cannot see why the sandbox stopped (this module's
/// own doc), so it says what it measured and names the likely cause as likely.
fn slept_words(secs: u64, until: &str) -> String {
    let minutes = (secs + 30) / 60;
    let lost = match minutes {
        m if m < 120 => format!("{m} minutes"),
        m => format!("{} hours", (m + 30) / 60),
    };
    let until = rfc3339(until).map_or_else(
        || until.to_string(),
        |u| u.format("%-d %b %H:%M UTC").to_string(),
    );
    format!(
        "skein: this sandbox was not running for about {lost}, until {until}, most likely \
         because the computer slept. Timers, CI waits and tracker leases may have moved on \
         meanwhile; check them before relying on them."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY: Duration = Duration::from_secs(2);

    fn pulse() -> Pulse {
        Pulse::new(EVERY, PAUSED_AFTER, STALLED_AFTER)
    }

    /// Clocks `mono` and `wall` seconds after a fixed start, each on its own.
    struct Start(Clocks);
    impl Start {
        fn new() -> Start {
            Start(Clocks {
                mono: Instant::now(),
                wall: DateTime::parse_from_rfc3339("2026-12-03T12:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc),
            })
        }
        fn at(&self, mono: f64, wall: f64) -> Clocks {
            Clocks {
                mono: self.0.mono + Duration::from_secs_f64(mono),
                wall: self.0.wall + chrono::Duration::milliseconds((wall * 1000.0) as i64),
            }
        }
    }

    /// A look every 2 s, each taking 10 ms, from `from` for `n` looks on both clocks alike.
    fn steady(p: &Pulse, s: &Start, from: f64, n: usize) -> f64 {
        let mut t = from;
        for _ in 0..n {
            p.began(s.at(t, t));
            p.ended(s.at(t + 0.01, t + 0.01));
            t += 2.0;
        }
        t
    }

    // What would make it fail: a pause read from the monotonic clock alone, which is the one a
    // guest kernel stops (the 2026-12-03 box), or the floor dropped so ordinary looks report.
    #[test]
    fn a_sandbox_whose_clock_stopped_reads_as_paused_for_the_seconds_it_lost() {
        let (p, s) = (pulse(), Start::new());
        let t = steady(&p, &s, 0.0, 5);
        assert_eq!(
            p.seen(s.at(t, t)),
            Seen::default(),
            "ordinary looks report nothing"
        );
        // The next look is on time by the sandbox's clock, and four minutes late by the host's.
        p.began(s.at(t, t + 240.0));
        p.ended(s.at(t + 0.01, t + 240.01));
        let seen = p.seen(s.at(t + 60.0, t + 300.0));
        assert_eq!(seen.stalled_secs, None);
        assert_eq!(seen.recent.len(), 1, "{seen:?}");
        let h = &seen.recent[0];
        assert_eq!((h.kind, h.secs, h.ago_secs), (Kind::Paused, 240, 60));
        assert_eq!(h.until, "2026-12-03T12:04:10Z");
    }

    // What would make it fail: a pause read from the wall clock alone, which a guest whose
    // monotonic clock runs on through a pause also moves only as far as the monotonic one.
    #[test]
    fn a_sandbox_whose_clock_ran_on_reads_as_paused_by_the_look_that_came_late() {
        let (p, s) = (pulse(), Start::new());
        let t = steady(&p, &s, 0.0, 3);
        p.began(s.at(t + 90.0, t + 90.0));
        let seen = p.seen(s.at(t + 91.0, t + 91.0));
        assert_eq!(seen.recent.len(), 1, "{seen:?}");
        assert_eq!(
            (seen.recent[0].kind, seen.recent[0].secs),
            (Kind::Paused, 90)
        );
    }

    // What would make it fail: no floor, a wall clock set back read as a pause, or a slow look
    // (both clocks moving) read as a pause rather than as what it is.
    #[test]
    fn short_gaps_a_clock_set_back_and_a_slow_look_are_not_pauses() {
        let (p, s) = (pulse(), Start::new());
        let t = steady(&p, &s, 0.0, 3);
        // Late by 9 s, under the floor.
        p.began(s.at(t + 9.0, t + 9.0));
        p.ended(s.at(t + 9.01, t + 9.01));
        // The wall clock set back an hour.
        p.began(s.at(t + 11.0, t + 11.0 - 3600.0));
        p.ended(s.at(t + 11.01, t + 11.01 - 3600.0));
        // A look that took 20 s on both clocks: slow, not paused, and under a stall.
        p.began(s.at(t + 13.0, t + 13.0 - 3600.0));
        p.ended(s.at(t + 33.0, t + 33.0 - 3600.0));
        assert_eq!(p.seen(s.at(t + 34.0, t + 34.0 - 3600.0)), Seen::default());
    }

    // What would make it fail: only the pauses a look has marked counted (the first ask after a
    // pause is as likely before that look as after it), a pause counted whole for a moment in the
    // middle of it, or one that ended before the moment counted at all.
    #[test]
    fn the_time_the_sandbox_did_not_run_since_a_moment_is_known_before_and_after_the_next_look() {
        let secs = |d: Duration| d.as_secs_f64().round() as u64;
        // The monotonic clock stopped for the pause, and ran on through it.
        for mono in [0.0, 600.0] {
            let (p, s) = (pulse(), Start::new());
            let t = steady(&p, &s, 0.0, 5);
            let seen = |wall: f64| s.at(0.0, wall).wall;
            let woke = s.at(t + mono, t + 600.0);
            assert_eq!(
                secs(p.paused_since(Path::new("/dev/null/none"), seen(t - 5.0), woke)),
                600
            );
            p.began(woke);
            let later = s.at(t + mono + 1.0, t + 601.0);
            assert_eq!(
                secs(p.paused_since(Path::new("/dev/null/none"), seen(t - 5.0), later)),
                600
            );
            assert_eq!(
                secs(p.paused_since(Path::new("/dev/null/none"), seen(t + 400.0), later)),
                200
            );
            assert_eq!(
                secs(p.paused_since(Path::new("/dev/null/none"), seen(t + 600.0), later)),
                0
            );
        }
        // No look was ever made: nothing is known of a pause.
        let s = Start::new();
        assert_eq!(
            secs(pulse().paused_since(Path::new("/dev/null/none"), s.0.wall, s.at(900.0, 900.0))),
            0
        );
    }

    // What would make it fail: what happened kept forever, so the page warns about last week.
    #[test]
    fn what_happened_is_shown_for_an_hour_newest_first() {
        let (p, s) = (pulse(), Start::new());
        p.began(s.at(0.0, 0.0));
        p.ended(s.at(0.01, 0.01));
        // Paused 30 s, then 600 s.
        p.began(s.at(2.0, 32.0));
        p.ended(s.at(2.01, 32.01));
        p.began(s.at(4.0, 634.0));
        let seen = p.seen(s.at(5.0, 635.0));
        assert_eq!(
            seen.recent.iter().map(|h| h.secs).collect::<Vec<_>>(),
            vec![600, 30],
            "newest first"
        );
        let later = p.seen(s.at(5.0, 32.0 + 3601.0));
        assert_eq!(
            later.recent.len(),
            1,
            "the older one is gone after an hour: {later:?}"
        );
        assert_eq!(p.seen(s.at(5.0, 634.0 + 3600.0)).recent.len(), 0);
    }

    fn paused(secs: u64, until: &str) -> Happened {
        Happened {
            kind: Kind::Paused,
            secs,
            until: until.into(),
            ago_secs: 0,
        }
    }

    fn utc(s: &str) -> DateTime<Utc> {
        rfc3339(s).unwrap()
    }

    // What would make it fail: pauses never joined (a computer that wakes for a moment between
    // two four-minute naps is never told, and one that naps longer is told twice), a told sleep
    // given a new id when it grows, or a sleep that never stops standing.
    #[test]
    fn pauses_close_together_are_one_sleep_told_by_one_id_for_twelve_hours() {
        // Two four-minute pauses a minute apart (newest first, as `seen` gives them).
        let naps = [
            paused(240, "2026-12-03T12:09:00Z"),
            paused(240, "2026-12-03T12:04:00Z"),
        ];
        let one = slept(None, &naps[1..], utc("2026-12-03T12:04:30Z")).unwrap();
        assert_eq!(
            one.crossing_id, "",
            "four minutes is under the line: {one:?}"
        );
        let both = slept(Some(&one), &naps, utc("2026-12-03T12:09:30Z")).unwrap();
        assert_eq!(
            (both.from.as_str(), both.secs),
            ("2026-12-03T12:00:00Z", 480),
            "{both:?}"
        );
        assert!(!both.crossing_id.is_empty(), "{both:?}");
        assert!(
            both.text.contains("about 8 minutes, until 3 Dec 12:09 UTC"),
            "{both:?}"
        );

        // A third nap an hour later is a new sleep; one two minutes later grows this one.
        let grown = slept(
            Some(&both),
            &[paused(120, "2026-12-03T12:13:00Z"), naps[0].clone()],
            utc("2026-12-03T12:13:30Z"),
        )
        .unwrap();
        assert_eq!(
            (grown.secs, grown.crossing_id.as_str()),
            (600, both.crossing_id.as_str())
        );
        let later = slept(
            Some(&grown),
            &[paused(600, "2026-12-03T13:30:00Z")],
            utc("2026-12-03T13:31:00Z"),
        )
        .unwrap();
        assert_ne!(later.crossing_id, grown.crossing_id);

        // The same pauses seen again on the next minute change nothing.
        assert_eq!(
            slept(
                Some(&later),
                &[paused(600, "2026-12-03T13:30:00Z")],
                utc("2026-12-03T13:32:00Z")
            ),
            Some(later.clone())
        );
        assert_eq!(
            slept(Some(&later), &[], utc("2026-12-04T01:29:00Z")),
            Some(later.clone())
        );
        assert_eq!(slept(Some(&later), &[], utc("2026-12-04T01:31:00Z")), None);
        // A run under the line that can no longer grow is dropped.
        assert_eq!(slept(None, &naps[1..], utc("2026-12-03T12:10:00Z")), None);
    }

    fn fast() -> Pulse {
        Pulse::new(EVERY, PAUSED_AFTER, Duration::from_millis(100))
    }

    // What would make it fail: the wait on the look unbounded (nothing said, nothing seen while it
    // hangs), or the line said at every bound rather than once.
    #[tokio::test]
    async fn a_look_that_never_answers_is_seen_as_stalled_while_it_hangs_and_said_once() {
        let p = fast();
        let said = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let into = said.clone();
        let mut say = move |l: String| into.lock().unwrap().push(l);
        tokio::select! {
            _ = timed(&p, std::future::pending::<()>(), &mut say) => panic!("a look that never answers came back"),
            _ = tokio::time::sleep(Duration::from_millis(450)) => {}
        }
        let seen = p.seen(Clocks::now());
        assert!(seen.stalled_secs.is_some(), "{seen:?}");
        assert!(
            seen.recent.is_empty(),
            "a stall still going is not yet in the past: {seen:?}"
        );
        let said = said.lock().unwrap().clone();
        assert_eq!(said.len(), 1, "said once, not at every bound: {said:?}");
        assert!(said[0].contains("has not answered"), "{said:?}");
    }

    // What would make it fail: the stall never cleared when the answer came, or the late answer
    // lost (the look abandoned at the bound, taking the queue's readings with it).
    #[tokio::test]
    async fn a_look_that_answers_late_clears_the_stall_and_is_kept_as_one_that_happened() {
        let p = fast();
        let said = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let into = said.clone();
        let mut say = move |l: String| into.lock().unwrap().push(l);
        let late = async {
            tokio::time::sleep(Duration::from_millis(350)).await;
            7
        };
        let mid = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            p.seen(Clocks::now())
        };
        let (answer, during) = tokio::join!(timed(&p, late, &mut say), mid);
        assert_eq!(answer, 7, "the late answer is the look's own");
        assert!(
            during.stalled_secs.is_some(),
            "while it was out: {during:?}"
        );
        let after = p.seen(Clocks::now());
        assert_eq!(
            after.stalled_secs, None,
            "cleared once it answered: {after:?}"
        );
        assert_eq!(after.recent.len(), 1, "{after:?}");
        assert_eq!(after.recent[0].kind, Kind::Stalled);
        let said = said.lock().unwrap().clone();
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(
            said[1].contains("answers the heavy-work queue again"),
            "{said:?}"
        );
    }

    // What would make it fail: every look recorded as a stall, however quick.
    #[tokio::test]
    async fn a_look_that_answers_in_time_says_nothing() {
        let p = fast();
        let mut said = Vec::new();
        let mut say = |l: String| said.push(l);
        assert_eq!(timed(&p, async { 1 }, &mut say).await, 1);
        assert!(said.is_empty(), "{said:?}");
        assert_eq!(p.seen(Clocks::now()), Seen::default());
    }
}

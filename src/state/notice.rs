//! **"Restart them all": the running boxes on the old build, restarted a few at a time, each with
//! notice if it has work running** (SKEIN-1428).
//!
//! One run at a time, in `restarts.json` under the home ([`Run`]), a [`Notice`] per box. A box with
//! no work running restarts at once. One with work is given [`NOTICE`]: until then it may finish or
//! save, may ask once for up to [`MORE_MAX`] more minutes, and restarts as soon as it is idle. What
//! to do about one box is [`step`], a function of its record and what is seen of it, so a server
//! that restarts mid-wait goes on from the file: the time due does not move, and a box restarted
//! already has another start ([`Start`]) than the one the run found, so it is not restarted twice.
//!
//! What the box's agent is told is [`Told`], the box's `signals/notice.json`, kept equal to the
//! record. `fleet::restarts` carries the steps out.

use chrono::{DateTime, Duration, Utc};
use std::collections::BTreeMap;
use std::path::Path;

/// How long a box with work running has from the notice to its restart.
pub const NOTICE: Duration = Duration::minutes(2);

/// The most minutes one ask for more time may add.
pub const MORE_MAX: u32 = 10;

/// The most boxes restarting at one time: a start is minutes of disk and cores every box shares.
pub const AT_ONCE: usize = 3;

/// How long a finished run is still shown.
pub const SHOWN_AFTER: Duration = Duration::minutes(10);

/// How long a box that was told of its restart can still be told it was called off.
const OFF_TOLD_FOR: Duration = Duration::minutes(5);

/// Which start of a box is running: its anchor's boot, pid and start time, from its placement
/// record. Another one is another start.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Start {
    pub boot: String,
    pub pid: u32,
    pub at: u64,
}

impl From<&super::places::PlaceRecord> for Start {
    fn from(r: &super::places::PlaceRecord) -> Start {
        Start {
            boot: r.generation.clone(),
            pid: r.ns_pid,
            at: r.ns_start,
        }
    }
}

/// The one ask for more time a box made and was given.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct More {
    /// The request in the box's outbox.
    pub id: String,
    pub minutes: u32,
    pub why: String,
}

/// How a box's part in the run ended.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum End {
    /// It runs on another start than the one the run found, whoever restarted it.
    Restarted,
    /// Its restart did not bring it back, or brought it back without its agent, and why.
    Failed(String),
    /// It was stopped or removed before its restart, which is then not skein's to undo.
    Stopped,
    /// The person called the run off before its restart began.
    Cancelled,
}

/// One box's notice.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Notice {
    /// The start the run is to replace.
    pub start: Start,
    /// When the box was given notice: when it was first seen with work running. Empty until then,
    /// since a box with none restarts at once.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "maybe_at")]
    pub given: Option<DateTime<Utc>>,
    /// When it restarts, working or not.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "maybe_at")]
    pub due: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<More>,
    /// When its restart began, written before the box is stopped.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "maybe_at")]
    pub going: Option<DateTime<Utc>>,
    /// Whether it still had work running when its restart began, so it is told to carry on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut_off: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<End>,
}

impl Notice {
    /// Whether the box waits for its restart: not begun, and not ended.
    pub fn waits(&self) -> bool {
        self.going.is_none() && self.end.is_none()
    }
}

/// A time in a file: RFC 3339, in UTC.
mod at {
    use chrono::{DateTime, Utc};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(at: &DateTime<Utc>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<DateTime<Utc>, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// [`at`], or none.
mod maybe_at {
    use chrono::{DateTime, Utc};
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(at: &Option<DateTime<Utc>>, s: S) -> Result<S::Ok, S::Error> {
        match at {
            Some(at) => super::at::serialize(at, s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<DateTime<Utc>>, D::Error> {
        super::at::deserialize(d).map(Some)
    }
}

/// One press of "Restart them all".
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Run {
    pub id: String,
    #[serde(with = "at")]
    pub begun: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "maybe_at")]
    pub cancelled: Option<DateTime<Utc>>,
    /// When the last of its boxes ended.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "maybe_at")]
    pub ended: Option<DateTime<Utc>>,
    pub boxes: BTreeMap<String, Notice>,
}

impl Run {
    pub fn standing(&self) -> bool {
        self.ended.is_none()
    }

    /// Mark the run ended once each of its boxes is.
    fn settle(&mut self, now: DateTime<Utc>) {
        if self.ended.is_none() && self.boxes.values().all(|n| n.end.is_some()) {
            self.ended = Some(now);
        }
    }
}

/// `restarts.json` under the home: `Ok(None)` when no run was ever made.
pub fn read(home: &Path) -> Result<Option<Run>, String> {
    crate::util::read_json_or_why::<Option<Run>>(&super::home::restarts(home)).map(Option::flatten)
}

/// Write the file whole. Takes no lock: [`change`] holds it.
pub fn write(home: &Path, run: &Option<Run>) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| format!("mkdir {}: {e}", home.display()))?;
    let bytes = serde_json::to_vec_pretty(run).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&super::home::restarts(home), home, &bytes)
}

/// Read, change and write the run under its lock, refusing over a file that will not parse. A run
/// whose last box ended in `f` is marked ended.
fn change<R>(
    home: &Path,
    now: DateTime<Utc>,
    f: impl FnOnce(&mut Option<Run>) -> Result<R, String>,
) -> Result<R, String> {
    super::locks::hold(&super::locks::restarts(home), || {
        let mut run = read(home)
            .map_err(|why| super::locks::unreadable_refusal(&super::home::restarts(home), &why))?;
        let before = run.clone();
        let out = f(&mut run)?;
        if let Some(run) = run.as_mut() {
            run.settle(now);
        }
        if run != before {
            write(home, &run)?;
        }
        Ok(out)
    })
}

/// Begin a run over `boxes`, each with the start it is to replace. Refused while one stands.
pub fn begin(
    home: &Path,
    id: &str,
    boxes: BTreeMap<String, Start>,
    now: DateTime<Utc>,
) -> Result<(), String> {
    if boxes.is_empty() {
        return Err("none of those boxes is running on the old build any more".into());
    }
    change(home, now, |run| {
        if run.as_ref().is_some_and(Run::standing) {
            return Err("skein is already restarting the boxes on the old build".into());
        }
        *run = Some(Run {
            id: id.into(),
            begun: now,
            cancelled: None,
            ended: None,
            boxes: boxes
                .into_iter()
                .map(|(name, start)| {
                    let notice = Notice {
                        start,
                        ..Notice::default()
                    };
                    (name, notice)
                })
                .collect(),
        });
        Ok(())
    })
}

/// Change one box's notice in the standing run, if it is in it. Returns what `f` did.
pub fn change_box<R>(
    home: &Path,
    name: &str,
    now: DateTime<Utc>,
    f: impl FnOnce(&mut Notice) -> R,
) -> Result<Option<R>, String> {
    change(home, now, |run| {
        Ok(run
            .as_mut()
            .filter(|r| r.standing())
            .and_then(|r| r.boxes.get_mut(name))
            .map(f))
    })
}

/// "Restart now": every box still waiting is due at once. Whether a run stood.
pub fn hurry(home: &Path, now: DateTime<Utc>) -> Result<bool, String> {
    change(home, now, |run| {
        let Some(run) = run.as_mut().filter(|r| r.standing()) else {
            return Ok(false);
        };
        for n in run.boxes.values_mut().filter(|n| n.waits()) {
            n.given = n.given.or(Some(now));
            n.due = Some(n.due.map_or(now, |due| due.min(now)));
        }
        Ok(true)
    })
}

/// "Cancel": every box still waiting is left as it is; one whose restart began goes on. Whether a
/// run stood.
pub fn cancel(home: &Path, now: DateTime<Utc>) -> Result<bool, String> {
    change(home, now, |run| {
        let Some(run) = run.as_mut().filter(|r| r.standing()) else {
            return Ok(false);
        };
        run.cancelled = Some(now);
        for n in run.boxes.values_mut().filter(|n| n.waits()) {
            n.end = Some(End::Cancelled);
        }
        Ok(true)
    })
}

/// What is seen of one box now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// Whether it is running; `None` when skein cannot tell.
    pub up: Option<bool>,
    /// Its placement record's start.
    pub start: Option<Start>,
    pub work: bool,
}

/// What to do about one box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Nothing, for now.
    Wait,
    /// It has work running and has no notice yet: give it.
    Give,
    /// Restart it.
    Go,
    /// Its part is over.
    End(End),
}

/// **What to do about one box that has not ended.** Not asked about a box this server is restarting
/// at the moment: one with `going` set here was being restarted by a server that stopped.
pub fn step(n: &Notice, seen: &Seen, now: DateTime<Utc>) -> Step {
    let Some(up) = seen.up else {
        return Step::Wait;
    };
    let another = seen.start.as_ref().is_some_and(|s| *s != n.start);
    match (up, another) {
        (true, true) => return Step::End(End::Restarted),
        // Its restart began and it is not up on another start: finish it, stopped or not.
        _ if n.going.is_some() => return Step::Go,
        (false, _) => return Step::End(End::Stopped),
        (true, false) => {}
    }
    match (seen.work, n.due) {
        (false, _) => Step::Go,
        (true, None) => Step::Give,
        (true, Some(due)) if due <= now => Step::Go,
        (true, Some(_)) => Step::Wait,
    }
}

/// Why skein will not give a box more time, or `None` when it will.
pub fn more_problem(run: Option<&Run>, name: &str, minutes: u64, why: &str) -> Option<String> {
    let notice = run
        .filter(|r| r.standing())
        .and_then(|r| r.boxes.get(name))
        .filter(|n| n.end.is_none());
    let Some(n) = notice else {
        return Some("this box is not about to be restarted".into());
    };
    if n.going.is_some() {
        return Some("its restart has already begun".into());
    }
    if let Some(m) = &n.more {
        return Some(format!(
            "you already asked once, and were given {} more minute{}",
            m.minutes,
            if m.minutes == 1 { "" } else { "s" }
        ));
    }
    if !(1..=u64::from(MORE_MAX)).contains(&minutes) {
        return Some(format!("ask for 1 to {MORE_MAX} minutes"));
    }
    if why.trim().is_empty() {
        return Some("say why, for the person who is waiting".into());
    }
    None
}

/// Give a waiting box the time it asked for. Whether it was given: not once its restart began, nor
/// a second time. The same request given twice is given once.
pub fn give_more(home: &Path, name: &str, more: More, now: DateTime<Utc>) -> Result<bool, String> {
    change_box(home, name, now, |n| {
        if n.more.as_ref().is_some_and(|m| m.id == more.id) {
            return true;
        }
        if !n.waits() || n.more.is_some() {
            return false;
        }
        n.given = n.given.or(Some(now));
        n.due = Some(n.due.unwrap_or(now + NOTICE) + Duration::minutes(more.minutes.into()));
        n.more = Some(more);
        true
    })
    .map(|did| did.unwrap_or(false))
}

/// **What a box's agent is told**, in its `signals/notice.json`: skein's words, in which `{left}`
/// stands for the time from when they are read until `due`. Said once to a session, by `id`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Told {
    pub id: String,
    pub text: String,
    /// When the box restarts; none on the notice that it does not.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "maybe_at")]
    pub due: Option<DateTime<Utc>>,
    /// The notice this calls off: only a session that was told that one is told this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calls_off: Option<String>,
    /// The restart has begun: nothing is left to say, and no heavy job starts in the box.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub going: bool,
}

/// What box `name`'s file should hold now, or `None` for no file.
pub fn told(run: Option<&Run>, name: &str, now: DateTime<Utc>) -> Option<Told> {
    let run = run?;
    let n = run.boxes.get(name)?;
    n.given?;
    let id = format!("restart-{}", run.id);
    match &n.end {
        None => Some(Told {
            id,
            text: format!(
                "skein will restart this box in {{left}}: the person restarted all boxes on the \
                 old build. Everything running in it stops; files and this conversation are kept. \
                 Save or finish now. If you need longer, run `skein-more-time <minutes> \
                 \"<why>\"` (up to {MORE_MAX} minutes). You can ask once."
            ),
            due: n.due,
            calls_off: None,
            going: n.going.is_some(),
        }),
        Some(End::Cancelled) if run.cancelled.is_some_and(|at| now < at + OFF_TOLD_FOR) => {
            Some(Told {
                id: format!("{id}-off"),
                text: "The restart was called off. Carry on.".into(),
                due: None,
                calls_off: Some(id),
                going: false,
            })
        }
        Some(_) => None,
    }
}

/// Make box `name`'s file equal to `want`, writing only a change. Whether it was changed.
pub fn tell(home: &Path, name: &str, want: Option<&Told>) -> Result<bool, String> {
    let path = super::boxes::notice_in(&super::boxes::of_box(home, name));
    let there = std::fs::read(&path).ok();
    let Some(want) = want else {
        return match there {
            None => Ok(false),
            Some(_) => std::fs::remove_file(&path)
                .map(|()| true)
                .map_err(|e| format!("{}: {e}", path.display())),
        };
    };
    let bytes = serde_json::to_vec_pretty(want).map_err(|e| e.to_string())?;
    if there.as_deref() == Some(bytes.as_slice()) {
        return Ok(false);
    }
    // A box removed meanwhile gets no state directory back.
    if !super::boxes::of_box(home, name).is_dir() {
        return Ok(false);
    }
    let dir = path
        .parent()
        .ok_or_else(|| format!("{} has no directory", path.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    crate::util::write_atomic(&path, dir, &bytes).map(|()| true)
}

/// Whether the box whose state directory is `state` has been given notice of a restart that has
/// not happened yet, so the heavy-work queue starts nothing in it.
pub fn restarting(state: &Path) -> bool {
    std::fs::read(super::boxes::notice_in(state))
        .ok()
        .and_then(|b| serde_json::from_slice::<Told>(&b).ok())
        .is_some_and(|t| t.calls_off.is_none())
}

/// The run as `GET /api/restarts` shows it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Shown {
    pub standing: bool,
    pub cancelled: bool,
    pub boxes: Vec<ShownBox>,
}

/// One box of it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ShownBox {
    pub name: String,
    /// `waiting`, `restarting`, `restarted`, `failed`, `stopped` or `cancelled`.
    pub state: &'static str,
    /// Seconds until it restarts, for a waiting box with work running.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more: Option<More>,
    /// Whether it had work running when it was first looked at.
    pub worked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// The run a page shows now: the standing one, or one that ended within [`SHOWN_AFTER`].
pub fn shown(run: Option<Run>, now: DateTime<Utc>) -> Option<Shown> {
    let run = run?;
    if run.ended.is_some_and(|at| now >= at + SHOWN_AFTER) {
        return None;
    }
    let one = |(name, n): (String, Notice)| ShownBox {
        name,
        state: match (&n.end, n.going) {
            (Some(End::Restarted), _) => "restarted",
            (Some(End::Failed(_)), _) => "failed",
            (Some(End::Stopped), _) => "stopped",
            (Some(End::Cancelled), _) => "cancelled",
            (None, Some(_)) => "restarting",
            (None, None) => "waiting",
        },
        left: n
            .due
            .filter(|_| n.waits())
            .map(|due| (due - now).num_seconds().max(0)),
        worked: n.given.is_some(),
        why: match n.end {
            Some(End::Failed(why)) => Some(why),
            _ => None,
        },
        more: n.more,
    };
    Some(Shown {
        standing: run.ended.is_none(),
        cancelled: run.cancelled.is_some(),
        boxes: run.boxes.into_iter().map(one).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + secs, 0).unwrap()
    }

    fn start(pid: u32) -> Start {
        Start {
            boot: "b".into(),
            pid,
            at: 7,
        }
    }

    fn seen(up: bool, pid: u32, work: bool) -> Seen {
        Seen {
            up: Some(up),
            start: Some(start(pid)),
            work,
        }
    }

    /// **A box with no work goes at once, one with work has its notice and goes when it is idle or
    /// due, and one on another start is never restarted.**
    ///
    /// What would make it fail: giving an idle box a wait; restarting a working one before it is
    /// due or never once it is; reading "cannot tell" as stopped; restarting a box the person
    /// restarted or stopped meanwhile; and, after a server restart, taking a box stopped by its own
    /// restart as one the person stopped, or restarting one that came back.
    #[test]
    fn a_box_is_restarted_once_when_it_is_idle_or_due() {
        let fresh = Notice {
            start: start(1),
            ..Notice::default()
        };
        let given = Notice {
            given: Some(at(0)),
            due: Some(at(120)),
            ..fresh.clone()
        };
        let going = Notice {
            going: Some(at(120)),
            ..given.clone()
        };
        let cases = [
            ("idle, no notice", &fresh, seen(true, 1, false), 0, Step::Go),
            (
                "work, no notice",
                &fresh,
                seen(true, 1, true),
                0,
                Step::Give,
            ),
            (
                "work, not due",
                &given,
                seen(true, 1, true),
                119,
                Step::Wait,
            ),
            ("work, due", &given, seen(true, 1, true), 120, Step::Go),
            ("idle before due", &given, seen(true, 1, false), 5, Step::Go),
            (
                "restarted by the person",
                &given,
                seen(true, 2, true),
                120,
                Step::End(End::Restarted),
            ),
            (
                "stopped by the person",
                &given,
                seen(false, 1, false),
                5,
                Step::End(End::Stopped),
            ),
            (
                "the server stopped before the box did",
                &going,
                seen(true, 1, true),
                130,
                Step::Go,
            ),
            (
                "the server stopped between stop and start",
                &going,
                seen(false, 1, false),
                130,
                Step::Go,
            ),
            (
                "the server stopped after the start",
                &going,
                seen(true, 2, false),
                130,
                Step::End(End::Restarted),
            ),
        ];
        for (what, n, seen, now, want) in cases {
            assert_eq!(step(n, &seen, at(now)), want, "{what}");
        }
        let unknown = Seen {
            up: None,
            start: None,
            work: true,
        };
        assert_eq!(step(&given, &unknown, at(500)), Step::Wait);
    }

    fn home_with_a_run() -> crate::testutil::TempDir {
        let home = crate::testutil::tempdir();
        let boxes = [("api", 1), ("web", 2)]
            .map(|(n, p)| (n.to_string(), start(p)))
            .into();
        begin(&home, "r1", boxes, at(0)).unwrap();
        change_box(&home, "web", at(0), |n| {
            n.given = Some(at(0));
            n.due = Some(at(0) + NOTICE);
        })
        .unwrap();
        home
    }

    fn more(id: &str, minutes: u32) -> More {
        More {
            id: id.into(),
            minutes,
            why: "tests".into(),
        }
    }

    /// **One ask for more time is given once, and moves when the box is due by the minutes asked.**
    ///
    /// What would make it fail: a second ask given; the same request, taken up again after a server
    /// stopped between the grant and its record, moving the time twice; time given to a box whose
    /// restart began; and an ask outside one to ten minutes, with no reason, or from a box in no
    /// run let through.
    #[test]
    fn more_time_is_given_once() {
        let home = home_with_a_run();
        let run = || read(&home).unwrap();
        let problem = |name, minutes, why| more_problem(run().as_ref(), name, minutes, why);
        assert_eq!(problem("web", 7, "tests"), None);
        for (name, minutes, why) in [
            ("web", 0, "tests"),
            ("web", 11, "tests"),
            ("web", 7, " "),
            ("other", 7, "tests"),
        ] {
            assert!(problem(name, minutes, why).is_some(), "{name} {minutes}");
        }
        for _ in 0..2 {
            assert!(give_more(&home, "web", more("t-1", 7), at(10)).unwrap());
            assert_eq!(run().unwrap().boxes["web"].due, Some(at(120 + 7 * 60)));
        }
        assert!(!give_more(&home, "web", more("t-2", 7), at(11)).unwrap());
        assert!(problem("web", 1, "again").unwrap().contains("once"));
        change_box(&home, "api", at(12), |n| n.going = Some(at(12))).unwrap();
        assert!(!give_more(&home, "api", more("t-3", 7), at(13)).unwrap());
        assert!(problem("api", 7, "tests").unwrap().contains("begun"));
    }

    /// **Cancel leaves every box that has not begun as it is, tells only the one that had notice,
    /// and a second run starts only once the first is over.**
    ///
    /// What would make it fail: Cancel ending a box whose restart began (it would never be brought
    /// back up after a server restart), a box still told it will restart, one that was told nothing
    /// told it was called off, or a second press taken while the first run stands.
    #[test]
    fn cancel_leaves_what_has_not_begun() {
        let home = home_with_a_run();
        change_box(&home, "api", at(1), |n| n.going = Some(at(1))).unwrap();
        let again = || begin(&home, "r2", [("api".into(), start(3))].into(), at(5));
        assert!(again().is_err());
        assert!(cancel(&home, at(2)).unwrap());
        let run = read(&home).unwrap().unwrap();
        assert!(run.standing(), "api is still being restarted");
        assert_eq!(run.boxes["api"].end, None);
        assert_eq!(run.boxes["web"].end, Some(End::Cancelled));
        assert_eq!(told(Some(&run), "api", at(3)), None);
        let off = told(Some(&run), "web", at(3)).unwrap();
        assert_eq!(off.calls_off.as_deref(), Some("restart-r1"));
        assert_eq!(told(Some(&run), "web", at(3) + OFF_TOLD_FOR), None);
        change_box(&home, "api", at(4), |n| n.end = Some(End::Restarted)).unwrap();
        let run = read(&home).unwrap();
        assert!(shown(run.clone(), at(5)).is_some_and(|s| !s.standing && s.cancelled));
        assert_eq!(shown(run, at(4) + SHOWN_AFTER), None);
        again().unwrap();
    }

    /// **"Restart now" makes every waiting box due, and the box's file follows its record, so no
    /// heavy job starts in it until it is restarted or left alone.**
    ///
    /// What would make it fail: a box waiting past now left waiting; the file not written, or kept
    /// once the run is over; or the queue reading a called-off notice as a restart to come.
    #[test]
    fn restart_now_is_due_at_once_and_the_boxs_file_follows() {
        let home = home_with_a_run();
        let state = crate::state::boxes::of_box(&home, "web");
        std::fs::create_dir_all(&state).unwrap();
        let follow = |now| {
            let run = read(&home).unwrap();
            tell(&home, "web", told(run.as_ref(), "web", now).as_ref()).unwrap()
        };
        assert!(!restarting(&state));
        assert!(follow(at(1)));
        assert!(!follow(at(2)), "written again with nothing changed");
        assert!(restarting(&state));
        assert!(hurry(&home, at(3)).unwrap());
        for n in read(&home).unwrap().unwrap().boxes.values() {
            assert_eq!(step(n, &seen(true, n.start.pid, true), at(3)), Step::Go);
        }
        cancel(&home, at(4)).unwrap();
        assert!(follow(at(4)));
        assert!(!restarting(&state));
        assert!(follow(at(4) + OFF_TOLD_FOR));
        assert!(!crate::state::boxes::notice_in(&state).exists());
    }
}

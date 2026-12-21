//! The Claude 5-hour and weekly limits, for the rail's last two gauges (SKEIN-1631). Read here,
//! in the library, because the event stream carries them beside the machine's figures
//! (`crate::stream::Gauges`, SKEIN-1523); `/api/fleet/claude-limits` answers the same reading.
//!
//! **Where the figures come from.** Claude Code hands them to a status line on stdin
//! (`rate_limits.five_hour` and `rate_limits.seven_day`, each a `used_percentage` and a
//! `resets_at` in epoch seconds) and writes them nowhere else. skein's status line
//! (`src/store/statusline-command.sh`) keeps the last ones it was given in the box's own
//! `~/.claude/rate-limits.json`, which from here is `<fleet root>/<box>/home/.claude/`. The limits
//! are the account's, not the box's, so every box's file is a reading of the same two counters.
//!
//! **Which reading is the account's (SKEIN-1984).** Not the newest file: the status line stamps
//! `written_at` on every redraw, and Claude Code hands an idle session the last figures it had, so
//! an idle box writes a fresh time beside a stale figure. On the live fleet on 2026-12-20 every box
//! had the same weekly reset with 60, 59, 47 and 17 percent, and the newest file was whichever box
//! redrew last. What does hold is that usage only rises within a window and a new window resets
//! later than the one before. So each window is chosen on its own: of the readings whose reset is
//! still ahead, those with the latest reset, and of those the highest percentage. Last window's
//! figures drop out by themselves, and the two windows can come from different boxes, so each
//! carries the box and time it was read from. A window with no reading still ahead is `None`; a
//! file with neither figure (an API key rather than a subscription) says nothing.
//!
//! **Every one of these files is the box's to write.** So each step of the path is opened as a
//! [`crate::boxfile::Dir`] (`O_NOFOLLOW`) and the file through it with a small cap, as
//! `boxfile` says why. A reading dated in the future is refused, and so is a reset further ahead
//! than its window is long: either would let a box pin its figure as the account's for as long as
//! it liked. What a box can still do is lie about the percentage in its own file, and the page says
//! which box a reading came from.

use super::*;
use crate::boxfile;

/// The file is one line of six numbers. 4 KiB is room for any real one.
const CAP: u64 = 4 << 10;

/// How far ahead of this clock a reading may be dated and still be believed: a box's clock is this
/// machine's, so anything past a few minutes is a file somebody wrote by hand.
const SKEW_SECS: i64 = 300;

/// How long each window is: no real reset is further ahead than this.
const FIVE_HOUR_SECS: i64 = 5 * 3600;
const SEVEN_DAY_SECS: i64 = 7 * 86400;

/// One window as Claude Code reports it, in its own field names, with the box whose status line
/// it came from and when that status line wrote it (epoch seconds).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct LimitWindow {
    pub used_percentage: f64,
    pub resets_at: i64,
    pub from_box: String,
    pub read_at: i64,
}

/// The fleet's reading of both limits, each window chosen on its own.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ClaudeLimits {
    pub five_hour: Option<LimitWindow>,
    pub seven_day: Option<LimitWindow>,
}

/// The 5-hour and weekly figures for the windows now running, or `None` when no box has one.
pub fn claude_limits() -> Option<ClaudeLimits> {
    current(
        std::path::Path::new(&fleet_root()),
        chrono::Utc::now().timestamp(),
    )
}

/// One window out of the status line's file: both numbers there, or none of it.
fn window(
    v: &serde_json::Value,
    pct: &str,
    reset: &str,
    from_box: &str,
    read_at: i64,
) -> Option<LimitWindow> {
    let used = v
        .get(pct)?
        .as_f64()
        .filter(|p| p.is_finite() && *p >= 0.0)?;
    let resets_at = v.get(reset)?.as_f64().filter(|r| r.is_finite())? as i64;
    Some(LimitWindow {
        used_percentage: used,
        resets_at,
        from_box: from_box.to_string(),
        read_at,
    })
}

/// A box's `rate-limits.json` as its two windows, either `None` when the file does not carry it.
fn parse(text: &str, from_box: &str, now: i64) -> Option<ClaudeLimits> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let read_at = v.get("written_at")?.as_i64()?;
    if read_at > now + SKEW_SECS {
        return None;
    }
    Some(ClaudeLimits {
        five_hour: window(&v, "five_pct", "five_reset", from_box, read_at),
        seven_day: window(&v, "week_pct", "week_reset", from_box, read_at),
    })
}

/// Keep whichever of `best` and `seen` is the account's figure for a window `span` seconds long:
/// only a reset still ahead and no further than the window is long; then the later reset; then the
/// higher percentage; then the later reading, so a tie names the box that saw it last.
fn keep(best: &mut Option<LimitWindow>, seen: Option<LimitWindow>, now: i64, span: i64) {
    let Some(seen) = seen.filter(|w| w.resets_at > now && w.resets_at <= now + span + SKEW_SECS)
    else {
        return;
    };
    let wins = best.as_ref().is_none_or(|b| {
        (seen.resets_at, seen.used_percentage, seen.read_at)
            .partial_cmp(&(b.resets_at, b.used_percentage, b.read_at))
            .is_some_and(|o| o.is_gt())
    });
    if wins {
        *best = Some(seen);
    }
}

/// One box's file, reached one held directory at a time so that no step can be a link.
fn read_box(fleet: &boxfile::Dir, name: &str) -> Option<String> {
    let at = boxfile::Dir::open(&fleet.path(name)).ok()?;
    let home = boxfile::Dir::open(&at.path("home")).ok()?;
    let claude = boxfile::Dir::open(&home.path(".claude")).ok()?;
    boxfile::read_text(&claude.path("rate-limits.json"), CAP).ok()
}

/// Each window's figure for the window now running, across every box under `root`.
fn current(root: &std::path::Path, now: i64) -> Option<ClaudeLimits> {
    let fleet = boxfile::Dir::open(root).ok()?;
    let mut five_hour = None;
    let mut seven_day = None;
    for entry in std::fs::read_dir(fleet.path("")).ok()?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !crate::util::valid_name(&name) {
            continue;
        }
        let Some(reading) = read_box(&fleet, &name).and_then(|t| parse(&t, &name, now)) else {
            continue;
        };
        keep(&mut five_hour, reading.five_hour, now, FIVE_HOUR_SECS);
        keep(&mut seven_day, reading.seven_day, now, SEVEN_DAY_SECS);
    }
    (five_hour.is_some() || seven_day.is_some()).then_some(ClaudeLimits {
        five_hour,
        seven_day,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const NOW: i64 = 1_796_888_000;
    /// The resets of the windows running at `NOW`.
    const FIVE_RESET: i64 = NOW + 3600;
    const WEEK_RESET: i64 = NOW + 86400;

    fn plant(root: &Path, name: &str, body: &str) {
        let dir = root.join(name).join("home/.claude");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("rate-limits.json"), body).unwrap();
    }

    /// The status line's file: written at `at`, each window a percentage and its reset or neither.
    fn file(at: i64, five: Option<(f64, i64)>, week: Option<(f64, i64)>) -> String {
        let num = |w: Option<(f64, i64)>, i: usize| {
            w.map_or("null".to_string(), |w| {
                if i == 0 {
                    w.0.to_string()
                } else {
                    w.1.to_string()
                }
            })
        };
        format!(
            "{{\"written_at\":{at},\"five_pct\":{},\"five_reset\":{},\"week_pct\":{},\"week_reset\":{},\"ctx_pct\":30}}\n",
            num(five, 0),
            num(five, 1),
            num(week, 0),
            num(week, 1),
        )
    }

    /// Both windows of the running ones at these percentages.
    fn line(at: i64, five: f64, week: f64) -> String {
        file(at, Some((five, FIVE_RESET)), Some((week, WEEK_RESET)))
    }

    fn pct(w: &Option<LimitWindow>) -> Option<f64> {
        w.as_ref().map(|w| w.used_percentage)
    }

    /// **Several boxes, one window: the account's figure is the highest, not the newest file's**
    /// (SKEIN-1984). Usage only rises within a window, and an idle box's status line re-stamps
    /// `written_at` beside the last figure Claude Code gave it, so the newest file is the lowest
    /// here, as it was on the live fleet on 2026-12-20 (60, 59, 47 and 17 percent, one reset).
    /// Fails if the newest `written_at` wins (17 and 9 come back), if the windows are read from
    /// each other's fields, if a file with both figures null hides one with figures, or if the
    /// route's fields are renamed. The status line's side of the file is `tests/server/limits.rs`,
    /// which runs it.
    #[test]
    fn the_highest_figure_of_the_running_window_is_the_reading_whatever_wrote_last() {
        let root = crate::testutil::tempdir();
        plant(&root, "alpha", &line(NOW - 600, 30.0, 60.0));
        plant(&root, "beta", &line(NOW - 300, 42.5, 59.0));
        plant(&root, "gamma", &line(NOW - 120, 20.0, 47.0));
        plant(&root, "idle", &line(NOW - 5, 9.0, 17.0));
        plant(&root, "apikey", &file(NOW, None, None));
        let got = current(&root, NOW).expect("a reading");
        assert_eq!(
            got.five_hour,
            Some(LimitWindow {
                used_percentage: 42.5,
                resets_at: FIVE_RESET,
                from_box: "beta".into(),
                read_at: NOW - 300,
            })
        );
        assert_eq!(
            got.seven_day,
            Some(LimitWindow {
                used_percentage: 60.0,
                resets_at: WEEK_RESET,
                from_box: "alpha".into(),
                read_at: NOW - 600,
            })
        );
        let wire = serde_json::to_value(&got).unwrap();
        for key in ["used_percentage", "resets_at", "from_box", "read_at"] {
            assert!(
                wire["seven_day"].get(key).is_some(),
                "the route no longer sends `seven_day.{key}`"
            );
        }
        assert_eq!(wire["five_hour"]["used_percentage"], 42.5);

        // Equal figures name the box that saw it last.
        plant(&root, "late", &line(NOW - 1, 42.5, 1.0));
        let tie = current(&root, NOW).unwrap().five_hour.unwrap();
        assert_eq!((tie.from_box.as_str(), tie.read_at), ("late", NOW - 1));

        // One window missing is that window missing, not the reading.
        let only_week = parse(&file(NOW, None, Some((55.0, WEEK_RESET))), "delta", NOW).unwrap();
        assert_eq!(only_week.five_hour, None);
        assert!(only_week.seven_day.is_some());
        assert_eq!(current(&crate::testutil::tempdir(), NOW), None);
    }

    /// **A box last shown an earlier window never wins, however high its figure**, and a window
    /// that has reset is not shown at all (SKEIN-1984). Fails if the higher percentage is compared
    /// before the reset (last week's 95 comes back over this week's 12), or if a reset already past
    /// is still drawn (the 5-hour 80 that reset ten minutes ago).
    #[test]
    fn an_earlier_window_never_wins_and_one_that_has_reset_is_not_shown() {
        let root = crate::testutil::tempdir();
        plant(
            &root,
            "lastweek",
            &file(
                NOW - 3600,
                Some((80.0, NOW - 600)),
                Some((95.0, WEEK_RESET - SEVEN_DAY_SECS + 3600)),
            ),
        );
        plant(
            &root,
            "thisweek",
            &file(NOW - 7200, None, Some((12.0, WEEK_RESET))),
        );
        let got = current(&root, NOW).expect("this week's reading");
        assert_eq!(pct(&got.seven_day), Some(12.0));
        assert_eq!(got.seven_day.unwrap().from_box, "thisweek");
        assert_eq!(
            got.five_hour, None,
            "a 5-hour window that has reset is drawn"
        );

        // Nothing still running is nothing to show.
        let gone = crate::testutil::tempdir();
        plant(
            &gone,
            "stale",
            &file(NOW - 9000, Some((70.0, NOW - 1)), Some((70.0, NOW))),
        );
        assert_eq!(current(&gone, NOW), None);
    }

    /// A box cannot choose what is read or pin itself as the reading. Fails if a link is followed at
    /// the file or at `.claude` (the decoy's 99% comes back), if a FIFO parks the read, if a
    /// reading dated far ahead is believed, or if a reset further ahead than its window is long is
    /// believed (either would win over the real one indefinitely).
    #[test]
    fn a_box_cannot_point_the_reading_elsewhere_or_date_it_ahead() {
        let root = crate::testutil::tempdir();
        let decoy = root.join("decoy");
        std::fs::create_dir_all(&decoy).unwrap();
        std::fs::write(decoy.join("rate-limits.json"), line(NOW - 1, 99.0, 99.0)).unwrap();
        plant(&root, "honest", &line(NOW - 100, 30.0, 40.0));
        // A link at the file.
        let linked = root.join("linked/home/.claude");
        std::fs::create_dir_all(&linked).unwrap();
        std::os::unix::fs::symlink(
            decoy.join("rate-limits.json"),
            linked.join("rate-limits.json"),
        )
        .unwrap();
        // A link at `.claude`.
        std::fs::create_dir_all(root.join("dirlink/home")).unwrap();
        std::os::unix::fs::symlink(&decoy, root.join("dirlink/home/.claude")).unwrap();
        // A FIFO.
        let fifo_dir = root.join("fifo/home/.claude");
        std::fs::create_dir_all(&fifo_dir).unwrap();
        let fifo = fifo_dir.join("rate-limits.json");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        // Dated a day ahead.
        plant(&root, "ahead", &line(NOW + 86400, 98.0, 98.0));
        // Resets further ahead than the window is long: a later reset would otherwise always win.
        plant(
            &root,
            "farreset",
            &file(
                NOW - 1,
                Some((97.0, NOW + FIVE_HOUR_SECS + 3600)),
                Some((97.0, NOW + SEVEN_DAY_SECS + 3600)),
            ),
        );

        let (tx, rx) = std::sync::mpsc::channel();
        let at = root.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(current(&at, NOW));
        });
        let got = match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(got) => got,
            Err(_) => {
                let _ = std::fs::OpenOptions::new().write(true).open(&fifo);
                panic!("the read waited on a FIFO a box planted");
            }
        };
        let got = got.expect("the honest box's reading");
        let five = got.five_hour.unwrap();
        assert_eq!(
            (five.from_box.as_str(), five.used_percentage),
            ("honest", 30.0)
        );
        assert_eq!(pct(&got.seven_day), Some(40.0));
    }
}

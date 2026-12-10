//! The Claude 5-hour and weekly limits, for the rail's last two gauges (SKEIN-1631).
//!
//! **Where the figures come from.** Claude Code hands them to a status line on stdin
//! (`rate_limits.five_hour` and `rate_limits.seven_day`, each a `used_percentage` and a
//! `resets_at` in epoch seconds) and writes them nowhere else. skein's status line
//! (`src/store/statusline-command.sh`) keeps the last ones it was given in the box's own
//! `~/.claude/rate-limits.json`, which from here is `<fleet root>/<box>/home/.claude/`. So the
//! fleet's reading is the newest of those files: the limits are the account's, not the box's, and
//! the box whose status line ran last has the freshest answer. A file with neither figure (an API
//! key rather than a subscription, or a status line that has not been given them) says nothing about
//! the limits and is passed over rather than allowed to hide an older reading that does.
//!
//! **Every one of these files is the box's to write.** So each step of the path is opened as a
//! [`skein::boxfile::Dir`] (`O_NOFOLLOW`) and the file through it with a small cap, as
//! `boxfile` says why; a reading dated in the future is refused, because a box that wrote one
//! would otherwise be the newest reading for as long as it liked. What a box can still do is lie
//! about the figures in its own file, and the page says which box a reading came from.

use super::*;
use skein::boxfile;

/// The file is one line of six numbers. 4 KiB is room for any real one.
const CAP: u64 = 4 << 10;

/// How far ahead of this clock a reading may be dated and still be believed: a box's clock is this
/// machine's, so anything past a few minutes is a file somebody wrote by hand.
const SKEW_SECS: i64 = 300;

/// One window as Claude Code reports it, in its own field names.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub(super) struct Window {
    pub used_percentage: f64,
    pub resets_at: i64,
}

/// The fleet's newest reading of both limits.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub(super) struct ClaudeLimits {
    /// When the status line wrote it, in epoch seconds.
    pub read_at: i64,
    /// The box whose status line it was.
    pub from_box: String,
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
}

/// The latest 5-hour and weekly figures any box has seen, or 204 when none has.
pub(super) async fn api_claude_limits() -> Response {
    let now = chrono::Utc::now().timestamp();
    let root = skein::fleet::fleet_root();
    match tokio::task::spawn_blocking(move || newest(std::path::Path::new(&root), now)).await {
        Ok(Some(limits)) => Json(limits).into_response(),
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

/// One window out of the status line's file: both numbers there, or none of it.
fn window(v: &serde_json::Value, pct: &str, reset: &str) -> Option<Window> {
    let used = v
        .get(pct)?
        .as_f64()
        .filter(|p| p.is_finite() && *p >= 0.0)?;
    let resets_at = v.get(reset)?.as_f64().filter(|r| r.is_finite())? as i64;
    Some(Window {
        used_percentage: used,
        resets_at,
    })
}

/// A box's `rate-limits.json`, or `None` when it carries no limit or is not one.
fn parse(text: &str, from_box: &str, now: i64) -> Option<ClaudeLimits> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let read_at = v.get("written_at")?.as_i64()?;
    if read_at > now + SKEW_SECS {
        return None;
    }
    let five_hour = window(&v, "five_pct", "five_reset");
    let seven_day = window(&v, "week_pct", "week_reset");
    (five_hour.is_some() || seven_day.is_some()).then(|| ClaudeLimits {
        read_at,
        from_box: from_box.to_string(),
        five_hour,
        seven_day,
    })
}

/// One box's file, reached one held directory at a time so that no step can be a link.
fn read_box(fleet: &boxfile::Dir, name: &str) -> Option<String> {
    let at = boxfile::Dir::open(&fleet.path(name)).ok()?;
    let home = boxfile::Dir::open(&at.path("home")).ok()?;
    let claude = boxfile::Dir::open(&home.path(".claude")).ok()?;
    boxfile::read_text(&claude.path("rate-limits.json"), CAP).ok()
}

/// The newest reading across every box under `root`.
fn newest(root: &std::path::Path, now: i64) -> Option<ClaudeLimits> {
    let fleet = boxfile::Dir::open(root).ok()?;
    let mut best: Option<ClaudeLimits> = None;
    for entry in std::fs::read_dir(fleet.path("")).ok()?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !skein::util::valid_name(&name) {
            continue;
        }
        let Some(reading) = read_box(&fleet, &name).and_then(|t| parse(&t, &name, now)) else {
            continue;
        };
        if best.as_ref().is_none_or(|b| reading.read_at > b.read_at) {
            best = Some(reading);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const NOW: i64 = 1_796_888_000;

    fn plant(root: &Path, name: &str, body: &str) {
        let dir = root.join(name).join("home/.claude");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("rate-limits.json"), body).unwrap();
    }

    fn line(at: i64, five: &str, week: &str) -> String {
        format!(
            "{{\"written_at\":{at},\"five_pct\":{five},\"five_reset\":{},\"week_pct\":{week},\"week_reset\":{},\"ctx_pct\":30}}\n",
            if five == "null" { "null".to_string() } else { (NOW + 3600).to_string() },
            if week == "null" { "null".to_string() } else { (NOW + 86400).to_string() },
        )
    }

    /// The rail reads the newest box's file, in the status line's own spelling, and passes over
    /// one that carries no limit. Fails if the oldest or first-listed file wins, if a file with
    /// both figures null hides an older one with figures, or if the fields are renamed on either
    /// side (the status line's `five_pct`/`week_reset`, or the route's `used_percentage`).
    #[test]
    fn the_newest_box_that_saw_the_limits_is_the_fleets_reading() {
        let root = scratch_dir("claude-limits-newest");
        plant(&root, "alpha", &line(NOW - 600, "10", "20"));
        plant(&root, "beta", &line(NOW - 60, "42.5", "61"));
        plant(&root, "gamma", &line(NOW - 10, "null", "null"));
        plant(&root, "delta", &line(NOW - 300, "null", "55"));
        let got = newest(&root, NOW).expect("a reading");
        assert_eq!(got.from_box, "beta");
        assert_eq!(got.read_at, NOW - 60);
        assert_eq!(
            got.five_hour,
            Some(Window {
                used_percentage: 42.5,
                resets_at: NOW + 3600
            })
        );
        assert_eq!(got.seven_day.as_ref().unwrap().used_percentage, 61.0);
        let wire = serde_json::to_value(&got).unwrap();
        for key in ["read_at", "from_box", "five_hour", "seven_day"] {
            assert!(wire.get(key).is_some(), "the route no longer sends `{key}`");
        }
        assert_eq!(wire["five_hour"]["used_percentage"], 42.5);
        assert_eq!(wire["seven_day"]["resets_at"], NOW + 86400);

        // The writer's side of the join: the status line spells the file with these keys.
        let writer = include_str!("../../store/statusline-command.sh");
        for key in [
            "written_at",
            "five_pct",
            "five_reset",
            "week_pct",
            "week_reset",
        ] {
            assert!(
                writer.contains(&format!("\"{key}\":")),
                "the status line no longer writes `{key}`, so this reads nothing"
            );
        }
        assert!(writer.contains("/.claude/rate-limits.json"));

        // One window missing is that window missing, not the reading.
        let only_week = parse(&line(NOW, "null", "55"), "delta", NOW).unwrap();
        assert_eq!(only_week.five_hour, None);
        assert!(only_week.seven_day.is_some());
        assert_eq!(newest(&scratch_dir("claude-limits-empty"), NOW), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A box cannot choose what is read or pin itself as the newest. Fails if a link is followed at
    /// the file or at `.claude` (the decoy's 99% comes back), if a FIFO parks the read, or if a
    /// reading dated far ahead is believed (it would win over the real one indefinitely).
    #[test]
    fn a_box_cannot_point_the_reading_elsewhere_or_date_it_ahead() {
        let root = scratch_dir("claude-limits-hostile");
        let decoy = root.join("decoy");
        std::fs::create_dir_all(&decoy).unwrap();
        std::fs::write(decoy.join("rate-limits.json"), line(NOW - 1, "99", "99")).unwrap();
        plant(&root, "honest", &line(NOW - 100, "30", "40"));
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
        plant(&root, "ahead", &line(NOW + 86400, "1", "1"));

        let (tx, rx) = std::sync::mpsc::channel();
        let at = root.clone();
        std::thread::spawn(move || {
            let _ = tx.send(newest(&at, NOW));
        });
        let got = match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(got) => got,
            Err(_) => {
                let _ = std::fs::OpenOptions::new().write(true).open(&fifo);
                panic!("the read waited on a FIFO a box planted");
            }
        };
        let got = got.expect("the honest box's reading");
        assert_eq!(got.from_box, "honest");
        assert_eq!(got.five_hour.unwrap().used_percentage, 30.0);
        let _ = std::fs::remove_dir_all(&root);
    }
}

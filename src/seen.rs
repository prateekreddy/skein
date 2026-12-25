//! **What the owner has already seen of the Inbox** (SKEIN-2085): when the last visit to it ended,
//! and the finished boxes put aside. One file on the server's disk, `inbox-seen.json`, so a reload,
//! a second tab and another device all read the same.
//!
//! # The visit
//!
//! A visit lasts while the Inbox is on screen, and goes on over a short absence: only one of
//! [`AWAY_SECS`] or more ends it. What came after the last visit ended is new. The server stamps
//! both times and answers in seconds since, so a page's clock decides nothing
//! (docs/decisions/surfaces-are-designed-from-five-jobs.md §11.3). The first visit there ever is
//! marks nothing new; a file that cannot be read marks everything new, since a mark that hides is
//! worse than one that shows too much.
//!
//! # The finished boxes put aside
//!
//! A box whose turn is over waits in the Inbox until its owner answers it, or dismisses it. Either
//! is kept here **for the finish it was about**, named by the time the box's own last message was
//! written: its next finish is another one and is listed. A box skein restarts while it is idle
//! says nothing new, so it stays aside. What is kept of a box also goes as soon as it is seen
//! working, for a turn that ends without a message, and with the box ([`forget`]).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// How long the Inbox is off every screen before the next look at it is a new visit.
pub const AWAY_SECS: i64 = 5 * 60;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Seen {
    /// When the Inbox was last on screen, in epoch seconds.
    #[serde(default)]
    last: Option<i64>,
    /// When the visit before this one ended. `None` in the first there ever was.
    #[serde(default)]
    before: Option<i64>,
    /// Box name to the finish put aside ([`crate::board::BoxView::finish`]), empty for a box that
    /// finished without a message.
    #[serde(default)]
    aside: BTreeMap<String, String>,
}

fn path() -> std::path::PathBuf {
    crate::state::home::inbox_seen(&crate::config::skein_home())
}

/// The Inbox came on screen, or left it. Answers how many seconds ago the last visit ended, or
/// `None` in the first there ever was.
pub fn visited() -> Result<Option<i64>, String> {
    visited_at(chrono::Utc::now().timestamp())
}

fn visited_at(now: i64) -> Result<Option<i64>, String> {
    // An unreadable file is replaced, by one that calls everything new.
    let unread = crate::util::read_json_or_why::<Seen>(&path()).is_err();
    crate::state::locks::update_json_lossy(&path(), |seen: &mut Seen| {
        if unread {
            seen.before = Some(0);
        } else if seen.last.is_some_and(|last| now - last >= AWAY_SECS) {
            seen.before = seen.last;
        }
        seen.last = Some(now);
        Ok(seen.before.map(|t| (now - t).max(0)))
    })
}

/// Box `name` is no longer waiting for its owner on the finish `finish`: it was answered, or
/// dismissed.
pub fn put_aside(name: &str, finish: &str) -> Result<(), String> {
    crate::state::locks::update_json(&path(), |seen: &mut Seen| {
        seen.aside.insert(name.to_string(), finish.to_string());
        Ok(())
    })
}

/// Box `name` is gone, or is being made anew: what was put aside of an earlier one says nothing of a
/// later one of its name. Answers whether anything was. A file that cannot be read puts no box aside
/// ([`aside`]) and is replaced at the next visit, so it is left.
pub fn forget(name: &str) -> Result<bool, String> {
    let kept = crate::util::read_json_or_why::<Seen>(&path());
    if !matches!(kept, Ok(Some(seen)) if seen.aside.contains_key(name)) {
        return Ok(false);
    }
    crate::state::locks::update_json(&path(), |seen: &mut Seen| {
        Ok(seen.aside.remove(name).is_some())
    })
}

/// One box as [`aside`] reads it.
pub struct Finish<'a> {
    pub name: &'a str,
    pub finish: &'a str,
    pub working: bool,
}

/// Which of `boxes` are put aside at the finish they are at now. One seen working has its record
/// dropped. A file that cannot be read puts none aside.
pub fn aside(boxes: &[Finish]) -> HashSet<String> {
    let kept = crate::util::read_json_or_why::<Seen>(&path())
        .ok()
        .flatten()
        .unwrap_or_default()
        .aside;
    if boxes.iter().any(|b| b.working && kept.contains_key(b.name)) {
        // Left as it was when this fails, and tried again at the next look.
        let _ = crate::state::locks::update_json(&path(), |seen: &mut Seen| {
            for b in boxes.iter().filter(|b| b.working) {
                seen.aside.remove(b.name);
            }
            Ok(())
        });
    }
    boxes
        .iter()
        .filter(|b| !b.working && kept.get(b.name).is_some_and(|f| f == b.finish))
        .map(|b| b.name.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// **A visit goes on over a short absence, and what came since the last one ended is new.**
    ///
    /// What would make it fail: a reload counted as a new visit, the end of a visit taken from its
    /// start, the first visit calling everything new, or an unreadable file calling nothing new.
    #[test]
    fn a_visit_ends_only_after_a_real_absence() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let t = 1_000_000;
        assert_eq!(visited_at(t), Ok(None), "the first visit");
        assert_eq!(visited_at(t + 60), Ok(None), "a reload in it");
        assert_eq!(visited_at(t + 3600), Ok(Some(3540)), "back after an hour");
        assert_eq!(visited_at(t + 3700), Ok(Some(3640)), "the same visit");
        std::fs::write(path(), "{not json").unwrap();
        assert_eq!(visited_at(t + 3800), Ok(Some(t + 3800)), "an unread file");
    }

    /// **A finished box put aside stays aside at that finish, and comes back at its next.**
    ///
    /// What would make it fail: the finish not compared (the second finish hidden), a box that has
    /// worked since still aside, or nothing kept.
    #[test]
    fn a_box_put_aside_comes_back_at_its_next_finish() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let look = |finish: &str, working: bool| {
            aside(&[Finish {
                name: "web-one",
                finish,
                working,
            }])
            .contains("web-one")
        };
        assert!(!look("t1", false));
        put_aside("web-one", "t1").unwrap();
        assert!(look("t1", false), "it was put aside");
        assert!(!look("t2", false), "its next finish");
        assert!(look("t1", false), "a look changed what is kept");
        assert!(!look("t1", true), "a working box waits for nobody");
        assert!(!look("t1", false), "it has worked since");
    }
}

//! A box's start records, under `starts/` in the skein home: the record of a start under way, the
//! step a failed start stopped at, and why it failed. The paths and the formats are here;
//! `fleet::start` writes, reads and sweeps them.
//!
//! - `<box>.starting`: a start under way, JSON ([`Starting`]).
//! - `<box>.step`: the step a failed start stopped at, the step's word alone.
//! - `<box>.err`: why the last start failed, as text a person reads.
//! - `<box>.stopped`: the first start of a box was stopped by the person, so there is a box that was
//!   asked for and never made. Empty.
//! - `<box>.stop-asked`: a stop of the box was asked for. What it holds is another word each time,
//!   and a start that finds it changed since it was asked for ends.
//!
//! Under the skein home rather than in the fleet, because a start that failed may never have
//! reached the sandbox.

use std::path::{Path, PathBuf};

/// The directory of every start record: `starts/`.
pub fn dir(home: &Path) -> PathBuf {
    home.join("starts")
}

/// Box `name`'s record of a start under way: `starts/<name>.starting`. The caller has checked the
/// name.
pub fn starting(home: &Path, name: &str) -> PathBuf {
    dir(home).join(format!("{name}.starting"))
}

/// The step box `name`'s failed start stopped at: `starts/<name>.step`.
pub fn step(home: &Path, name: &str) -> PathBuf {
    dir(home).join(format!("{name}.step"))
}

/// Why box `name`'s last start failed: `starts/<name>.err`.
pub fn failure(home: &Path, name: &str) -> PathBuf {
    dir(home).join(format!("{name}.err"))
}

/// That box `name`'s first start was stopped before it made the box: `starts/<name>.stopped`.
pub fn stopped(home: &Path, name: &str) -> PathBuf {
    dir(home).join(format!("{name}.stopped"))
}

/// The last stop asked of box `name`: `starts/<name>.stop-asked`.
pub fn stop_asked(home: &Path, name: &str) -> PathBuf {
    dir(home).join(format!("{name}.stop-asked"))
}

/// Which of the records a file in [`dir`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Starting,
    Step,
    Failure,
    Stopped,
    StopAsked,
}

/// The box a file in [`dir`] belongs to and which record it is, from its file name; `None` for any
/// other file. The caller still checks the box name.
pub fn of_file(file: &str) -> Option<(&str, Kind)> {
    [
        (".err", Kind::Failure),
        (".step", Kind::Step),
        (".starting", Kind::Starting),
        (".stopped", Kind::Stopped),
        (".stop-asked", Kind::StopAsked),
    ]
    .iter()
    .find_map(|(suffix, kind)| file.strip_suffix(suffix).map(|name| (name, *kind)))
}

/// What a `.starting` record holds. Each field is read on its own, so one that does not read costs
/// only itself: a record whose step is unreadable still says which process holds the start.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Starting {
    /// The process running the start.
    pub pid: Option<u64>,
    /// The boot that process runs in and when in it the process started (`util::process_now`):
    /// which process `pid` named, since a pid is given out again, and soonest after a reboot.
    pub boot: Option<String>,
    pub start: Option<u64>,
    /// The step it is on, by its key.
    pub step: Option<String>,
    /// What that step is doing now, in words.
    pub now: Option<String>,
}

impl Starting {
    /// Read a record's text; `None` when it is not a JSON document at all.
    pub fn parse(text: &str) -> Option<Starting> {
        let v = serde_json::from_str::<serde_json::Value>(text).ok()?;
        let text_of = |key: &str| v.get(key).and_then(|x| x.as_str()).map(str::to_string);
        Some(Starting {
            pid: v.get("pid").and_then(|p| p.as_u64()),
            boot: text_of("boot"),
            start: v.get("start").and_then(|s| s.as_u64()),
            step: text_of("step"),
            now: text_of("now"),
        })
    }

    /// A start this process runs, before its first step.
    pub fn here() -> Starting {
        let pid = u64::from(std::process::id());
        let (boot, start) = crate::util::process_now(pid).unzip();
        Starting {
            pid: Some(pid),
            boot,
            start,
            ..Starting::default()
        }
    }

    /// Whether the process the record names still runs: that process, not another given its pid.
    pub fn runs(&self) -> bool {
        let now = self.pid.and_then(crate::util::process_now);
        now.is_some() && now == self.boot.clone().zip(self.start)
    }

    /// The record's text: `pid`, `boot` and `start`, and `step` and `now` when there are any.
    pub fn render(&self) -> String {
        let mut body =
            serde_json::json!({ "pid": self.pid, "boot": self.boot, "start": self.start });
        if let Some(step) = &self.step {
            body["step"] = step.as_str().into();
        }
        if let Some(now) = &self.now {
            body["now"] = now.as_str().into();
        }
        body.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The three records are told apart by their names, and a start record reads back what was
    /// written, field by field.**
    ///
    /// What would make it fail: a suffix matched to the wrong record, a file of another kind read
    /// as a box's, or a record whose one bad field loses the others.
    #[test]
    fn a_start_record_is_named_and_read_as_written() {
        let home = Path::new("/h");
        assert_eq!(
            starting(home, "web-main"),
            Path::new("/h/starts/web-main.starting")
        );
        assert_eq!(of_file("web-main.err"), Some(("web-main", Kind::Failure)));
        assert_eq!(of_file("web-main.step"), Some(("web-main", Kind::Step)));
        assert_eq!(
            of_file("web-main.starting"),
            Some(("web-main", Kind::Starting))
        );
        assert_eq!(
            of_file("web-main.stopped"),
            Some(("web-main", Kind::Stopped))
        );
        assert_eq!(
            of_file("web-main.stop-asked"),
            Some(("web-main", Kind::StopAsked))
        );
        assert_eq!(of_file("web-main.json"), None);

        let record = Starting {
            pid: Some(42),
            boot: Some("boot-a".into()),
            start: Some(900),
            step: Some("clone".into()),
            now: None,
        };
        assert_eq!(Starting::parse(&record.render()), Some(record));
        let half = Starting::parse(r#"{"pid":"not a number","step":"clone"}"#).unwrap();
        assert_eq!((half.pid, half.step.as_deref()), (None, Some("clone")));
        assert_eq!(Starting::parse("not json"), None);
    }
}

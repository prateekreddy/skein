//! A box's start records, under `starts/` in the skein home: the record of a start under way, the
//! step a failed start stopped at, and why it failed. The paths and the formats are here;
//! `fleet::start` writes, reads and sweeps them.
//!
//! - `<box>.starting`: a start under way, JSON ([`Starting`]).
//! - `<box>.step`: the step a failed start stopped at, the step's word alone.
//! - `<box>.err`: why the last start failed, as text a person reads.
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

/// Which of the three records a file in [`dir`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Starting,
    Step,
    Failure,
}

/// The box a file in [`dir`] belongs to and which record it is, from its file name; `None` for any
/// other file. The caller still checks the box name.
pub fn of_file(file: &str) -> Option<(&str, Kind)> {
    [
        (".err", Kind::Failure),
        (".step", Kind::Step),
        (".starting", Kind::Starting),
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
    /// When it began, RFC 3339.
    pub at: Option<String>,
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
            at: text_of("at"),
            step: text_of("step"),
            now: text_of("now"),
        })
    }

    /// The record's text: `pid` and `at`, and `step` and `now` when there are any.
    pub fn render(&self) -> String {
        let mut body = serde_json::json!({ "pid": self.pid, "at": self.at });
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
        assert_eq!(of_file("web-main.json"), None);

        let record = Starting {
            pid: Some(42),
            at: Some("2026-12-15T10:00:00+00:00".into()),
            step: Some("clone".into()),
            now: None,
        };
        assert_eq!(Starting::parse(&record.render()), Some(record));
        let half = Starting::parse(r#"{"pid":"not a number","step":"clone"}"#).unwrap();
        assert_eq!((half.pid, half.step.as_deref()), (None, Some("clone")));
        assert_eq!(Starting::parse("not json"), None);
    }
}

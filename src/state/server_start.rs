//! The record a server start writes under the home, `server-started.json`: which process, on which
//! address, built from what, and what that start's fleet repair came to. Its type, and the one read
//! and the one write of the file; `health::repair` writes it for each start that ran a repair and
//! reads it back for `skein doctor`, which ran none of its own (SKEIN-1905).

use serde::{Deserialize, Serialize};
use std::path::Path;

/// What one server start recorded. Every field may be missing from a file, so that a reader can
/// say which one is: a record that names no process, or says nothing of the repair, is told apart
/// from one that is not JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartRecord {
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub addr: String,
    #[serde(default)]
    pub build: String,
    #[serde(default)]
    pub fleet_repair: Option<Repair>,
}

/// What the start's fleet repair came to: `ok`, and the server's words when it was not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repair {
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The record and the text it was read from, or why there is none: the read error, untouched, so
/// the caller can tell a file not there from one it could not read; or the text and the parse
/// error for one that is not a record.
pub fn read(home: &Path) -> Result<(StartRecord, String), Unread> {
    let text = std::fs::read_to_string(super::home::start_record(home)).map_err(Unread::Io)?;
    match serde_json::from_str(&text) {
        Ok(record) => Ok((record, text)),
        Err(e) => Err(Unread::NotARecord(text, e.to_string())),
    }
}

/// Why [`read`] has no record.
#[derive(Debug)]
pub enum Unread {
    Io(std::io::Error),
    /// The text, and what the parse said about it.
    NotARecord(String, String),
}

/// Write the record whole and atomically, one line of JSON.
pub fn write(home: &Path, record: &StartRecord) -> Result<(), String> {
    let at = super::home::start_record(home);
    let line = serde_json::to_string(record).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&at, home, format!("{line}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A start record reads back as written, in the shape skein has always written it, and one
    /// that is not a record is said to be not one.** `skein doctor` reads a repair that failed out
    /// of this file, and the server tests read it as plain JSON (`tests/server/fixture.rs`).
    ///
    /// What would make it fail: a field renamed or dropped on the way out or in, an `error` written
    /// for a repair that worked, or a file that is not JSON read as an empty record.
    #[test]
    fn a_start_record_reads_back_as_written() {
        let home = crate::testutil::tempdir();
        let failed = StartRecord {
            pid: Some(812),
            addr: "127.0.0.1:7878".into(),
            build: "abc123".into(),
            fleet_repair: Some(Repair {
                ok: Some(false),
                error: Some("sbx said no".into()),
            }),
        };
        write(&home, &failed).unwrap();
        assert_eq!(read(&home).unwrap().0, failed);
        let raw: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(super::super::home::start_record(&home)).unwrap(),
        )
        .unwrap();
        assert_eq!(raw["pid"], 812);
        assert_eq!(raw["fleet_repair"]["error"], "sbx said no");
        let worked = StartRecord {
            fleet_repair: Some(Repair {
                ok: Some(true),
                error: None,
            }),
            ..failed
        };
        write(&home, &worked).unwrap();
        let text = std::fs::read_to_string(super::super::home::start_record(&home)).unwrap();
        assert!(
            !text.contains("error"),
            "a repair that worked wrote an error: {text}"
        );
        std::fs::write(super::super::home::start_record(&home), "not json").unwrap();
        assert!(matches!(read(&home), Err(Unread::NotARecord(..))));
    }
}

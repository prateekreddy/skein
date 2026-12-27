//! The work-tracking connections, `connections.json` under the home: their type, and the one read
//! and the one write of the file. What a connection is for, its token and the lock around a change
//! are `tracking`'s.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// One work-tracking connection: a backlog, and the personal token that mints per-box agent tokens
/// at it.
///
/// The pair is the primitive. A token minted with PAT `A` is only valid at the gateway `A`
/// authenticates to, so a per-repo gateway URL paired with one host-wide PAT — which is what this
/// replaced — is a setting that can only be right when every repo happens to share one Plane. A
/// repo now *selects* a connection instead of describing half of one.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncConnection {
    /// The stable key repos reference. Never renamed once repos point at it — that would untrack
    /// them silently — which is exactly why there is a separate, freely editable `label`.
    pub id: String,
    pub label: String,
    /// Base URL, no trailing slash. May be empty only for a connection migrated from a host that
    /// had stored a token but never a URL; the cockpit shows that as the gap it is.
    pub gateway_url: String,
}

/// When the list was last written, or `None` when it is not there or cannot be read.
pub fn written_at(home: &Path) -> Option<std::time::SystemTime> {
    let file = std::fs::metadata(super::home::connections(home)).ok()?;
    file.modified().ok()
}

/// The connection list, saying which of three things it is: `Ok(None)` for a file nobody has
/// written yet, `Ok(Some(list))` for one that parses, `Err` for one that is there and unreadable,
/// naming the file.
pub fn read(home: &Path) -> Result<Option<Vec<SyncConnection>>, String> {
    let path = super::home::connections(home);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("reading {}: {e}", path.display())),
    };
    serde_json::from_str::<Vec<SyncConnection>>(&text)
        .map(Some)
        .map_err(|e| format!("parsing {}: {e}", path.display()))
}

/// Write the list whole, pretty and atomically, making the home if it is not there. Takes no lock
/// and refuses nothing: refusing over an unreadable file, and the lock across a change, are the
/// caller's.
pub fn write(home: &Path, list: &[SyncConnection]) -> Result<(), String> {
    let at = super::home::connections(home);
    let dir = at
        .parent()
        .ok_or_else(|| format!("{} has no folder", at.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let bytes = serde_json::to_vec_pretty(list).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&at, dir, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The list reads back as written, and a file that will not parse is not an empty list.**
    /// `tracking` refuses to write over the `Err`, which is what keeps one bad byte from deleting
    /// every connection.
    ///
    /// What would make it fail: `write` not writing where `read` looks, or an unreadable file read
    /// as `None`.
    #[test]
    fn connections_read_back_as_written_and_an_unreadable_file_is_said() {
        let home = crate::testutil::tempdir();
        assert!(matches!(read(&home), Ok(None)));
        let list = vec![SyncConnection {
            id: "plane".into(),
            label: "Plane".into(),
            gateway_url: "https://plane.example".into(),
        }];
        write(&home, &list).unwrap();
        let back = read(&home).unwrap().expect("a written list reads back");
        assert_eq!(back.len(), 1);
        assert_eq!(
            (back[0].id.as_str(), back[0].gateway_url.as_str()),
            ("plane", "https://plane.example")
        );
        std::fs::write(super::super::home::connections(&home), "[{").unwrap();
        let why = read(&home).expect_err("a file that will not parse is not an empty list");
        assert!(
            why.contains("connections.json"),
            "the refusal names the file: {why}"
        );
    }
}

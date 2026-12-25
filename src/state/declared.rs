//! What skein has decided about each box, under `declared/<box>/` in the skein home: one file per
//! decision, named by its flag (`privileged`, `disk`, `identity`, `disk-ask.<id>` and the rest),
//! holding its value as written. Host-only: never mounted into the sandbox, so no box can write
//! one. The paths, the format and the write discipline are here; `fleet::declared` names the
//! flags and reads them for the rest of skein.

use std::path::{Path, PathBuf};

/// The directory of every box's decisions: `declared/`.
pub fn dir(home: &Path) -> PathBuf {
    home.join("declared")
}

/// Box `key`'s decisions: `declared/<key>/`. The caller has checked the key.
pub fn of_box(home: &Path, key: &str) -> PathBuf {
    dir(home).join(key)
}

/// Every box something is decided about, by its key, in order.
pub fn boxes(home: &Path) -> Vec<String> {
    let mut keys: Vec<String> = std::fs::read_dir(dir(home))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    keys.sort();
    keys
}

/// One decision's value, or `None` when there is none or it does not read.
pub fn read(home: &Path, key: &str, flag: &str) -> Option<String> {
    std::fs::read_to_string(of_box(home, key).join(flag)).ok()
}

/// [`read`], for a decision whose absence means something else than that it does not read.
pub fn read_or_why(home: &Path, key: &str, flag: &str) -> Result<Option<String>, String> {
    match std::fs::read_to_string(of_box(home, key).join(flag)) {
        Ok(said) => Ok(Some(said)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Write one decision, replacing what was there, whole or not at all (`util::write_atomic`).
pub fn write(home: &Path, key: &str, flag: &str, body: &[u8]) -> Result<(), String> {
    let dir = of_box(home, key);
    std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    crate::util::write_atomic(&dir.join(flag), &dir, body)
}

/// [`write`] that never replaces: `Ok(false)` when `flag` is already there, which is left as it
/// was (`util::write_once`). For a record that is written once, an owner's decision: the exclusive
/// create is what makes a second answer impossible to record.
pub fn write_once(home: &Path, key: &str, flag: &str, body: &[u8]) -> Result<bool, String> {
    let dir = of_box(home, key);
    std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    crate::util::write_once(&dir.join(flag), &dir, body)
}

/// The flag holding which making of the box its decisions are about.
const MADE: &str = "made";

/// Which making of box `key` this is: written when the box is made, and removed with its other
/// decisions when it is destroyed, so a box made later under the same name has another one. Empty
/// for a box made before this was recorded.
pub fn made(home: &Path, key: &str) -> String {
    read(home, key, MADE)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Record that box `key` is being made now ([`made`]).
pub fn mark_made(home: &Path, key: &str) -> Result<(), String> {
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
    write(home, key, MADE, now.as_bytes())
}

/// Remove one decision; one that is not there is already removed.
pub fn clear(home: &Path, key: &str, flag: &str) -> Result<(), String> {
    match std::fs::remove_file(of_box(home, key).join(flag)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Whether switch `flag` of box `key` is on. **Off unless its file says exactly `1`**: absent, empty,
/// half-written or unreadable is off, since on is what somebody chose.
pub fn is_on(home: &Path, key: &str, flag: &str) -> bool {
    read(home, key, flag).is_some_and(|v| v.trim() == "1")
}

/// Turn switch `flag` of box `key` on or off.
pub fn turn(home: &Path, key: &str, flag: &str, on: bool) -> Result<(), String> {
    match on {
        true => write(home, key, flag, b"1"),
        false => clear(home, key, flag),
    }
}

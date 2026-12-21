//! Each box's egress log: where it connected, when, and how many bytes went each way.
//!
//! **No bodies and no headers, ever.** An entry is the destination host and port, the time the
//! connection ended, the bytes sent and received on the box's side of it, whether the broker opened
//! it (a GitHub host) or passed it through, and what the broker refused, if it refused. The request
//! line is not kept either: a GitHub path names a repository, which is more than a destination.
//!
//! One JSON object per line at `private/ghbroker/boxes/<box>/egress.jsonl`, outside every box, so a
//! box can neither read another's nor rewrite its own. It is kept to [`KEEP`] bytes by moving the
//! full file to `egress.jsonl.1` and starting again, so two files are the most a box ever costs.

use serde::{Deserialize, Serialize};
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// How large a box's log grows before it is moved aside.
pub const KEEP: u64 = 1 << 20;

/// One connection a box made through the broker.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    /// When the connection ended, RFC 3339.
    pub at: String,
    pub host: String,
    pub port: u16,
    /// Bytes the box sent, as they crossed its connection to the broker.
    pub sent: u64,
    /// Bytes the box received.
    pub received: u64,
    /// Whether the broker terminated TLS for it, which it does for GitHub's hosts only.
    pub brokered: bool,
    /// What the broker refused on this connection, in words; empty when it refused nothing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refused: String,
}

fn path(home: &Path, box_name: &crate::util::Name) -> PathBuf {
    super::book::dir(home)
        .join("boxes")
        .join(box_name.as_str())
        .join("egress.jsonl")
}

/// Add `entry` to `box_name`'s log.
pub fn record(home: &Path, box_name: &crate::util::Name, entry: &Entry) -> Result<(), String> {
    let path = path(home, box_name);
    let dir = path.parent().unwrap_or(&path).to_path_buf();
    crate::secret::make_dir(&dir)?;
    if std::fs::metadata(&path).map(|m| m.len() >= KEEP).unwrap_or(false) {
        let _ = std::fs::rename(&path, path.with_extension("jsonl.1"));
    }
    let mut line = serde_json::to_string(entry).map_err(|e| e.to_string())?;
    line.push('\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| f.write_all(line.as_bytes()))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The last `limit` entries of `box_name`'s log, oldest first. A line that does not read is skipped:
/// a write cut short by a crash costs that line and nothing else.
pub fn recent(home: &Path, box_name: &crate::util::Name, limit: usize) -> Vec<Entry> {
    let path = path(home, box_name);
    let mut out: Vec<Entry> = Vec::new();
    for file in [path.with_extension("jsonl.1"), path] {
        if let Ok(text) = std::fs::read_to_string(&file) {
            out.extend(text.lines().filter_map(|l| serde_json::from_str(l).ok()));
        }
    }
    let skip = out.len().saturating_sub(limit);
    out.split_off(skip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_read_back_newest_last_and_bounded() {
        let home = crate::testutil::tempdir();
        let b = crate::util::Name::new("alpha").unwrap();
        for i in 0..3u16 {
            let e = Entry {
                at: format!("2026-12-21T00:00:0{i}Z"),
                host: format!("h{i}.example"),
                port: 443,
                sent: 1,
                received: 2,
                brokered: false,
                refused: String::new(),
            };
            record(&home, &b, &e).unwrap();
        }
        let got = recent(&home, &b, 2);
        let hosts: Vec<_> = got.iter().map(|e| e.host.as_str()).collect();
        assert_eq!(hosts, ["h1.example", "h2.example"]);
    }
}

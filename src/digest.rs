//! What a box says it has been doing, in its own words: the journal it keeps.
//!
//! The journal is a file the box already wrote, so reading it costs nothing and stays accurate — a
//! summary a model produced would be neither. Turn state reads it (`signals`).

use crate::registry::store_for_box;
use crate::sbx::lookup_dir;
use crate::util::keep_tail;
use std::path::Path;

/// The agent's own turn-end journal (`.skein/journal.md`), if it keeps one — the best "what was
/// done" source because it's written with full context (see the CLAUDE.md ritual). Returns the tail
/// (last ~40 lines), capped, or None when the box keeps no journal.
///
/// Reads `<store>/journals/<vmid>.md` first — box-journal.sh's Stop-hook copy of the box's own
/// `.skein/journal.md`, the only way the host can see it for a clone-mode box (a box's private clone
/// isn't visible to the host at all; `dir` for a repo box is the *shared* host working clone, not the
/// box's own). Falls back to reading `<dir>/.skein/journal.md` directly for a direct-mode box, where
/// the host-mounted repo genuinely is the box's own working tree.
pub fn read_journal(name: &str) -> Option<String> {
    /// Only the tail is shown, but the whole file is read to find it; this bounds that.
    const JOURNAL_READ_CAP: u64 = 16 << 20;
    // Both copies are the box's to write, so both are read through `boxfile` (SKEIN-1257).
    let read = |p: &Path| crate::boxfile::read_text(p, JOURNAL_READ_CAP).ok();
    let from_store = crate::util::Name::new(name)
        .and_then(|name| store_for_box(&name))
        .map(|s| s.join("journals").join(format!("{name}.md")))
        .and_then(|p| read(&p));
    let dir = lookup_dir(name);
    let from_dir = dir
        .as_deref()
        .and_then(|d| read(&Path::new(d).join(".skein").join("journal.md")));
    let txt = from_store.or(from_dir)?;
    let tail: Vec<&str> = txt.lines().rev().take(40).collect();
    let s: String = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
    // The tail, because a journal's last entry is the one worth showing. Counted in chars: this was
    // a byte slice, and a journal long enough to cut with an `…` anywhere in it panicked the thread
    // doing the cutting — see `keep_tail`.
    const CAP: usize = 4000;
    let s = keep_tail(&s, CAP);
    Some(s).filter(|s| !s.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use std::{env, fs};

    #[test]
    fn read_journal_prefers_store_over_host_dir() {
        // Simulates the clone-mode bug directly: `dir` (the registered box dir) is the HOST's
        // shared working clone, which never has the box's own `.skein/journal.md` — only
        // box-journal.sh's copy in the store does. read_journal must find it there.
        let _g = env_lock();
        let dir = tempdir();
        // Pinned, because `config::skein_home` refuses an unpinned test rather than answering
        // with the real `~/.skein` — where this fixture's state would otherwise land (SKEIN-626).
        env::set_var("SKEIN_HOME", &dir);
        let work = dir.join("work");
        fs::create_dir_all(&work).unwrap(); // no .skein/journal.md here — the clone-mode case
        let reg = dir.join("sandboxes.json");
        fs::write(
            &reg,
            format!(
                r#"{{"thing-x":{{"branch":"x","dir":"{}","lastSeen":"","status":""}}}}"#,
                work.display()
            ),
        )
        .unwrap();
        env::set_var("SKEIN_REGISTRY", &reg);
        env::remove_var("SKEIN_SHARED");

        // Nothing in the store yet either → None, not a panic.
        assert_eq!(read_journal("thing-x"), None);

        // box-journal.sh's copy lands in <store>/journals/<name>.md.
        fs::create_dir_all(dir.join("journals")).unwrap();
        fs::write(
            dir.join("journals").join("thing-x.md"),
            "did: x / next: y / blocked-on: reviewer\n",
        )
        .unwrap();
        assert!(read_journal("thing-x")
            .unwrap()
            .contains("blocked-on: reviewer"));

        // Direct-mode compatibility: with no store copy, falls back to the host dir directly.
        fs::remove_file(dir.join("journals").join("thing-x.md")).unwrap();
        fs::create_dir_all(work.join(".skein")).unwrap();
        fs::write(
            work.join(".skein").join("journal.md"),
            "did: a / next: b / blocked-on: nothing\n",
        )
        .unwrap();
        assert!(read_journal("thing-x")
            .unwrap()
            .contains("blocked-on: nothing"));

        env::remove_var("SKEIN_REGISTRY");
        env::remove_var("SKEIN_HOME");
    }
}

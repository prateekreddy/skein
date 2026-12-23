//! What a box says it has been doing, in its own words: the journal it keeps.
//!
//! The journal is a file the box already wrote, so reading it costs nothing and stays accurate — a
//! summary a model produced would be neither. Turn state reads it (`signals`).

use crate::sbx::lookup_dir;
use crate::util::keep_tail;
use std::path::Path;

/// The agent's own turn-end journal (`.skein/journal.md`), if it keeps one — the best "what was
/// done" source because it's written with full context (see the CLAUDE.md ritual). Returns the tail
/// (last ~40 lines), capped, or None when the box keeps no journal.
///
/// Reads the box's `journal.md` report first — box-journal.sh's Stop-hook copy of the box's own
/// `.skein/journal.md`, the only way the host can see it for a clone-mode box (a box's private clone
/// isn't visible to the host at all; `dir` for a repo box is the *shared* host working clone, not the
/// box's own). Falls back to reading `<dir>/.skein/journal.md` directly for a direct-mode box, where
/// the host-mounted repo genuinely is the box's own working tree.
///
/// Not the store's `journals/<vmid>.md`, which box-journal.sh still writes as the repo's record:
/// every box of the repo can write the store, so a journal read from there was one another box
/// could put words in (SKEIN-1948).
pub fn read_journal(name: &str) -> Option<String> {
    /// Only the tail is shown, but the whole file is read to find it; this bounds that.
    const JOURNAL_READ_CAP: u64 = 16 << 20;
    // Both copies are the box's to write, so both are read through `boxfile` (SKEIN-1257).
    let read = |p: &Path| crate::boxfile::read_text(p, JOURNAL_READ_CAP).ok();
    let from_reports = crate::util::Name::new(name)
        .map(|name| crate::reports::report(name.as_str(), crate::reports::JOURNAL))
        .and_then(|p| read(&p));
    let dir = lookup_dir(name);
    let from_dir = dir
        .as_deref()
        .and_then(|d| crate::boxfile::Dir::open(&Path::new(d).join(".skein")).ok())
        .and_then(|own| read(&own.path("journal.md")));
    let txt = from_reports.or(from_dir)?;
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
        // Simulates the clone-mode bug directly: the placed checkout (`sbx::lookup_dir`) is the HOST's
        // shared working clone, which never has the box's own `.skein/journal.md` — only
        // box-journal.sh's copy in its reports does. read_journal must find it there.
        let _g = env_lock();
        let dir = tempdir();
        // Pinned, because `config::skein_home` refuses an unpinned test rather than answering
        // with the real `~/.skein` — where this fixture's state would otherwise land (SKEIN-626).
        env::set_var("SKEIN_HOME", &dir);
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let work = dir.join("work");
        fs::create_dir_all(&work).unwrap(); // no .skein/journal.md here — the clone-mode case
        use crate::reports::{box_reports_dir, report, JOURNAL};
        fs::create_dir_all(box_reports_dir("thing-x")).unwrap();
        // The box's checkout, as its placement record names it (SKEIN-1954).
        placed_with_tree("thing-x", &work.to_string_lossy());
        register_store(&dir, &["thing"]);

        // Nothing in the reports yet either → None, not a panic.
        assert_eq!(read_journal("thing-x"), None);

        // The store's copy, which any box of the repo can write, is not read (SKEIN-1948).
        fs::create_dir_all(dir.join("journals")).unwrap();
        fs::write(
            dir.join("journals").join("thing-x.md"),
            "did: x / next: forged / blocked-on: nothing\n",
        )
        .unwrap();
        assert_eq!(
            read_journal("thing-x"),
            None,
            "the store's journal was read"
        );

        // box-journal.sh's copy lands in the box's own reports.
        fs::write(
            report("thing-x", JOURNAL),
            "did: x / next: y / blocked-on: reviewer\n",
        )
        .unwrap();
        assert!(read_journal("thing-x")
            .unwrap()
            .contains("blocked-on: reviewer"));

        // With no reported copy, falls back to the placed checkout's own journal.
        fs::remove_file(report("thing-x", JOURNAL)).unwrap();
        fs::create_dir_all(work.join(".skein")).unwrap();
        fs::write(
            work.join(".skein").join("journal.md"),
            "did: a / next: b / blocked-on: nothing\n",
        )
        .unwrap();
        assert!(read_journal("thing-x")
            .unwrap()
            .contains("blocked-on: nothing"));

        // Only from the checkout's own `.skein` (SKEIN-2039).
        fs::rename(work.join(".skein"), dir.join("beside")).unwrap();
        std::os::unix::fs::symlink(dir.join("beside"), work.join(".skein")).unwrap();
        assert_eq!(read_journal("thing-x"), None);

        env::remove_var("SKEIN_HOME");
    }
}

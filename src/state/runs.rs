//! What a repo keeps of its boxes' runs, `repos/<id>/runs/` under the skein home: the records that
//! outlive the box they are about. Each box's journal, which the box writes into its own reports and
//! skein files here when the box stops or is destroyed (`reports::file_run`), and one line for each
//! box destroyed.
//!
//! In the repo's directory and not in its store, so no box can read or write it: the store holds
//! what a person or an agent wrote, and every box of the repo writes it. It goes where the repo's
//! directory goes, in a backup, in a move to another machine, and when the repo's copy is deleted.
//!
//! One function per path, each given the home. The caller has checked the repo's id and the box's
//! name.

use std::path::{Path, PathBuf};

/// Repo `id`'s runs: `repos/<id>/runs/`.
pub fn dir(home: &Path, id: &str) -> PathBuf {
    super::home::repo(home, id).join("runs")
}

/// The journals of repo `id`'s boxes: `repos/<id>/runs/journals/`.
pub fn journals(home: &Path, id: &str) -> PathBuf {
    dir(home, id).join("journals")
}

/// Box `name`'s journal as it was when the box last stopped: `runs/journals/<name>.md`.
pub fn journal(home: &Path, id: &str, name: &str) -> PathBuf {
    journals(home, id).join(format!("{name}.md"))
}

/// The tokens an older skein counted for box `name`, one JSON line a turn:
/// `runs/telemetry/<name>.jsonl`. Nothing reads or adds to one: an answer is in it once for each
/// of its blocks, so its totals are too high, and [`crate::usage`] has the same turns (SKEIN-2117).
pub fn telemetry(home: &Path, id: &str, name: &str) -> PathBuf {
    dir(home, id)
        .join("telemetry")
        .join(format!("{name}.jsonl"))
}

/// How far into its transcripts an older skein had counted: `runs/counted/`, which a server start
/// removes (`reports::clear_stores`).
pub fn counted(home: &Path, id: &str) -> PathBuf {
    dir(home, id).join("counted")
}

/// The boxes of repo `id` that were destroyed, one JSON line each: `runs/destroyed.jsonl`.
pub fn destroyed(home: &Path, id: &str) -> PathBuf {
    dir(home, id).join("destroyed.jsonl")
}

/// The hand-off briefs an older skein left in the repo's store: `runs/handoffs/`.
pub fn handoffs(home: &Path, id: &str) -> PathBuf {
    dir(home, id).join("handoffs")
}

/// The receipt of each `skein shared import`, what it copied and what it skipped: `runs/imports/`.
pub fn imports(home: &Path, id: &str) -> PathBuf {
    dir(home, id).join("imports")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Every record of a run is in its repo's directory and outside its store**, so the walls
    /// that show a box its store show it none of these.
    ///
    /// What would make it fail: any name here changed (a record filed before is then not found by
    /// the next one), or one moved under the store.
    #[test]
    fn each_record_is_in_the_repos_directory_and_not_in_its_store() {
        let home = Path::new("/h");
        for (got, want) in [
            (journal(home, "web", "web-a"), "journals/web-a.md"),
            (telemetry(home, "web", "web-a"), "telemetry/web-a.jsonl"),
            (counted(home, "web"), "counted"),
            (destroyed(home, "web"), "destroyed.jsonl"),
            (handoffs(home, "web"), "handoffs"),
            (imports(home, "web"), "imports"),
        ] {
            assert_eq!(got, Path::new("/h/repos/web/runs").join(want));
            assert!(!got.starts_with(super::super::home::repo_store(home, "web")));
        }
    }
}

//! What a box's files hold that no commit does, and that changed after a move arrived: the half of
//! a box's work [`super::rollback`] cannot read off its refs and stashes (SKEIN-2075).
//!
//! **git says which files, their times say since when.** The box's own git is asked for what is
//! changed or new in the checkout and in each worktree of it, confined as every git run on a box's
//! repository is ([`crate::boxgit::reading`]). What it ignores, build output above all, is not
//! looked at. Uncommitted files travel with a move, so only the ones that changed after it arrived
//! count: written after the backup was made, or put in place after the record of the arrival was,
//! which is the last thing a restore writes. A copy or a touch counts too, which costs a box set
//! aside that need not have been.
//!
//! **It reads no file's contents**, so a large checkout costs its listing: a restore keeps every
//! file's size and time and not its inode, so git is told to compare those two alone, or it would
//! read every tracked file to learn that none changed.

use super::plan::stays_inside;
use super::send::{real_dir, sorted_names};
use crate::util::Sha256;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// How long one checkout's git may take to answer.
const GIT_TIMEOUT: Duration = Duration::from_secs(300);

/// One box's files changed and not committed since a move arrived.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub(super) struct Uncommitted {
    pub files: u64,
    /// Which they are and as they are now, so two readings can be told apart.
    digest: String,
    /// Why some of the box could not be asked. The box then counts as changed.
    pub unread: Option<String>,
}

/// When the move arrived, from the record `at` of it: when the backup was made, which is the
/// record's own time, and when the record was put here. In seconds, and seconds with nanoseconds.
pub(super) struct Since {
    made: i64,
    arrived: (i64, i64),
}

impl Since {
    pub(super) fn of(at: &Path) -> Result<Since, String> {
        let meta = fs::metadata(at).map_err(|e| format!("reading {}: {e}", at.display()))?;
        Ok(Since {
            made: meta.mtime(),
            arrived: (meta.ctime(), meta.ctime_nsec()),
        })
    }

    fn changed(&self, meta: &fs::Metadata) -> bool {
        meta.mtime() > self.made || (meta.ctime(), meta.ctime_nsec()) > self.arrived
    }
}

/// What of the box whose directory is `dir` changed after `since` and is in no commit, or `None`
/// when nothing did. The box's processes are stopped.
pub(super) fn since(dir: &Path, since: &Since) -> Option<Uncommitted> {
    let mut found = Found {
        since,
        files: 0,
        hash: Sha256::new(),
    };
    let mut unread = None;
    let checkouts = checkouts(dir);
    for (checkout, git) in &checkouts {
        // A worktree inside a checkout is named there as one new directory, and is asked itself.
        let asked = |path: &Path| checkouts.iter().any(|(other, _)| other == path);
        if let Err(why) = found.ask(dir, checkout, git, &asked) {
            let shown = checkout.strip_prefix(dir).unwrap_or(checkout).display();
            unread.get_or_insert(format!("{shown}: {why}"));
        }
    }
    (found.files > 0 || unread.is_some()).then(|| Uncommitted {
        files: found.files,
        digest: super::bundle::hex(&found.hash.finish()),
        unread,
    })
}

/// The box's checkout and each worktree of it that is in the box's directory, each with its git
/// directory. A worktree is found by the box's own name in the path git keeps of it: what comes
/// before that is the fleet root, which another fleet may have at another path.
fn checkouts(dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    let tree = dir.join("tree");
    let git = tree.join(".git");
    let mut found = vec![(tree, git.clone())];
    let Some(name) = dir.file_name().map(OsStr::to_string_lossy) else {
        return found;
    };
    let worktrees = git.join("worktrees");
    for worktree in sorted_names(&worktrees).unwrap_or_default() {
        let own = worktrees.join(worktree);
        let Ok(at) = fs::read_to_string(own.join("gitdir")) else {
            continue;
        };
        let Some((_, below)) = at.trim().split_once(&format!("/{name}/")) else {
            continue;
        };
        let Some(below) = Path::new(below).parent() else {
            continue;
        };
        if stays_inside(dir, below) && real_dir(&dir.join(below)) {
            found.push((dir.join(below), own));
        }
    }
    found
}

struct Found<'a> {
    since: &'a Since,
    files: u64,
    hash: Sha256,
}

impl Found<'_> {
    /// Count what git says is changed or new in `checkout`, whose git directory is `git`, but for
    /// what is `asked` itself.
    fn ask(
        &mut self,
        dir: &Path,
        checkout: &Path,
        git: &Path,
        asked: &dyn Fn(&Path) -> bool,
    ) -> Result<(), String> {
        let mut command = crate::boxgit::reading(dir, checkout)?;
        command
            .arg("--git-dir")
            .arg(git)
            .args([
                "-c",
                "core.checkStat=minimal",
                "-c",
                "core.trustctime=false",
            ])
            .args(["-c", "core.excludesFile=/dev/null"])
            .args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])
            .arg("--no-renames");
        let out = crate::util::bounded_output(&mut command, "git status", GIT_TIMEOUT)?;
        if !out.status.success() {
            return Err("its git did not answer".into());
        }
        for line in out.stdout.split(|byte| *byte == 0) {
            // Two letters for what happened to it, a space, and its path.
            let Some(path) = line.get(3..).filter(|path| !path.is_empty()) else {
                continue;
            };
            let path = Path::new(OsStr::from_bytes(path));
            if !path.components().all(|c| matches!(c, Component::Normal(_))) {
                return Err("its git named a path outside it".into());
            }
            let named = checkout.join(path);
            if !asked(&named) {
                self.take(&named);
            }
        }
        Ok(())
    }

    /// Count `path` if it changed, and everything under it when it is a directory: a repository
    /// inside the checkout, which git names and does not look into. One that is gone changed when
    /// the directory it was in did.
    fn take(&mut self, path: &Path) {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => {
                for name in sorted_names(path).unwrap_or_default() {
                    self.take(&path.join(name));
                }
            }
            Ok(meta) => self.count(path, &meta),
            Err(_) => {
                let was_in = path
                    .ancestors()
                    .skip(1)
                    .find_map(|a| a.symlink_metadata().ok());
                if let Some(meta) = was_in {
                    self.count(path, &meta);
                }
            }
        }
    }

    fn count(&mut self, path: &Path, meta: &fs::Metadata) {
        if !self.since.changed(meta) {
            return;
        }
        self.files += 1;
        let path = path.as_os_str().as_bytes();
        self.hash.update(&(path.len() as u64).to_be_bytes());
        self.hash.update(path);
        for n in [
            meta.len() as i64,
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec(),
        ] {
            self.hash.update(&n.to_be_bytes());
        }
    }
}

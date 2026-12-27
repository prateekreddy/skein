//! A repo's memory files, as the owner's cockpit reads, edits and deletes them, and the history
//! skein keeps of them (SKEIN-1648).
//!
//! **The files are the store's `memory/` directory**, which every box of the repo has mounted and
//! writes live: the engine's own notes and its own `MEMORY.md` index. skein does not own that
//! format, so nothing here parses a memory. A file is a name, its bytes and its history.
//!
//! **The history is a git repository of its own, outside the store**, at
//! `skein_home()/memory-history/<repo>`, with `memory/` as its work tree. Outside, because skein
//! runs git there as the fleet's own user: a git directory a box could write is a `config` and a
//! `hooks/` a box could write, which is the box choosing what the fleet runs. Git is run with no
//! system or user configuration and no hooks for the same reason.
//!
//! **A change is committed when skein sees it**, and skein looks on its own clock: every
//! [`LOOK_EVERY`], for every repo with a memory directory, whether or not a cockpit is open
//! ([`Watch`], SKEIN-1672). It also looks whenever the cockpit lists the files or opens, edits or
//! deletes one. So an edit made here is its own commit, by the owner, and what changed outside the
//! cockpit is committed as from outside: a box's agent, or a person at a shell. Two changes a box
//! made to one file more than [`LOOK_EVERY`] apart are two steps in its history. What is still
//! lost is what happens inside one interval: two changes less than that apart are one step, a
//! file written and deleted between two looks leaves no trace, and a step is dated when skein saw
//! the change, up to one interval after it was made.
//!
//! **A look that finds nothing new costs no git**: the scheduled look reads each file's size and
//! times and runs git only for a directory where one of them moved since its last look
//! ([`Mark`]). The work of one pass is bounded: see [`GIT_PER_PASS`] and [`ENTRIES_MAX`].
//!
//! **The directory is a box's to write, so it is read the way `boxfile` reads**: opened once
//! without following a link, and each file reached through that open directory, as a regular file
//! and nothing else. A name is one path component ([`valid_file_name`]).

use crate::boxfile;
use serde::Serialize;
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// How often skein looks at every repo's memory directory without being asked.
///
/// Thirty seconds. The look is a directory listing and one `lstat` per file, and git runs only
/// for a directory where something moved, so the interval is not set by cost: a few seconds
/// would be affordable. It is set by what a step should be. An agent that rewrites a note does it
/// in several edits a few seconds apart, and those are one thought, not several versions worth
/// keeping; two writes in different turns are rarely less than half a minute apart. Longer than
/// this and a note written and then corrected in the next turn is one step again, which is the
/// loss this exists to end.
pub const LOOK_EVERY: Duration = Duration::from_secs(30);

/// The most repos one pass runs git for. The rest keep their place and go first in the next pass,
/// so a fleet where every repo's memory changed at once is spread over a few passes, not paid for
/// in one.
pub const GIT_PER_PASS: usize = 4;

/// The most directory entries one pass reads the size and times of, per repo. A memory directory
/// holds tens of notes; one holding more than this is not compared file by file, and git is run
/// for it once every [`MANY_EVERY`] passes instead.
pub const ENTRIES_MAX: usize = 2000;

/// How many passes go by between two git runs for a directory with more than [`ENTRIES_MAX`]
/// entries: ten minutes at [`LOOK_EVERY`].
pub const MANY_EVERY: u32 = 20;

/// The most of one memory file shown or accepted as text.
pub const TEXT_MAX: u64 = 256 * 1024;

/// The index the engine keeps beside its notes.
const INDEX: &str = "MEMORY.md";

/// How old a lock file in the history is before it is taken for a dead git's: far longer than any
/// one of these commands runs.
const LOCK_LEFT: Duration = Duration::from_secs(60);

/// Who a step in the history is from, as the commit's author name.
const BY_OWNER: &str = "owner";
const BY_OUTSIDE: &str = "outside";
const BY_START: &str = "start";

/// Why a request was not carried out, by the answer the route gives for it.
#[derive(Debug, Clone, PartialEq)]
pub enum Refused {
    /// The request itself is wrong: a name that is not a file name, text too long.
    Bad(String),
    /// There is no such file, or no such version of it.
    Missing(String),
    /// The file changed since the caller read it.
    Changed(String),
    /// skein could not do it.
    Failed(String),
}

impl Refused {
    pub fn words(&self) -> &str {
        match self {
            Refused::Bad(w) | Refused::Missing(w) | Refused::Changed(w) | Refused::Failed(w) => w,
        }
    }
}

/// One memory file as it stands.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Entry {
    pub name: String,
    pub bytes: u64,
    /// When it was last written, RFC 3339, or empty when the filesystem does not say.
    pub modified: String,
    /// Whether the engine's index names it. Always true for the index itself.
    pub indexed: bool,
}

/// A repo's memory files.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Listing {
    /// The repo these are of, so a page showing another repo by then can drop the answer.
    pub repo: String,
    pub files: Vec<Entry>,
    /// Files that are gone but have a history, newest deletion first.
    pub deleted: Vec<String>,
    /// Why no history is being kept, when it is not. Empty when it is.
    #[serde(rename = "historyNote", skip_serializing_if = "String::is_empty")]
    pub history_note: String,
}

/// One step in a file's history.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Step {
    pub commit: String,
    /// RFC 3339.
    pub at: String,
    /// `owner` (in the cockpit), `outside` (a box's agent or a person at a shell, seen by skein
    /// afterwards) or `start` (already there when skein began keeping history).
    pub by: String,
    /// `added`, `changed` or `deleted`.
    pub change: String,
}

/// One memory file, or one past version of it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileView {
    pub repo: String,
    pub name: String,
    /// Whether the file is there now.
    pub exists: bool,
    /// Its text, or the text of the version asked for. `None` when it is not shown: see `note`.
    pub text: Option<String>,
    /// Why there is no text: deleted, too long, or not text.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The commit that last changed the file: what an edit or a delete names as what it read.
    pub rev: String,
    /// The version `text` is, when a past one was asked for.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub at: String,
    /// Newest first.
    pub history: Vec<Step>,
}

/// **Is this one file name?** One path component, so nothing built from it can leave the
/// directory: no separator, no `..`, no leading dot or dash, no control character.
pub fn valid_file_name(name: &str) -> Result<(), Refused> {
    let bad = name.is_empty()
        || name.len() > 255
        || name.contains(['/', '\\'])
        || name.contains("..")
        || name.starts_with(['.', '-'])
        || name.chars().any(char::is_control);
    if bad {
        return Err(Refused::Bad(format!(
            "{name:?} is not a memory file's name: a name is one file in the repo's memory \
             directory, with no / and no .. in it"
        )));
    }
    Ok(())
}

/// One repo's memory directory and the history kept of it.
pub struct Memory {
    repo: String,
    dir: PathBuf,
    history: PathBuf,
}

impl Memory {
    /// The memory of the repo `repo`, whose store is at `store`.
    pub fn of(repo: &str, store: &str) -> Memory {
        Memory::kept(
            repo,
            Path::new(store),
            crate::state::home::repo_memory_history(&crate::config::skein_home(), repo),
        )
    }

    /// The same, with skein's home named: the files under the store, the history under the home
    /// and never under the store, which a box can write.
    #[cfg(test)]
    fn at(repo: &str, store: &Path, home: &Path) -> Memory {
        Memory::kept(
            repo,
            store,
            crate::state::home::repo_memory_history(home, repo),
        )
    }

    /// The memory whose files are under `store` and whose history is at `history`.
    fn kept(repo: &str, store: &Path, history: PathBuf) -> Memory {
        Memory {
            repo: repo.to_string(),
            dir: store.join("memory"),
            history,
        }
    }

    /// The directory, opened without following a link. `None` when it is not there yet: a repo
    /// whose agents have remembered nothing has no files, which is not a failure.
    fn open(&self) -> Result<Option<boxfile::Dir>, Refused> {
        match boxfile::Dir::open(&self.dir) {
            Ok(dir) => Ok(Some(dir)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Refused::Failed(format!(
                "{} could not be opened as a directory: {e}",
                self.dir.display()
            ))),
        }
    }

    /// git on the history, with the directory as its work tree. A box can write that directory, so
    /// git is started in the one held open here and told its work tree is where it stands: what it
    /// reads is never behind a link. The held directory is returned to be kept until git has started.
    fn git(&self) -> Result<(Command, boxfile::Dir), String> {
        let held = boxfile::Dir::open(&self.dir)
            .map_err(|e| format!("{} could not be opened: {e}", self.dir.display()))?;
        let mut c = Command::new("git");
        c.arg(format!("--git-dir={}", self.history.display()))
            .arg("--work-tree=.")
            .arg("--literal-pathspecs")
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(["-c", "core.fsmonitor=false"])
            .args(["-c", "commit.gpgsign=false"])
            .args(["-c", "user.name=skein", "-c", "user.email=skein@localhost"])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .current_dir(held.path(""));
        Ok((c, held))
    }

    /// Run one git command and return what it printed.
    fn run(&self, args: &[&str]) -> Result<String, String> {
        let (mut git, _held) = self.git()?;
        let out = git
            .args(args)
            .output()
            .map_err(|e| format!("git could not be run: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "git {}: {}",
                args.first().copied().unwrap_or_default(),
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Held across every look and every change, so two requests do not commit into each other.
    fn lock(&self) -> Result<crate::state::locks::Held, String> {
        crate::state::locks::take(&crate::state::locks::memory_history(&self.history))
    }

    /// Commit whatever is in the directory and not yet in the history, as `by`. Answers whether
    /// there was anything.
    fn commit(&self, by: &str, subject: &str) -> Result<bool, String> {
        // Forced, so a `.gitignore` written into the directory cannot keep a file out of it.
        self.run(&["add", "--all", "--force", "--", "."])?;
        let (mut git, _held) = self.git()?;
        let clean = git
            .args(["diff", "--cached", "--quiet"])
            .status()
            .map_err(|e| format!("git could not be run: {e}"))?
            .success();
        if clean {
            return Ok(false);
        }
        let author = format!("--author={by} <{by}@skein>");
        self.run(&["commit", "--quiet", "--no-verify", "-m", subject, &author])?;
        Ok(true)
    }

    /// Remove the lock files a git that was killed left in the history, which would refuse every
    /// command after it (SKEIN-2167). Called with skein's own lock held, under which every git of
    /// skein's that takes these runs, so one older than [`LOCK_LEFT`] is a dead git's. A younger one
    /// may be of a git that outlived the server that started it, and is left for a later look.
    fn unlatch(&self) {
        let heads = std::fs::read_dir(self.history.join("refs/heads"));
        let branches = heads.into_iter().flatten().flatten().map(|e| e.path());
        for lock in ["index.lock", "HEAD.lock", "config.lock"]
            .map(|n| self.history.join(n))
            .into_iter()
            .chain(branches.filter(|p| p.extension().is_some_and(|x| x == "lock")))
        {
            let written = std::fs::symlink_metadata(&lock).and_then(|m| m.modified());
            // A time ahead of this clock is one from before the clock was put back.
            let is_left = |at: std::time::SystemTime| at.elapsed().map_or(true, |e| e > LOCK_LEFT);
            if written.is_ok_and(is_left) {
                let _ = std::fs::remove_file(&lock);
            }
        }
    }

    /// Bring the history level with the directory: begin it if it has not begun, then commit what
    /// changed outside the cockpit since the last look. Answers whether a commit was made.
    fn see(&self) -> Result<bool, String> {
        self.unlatch();
        if !self.begun() {
            std::fs::create_dir_all(&self.history)
                .map_err(|e| format!("mkdir {}: {e}", self.history.display()))?;
            self.run(&["init", "--quiet"])?;
            self.run(&["add", "--all", "--force", "--", "."])?;
            let author = format!("--author={BY_START} <{BY_START}@skein>");
            self.run(&[
                "commit",
                "--quiet",
                "--no-verify",
                "--allow-empty",
                "-m",
                "what was here when skein began keeping history",
                &author,
            ])?;
            return Ok(true);
        }
        self.commit(BY_OUTSIDE, "changed outside the cockpit")
    }

    /// Whether a history has been begun for this repo.
    fn begun(&self) -> bool {
        self.history.join("HEAD").is_file()
    }

    /// The sizes and times of everything in the directory, read without opening a file or
    /// following a link, or [`Mark::Many`] past [`ENTRIES_MAX`] entries.
    fn mark(&self, dir: &boxfile::Dir) -> Mark {
        let mut seen: Vec<(String, [i64; 7])> = Vec::new();
        let mut todo: Vec<(PathBuf, String)> = vec![(dir.path(""), String::new())];
        while let Some((at, prefix)) = todo.pop() {
            let Ok(read) = std::fs::read_dir(&at) else {
                continue;
            };
            for entry in read.flatten() {
                if seen.len() >= ENTRIES_MAX {
                    return Mark::Many;
                }
                let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
                let path = entry.path();
                // `lstat`: a link is its own entry, never what it points at.
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.is_dir() {
                    todo.push((path, format!("{name}/")));
                }
                seen.push((
                    name,
                    [
                        meta.size() as i64,
                        meta.mtime(),
                        meta.mtime_nsec(),
                        meta.ctime(),
                        meta.ctime_nsec(),
                        meta.ino() as i64,
                        meta.mode() as i64,
                    ],
                ));
            }
        }
        seen.sort();
        Mark::Files(seen)
    }

    /// The commit that last changed `name`, or empty when it has no history.
    fn rev(&self, name: &str) -> String {
        self.run(&["log", "-1", "--format=%H", "--", name])
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    }

    fn steps(&self, name: &str) -> Vec<Step> {
        let Ok(out) = self.run(&[
            "log",
            "--no-renames",
            "--name-status",
            "--format=%x1e%H%x1f%aI%x1f%an",
            "--",
            name,
        ]) else {
            return Vec::new();
        };
        out.split('\x1e')
            .filter_map(|block| {
                let mut lines = block.lines().filter(|l| !l.trim().is_empty());
                let mut head = lines.next()?.split('\x1f');
                let (commit, at, by) = (head.next()?, head.next()?, head.next()?);
                let change = match lines.next()?.chars().next()? {
                    'A' => "added",
                    'D' => "deleted",
                    _ => "changed",
                };
                Some(Step {
                    commit: commit.to_string(),
                    at: at.to_string(),
                    by: by.to_string(),
                    change: change.to_string(),
                })
            })
            .collect()
    }

    fn entries(&self, dir: &boxfile::Dir) -> Vec<Entry> {
        let Ok(read) = std::fs::read_dir(dir.path("")) else {
            return Vec::new();
        };
        let index = boxfile::read_text(&dir.path(INDEX), TEXT_MAX).unwrap_or_default();
        let mut out: Vec<Entry> = read
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| valid_file_name(n).is_ok())
            .filter_map(|name| {
                // Opened, not asked about by name: what is listed is what would be read.
                let (_, meta) = boxfile::open(&dir.path(&name)).ok()?;
                let modified = meta
                    .modified()
                    .ok()
                    .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339())
                    .unwrap_or_default();
                Some(Entry {
                    indexed: name == INDEX || index.contains(&name),
                    bytes: meta.len(),
                    modified,
                    name,
                })
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    fn listing(&self, dir: Option<&boxfile::Dir>, history_note: String) -> Listing {
        let files = dir.map(|d| self.entries(d)).unwrap_or_default();
        let mut deleted: Vec<String> = Vec::new();
        if history_note.is_empty() && dir.is_some() {
            let gone = self
                .run(&[
                    "log",
                    "--no-renames",
                    "--diff-filter=D",
                    "--name-only",
                    "--format=",
                ])
                .unwrap_or_default();
            for name in gone.lines().map(str::trim) {
                if valid_file_name(name).is_ok()
                    && !files.iter().any(|f| f.name == name)
                    && !deleted.iter().any(|d| d == name)
                {
                    deleted.push(name.to_string());
                }
            }
        }
        Listing {
            repo: self.repo.clone(),
            files,
            deleted,
            history_note,
        }
    }

    /// The repo's memory files, after committing what changed since skein last looked.
    pub fn list(&self) -> Result<Listing, Refused> {
        let dir = self.open()?;
        let mut note = String::new();
        if dir.is_some() {
            let _lock = self.lock().map_err(Refused::Failed)?;
            if let Err(e) = self.see() {
                note = format!("No history is being kept: {e}");
            }
        }
        Ok(self.listing(dir.as_ref(), note))
    }

    fn view(&self, dir: &boxfile::Dir, name: &str, at: &str) -> Result<FileView, Refused> {
        let history = self.steps(name);
        let rev = history
            .first()
            .map(|s| s.commit.clone())
            .unwrap_or_default();
        let current = boxfile::open(&dir.path(name));
        let exists = current.is_ok();
        let (text, note) = if !at.is_empty() {
            if !history.iter().any(|s| s.commit == at) {
                return Err(Refused::Missing(format!(
                    "{name} has no version {at} in its history"
                )));
            }
            match self.run(&["show", &format!("{at}:{name}")]) {
                Ok(t) => (Some(t), String::new()),
                Err(_) => (None, "This is the step that deleted it.".to_string()),
            }
        } else if !exists {
            if history.is_empty() {
                return Err(Refused::Missing(format!(
                    "{} has no memory file called {name}",
                    self.repo
                )));
            }
            (None, "Deleted. Its earlier versions are below.".to_string())
        } else {
            match boxfile::read(&dir.path(name), TEXT_MAX) {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(t) => (Some(t), String::new()),
                    Err(_) => (None, "Not text, so it is not shown here.".to_string()),
                },
                Err(e) if e.kind() == std::io::ErrorKind::InvalidData => (
                    None,
                    format!(
                        "Longer than {} KB, so it is not shown here.",
                        TEXT_MAX / 1024
                    ),
                ),
                Err(e) => return Err(Refused::Failed(format!("{name} could not be read: {e}"))),
            }
        };
        Ok(FileView {
            repo: self.repo.clone(),
            name: name.to_string(),
            exists,
            text,
            note,
            rev,
            at: at.to_string(),
            history,
        })
    }

    fn opened(&self) -> Result<boxfile::Dir, Refused> {
        self.open()?
            .ok_or_else(|| Refused::Missing(format!("{} has no memory files yet", self.repo)))
    }

    /// One file with its history; with `at`, the text it had at that step.
    pub fn read(&self, name: &str, at: &str) -> Result<FileView, Refused> {
        valid_file_name(name)?;
        if !at.is_empty() && !(at.len() == 40 && at.chars().all(|c| c.is_ascii_hexdigit())) {
            return Err(Refused::Bad(format!("{at:?} is not a step in a history")));
        }
        let dir = self.opened()?;
        let _lock = self.lock().map_err(Refused::Failed)?;
        // A failure to keep history does not hide the file: the listing says why none is kept.
        let _ = self.see();
        self.view(&dir, name, at)
    }

    /// What a change must have read: `base` is the file's `rev` as the caller last saw it. An
    /// empty one is a caller that says nothing, which is not a wrong claim.
    fn unchanged_since(&self, name: &str, base: &str) -> Result<(), Refused> {
        let now = self.rev(name);
        if base.is_empty() || base == now {
            return Ok(());
        }
        Err(Refused::Changed(format!(
            "{name} changed after you opened it, so nothing was written. Open it again to see \
             what it says now."
        )))
    }

    /// Replace `name`'s text with the owner's. The file must be there, or have been: a deleted
    /// file is put back this way, and a name with no history is refused, because a new memory is
    /// the engine's to write and index.
    pub fn write(&self, name: &str, text: &str, base: &str) -> Result<FileView, Refused> {
        valid_file_name(name)?;
        if text.len() as u64 > TEXT_MAX {
            return Err(Refused::Bad(format!(
                "that is longer than {} KB, the most skein writes to a memory file",
                TEXT_MAX / 1024
            )));
        }
        let dir = self.opened()?;
        let _lock = self.lock().map_err(Refused::Failed)?;
        self.see().map_err(Refused::Failed)?;
        let there = boxfile::open(&dir.path(name)).ok();
        if there.is_none() {
            if std::fs::symlink_metadata(dir.path(name)).is_ok() {
                return Err(Refused::Bad(format!(
                    "{name} is not a regular file, so skein does not write to it"
                )));
            }
            if self.rev(name).is_empty() {
                return Err(Refused::Missing(format!(
                    "{} has no memory file called {name}",
                    self.repo
                )));
            }
        }
        self.unchanged_since(name, base)?;
        // Written beside it and renamed over it, so a box reading the file never sees half of it,
        // and so a link planted at the name after the check above is replaced, not followed.
        let tmp = dir.path(format!(".skein-edit-{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let mode = there
            .as_ref()
            .map(|(_, m)| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777)
            .unwrap_or(0o644);
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .and_then(|()| std::fs::rename(&tmp, dir.path(name)));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(Refused::Failed(format!("{name} could not be written: {e}")));
        }
        let subject = if there.is_some() {
            format!("edited {name} in the cockpit")
        } else {
            format!("put {name} back in the cockpit")
        };
        self.commit(BY_OWNER, &subject).map_err(Refused::Failed)?;
        self.view(&dir, name, "")
    }

    /// Delete `name`. Its history stays, and it can be put back from it.
    pub fn delete(&self, name: &str, base: &str) -> Result<Listing, Refused> {
        valid_file_name(name)?;
        let dir = self.opened()?;
        let _lock = self.lock().map_err(Refused::Failed)?;
        self.see().map_err(Refused::Failed)?;
        if boxfile::open(&dir.path(name)).is_err() {
            return Err(Refused::Missing(format!(
                "{} has no memory file called {name}",
                self.repo
            )));
        }
        self.unchanged_since(name, base)?;
        std::fs::remove_file(dir.path(name))
            .map_err(|e| Refused::Failed(format!("{name} could not be deleted: {e}")))?;
        self.commit(BY_OWNER, &format!("deleted {name} in the cockpit"))
            .map_err(Refused::Failed)?;
        Ok(self.listing(Some(&dir), String::new()))
    }
}

/// What a memory directory looked like at a look: each entry's path under it, with its size, its
/// two times, its inode and its mode. Two equal marks are a directory git would find unchanged,
/// so git is not run for it.
#[derive(Debug, Clone, PartialEq)]
enum Mark {
    Files(Vec<(String, [i64; 7])>),
    /// More than [`ENTRIES_MAX`] entries: not compared.
    Many,
}

/// What [`Watch`] remembers of one repo between passes.
#[derive(Debug, Default)]
struct Kept {
    /// The directory as it was just before git last ran for it and succeeded.
    mark: Option<Mark>,
    /// Passes since git last ran for it while it has been waiting for one.
    waited: u32,
    /// Why its last try kept no history; empty when it did.
    failed: String,
}

/// What one [`Watch::pass`] did, by repo.
#[derive(Debug, Default, PartialEq)]
pub struct Pass {
    /// Git was run for these.
    pub looked: Vec<String>,
    /// A commit was made for these: a change from outside, or the history's beginning.
    pub recorded: Vec<String>,
    /// Something moved in these and git was not run this pass: over [`GIT_PER_PASS`], or a
    /// directory past [`ENTRIES_MAX`] between two of its runs.
    pub put_off: Vec<String>,
    /// No history is being kept for these, and why: each pass names every one, until a try works.
    pub failed: Vec<(String, String)>,
}

/// **The history taken on skein's own clock** (SKEIN-1672): the server calls [`Watch::pass`] every
/// [`LOOK_EVERY`] with every repo's [`Memory`], and what a box changed since the pass before is a
/// commit from outside, with no cockpit open.
///
/// It holds only what makes an idle pass cheap. Losing it (a server restart) costs one git run
/// per repo and loses nothing: git is what decides whether there is a commit to make.
#[derive(Debug, Default)]
pub struct Watch {
    kept: HashMap<String, Kept>,
}

impl Watch {
    /// Look at each of `memories` once. A repo with no memory directory is passed over and gets no
    /// history. A directory whose [`Mark`] has not moved since git last ran for it is left alone.
    /// Of the rest, the [`GIT_PER_PASS`] that have waited longest have git run for them, under the
    /// same lock the cockpit's own look takes, so an owner's edit is never committed as a box's.
    pub fn pass(&mut self, memories: &[Memory]) -> Pass {
        let mut pass = Pass::default();
        self.kept
            .retain(|repo, _| memories.iter().any(|m| &m.repo == repo));
        // (how long it has waited, its place in `memories`, the mark it had)
        let mut moved: Vec<(u32, usize, Mark)> = Vec::new();
        for (i, m) in memories.iter().enumerate() {
            let dir = match m.open() {
                Ok(Some(dir)) => dir,
                Ok(None) => {
                    self.kept.remove(&m.repo);
                    continue;
                }
                Err(e) => {
                    self.fail(m, e.words().to_string());
                    continue;
                }
            };
            let mark = m.mark(&dir);
            let kept = self.kept.entry(m.repo.clone()).or_default();
            let due = match (&mark, &kept.mark) {
                // Not comparable, so on a slower clock of its own.
                (Mark::Many, Some(Mark::Many)) => kept.waited + 1 >= MANY_EVERY,
                (now, Some(was)) => now != was,
                (_, None) => true,
            };
            if mark == Mark::Many && !due {
                kept.waited += 1;
                pass.put_off.push(m.repo.clone());
            } else if due || !m.begun() {
                moved.push((kept.waited, i, mark));
            }
        }
        // Longest wait first, then the order given.
        moved.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        for (n, (_, i, mark)) in moved.into_iter().enumerate() {
            let m = &memories[i];
            if n >= GIT_PER_PASS {
                if let Some(kept) = self.kept.get_mut(&m.repo) {
                    kept.waited += 1;
                }
                pass.put_off.push(m.repo.clone());
                continue;
            }
            pass.looked.push(m.repo.clone());
            let seen = m.lock().and_then(|_lock| m.see());
            match seen {
                Ok(recorded) => {
                    if recorded {
                        pass.recorded.push(m.repo.clone());
                    }
                    // The mark read before git ran: a write that landed while it ran moves the
                    // next pass's mark off this one, and is looked at then.
                    self.kept.insert(
                        m.repo.clone(),
                        Kept {
                            mark: Some(mark),
                            ..Kept::default()
                        },
                    );
                }
                Err(e) => self.fail(m, e),
            }
        }
        for m in memories {
            if let Some(kept) = self.kept.get(&m.repo).filter(|k| !k.failed.is_empty()) {
                pass.failed.push((m.repo.clone(), kept.failed.clone()));
            }
        }
        pass
    }

    /// No history for `m` this pass: it is tried again at the next, behind any repo that waited.
    fn fail(&mut self, m: &Memory, why: String) {
        let kept = self.kept.entry(m.repo.clone()).or_default();
        kept.mark = None;
        kept.waited = 0;
        kept.failed = why;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{tempdir, TempDir};

    /// A store with a memory directory holding `files`, and a history directory beside it.
    fn memory(files: &[(&str, &str)]) -> (TempDir, Memory) {
        let root = tempdir();
        let dir = root.join("store/memory");
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let m = Memory::at("web", &root.join("store"), &root.join("home"));
        (root, m)
    }

    fn names(l: &Listing) -> Vec<&str> {
        l.files.iter().map(|f| f.name.as_str()).collect()
    }

    fn told(steps: &[Step]) -> Vec<(&str, &str)> {
        steps
            .iter()
            .map(|s| (s.by.as_str(), s.change.as_str()))
            .collect()
    }

    /// **A name that could leave the directory is refused before anything is opened**, by every
    /// entry point, and a secret beside the directory is neither read, written nor deleted.
    ///
    /// Fails if `valid_file_name` stops refusing a separator or `..`, or if any of `read`, `write`
    /// and `delete` stops asking it: the secret's text comes back, changes, or goes.
    #[test]
    fn a_name_that_leaves_the_memory_directory_is_refused_and_nothing_outside_it_is_touched() {
        let (root, m) = memory(&[("note.md", "a note\n")]);
        let secret = root.join("store/secret");
        std::fs::write(&secret, "the token\n").unwrap();
        std::fs::create_dir_all(root.join("store/memory/sub")).unwrap();
        std::fs::write(root.join("store/memory/sub/inner.md"), "inner\n").unwrap();
        for name in [
            "../secret",
            "..",
            ".",
            "",
            "sub/inner.md",
            "sub/../../secret",
            "/etc/passwd",
            "a\\b",
            ".hidden",
            "-rf",
            "a..b",
            "a\nb",
        ] {
            assert!(
                matches!(m.read(name, ""), Err(Refused::Bad(_))),
                "read {name:?}: {:?}",
                m.read(name, "")
            );
            assert!(
                matches!(m.write(name, "mine", ""), Err(Refused::Bad(_))),
                "write {name:?}"
            );
            assert!(
                matches!(m.delete(name, ""), Err(Refused::Bad(_))),
                "delete {name:?}"
            );
        }
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "the token\n");
        assert_eq!(
            std::fs::read_to_string(root.join("store/memory/sub/inner.md")).unwrap(),
            "inner\n"
        );
    }

    /// **A link a box planted in the directory is not followed**: it is not listed, not read, and
    /// a write to its name is refused with the file it points at unchanged.
    ///
    /// Fails if a file is reached by a plain open of its path, which follows the link and returns
    /// the secret's text.
    #[test]
    fn a_link_planted_in_the_directory_is_not_listed_read_or_written_through() {
        let (root, m) = memory(&[("note.md", "a note\n")]);
        let secret = root.join("secret");
        std::fs::write(&secret, "the token\n").unwrap();
        std::os::unix::fs::symlink(&secret, root.join("store/memory/link.md")).unwrap();
        assert_eq!(names(&m.list().unwrap()), vec!["note.md"]);
        let read = m.read("link.md", "");
        assert!(
            !format!("{read:?}").contains("the token"),
            "the link was followed: {read:?}"
        );
        assert!(read.is_err() || read.unwrap().text.is_none());
        assert!(matches!(
            m.write("link.md", "mine", ""),
            Err(Refused::Bad(_))
        ));
        assert!(m.delete("link.md", "").is_err());
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "the token\n");
    }

    /// **git reads the directory that was opened, whatever is at its name by then** (SKEIN-2039): a
    /// box can put a link there while skein looks.
    ///
    /// What would make it fail: git given the directory by its path.
    #[test]
    fn the_history_is_of_the_directory_that_was_opened() {
        let (root, m) = memory(&[("note.md", "a note\n")]);
        m.list().unwrap();
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("other.md"), "another's\n").unwrap();
        let (mut git, _held) = m.git().unwrap();
        std::fs::rename(&m.dir, root.join("aside")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &m.dir).unwrap();
        let out = git
            .args(["ls-files", "--cached", "--others"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "note.md\n", "{out:?}");
    }

    /// **A memory directory that is itself a link is not read**, so a box cannot point the
    /// cockpit at another directory by replacing its own.
    #[test]
    fn a_memory_directory_that_is_a_link_is_refused() {
        let root = tempdir();
        std::fs::create_dir_all(root.join("elsewhere")).unwrap();
        std::fs::write(root.join("elsewhere/other.md"), "another repo's\n").unwrap();
        std::fs::create_dir_all(root.join("store")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), root.join("store/memory")).unwrap();
        let m = Memory::at("web", &root.join("store"), &root.join("home"));
        assert!(
            matches!(m.list(), Err(Refused::Failed(_))),
            "{:?}",
            m.list()
        );
        assert!(m.read("other.md", "").is_err());
    }

    /// **The whole life of a file is in its history, each step saying who it is from**: there at
    /// the start, changed in a box, edited by the owner, deleted by the owner, and put back from
    /// an earlier version.
    ///
    /// Fails if the first look does not begin the history, if a change made outside the cockpit
    /// is folded into the owner's commit that follows it, if an edit or a delete is not committed,
    /// if an edit does not land in the store's file, or if a past version's text is not the text
    /// it had.
    #[test]
    fn every_change_is_a_commit_that_says_who_made_it() {
        let (root, m) = memory(&[("MEMORY.md", "- [note](note.md)\n"), ("note.md", "one\n")]);
        let file = root.join("store/memory/note.md");
        let first = m.list().unwrap();
        assert_eq!(names(&first), vec!["MEMORY.md", "note.md"]);
        assert_eq!(first.history_note, "");
        assert!(first.files.iter().all(|f| f.indexed));

        // A box writes it, and skein sees that at the next look.
        std::fs::write(&file, "two, from a box\n").unwrap();
        let seen = m.read("note.md", "").unwrap();
        assert_eq!(seen.text.as_deref(), Some("two, from a box\n"));
        assert_eq!(
            told(&seen.history),
            vec![("outside", "changed"), ("start", "added")]
        );

        // The owner edits it: the store's file changes, and that is one more step.
        std::fs::write(&file, "three, from a box\n").unwrap();
        let stale = m.write("note.md", "mine\n", &seen.rev);
        assert!(matches!(stale, Err(Refused::Changed(_))), "{stale:?}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "three, from a box\n"
        );
        let seen = m.read("note.md", "").unwrap();
        let edited = m
            .write("note.md", "four, the owner's\n", &seen.rev)
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "four, the owner's\n"
        );
        assert_eq!(
            told(&edited.history),
            vec![
                ("owner", "changed"),
                ("outside", "changed"),
                ("outside", "changed"),
                ("start", "added")
            ]
        );
        assert_ne!(edited.rev, seen.rev);

        // A past version reads as it was.
        let was = m.read("note.md", &edited.history[2].commit).unwrap();
        assert_eq!(was.text.as_deref(), Some("two, from a box\n"));

        // Deleted: gone from the store, listed as deleted, its history intact.
        let after = m.delete("note.md", &edited.rev).unwrap();
        assert!(!file.exists());
        assert_eq!(names(&after), vec!["MEMORY.md"]);
        assert_eq!(after.deleted, vec!["note.md"]);
        let gone = m.read("note.md", "").unwrap();
        assert!(!gone.exists && gone.text.is_none());
        assert_eq!(told(&gone.history)[0], ("owner", "deleted"));

        // Put back from the history.
        let back = m.write("note.md", "two, from a box\n", &gone.rev).unwrap();
        assert!(back.exists);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "two, from a box\n");
        assert_eq!(told(&back.history)[0], ("owner", "added"));
        assert!(m.list().unwrap().deleted.is_empty());
    }

    /// **A git killed as it committed does not end the history** (SKEIN-2167): the locks it left are
    /// removed at the next look, and a lock that may still be a live git's is not.
    ///
    /// Fails if `see` stops calling `unlatch` (the read after the kill carries a note that no
    /// history is kept, and the edit is refused), or if a lock just taken is removed with the rest.
    #[test]
    fn a_git_killed_as_it_committed_does_not_end_the_history() {
        let (root, m) = memory(&[("note.md", "one\n")]);
        let file = root.join("store/memory/note.md");
        m.list().unwrap();
        let heads = std::fs::read_dir(m.history.join("refs/heads")).unwrap();
        let branch = heads.flatten().next().unwrap().path();
        let locks = [
            m.history.join("index.lock"),
            m.history.join("HEAD.lock"),
            branch.with_extension("lock"),
        ];
        let long_ago = std::time::SystemTime::now() - LOCK_LEFT * 2;
        for lock in &locks {
            let f = std::fs::File::create(lock).unwrap();
            f.set_modified(long_ago).unwrap();
        }

        std::fs::write(&file, "two, from a box\n").unwrap();
        let listed = m.list().unwrap();
        assert_eq!(listed.history_note, "");
        let seen = m.read("note.md", "").unwrap();
        assert_eq!(told(&seen.history)[0], ("outside", "changed"));
        let mine = m.write("note.md", "three, mine\n", &seen.rev).unwrap();
        assert_eq!(told(&mine.history)[0], ("owner", "changed"));

        std::fs::File::create(&locks[0]).unwrap();
        assert!(m.write("note.md", "four\n", &mine.rev).is_err());
        assert!(locks[0].exists(), "a lock just taken was removed");
    }

    /// **A name with no file and no history is not written**: a new memory is the engine's to
    /// make. And a `.gitignore` in the directory does not keep a file out of the history.
    #[test]
    fn a_new_name_is_refused_and_an_ignore_file_hides_nothing_from_the_history() {
        let (root, m) = memory(&[("note.md", "one\n")]);
        m.list().unwrap();
        assert!(matches!(
            m.write("fresh.md", "x", ""),
            Err(Refused::Missing(_))
        ));
        assert!(!root.join("store/memory/fresh.md").exists());
        std::fs::write(root.join("store/memory/.gitignore"), "*.md\n").unwrap();
        std::fs::write(root.join("store/memory/late.md"), "late\n").unwrap();
        let late = m.read("late.md", "").unwrap();
        assert_eq!(told(&late.history), vec![("outside", "added")]);
    }

    /// **The history is not kept where a box can write, and no hook is ever run for it.** A
    /// `.git` a box plants in the memory directory is not used, and a hook that did reach the
    /// history's own directory is not run either.
    ///
    /// Fails if `Memory::at` puts the history in the memory directory (the planted directory
    /// becomes the repository), or if git is run without its hooks turned off (the hook in the
    /// history's own directory leaves its mark).
    #[test]
    fn the_history_is_outside_the_store_and_no_hook_runs_for_it() {
        let (root, m) = memory(&[("note.md", "one\n")]);
        let mark = root.join("ran");
        let plant = |hooks: PathBuf| {
            std::fs::create_dir_all(&hooks).unwrap();
            for hook in ["pre-commit", "post-commit"] {
                let path = hooks.join(hook);
                crate::testutil::write_executable(
                    &path,
                    format!("#!/bin/sh\ntouch {}\n", mark.display()),
                );
            }
        };
        let planted = root.join("store/memory/.git");
        plant(planted.join("hooks"));
        m.list().unwrap();
        assert!(
            !planted.join("HEAD").exists(),
            "the history was begun in the directory a box writes"
        );
        assert!(!m.history.starts_with(root.join("store")));
        assert!(m.history.join("HEAD").is_file());
        plant(m.history.join("hooks"));
        let seen = m.read("note.md", "").unwrap();
        m.write("note.md", "two\n", &seen.rev).unwrap();
        assert!(!mark.exists(), "a hook ran");
    }

    /// Who each commit in `m`'s history is from, newest first.
    fn authors(m: &Memory) -> Vec<String> {
        let out = m.run(&["log", "--format=%an"]).unwrap();
        out.lines().map(str::to_string).collect()
    }

    /// **A box's changes are steps without the cockpit ever asking** (SKEIN-1672): two writes to
    /// one file with a pass between them are two steps from outside, and a file changed and then
    /// changed back is two steps, not none. Nothing here calls `list`, `read`, `write` or `delete`
    /// until the history is read back at the end.
    ///
    /// Fails if `Watch::pass` stops calling `see` for a directory that moved: the history has no
    /// steps, because it was never begun.
    #[test]
    fn a_pass_records_each_change_a_box_made_with_no_cockpit_looking() {
        let (root, m) = memory(&[("note.md", "one\n")]);
        let file = root.join("store/memory/note.md");
        let mut watch = Watch::default();
        let all = [m];

        let first = watch.pass(&all);
        assert_eq!(first.recorded, vec!["web"], "{first:?}");
        std::fs::write(&file, "two, from a box\n").unwrap();
        let second = watch.pass(&all);
        assert_eq!(second.recorded, vec!["web"], "{second:?}");
        std::fs::write(&file, "one\n").unwrap();
        let third = watch.pass(&all);
        assert_eq!(third.recorded, vec!["web"], "{third:?}");
        std::fs::remove_file(&file).unwrap();
        assert_eq!(watch.pass(&all).recorded, vec!["web"]);

        assert_eq!(authors(&all[0]), ["outside", "outside", "outside", "start"]);
        let seen = all[0].read("note.md", "").unwrap();
        assert_eq!(
            told(&seen.history),
            vec![
                ("outside", "deleted"),
                ("outside", "changed"),
                ("outside", "changed"),
                ("start", "added")
            ]
        );
        let was = all[0].read("note.md", &seen.history[2].commit).unwrap();
        assert_eq!(was.text.as_deref(), Some("two, from a box\n"));
    }

    /// **A pass over a directory nothing touched runs no git.** Shown by breaking the history so
    /// that any git run for it fails: the idle pass neither looks nor fails, and the pass after a
    /// file is touched does fail, which is git having been run only then.
    ///
    /// Fails if `Watch::pass` stops comparing the mark it kept: the idle pass looks, and reports
    /// the broken history.
    #[test]
    fn a_pass_runs_no_git_for_a_directory_whose_sizes_and_times_have_not_moved() {
        let (root, m) = memory(&[("note.md", "one\n"), ("other.md", "x\n")]);
        let mut watch = Watch::default();
        let all = [m];
        assert_eq!(watch.pass(&all).looked, vec!["web"]);

        // An index git cannot read: `git add` fails on it.
        std::fs::write(root.join("home/memory-history/web/index"), "not an index").unwrap();
        for _ in 0..3 {
            assert_eq!(watch.pass(&all), Pass::default());
        }

        std::fs::write(root.join("store/memory/note.md"), "two\n").unwrap();
        let after = watch.pass(&all);
        assert_eq!(after.looked, vec!["web"], "{after:?}");
        assert_eq!(after.failed.len(), 1, "{after:?}");
        assert!(after.recorded.is_empty(), "{after:?}");
        // It is tried again each pass, and said while it stands.
        let again = watch.pass(&all);
        assert_eq!(again.looked, vec!["web"]);
        assert_eq!(again.failed, after.failed);
    }

    /// **A file rewritten with the text it already had is looked at and is not a step**: its time
    /// moved, so git is asked, and git finds nothing to commit.
    ///
    /// Fails if `commit` stops asking whether anything is staged: the rewrite is a commit that
    /// changes nothing (git refuses an empty one, so the pass reports a failure instead).
    #[test]
    fn a_pass_makes_no_commit_when_what_moved_did_not_change_any_text() {
        let (root, m) = memory(&[("note.md", "one\n")]);
        let file = root.join("store/memory/note.md");
        let mut watch = Watch::default();
        let all = [m];
        watch.pass(&all);
        std::fs::write(&file, "two\n").unwrap();
        watch.pass(&all);

        std::fs::write(&file, "two\n").unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let pass = watch.pass(&all);
        assert_eq!(pass.looked, vec!["web"], "{pass:?}");
        assert!(
            pass.recorded.is_empty() && pass.failed.is_empty(),
            "{pass:?}"
        );
        assert_eq!(authors(&all[0]), ["outside", "start"]);
        // And the mark was kept, so the next pass is idle again.
        assert_eq!(watch.pass(&all), Pass::default());
    }

    /// **The owner's edit stays the owner's.** A pass before it commits what a box did as from
    /// outside, the edit is its own commit by the owner, and the pass after it finds the file
    /// moved, asks git, and adds nothing: the edit is not said twice or said to be a box's.
    ///
    /// Fails if `write` stops committing as the owner (the pass after it commits the edit as from
    /// outside), or if a pass commits under another name.
    #[test]
    fn a_pass_leaves_the_owners_edit_as_the_owners_and_a_boxes_as_from_outside() {
        let (root, m) = memory(&[("note.md", "one\n")]);
        let file = root.join("store/memory/note.md");
        let mut watch = Watch::default();
        let all = [m];
        watch.pass(&all);
        std::fs::write(&file, "two, from a box\n").unwrap();
        watch.pass(&all);

        let seen = all[0].read("note.md", "").unwrap();
        all[0]
            .write("note.md", "three, the owner's\n", &seen.rev)
            .unwrap();
        let pass = watch.pass(&all);
        assert_eq!(pass.looked, vec!["web"], "{pass:?}");
        assert!(pass.recorded.is_empty(), "{pass:?}");
        assert_eq!(authors(&all[0]), ["owner", "outside", "start"]);
    }

    /// **One pass runs git for at most [`GIT_PER_PASS`] repos, and none waits for ever**: with two
    /// more than that all changed at once, the first pass takes the first [`GIT_PER_PASS`] and
    /// puts two off, and the second pass takes those two first although every repo changed again.
    ///
    /// Fails if the limit goes (the first pass looks at all of them), or if the repos that waited
    /// stop going first (the second pass puts the same two off again).
    #[test]
    fn a_pass_runs_git_for_a_bounded_number_of_repos_and_the_ones_put_off_go_first() {
        let root = tempdir();
        let ids: Vec<String> = (0..GIT_PER_PASS + 2).map(|i| format!("r{i}")).collect();
        let all: Vec<Memory> = ids
            .iter()
            .map(|id| {
                let store = root.join("stores").join(id);
                std::fs::create_dir_all(store.join("memory")).unwrap();
                std::fs::write(store.join("memory/note.md"), "one\n").unwrap();
                Memory::at(id, &store, &root.join("home"))
            })
            .collect();
        let mut watch = Watch::default();

        let first = watch.pass(&all);
        assert_eq!(first.looked, ids[..GIT_PER_PASS]);
        assert_eq!(first.put_off, ids[GIT_PER_PASS..]);

        for id in &ids {
            std::fs::write(root.join("stores").join(id).join("memory/note.md"), "two\n").unwrap();
        }
        let second = watch.pass(&all);
        assert_eq!(second.looked.len(), GIT_PER_PASS);
        assert_eq!(second.looked[..2], ids[GIT_PER_PASS..]);
        assert_eq!(second.put_off, ids[2..GIT_PER_PASS]);
        let third = watch.pass(&all);
        assert_eq!(third.looked, ids[2..GIT_PER_PASS]);
        assert!(third.put_off.is_empty(), "{third:?}");
        assert_eq!(watch.pass(&all), Pass::default());
    }

    /// **A directory with more entries than [`ENTRIES_MAX`] is not read entry by entry at every
    /// pass**: its history is begun, then git is run for it once in [`MANY_EVERY`] passes, and a
    /// change made meanwhile is recorded at that run.
    ///
    /// Fails if `mark` stops stopping at [`ENTRIES_MAX`]: the pass after the change looks at once.
    #[test]
    fn a_directory_too_full_to_compare_is_looked_at_on_a_slower_clock() {
        let (root, m) = memory(&[]);
        let dir = root.join("store/memory");
        for i in 0..=ENTRIES_MAX {
            std::fs::write(dir.join(format!("n{i}.md")), "").unwrap();
        }
        let mut watch = Watch::default();
        let all = [m];
        assert_eq!(watch.pass(&all).recorded, vec!["web"]);

        std::fs::write(dir.join("n0.md"), "changed\n").unwrap();
        for n in 1..MANY_EVERY {
            let pass = watch.pass(&all);
            assert!(pass.looked.is_empty(), "pass {n}: {:?}", pass.looked);
            assert_eq!(pass.put_off, vec!["web"], "pass {n}");
        }
        let due = watch.pass(&all);
        assert_eq!(due.recorded, vec!["web"], "{:?}", due.failed);
        assert_eq!(authors(&all[0]), ["outside", "start"]);
    }

    /// **A repo with no memory directory gets no history**, and one whose directory is a link is
    /// reported and not followed.
    ///
    /// Fails if `Watch::pass` begins a history without a directory (the history directory
    /// appears), or opens the directory by following a link (the linked files are committed).
    #[test]
    fn a_pass_begins_no_history_without_a_memory_directory_and_follows_no_link_to_one() {
        let root = tempdir();
        std::fs::create_dir_all(root.join("stores/none")).unwrap();
        std::fs::create_dir_all(root.join("elsewhere")).unwrap();
        std::fs::write(root.join("elsewhere/secret.md"), "secret\n").unwrap();
        std::fs::create_dir_all(root.join("stores/linked")).unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere"), root.join("stores/linked/memory"))
            .unwrap();
        let all = [
            Memory::at("none", &root.join("stores/none"), &root.join("home")),
            Memory::at("linked", &root.join("stores/linked"), &root.join("home")),
        ];
        let mut watch = Watch::default();
        let pass = watch.pass(&all);
        assert!(
            pass.looked.is_empty() && pass.recorded.is_empty(),
            "{pass:?}"
        );
        assert_eq!(pass.failed.len(), 1, "{pass:?}");
        assert_eq!(pass.failed[0].0, "linked");
        assert!(!root.join("home/memory-history").exists());
    }
}

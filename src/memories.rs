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
//! **A change is committed when skein sees it**, and skein looks whenever the cockpit lists the
//! files or opens, edits or deletes one. So an edit made here is its own commit, by the owner, and
//! everything that changed outside the cockpit since the last look is one commit before it, said
//! to be from outside: a box's agent, or a person at a shell. Two changes a box made to one file
//! between two looks are one step in its history, not two.
//!
//! **The directory is a box's to write, so it is read the way `boxfile` reads**: opened once
//! without following a link, and each file reached through that open directory, as a regular file
//! and nothing else. A name is one path component ([`valid_file_name`]).

use crate::boxfile;
use serde::Serialize;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The most of one memory file shown or accepted as text.
pub const TEXT_MAX: u64 = 256 * 1024;

/// The index the engine keeps beside its notes.
const INDEX: &str = "MEMORY.md";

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
        Memory::at(repo, Path::new(store), &crate::config::skein_home())
    }

    /// The same, with skein's home named: the files under the store, the history under the home
    /// and never under the store, which a box can write.
    fn at(repo: &str, store: &Path, home: &Path) -> Memory {
        Memory {
            repo: repo.to_string(),
            dir: store.join("memory"),
            history: home.join("memory-history").join(repo),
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

    fn git(&self) -> Command {
        let mut c = Command::new("git");
        c.arg(format!("--git-dir={}", self.history.display()))
            .arg(format!("--work-tree={}", self.dir.display()))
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
            .current_dir(&self.dir);
        c
    }

    /// Run one git command and return what it printed.
    fn run(&self, args: &[&str]) -> Result<String, String> {
        let out = self
            .git()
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
    fn lock(&self) -> Result<std::fs::File, String> {
        use fs2::FileExt;
        let parent = self.history.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        let path = parent.join(".lock");
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| format!("opening {}: {e}", path.display()))?;
        f.lock_exclusive()
            .map_err(|e| format!("locking {}: {e}", path.display()))?;
        Ok(f)
    }

    /// Commit whatever is in the directory and not yet in the history, as `by`. Answers whether
    /// there was anything.
    fn commit(&self, by: &str, subject: &str) -> Result<bool, String> {
        // Forced, so a `.gitignore` written into the directory cannot keep a file out of it.
        self.run(&["add", "--all", "--force", "--", "."])?;
        let clean = self
            .git()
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

    /// Bring the history level with the directory: begin it if it has not begun, then commit what
    /// changed outside the cockpit since the last look.
    fn see(&self) -> Result<(), String> {
        if !self.history.join("HEAD").is_file() {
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
            return Ok(());
        }
        self.commit(BY_OUTSIDE, "changed outside the cockpit")?;
        Ok(())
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
                std::fs::write(&path, format!("#!/bin/sh\ntouch {}\n", mark.display())).unwrap();
                std::fs::set_permissions(
                    &path,
                    std::os::unix::fs::PermissionsExt::from_mode(0o755),
                )
                .unwrap();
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
}

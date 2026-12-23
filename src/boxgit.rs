//! git run outside the boxes on a repository a box can write.
//!
//! git obeys the repository it is run in: its config names programs (`core.fsmonitor`, filters,
//! hooks, a remote's helper), its config can include another file, `commondir` can put its config,
//! refs and objects in another repository, and any directory in it can be a link. Some of the names
//! are the box's to choose, so no list of `-c` covers them. So git runs here in a namespace that
//! holds the system directories and the one directory the box could write anyway, with no network
//! and none of the caller's environment: whatever that repository says, there is nothing else to
//! read, write or run.
//!
//! `fleet::clean` asks what a checkout ignores through it, `volume` the same for a move, `repos`
//! fetches from the copy a repo's boxes push to, and a clone into a box that is running is made in
//! it. A checkout's git config is changed without running git in the checkout at all
//! ([`edit_config`], put back through [`crate::boxfile::Beneath`]).

use crate::boxfile::{between, Beneath};
use crate::util::sh_quote;
use std::ffi::OsString;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where the git binary is mounted: a path no box has, so `PATH` decides nothing.
const GIT: &str = "/.skein-git";

/// The git binary to mount: the first on `PATH`, or the one a box's wrapper script names.
fn real_git() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let found = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|candidate| candidate.is_file())?;
    let mut head = [0u8; 512];
    let read = fs::File::open(&found).ok()?.read(&mut head).ok()?;
    if !head[..read].starts_with(b"#!") {
        return found.canonicalize().ok();
    }
    String::from_utf8_lossy(&head[..read])
        .lines()
        .find_map(|line| line.strip_prefix("skein_git="))
        .map(|named| PathBuf::from(named.trim()))
        .filter(|named| named.is_file())
}

/// What a namespace holds besides the system directories: directories to read, and to write.
#[derive(Default)]
pub(crate) struct Holds<'a> {
    pub read: &'a [&'a Path],
    pub write: &'a [&'a Path],
}

/// bwrap's arguments for a namespace that holds `holds` and nothing else of the machine's, up to
/// and including the `--` before the program.
fn namespace(git: Option<&Path>, holds: &Holds, at: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["--unshare-all", "--die-with-parent", "--clearenv"]
        .iter()
        .map(Into::into)
        .collect();
    for (name, value) in [
        ("PATH", "/usr/bin:/bin"),
        ("HOME", "/nonexistent"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_OPTIONAL_LOCKS", "0"),
        ("GIT_NO_LAZY_FETCH", "1"),
    ] {
        args.extend(["--setenv".into(), name.into(), value.into()]);
    }
    args.extend(["--ro-bind", "/usr", "/usr", "--dev", "/dev"].map(Into::into));
    for top in ["/bin", "/sbin", "/lib", "/lib32", "/lib64"] {
        let Ok(meta) = fs::symlink_metadata(top) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            if let Ok(target) = fs::read_link(top) {
                args.extend(["--symlink".into(), target.into(), top.into()]);
            }
        } else {
            args.extend(["--ro-bind".into(), top.into(), top.into()]);
        }
    }
    if let Some(git) = git {
        args.extend(["--ro-bind".into(), git.into(), GIT.into()]);
    }
    for (how, dirs) in [("--ro-bind", holds.read), ("--bind", holds.write)] {
        for dir in dirs {
            args.extend([how.into(), dir.into(), dir.into()]);
        }
    }
    args.extend(["--chdir".into(), at.into(), "--".into()]);
    args
}

/// git's own first arguments, whatever it is asked: no fsmonitor and no hook, and a repository is
/// not refused for who owns it. Inside the namespace these are for the answer, not the boundary.
const SETTINGS: [&str; 6] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "safe.directory=*",
];

/// git to be asked something about the checkout `at`, in a namespace holding only `dir`, read-only.
/// `at` is `dir` or below it, and `dir` is one no box can put a link in place of. The checkout is
/// its own work tree, wherever its config says that is.
pub(crate) fn reading(dir: &Path, at: &Path) -> Result<Command, String> {
    let git = real_git().ok_or("no git binary was found")?;
    let holds = Holds {
        read: &[dir],
        ..Holds::default()
    };
    let mut command = Command::new("bwrap");
    command
        .arg("--new-session")
        .args(namespace(Some(&git), &holds, at))
        .arg(GIT)
        .args(SETTINGS)
        .arg("--work-tree")
        .arg(at)
        .stdin(Stdio::null());
    Ok(command)
}

/// The far side of a fetch or a push over git's own transport, as the words its `--upload-pack` or
/// `--receive-pack` takes: `service` run on the repository `dir` in a namespace holding only it,
/// `settings` given to git first. git adds the repository's path after them.
pub(crate) fn far_side(dir: &Path, service: &str, settings: &[&str], write: bool) -> String {
    let git = real_git().unwrap_or_else(|| PathBuf::from("/usr/bin/git"));
    let dirs = [dir];
    let holds = match write {
        true => Holds {
            write: &dirs,
            ..Holds::default()
        },
        false => Holds {
            read: &dirs,
            ..Holds::default()
        },
    };
    let args = namespace(Some(&git), &holds, Path::new("/"));
    std::iter::once("bwrap".into())
        .chain(args.iter().map(|a| a.to_string_lossy()))
        .chain([GIT.into()])
        .chain(SETTINGS.iter().chain(settings).map(|s| (*s).into()))
        .chain([service.into()])
        .map(|word: std::borrow::Cow<str>| match plain_word(&word) {
            true => word.into_owned(),
            false => sh_quote(&word),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a shell reads `word` as itself with no quotes.
fn plain_word(word: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-=:,+".contains(c);
    !word.is_empty() && word.chars().all(plain)
}

/// `script` run by `sh` in a namespace holding only `holds`, as a script to run in its place.
pub(crate) fn confined_script(script: &str, holds: &Holds) -> String {
    let args = namespace(None, holds, Path::new("/"));
    let words = args.iter().map(|a| sh_quote(&a.to_string_lossy()));
    let words: Vec<String> = words.collect();
    format!("bwrap {} sh -c {}", words.join(" "), sh_quote(script))
}

/// A box's checkout's git config, from the box's own directory.
pub(crate) const CHECKOUT_CONFIG: &str = "tree/.git/config";

/// Rewrite the git config `file` under `from` with `how`, which answers the new text and how many
/// values it changed; that count is the answer. With `apply` false, or nothing changed, nothing is
/// written. A box can write its own checkout, so every directory on the way is held open and the
/// file is read and put in place from there ([`Beneath`]); one that is not there, or is a link or
/// behind one, is passed over.
pub(crate) fn rewrite_config(
    from: &Path,
    file: &str,
    apply: bool,
    mut how: impl FnMut(&str) -> (String, usize),
) -> Result<usize, String> {
    let parts: Vec<&str> = file.split('/').collect();
    let Ok(root) = Beneath::root(from) else {
        return Ok(0);
    };
    let Ok((dir, name)) = root.parent_of(&parts, false) else {
        return Ok(0);
    };
    let plain = |st: libc::stat| st.st_mode & libc::S_IFMT == libc::S_IFREG;
    if !dir.stat(name).is_ok_and(plain) {
        return Ok(0);
    }
    let shown = from.join(file);
    let failed = |did: &str, e: std::io::Error| format!("{did} {}: {e}", shown.display());
    between("reading", &shown);
    let read = dir.read(name, 16 << 20).map_err(|e| failed("reading", e))?;
    let Some((text, _)) = read else {
        return Ok(0);
    };
    let text = String::from_utf8(text)
        .map_err(|e| failed("reading", std::io::Error::other(e.to_string())))?;
    let (new, count) = how(&text);
    if count > 0 && apply {
        between("writing", &shown);
        (dir.rewrite(name, new.as_bytes())).map_err(|e| failed("rewriting", e))?;
    }
    Ok(count)
}

/// One git config, being edited by git in a copy of its own.
pub(crate) struct Config {
    dir: PathBuf,
}

impl Config {
    fn run(&self, words: &[&str]) -> Option<std::process::Output> {
        // From its own directory, below which no repository is looked for: the file named is all
        // that is read or written.
        let mut command = Command::new("git");
        command
            .args(["config", "--file", "config", "--no-includes"])
            .args(words)
            .current_dir(&self.dir)
            .env("GIT_CEILING_DIRECTORIES", "/")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env_remove("GIT_DIR")
            .stdin(Stdio::null());
        crate::util::bounded_output(&mut command, "git", std::time::Duration::from_secs(20)).ok()
    }

    /// What `git config` prints for `words`, trimmed; empty when there is no such value.
    pub(crate) fn get(&self, words: &[&str]) -> String {
        let out = self.run(words).filter(|out| out.status.success());
        out.map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .unwrap_or_default()
    }

    /// Whether `git config` made the change `words` ask for.
    pub(crate) fn set(&self, words: &[&str]) -> bool {
        self.run(words).is_some_and(|out| out.status.success())
    }
}

/// `text`, a git config, as `how` leaves it, edited by git itself in a private copy: no repository
/// is run in, and no file the config includes is read. `None` when `how` answers false, or the copy
/// could not be made or read back.
pub(crate) fn edit_config(text: &str, how: impl FnOnce(&Config) -> bool) -> Option<String> {
    use std::os::unix::fs::DirBuilderExt as _;
    let name = format!("skein-gitconfig-{:016x}", crate::util::unguessable());
    let dir = std::env::temp_dir().join(name);
    // Made, never adopted: something already at the name is a refusal.
    fs::DirBuilder::new().mode(0o700).create(&dir).ok()?;
    let config = Config { dir };
    // state-paths: a copy in a directory made for this edit, not one of the home's
    let file = config.dir.join("config");
    let edited = fs::write(&file, text)
        .is_ok()
        .then(|| how(&config))
        .filter(|changed| *changed)
        .and_then(|_| fs::read_to_string(&file).ok());
    let _ = fs::remove_dir_all(&config.dir);
    edited
}

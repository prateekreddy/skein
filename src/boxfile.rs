//! Reading what a box wrote, without letting the box choose what is read.
//!
//! skein-server runs as the same user as every box and reads files boxes write: the shared store's
//! mail, each box's own reports (`crate::reports`) and each box's
//! `claude-projects/`, which the box has bound read-write. A plain `open` there follows whatever the box put at the
//! path. A link to a credential file hands its contents to whoever can read the result, a FIFO
//! parks the reading thread until somebody writes to it, and a link to `/dev/zero` reads until
//! the process runs out of memory.
//!
//! So everything here opens with `O_NOFOLLOW | O_NONBLOCK`, checks the open file (not the path)
//! is a regular file, and reads no more than its caller's cap. `O_NONBLOCK` is what makes a FIFO
//! open return at once rather than wait for a writer; on a regular file it changes nothing.
//! `O_NOFOLLOW` covers only the last component, so a directory a box can replace is opened once as
//! a [`Dir`], and the files under it are reached through that open directory rather than by name
//! again.
//!
//! The flags come from `libc`, not from hand-written numbers: `O_NOFOLLOW` differs between
//! architectures (see `secret::create_private`).

mod beneath;
#[cfg(test)]
pub(crate) use beneath::swap;
pub(crate) use beneath::{between, Beneath};

use std::ffi::OsStr;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::{Component, Path, PathBuf};

/// The cap for a hook's JSON signal (a box's reports, `boot/`). They are a few
/// hundred bytes; a megabyte is room for any real one and nothing a poll should ever hold.
pub const SIGNAL_CAP: u64 = 1 << 20;

/// Open `path` for reading if, and only if, it is a regular file and not a symbolic link.
///
/// The check is on the open descriptor, so what was checked is what will be read.
pub fn open(path: &Path) -> io::Result<(File, Metadata)> {
    #[cfg(test)]
    if let Some(errno) = FAILS.with(|f| f.borrow_mut().remove(path.file_name().unwrap_or_default()))
    {
        return Err(io::Error::from_raw_os_error(errno));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a regular file", path.display()),
        ));
    }
    Ok((file, meta))
}

#[cfg(test)]
thread_local! {
    /// The error the next [`open`] of a file by this name gives, on this thread, for a test of what
    /// is made of an error that passes.
    pub(crate) static FAILS: std::cell::RefCell<std::collections::HashMap<std::ffi::OsString, i32>> =
        std::cell::RefCell::default();
}

/// `file`, given back only if what was opened is `root` or under it, by where it is and not by the
/// path it was opened at: a box can swap a directory on that path for a link after it was looked
/// at. `root` is a directory the box cannot replace.
pub fn inside(root: &Path, file: File) -> io::Result<File> {
    match opened_at(&file)?.starts_with(root.canonicalize()?) {
        true => Ok(file),
        false => Err(io::Error::other(
            "it is outside the directory it was to be in",
        )),
    }
}

/// Where the open `file` is.
#[cfg(target_os = "linux")]
fn opened_at(file: &File) -> io::Result<PathBuf> {
    std::fs::read_link(by_descriptor(file))
}
#[cfg(not(target_os = "linux"))]
fn opened_at(file: &File) -> io::Result<PathBuf> {
    Ok(by_descriptor(file))
}

/// A path to what `file` holds open, whatever is at the path it was opened by.
#[cfg(target_os = "linux")]
pub(crate) fn by_descriptor(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}
/// Where `file` is now. macOS has no path through a descriptor, and no box runs beside skein there.
#[cfg(not(target_os = "linux"))]
pub(crate) fn by_descriptor(file: &File) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    let mut path = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes at most PATH_MAX bytes, NUL included, which is what `path` holds.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) } < 0 {
        return PathBuf::new();
    }
    path.truncate(path.iter().position(|b| *b == 0).unwrap_or(0));
    PathBuf::from(OsStr::from_bytes(&path))
}

/// The bytes of the regular file at `path`, refused when there are more than `cap` of them.
pub fn read(path: &Path, cap: u64) -> io::Result<Vec<u8>> {
    let (file, meta) = open(path)?;
    let too_big = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is larger than {cap} bytes", path.display()),
        )
    };
    if meta.len() > cap {
        return Err(too_big());
    }
    // Bounded again while reading, because a file the box is still appending to can grow past the
    // length it had a moment ago.
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(too_big());
    }
    Ok(bytes)
}

/// [`read`], as UTF-8 text. Invalid UTF-8 is an error, as it is for `fs::read_to_string`.
pub fn read_text(path: &Path, cap: u64) -> io::Result<String> {
    String::from_utf8(read(path, cap)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// A directory a box can write, held open so that it cannot be swapped for a link while it is used.
///
/// Opened with `O_NOFOLLOW`, so a link at the path is refused. Names under it are resolved through
/// `/proc/self/fd/<fd>/<name>`, which the kernel looks up in the directory this descriptor holds,
/// whatever is at the original path by then.
pub struct Dir {
    file: File,
}

impl Dir {
    /// Open the directory at `path`, refusing a symbolic link or anything that is not a directory.
    pub fn open(path: &Path) -> io::Result<Dir> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
            .open(path)?;
        Ok(Dir { file })
    }

    /// The path that reaches `name` inside this open directory, or the directory itself when
    /// `name` is empty. Pass it to [`open`] or [`read`] for a file, or to [`Dir::open`] for a
    /// directory below this one.
    pub fn path(&self, name: impl AsRef<OsStr>) -> PathBuf {
        by_descriptor(&self.file).join(name.as_ref())
    }
}

/// The cap for one file in a box's drop-box (`substrate`, `gitgate`, `asks`, `jobs`): a request
/// is one small JSON object, and the largest a real one gets is an ask at the 2048-byte cap
/// `asks::MAX_BYTES` sets on its text. 64 KiB is room for any of them and nothing a poll should
/// hold.
pub const DROP_BOX_CAP: u64 = 64 << 10;

/// Every `*.json` file directly in the box's drop-box `dir`, as `(name, text)`. A file that is a
/// link, a FIFO, a device, over `cap`, or gone by the time it is opened is not read. A name
/// starting with a dot is left out, the way a shell glob leaves out the writer's `.tmp.XXXXXX`.
///
/// **This is the listing and the read in one**, because the box writes this directory and
/// skein-server can read what no box may. A listing that checks a path and a read that opens it
/// again let the box swap the file for a link in between (SKEIN-1406). Here a name is only ever
/// opened once, with [`open`]'s flags, and what was opened is what is read, through the directory
/// held as a [`Dir`].
///
/// What was listed and not read is told apart by why (SKEIN-2142), so a caller that answers the box
/// refuses only what will never read.
pub fn drop_box_dir(dir: &Path, cap: u64) -> DropBox {
    let mut found = DropBox::default();
    let names = match Dir::open(dir).and_then(|held| Ok((names(&held)?, held))) {
        Ok(names) => names,
        Err(e) if never_reads(&e) || e.kind() == io::ErrorKind::NotFound => return found,
        Err(e) => {
            found.passing.push(format!("{}: {e}", dir.display()));
            return found;
        }
    };
    let (names, held) = names;
    for name in names {
        if !name.ends_with(".json") || name == ".json" {
            continue;
        }
        match read_text(&held.path(&name), cap) {
            Ok(text) => found.read.push((name, text)),
            Err(e) if never_reads(&e) => found.refused.push(name),
            // Gone since it was listed, so there is nothing to read or to refuse.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => found.passing.push(format!("{name}: {e}")),
        }
    }
    found
}

/// What [`drop_box_dir`] found.
#[derive(Debug, Default, PartialEq)]
pub struct DropBox {
    /// Each file read, as `(name, text)`.
    pub read: Vec<(String, String)>,
    /// The names of those that never will be: a link, a FIFO, over the cap, not UTF-8, or one its
    /// mode keeps from skein.
    pub refused: Vec<String>,
    /// What could not be read this time, each with the error: skein had no descriptor left, or the
    /// disk failed. The next look may read it.
    pub passing: Vec<String>,
}

/// Whether `e` is about what is at the path, which reading again does not change, rather than about
/// the moment it was read in.
fn never_reads(e: &io::Error) -> bool {
    match e.raw_os_error() {
        None => true,
        Some(n) => [
            libc::ELOOP,
            libc::ENOTDIR,
            libc::ENXIO,
            libc::ENODEV,
            libc::EACCES,
            libc::EPERM,
        ]
        .contains(&n),
    }
}

/// The bytes of the file `name` in the drop-box directory `dir`, for a caller that needs one file
/// rather than all of them: the directory is opened as a [`Dir`] and the file read through it, by
/// [`read_text`].
pub fn read_in(dir: &Path, name: &str, cap: u64) -> io::Result<String> {
    read_text(&Dir::open(dir)?.path(name), cap)
}

/// The names of files in `dir` a listing considers: UTF-8, not starting with a dot. Only names:
/// nothing here is opened, and what each one is is decided by opening it, with [`read_text`].
fn names(dir: &Dir) -> io::Result<Vec<String>> {
    let entries = std::fs::read_dir(dir.path(""))?.collect::<io::Result<Vec<_>>>()?;
    let mut out: Vec<String> = entries
        .into_iter()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    out.sort();
    Ok(out)
}

/// Where skein reads a path box `box_dir` spells `seen`: its own spelling under the box's
/// directory, which the box sees at the same path; `/var/tmp`, the box's `vartmp`; and its HOME,
/// the box's `home`. `None` for anything else, or a path with `.` or `..` in it.
pub(crate) fn fleet_path(box_dir: &Path, home: Option<&str>, seen: &str) -> Option<PathBuf> {
    let p = Path::new(seen);
    if !p.is_absolute()
        || p.components()
            .any(|c| !matches!(c, Component::RootDir | Component::Normal(_)))
    {
        return None;
    }
    if p.starts_with(box_dir) {
        return Some(p.to_path_buf());
    }
    if let Ok(rest) = p.strip_prefix("/var/tmp") {
        return Some(box_dir.join("vartmp").join(rest));
    }
    let home = home.filter(|h| h.starts_with('/') && *h != "/")?;
    p.strip_prefix(home)
        .ok()
        .map(|rest| box_dir.join("home").join(rest))
}

/// Make a FIFO at `path`, for a test that plants one where a box could.
#[cfg(test)]
pub(crate) fn plant_fifo(path: &Path) {
    let made = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "mkfifo {}", path.display());
}

/// Run `read` on a thread and wait at most five seconds for it, so a reader that blocks on the FIFO
/// at `fifo` fails the test rather than hanging the suite. On a timeout the FIFO is opened for
/// writing, which releases the blocked reader, and the test panics with `what`.
#[cfg(test)]
pub(crate) fn within<T: Send + 'static>(
    fifo: &Path,
    what: &str,
    read: impl FnOnce() -> T + Send + 'static,
) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(read());
    });
    match rx.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(answer) => answer,
        Err(_) => {
            let _ = OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(fifo);
            panic!("{what} waited on a FIFO instead of refusing it");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::tempdir;
    use std::fs;

    /// **A file rewritten whole keeps its mode, and is a new file under the old one's name**, so a
    /// stop part way leaves the old one; its directory keeps its modified time. What would make it
    /// fail: writing in place (the same inode), taking the umask's mode (a config others may not
    /// read becomes readable to them), or leaving the directory dated by the rename.
    #[test]
    fn a_rewrite_replaces_the_file_whole_and_keeps_its_mode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempdir();
        let path = dir.join("config");
        fs::write(&path, "before").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let was = fs::metadata(&path).unwrap();
        // Held open, so its inode is not given to the new file.
        let _held = fs::File::open(&path).unwrap();
        let dated = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let folder: &Path = dir.as_ref();
        let beneath = Beneath::root(folder).unwrap();
        let folder = fs::File::open(folder).unwrap();
        folder.set_modified(dated).unwrap();
        beneath.rewrite("config", b"after").unwrap();
        assert_eq!(folder.metadata().unwrap().modified().unwrap(), dated);
        let now = fs::metadata(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "after");
        assert_eq!(now.permissions().mode() & 0o7777, 0o600);
        assert_ne!(now.ino(), was.ino());
        assert!(beneath.rewrite("none", b"x").is_err());
    }

    // Fails if `O_NOFOLLOW` is dropped: the link is followed and the target's bytes come back.
    #[test]
    fn a_link_is_refused_even_to_a_file_the_reader_could_read() {
        let dir = tempdir();
        fs::write(dir.join("credential"), "skein-test-not-a-secret").unwrap();
        std::os::unix::fs::symlink(dir.join("credential"), dir.join("a.jsonl")).unwrap();
        assert!(
            read(&dir.join("a.jsonl"), SIGNAL_CAP).is_err(),
            "a link the box planted was followed"
        );
        assert_eq!(
            read_text(&dir.join("credential"), SIGNAL_CAP).unwrap(),
            "skein-test-not-a-secret",
            "the control: the same file read by its own path"
        );
    }

    // Fails if `O_NONBLOCK` is dropped: opening a FIFO with no writer waits for one, so the reader
    // never answers. The wait is on a thread with its own deadline so a regression fails here
    // rather than hanging the suite, and the FIFO is opened for writing afterwards to release it.
    #[test]
    fn a_fifo_is_refused_at_once_rather_than_waited_on() {
        let dir = tempdir();
        let fifo = dir.join("status.json");
        plant_fifo(&fifo);
        let at = fifo.clone();
        let answer = within(&fifo, "reading a FIFO", move || {
            read(&at, SIGNAL_CAP).map(|b| b.len())
        });
        assert!(answer.is_err(), "a FIFO was read as a file: {answer:?}");
    }

    // Fails if the regular-file check on the open descriptor is dropped: `/dev/null` opens fine
    // and reads as an empty file.
    #[test]
    fn a_device_is_refused() {
        assert!(read(Path::new("/dev/null"), SIGNAL_CAP).is_err());
    }

    // Fails if the cap is not applied: the file is one byte over it and would be returned whole.
    #[test]
    fn a_file_over_the_cap_is_refused_and_one_at_it_is_read() {
        let dir = tempdir();
        fs::write(dir.join("at"), vec![b'x'; 64]).unwrap();
        fs::write(dir.join("over"), vec![b'x'; 65]).unwrap();
        assert_eq!(read(&dir.join("at"), 64).unwrap().len(), 64);
        assert!(read(&dir.join("over"), 64).is_err());
    }

    // A directory opened as a `Dir` stays the one that was opened. Fails if `Dir::path` resolves
    // by the original path instead: after the swap that path is a link to `elsewhere`, and the read
    // would return its file. Also fails if `Dir::open` follows a link.
    #[test]
    fn a_directory_swapped_for_a_link_after_it_was_opened_is_not_followed() {
        let dir = tempdir();
        let projects = dir.join("slug");
        let elsewhere = dir.join("elsewhere");
        fs::create_dir_all(&projects).unwrap();
        fs::create_dir_all(&elsewhere).unwrap();
        fs::write(projects.join("a.jsonl"), "the box's own").unwrap();
        fs::write(elsewhere.join("a.jsonl"), "somewhere else").unwrap();

        let held = Dir::open(&projects).unwrap();
        fs::rename(&projects, dir.join("moved")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &projects).unwrap();

        assert_eq!(
            read_text(&held.path("a.jsonl"), SIGNAL_CAP).unwrap(),
            "the box's own"
        );
        assert!(
            Dir::open(&projects).is_err(),
            "a link at a directory's path was opened as the directory"
        );
    }

    /// **A path the box spells under `/var/tmp` or its HOME is read in the box's own directory**,
    /// where `skein_lane` makes its worktrees (`/var/tmp/skein-lanes`). Fails if those spellings
    /// are read at the sandbox's own `/var/tmp` or HOME, or a `..` is let through.
    #[test]
    fn a_boxs_own_spellings_are_read_in_its_directory() {
        let b = Path::new("/fleet/web-a");
        let home = Some("/home/agent");
        assert_eq!(
            fleet_path(b, home, "/var/tmp/skein-lanes/pay"),
            Some(PathBuf::from("/fleet/web-a/vartmp/skein-lanes/pay"))
        );
        assert_eq!(
            fleet_path(b, home, "/home/agent/wt"),
            Some(b.join("home").join("wt"))
        );
        assert_eq!(
            fleet_path(b, home, "/fleet/web-a/tree/.worktrees/x"),
            Some(PathBuf::from("/fleet/web-a/tree/.worktrees/x"))
        );
        assert_eq!(fleet_path(b, home, "/fleet/web-a/../api-a/tree"), None);
        assert_eq!(fleet_path(b, home, "/fleet/api-a/tree"), None);
        assert_eq!(fleet_path(b, None, "/home/agent/wt"), None);
    }

    // ─────────────── a box's drop-box (SKEIN-1406) ───────────────

    /// The drop-box of `web-main`, and a file outside it that holds a
    /// valid record, standing for what skein-server can read and no box may.
    fn one_box() -> (crate::testutil::TempDir, PathBuf, PathBuf) {
        let dir = tempdir();
        let root = dir.join("web-main");
        fs::create_dir_all(&root).unwrap();
        let secret = dir.join("private.json");
        fs::write(
            &secret,
            r#"{"id":"planted","why":"skein-test-not-a-secret"}"#,
        )
        .unwrap();
        (dir, root, secret)
    }

    fn listed(dir: &Path) -> Vec<String> {
        let read = drop_box_dir(dir, DROP_BOX_CAP).read;
        read.into_iter().map(|(name, _)| name).collect()
    }

    // Fails if a name that is not a request's is listed, or one that is is left out.
    #[test]
    fn a_drop_box_lists_the_boxs_own_json_files_and_nothing_else() {
        let (_dir, root, _) = one_box();
        fs::write(root.join("a.json"), "{}").unwrap();
        fs::write(root.join(".tmp.abc123"), "{}").unwrap();
        fs::write(root.join(".hidden.json"), "{}").unwrap();
        fs::write(root.join("notes.txt"), "{}").unwrap();
        assert_eq!(listed(&root), vec!["a.json"]);
    }

    // Fails if `O_NOFOLLOW` is dropped from `open`: the link is followed and the record it names
    // is listed as the box's own.
    #[test]
    fn a_link_in_a_drop_box_is_never_read() {
        let (_dir, root, secret) = one_box();
        std::os::unix::fs::symlink(&secret, root.join("planted.json")).unwrap();
        assert_eq!(
            drop_box_dir(&root, DROP_BOX_CAP),
            DropBox {
                refused: vec!["planted.json".to_string()],
                ..DropBox::default()
            }
        );
    }

    // The race, made deterministic: the listing has taken the name, then the box swaps the file
    // for a link before it is read. Fails if `O_NOFOLLOW` is dropped from `open` — the read
    // returns the link's target — or if the read goes back to the path a check approved.
    #[test]
    fn a_file_swapped_for_a_link_between_listing_and_reading_is_not_read() {
        let (_dir, root, secret) = one_box();
        fs::write(root.join("r.json"), r#"{"id":"r"}"#).unwrap();
        let held = Dir::open(&root).unwrap();
        let names = names(&held).unwrap();
        assert_eq!(
            names,
            vec!["r.json".to_string()],
            "the premise: it was listed"
        );
        fs::remove_file(root.join("r.json")).unwrap();
        std::os::unix::fs::symlink(&secret, root.join("r.json")).unwrap();
        assert!(read_text(&held.path("r.json"), DROP_BOX_CAP).is_err());
        assert!(
            read_in(&root, "r.json", DROP_BOX_CAP).is_err(),
            "the single-file read the write-backs use followed the link"
        );
    }

    // Fails if `O_NONBLOCK` is dropped from `open`: the listing opens the FIFO and waits for a
    // writer that never comes.
    #[test]
    fn a_fifo_in_a_drop_box_does_not_hang_the_listing() {
        let (_dir, root, _) = one_box();
        fs::write(root.join("a.json"), "{}").unwrap();
        let fifo = root.join("fifo.json");
        plant_fifo(&fifo);
        let at = root.clone();
        let got = within(&fifo, "listing a drop-box", move || listed(&at));
        assert_eq!(got, vec!["a.json"]);
    }

    // Fails if the cap is not applied: the file is one byte over it and would be listed.
    #[test]
    fn an_oversized_file_in_a_drop_box_is_skipped() {
        let (_dir, root, _) = one_box();
        let body = |n: usize| format!(r#"{{"id":"x","pad":"{}"}}"#, "p".repeat(n));
        let at = body(DROP_BOX_CAP as usize - body(0).len());
        assert_eq!(at.len() as u64, DROP_BOX_CAP);
        fs::write(root.join("at.json"), &at).unwrap();
        fs::write(root.join("over.json"), format!("{at} ")).unwrap();
        assert_eq!(listed(&root), vec!["at.json"]);
    }
}

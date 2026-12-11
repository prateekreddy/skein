//! A heavy job's files on their way to another machine (SKEIN-1743,
//! `docs/designs/jobs-on-another-machine.md`, "A job, end to end", steps 3 and 4).
//!
//! **Sending.** The box lists its checkout's files with `git ls-files -co --exclude-standard -z`
//! (it runs git, skein does not: a box controls its own `.git/config`), and skein reads the listed
//! files straight out of the checkout ([`listed`]). A listed path that steps outside the tree, has a
//! link on the way, or is not a file or a link, is left out and named; so is anything that never
//! travels in a bundle ([`super::plan::never_moves`]). Each side then has a list of paths, sizes and
//! modification times; the far side answers which it lacks ([`lacking`]); only those cross, as a
//! tar ([`write_tar`]), with their modification times, so cargo's freshness checks hold there and
//! a second run is incremental.
//!
//! **Receiving.** The tar is unpacked by the bundle's own extractor ([`super::bundle`]), which
//! trusts nothing it reads: nothing is created through a link and no set-uid or set-gid bit is
//! restored. It unpacks into a stage no box can see, and each file is then put into the visiting
//! box's checkout ([`unpack`]) and the files gone since the last job are deleted there
//! ([`delete`]).
//!
//! **Every path in a box's checkout is walked one name at a time, never followed.** The checkout
//! is the box's to write, while skein reads and writes it from outside, as a process that can reach
//! what no box may. A check of a path followed by a use of the path lets the box swap a directory
//! for a link in between, and skein would then send a host file to another machine, or write one
//! where the box chose. So every directory on the way is opened with `O_NOFOLLOW` relative to the
//! last ([`Beneath`]), and the name at the end is read, made, replaced or removed relative to its
//! directory's descriptor: there is no moment at which a link is followed.

use super::bundle::{entry_cost, extract, write_entry_header, EntryKind, Stop};
use serde::{Deserialize, Serialize};
use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// The tar's entries are under this, because the bundle's extractor writes only under `fleet/` or
/// `home/`; it is taken off again as each file is put into the checkout.
const TOP: &str = "fleet/";

/// One file of a job, as the two machines compare them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Relative to the checkout, `/`-separated.
    pub path: String,
    pub size: u64,
    /// Unix seconds.
    pub mtime: u64,
    /// The permission bits, set-uid and set-gid never among them.
    pub mode: u32,
    /// Where a link points, for a link; `None` for a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// What [`listed`] found in a box's checkout.
#[derive(Debug, Default)]
pub struct Listed {
    pub entries: Vec<Entry>,
    /// The listed paths that do not travel, and why, said in the job's first line.
    pub left_out: Vec<String>,
}

impl Listed {
    pub fn bytes(&self) -> u64 {
        self.entries.iter().map(|e| e.size).sum()
    }
}

/// `path` as plain names, or `None` when it is absolute, empty, or has `.`, `..` or an empty name
/// in it: such a path is not one the checkout holds.
fn names(path: &str) -> Option<Vec<&str>> {
    if path.is_empty() || path.starts_with('/') || path.contains('\0') {
        return None;
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return None;
    }
    Some(parts)
}

fn cstr(name: &str) -> io::Result<CString> {
    CString::new(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

fn check(rc: libc::c_int) -> io::Result<libc::c_int> {
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(rc)
    }
}

/// A directory, held open: what every name below it is resolved against, without following.
pub struct Beneath(File);

impl Beneath {
    /// The checkout itself. Its own path is skein's (`<fleet root>/<box>/tree`), not the box's.
    pub fn root(tree: &Path) -> io::Result<Beneath> {
        let path = CString::new(tree.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: `path` is NUL-terminated; the descriptor returned is owned by the File.
        let fd = check(unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        })?;
        // SAFETY: `fd` was just opened and is owned by nothing else.
        Ok(Beneath(unsafe { File::from_raw_fd(fd) }))
    }

    /// The directory `name` under this one, never through a link; made first when `make` and it
    /// is not there.
    fn dir(&self, name: &str, make: bool) -> io::Result<Beneath> {
        let c = cstr(name)?;
        let open = || {
            // SAFETY: as in `root`, relative to a descriptor this owns.
            check(unsafe {
                libc::openat(
                    self.0.as_raw_fd(),
                    c.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            })
        };
        let fd = match open() {
            Err(e) if make && e.kind() == io::ErrorKind::NotFound => {
                // SAFETY: `c` is NUL-terminated.
                let made = check(unsafe { libc::mkdirat(self.0.as_raw_fd(), c.as_ptr(), 0o755) });
                match made {
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e),
                }
                open()?
            }
            other => other?,
        };
        // SAFETY: `fd` was just opened and is owned by nothing else.
        Ok(Beneath(unsafe { File::from_raw_fd(fd) }))
    }

    /// The directory holding `parts`'s last name, and that name.
    fn parent_of<'a>(&self, parts: &[&'a str], make: bool) -> io::Result<(Beneath, &'a str)> {
        let (last, dirs) = parts
            .split_last()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let mut at = self.dir(".", false)?;
        for d in dirs {
            at = at.dir(d, make)?;
        }
        Ok((at, last))
    }

    /// `name`'s own status here, a link's and not what it leads to.
    fn stat(&self, name: &str) -> io::Result<libc::stat> {
        let c = cstr(name)?;
        // SAFETY: `st` is written whole by a successful fstatat.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        check(unsafe {
            libc::fstatat(
                self.0.as_raw_fd(),
                c.as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        })?;
        Ok(st)
    }

    fn read_link(&self, name: &str) -> io::Result<String> {
        let c = cstr(name)?;
        let mut buf = vec![0u8; 4096];
        // SAFETY: `buf` is as long as said.
        let n = check(unsafe {
            libc::readlinkat(
                self.0.as_raw_fd(),
                c.as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
            ) as libc::c_int
        })? as usize;
        buf.truncate(n);
        String::from_utf8(buf).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
    }

    /// The file `name` here, opened to read, never through a link.
    fn open_file(&self, name: &str) -> io::Result<File> {
        let c = cstr(name)?;
        // SAFETY: as in `root`.
        let fd = check(unsafe {
            libc::openat(
                self.0.as_raw_fd(),
                c.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        })?;
        // SAFETY: just opened, owned by nothing else.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn unlink(&self, name: &str) -> io::Result<()> {
        let c = cstr(name)?;
        // SAFETY: `c` is NUL-terminated.
        check(unsafe { libc::unlinkat(self.0.as_raw_fd(), c.as_ptr(), 0) }).map(|_| ())
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let (f, t) = (cstr(from)?, cstr(to)?);
        // SAFETY: both NUL-terminated, both relative to this directory.
        check(unsafe {
            libc::renameat(
                self.0.as_raw_fd(),
                f.as_ptr(),
                self.0.as_raw_fd(),
                t.as_ptr(),
            )
        })
        .map(|_| ())
    }

    fn set_mtime(&self, name: &str, mtime: u64) -> io::Result<()> {
        let c = cstr(name)?;
        let stamp = libc::timespec {
            tv_sec: mtime as libc::time_t,
            tv_nsec: 0,
        };
        let times = [stamp, stamp];
        // SAFETY: `times` holds the two entries utimensat reads.
        check(unsafe {
            libc::utimensat(
                self.0.as_raw_fd(),
                c.as_ptr(),
                times.as_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        })
        .map(|_| ())
    }
}

fn is_kind(st: &libc::stat, kind: libc::mode_t) -> bool {
    st.st_mode & libc::S_IFMT == kind
}

/// What `parts` names under `root`, as an [`Entry`], or why it does not travel.
fn entry_at(root: &Beneath, path: &str, parts: &[&str]) -> Result<Entry, &'static str> {
    let (dir, name) = root
        .parent_of(parts, false)
        .map_err(|_| "not there, or a link on the way")?;
    let st = dir.stat(name).map_err(|_| "not there")?;
    let mtime = st.st_mtime.max(0) as u64;
    // `mode_t` is `u32` on Linux and `u16` on a Mac: the cast is the same type only here.
    #[allow(clippy::unnecessary_cast)]
    let mode = (st.st_mode & 0o777) as u32;
    if is_kind(&st, libc::S_IFREG) {
        Ok(Entry {
            path: path.to_string(),
            size: st.st_size.max(0) as u64,
            mtime,
            mode,
            link: None,
        })
    } else if is_kind(&st, libc::S_IFLNK) {
        let to = dir.read_link(name).map_err(|_| "an unreadable link")?;
        Ok(Entry {
            path: path.to_string(),
            size: to.len() as u64,
            mtime,
            mode: 0o777,
            link: Some(to),
        })
    } else {
        Err("not a file or a link")
    }
}

/// The files of a box's checkout at `tree` that a job sends, from the box's own NUL-separated
/// list of them.
pub fn listed(tree: &Path, list: &[u8]) -> io::Result<Listed> {
    let root = Beneath::root(tree)?;
    let mut out = Listed::default();
    let mut seen = std::collections::BTreeSet::new();
    for raw in list.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let shown = String::from_utf8_lossy(raw).into_owned();
        let Ok(path) = std::str::from_utf8(raw) else {
            out.left_out.push(format!("{shown} (not UTF-8)"));
            continue;
        };
        let path = path.trim_end_matches('/');
        let Some(parts) = names(path) else {
            out.left_out.push(format!("{shown} (outside the checkout)"));
            continue;
        };
        if !seen.insert(path.to_string()) {
            continue;
        }
        let mut parent = PathBuf::new();
        let secret = parts.iter().any(|p| {
            let never = super::plan::never_moves(OsStr::new(p), &parent);
            parent.push(p);
            never
        });
        if secret || parts[0] == ".git" {
            out.left_out
                .push(format!("{path} (never leaves this machine)"));
            continue;
        }
        match entry_at(&root, path, &parts) {
            Ok(e) => out.entries.push(e),
            Err(why) => out.left_out.push(format!("{path} ({why})")),
        }
    }
    Ok(out)
}

/// Which of `entries` the checkout at `tree` lacks: absent, or of another kind, size or
/// modification time, or a link to elsewhere. A path that is not one is lacked, and refused later.
pub fn lacking(tree: &Path, entries: &[Entry]) -> io::Result<Vec<String>> {
    let root = Beneath::root(tree)?;
    Ok(entries
        .iter()
        .filter(|want| {
            let Some(parts) = names(&want.path) else {
                return true;
            };
            entry_at(&root, &want.path, &parts).map_or(true, |have| {
                (have.size, have.mtime, &have.link) != (want.size, want.mtime, &want.link)
            })
        })
        .map(|e| e.path.clone())
        .collect())
}

/// The tar of `entries`'s length in bytes, to the byte: what [`write_tar`] writes.
pub fn tar_len(entries: &[Entry]) -> u64 {
    entries
        .iter()
        .map(|e| {
            let link = e.link.as_ref().map_or(0, String::len);
            let size = if e.link.is_some() { 0 } else { e.size };
            entry_cost(TOP.len() + e.path.len(), link, size)
        })
        .sum::<u64>()
        + 1024
}

/// Write `entries` of the checkout at `tree` as a tar, each file at the size its entry says: a
/// file that grew is cut there and one that shrank is padded with zeros, so the length is the one
/// [`tar_len`] said; the far side's next comparison sends it again.
pub fn write_tar(tree: &Path, entries: &[Entry], out: &mut dyn Write) -> io::Result<()> {
    let root = Beneath::root(tree)?;
    for e in entries {
        let parts = names(&e.path).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let name = format!("{TOP}{}", e.path);
        match &e.link {
            Some(to) => {
                let mut sink = OutRef(out);
                write_entry_header(
                    &mut sink,
                    name.as_bytes(),
                    &EntryKind::Symlink(to.as_bytes()),
                    0o777,
                    e.mtime,
                )?;
            }
            None => {
                let mut sink = OutRef(out);
                write_entry_header(
                    &mut sink,
                    name.as_bytes(),
                    &EntryKind::File(e.size),
                    e.mode,
                    e.mtime,
                )?;
                let (dir, last) = root.parent_of(&parts, false)?;
                let copied = match dir.open_file(last) {
                    Ok(f) if f.metadata().is_ok_and(|m| m.is_file()) => {
                        io::copy(&mut f.take(e.size), &mut OutRef(out))?
                    }
                    _ => 0,
                };
                zeros(out, e.size - copied)?;
                zeros(out, e.size.next_multiple_of(512) - e.size)?;
            }
        }
    }
    zeros(out, 1024)
}

/// `&mut dyn Write` as a sized writer, for the bundle's functions that take `impl Write`.
struct OutRef<'a>(&'a mut dyn Write);

impl Write for OutRef<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn zeros(out: &mut dyn Write, mut n: u64) -> io::Result<()> {
    let block = [0u8; 4096];
    while n > 0 {
        let take = n.min(block.len() as u64) as usize;
        out.write_all(&block[..take])?;
        n -= take as u64;
    }
    Ok(())
}

/// Unpack a job's tar into the checkout at `tree`, through `stage`, a directory no box can see
/// that this makes and removes. Answers how many files were put in place.
pub fn unpack(tree: &Path, stage: &Path, tar: &mut dyn Read) -> Result<u64, String> {
    let _ = std::fs::remove_dir_all(stage);
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(stage)
            .map_err(|e| format!("making {}: {e}", stage.display()))?;
    }
    let placed = (|| {
        extract(&mut ReadRef(tar), stage, "the job's files").map_err(|stop| match stop {
            Stop::Cut(why) | Stop::Bad(why) => why,
        })?;
        let root = Beneath::root(tree).map_err(|e| format!("opening the checkout: {e}"))?;
        let mut placed = 0;
        place_all(&root, &stage.join("fleet"), "", &mut placed)?;
        Ok(placed)
    })();
    let _ = std::fs::remove_dir_all(stage);
    placed
}

struct ReadRef<'a>(&'a mut dyn Read);

impl Read for ReadRef<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

/// Put every file and link under `staged` (the stage's own, made by the extractor and seen by no
/// box) into the checkout at the same relative path.
fn place_all(root: &Beneath, staged: &Path, rel: &str, placed: &mut u64) -> Result<(), String> {
    let Ok(read) = std::fs::read_dir(staged) else {
        return Ok(());
    };
    for item in read.flatten() {
        let Ok(name) = item.file_name().into_string() else {
            return Err("an unpacked name is not UTF-8".into());
        };
        let path = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        let meta = std::fs::symlink_metadata(item.path()).map_err(|e| e.to_string())?;
        if meta.is_dir() {
            place_all(root, &item.path(), &path, placed)?;
            continue;
        }
        place(root, &item.path(), &path, &meta)
            .map_err(|e| format!("putting {path} in place: {e}"))?;
        *placed += 1;
    }
    Ok(())
}

/// One staged file or link into the checkout: made under a temporary name in its directory, given
/// its time, then renamed over whatever was there (a file or a link, never a directory).
fn place(root: &Beneath, staged: &Path, path: &str, meta: &std::fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let parts = names(path).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let (dir, name) = root.parent_of(&parts, true)?;
    if let Ok(st) = dir.stat(name) {
        if is_kind(&st, libc::S_IFDIR) {
            return Err(io::Error::other("a directory is there"));
        }
    }
    let temp = format!(".skein-incoming-{}", std::process::id());
    let _ = dir.unlink(&temp);
    let ctemp = cstr(&temp)?;
    if meta.file_type().is_symlink() {
        let to = CString::new(std::fs::read_link(staged)?.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        // SAFETY: both NUL-terminated, relative to the directory's descriptor.
        check(unsafe { libc::symlinkat(to.as_ptr(), dir.0.as_raw_fd(), ctemp.as_ptr()) })?;
    } else {
        // SAFETY: as above; O_EXCL with O_NOFOLLOW makes a new file and never opens another.
        let fd = check(unsafe {
            libc::openat(
                dir.0.as_raw_fd(),
                ctemp.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600 as libc::c_uint,
            )
        })?;
        // SAFETY: just opened, owned by nothing else.
        let mut file = unsafe { File::from_raw_fd(fd) };
        io::copy(&mut File::open(staged)?, &mut file)?;
        use std::os::unix::fs::PermissionsExt;
        // The extractor already took set-uid and set-gid off; this keeps it so.
        file.set_permissions(std::fs::Permissions::from_mode(meta.mode() & 0o777))?;
    }
    dir.set_mtime(&temp, meta.mtime().max(0) as u64)?;
    dir.rename(&temp, name)
}

/// Delete `paths` from the checkout at `tree`: files and links only, never through a link, and a
/// path that is not there is already gone. Answers how many went.
pub fn delete(tree: &Path, paths: &[String]) -> io::Result<u64> {
    let root = Beneath::root(tree)?;
    let mut gone = 0;
    for path in paths {
        let Some(parts) = names(path) else { continue };
        let Ok((dir, name)) = root.parent_of(&parts, false) else {
            continue;
        };
        let Ok(st) = dir.stat(name) else { continue };
        if is_kind(&st, libc::S_IFDIR) {
            continue;
        }
        if dir.unlink(name).is_ok() {
            gone += 1;
        }
    }
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn nul(paths: &[&str]) -> Vec<u8> {
        paths
            .iter()
            .flat_map(|p| [p.as_bytes(), b"\0"].concat())
            .collect()
    }

    /// **The listed files go, with their times; what is not the checkout's, or is a secret, does
    /// not; and a second send carries only what changed.** What would make it fail: following a
    /// link on the way to a listed path (the sender would read `outside/secret`), sending a
    /// `.credentials` file, a tar whose length is not the one announced, a receiver that keeps
    /// today's time on what it unpacks (every file then differs next time and is sent again), or
    /// one that writes through a link the receiving checkout holds.
    #[test]
    fn a_checkout_crosses_with_its_times_and_only_what_changed_crosses_again() {
        let base = crate::testutil::tempdir();
        let (from, to, stage) = (base.join("from"), base.join("to"), base.join("stage"));
        let outside = base.join("outside");
        std::fs::create_dir_all(from.join("src/deep")).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret"), "host secret").unwrap();
        std::fs::write(from.join("Cargo.toml"), "[package]\n").unwrap();
        std::fs::write(from.join("src/deep/lib.rs"), "fn main() {}\n").unwrap();
        std::fs::write(from.join("run.sh"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(from.join("run.sh"), std::fs::Permissions::from_mode(0o4755))
            .unwrap();
        std::fs::write(from.join(".credentials.json"), "token").unwrap();
        // Old times, so a receiver that kept today's time on what it unpacks is told apart.
        for f in ["Cargo.toml", "src/deep/lib.rs", "run.sh"] {
            std::fs::File::options()
                .write(true)
                .open(from.join(f))
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
                .unwrap();
        }
        symlink("Cargo.toml", from.join("link")).unwrap();
        symlink(&outside, from.join("escape")).unwrap();
        let list = nul(&[
            "Cargo.toml",
            "src/deep/lib.rs",
            "run.sh",
            ".credentials.json",
            "link",
            "escape/secret",
            "../outside/secret",
            "/etc/passwd",
        ]);
        let got = listed(&from, &list).unwrap();
        let paths: Vec<&str> = got.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            ["Cargo.toml", "src/deep/lib.rs", "run.sh", "link"],
            "{got:?}"
        );
        assert_eq!(got.left_out.len(), 4, "{:?}", got.left_out);
        assert!(got
            .left_out
            .iter()
            .any(|l| l.starts_with(".credentials.json")));
        assert!(got.left_out.iter().any(|l| l.starts_with("escape/secret")));

        // The receiving checkout holds a link where a directory will go: nothing may go through it.
        symlink(&outside, to.join("src")).unwrap();
        let wanted = lacking(&to, &got.entries).unwrap();
        assert_eq!(wanted.len(), 4);
        let send: Vec<Entry> = got
            .entries
            .iter()
            .filter(|e| wanted.contains(&e.path))
            .cloned()
            .collect();
        let mut tar = Vec::new();
        write_tar(&from, &send, &mut tar).unwrap();
        assert_eq!(
            tar.len() as u64,
            tar_len(&send),
            "the announced length is the tar's"
        );
        let refused = unpack(&to, &stage, &mut tar.as_slice());
        assert!(
            refused.is_err(),
            "a link on the way in the receiving checkout is refused"
        );
        assert!(
            !outside.join("deep").exists(),
            "nothing was written through the link"
        );
        std::fs::remove_file(to.join("src")).unwrap();
        assert_eq!(unpack(&to, &stage, &mut tar.as_slice()).unwrap(), 4);
        assert!(!stage.exists(), "the stage goes once used");
        assert_eq!(
            std::fs::read_to_string(to.join("src/deep/lib.rs")).unwrap(),
            "fn main() {}\n"
        );
        assert_eq!(
            std::fs::read_link(to.join("link")).unwrap(),
            Path::new("Cargo.toml")
        );
        let mode = std::fs::metadata(to.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o755, "no set-uid bit is restored");
        assert!(
            lacking(&to, &got.entries).unwrap().is_empty(),
            "times were kept"
        );

        // A change, and a deletion.
        std::fs::write(from.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        let again = listed(&from, &list).unwrap();
        assert_eq!(lacking(&to, &again.entries).unwrap(), ["Cargo.toml"]);
        assert_eq!(
            delete(&to, &["run.sh".to_string(), "../x".to_string()]).unwrap(),
            1
        );
        assert!(!to.join("run.sh").exists());
    }
}

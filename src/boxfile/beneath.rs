//! A directory a box can write, held open, and everything below it reached from its descriptor.
//!
//! skein-server runs outside every box and can reach what no box may. A check of a path followed by
//! a use of the path lets a box swap a directory for a link in between, and skein then reads,
//! moves or removes a file the box chose. So each directory on the way is opened with `O_NOFOLLOW`
//! relative to the last, and a name in it is read, made, renamed or removed relative to its
//! descriptor: there is no moment at which a link is followed.
//!
//! `volume::jobfiles` puts a job's files into a box's checkout through it, `reports` moves old
//! records out of a repo's store, and `kit` and `probes` keep skein's own files in one.

use std::ffi::{CString, OsStr};
use std::fs::{File, Metadata, Permissions};
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Component, Path};

/// One name in a directory, for the kernel. `.` is the directory itself; a path is not a name.
fn cstr(name: &str) -> io::Result<CString> {
    if name.is_empty() || name.contains('/') || name == ".." {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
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
pub(crate) struct Beneath(File);

impl Beneath {
    /// The directory everything is held below. Its own path is skein's, not a box's: a box's checkout,
    /// a repo's store, the directory every box's reports are in.
    pub(crate) fn root(at: &Path) -> io::Result<Beneath> {
        let path = CString::new(at.as_os_str().as_bytes())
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
    pub(crate) fn dir(&self, name: &str, make: bool) -> io::Result<Beneath> {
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

    /// The directory at `path`, which is under `root`, every name from `root` down opened in turn and
    /// none of them a link.
    pub(crate) fn under(root: &Path, path: &Path) -> io::Result<Beneath> {
        let refused = || io::Error::from(io::ErrorKind::InvalidInput);
        let mut at = Beneath::root(root)?;
        for part in path.strip_prefix(root).map_err(|_| refused())?.components() {
            let Component::Normal(name) = part else {
                return Err(refused());
            };
            at = at.dir(name.to_str().ok_or_else(refused)?, false)?;
        }
        Ok(at)
    }

    /// The directory holding `parts`'s last name, and that name.
    pub(crate) fn parent_of<'a>(
        &self,
        parts: &[&'a str],
        make: bool,
    ) -> io::Result<(Beneath, &'a str)> {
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
    pub(crate) fn stat(&self, name: &str) -> io::Result<libc::stat> {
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

    pub(crate) fn read_link(&self, name: &str) -> io::Result<String> {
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
    pub(crate) fn open_file(&self, name: &str) -> io::Result<File> {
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

    pub(crate) fn unlink(&self, name: &str) -> io::Result<()> {
        let c = cstr(name)?;
        // SAFETY: `c` is NUL-terminated.
        check(unsafe { libc::unlinkat(self.0.as_raw_fd(), c.as_ptr(), 0) }).map(|_| ())
    }

    pub(crate) fn rename(&self, from: &str, to: &str) -> io::Result<()> {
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

    /// Date `name` here: seconds and the nanoseconds past them.
    pub(crate) fn set_mtime(&self, name: &str, mtime: u64, nanos: u32) -> io::Result<()> {
        let c = cstr(name)?;
        let stamp = libc::timespec {
            tv_sec: mtime as libc::time_t,
            tv_nsec: nanos as libc::c_long,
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

    /// Everything directly in this directory, by name, and whether its own entry says it is a plain
    /// file. A name that is not UTF-8 is not listed. Only a look: what each one is by the time it
    /// is used is decided by opening it.
    pub(crate) fn entries(&self) -> io::Result<Vec<(String, bool)>> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(super::by_descriptor(&self.0))? {
            let entry = entry?;
            let plain = entry.file_type()?.is_file();
            if let Ok(name) = entry.file_name().into_string() {
                found.push((name, plain));
            }
        }
        found.sort();
        Ok(found)
    }

    /// Whether anything is called `name` here, a link that leads nowhere included. A name that could
    /// not be asked about counts as there: it is not one to write a new file at.
    pub(crate) fn has(&self, name: &str) -> bool {
        !self
            .stat(name)
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    }

    /// [`Beneath::open_file`], refused unless what was opened is a regular file.
    pub(crate) fn open_regular(&self, name: &str) -> io::Result<(File, Metadata)> {
        let file = self.open_file(name)?;
        let meta = file.metadata()?;
        match meta.is_file() {
            true => Ok((file, meta)),
            false => Err(io::Error::other("it is not a regular file")),
        }
    }

    /// A new file called `name` here, open to read and write, readable by its owner alone until its
    /// mode is set. Refused when anything has the name.
    pub(crate) fn create_new(&self, name: &str) -> io::Result<File> {
        let c = cstr(name)?;
        // SAFETY: as in `root`; O_EXCL with O_NOFOLLOW makes a new file and never opens another.
        let fd = check(unsafe {
            libc::openat(
                self.0.as_raw_fd(),
                c.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600 as libc::c_uint,
            )
        })?;
        // SAFETY: just opened, owned by nothing else.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    /// Give the file `from` here the second name `to` here. Refused when anything has it, so
    /// nothing is written over.
    pub(crate) fn link(&self, from: &str, to: &str) -> io::Result<()> {
        let (f, t) = (cstr(from)?, cstr(to)?);
        // SAFETY: both NUL-terminated, both relative to this directory; no flag, so a link at
        // `from` is not followed.
        check(unsafe {
            libc::linkat(
                self.0.as_raw_fd(),
                f.as_ptr(),
                self.0.as_raw_fd(),
                t.as_ptr(),
                0,
            )
        })
        .map(|_| ())
    }

    /// A link called `name` here, to `target`.
    pub(crate) fn symlink(&self, target: &OsStr, name: &str) -> io::Result<()> {
        let c = cstr(name)?;
        let to = CString::new(target.as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        // SAFETY: both NUL-terminated, relative to this directory.
        check(unsafe { libc::symlinkat(to.as_ptr(), self.0.as_raw_fd(), c.as_ptr()) }).map(|_| ())
    }

    /// Remove the empty directory `name` here. A link there is refused, whatever it leads to.
    pub(crate) fn rmdir(&self, name: &str) -> io::Result<()> {
        let c = cstr(name)?;
        // SAFETY: `c` is NUL-terminated.
        check(unsafe { libc::unlinkat(self.0.as_raw_fd(), c.as_ptr(), libc::AT_REMOVEDIR) })
            .map(|_| ())
    }

    /// Remove the directory `name` here and all it holds. A link is never followed, `name` itself
    /// included.
    pub(crate) fn remove_tree(&self, name: &str) -> io::Result<()> {
        cstr(name)?;
        std::fs::remove_dir_all(super::by_descriptor(&self.0).join(name))
    }

    /// Everything the regular file `name` holds, and its own status: `None` when it is not there,
    /// asked twice as [`crate::util::read_settled`] does. Refused over `cap` bytes.
    pub(crate) fn read(&self, name: &str, cap: u64) -> io::Result<Option<(Vec<u8>, Metadata)>> {
        let mut found = self.open_regular(name);
        if matches!(&found, Err(e) if e.kind() == io::ErrorKind::NotFound) {
            std::thread::sleep(crate::util::SETTLE);
            found = self.open_regular(name);
        }
        let (file, meta) = match found {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            found => found?,
        };
        let mut bytes = Vec::new();
        file.take(cap + 1).read_to_end(&mut bytes)?;
        match bytes.len() as u64 > cap {
            true => Err(io::Error::other(format!("it is larger than {cap} bytes"))),
            false => Ok(Some((bytes, meta))),
        }
    }

    /// Make `name` here a file holding `bytes`, whole or not at all: a new file, flushed, then
    /// renamed over whatever had the name, a link itself included. `mode` is the mode it is to
    /// have; without one, a file already there keeps its own and a new one is 0644.
    ///
    /// Nothing is written when it is already so, which is what `Ok(false)` says.
    pub(crate) fn put(&self, name: &str, bytes: &[u8], mode: Option<u32>) -> io::Result<bool> {
        // Anything else at the name is replaced, as is a file longer than the one wanted.
        let there = self.read(name, bytes.len() as u64).ok().flatten();
        // The width of a mode is not the same on every platform.
        #[allow(clippy::unnecessary_cast)]
        let had = (self.stat(name).ok())
            .filter(|st| st.st_mode & libc::S_IFMT == libc::S_IFREG)
            .map(|st| (st.st_mode & 0o777) as u32);
        let mode = mode.or(had).unwrap_or(0o644);
        if had == Some(mode) && there.is_some_and(|(now, _)| now == bytes) {
            return Ok(false);
        }
        self.place(name, bytes, mode, None).map(|()| true)
    }

    /// `bytes` in place of the plain file `name`, which is not skein's own, such as a checkout's git
    /// config: the new one has its mode and owner, or the write fails and the old one stays. This
    /// directory keeps its modified time, as it does when a file in it is edited in place: a box
    /// that moves arrives with its folders dated as they were (`krunboot/ci/sbxmove.py`). A time
    /// that cannot be put back does not fail the write, which is done by then.
    pub(crate) fn rewrite(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let was = self.stat(name)?;
        if was.st_mode & libc::S_IFMT != libc::S_IFREG {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let dated = self.0.metadata().and_then(|m| m.modified());
        // The width of a mode is not the same on every platform.
        #[allow(clippy::unnecessary_cast)]
        let mode = (was.st_mode & 0o7777) as u32;
        self.place(name, bytes, mode, Some((was.st_uid, was.st_gid)))?;
        if let Ok(dated) = dated {
            let _ = self.0.set_modified(dated);
        }
        Ok(())
    }

    /// `bytes` as a new file of `mode`, and of `owner` when one is given, renamed over `name`.
    fn place(
        &self,
        name: &str,
        bytes: &[u8],
        mode: u32,
        owner: Option<(u32, u32)>,
    ) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt as _;
        let temp = format!(".skein.tmp.{:016x}", crate::util::unguessable());
        let mut file = self.create_new(&temp)?;
        let placed = (|| {
            file.write_all(bytes)?;
            if let Some((uid, gid)) = owner {
                let made = file.metadata()?;
                // Before the mode: a change of owner clears set-id bits.
                if (made.uid(), made.gid()) != (uid, gid) {
                    std::os::unix::fs::fchown(&file, Some(uid), Some(gid))?;
                }
            }
            file.set_permissions(Permissions::from_mode(mode))?;
            file.sync_all()?;
            self.rename(&temp, name)
        })();
        if placed.is_err() {
            let _ = self.unlink(&temp);
        }
        placed?;
        let _ = self.0.sync_all();
        Ok(())
    }
}

/// Where a test swaps something under a caller of [`Beneath`]: after it looked and before it acts. `stage` is which
/// step is next and `path` what it is about.
#[cfg(not(test))]
pub(crate) fn between(_stage: &str, _path: &Path) {}
#[cfg(test)]
pub(crate) fn between(stage: &str, path: &Path) {
    swap::SWAP.with(|swap| {
        if let Some(swap) = swap.borrow_mut().as_mut() {
            swap(stage, path);
        }
    });
}

/// What a test of a caller of [`Beneath`] swaps things with.
#[cfg(test)]
pub(crate) mod swap {
    use std::path::{Path, PathBuf};

    type Swap = Box<dyn FnMut(&str, &Path)>;
    thread_local! {
        /// What [`super::between`] runs in this test.
        pub(super) static SWAP: std::cell::RefCell<Option<Swap>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Runs `swap` at every step until dropped.
    pub(crate) struct Swapping;
    impl Swapping {
        pub(crate) fn with(swap: impl FnMut(&str, &Path) + 'static) -> Swapping {
            SWAP.with(|at| *at.borrow_mut() = Some(Box::new(swap)));
            Swapping
        }
    }
    impl Drop for Swapping {
        fn drop(&mut self) {
            SWAP.with(|at| *at.borrow_mut() = None);
        }
    }

    /// Puts a link to `to` in the place of `from` at the first step called `stage`.
    pub(crate) fn link_at(stage: &'static str, from: PathBuf, to: PathBuf) -> Swapping {
        let mut done = false;
        Swapping::with(move |at, _| {
            if at == stage && !done {
                done = true;
                std::fs::rename(&from, from.with_extension("aside")).unwrap();
                std::os::unix::fs::symlink(&to, &from).unwrap();
            }
        })
    }

    /// Every file under `dir` with what it holds, a link as where it points.
    pub(crate) fn tree(dir: &Path) -> std::collections::BTreeMap<PathBuf, String> {
        let mut out = std::collections::BTreeMap::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let path = e.path();
            let kind = e.file_type().unwrap();
            if kind.is_dir() {
                out.insert(path.clone(), "a directory".into());
                out.extend(tree(&path));
            } else if kind.is_symlink() {
                let to = std::fs::read_link(&path).unwrap();
                out.insert(path, format!("-> {}", to.display()));
            } else if kind.is_file() {
                out.insert(
                    path.clone(),
                    String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned(),
                );
            } else {
                out.insert(path, "not a file".into());
            }
        }
        out
    }
}

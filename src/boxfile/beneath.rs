//! A directory a box can write, held open, and everything below it reached from its descriptor.
//!
//! skein-server runs outside every box and can reach what no box may. A check of a path followed by
//! a use of the path lets a box swap a directory for a link in between, and skein then reads,
//! moves or removes a file the box chose. So each directory on the way is opened with `O_NOFOLLOW`
//! relative to the last, and a name in it is read, made, renamed or removed relative to its
//! descriptor: there is no moment at which a link is followed.
//!
//! `volume::jobfiles` puts a job's files into a box's checkout through it, and `reports` moves old
//! records out of a repo's store.

use std::ffi::{CString, OsStr};
use std::fs::{File, Metadata};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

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

    pub(crate) fn set_mtime(&self, name: &str, mtime: u64) -> io::Result<()> {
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

    /// Everything directly in this directory, by name, and whether its own entry says it is a plain
    /// file. A name that is not UTF-8 is not listed. Only a look: what each one is by the time it
    /// is used is decided by opening it.
    pub(crate) fn entries(&self) -> io::Result<Vec<(String, bool)>> {
        let here = format!("/proc/self/fd/{}", self.0.as_raw_fd());
        let mut found = Vec::new();
        for entry in std::fs::read_dir(here)? {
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
}

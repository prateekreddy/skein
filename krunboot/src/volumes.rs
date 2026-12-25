//! The fleet's data volumes: what outlives a boot, on disks of their own beside the read-only image.
//!
//! image/README.md names five, each an ext4 file system with its own label: `skein-root`, the root's
//! writable layer, which the initrd mounts, and four the image's `/etc/fstab` mounts. Each is a
//! disk of its own here, a sparse file under `<state>/volumes/`, so no volume's
//! size is carved out of another's: each may grow to the size it was made with, and takes from the
//! host only what has been written. The launcher only makes the file; the guest formats a blank one
//! on its first boot (the initrd's `root-overlay` for `skein-root`, `skein-volumes.service` for the
//! rest), because the host may have no
//! `mkfs.ext4` (a Mac has none) and the guest always does.
//!
//! The virtio-blk serial is the volume's label, so the guest finds each one at
//! `/dev/disk/by-id/virtio-<label>` whatever order the disks are attached in.
//!
//! **One VM at a time.** Two kernels writing one ext4 destroy it, so two locks stand in the way,
//! and each is the kernel's: it goes when its last holder does, however that ends.
//! - [`take`]: `<state>/volumes/lock`, taken by `skein-krun up` before it changes anything, and
//!   passed on to the jail it starts. On macOS the jail becomes the VMM, so there the VMM holds it.
//! - [`lock`]: on Linux, each volume itself, taken by the VMM before it opens the volume for the
//!   guest. The Linux jail gives the VMM no descriptor of its caller's, so this is the VMM's own.

use std::fs;
use std::io::{ErrorKind, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct Volume {
    /// The file under `<state>/volumes/`, and the name under `/disks/` in the jail.
    pub file: &'static str,
    /// The ext4 label, and the virtio-blk serial.
    pub label: &'static str,
}

/// The five volumes, in the order they are attached.
pub const VOLUMES: [Volume; 5] = [
    Volume {
        file: "root.img",
        label: "skein-root",
    },
    Volume {
        file: "boxes.img",
        label: "skein-boxes",
    },
    Volume {
        file: "docker.img",
        label: "skein-docker",
    },
    Volume {
        file: "apt.img",
        label: "skein-apt",
    },
    Volume {
        file: "local.img",
        label: "skein-local",
    },
];

/// Make each volume that does not exist yet as a sparse file of `bytes`, and return every
/// volume's path. A volume that exists is left exactly as it is, whatever its size: it holds the
/// fleet's work.
pub fn ensure(dir: &Path, bytes: u64) -> Result<Vec<PathBuf>, String> {
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for v in &VOLUMES {
        let p = dir.join(v.file);
        match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(f) => {
                f.set_len(bytes)
                    .map_err(|e| format!("size {} to {bytes} bytes: {e}", p.display()))?;
                eprintln!(
                    "skein-krun: made {} ({} GiB, sparse; the guest formats it as {})",
                    p.display(),
                    bytes >> 30,
                    v.label
                );
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                let m = fs::metadata(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                if !m.is_file() {
                    return Err(format!("{} is not a regular file", p.display()));
                }
            }
            Err(e) => return Err(format!("create {}: {e}", p.display())),
        }
        out.push(p);
    }
    Ok(out)
}

/// The lock beside the volumes in `dir`, held for as long as this file, or a copy of it in another
/// process, is open.
pub struct Held(fs::File);

impl Held {
    /// Write down which process the VM is, for the words of the next one refused.
    pub fn name(&mut self, pid: u32) -> std::io::Result<()> {
        self.0.set_len(0)?;
        self.0.rewind()?;
        writeln!(self.0, "{pid}")
    }

    pub fn fd(&self) -> std::os::fd::RawFd {
        std::os::fd::AsRawFd::as_raw_fd(&self.0)
    }
}

/// Take the volumes in `dir` for one VM. A VM that has just been stopped may still be ending, so it
/// is given `patience`; one that is still there after that is named in the refusal.
///
/// `state::locks`, which clippy.toml sends every lock to, is in the skein crate, and this one is
/// apart from it (Cargo.toml says why).
#[allow(clippy::disallowed_methods)]
pub fn take(dir: &Path, patience: Duration) -> Result<Held, String> {
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let path = dir.join("lock");
    let mut f = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    let deadline = Instant::now() + patience;
    loop {
        let free = match f.try_lock() {
            Ok(()) => true,
            Err(fs::TryLockError::WouldBlock) => false,
            Err(fs::TryLockError::Error(e)) => return Err(format!("lock {}: {e}", path.display())),
        };
        if free && !in_use(dir)? {
            let mut held = Held(f);
            held.name(std::process::id())
                .map_err(|e| format!("write {}: {e}", path.display()))?;
            return Ok(held);
        }
        if Instant::now() >= deadline {
            let mut pid = String::new();
            let _ = f.read_to_string(&mut pid);
            return Err(refusal(dir, pid.trim().parse().ok()));
        }
        if free {
            let _ = f.unlock();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn refusal(dir: &Path, pid: Option<libc::pid_t>) -> String {
    let who = match pid {
        Some(p) if p > 0 && unsafe { libc::kill(p, 0) } == 0 => format!(" (process {p})"),
        _ => String::new(),
    };
    format!(
        "a fleet VM that is still running{who} has the volumes in {} open, and two VMs writing \
         the same volumes would destroy them, so this one is not started. `skein-fleet stop` ends \
         that VM",
        dir.display()
    )
}

/// Whether a VMM has a volume in `dir` open for its guest ([`lock`]).
#[cfg(target_os = "linux")]
fn in_use(dir: &Path) -> Result<bool, String> {
    for v in &VOLUMES {
        let p = dir.join(v.file);
        match fs::OpenOptions::new().read(true).write(true).open(&p) {
            Ok(f) if ofd(&f, libc::F_OFD_GETLK).map_err(|e| format!("{}: {e}", p.display()))? => {}
            Ok(_) => return Ok(true),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(format!("open {}: {e}", p.display())),
        }
    }
    Ok(false)
}
/// The VMM holds the lock beside the volumes itself.
#[cfg(not(target_os = "linux"))]
fn in_use(_: &Path) -> Result<bool, String> {
    Ok(false)
}

/// Lock the volume at `path` for this process, for as long as the file returned is open. `fcntl`
/// and not `flock`, which the jail's list of system calls does not have.
#[cfg(target_os = "linux")]
pub fn lock(path: &Path) -> Result<fs::File, String> {
    let f = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| format!("open {}: {e}", path.display()))?;
    match ofd(&f, libc::F_OFD_SETLK) {
        Ok(true) => Ok(f),
        Ok(false) => Err(format!(
            "another VM that is still running has {} open, and two VMs writing one volume would \
             destroy it, so this one does not start",
            path.display()
        )),
        Err(e) => Err(format!("lock {}: {e}", path.display())),
    }
}

/// Ask for (`F_OFD_SETLK`), or about (`F_OFD_GETLK`), an exclusive lock on the whole of `f`: false
/// when another open file has it.
#[cfg(target_os = "linux")]
fn ofd(f: &fs::File, cmd: libc::c_int) -> std::io::Result<bool> {
    let mut l: libc::flock = unsafe { std::mem::zeroed() };
    l.l_type = libc::F_WRLCK as libc::c_short;
    l.l_whence = libc::SEEK_SET as libc::c_short;
    if unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(f), cmd, &mut l) } == 0 {
        return Ok(cmd == libc::F_OFD_SETLK || l.l_type == libc::F_UNLCK as libc::c_short);
    }
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EAGAIN | libc::EACCES) => Ok(false),
        _ => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("skein-krun-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn missing_volumes_are_made_sparse_at_the_size_asked() {
        let d = scratch("make");
        let paths = ensure(&d, 8 << 30).unwrap();
        assert_eq!(paths.len(), VOLUMES.len());
        for p in &paths {
            let m = fs::metadata(p).unwrap();
            assert_eq!(m.len(), 8 << 30);
            // 8 GiB written would be 16 Mi blocks of 512 bytes; a sparse file holds next to none.
            assert!(
                m.blocks() < 1024,
                "{} holds {} blocks",
                p.display(),
                m.blocks()
            );
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_volume_that_exists_keeps_its_bytes_and_its_size() {
        let d = scratch("keep");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("boxes.img"), b"the fleet's work").unwrap();
        ensure(&d, 1 << 30).unwrap();
        assert_eq!(fs::read(d.join("boxes.img")).unwrap(), b"the fleet's work");
        assert_eq!(fs::metadata(d.join("docker.img")).unwrap().len(), 1 << 30);
        fs::remove_dir_all(&d).unwrap();
    }

    /// **The volumes are one VM's at a time**, by the lock beside them and by a VMM's own on each.
    ///
    /// What would make it fail: either lock not asked for; a refusal that does not say which
    /// process has them; a lock left behind by a VM that has ended.
    #[test]
    fn the_volumes_are_taken_by_one_vm_at_a_time() {
        let d = scratch("lock");
        ensure(&d, 1 << 20).unwrap();
        let first = take(&d, Duration::ZERO).unwrap();
        let why = take(&d, Duration::ZERO).err().unwrap();
        assert!(
            why.contains(&format!("still running (process {})", std::process::id())),
            "{why}"
        );
        drop(first);
        #[cfg(target_os = "linux")]
        {
            let vmm = lock(&d.join("docker.img")).unwrap();
            assert!(lock(&d.join("docker.img")).is_err());
            let why = take(&d, Duration::ZERO).err().unwrap();
            assert!(why.contains("has the volumes in"), "{why}");
            drop(vmm);
        }
        take(&d, Duration::ZERO).unwrap();
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_directory_where_a_volume_should_be_is_refused() {
        let d = scratch("dir");
        fs::create_dir_all(d.join("apt.img")).unwrap();
        assert!(ensure(&d, 1 << 20)
            .unwrap_err()
            .contains("not a regular file"));
        fs::remove_dir_all(&d).unwrap();
    }
}

//! Each box's disk use from the filesystem's project quota, where the filesystem keeps one, and the
//! box's project made when the box is (SKEIN-1521, `docs/decisions/a-box-has-a-disk-of-its-own.md`).
//!
//! **Accounting, not a wall.** The owner settled the limit as soft (2026-12-21): a box that is
//! struggling is not restricted while the fleet has disk. What a project quota buys is the figure:
//! the kernel charges every block written under a box's directory to that box's project as it is
//! written, so a box's use is one `statfs` instead of a walk of every file in it.
//!
//! **Why a hard limit is set anyway, and why so high.** A project's figures are readable without
//! privilege in one way only: `statfs` on a directory that inherits the project answers with the
//! project's limit as the size and the limit less the project's use as the free space (ext4's
//! `ext4_statfs_project`, XFS's `xfs_qm_statvfs`), and only when the project HAS a limit. Reading
//! a project's use directly (`quotactl` `Q_GETQUOTA`) needs `CAP_SYS_ADMIN`, which the reader does
//! not have. So each box's project is given a block hard limit of the fleet's volume less
//! [`fleet_floor_mib`]: far above any box's share, never reached while other boxes
//! hold anything, and reached by a box alone only if it has taken everything but the floor, the
//! point where the fleet guard is already refusing. No soft limit: a soft limit turns hard after
//! the grace period, which is a wall nobody chose.
//!
//! **Detected from the filesystem, never from a setting.** A box is read from its quota when its
//! directory carries its own project (its inode number, so no register of ids is needed) with the
//! inherit flag, and `statfs` there answers smaller than the volume. Anything else is read by the
//! walk ([`super::tree_bytes`]): sbx's kernel has no quota code at all, overlayfs refuses the
//! project ioctl, and a volume mounted without `prjquota` ignores the limit. Every one of those
//! answers differently from a working quota, so none needs to be told apart from the others.

use std::path::{Path, PathBuf};

/// What skein keeps free on the boxes' filesystem, as a share of it: the fleet guard refuses below
/// this (owner, 2026-12-21: "refuse only when the fleet's own disk is nearly full").
///
/// 5 because it is ext4's own default reserve (`mke2fs -m 5`), the margin the filesystem's authors
/// keep back so root can still write and allocation does not fragment. A data volume made with
/// `-m 0`, as `/boxes` is, has no such margin unless skein keeps it.
pub const FLEET_FLOOR_PCT: u64 = 5;

/// The least skein keeps free, in MiB, whatever the volume's size: 4 GiB.
///
/// The heaviest writer measured on a fleet is a cargo build at about 1 GB a minute. From the moment
/// the disk crosses the floor to the moment a held command stops the next one there are up to three
/// minutes: the 30 s gate on [`super::fleet_resources`], the 60 s resource tick that writes
/// the hold (`resource_signal::LOOK_EVERY`), and the agent's next call. Three minutes of one build,
/// and one more build alongside it, is 4 GiB; 5% of a small volume is less than that.
pub const FLEET_FLOOR_MIN_MIB: u64 = 4096;

/// What skein keeps free on a filesystem of `total_mib`: [`FLEET_FLOOR_PCT`] of it, or
/// [`FLEET_FLOOR_MIN_MIB`], whichever is more, and never more than half the filesystem: on a
/// volume smaller than 8 GiB a floor of 4 GiB would leave the boxes less than what is kept free
/// for them, and the guard would refuse on an empty disk.
pub fn fleet_floor_mib(total_mib: u64) -> u64 {
    (total_mib * FLEET_FLOOR_PCT / 100)
        .max(FLEET_FLOOR_MIN_MIB)
        .min(total_mib / 2)
}

/// `struct fsxattr`, the generic inode attributes behind `FS_IOC_FSGETXATTR` (`linux/fs.h`).
#[repr(C)]
#[derive(Default)]
struct FsXattr {
    xflags: u32,
    extsize: u32,
    nextents: u32,
    projid: u32,
    cowextsize: u32,
    pad: [u8; 8],
}

/// `_IOR('X', 31, struct fsxattr)` and `_IOW('X', 32, struct fsxattr)`, the numbers every Linux
/// architecture skein builds for uses (the generic `_IOC` layout, a 28-byte argument).
#[cfg(target_os = "linux")]
const FS_IOC_FSGETXATTR: libc::c_ulong = 0x801c_581f;
#[cfg(target_os = "linux")]
const FS_IOC_FSSETXATTR: libc::c_ulong = 0x401c_5820;
/// New entries under a directory with this flag take the directory's project.
const FS_XFLAG_PROJINHERIT: u32 = 0x0000_0200;

/// The project and the inherit flag of `fd`'s inode, or `None` when the filesystem has no such
/// attribute (overlayfs on a lower filesystem without it, tmpfs, virtiofs).
#[cfg(target_os = "linux")]
fn get_attr(fd: &std::fs::File) -> Option<FsXattr> {
    use std::os::fd::AsRawFd;
    let mut attr = FsXattr::default();
    // SAFETY: the ioctl writes at most `size_of::<FsXattr>()` bytes into `attr`, which outlives it.
    let rc = unsafe { libc::ioctl(fd.as_raw_fd(), FS_IOC_FSGETXATTR, &mut attr) };
    (rc == 0).then_some(attr)
}

#[cfg(not(target_os = "linux"))]
fn get_attr(_fd: &std::fs::File) -> Option<FsXattr> {
    None
}

/// Give `fd`'s inode the project `id`, and the inherit flag when it is a directory.
///
/// The owner of an inode may do this without privilege, but only from the initial user namespace
/// (`fileattr_set_prepare`): a box, which is a user namespace, cannot move its own files out of its
/// project. ext4 without the `project` feature refuses with `EOPNOTSUPP`.
#[cfg(target_os = "linux")]
fn set_project(fd: &std::fs::File, id: u32, dir: bool) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let mut attr = get_attr(fd).ok_or_else(std::io::Error::last_os_error)?;
    attr.projid = id;
    if dir {
        attr.xflags |= FS_XFLAG_PROJINHERIT;
    }
    // SAFETY: the ioctl reads `size_of::<FsXattr>()` bytes from `attr`, which outlives it.
    let rc = unsafe { libc::ioctl(fd.as_raw_fd(), FS_IOC_FSSETXATTR, &attr) };
    match rc {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

#[cfg(not(target_os = "linux"))]
fn set_project(_fd: &std::fs::File, _id: u32, _dir: bool) -> std::io::Result<()> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

/// The answers that mean the filesystem keeps no projects: ext4 without the `project` feature, and
/// a filesystem with no attribute ioctl at all.
fn no_projects(e: &std::io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::EOPNOTSUPP) | Some(libc::ENOTTY) | Some(libc::ENOSYS)
    ) || e.kind() == std::io::ErrorKind::Unsupported
}

/// Open an entry for its attributes without following a link out of the tree. A symlink, a socket
/// or anything else that cannot be opened this way is `None`: it holds no data blocks to charge.
fn open_entry(path: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()
}

/// The project a box's directory is given: its own inode number, which no other directory on the
/// same filesystem has while it exists. `None` for a number a project id cannot hold.
fn project_for(dir: &Path) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    let ino = std::fs::symlink_metadata(dir).ok()?.ino();
    u32::try_from(ino).ok().filter(|id| *id != 0)
}

/// `statvfs` on `path`: (size, free) in bytes, as the filesystem reports them there.
fn statvfs(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `statvfs` fills the zeroed struct it is handed and reads only the C string.
    let mut sv: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut sv) } != 0 {
        return None;
    }
    let unit = sv.f_frsize as u64;
    Some((sv.f_blocks as u64 * unit, sv.f_bfree as u64 * unit))
}

/// The size of the filesystem that holds `path`, in bytes.
pub(super) fn volume_bytes(path: &Path) -> Option<u64> {
    statvfs(path).map(|(size, _)| size)
}

/// The directory whose filesystem holds `path`: the highest ancestor still on the same device.
fn mount_point(path: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(path).ok()?.dev();
    let mut at = path.to_path_buf();
    while let Some(up) = at.parent() {
        match std::fs::metadata(up) {
            Ok(m) if m.dev() == dev => at = up.to_path_buf(),
            _ => break,
        }
    }
    Some(at)
}

/// What a box's directory costs on disk, in bytes, read from its project quota; `None` when the
/// directory is not read that way (the module's doc says when) and the caller walks it instead.
///
/// Every block charged to the box's project, wherever under the box it is: the worktree, the home,
/// the caches, the build directories and the box's own `tmp` and `vartmp` alike, because the
/// launcher binds all of them from under `/boxes/<name>`.
pub fn box_bytes(dir: &Path) -> Option<u64> {
    let id = project_for(dir)?;
    let attr = get_attr(&open_entry(dir)?)?;
    if attr.projid != id || attr.xflags & FS_XFLAG_PROJINHERIT == 0 {
        return None;
    }
    let (size, free) = statvfs(dir)?;
    // The volume's own size, from the directory above: equal sizes mean no limit applied here, so
    // `statfs` answered about the volume and not about the box.
    let (volume, _) = statvfs(dir.parent()?)?;
    (size < volume).then(|| size - free)
}

/// What [`adopt`] did with a box's directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adopted {
    /// The box is read from its quota from now on, as project `id`.
    Quota { id: u32 },
    /// The filesystem keeps no projects here; the box is walked, as on sbx.
    Unsupported,
    /// The filesystem keeps projects but the box could not be given one, or its project could not
    /// be given a limit, so it is walked; the reason, for a person to read.
    Walked(String),
}

/// Give a box's directory its project, and the project its limit, so that [`box_bytes`] can read
/// it. Run as the box is made, before anything is written in it, and at each start, which is when
/// a box made before this existed, or moved to a new volume, is caught up. Idempotent: a box
/// already in its project costs one `ioctl` and one `statfs`, and the limit is written only when
/// it is not the one wanted.
///
/// **Its existing files first, the directory last.** A file keeps the project it was made with, so
/// a box that already holds files needs each of them moved into its project, and one that cannot
/// be (owned by somebody else) would be charged to nobody. The directory's own flag is what
/// [`box_bytes`] reads, so it is set only once every file under it is in: a box partly moved is
/// walked, never under-counted. A start runs this before the session, so nothing in the box is
/// writing meanwhile.
///
/// **A box that already holds as much as its limit would be is not given one**, and is walked: over
/// the limit, it could write nothing, and would not start. A later start, once it holds less, puts
/// it in. Its allowance has no part in this: that is asked about, and stops no write.
///
/// `volume_mib` is the size of the volume, and `floor_mib` what the fleet guard keeps free on it.
pub fn adopt(dir: &Path, volume_mib: u64, floor_mib: u64) -> Adopted {
    let Some(id) = project_for(dir) else {
        return Adopted::Unsupported;
    };
    let Some(root) = open_entry(dir) else {
        return Adopted::Unsupported;
    };
    let Some(attr) = get_attr(&root) else {
        return Adopted::Unsupported;
    };
    let tagged = attr.projid == id && attr.xflags & FS_XFLAG_PROJINHERIT != 0;
    if !tagged {
        match tag_tree(dir, id) {
            Ok(held) if held >= hard_kib(volume_mib, floor_mib) * 1024 => {
                return Adopted::Walked(format!(
                    "{} holds {:.1} GB, as much as a box may hold on this disk, so for now it is \
                     measured by walking it",
                    dir.display(),
                    held as f64 / (1024.0 * 1024.0 * 1024.0),
                ))
            }
            Ok(_) => {}
            Err(Some(why)) => return Adopted::Walked(why),
            Err(None) => return Adopted::Unsupported,
        }
        match set_project(&root, id, true) {
            Ok(()) => {}
            Err(e) if no_projects(&e) => return Adopted::Unsupported,
            Err(e) => {
                return Adopted::Walked(format!(
                    "{} could not be given its project: {e}",
                    dir.display()
                ))
            }
        }
    }
    match limit(dir, id, volume_mib, floor_mib) {
        Ok(()) => Adopted::Quota { id },
        Err(why) => Adopted::Walked(why),
    }
}

/// [`adopt`] for a box's directory on the volume it is on: the volume's size read where the box
/// is, and the floor worked out from it.
///
/// Only on a machine this process may change: the limit is the filesystem's, set as root and kept
/// after the directory is gone. A test with a volume of its own installs a stand-in to say so.
pub fn adopt_box(dir: &Path) -> Adopted {
    if !crate::place::may_change_this_machine() {
        return Adopted::Unsupported;
    }
    let Some((volume, _)) = dir.parent().and_then(statvfs) else {
        return Adopted::Unsupported;
    };
    let volume_mib = volume / (1024 * 1024);
    adopt(dir, volume_mib, fleet_floor_mib(volume_mib))
}

/// Move every entry under `dir` (not `dir` itself) into project `id`: no link followed, one device.
/// `Err(None)` when an entry says the filesystem has no projects at all, which the first one tried
/// already says. The bytes they occupy, each file once however many names it has.
fn tag_tree(dir: &Path, id: u32) -> Result<u64, Option<String>> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::symlink_metadata(dir)
        .map_err(|e| Some(e.to_string()))?
        .dev();
    let mut stack = vec![dir.to_path_buf()];
    let mut refused: Vec<String> = Vec::new();
    let mut held = 0;
    let mut linked = std::collections::HashSet::new();
    while let Some(at) = stack.pop() {
        let Ok(kids) = std::fs::read_dir(&at) else {
            refused.push(format!("{} (unreadable)", at.display()));
            continue;
        };
        for kid in kids.flatten() {
            let path = kid.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.dev() != dev || meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() || meta.nlink() == 1 || linked.insert(meta.ino()) {
                held += meta.blocks() * 512;
            }
            let Some(file) = open_entry(&path) else {
                // A socket, which has no blocks to charge, or something skein may not read, such as a
                // container's private folder: walking the box could not see into that either.
                continue;
            };
            match set_project(&file, id, meta.is_dir()) {
                Ok(()) => {}
                Err(e) if no_projects(&e) => return Err(None),
                Err(e) => refused.push(format!("{} ({e})", path.display())),
            }
            if meta.is_dir() {
                stack.push(path);
            }
        }
    }
    match refused.len() {
        0 => Ok(held),
        n => Err(Some(format!(
            "{n} entries under {} could not be moved into its project, so it is still measured by \
             walking it: {}",
            dir.display(),
            refused.into_iter().take(3).collect::<Vec<_>>().join(", ")
        ))),
    }
}

/// The limit every box's project is given: the volume less the floor.
fn hard_kib(volume_mib: u64, floor_mib: u64) -> u64 {
    volume_mib.saturating_sub(floor_mib).max(1) * 1024
}

/// Give project `id` its block hard limit, the volume less the floor, unless `statfs` already
/// answers with it. Writing a limit needs `CAP_SYS_ADMIN`, so it is `sudo -n setquota`, the one
/// privileged step; a sudo that wants a password refuses at once rather than waiting.
fn limit(dir: &Path, id: u32, volume_mib: u64, floor_mib: u64) -> Result<(), String> {
    let hard_kib = hard_kib(volume_mib, floor_mib);
    if let Some((size, _)) = statvfs(dir) {
        // The limit already in place, to the block: nothing to write.
        if size.abs_diff(hard_kib * 1024) < 64 * 1024 {
            return Ok(());
        }
    }
    let mount = mount_point(dir).ok_or_else(|| format!("{} has no mount", dir.display()))?;
    let out = std::process::Command::new("sudo")
        .arg("-n")
        .arg("setquota")
        .arg("-P")
        .arg(id.to_string())
        .args(["0", &hard_kib.to_string(), "0", "0"])
        .arg(&mount)
        .output()
        .map_err(|e| format!("`sudo -n setquota` could not run: {e}"))?;
    match out.status.success() {
        true => Ok(()),
        false => Err(format!(
            "the disk of {} is still measured by walking it: `sudo -n setquota -P {id} 0 {hard_kib} \
             0 0 {}` failed: {}",
            dir.display(),
            mount.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

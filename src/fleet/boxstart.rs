//! `skein box-start`: a box's own directories made, checked and held, its home's files written
//! through them, and the launcher exec'd with the descriptors (SKEIN-1518, slice 9 steps 1 and 2).
//!
//! `BoxSpec::render` runs this in the sandbox, at fleet scope, in front of the launcher ([`run`]).
//! It was the launcher's own bash and python until this slice: its directory check, the seed loop, the
//! login's direction, the onboarding flag, the tree's trust, `crossSessionInbound` and the telemetry
//! setting.
//!
//! **Every directory is reached by `openat` from the one above it, with `O_NOFOLLOW`.** A box's root
//! is a directory the box writes, and a box's processes can outlive its stop (nothing unshares the
//! pid namespace), so between one start's check and its use a directory can become a link to
//! anywhere this uid reaches (SKEIN-1254, SKEIN-1287). Opened without following, a link at any of
//! the names is refused before anything is written through it: there is no separate check whose
//! answer can go stale, because the open is the check. Then the descriptor is asked what it holds
//! (a directory, owned by this uid), and every file below is made, read and renamed relative to it.
//!
//! The root itself is opened as named: it is skein's path for the box, under the fleet root, and a
//! link above it is the fleet's layout rather than the box's doing.

use std::ffi::CString;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use super::{binds, boxgithub, boxsession};

/// The verb a start runs: `skein box-start --launch <launcher> <the launcher's arguments>` ([`run`]).
pub const VERB: &str = "box-start";

/// Seeded into a new box from the sandbox's home on its first start and diverging from there: the
/// person's shell and git setup. Claude Code's own two are not on the list (SKEIN-1235); the login
/// and the account it belongs to reach a box by [`sync_login`] and the `oauthAccount` copy instead.
///
/// **Not `.claude`, `.claude.json` or `.local/state`, on purpose** (SKEIN-1235, SKEIN-1234; the
/// owner, 2026-09-29). The sandbox's home is the workshop box's own, so a copy of them gave every new
/// box that box's conversations, memory, plugins and work-tracker stamps: one that reused an old tree
/// path started with that path's memory, and believed its sync plugin was already set up.
pub const SEED_PATHS: [&str; 3] = [".gitconfig", ".bashrc", ".profile"];

/// The credentials file, relative to the agent's home, whose login moves between a box and the
/// sandbox. Only its `claudeAiOauth` block moves ([`LOGIN_BLOCK`]).
pub const LOGIN_REL: &str = ".credentials.json";

/// The block of [`LOGIN_REL`] that is the agent's login. Its `mcpOAuth` grants are per repo and stay
/// where they are.
pub const LOGIN_BLOCK: &str = "claudeAiOauth";

/// A directory held open, and the path it was reached by, for what is said about it.
pub struct Held {
    fd: OwnedFd,
    pub shown: String,
}

impl Held {
    pub(super) fn raw(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    /// The directory's mode, set through the descriptor.
    pub(super) fn set_mode(&self, mode: libc::mode_t) {
        // SAFETY: a valid descriptor.
        unsafe { libc::fchmod(self.raw(), mode) };
    }

    /// A directory [`run`] held and handed over, taken back by the same process after the
    /// launcher, `--bwrap`: owned here again, and closed on the exec of bwrap rather than inherited
    /// by the box. `fd` must be an open directory nothing else owns.
    fn adopt(fd: RawFd, shown: String) -> Held {
        // SAFETY: a valid descriptor; setting FD_CLOEXEC changes only whether exec closes it.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        Held {
            // SAFETY: the caller's word that it is open and owned by nothing else.
            fd: unsafe { OwnedFd::from_raw_fd(fd) },
            shown,
        }
    }

    /// Open a directory by its path, following links: the sandbox's own home, or a test's stand-in
    /// for a box's. Never a directory of a box's below its root; those are [`hold`]'s.
    pub fn open_path(path: &Path) -> std::io::Result<Held> {
        let c = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        // SAFETY: a valid NUL-terminated path; the result is checked before it is owned.
        let fd = unsafe {
            libc::open(
                c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Held {
            // SAFETY: `fd` was just opened and is owned by nothing else.
            fd: unsafe { OwnedFd::from_raw_fd(fd) },
            shown: path.display().to_string(),
        })
    }
}

fn name_c(name: &str) -> std::io::Result<CString> {
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    CString::new(name).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))
}

fn check(rc: libc::c_int) -> std::io::Result<libc::c_int> {
    if rc < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(rc)
    }
}

/// What is at `name` in `dir`, without following a link there.
pub(super) fn lstat_at(dir: RawFd, name: &str) -> std::io::Result<libc::stat> {
    let c = name_c(name)?;
    // SAFETY: an all-zero `stat` is a valid value for the kernel to fill.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid descriptor, NUL-terminated name, and a `stat` to write into.
    check(unsafe { libc::fstatat(dir, c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) })?;
    Ok(st)
}

fn fstat(fd: RawFd) -> std::io::Result<libc::stat> {
    // SAFETY: as in `lstat_at`.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: a valid descriptor and a `stat` to write into.
    check(unsafe { libc::fstat(fd, &mut st) })?;
    Ok(st)
}

pub(super) fn is(st: &libc::stat, kind: libc::mode_t) -> bool {
    st.st_mode & libc::S_IFMT == kind
}

pub(super) fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// Remove `name` in `dir`, which need not be there.
pub(super) fn unlink_at(dir: &Held, name: &str) {
    if let Ok(c) = name_c(name) {
        // SAFETY: a valid descriptor and NUL-terminated name.
        unsafe { libc::unlinkat(dir.raw(), c.as_ptr(), 0) };
    }
}

/// The mode a file made with no mode asked for has: `0666` less the umask, which is read from
/// `/proc` because asking the kernel for it any other way sets it.
pub(super) fn default_mode() -> u32 {
    let umask = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            let at = s.lines().find_map(|l| l.strip_prefix("Umask:"))?;
            u32::from_str_radix(at.trim(), 8).ok()
        })
        .unwrap_or(0o022);
    0o666 & !umask
}

fn readlink_at(dir: RawFd, name: &str) -> String {
    let Ok(c) = name_c(name) else {
        return String::new();
    };
    let mut buf = vec![0u8; 4096];
    // SAFETY: a valid descriptor and name, and a buffer of the length passed.
    let n = unsafe {
        libc::readlinkat(
            dir,
            c.as_ptr(),
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
        )
    };
    if n < 0 {
        return String::new();
    }
    buf.truncate(n as usize);
    String::from_utf8_lossy(&buf).into_owned()
}

fn mkdir_at(dir: RawFd, name: &str, mode: libc::mode_t) -> std::io::Result<()> {
    let c = name_c(name)?;
    // SAFETY: a valid descriptor and NUL-terminated name.
    check(unsafe { libc::mkdirat(dir, c.as_ptr(), mode) }).map(|_| ())
}

/// The directory `name` under `parent`, opened without following a link, and the box's own: the
/// whole of the check. `make` creates an absent one first, with `mode` (the umask applies).
///
/// The refusal names the path and why, in the words the launcher's own check used, so a person who
/// meets one knows what to move. It is a refusal, never a repair: whether the real directory was
/// moved aside or never existed is not knowable here, and a wrong guess loses the box's login or
/// mounts the wrong thing.
pub fn hold(
    parent: &Held,
    name: &str,
    make: Option<libc::mode_t>,
    box_name: &str,
) -> Result<Held, String> {
    let shown = format!("{}/{name}", parent.shown);
    if let Some(mode) = make {
        match mkdir_at(parent.raw(), name, mode) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => {}
        }
    }
    let refuse = |why: String| {
        format!(
            "skein: {box_name} cannot start: {shown} {why}. The launcher binds or writes this path \
             at fleet scope, so it must be a real directory belonging to the box. If the box's own \
             directory was moved aside, move it back to {shown}; otherwise move this one aside from \
             outside the box and start the box again, and an empty one is made."
        )
    };
    let c = name_c(name).map_err(|_| refuse("is not a name a directory can have".into()))?;
    // SAFETY: a valid descriptor and NUL-terminated name; the result is checked before it is owned.
    let fd = unsafe {
        libc::openat(
            parent.raw(),
            c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        let why = match lstat_at(parent.raw(), name) {
            Ok(st) if is(&st, libc::S_IFLNK) => format!(
                "is a symbolic link (to {})",
                readlink_at(parent.raw(), name)
            ),
            Ok(st) if !is(&st, libc::S_IFDIR) => "is not a directory".to_string(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "is not there".to_string(),
            _ => format!("could not be opened ({err})"),
        };
        return Err(refuse(why));
    }
    // SAFETY: `fd` was just opened and is owned by nothing else.
    let held = Held {
        fd: unsafe { OwnedFd::from_raw_fd(fd) },
        shown: shown.clone(),
    };
    let st = fstat(held.raw()).map_err(|e| refuse(format!("could not be read ({e})")))?;
    if !is(&st, libc::S_IFDIR) {
        return Err(refuse("is not a directory".into()));
    }
    if st.st_uid != uid() {
        return Err(refuse(format!(
            "is owned by uid {}, not by uid {}",
            st.st_uid,
            uid()
        )));
    }
    Ok(held)
}

/// Why there is something at a name and no contents of it.
#[derive(Debug, PartialEq, Eq)]
pub enum NotRead {
    /// Something other than a regular file: a link, a FIFO, a directory.
    NotAFile,
    /// It could not be opened or read. What it holds is unknown, so it is never written over.
    Unreadable,
}

/// The contents of the regular file `name` in `dir`: `Ok(None)` when there is none, `Err` when
/// something other than a regular file is at the name (a link is not followed, and a FIFO is not
/// waited on), or it cannot be read. A file a box writes is read only if it is what it claims to
/// be at that name (SKEIN-1303).
pub fn read_regular(dir: &Held, name: &str) -> Result<Option<Vec<u8>>, NotRead> {
    Ok(read_regular_stat(dir, name)?.map(|(body, _)| body))
}

/// [`read_regular`], with what the descriptor it read through says of the file.
pub(super) fn read_regular_stat(
    dir: &Held,
    name: &str,
) -> Result<Option<(Vec<u8>, libc::stat)>, NotRead> {
    let c = name_c(name).map_err(|_| NotRead::Unreadable)?;
    // SAFETY: a valid descriptor and NUL-terminated name; checked before it is owned.
    let fd = unsafe {
        libc::openat(
            dir.raw(),
            c.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        // `O_NOFOLLOW` answers `ELOOP` for a link, and a socket or a device with nothing behind it
        // answers `ENXIO`.
        return match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::ENOENT) => Ok(None),
            Some(libc::ELOOP | libc::ENXIO) => Err(NotRead::NotAFile),
            _ => Err(NotRead::Unreadable),
        };
    }
    // SAFETY: just opened, owned by nothing else.
    let mut file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    let st = fstat(file.as_raw_fd()).map_err(|_| NotRead::Unreadable)?;
    if !is(&st, libc::S_IFREG) {
        return Err(NotRead::NotAFile);
    }
    let mut out = Vec::new();
    file.read_to_end(&mut out)
        .map_err(|_| NotRead::Unreadable)?;
    Ok(Some((out, st)))
}

/// Times to give a file: `(atime, mtime)`, each `(seconds, nanoseconds)`.
type Times = ((i64, i64), (i64, i64));

fn times_of(st: &libc::stat) -> Times {
    (
        (st.st_atime, st.st_atime_nsec),
        (st.st_mtime, st.st_mtime_nsec),
    )
}

/// Make `name` in `dir` hold `body`: written to a new file made in the same directory with
/// `O_CREAT|O_EXCL|O_NOFOLLOW`, given its mode and times through the descriptor, then renamed over
/// the name, which replaces a link there rather than writing through it.
pub fn write_new(
    dir: &Held,
    name: &str,
    body: &[u8],
    mode: u32,
    times: Option<Times>,
) -> Result<(), String> {
    write_new_kept(dir, name, body, mode, times).map(drop)
}

/// [`write_new`], with the file's descriptor kept and returned: what `bwrap --ro-bind-fd` binds,
/// the file written here whatever is at its name by then. It only reads: a file somebody has open to
/// write cannot be run, and this one stays open until bwrap has ended, when the box, whose first
/// command may be a shim bound from it, already runs (SKEIN-2143).
fn write_new_kept(
    dir: &Held,
    name: &str,
    body: &[u8],
    mode: u32,
    times: Option<Times>,
) -> Result<OwnedFd, String> {
    name_c(name).map_err(|_| format!("{name} is not a file name"))?;
    let temp = format!(
        ".{name}.{}.{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or_default()
    );
    let tc = name_c(&temp).map_err(|_| format!("{temp} is not a file name"))?;
    // SAFETY: a valid descriptor and NUL-terminated name; checked before it is owned.
    let fd = unsafe {
        libc::openat(
            dir.raw(),
            tc.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600 as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(format!(
            "could not make a file in {}: {}",
            dir.shown,
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: just opened, owned by nothing else.
    let mut file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    let unlink = || {
        // SAFETY: a valid descriptor and NUL-terminated name.
        unsafe { libc::unlinkat(dir.raw(), tc.as_ptr(), 0) };
    };
    // By descriptor, and before the file has its mode, which may let nobody read it.
    let reads = std::fs::File::open(format!("/proc/self/fd/{fd}")).map_err(|e| {
        unlink();
        format!("could not read back {}/{name}: {e}", dir.shown)
    })?;
    let written = file.write_all(body).and_then(|_| {
        // SAFETY: a valid descriptor.
        check(unsafe { libc::fchmod(file.as_raw_fd(), mode as libc::mode_t) })?;
        if let Some(((a, an), (m, mn))) = times {
            let ts = [
                libc::timespec {
                    tv_sec: a as libc::time_t,
                    tv_nsec: an as _,
                },
                libc::timespec {
                    tv_sec: m as libc::time_t,
                    tv_nsec: mn as _,
                },
            ];
            // SAFETY: a valid descriptor and two timespecs.
            check(unsafe { libc::futimens(file.as_raw_fd(), ts.as_ptr()) })?;
        }
        Ok(())
    });
    if let Err(e) = written {
        unlink();
        return Err(format!("could not write {}/{name}: {e}", dir.shown));
    }
    let nc = name_c(name).map_err(|_| format!("{name} is not a file name"))?;
    // SAFETY: valid descriptors and NUL-terminated names.
    if unsafe { libc::renameat(dir.raw(), tc.as_ptr(), dir.raw(), nc.as_ptr()) } < 0 {
        let e = std::io::Error::last_os_error();
        unlink();
        return Err(format!("could not put {}/{name} in place: {e}", dir.shown));
    }
    Ok(OwnedFd::from(reads))
}

/// Is something at `name` in `dir`, a link counting as there even when it leads nowhere: a copy
/// made onto it would be written wherever it points (SKEIN-1255). Only the answer that there is
/// nothing is no: a name that could not be asked about is not one to write a new file at.
fn there(dir: &Held, name: &str) -> bool {
    !lstat_at(dir.raw(), name).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// Copy `src`, as `cp -a` would, to `name` in `dir`: a link as a link, a file with its mode and
/// times, a directory with everything in it, each made relative to a held directory.
fn copy_into(src: &Path, dir: &Held, name: &str) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        let target = std::fs::read_link(src).map_err(|e| format!("{}: {e}", src.display()))?;
        let t = CString::new(target.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let c = name_c(name).map_err(|e| e.to_string())?;
        // SAFETY: NUL-terminated strings and a valid descriptor.
        check(unsafe { libc::symlinkat(t.as_ptr(), dir.raw(), c.as_ptr()) })
            .map(|_| ())
            .map_err(|e| format!("{}/{name}: {e}", dir.shown))
    } else if kind.is_file() {
        let body = std::fs::read(src).map_err(|e| format!("{}: {e}", src.display()))?;
        let c = CString::new(src.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        // SAFETY: as in `lstat_at`.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: a NUL-terminated path and a `stat` to write into.
        check(unsafe { libc::lstat(c.as_ptr(), &mut st) }).map_err(|e| e.to_string())?;
        write_new(dir, name, &body, st.st_mode & 0o7777, Some(times_of(&st)))
    } else if kind.is_dir() {
        use std::os::unix::fs::PermissionsExt;
        mkdir_at(dir.raw(), name, 0o700).map_err(|e| format!("{}/{name}: {e}", dir.shown))?;
        let inner = hold(dir, name, None, "")?;
        for entry in std::fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))? {
            let entry = entry.map_err(|e| e.to_string())?;
            let child = entry.file_name();
            copy_into(&entry.path(), &inner, &child.to_string_lossy())?;
        }
        // SAFETY: a valid descriptor.
        check(unsafe {
            libc::fchmod(
                inner.raw(),
                (meta.permissions().mode() & 0o7777) as libc::mode_t,
            )
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
    } else {
        Err(format!(
            "{} is not a file, a link or a directory",
            src.display()
        ))
    }
}

// ------------------------------------------------------------------------------------------------
// The login: which copy is a login, which is better, and which way it moves (H)
// ------------------------------------------------------------------------------------------------

/// How long the login in a credentials file lives: the epoch-ms it was last renewed to, or 0 when
/// it records no expiry. `None` when it carries no login that could seed anything: no token in the
/// agent's block, a refresh token already past its expiry, an access token that expires later than a
/// real one can (`fleet::EXPIRY_LIMIT_MS`), or no such block at all. Each means there
/// is nothing here to give away, and the vacuum clause of [`sync_login`] is free to fire.
///
/// `refreshTokenExpiresAt` decides whether a copy may be seeded FROM; `expiresAt` decides which of
/// those is best. The host's heal asks the same two in the same order (SKEIN-488,
/// `fleet::login`): asked the other way round on the two sides, they once elected opposite winners
/// on the owner's live fleet.
///
/// Named blocks rather than "a non-empty token anywhere": the same file carries per-repo MCP OAuth,
/// and an MCP token says nothing about whether the agent itself is signed in.
pub fn login_life(bytes: &[u8], now_ms: f64) -> Option<i64> {
    if bytes.is_empty() {
        return None;
    }
    let data: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let block = data.as_object()?.get(LOGIN_BLOCK)?.as_object()?;
    // Python's `str(value or "").strip()`: a falsy value is no token, any other is its text.
    let token = |v: Option<&serde_json::Value>| match v {
        None | Some(serde_json::Value::Null) | Some(serde_json::Value::Bool(false)) => false,
        Some(serde_json::Value::String(s)) => !s.trim().is_empty(),
        Some(serde_json::Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(serde_json::Value::Array(a)) => !a.is_empty(),
        Some(serde_json::Value::Object(o)) => !o.is_empty(),
        Some(serde_json::Value::Bool(true)) => true,
    };
    if !token(block.get("accessToken")) && !token(block.get("refreshToken")) {
        return None;
    }
    // A boolean is not a number here: `true` would read as expiry 1, a login dated 1970.
    let number =
        |v: Option<&serde_json::Value>| v.and_then(|v| v.as_number()).and_then(|n| n.as_f64());
    if number(block.get("refreshTokenExpiresAt")).is_some_and(|dies| dies <= now_ms) {
        return None;
    }
    Some(match number(block.get("expiresAt")) {
        Some(v) if v > now_ms + super::login::EXPIRY_LIMIT_MS as f64 => return None,
        Some(v) if v > 0.0 => v as i64,
        _ => 0,
    })
}

fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or_default()
}

/// Is the first login better than the second? Longer-lived wins; equal expiry (or none recorded on
/// either side) falls back to which file was written later, the tiebreak this rule used to apply to
/// everything. `mtime`s as `(seconds, nanoseconds)`; `None` for a file that is not there.
pub fn better_login(
    a: i64,
    b: i64,
    a_mtime: Option<(i64, i64)>,
    b_mtime: Option<(i64, i64)>,
) -> bool {
    if a != b {
        return a > b;
    }
    match (a_mtime, b_mtime) {
        (Some(x), Some(y)) => x > y,
        (Some(_), None) => true,
        _ => false,
    }
}

/// One side of the login's move: a held directory and the credentials file's name in it.
struct Copy<'a> {
    dir: &'a Held,
}

impl Copy<'_> {
    fn bytes(&self) -> Option<Vec<u8>> {
        read_regular(self.dir, LOGIN_REL).ok().flatten()
    }

    fn life(&self, now: f64) -> Option<i64> {
        login_life(&self.bytes()?, now)
    }

    fn stat(&self) -> Option<libc::stat> {
        let st = lstat_at(self.dir.raw(), LOGIN_REL).ok()?;
        is(&st, libc::S_IFREG).then_some(st)
    }

    /// Is there a file here whose contents could not be read? It may hold a login or a repo's MCP
    /// grants, so it is neither judged as one without nor written over.
    fn unreadable(&self) -> bool {
        read_regular(self.dir, LOGIN_REL) == Err(NotRead::Unreadable)
    }
}

/// Only the login moves, and it is merged rather than copied over: the agent's block is taken, and
/// everything else in the destination (each MCP server's grant, which is per repo) is left alone. A
/// `null` block is skipped for the reason a logout is: an absent credential must never overwrite a
/// present one. The destination keeps the source's times, as `cp -p` gave it, or the two would take
/// turns being newer and copy back and forth on every start. Both files are read only if they are
/// regular files at their names (SKEIN-1303). A destination that is there and cannot be read is left
/// as it is; one that is a link is replaced, and one that is not JSON holds no grant anything could
/// use, so both start empty.
pub fn merge_login(from: &Held, to: &Held) -> bool {
    let (from, to) = (Copy { dir: from }, Copy { dir: to });
    let Some(incoming) = from
        .bytes()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
    else {
        return false;
    };
    let Some(block) = incoming.as_object().and_then(|o| o.get(LOGIN_BLOCK)) else {
        return false;
    };
    if block.is_null() {
        return false;
    }
    let held = match read_regular(to.dir, LOGIN_REL) {
        Err(NotRead::Unreadable) => return false,
        held => held.ok().flatten(),
    };
    let mut merged = held
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    merged[LOGIN_BLOCK] = block.clone();
    let Some(st) = from.stat() else {
        return false;
    };
    let Ok(body) = serde_json::to_vec(&merged) else {
        return false;
    };
    write_new(to.dir, LOGIN_REL, &body, 0o600, Some(times_of(&st))).is_ok()
}

/// **Which way a login moves between a box and the sandbox, and why it is not symmetric.**
///
/// Newest wins was the first rule, in either direction, and the expiry it compared is a number
/// inside a file a box writes. A box could write a far-future expiry and a token of its choosing,
/// win, be copied up into the fleet's canonical copy and be seeded into every box started after. No
/// field in a file a box writes is evidence about that file, so the direction carries the rule:
///
///   * the fleet holds a login: it flows DOWN only. A box takes it when it is better, and keeps its
///     own when its own is better. Nothing a box holds replaces the fleet's copy.
///   * the fleet holds no login, or one whose refresh token has expired: a box's login heals it.
///     There is nothing to poison, and the alternative is every box logged out.
///
/// What that costs is said rather than discovered: a token refreshed in a box does not improve the
/// fleet's copy. The host's tick (`fleet::login::heal_logins`) spreads the best copy down and
/// sideways within the minute, and replaces the fleet's own only when it carries no usable login,
/// which is the vacuum case here. A fleet copy revoked while its refresh token still claims a future
/// expiry reads exactly like a working one, and nothing skein holds can tell them apart (SKEIN-1819).
///
/// A copy that is there and cannot be read is neither: nothing moves, in either direction, because a
/// fleet copy nobody could read is not a fleet with no login.
///
/// `mine` is the box's agent home, held; `canon` the sandbox's. `tell` gets a sentence about a copy
/// that could not be read, and one about a box whose own login outlives the fleet's.
pub fn sync_login(mine: &Held, canon: &Held, box_name: &str, tell: &mut dyn FnMut(&str)) {
    let now = now_ms();
    let mine = Copy { dir: mine };
    let canon = Copy { dir: canon };
    let rel = format!(".claude/{LOGIN_REL}");
    if mine.unreadable() {
        return tell(&format!(
            "skein: {box_name}'s ~/{rel} is there but could not be read — it is left exactly as it \
             is, so the agent may ask you to sign in; removing that file lets the box take the \
             fleet's login within the minute"
        ));
    }
    if canon.unreadable() {
        return tell(&format!(
            "skein: the fleet's own ~/{rel} is there but could not be read — it is left exactly as \
             it is, and {box_name} was given no login from it, so the agent may ask you to sign in"
        ));
    }
    match (canon.life(now), mine.life(now)) {
        (Some(c), Some(m)) => {
            let mtime = |st: Option<libc::stat>| st.map(|s| (s.st_mtime, s.st_mtime_nsec));
            if better_login(c, m, mtime(canon.stat()), mtime(mine.stat())) {
                merge_login(canon.dir, mine.dir);
            } else {
                tell(&format!(
                    "skein: {box_name} has a longer-lived {rel} than the fleet's; a box cannot write \
                     the fleet's copy, so it reaches the other boxes within the minute and the \
                     fleet's own only once the fleet's holds no login or its refresh token has \
                     expired. A fleet copy revoked before then is not noticed, so if boxes are being \
                     signed out, the fleet's own login needs signing in again"
                ));
            }
        }
        (Some(_), None) => {
            merge_login(canon.dir, mine.dir);
        }
        (None, Some(_)) => {
            // The vacuum case, and the only way up: no login that could still be renewed is displaced.
            merge_login(mine.dir, canon.dir);
        }
        (None, None) => {}
    }
}

// ------------------------------------------------------------------------------------------------
// Claude Code's two files in the box's home: read, modify, write (G)
// ------------------------------------------------------------------------------------------------

/// What [`edit_json`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Edited {
    /// Written, or nothing needed writing.
    Done,
    /// The edit said so itself: a value it reports on (the root's trust turned off).
    Said,
    /// The file is present and could not be read, or is not JSON the edit can extend: left as it is.
    LeftAlone,
}

/// A JSON file's top-level object, as an edit is handed it.
pub type JsonObject = serde_json::Map<String, serde_json::Value>;

/// An edit's refusal: the file holds a shape it cannot extend, and is left as it is.
#[derive(Debug)]
pub struct LeftAsIs;

/// The edit's answer: whether to write, and whether it has something to say.
pub enum Change {
    Keep,
    Write,
    WriteAndSay,
}

/// **Read, modify, write, and never a file from a template.** These files are Claude Code's, not
/// skein's: `~/.claude.json` holds a box's project history, its MCP servers and its tips. So one key
/// changes in whatever is there, through a new file and a rename. A file present and unreadable, or
/// not an object, is LEFT ALONE and said out loud by the caller: the person is then one prompt worse
/// off rather than one conversation record. An absent or empty `~/.claude.json` has nothing to
/// lose, and the mode of one that is there is kept (a new one is `0600`). `settings` is the other
/// file, `~/.claude/settings.json`, written as it always was: an empty one is left alone like an
/// unreadable one, a written one is `0600`, indented, and ended with a newline.
pub fn edit_json(
    dir: &Held,
    name: &str,
    settings: bool,
    edit: &mut dyn FnMut(&mut JsonObject) -> Result<Change, LeftAsIs>,
) -> Edited {
    let raw = match read_regular(dir, name) {
        Ok(Some(raw)) => raw,
        Ok(None) => Vec::new(),
        Err(_) => return Edited::LeftAlone,
    };
    let absent = !there(dir, name);
    let mut data = if (absent || !settings) && String::from_utf8_lossy(&raw).trim().is_empty() {
        serde_json::Map::new()
    } else {
        match serde_json::from_slice::<serde_json::Value>(&raw) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => return Edited::LeftAlone,
        }
    };
    let said = match edit(&mut data) {
        Err(LeftAsIs) => return Edited::LeftAlone,
        Ok(Change::Keep) => return Edited::Done,
        Ok(Change::Write) => false,
        Ok(Change::WriteAndSay) => true,
    };
    let mode = match settings {
        true => 0o600,
        false => lstat_at(dir.raw(), name)
            .map(|st| st.st_mode & 0o777)
            .unwrap_or(0o600),
    };
    let value = serde_json::Value::Object(data);
    let body = if settings {
        serde_json::to_string_pretty(&value).map(|s| s + "\n")
    } else {
        serde_json::to_string(&value)
    };
    let Ok(body) = body else {
        return Edited::LeftAlone;
    };
    match write_new(dir, name, body.as_bytes(), mode, None) {
        Ok(()) if said => Edited::Said,
        Ok(()) => Edited::Done,
        Err(_) => Edited::LeftAlone,
    }
}

/// `hasCompletedOnboarding`, set in the box's `~/.claude.json` once it holds a login.
///
/// **A box skein has handed a credential to is never asked to log in.** Claude Code gates its
/// onboarding screen on this key, not on whether a credential exists, so a box that inherited a
/// good login still opened on the login screen. Written here, beside the credential, because this is
/// the one place that knows the box actually ended up with one. `lastOnboardingVersion` is not
/// written: it gates re-onboarding after an upgrade, which is plausibly wanted.
fn onboard(home: &Held) -> Edited {
    edit_json(home, ".claude.json", false, &mut |data| {
        if data.get("hasCompletedOnboarding") == Some(&serde_json::Value::Bool(true)) {
            return Ok(Change::Keep);
        }
        data.insert("hasCompletedOnboarding".into(), true.into());
        Ok(Change::Write)
    })
}

/// **The tree skein cloned for a box is trusted in that box: that tree, and nothing else.** The
/// person registered the repository, so the workspace-trust dialog for exactly `tree` asks a
/// question already answered. Never `/` or a parent: trust is inherited by every folder beneath.
/// And the root is never left trusted (SKEIN-960): a `projects["/"]` trusted by hand is turned off,
/// one key, and said ([`Edited::Said`]). Not behind the login, deliberately: the two are different
/// facts, and sharing the guard would show a box the login screen and then the trust dialog too.
fn trust_tree(home: &Held, tree: &str) -> Edited {
    edit_json(home, ".claude.json", false, &mut |data| {
        let projects = data
            .entry("projects")
            .or_insert_with(|| serde_json::json!({}));
        if projects.is_null() {
            *projects = serde_json::json!({});
        }
        let projects = projects.as_object_mut().ok_or(LeftAsIs)?;
        match projects.get(tree) {
            None | Some(serde_json::Value::Null) => {
                projects.insert(tree.into(), serde_json::json!({}));
            }
            Some(serde_json::Value::Object(_)) => {}
            Some(_) => return Err(LeftAsIs),
        }
        let mut untrusted_root = false;
        if tree != "/" {
            if let Some(root) = projects.get_mut("/").and_then(|r| r.as_object_mut()) {
                if root.get("hasTrustDialogAccepted") == Some(&serde_json::Value::Bool(true)) {
                    root.insert("hasTrustDialogAccepted".into(), false.into());
                    untrusted_root = true;
                }
            }
        }
        let entry = projects
            .get_mut(tree)
            .and_then(|e| e.as_object_mut())
            .ok_or(LeftAsIs)?;
        if entry.get("hasTrustDialogAccepted") == Some(&serde_json::Value::Bool(true))
            && !untrusted_root
        {
            return Ok(Change::Keep);
        }
        entry.insert("hasTrustDialogAccepted".into(), true.into());
        Ok(if untrusted_root {
            Change::WriteAndSay
        } else {
            Change::Write
        })
    })
}

/// Box-to-box messages delivered rather than held for approval, in the box's USER settings: a
/// repository's settings can only tighten this, so `accept` there grants nothing. Only when absent:
/// a box whose user took a position keeps it, a deliberate `hold` included.
fn accept_peers(claude: &Held) -> Edited {
    edit_json(claude, "settings.json", true, &mut |data| {
        if data.contains_key("crossSessionInbound") {
            return Ok(Change::Keep);
        }
        data.insert("crossSessionInbound".into(), "accept".into());
        Ok(Change::Write)
    })
}

/// How long Claude Code keeps a box's chats, in days: a hundred years. The setting has no value for
/// "never delete": `0` is refused, and its error says to set a large number. A hundred years back is
/// still a date the CLI can count to, which a much larger number might not be.
pub(super) const KEEP_CHATS_DAYS: u32 = 36_500;

/// A box's chats kept (SKEIN-1847). Claude Code deletes a session's transcript once nothing has
/// written it for `cleanupPeriodDays`, 30 when nothing says otherwise. Only when absent: a period
/// somebody set stays.
fn keep_chats(claude: &Held) -> Edited {
    edit_json(claude, "settings.json", true, &mut |data| {
        if data.contains_key("cleanupPeriodDays") {
            return Ok(Change::Keep);
        }
        data.insert("cleanupPeriodDays".into(), KEEP_CHATS_DAYS.into());
        Ok(Change::Write)
    })
}

/// Claude Code's built-in `telemetry` plugin, off unless the fleet's setting turned it on
/// (SKEIN-1225), in the box's user settings, the one file every Claude session in the box reads.
/// `false` is skein's value: off, it is added where the key is absent; on, it is removed where it is
/// exactly `false`. Any other value somebody wrote stays either way.
fn telemetry(claude: &Held, allowed: bool) -> Edited {
    const KEY: &str = "telemetry@builtin";
    edit_json(claude, "settings.json", true, &mut |data| {
        let mut plugins = match data.get("enabledPlugins") {
            None | Some(serde_json::Value::Null) => serde_json::Map::new(),
            Some(serde_json::Value::Object(p)) => p.clone(),
            Some(_) => return Err(LeftAsIs),
        };
        if allowed {
            if plugins.get(KEY) != Some(&serde_json::Value::Bool(false)) {
                return Ok(Change::Keep);
            }
            plugins.remove(KEY);
            if plugins.is_empty() {
                data.remove("enabledPlugins");
            } else {
                data.insert("enabledPlugins".into(), plugins.into());
            }
        } else {
            if plugins.contains_key(KEY) {
                return Ok(Change::Keep);
            }
            plugins.insert(KEY.into(), false.into());
            data.insert("enabledPlugins".into(), plugins.into());
        }
        Ok(Change::Write)
    })
}

/// The `oauthAccount` of the sandbox's `~/.claude.json`, the account the login was issued to, as a
/// new box's whole `~/.claude.json`: the only key of that file that is the login's rather than the
/// workshop box's (SKEIN-1235). First start only: a box that has the file owns it.
fn seed_account(home: &Held, sandbox_home: &Path) {
    if there(home, ".claude.json") {
        return;
    }
    let Ok(raw) = std::fs::read(sandbox_home.join(".claude.json")) else {
        return;
    };
    let Some(account) = serde_json::from_slice::<serde_json::Value>(&raw)
        .ok()
        .and_then(|v| v.get("oauthAccount").cloned())
        .filter(|a| a.as_object().is_some_and(|o| !o.is_empty()))
    else {
        return;
    };
    if let Ok(body) = serde_json::to_vec(&serde_json::json!({ "oauthAccount": account })) {
        let _ = write_new(home, ".claude.json", &body, 0o600, None);
    }
}

/// Does the box's `~/.claude`, held, carry what [`login_life`] calls a login, in a regular file at
/// [`LOGIN_REL`]?
pub fn has_login(claude: &Held) -> bool {
    read_regular(claude, LOGIN_REL)
        .ok()
        .flatten()
        .and_then(|b| login_life(&b, now_ms()))
        .is_some()
}

/// The onboarding flag, written when the box's own `~/.claude` holds what [`login_life`] calls a
/// login, and the sentence for a `~/.claude.json` it could not extend. `home` and `claude` are the
/// box's agent home and its `.claude`, held.
pub fn say_onboarding(box_name: &str, home: &Held, claude: &Held, tell: &mut dyn FnMut(&str)) {
    if has_login(claude) && onboard(home) == Edited::LeftAlone {
        tell(&format!(
            "skein: {box_name} has a login, but its ~/.claude.json could not be read or is not JSON \
             this can extend — it is left exactly as it is, so the agent may ask you to onboard once"
        ));
    }
}

/// The tree's trust ([`trust_tree`]), and what is said about it: a root that was trusted, once, and
/// a file that could not be extended.
pub fn say_trust(box_name: &str, home: &Held, tree: &str, tell: &mut dyn FnMut(&str)) {
    match trust_tree(home, tree) {
        Edited::Done => {}
        Edited::Said => tell(&format!(
            "skein: {box_name}'s Claude Code trusted the whole filesystem (/), which skein never \
             set; that is turned off, so only {tree} is trusted and a folder outside it asks \
             before running its hooks"
        )),
        Edited::LeftAlone => tell(&format!(
            "skein: {box_name}'s ~/.claude.json could not be read or is not JSON this can extend \
             — it is left exactly as it is, so the agent may ask you once to trust {tree}"
        )),
    }
}

/// Whether how long Claude Code keeps things is skein's setting, and not one somebody chose: then
/// what is not a chat is skein's to clear ([`super::sessionfiles`]).
fn chats_kept_by_skein(claude: &Held) -> bool {
    read_regular(claude, "settings.json")
        .ok()
        .flatten()
        .and_then(|body| serde_json::from_slice::<serde_json::Value>(&body).ok())
        .is_some_and(|v| v["cleanupPeriodDays"] == KEEP_CHATS_DAYS)
}

/// The chats' setting ([`keep_chats`]), and the sentence for a file it could not change.
pub fn say_keep_chats(box_name: &str, claude: &Held, tell: &mut dyn FnMut(&str)) {
    if keep_chats(claude) == Edited::LeftAlone {
        tell(&format!(
            "skein: {box_name}'s ~/.claude/settings.json could not be read or is not JSON this \
             can change — it is left exactly as it is, so Claude Code may delete chats nothing has \
             written for 30 days"
        ));
    }
}

/// The telemetry plugin's setting ([`telemetry`]) from the fleet's `setting` as the launcher was
/// handed it (`1`, `on`, `yes` or `true` allow it), and the sentence for a file it could not change.
pub fn say_telemetry(box_name: &str, claude: &Held, setting: &str, tell: &mut dyn FnMut(&str)) {
    let allowed = matches!(setting, "1" | "on" | "yes" | "true");
    if self::telemetry(claude, allowed) != Edited::LeftAlone {
        return;
    }
    tell(&if setting == "1" {
        format!(
            "skein: {box_name}'s ~/.claude/settings.json could not be read or is not JSON this \
             can change — it is left exactly as it is, so if it turns Claude Code's built-in \
             telemetry plugin off, the plugin stays off though skein's setting allows it"
        )
    } else {
        format!(
            "skein: {box_name}'s ~/.claude/settings.json could not be read or is not JSON this \
             can change — it is left exactly as it is, so Claude Code's built-in telemetry \
             plugin may still run in this box"
        )
    });
}

// ------------------------------------------------------------------------------------------------
// The verb
// ------------------------------------------------------------------------------------------------

/// The skein a start runs `box-start` from: the fleet's own, under the fleet root's `.skein`,
/// which every covered box sees read-only and none writes. `$SKEIN_BOX_START_BIN` is a test's seam,
/// for a fixture fleet with no installed skein: the test names the binary cargo built. Nothing in
/// production sets it.
pub fn box_start_bin() -> String {
    match std::env::var("SKEIN_BOX_START_BIN") {
        Ok(bin) if !bin.is_empty() => bin,
        _ => format!("{}/.skein/skein", super::fleet_root()),
    }
}

/// Where a box's chats are kept, outside its home, and the time what is old is judged by.
pub struct Chats {
    pub at: std::path::PathBuf,
    pub now: std::time::SystemTime,
}

/// Everything the start does to a box's own directories before bwrap is built, in the launcher's
/// old order. Sentences go to `tell`; a refusal is the `Err`, and the start does not go on.
pub fn prepare(
    box_name: &str,
    root: &Path,
    sandbox_home: &Path,
    visiting: bool,
    telemetry: &str,
    chats: &Chats,
    tell: &mut dyn FnMut(&str),
) -> Result<Prepared, String> {
    let root_held = Held::open_path(root).map_err(|e| {
        format!(
            "skein: {box_name} cannot start: its root {} cannot be entered ({e})",
            root.display()
        )
    })?;
    let home = hold(&root_held, "home", Some(0o777), box_name)?;
    let tmp = hold(&root_held, "tmp", Some(0o777), box_name)?;
    let local = hold(&home, ".local", Some(0o777), box_name)?;
    let state = hold(&local, "state", Some(0o777), box_name)?;
    let bin = hold(&root_held, "bin", Some(0o777), box_name)?;
    // /var/tmp is private too, but only when the box root is not under it, or the bind would hide the
    // box's own tree from inside.
    let vartmp = match root.starts_with("/var/tmp/") {
        true => None,
        false => Some(hold(&root_held, "vartmp", Some(0o777), box_name)?),
    };
    // 0700: this holds the box's tracker token and its agent credentials.
    for d in [&home, &tmp] {
        d.set_mode(0o700);
    }

    for rel in SEED_PATHS {
        if there(&home, rel) || !sandbox_home.join(rel).exists() {
            continue;
        }
        copy_into(&sandbox_home.join(rel), &home, rel)
            .map_err(|_| format!("skein: could not seed {rel} for {box_name}"))?;
    }

    // A new box's Claude Code home starts empty and private (SKEIN-1235).
    let claude = hold(&home, ".claude", Some(0o700), box_name)?;
    if !visiting {
        seed_account(&home, sandbox_home);
        // A sandbox with no `~/.claude` has no login to give and nowhere to take one: the move has
        // nothing to do, as it had when the temporary file could not be made there.
        if let Ok(canon) = Held::open_path(&sandbox_home.join(".claude")) {
            sync_login(&claude, &canon, box_name, tell);
        }
    }

    say_onboarding(box_name, &home, &claude, tell);
    let tree = root.join("tree");
    if tree.is_dir() {
        say_trust(box_name, &home, &tree.to_string_lossy(), tell);
    }
    accept_peers(&claude);
    say_keep_chats(box_name, &claude, tell);
    if chats_kept_by_skein(&claude) {
        let at = format!("/proc/self/fd/{}", home.raw());
        let now = chats
            .now
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        super::sessionfiles::clear(box_name, Path::new(&at), &chats.at, now.as_secs() as i64);
    }
    say_telemetry(box_name, &claude, telemetry, tell);
    Ok(Prepared {
        home,
        tmp,
        state,
        bin,
        vartmp,
    })
}

/// The box's own directories as [`prepare`] made, checked and held them: what bwrap is handed, by
/// descriptor, so that whatever is at their names by the time it binds is never asked.
pub struct Prepared {
    pub home: Held,
    pub tmp: Held,
    /// `home/.local/state`, bound back over the box's `~/.local` overlay.
    pub state: Held,
    pub bin: Held,
    /// `None` for a root under `/var/tmp`, where the bind would hide the box's own tree.
    pub vartmp: Option<Held>,
}

/// The repo's tools area, `<fleet root>/.repo-tools/<id>`, made and held, with its mount point
/// `~/.repo-tools` made in the box's home (SKEIN-1373, `fleet::tools_area_id`).
///
/// Both directories of the area are skein's, at fleet scope, and each is opened from the one above
/// it without following a link, as the box's own are. The fleet root is opened as named: it is the
/// fleet's layout. `None`, with the sentence the launcher said, when any of the three is something
/// else: the box then keeps its installs and caches in itself rather than in somebody else's
/// directory. `None` and silence for no id at all: a store kept elsewhere has no area.
pub fn tools_area(
    box_name: &str,
    home: &Held,
    id: &str,
    fleet_root: &Path,
    tell: &mut dyn FnMut(&str),
) -> Option<Held> {
    let shape_ok = !id.is_empty()
        && !id.starts_with('.')
        && !id.starts_with('-')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !shape_ok {
        return None;
    }
    let real = std::fs::canonicalize(fleet_root).ok()?;
    let area = real.join(".repo-tools");
    let held = Held::open_path(&real).ok().and_then(|fleet| {
        let tools = hold(&fleet, ".repo-tools", Some(0o700), box_name).ok()?;
        let mine = hold(&tools, id, Some(0o700), box_name).ok()?;
        hold(home, ".repo-tools", Some(0o777), box_name).ok()?;
        Some(mine)
    });
    if held.is_none() {
        tell(&format!(
            "skein: {box_name} gets no repo tools area: {}/{id}, or ~/.repo-tools in its home, is \
             not a real directory of skein's own, so its installs and caches stay in this box. Move \
             whichever it is aside and start the box again, and a new one is made.",
            area.display()
        ));
    }
    held
}

/// skein's own commands for every agent in the box (SKEIN-1436): the turn-state plugin's `bin`
/// under the fleet's read-only `.skein`, held, with its mount point `~/.skein-bin` made in the box's
/// home. `None` for a fleet whose install has no such directory, or one that is a link, and for a
/// home whose `.skein-bin` is not a directory of the box's: the box goes without, as before.
pub fn skein_bin(box_name: &str, home: &Held, fleet_root: &Path) -> Option<Held> {
    let plugin = Held::open_path(&fleet_root.join(".skein/plugin-turn-state")).ok()?;
    let bin = hold(&plugin, "bin", None, box_name).ok()?;
    hold(home, ".skein-bin", Some(0o777), box_name).ok()?;
    Some(bin)
}

/// Keep `held` open across the `exec` of the launcher, and name each in the form the launcher
/// reads from `SKEIN_BOX_HELD`: `<what>=<descriptor>`, space-separated.
pub fn hand_over(held: &[(&str, &Held)]) -> String {
    held.iter()
        .map(|(what, h)| {
            // SAFETY: a valid descriptor; clearing FD_CLOEXEC changes only whether exec closes it.
            unsafe { libc::fcntl(h.raw(), libc::F_SETFD, 0) };
            format!("{what}={}", h.raw())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The descriptors [`run`] held, for [`exec_bwrap`] at the far side of the launcher ([`hand_over`]).
const HELD_ENV: &str = "SKEIN_BOX_HELD";

/// The `skein` that held them, which the launcher runs last.
const EXEC_ENV: &str = "SKEIN_BOX_EXEC";

/// How long a start waits for another start of the same box to finish.
const OTHER_START: std::time::Duration = std::time::Duration::from_secs(20);

/// What [`run`] says, after the box's name, of a box whose session is already up. A constant because
/// `fleet::start_box` reads it: a start refused for this finds its box running.
pub(super) const ALREADY_RUNNING: &str = "is already running; open it with: skein attach";

/// **One start of a box at a time**: an exclusive lock on the box's root, held by every program of
/// the start in turn, through the launcher and bwrap, until the session's server is up and
/// `--session` ends. Two starts at once both found no server, both unlinked the socket and both made
/// a namespace, and the one whose socket went first was left running with nothing able to address
/// it. The second waits here instead, and then finds the box running.
///
/// The root and not a file beside it, because it is there before anything of the box's is. A
/// process of the box's own can hold it too, which stops that box's starts and no other's; so the
/// wait ends, and is said.
fn one_start_at_a_time(
    box_name: &str,
    root: &Path,
    wait: std::time::Duration,
) -> Result<std::fs::File, String> {
    let held = std::fs::File::open(root).map_err(|e| {
        format!(
            "skein: {box_name} cannot start: its root {} cannot be entered ({e})",
            root.display()
        )
    })?;
    let until = std::time::Instant::now() + wait;
    while !crate::state::locks::try_take(&held)
        .map_err(|e| format!("skein: {box_name} cannot start: its root was not locked ({e})"))?
    {
        if std::time::Instant::now() >= until {
            return Err(format!(
                "skein: {box_name} cannot start: another start of it has not finished in {} \
                 seconds, or a process left from the box holds {}",
                wait.as_secs(),
                root.display()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // SAFETY: a valid descriptor; it stays open across every exec of the start.
    unsafe { libc::fcntl(held.as_raw_fd(), libc::F_SETFD, 0) };
    Ok(held)
}

/// Why a start of `box_name` must not go on past its socket, as the exit code and what to say, or
/// `None` when nothing listens there. Asked by connecting and never by being a tmux client: the
/// socket is in the box's own writable root, and this runs outside every box (ISO-6,
/// `session_socket_probe` in `fleet::stop`). Any server, and not this session: a later runtime adds
/// `skein-agent-<runtime>` through the running server, which places it in the namespace for free.
///
/// A socket that could not be asked is a refusal too (SKEIN-2070): the box may be running, and a
/// second session beside it would share its checkout and home.
fn already_running(box_name: &str, sock: &str) -> Option<(i32, String)> {
    match crate::place::answers(Path::new(sock)) {
        Some(false) => None,
        Some(true) => Some((
            4,
            format!("skein: box {box_name} {ALREADY_RUNNING} {box_name}"),
        )),
        None => Some((
            1,
            format!(
                "skein: {box_name} cannot start: skein could not tell whether it is already \
                 running, because its session's socket {sock} could not be asked. Start it again"
            ),
        )),
    }
}

/// **Which start this is**, for the provisioning handshake: `<UTC time>-<pid>` in the box's
/// `/tmp/skein-start-id`. A restart keeps the box's `/tmp`, and with it the `skein-startup.ready`
/// and `.failed` markers of the start before, so the kit suffixes its markers with this id and the
/// setup wait (`setup_wait_script` in `fleet::start`) looks for the suffixed names: "ready" can only
/// mean ready for this start.
///
/// Written only past the already-running refusal (SKEIN-1221): a refused start that gave the running
/// box a new id made its `ready` marker stop matching, and a working box read as not ready.
pub(super) fn write_start_id(tmp: &Held, pid: u32) -> Result<(), String> {
    // SAFETY: an all-zero `tm` is a valid one, and both pointers are to live values.
    let t = unsafe {
        let mut t: libc::tm = std::mem::zeroed();
        let now = libc::time(std::ptr::null_mut());
        libc::gmtime_r(&now, &mut t);
        t
    };
    let id = format!(
        "{:04}{:02}{:02}{:02}{:02}{:02}-{}\n",
        t.tm_year + 1900,
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min,
        t.tm_sec,
        pid
    );
    write_new(tmp, "skein-start-id", id.as_bytes(), default_mode(), None)
}

/// Why a launch's box name or paths are refused, in the launcher's words, before anything is made
/// for them: a name that is not one path component, or a path that is relative or under one the box
/// binds over, where it would be unreadable from outside.
fn refuse_launch(box_name: &str, paths: &[&str], home: &Path) -> Option<(i32, String)> {
    if box_name.is_empty() || box_name.contains('/') || box_name.contains("..") {
        return Some((2, format!("skein: refusing box name: {box_name}")));
    }
    for p in paths {
        let path = Path::new(p);
        if path.starts_with("/tmp") || path.starts_with(home) {
            return Some((
                2,
                format!(
                    "skein: {p} is under a path this box binds over; it would be unreadable from \
                     outside"
                ),
            ));
        }
        if !path.is_absolute() {
            return Some((2, format!("skein: {p} must be an absolute path")));
        }
    }
    None
}

/// [`run`], over the arguments as the OS gave them: one that is not UTF-8 is refused with a
/// sentence, because every one of them is a box name, a path bwrap is given, or a word of its
/// argument list, and those are `String`s from here on.
pub fn run_os(args: &[std::ffi::OsString]) -> ! {
    let mut words = Vec::with_capacity(args.len());
    for a in args {
        match a.to_str() {
            Some(w) => words.push(w.to_string()),
            None => {
                eprintln!(
                    "skein: {VERB} was given {}, which is not UTF-8, so the box does not start: \
                     a box's name, paths and mounts must be text",
                    a.to_string_lossy()
                );
                std::process::exit(2)
            }
        }
    }
    run(&words)
}

/// Say something the start goes on after, on the stderr a start that fails has turned into its error:
/// marked, so that it is not taken for the reason ([`crate::place::reason_of`]).
fn tell_notice(line: &str) {
    eprintln!("{}", crate::place::notice(line));
}

/// `skein box-start --bwrap <box> <root> <state> <pidfile> <session> -- <pane command…>`, as the
/// launcher runs it last
/// (SKEIN-1518, slice 9 step 4): bwrap run with the mount list built here, then `--`, the wall
/// that keeps the box's signals in ([`signal_wall`]), and the session ([`boxsession`]) with the
/// pane's command after it ([`pane_words`]). First
/// the notice is said, the box's store recorded ([`record_store`]) and its repo's kinds read
/// ([`repo_kinds`]). The mount list is built in order: the box's own binds ([`binds::own_binds`]), the `sudo` shim written
/// into its `bin` and bound over the sandbox's ([`sudo_binds`]), its walls ([`binds::wall_binds`],
/// from `SKEIN_BOX_WALLS`, which the box is not handed), what it is given of its repo's and the
/// fleet's ([`fleet_binds`]), and the commands it runs in place of the sandbox's
/// ([`command_binds`]). Before those last, how it reaches GitHub is decided and git's configuration
/// in its home written ([`boxgithub`]).
///
/// The descriptors are the ones [`run`] held, named in [`HELD_ENV`].
///
/// The same process up to bwrap, so the descriptors are still open, and it waits for bwrap, which
/// ends once the session is up. All of the above is done once: only bwrap itself is run again, when
/// a mount went away under it ([`super::bwraprun`]), and it reads the same from each descriptor every
/// time, each being a directory, a file bound by descriptor, or `/dev/null`.
/// Nothing is written to stdout, which is the channel the anchor comes back on.
///
/// The PID namespace stays the sandbox's: the pid the session reports has to be the one skein sees
/// from outside, or `nsenter` has nothing to address.
fn exec_bwrap(args: &[String]) -> ! {
    let fail = |code: i32, why: &str| -> ! {
        eprintln!("{why}");
        std::process::exit(code)
    };
    let [box_name, root, state, pidfile, session, dashes, pane @ ..] = args else {
        fail(
            2,
            &format!(
                "skein: {VERB} --bwrap takes a box, its root, state, pid file and session, --, \
                 and the command its pane runs"
            ),
        );
    };
    if dashes != "--" || pane.is_empty() {
        fail(2, "skein: no command to run");
    }
    // What [`run`] held, by [`hand_over`]'s names.
    let handed = std::env::var(HELD_ENV).unwrap_or_default();
    let handed = |what: &str| -> Option<i32> {
        handed
            .split(' ')
            .find_map(|p| p.strip_prefix(what)?.strip_prefix('=')?.parse().ok())
            .filter(|fd| Path::new(&format!("/proc/self/fd/{fd}")).is_dir())
    };
    let held = |what: &str| -> i32 {
        handed(what).unwrap_or_else(|| {
            fail(
                1,
                &format!(
                    "skein: {box_name} cannot start: its {what} was not held by skein box-start"
                ),
            )
        })
    };
    let tmp = held("tmp");
    let home = std::env::var("HOME").unwrap_or_else(|_| {
        fail(
            1,
            &format!("skein: {box_name} cannot start: there is no HOME, or it is not text"),
        )
    });
    let home_at = held("home");
    let own = binds::Own {
        box_name,
        home: &home,
        root,
        state,
        home_fd: home_at,
        state_fd: held("state"),
        vartmp_fd: handed("vartmp"),
    };
    let bin = Held::adopt(held("bin"), format!("{root}/bin"));
    let fleet_root = fleet_root_env();
    let mut tell = tell_notice;
    let notice = std::env::var("SKEIN_BOX_NOTICE").unwrap_or_default();
    // Said to whoever started the box, whose stderr a start that fails has turned into its error.
    // Never on stdout, which carries what the box's own login profile prints too, so a line there
    // is one a box could forge (SKEIN-1498).
    if !notice.is_empty() {
        tell(&format!("skein: {notice}"));
    }
    record_store(
        box_name,
        Path::new(root),
        &std::env::var("SKEIN_BOX_STORE").unwrap_or_default(),
        &mut tell,
    );
    let kinds = repo_kinds(std::env::var("SKEIN_BOX_KINDS").ok().as_deref());
    let privileged = std::env::var("SKEIN_BOX_PRIVILEGED").as_deref() == Ok("1");
    let (wall, signals) = signal_wall(
        box_name,
        privileged,
        &fleet_root,
        &crate::scope::support,
        &mut tell,
    );
    let words = match binds::own_binds(&own, &binds::overlay_probe, &mut tell) {
        Ok(w) => w,
        Err(why) => fail(1, &why),
    };
    let path = std::env::var("PATH").unwrap_or_default();
    let sudo = match sudo_binds(box_name, &bin, &fleet_root, &path) {
        Ok(w) => w,
        Err(why) => fail(1, &why),
    };
    let mut empty = || -> Result<i32, String> {
        std::fs::File::open("/dev/null")
            .map(|f| kept_open(OwnedFd::from(f)))
            .map_err(|e| format!("skein: {box_name} cannot start: /dev/null did not open ({e})"))
    };
    let walls = match walls_from_env(box_name, &fleet_root, &mut empty) {
        Ok(w) => w,
        Err(why) => fail(1, &why),
    };
    let given = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    // Opened again rather than adopted, because bwrap binds the descriptor that was handed over.
    let home_held = match Held::open_path(Path::new(&format!("/proc/self/fd/{home_at}"))) {
        Ok(h) => h,
        Err(e) => fail(
            1,
            &format!("skein: {box_name} cannot start: its home did not open ({e})"),
        ),
    };
    let tools_fd = handed("tools");
    let fleet_of = FleetOf {
        box_name,
        home: &home,
        home_at: &home_held,
        bin: &bin,
        root,
        fleet_root: &fleet_root,
        versions: &given("SKEIN_BOX_VERSIONS").unwrap_or_default(),
        npm_prefix: &given("SKEIN_NPM_PREFIX").unwrap_or_else(|| binds::NPM_PREFIX.to_string()),
        tools_fd,
        skeinbin_fd: handed("skeinbin"),
    };
    let (shared, rustup_home) = match fleet_binds(&fleet_of, &mut tell) {
        Ok(w) => w,
        Err(why) => fail(1, &why),
    };
    let state_at = match Held::open_path(Path::new(state)) {
        Ok(h) => h,
        Err(e) => fail(
            1,
            &format!("skein: {box_name} cannot start: its state {state} did not open ({e})"),
        ),
    };
    record_signals(&state_at, &signals);
    let broker = (given(boxgithub::BROKER_AT), given(boxgithub::BROKER_DIR));
    let route = boxgithub::route(
        &boxgithub::RouteOf {
            box_name,
            state,
            state_at: &state_at,
            broker: match &broker {
                (Some(at), Some(dir)) => Some((at, dir)),
                _ => None,
            },
            env: &|name| std::env::var(name).ok(),
        },
        &mut tell,
    );
    boxgithub::gitconfig(
        &boxgithub::GitconfigOf {
            box_name,
            home_at: &home_held,
            sandbox_home: Path::new(&home),
            helper: &super::git_credential_helper_path(),
            path: &path,
        },
        &mut tell,
    );
    let commands = match command_binds(&CommandsOf {
        box_name,
        root,
        bin: &bin,
        fleet_root: &fleet_root,
        fleet_name: &given("SKEIN_FLEET_NAME").unwrap_or_default(),
        own_repo: &given("SKEIN_BOX_REPO").unwrap_or_default(),
        path: &path,
        agent_sock: given("SSH_AUTH_SOCK").as_deref(),
        docker: given("SKEIN_BOX_DOCKER").as_deref(),
    }) {
        Ok(w) => w,
        Err(why) => fail(1, &why),
    };
    drop(bin);
    let Some(tmux) = boxsession::fixed_path("tmux") else {
        fail(
            1,
            "skein: no tmux on the sandbox's own PATH, so this box has no session",
        )
    };
    let skein = match std::env::current_exe().map(|p| p.into_os_string().into_string()) {
        Ok(Ok(at)) => at,
        other => fail(
            1,
            &format!("skein: {box_name} cannot start: skein cannot tell where it is ({other:?})"),
        ),
    };
    let session = boxsession::SessionSpec {
        box_name,
        root,
        tmux: &tmux,
        session,
        pidfile,
        tools: &tools_fd
            .map(|_| format!("{home}/.repo-tools"))
            .unwrap_or_default(),
        kinds: &kinds,
        rustup_home: rustup_home.as_deref().unwrap_or_default(),
    };
    let all = [
        "--dev-bind",
        "/",
        "/",
        "--bind-fd",
        &tmp.to_string(),
        "/tmp",
    ]
    .map(str::to_string)
    .into_iter()
    .chain(words)
    .chain(sudo)
    .chain(walls)
    .chain(shared)
    .chain(commands)
    .chain(["--".to_string()])
    .chain(wall)
    .chain(session.words(&skein))
    .chain(pane_words(pane, &notice))
    .collect::<Vec<_>>();
    let ours = [
        boxgithub::BROKER_AT,
        boxgithub::BROKER_DIR,
        HELD_ENV,
        EXEC_ENV,
    ];
    let dress = |bwrap: &mut std::process::Command| {
        bwrap.envs(route.iter().map(|(name, value)| (name, value)));
        for removed in crate::place::BOX_START_REMOVES.iter().chain(&ours) {
            bwrap.env_remove(removed);
        }
        if std::env::var("ANTHROPIC_API_KEY").as_deref() == Ok(crate::place::PLACEHOLDER_KEY) {
            bwrap.env_remove("ANTHROPIC_API_KEY");
        }
    };
    let ended = match super::bwraprun::run(&all, &dress, &mut |said| eprint!("{said}")) {
        Ok(ended) => ended,
        Err(err) => fail(
            127,
            &format!("skein: {box_name} cannot start: bwrap did not run ({err})"),
        ),
    };
    // Before bwrap's own words: a box's row shows the first line of why its start failed.
    if ended.mount_went_away() {
        eprintln!(
            "skein: {box_name} cannot start: each of the {} times skein tried, a mount in the \
             sandbox went away while bwrap was copying the sandbox's mounts for the box. Nothing \
             ran in the box. Something in the sandbox is mounting and unmounting; once it has \
             stopped, start the box again",
            ended.tries
        );
        eprint!("{}", ended.said);
    }
    std::process::exit(ended.code())
}

/// **Which store is this box's, recorded in its checkout** (SKEIN-1174): `<tree>/.git/skein-store`,
/// beside the kit's own markers, where every script skein ships into the box looks first
/// (`skein_box_store` in box-self.sh). They used to work it out from `.claude/skein`, and a repo
/// that tracks `.claude/` has no such link until the kit makes one, so they took the checkout's own
/// `.claude` for the store and wrote into the clone.
///
/// A file in the checkout rather than a variable left set, and not because the path is a secret:
/// the store is bound at this same path. A variable follows every process the box starts, and a test
/// suite run in there would hand its fixtures' probes the box's live store; a record in this checkout
/// answers for this checkout only. Made at every start, the workshop box's too. No store (a box
/// skein cannot tie to a repo), or a checkout with no `.git` directory, leaves what is there.
///
/// The checkout is the box's to rearrange, so its git directory is opened a step at a time without
/// following a link, and one that leads elsewhere is not written, with a sentence.
pub fn record_store(box_name: &str, root: &Path, store: &str, tell: &mut dyn FnMut(&str)) {
    let git = root.join("tree/.git");
    if store.is_empty() || !Path::new(store).is_dir() || !git.is_dir() {
        return;
    }
    let held = Held::open_path(root)
        .map_err(|e| e.to_string())
        .and_then(|root| hold(&root, "tree", None, box_name))
        .and_then(|tree| hold(&tree, ".git", None, box_name));
    let Ok(held) = held else {
        tell(&format!(
            "skein: {box_name}'s checkout has a .git that is not a directory of its own, so the \
             record of its store was not written there"
        ));
        return;
    };
    let line = format!("{store}\n");
    if let Err(why) = write_new(&held, "skein-store", line.as_bytes(), default_mode(), None) {
        tell(&format!(
            "skein: the record of {box_name}'s store was not written ({why}), so skein's scripts in \
             the box may not find it"
        ));
    }
}

/// **Which of the repo's caches a box is pointed at** (SKEIN-1373), as the session's shell matches
/// them, whole words with a space between. The owner's decision of 2026-11-06: a repo's kinds say
/// which caches it gets, because a node repo has no use for the Rust cache and a rust repo none for
/// npm's. skein reads them off the box's checkout, or takes the owner's choice for the repo, and
/// hands them over in `SKEIN_BOX_KINDS` (`fleet::box_kinds`). Unset, from a skein that could not
/// tell, is every kind; set to nothing is none. Only the words in [`crate::repos::KINDS`] are kept.
pub fn repo_kinds(said: Option<&str>) -> String {
    let known = || crate::repos::KINDS.iter().map(|(kind, _)| *kind);
    let kinds: Vec<&str> = match said {
        None => known().collect(),
        Some(said) => said
            .split_whitespace()
            .filter(|word| known().any(|kind| kind == *word))
            .collect(),
    };
    kinds.join(" ")
}

/// **The wall that keeps a box's signals in** (SKEIN-1898), as the words bwrap runs in front of the
/// session, and what `signals.state` is to say of it (SKEIN-1901).
///
/// Every box shares the sandbox's PID namespace and uid, so without it any process in one could
/// signal skein and every other box. `skein scope-signals` puts the session in a Landlock domain
/// scoped to its own signals and then becomes it: a process in the domain signals only its own
/// domain, and skein, outside every domain, still signals in. `scope` says what it restricts; each
/// crossing (`Place::enter`) is put in a domain of its own the same way.
///
/// The program is the `skein` under the fleet root's `.skein`, which every covered box sees
/// read-only, by absolute path because what runs it is inside the box, and resolved through its
/// `current` link now, so an update that swaps the link mid-start cannot hand the box half of each.
/// Not for the workshop box, which is given the sandbox as it is. A skein that is not there, or a
/// kernel without scoping (`support`, [`crate::scope::support`]), starts the box unscoped with a
/// sentence: a fleet whose every box refuses to start is the one failure a start must never have.
///
/// The state is `scoped`, `unscoped` and the reason, or `workshop`. It is recorded because the
/// sentence on stderr is dropped when the start succeeds (SKEIN-846), and a box that can signal
/// skein looked like every other box.
pub fn signal_wall(
    box_name: &str,
    privileged: bool,
    fleet_root: &str,
    support: &dyn Fn() -> Result<i64, String>,
    tell: &mut dyn FnMut(&str),
) -> (Vec<String>, String) {
    if privileged {
        return (Vec::new(), "workshop".to_string());
    }
    let at = format!("{fleet_root}/.skein/skein");
    let there = std::fs::canonicalize(&at)
        .ok()
        .filter(|p| boxgithub::is_executable(p))
        .and_then(|p| p.to_str().map(str::to_string));
    let Some(skein) = there else {
        tell(&format!(
            "skein: {box_name} starts with its signals unscoped, because there is no skein at {at} \
             to scope them: what runs in it can signal processes outside it, skein's among them. \
             Installing skein again puts it there."
        ));
        return (Vec::new(), "unscoped no-skein".to_string());
    };
    let state = match support() {
        Ok(_) => "scoped".to_string(),
        Err(why) => format!("unscoped {why}"),
    };
    let words = [skein.as_str(), crate::scope::VERB, "--"];
    (words.map(str::to_string).to_vec(), state)
}

/// `signals.state` in the box's host state directory, beside `limits.state`, where skein reads it
/// (`fleet::signals_said`): every box writes its root, so a file there is one a box could rewrite
/// to read as scoped, and a covered box has its state read-only. Removed first, so a write that
/// fails leaves no earlier start's answer to be read as this one's.
fn record_signals(state: &Held, signals: &str) {
    unlink_at(state, "signals.state");
    let line = format!("{signals}\n");
    let _ = write_new(
        state,
        "signals.state",
        line.as_bytes(),
        default_mode(),
        None,
    );
}

/// The pane's command, with the box's `notice` in front of it when it has one.
///
/// **A box with a `notice` says it in its own terminal too** (SKEIN-846). What a start says on
/// stderr has not been anywhere a person looks; the pane is what `skein attach` attaches to. So the
/// sentence is printed as the pane's first act and stays at the top of its scrollback for the life
/// of the box. A wrapper around the pane's own command, because tmux cannot write into a pane it is
/// not running: `send-keys` would type the sentence at the shell, which runs it, and
/// `display-message` is gone before anybody attaches. `sh -c SCRIPT NAME ARGS…` makes the sentence
/// `$0`, so nothing in it is read as shell.
fn pane_words(pane: &[String], notice: &str) -> Vec<String> {
    let mut words = Vec::new();
    if !notice.is_empty() {
        let say = "printf \"\\n%s\\n\\n\" \"$0\"; exec \"$@\"";
        words.extend(["sh", "-c", say, notice].map(str::to_string));
    }
    words.extend(pane.iter().cloned());
    words
}

/// The fleet root the box's drop-boxes are under: `SKEIN_FLEET_ROOT`, else `/boxes`.
pub(super) fn fleet_root_env() -> String {
    std::env::var("SKEIN_FLEET_ROOT")
        .ok()
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "/boxes".to_string())
}

/// The box's walls as bwrap's words ([`binds::wall_binds`]), from what skein handed the start:
/// `SKEIN_BOX_WALLS`, and `SKEIN_BOX_PRIVILEGED` for the workshop box.
fn walls_from_env(
    box_name: &str,
    fleet_root: &str,
    empty_fd: &mut dyn FnMut() -> Result<i32, String>,
) -> Result<Vec<String>, String> {
    let walls = std::env::var("SKEIN_BOX_WALLS").unwrap_or_default();
    binds::wall_binds(
        &binds::WallsOf {
            box_name,
            fleet_root,
            privileged: std::env::var("SKEIN_BOX_PRIVILEGED").as_deref() == Ok("1"),
            walls: &walls,
        },
        empty_fd,
    )
}

/// `skein box-start --walls <box> <empty-fd>`: the walls half of `--bwrap`, for a caller that runs
/// bwrap itself — the isolation suite, which builds each box's namespace from parts. The same
/// [`walls_from_env`], asked in the caller's own namespace, and its words printed one per line
/// (a path with a newline in it is never a wall: [`super::walls::render_walls`] leaves it out or
/// refuses it). `<empty-fd>` is a descriptor of an empty file the caller holds and bwrap will
/// inherit, named for each `empty` wall. Exits 1 with the sentence the start would fail with.
fn print_walls(args: &[String]) -> ! {
    let [box_name, empty_fd] = args else {
        eprintln!("skein: {VERB} --walls takes a box and the descriptor of an empty file");
        std::process::exit(2)
    };
    let empty: i32 = empty_fd.parse().unwrap_or_else(|_| {
        eprintln!("skein: {VERB} --walls was given {empty_fd:?}, which is not a descriptor");
        std::process::exit(2)
    });
    match walls_from_env(box_name, &fleet_root_env(), &mut || Ok(empty)) {
        Ok(words) => {
            for w in words {
                println!("{w}");
            }
            std::process::exit(0)
        }
        Err(why) => {
            eprintln!("{why}");
            std::process::exit(1)
        }
    }
}

/// `fd`, left open across the exec of bwrap, which binds it and closes it: its number.
fn kept_open(fd: OwnedFd) -> i32 {
    use std::os::fd::IntoRawFd;
    let fd = fd.into_raw_fd();
    // SAFETY: a valid descriptor; clearing FD_CLOEXEC changes only whether exec closes it.
    unsafe { libc::fcntl(fd, libc::F_SETFD, 0) };
    fd
}

/// **The `sudo` shim, written and bound** (SKEIN-1518, slice 9 step 4): when the sandbox has a
/// `sudo` ([`binds::on_path`] over `path`, the launcher's `PATH`), the shim ([`binds::sudo_shim`]: the
/// box, the `skein` it files through, then `sudo-shim.sh`) is written into the box's `bin` through the
/// descriptor held for it, mode 755, and bound read-only over the resolved `sudo` from the file's
/// own descriptor ([`binds::sudo`]). No `sudo`, no shim and no words. A shim that cannot be written
/// stops the start, as the launcher's `|| exit 1` did.
pub fn sudo_binds(
    box_name: &str,
    bin: &Held,
    fleet_root: &str,
    path: &str,
) -> Result<Vec<String>, String> {
    let Some(real) = binds::on_path(path, "sudo") else {
        return Ok(Vec::new());
    };
    let text = binds::sudo_shim(
        box_name,
        &binds::asks_through(fleet_root),
        super::kit::SUDO_SHIM_SH,
    );
    let fd = write_new_kept(bin, "sudo", text.as_bytes(), 0o755, None).map_err(|e| {
        format!("skein: {box_name} cannot start: its sudo shim could not be written ({e})")
    })?;
    Ok(binds::sudo(kept_open(fd), Some(&real)))
}

/// What [`command_binds`] builds from.
pub struct CommandsOf<'a> {
    pub box_name: &'a str,
    pub root: &'a str,
    pub bin: &'a Held,
    pub fleet_root: &'a str,
    /// The sandbox's name, for the command the `git` shim prints when GitHub is blocked.
    pub fleet_name: &'a str,
    /// The box's own repository, `<owner>/<name>`, or empty.
    pub own_repo: &'a str,
    /// The `PATH` the commands are looked for on.
    pub path: &'a str,
    /// `$SSH_AUTH_SOCK`, when it is set.
    pub agent_sock: Option<&'a str>,
    /// `$SKEIN_BOX_DOCKER`, which only a test sets: the `docker` the box runs in place of the one on
    /// `path`, whose daemon is the machine's. Nothing it can run when no file is there.
    pub docker: Option<&'a str>,
}

/// **The `gh`, `git` and `docker` a box runs, written and bound over the sandbox's, and the
/// forwarded ssh-agent covered** (SKEIN-1518, slice 9 step 4), in the order bwrap is given them:
/// `gh`, the agent, `git`, `docker`. What each shim is for is beside its builder in [`binds`].
///
/// Each command is found as a shell finds it on `path` and resolved through its links
/// ([`binds::on_path`]); one the sandbox does not have gets no shim. The shim is written into the
/// box's `bin` through the descriptor held for it, mode 755, and bound from the file's own over the
/// resolved command, with the command itself bound at `<name>.real` for the shim to run
/// ([`binds::wrapped`]). Where the sandbox's command is itself a skein shim, the command itself is
/// the one behind it ([`binds::behind_shim`]), and `docker`'s shim speaks for the box that one does
/// ([`binds::containers_of`]).
///
/// The agent's cover is an empty file in the box's root, bound from the descriptor it was written
/// through and not by name: the name is one the box can put a link at (SKEIN-1287). A shim or a
/// cover that cannot be written stops the start.
pub fn command_binds(of: &CommandsOf) -> Result<Vec<String>, String> {
    let refuse = |what: &str, e: String| {
        format!(
            "skein: {} cannot start: its {what} could not be written ({e})",
            of.box_name
        )
    };
    let shim = |name: &str, real: &str, runs: &str, text: &str| -> Result<Vec<String>, String> {
        let shown = format!("{name} shim");
        // The mount point of the command itself.
        write_new(of.bin, &format!("{name}.real"), b"", default_mode(), None)
            .map_err(|e| refuse(&shown, e))?;
        let fd = write_new_kept(of.bin, name, text.as_bytes(), 0o755, None)
            .map_err(|e| refuse(&shown, e))?;
        Ok(binds::wrapped(of.root, name, real, runs, kept_open(fd)))
    };
    let behind = |var: &str, real: &str, lines: usize| {
        binds::behind_shim(var, real, &first_lines(real, lines), |p| {
            Path::new(p).is_file()
        })
    };
    let mut words = Vec::new();
    if let Some(real) = binds::on_path(of.path, "gh") {
        let runs = behind("skein_gh", &real, 2);
        let text = binds::gh_shim(of.root, of.fleet_root, of.own_repo, super::kit::GH_SHIM_SH);
        words.extend(shim("gh", &real, &runs, &text)?);
    }
    let cover = Held::open_path(Path::new(of.root))
        .map_err(|e| e.to_string())
        .and_then(|root| write_new_kept(&root, "no-ssh-agent", b"", default_mode(), None))
        .map_err(|e| refuse("cover over the ssh-agent", e))?;
    let is_socket = |s: &&str| {
        use std::os::unix::fs::FileTypeExt;
        std::fs::metadata(s).is_ok_and(|m| m.file_type().is_socket())
    };
    if let Some(sock) = of.agent_sock.filter(is_socket) {
        words.extend(binds::ssh_agent(sock, kept_open(cover)));
    }
    if let Some(real) = binds::on_path(of.path, "git") {
        let way = crate::place::Way::here();
        let text = binds::git_shim(
            of.box_name,
            &binds::asks_through(of.fleet_root),
            of.root,
            [
                &way.github_walled_in_a_box(of.fleet_name),
                &way.github_unreached_in_a_box(of.fleet_name),
            ],
            super::kit::GIT_SHIM_SH,
        );
        words.extend(shim("git", &real, &behind("skein_git", &real, 4), &text)?);
    }
    if let Some(over) = binds::on_path(of.path, "docker") {
        let real = match of.docker {
            Some(named) if Path::new(named).is_file() => named,
            Some(_) => "/dev/null",
            None => over.as_str(),
        };
        let body = super::kit::DOCKER_SHIM_SH;
        let own = (of.box_name, of.fleet_root);
        let (owner, fleet) = binds::containers_of(own, &first_lines(real, 4));
        let text = binds::docker_shim(&owner, of.root, &fleet, body);
        let runs = behind("skein_docker", real, 3);
        words.extend(shim("docker", &over, &runs, &text)?);
    }
    Ok(words)
}

/// The first `n` lines of the file at `at`, read no further than a script's would be: it may be a
/// binary with no line in it.
fn first_lines(at: &str, n: usize) -> String {
    let mut head = Vec::new();
    if let Ok(file) = std::fs::File::open(at) {
        let _ = file.take(64 * 1024).read_to_end(&mut head);
    }
    let text = String::from_utf8_lossy(&head);
    text.lines().take(n).collect::<Vec<_>>().join("\n")
}

/// What [`fleet_binds`] builds from: the box, the paths, the descriptors held for it, and the depot
/// entries skein named (`SKEIN_BOX_VERSIONS`).
pub struct FleetOf<'a> {
    pub box_name: &'a str,
    /// The box's `$HOME`, as the box names it.
    pub home: &'a str,
    /// The box's home, held, where its mount points are made.
    pub home_at: &'a Held,
    pub bin: &'a Held,
    pub root: &'a str,
    pub fleet_root: &'a str,
    pub versions: &'a str,
    pub npm_prefix: &'a str,
    pub tools_fd: Option<i32>,
    pub skeinbin_fd: Option<i32>,
}

/// **What a box is given of its repo's and the fleet's, as bwrap's words, and its rustup home**
/// (SKEIN-1518, slice 9 step 4): the repo's tools area, `~/.skein-bin`, the depot, the agent CLIs,
/// the Rust toolchain and the browsers, in that order, each builder in [`binds`] with what the
/// sandbox answers asked here. The depot and the browsers are made when absent, so a box started
/// before the first fill sees what comes later, and left out when they cannot be. `~/.rustup` is
/// made only when absent and used only when it is a real directory. So is `~/.cargo/bin`, where the
/// toolchain's commands are mounted: a box whose `.cargo` or `.cargo/bin` is anything else, a link
/// included, gets no toolchain, and `tell` says so; nothing is made at the far end of the link. A
/// shim or a settings file that cannot be written stops the start.
pub fn fleet_binds(
    of: &FleetOf,
    tell: &mut dyn FnMut(&str),
) -> Result<(Vec<String>, Option<String>), String> {
    let made = |dir: &str| std::fs::create_dir_all(dir).is_ok();
    let depot = format!("{}/.skein/depot", of.fleet_root);
    let depot_words = binds::shared_dir(made(&depot).then_some(depot.as_str()));
    let rows = binds::cli_rows(of.versions, &depot, |at| {
        std::fs::read_link(at)
            .ok()?
            .into_os_string()
            .into_string()
            .ok()
    });
    let toolchain = format!("{}/.skein/toolchain", of.fleet_root);
    let toolchains_at = format!("{toolchain}/rustup/toolchains");
    let toolchains: Vec<String> = binds::names_in(&toolchains_at)
        .into_iter()
        .filter(|t| {
            std::fs::symlink_metadata(format!("{toolchains_at}/{t}")).is_ok_and(|m| m.is_dir())
        })
        .collect();
    let repo_tools = format!("{}/.repo-tools", of.home);
    let cargo_bin = Path::new(&format!("{toolchain}/cargo/bin")).is_dir() && {
        let held = hold(of.home_at, ".cargo", Some(0o777), of.box_name)
            .and_then(|cargo| hold(&cargo, "bin", Some(0o777), of.box_name));
        if held.is_err() {
            tell(&format!(
                "skein: {} gets no Rust toolchain from the fleet: its ~/.cargo, or ~/.cargo/bin, \
                 is not a directory of its own, so there is nowhere to put the toolchain's \
                 commands. Move it aside and start the box again, and an empty one is made.",
                of.box_name
            ));
        }
        held.is_ok()
    };
    let rust = binds::rust(
        &binds::RustIn {
            home: of.home,
            toolchain: &toolchain,
            depot: &depot,
            repo_tools: of.tools_fd.map(|_| repo_tools.as_str()),
            versions: of.versions,
            tree: &format!("{}/tree", of.root),
            cargo_bin,
            rustup: Path::new(&format!("{toolchain}/cargo/bin/rustup")).is_file(),
            toolchains: &toolchains,
        },
        super::kit::RUSTUP_SHIM_SH,
        &mut || hold(of.home_at, ".rustup", Some(0o777), of.box_name).is_ok(),
        &mut |name, text, mode| {
            write_new_kept(of.bin, name, text.as_bytes(), mode, None)
                .map(kept_open)
                .map_err(|e| {
                    format!(
                        "skein: {} cannot start: its {name} could not be written ({e})",
                        of.box_name
                    )
                })
        },
    )?;
    let browsers = format!("{}/.skein/browsers", of.fleet_root);
    let words = [
        binds::tools_area(of.home, of.tools_fd),
        binds::skein_bin(of.home, of.skeinbin_fd),
        depot_words,
        binds::agent_cli(
            of.npm_prefix,
            Path::new(of.npm_prefix).is_dir(),
            of.npm_prefix == binds::NPM_PREFIX,
            &depot,
            &rows,
            binds::names_in,
        ),
        rust.words,
        binds::shared_dir(made(&browsers).then_some(browsers.as_str())),
    ]
    .concat();
    Ok((words, rust.rustup_home))
}

/// `skein box-start --onboard <box root>…`: the onboarding flag written into each box's home that
/// holds a login, as a start writes it ([`say_onboarding`]), for the login tick that gave a running
/// box its login (SKEIN-958). Claude Code shows its login screen on `hasCompletedOnboarding` and not
/// on the credential, so without this a box healed mid-run asked to log in until it restarted.
///
/// The same rule as a start's, run by the same code: the home and its `.claude` are held from the
/// root as a start holds them, without following a link, and nothing is made. A root that cannot be
/// held is passed over: the tick is not a start, and the box's next start says what is wrong with it.
pub fn onboard_healed(roots: &[String], tell: &mut dyn FnMut(&str)) {
    for root in roots {
        let root = Path::new(root);
        let box_name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Ok(root_held) = Held::open_path(root) else {
            continue;
        };
        let Ok(home) = hold(&root_held, "home", None, &box_name) else {
            continue;
        };
        let Ok(claude) = hold(&home, ".claude", None, &box_name) else {
            continue;
        };
        say_onboarding(&box_name, &home, &claude, tell);
    }
}

/// `skein box-start --launch <launcher> <box> <root> <pidfile> <session> <state> <limits> <cmd…>`,
/// as `BoxSpec::render` runs it (SKEIN-1518, slice 9 steps 1 and 2).
///
/// [`prepare`] makes, checks and holds the box's own directories and writes its home through them;
/// [`tools_area`] and [`skein_bin`] hold the two directories bound into the home from outside it.
/// Then the launcher is exec'd with the same arguments, every one of those descriptors still open,
/// and their numbers in `SKEIN_BOX_HELD`: the launcher builds bwrap's argument list from the
/// descriptors (`--bind-fd`), so the directory bwrap binds is the one that was checked, whatever a
/// box process left at its name since (SKEIN-1287). The process is the same one throughout, so
/// `/proc/$$/fd/<n>` in the launcher is the descriptor opened here.
///
/// `HOME` is the sandbox's home; `SKEIN_BOX_VISITING`, `SKEIN_BOX_TELEMETRY` and `SKEIN_BOX_TOOLS`
/// are read here, and removed before bwrap (`place::BOX_START_REMOVES`). Exits 1 with the reason on stderr
/// when the box may not start, 2 for arguments no start could have.
pub fn run(args: &[String]) -> ! {
    let fail = |code: i32, why: &str| -> ! {
        eprintln!("{why}");
        std::process::exit(code)
    };
    match args.first().map(String::as_str) {
        Some("--bwrap") => exec_bwrap(&args[1..]),
        Some(boxsession::MODE) => boxsession::run(&args[1..]),
        Some("--walls") => print_walls(&args[1..]),
        Some("--onboard") => {
            onboard_healed(&args[1..], &mut |line: &str| eprintln!("{line}"));
            std::process::exit(0);
        }
        _ => {}
    }
    let [flag, launcher, box_name, root, pidfile, _session, state, _limits, cmd @ ..] = args else {
        fail(
            2,
            &format!(
                "skein: {VERB} takes --launch, the launcher, and the launcher's own arguments: a \
                 box, its root, pid file, session, state, limits and command"
            ),
        );
    };
    if flag != "--launch" {
        fail(2, &format!("skein: {VERB} has no mode {flag}"));
    }
    if cmd.is_empty() {
        fail(2, "skein: no command to run");
    }
    let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) else {
        fail(
            1,
            &format!("skein: {box_name} cannot start: there is no HOME to seed its home from"),
        );
    };
    let home = Path::new(&home);
    if let Some((code, why)) = refuse_launch(box_name, &[root, pidfile, state], home) {
        fail(code, &why);
    }
    let need = |name: &str| -> String {
        boxsession::fixed_path(name).unwrap_or_else(|| {
            fail(
                3,
                &format!("skein: {name} is not installed in this sandbox"),
            )
        })
    };
    need("bwrap");
    need("tmux");
    let root_path = Path::new(root);
    if let Err(e) = std::fs::create_dir_all(root_path) {
        fail(
            1,
            &format!("skein: {box_name} cannot start: its root {root} cannot be made ({e})"),
        );
    }
    let _one = match one_start_at_a_time(box_name, root_path, OTHER_START) {
        Ok(held) => held,
        Err(why) => fail(1, &why),
    };
    // Starting a box is not adding a session to one: this makes the namespace, so a second one would
    // take over the socket and strand the first.
    let sock = boxsession::sock_in(root);
    if let Some((code, why)) = already_running(box_name, &sock) {
        fail(code, &why);
    }
    // The box's host state directory and its project history, made now rather than where they are
    // bound: the launcher writes `limits.state` into the one, and the walls check it is there
    // before they cover it read-only, both long before bwrap. Made again, harmlessly, by
    // `binds::own_binds`, which binds the history.
    if let Err(why) = binds::make_project_history(box_name, state) {
        fail(1, &why);
    }
    let env = |name: &str| std::env::var(name).unwrap_or_default();
    let visiting = env("SKEIN_BOX_VISITING") == "1";
    let telemetry = std::env::var("SKEIN_BOX_TELEMETRY").unwrap_or_else(|_| "0".into());
    let mut tell = tell_notice;
    let prepared = match prepare(
        box_name,
        root_path,
        home,
        visiting,
        &telemetry,
        &Chats {
            at: Path::new(state).join(binds::PROJECT_HISTORY[0].1),
            now: std::time::SystemTime::now(),
        },
        &mut tell,
    ) {
        Ok(p) => p,
        Err(why) => fail(1, &why),
    };
    // Made for the session, which starts in the one and writes the other.
    let pid_dir = Path::new(pidfile).parent().unwrap_or(root_path);
    for dir in [root_path.join("tree").as_path(), pid_dir] {
        if let Err(e) = std::fs::create_dir_all(dir) {
            fail(
                1,
                &format!(
                    "skein: {box_name} cannot start: {} cannot be made ({e})",
                    dir.display()
                ),
            );
        }
    }
    // Safe only now: a socket nothing answers on is a dead box's litter, and unlinking one that is
    // answering is what strands a namespace.
    match Held::open_path(root_path) {
        Ok(root) => unlink_at(&root, "session.sock"),
        Err(e) => fail(
            1,
            &format!("skein: {box_name} cannot start: its root cannot be entered ({e})"),
        ),
    }
    let fleet_root = std::env::var_os("SKEIN_FLEET_ROOT")
        .filter(|r| !r.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "/boxes".into());
    let tools = tools_area(
        box_name,
        &prepared.home,
        &env("SKEIN_BOX_TOOLS"),
        &fleet_root,
        &mut tell,
    );
    let skein_bin = skein_bin(box_name, &prepared.home, &fleet_root);
    // The last session's word on its turn, before the next can write one. Past the refusal above, as
    // the start's id is: a running box keeps its own.
    super::start::forget_turn_state(box_name);
    // Last of what is written here: a box with an id has every directory it is started on held.
    if let Err(why) = write_start_id(&prepared.tmp, std::process::id()) {
        fail(
            1,
            &format!("skein: {box_name} cannot start: its start's id was not written ({why})"),
        );
    }

    let mut held: Vec<(&str, &Held)> = vec![
        ("home", &prepared.home),
        ("tmp", &prepared.tmp),
        ("state", &prepared.state),
        ("bin", &prepared.bin),
    ];
    if let Some(v) = &prepared.vartmp {
        held.push(("vartmp", v));
    }
    if let Some(t) = &tools {
        held.push(("tools", t));
    }
    if let Some(b) = &skein_bin {
        held.push(("skeinbin", b));
    }
    use std::os::unix::process::CommandExt;
    let mut launch = std::process::Command::new(launcher);
    // A visiting box is never the workshop box, whatever else was set (SKEIN-1742).
    if visiting {
        launch.env("SKEIN_BOX_PRIVILEGED", "0");
    }
    let err = launch
        .args(&args[2..])
        .env(HELD_ENV, hand_over(&held))
        // What the launcher runs last, to exec bwrap with the start of the list built here: this
        // binary, as the kernel names it, so it is the one that held the descriptors.
        .env(EXEC_ENV, std::env::current_exe().unwrap_or_default())
        .exec();
    fail(
        1,
        &format!("skein: {box_name} cannot start: the launcher {launcher} did not run ({err})"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::tempdir;

    /// **Whatever listens at the box's socket is the box running, and it is told nothing** (ISO-6):
    /// the socket is in the box's own root and the check runs outside every box.
    ///
    /// What makes it fail: the check made with a tmux client, which speaks to this listener and
    /// reads its hang-up as no server.
    #[test]
    fn a_socket_something_listens_on_is_a_running_box() {
        let dir = crate::testutil::tempdir();
        let sock = dir.join("session.sock");
        let at = sock.to_str().unwrap();
        assert_eq!(already_running("web", at), None, "nothing is there yet");
        let listening = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let sent = std::thread::spawn(move || {
            let (mut from, _) = listening.accept().unwrap();
            let mut first = [0u8; 1];
            std::io::Read::read(&mut from, &mut first).unwrap_or(0)
        });
        assert_eq!(already_running("web", at).map(|(code, _)| code), Some(4));
        assert_eq!(sent.join().unwrap(), 0, "the check spoke to the socket");
        // A process another test is starting holds a copy of the listener until it runs its program.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while already_running("web", at).is_some() {
            assert!(std::time::Instant::now() < until, "the listener is gone");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // One that may not be asked is not one with nothing behind it (SKEIN-2070). Root may ask any.
        // SAFETY: takes nothing and cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt as _;
            let barred = dir.join("barred.sock");
            let _listening = std::os::unix::net::UnixListener::bind(&barred).unwrap();
            std::fs::set_permissions(&barred, std::fs::Permissions::from_mode(0o000)).unwrap();
            let refused = already_running("web", barred.to_str().unwrap());
            assert_eq!(refused.map(|(code, _)| code), Some(1));
        }
    }

    /// The names in a directory, sorted, with each one's mode: what a write through a link into it
    /// would change.
    fn listing(dir: &Path) -> Vec<(String, u32)> {
        use std::os::unix::fs::MetadataExt;
        let mut names: Vec<(String, u32)> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                let mode = std::fs::symlink_metadata(e.path()).unwrap().mode();
                (e.file_name().to_string_lossy().into_owned(), mode)
            })
            .collect();
        names.sort();
        let own = std::fs::metadata(dir).unwrap().mode();
        names.push((".".into(), own));
        names
    }

    /// **A link at any of a box's own directories is refused at its open, and nothing is written
    /// through it** (SKEIN-1518 slice 9; SKEIN-1254, SKEIN-1287).
    ///
    /// Each directory gets its own box root, with a link at that one name leading to a decoy
    /// directory outside the root: a directory this uid owns, as another box's home or the fleet's
    /// own state is. The sandbox's home has a `.gitconfig` to seed and a login to move, and the box
    /// a tree to trust, so every write the start makes has somewhere to land if the link is followed.
    /// The control is the same root with no link, which starts.
    ///
    /// What makes it fail: dropping `O_NOFOLLOW` from [`hold`]'s open. The open then follows the
    /// link into the decoy, which passes the owner check, and the start writes through it: the
    /// seed, `.claude/`, the login and `.claude.json` for `home`, the mode for `tmp`, the login and
    /// settings for `home/.claude`. The refusal assertion fails for every name, and the listing for
    /// most of them.
    #[test]
    fn a_link_at_any_of_a_boxs_own_directories_is_refused_and_nothing_is_written_through_it() {
        // A start asks which cgroups are the boxes', which `$SKEIN_TEST_DOCKER_ROOTLESS` decides.
        let _lock = crate::testutil::env_lock();
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir();
        let base: &Path = dir.as_ref();
        let sandbox = base.join("sandbox-home");
        std::fs::create_dir_all(sandbox.join(".claude")).unwrap();
        std::fs::write(sandbox.join(".gitconfig"), "[user]\n\tname = skein-test\n").unwrap();
        std::fs::write(
            sandbox.join(".claude").join(LOGIN_REL),
            r#"{"claudeAiOauth":{"accessToken":"skein-test-canon"}}"#,
        )
        .unwrap();
        let mut names = vec![
            "home",
            "tmp",
            "home/.local",
            "home/.local/state",
            "bin",
            "home/.claude",
        ];
        if !base.starts_with("/var/tmp/") {
            names.push("vartmp");
        }
        for (i, rel) in names.into_iter().enumerate() {
            let root = base.join(format!("box-{i}"));
            std::fs::create_dir_all(root.join("tree")).unwrap();
            let decoy = base.join(format!("decoy-{i}"));
            std::fs::create_dir_all(&decoy).unwrap();
            std::fs::write(decoy.join("sentinel"), "nothing may write here\n").unwrap();
            std::fs::set_permissions(&decoy, std::fs::Permissions::from_mode(0o755)).unwrap();
            if let Some(parent) = Path::new(rel).parent() {
                std::fs::create_dir_all(root.join(parent)).unwrap();
            }
            std::os::unix::fs::symlink(&decoy, root.join(rel)).unwrap();
            let before = listing(&decoy);

            let mut said = String::new();
            let got = prepare(
                "skein-test",
                &root,
                &sandbox,
                false,
                "0",
                &later(base),
                &mut |l| said.push_str(l),
            );

            let Err(why) = got else {
                panic!("{rel} was a link to a directory outside the box, and the start went on")
            };
            assert!(
                why.contains(&format!("{} is a symbolic link", root.join(rel).display()))
                    && why.contains("cannot start"),
                "the refusal for {rel} does not name the path and what is wrong with it: {why}"
            );
            assert_eq!(
                listing(&decoy),
                before,
                "the start was refused but something was written through the link at {rel}"
            );
        }

        // The control: the same start with no link goes through, and writes what a link would
        // have let through, so the assertions above have something to miss.
        let root = base.join("plain");
        std::fs::create_dir_all(root.join("tree")).unwrap();
        prepare(
            "skein-test",
            &root,
            &sandbox,
            false,
            "0",
            &later(base),
            &mut |_| {},
        )
        .expect("a box root with no link starts");
        for made in [
            "home/.gitconfig",
            "home/.claude.json",
            "home/.claude/.credentials.json",
            "home/.claude/settings.json",
            "home/.local/state",
            "tmp",
            "bin",
        ] {
            assert!(
                root.join(made).exists(),
                "the control start did not make {made}"
            );
        }
    }

    /// No chats, 40 days from now, when all a test makes is old.
    fn later(base: &Path) -> Chats {
        Chats {
            at: base.join("chats"),
            now: std::time::SystemTime::now() + std::time::Duration::from_secs(40 * 24 * 3600),
        }
    }

    /// **A box's start keeps its chats: `cleanupPeriodDays` is written where nobody set it, and a
    /// period somebody set stays** (SKEIN-1847). Where it wrote it, what sessions left beside their
    /// chats is cleared by the start, and where somebody set one it is left to Claude Code.
    ///
    /// What makes it fail: the start not writing the key, so Claude Code deletes chats after its
    /// own 30 days; the start not clearing the rest, or clearing it over the person's own period;
    /// writing the key over the person's value; dropping the file's other keys; or writing
    /// through a link at the file's name, or over a file that is not JSON, without a word.
    #[test]
    fn a_start_keeps_a_boxs_chats_unless_somebody_set_how_long() {
        // A start asks which cgroups are the boxes', which `$SKEIN_TEST_DOCKER_ROOTLESS` decides.
        let _lock = crate::testutil::env_lock();
        const OLD: &str = "session-env/00000001-0000-4000-8000-000000000000";
        let dir = tempdir();
        let base: &Path = dir.as_ref();
        let sandbox = base.join("sandbox-home");
        std::fs::create_dir_all(&sandbox).unwrap();
        let start = |name: &str, plant: &dyn Fn(&Path)| {
            let root = base.join(name);
            let claude = root.join("home/.claude");
            std::fs::create_dir_all(root.join("tree")).unwrap();
            std::fs::create_dir_all(&claude).unwrap();
            plant(&claude.join("settings.json"));
            std::fs::create_dir_all(claude.join(OLD)).unwrap();
            let mut said = String::new();
            prepare(
                "skein-test",
                &root,
                &sandbox,
                false,
                "0",
                &later(base),
                &mut |l| said.push_str(l),
            )
            .expect("the start goes on");
            (claude.join("settings.json"), said)
        };
        let left = |at: &Path| at.with_file_name(OLD).exists();
        let read = |at: &Path| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(at).unwrap()).unwrap()
        };

        let (fresh, _) = start("fresh", &|_| {});
        assert_eq!(read(&fresh)["cleanupPeriodDays"], 36_500);
        assert!(!left(&fresh), "an ended session's files were not cleared");

        let (theirs, _) = start("theirs", &|at| {
            std::fs::write(at, r#"{"cleanupPeriodDays": 7, "model": "opus"}"#).unwrap()
        });
        assert_eq!(read(&theirs)["cleanupPeriodDays"], 7);
        assert_eq!(read(&theirs)["model"], "opus");
        assert!(left(&theirs), "cleared over a period somebody set");

        let (others, _) = start("others", &|at| {
            std::fs::write(at, r#"{"model": "opus"}"#).unwrap()
        });
        assert_eq!(read(&others)["cleanupPeriodDays"], 36_500);
        assert_eq!(read(&others)["model"], "opus");

        let (broken, said) = start("broken", &|at| std::fs::write(at, "{ not json").unwrap());
        assert_eq!(std::fs::read_to_string(&broken).unwrap(), "{ not json");
        assert!(said.contains("may delete chats"), "{said}");

        let decoy = base.join("decoy.json");
        std::fs::write(&decoy, "{}").unwrap();
        start("linked", &|at| {
            std::os::unix::fs::symlink(&decoy, at).unwrap()
        });
        assert_eq!(
            std::fs::read_to_string(&decoy).unwrap(),
            "{}",
            "the start wrote through a link at settings.json"
        );
    }

    /// **What a box is given of its repo's and the fleet's, word for word, and the files written for
    /// it** (SKEIN-1518, slice 9 step 4).
    ///
    /// [`fleet_binds`] over a fixture fleet with every kind of entry it sorts: an npm prefix with
    /// the managed command and package, others beside them, a scoped package, dot files, a dangling
    /// link and a `.skein-sandbox` of its own; a bootstrap toolchain with a `stable-`, a `1.`, a
    /// nightly, a name with a space, a dot name and a link. A descriptor is read back as the name
    /// of the file it holds, so the words prove what is bound there and not that a number was used.
    ///
    /// What makes it fail: a managed command or package shared from the sandbox as well as bound
    /// from the depot; an item of the prefix missed, or the prefix left writable; a toolchain under
    /// the wrong name, or the `stable-` alias missed; a link among the toolchains, or at the box's
    /// `.rustup`, `.cargo` or `.cargo/bin`, followed; a `~/.rustup` composed where the tools area holds the toolchain; the
    /// missing toolchain's channel cut at the wrong length.
    #[test]
    fn a_box_is_given_its_repos_and_the_fleets_directories_word_for_word() {
        let dir = tempdir();
        let base: &Path = dir.as_ref();
        let t = "x86_64-unknown-linux-gnu";
        let touch = |at: String| {
            std::fs::create_dir_all(Path::new(&at).parent().unwrap()).unwrap();
            std::fs::write(at, "").unwrap();
        };
        let link = |to: &str, at: String| {
            std::fs::create_dir_all(Path::new(&at).parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(to, at).unwrap();
        };
        let cli_words = "--tmpfs P --dir P/bin --dir P/lib/node_modules --ro-bind P P/.skein-sandbox \
             --symlink P/.skein-sandbox/bin/npm P/bin/npm \
             --symlink P/.skein-sandbox/bin/.hidden P/bin/.hidden \
             --symlink P/.skein-sandbox/dangling P/dangling \
             --symlink P/.skein-sandbox/etc P/etc \
             --symlink P/.skein-sandbox/lib/libfoo.so P/lib/libfoo.so \
             --symlink P/.skein-sandbox/lib/node_modules/@anthropic-ai/sdk P/lib/node_modules/@anthropic-ai/sdk \
             --symlink P/.skein-sandbox/lib/node_modules/npm P/lib/node_modules/npm \
             --symlink P/.skein-sandbox/lib/node_modules/.package-lock.json P/lib/node_modules/.package-lock.json \
             --symlink P/.skein-sandbox/.npmrc P/.npmrc \
             --ro-bind S/depot/agent-cli/claude@2.1.0/lib/node_modules/@anthropic-ai/claude-code P/lib/node_modules/@anthropic-ai/claude-code \
             --symlink ../lib/node_modules/@anthropic-ai/claude-code/cli.js P/bin/claude \
             --remount-ro P";
        let bootstrap =
            "--ro-bind S/toolchain S/toolchain --ro-bind S/toolchain/cargo/bin H/.cargo/bin \
             --ro-bind-fd <rustup> H/.cargo/bin/rustup";
        let composed = "--tmpfs H/.rustup --dir H/.rustup/update-hashes --dir H/.rustup/toolchains";
        let sealed =
            "--ro-bind-fd <rustup-settings.toml> H/.rustup/settings.toml --remount-ro H/.rustup";
        let tcs = "H/.rustup/toolchains";
        let entry = "S/depot/rust-toolchain";
        struct Case {
            what: &'static str,
            versions: String,
            held: bool,
            /// What in the box's home is a link out of it, or empty.
            linked: &'static str,
            toolchain: bool,
            words: String,
            rustup_home: Option<&'static str>,
            default: Option<String>,
            shim: [String; 4],
        }
        let shim = |missing: &str, at: &str, channel: &str, area: &str| {
            [missing, at, channel, area].map(str::to_string)
        };
        let cases = [
            Case {
                what: "a CLI, a default toolchain, a pinned one and a missing one",
                versions: format!(
                    "claude=claude@2.1.0 rust=1.85.0-{t} rust-repo=nightly-2026-01-01-{t} \
                     rust-repo-missing=nightly-2026-02-03-{t}+abc"
                ),
                held: false,
                linked: "",
                toolchain: true,
                words: format!(
                    "--ro-bind S/depot S/depot {cli_words} {bootstrap} {composed} \
                     --ro-bind {entry}/1.85.0-{t} {tcs}/1.85.0-{t} \
                     --ro-bind {entry}/1.85.0-{t} {tcs}/stable-{t} \
                     --ro-bind {entry}/nightly-2026-01-01-{t} {tcs}/nightly-2026-01-01-{t} \
                     {sealed} --ro-bind S/browsers S/browsers"
                ),
                rustup_home: Some("H/.rustup"),
                default: Some(format!("1.85.0-{t}")),
                shim: shim(
                    &format!("nightly-2026-02-03-{t}+abc"),
                    &format!("nightly-2026-02-03-{t}"),
                    "nightly-2026-02-03",
                    "",
                ),
            },
            Case {
                what: "a pinned toolchain and no default: the bootstrap's stay",
                versions: format!("rust-repo=1.80.0-{t}@x rust-repo-missing=beta-2026-01-02-{t}"),
                held: false,
                linked: "",
                toolchain: true,
                words: format!(
                    "--ro-bind S/depot S/depot --ro-bind P P {bootstrap} {composed} \
                     --ro-bind S/toolchain/rustup/toolchains/nightly-2026-01-01-{t} {tcs}/nightly-2026-01-01-{t} \
                     --ro-bind S/toolchain/rustup/toolchains/stable-{t} {tcs}/stable-{t} \
                     --ro-bind {entry}/1.80.0-{t}@x {tcs}/1.80.0-{t} \
                     {sealed} --ro-bind S/browsers S/browsers"
                ),
                rustup_home: Some("H/.rustup"),
                default: Some(format!("stable-{t}")),
                shim: shim(
                    &format!("beta-2026-01-02-{t}"),
                    &format!("beta-2026-01-02-{t}"),
                    "beta-2026-01-02",
                    "",
                ),
            },
            Case {
                what: "a tools area and skein's commands held, and a default",
                versions: format!("rust=1.85.0-{t} rust-repo-missing=1.70.0-{t}"),
                held: true,
                linked: "",
                toolchain: true,
                words: format!(
                    "--bind-fd 9001 H/.repo-tools --ro-bind-fd 9002 H/.skein-bin \
                     --ro-bind S/depot S/depot --ro-bind P P {bootstrap} --ro-bind S/browsers S/browsers"
                ),
                rustup_home: Some("H/.repo-tools/rustup"),
                default: None,
                shim: shim(
                    &format!("1.70.0-{t}"),
                    &format!("1.70.0-{t}"),
                    "1.70.0",
                    &format!("S/depot/rust-toolchain/1.85.0-{t}"),
                ),
            },
            Case {
                what: "a tools area and no default: the bootstrap's stable is the area's",
                versions: String::new(),
                held: true,
                linked: "",
                toolchain: true,
                words: format!(
                    "--bind-fd 9001 H/.repo-tools --ro-bind-fd 9002 H/.skein-bin \
                     --ro-bind S/depot S/depot --ro-bind P P {bootstrap} --ro-bind S/browsers S/browsers"
                ),
                rustup_home: Some("H/.repo-tools/rustup"),
                default: None,
                shim: shim("", "", "", &format!("S/toolchain/rustup/toolchains/stable-{t}")),
            },
            Case {
                what: "a .rustup that is a link out of the box",
                versions: format!("rust=1.85.0-{t}"),
                held: false,
                linked: ".rustup",
                toolchain: true,
                words: format!(
                    "--ro-bind S/depot S/depot --ro-bind P P {bootstrap} --ro-bind S/browsers S/browsers"
                ),
                rustup_home: None,
                default: None,
                shim: shim("", "", "", ""),
            },
            Case {
                what: "a .cargo that is a link out of the box: no toolchain, and a sentence",
                versions: format!("rust=1.85.0-{t}"),
                held: false,
                linked: ".cargo",
                toolchain: true,
                words: "--ro-bind S/depot S/depot --ro-bind P P --ro-bind S/browsers S/browsers"
                    .to_string(),
                rustup_home: None,
                default: None,
                shim: shim("", "", "", ""),
            },
            Case {
                what: "a .cargo/bin that is a link out of the box: the same",
                versions: format!("rust=1.85.0-{t}"),
                held: false,
                linked: ".cargo/bin",
                toolchain: true,
                words: "--ro-bind S/depot S/depot --ro-bind P P --ro-bind S/browsers S/browsers"
                    .to_string(),
                rustup_home: None,
                default: None,
                shim: shim("", "", "", ""),
            },
            Case {
                what: "no toolchain on the fleet",
                versions: format!("rust=1.85.0-{t}"),
                held: false,
                linked: "",
                toolchain: false,
                words: "--ro-bind S/depot S/depot --ro-bind P P --ro-bind S/browsers S/browsers"
                    .to_string(),
                rustup_home: None,
                default: None,
                shim: shim("", "", "", ""),
            },
        ];
        for (n, case) in cases.iter().enumerate() {
            let what = case.what;
            let at = |rel: &str| format!("{}/{n}/{rel}", base.display());
            let (home, fleet, prefix) = (at("home"), at("fleet"), at("npm"));
            let (root, skein) = (at("boxes/web-main"), format!("{fleet}/.skein"));
            for rel in [
                "bin/claude",
                "bin/npm",
                "bin/.hidden",
                "lib/node_modules/@anthropic-ai/claude-code/cli.js",
                "lib/node_modules/@anthropic-ai/sdk/index.js",
                "lib/node_modules/npm/index.js",
                "lib/node_modules/.package-lock.json",
                "lib/libfoo.so",
                "etc/npmrc",
                ".npmrc",
                ".skein-sandbox/x",
            ] {
                touch(format!("{prefix}/{rel}"));
            }
            link("nowhere", format!("{prefix}/dangling"));
            link(
                "../lib/node_modules/@anthropic-ai/claude-code/cli.js",
                format!("{skein}/depot/agent-cli/claude@2.1.0/bin/claude"),
            );
            if case.toolchain {
                touch(format!("{skein}/toolchain/cargo/bin/rustup"));
                let held = format!("{skein}/toolchain/rustup/toolchains");
                for tc in [
                    format!("1.80.0-{t}"),
                    format!("nightly-2026-01-01-{t}"),
                    format!("stable-{t}"),
                    "we ird".into(),
                    ".hidden".into(),
                ] {
                    std::fs::create_dir_all(format!("{held}/{tc}")).unwrap();
                }
                link(&format!("{held}/stable-{t}"), format!("{held}/linked"));
            }
            let (home_at, bin_at) = (format!("{root}/home"), format!("{root}/bin"));
            for d in [&home_at, &bin_at, &at("elsewhere")] {
                std::fs::create_dir_all(d).unwrap();
            }
            if !case.linked.is_empty() {
                link(&at("elsewhere"), format!("{home_at}/{}", case.linked));
            }
            let bin = Held::open_path(Path::new(&bin_at)).unwrap();
            let mut told: Vec<String> = Vec::new();
            let of = FleetOf {
                box_name: "web-main",
                home: &home,
                home_at: &Held::open_path(Path::new(&home_at)).unwrap(),
                bin: &bin,
                root: &root,
                fleet_root: &fleet,
                versions: &case.versions,
                npm_prefix: &prefix,
                tools_fd: case.held.then_some(9001),
                skeinbin_fd: case.held.then_some(9002),
            };
            let (words, rustup_home) = fleet_binds(&of, &mut |s| told.push(s.to_string()))
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(
                told.iter().filter(|s| s.contains("~/.cargo/bin")).count(),
                usize::from(case.linked.starts_with(".cargo")),
                "{what}: {told:?}"
            );

            for rel in words
                .iter()
                .filter_map(|w| w.strip_prefix(&format!("{home}/")))
            {
                assert!(
                    binds::covered_in_home().any(|c| Path::new(rel).starts_with(c)),
                    "{what}: {rel} is mounted in the home and not listed as covered"
                );
            }

            let short = |w: &str| {
                w.replace(&skein, "S")
                    .replace(&home, "H")
                    .replace(&prefix, "P")
            };
            let mut said: Vec<String> = Vec::new();
            for w in &words {
                let file = said
                    .last()
                    .filter(|f| *f == "--ro-bind-fd")
                    .and_then(|_| std::fs::read_link(format!("/proc/self/fd/{w}")).ok());
                said.push(match file {
                    Some(f) => {
                        assert_eq!(f.parent(), Some(Path::new(&bin_at)), "{what}: {f:?}");
                        // SAFETY: the descriptor fleet_binds left open for bwrap, owned by nothing.
                        drop(unsafe { OwnedFd::from_raw_fd(w.parse().unwrap()) });
                        format!("<{}>", f.file_name().unwrap().to_string_lossy())
                    }
                    None => short(w),
                });
            }
            let want: Vec<&str> = case.words.split_whitespace().collect();
            assert_eq!(said, want, "{what}");
            assert_eq!(
                rustup_home.as_deref().map(short).as_deref(),
                case.rustup_home,
                "{what}"
            );

            let settings = std::fs::read_to_string(format!("{bin_at}/rustup-settings.toml")).ok();
            assert_eq!(
                settings,
                case.default.as_ref().map(|d| format!(
                    "version = \"12\"\ndefault_toolchain = \"{d}\"\nprofile = \"minimal\"\n\n[overrides]\n"
                )),
                "{what}"
            );
            assert!(
                std::fs::read_dir(at("elsewhere")).unwrap().next().is_none(),
                "{what}: something was written through the box's link"
            );
            let Ok(text) = std::fs::read_to_string(format!("{bin_at}/rustup")) else {
                assert!(
                    !case.words.contains("<rustup>"),
                    "{what}: no rustup shim was written"
                );
                continue;
            };
            let body = text.split_once("skein_area_tc=").unwrap().1;
            assert_eq!(
                body.split_once('\n').unwrap().1,
                super::super::kit::RUSTUP_SHIM_SH,
                "{what}"
            );
            let head: Vec<&str> = text.lines().take(4).collect();
            let read = std::process::Command::new("bash")
                .arg("-c")
                .arg(format!(
                    "{}\nprintf '%s\\n' \"$skein_rustup\" \"$skein_tree\" \"$skein_missing\" \
                     \"$skein_missing_at\" \"$skein_channel\" \"$skein_area_tc\"",
                    head.join("\n")
                ))
                .output()
                .unwrap();
            let read = String::from_utf8_lossy(&read.stdout).into_owned();
            let read: Vec<String> = read.lines().map(short).collect();
            let mut want = vec![
                "S/toolchain/cargo/bin/rustup".to_string(),
                format!("{root}/tree"),
            ];
            want.extend(case.shim.clone());
            assert_eq!(read, want, "{what}");
        }
    }

    /// **A repo's kinds are read as whole words, and a box with a notice says it in its own pane
    /// before the pane's command** (SKEIN-1373, SKEIN-846). Read back by a shell, as bwrap runs it.
    ///
    /// What makes it fail: kinds other than every one when skein named none; a word that is not a
    /// kind handed on, or a box told of no kinds given every cache; the notice read as shell; the
    /// pane's command cut short, or its words split.
    #[test]
    fn a_boxs_kinds_are_read_and_its_pane_says_the_notice_first() {
        assert_eq!(repo_kinds(None), "rust node python go");
        assert_eq!(repo_kinds(Some("")), "");
        assert_eq!(repo_kinds(Some(" node  rust; $(id) go ")), "node go");

        let pane = ["printf", "<%s>", "a  b", "--"].map(str::to_string);
        let ran = |notice: &str| {
            let words = pane_words(&pane, notice);
            let out = std::process::Command::new(&words[0])
                .args(&words[1..])
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(ran(""), "<a  b><-->");
        assert_eq!(
            ran("it's \"$HOME\" `id` %s"),
            "\nit's \"$HOME\" `id` %s\n\n<a  b><-->"
        );
    }

    /// **A box's signals are walled in by the fleet's own skein, and its state says how the start
    /// went** (SKEIN-1898, SKEIN-1901).
    ///
    /// What makes it fail: the wall left out for a box that is not the workshop box, or put round
    /// that one; its program named through the `current` link an update swaps; a fleet with no
    /// skein, one that cannot run, or a kernel without scoping read as scoped or not said; a state
    /// written through a link the state directory holds.
    #[test]
    fn a_boxs_signals_are_walled_in_and_its_state_says_so() {
        let dir = tempdir();
        let fleet = dir.join("fleet");
        let bin = fleet.join(".skein/v1/skein");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("v1/skein", fleet.join(".skein/skein")).unwrap();
        let yes = || Ok(crate::scope::SCOPE_ABI);
        let ask = |privileged: bool, support: &dyn Fn() -> Result<i64, String>| {
            let mut said = String::new();
            let (words, state) = signal_wall(
                "web-main",
                privileged,
                fleet.to_str().unwrap(),
                support,
                &mut |l| said.push_str(l),
            );
            (words, state, said)
        };
        let none = |(words, state, said): (Vec<String>, String, String)| {
            assert_eq!((words, state), (vec![], "unscoped no-skein".to_string()));
            assert!(
                said.contains("web-main starts with its signals unscoped"),
                "{said}"
            );
        };
        // No skein at the far end of the link, then one nothing can run.
        none(ask(false, &yes));
        std::fs::write(&bin, "#!/bin/sh\n").unwrap();
        none(ask(false, &yes));

        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let real = std::fs::canonicalize(&bin).unwrap();
        let wall = vec![
            real.to_str().unwrap().to_string(),
            "scope-signals".to_string(),
            "--".to_string(),
        ];
        assert_eq!(
            ask(false, &yes),
            (wall.clone(), "scoped".to_string(), String::new())
        );
        assert_eq!(
            ask(false, &|| Err("this kernel has none".to_string())),
            (
                wall.clone(),
                "unscoped this kernel has none".to_string(),
                String::new()
            )
        );
        assert_eq!(
            ask(true, &yes),
            (vec![], "workshop".to_string(), String::new())
        );
        let state = dir.join("state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(dir.join("victim"), "whole").unwrap();
        std::os::unix::fs::symlink("../victim", state.join("signals.state")).unwrap();
        record_signals(&Held::open_path(&state).unwrap(), "scoped");
        let at = state.join("signals.state");
        assert!(!at.is_symlink(), "the state was written through a link");
        assert_eq!(std::fs::read_to_string(&at).unwrap(), "scoped\n");
        assert_eq!(
            std::fs::read_to_string(dir.join("victim")).unwrap(),
            "whole"
        );
    }

    /// **The store is recorded in the box's own checkout, and nowhere a link leads** (SKEIN-1174,
    /// SKEIN-1255).
    ///
    /// What makes it fail: the record not made, or not made again when the store moved; one made for
    /// a box with no store, or a store that is not there; a link at the record written through; a
    /// `.git` or a checkout that is a link followed; a linked worktree's `.git` file complained of.
    #[test]
    fn a_boxs_store_is_recorded_in_its_own_checkout_and_nowhere_else() {
        let dir = tempdir();
        let base = std::fs::canonicalize::<&Path>(dir.as_ref()).unwrap();
        let store = |name: &str| {
            let at = base.join(name);
            std::fs::create_dir_all(&at).unwrap();
            at.to_string_lossy().into_owned()
        };
        let (one, two) = (store("one"), store("two"));
        let record = |root: &Path, store: &str| {
            let mut said = Vec::new();
            record_store("web-main", root, store, &mut |l| said.push(l.to_string()));
            said
        };
        let root = base.join("web-main");
        let at = root.join("tree/.git/skein-store");
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        let elsewhere = base.join("elsewhere");
        std::fs::write(&elsewhere, "not the box's\n").unwrap();

        for none in ["", "/nonexistent/store"] {
            assert_eq!(record(&root, none), Vec::<String>::new());
            assert!(!at.exists(), "a record of the store {none:?}");
        }
        std::os::unix::fs::symlink(&elsewhere, &at).unwrap();
        for store in [&one, &two] {
            assert_eq!(record(&root, store), Vec::<String>::new());
            assert_eq!(std::fs::read_to_string(&at).unwrap(), format!("{store}\n"));
        }
        assert_eq!(
            std::fs::read_to_string(&elsewhere).unwrap(),
            "not the box's\n"
        );

        // A `.git` that is a link, then a checkout that is one.
        let git = root.join("tree/.git");
        let decoy = base.join("decoy");
        std::fs::create_dir_all(decoy.join(".git")).unwrap();
        std::fs::remove_dir_all(&git).unwrap();
        std::os::unix::fs::symlink(decoy.join(".git"), &git).unwrap();
        let said = record(&root, &one);
        assert!(said[0].contains("not a directory of its own"), "{said:?}");
        std::fs::remove_file(&git).unwrap();
        std::fs::remove_dir(root.join("tree")).unwrap();
        std::os::unix::fs::symlink(&decoy, root.join("tree")).unwrap();
        let said = record(&root, &one);
        assert!(said[0].contains("not a directory of its own"), "{said:?}");
        assert!(!decoy.join(".git/skein-store").exists());

        // A linked worktree: its `.git` is a file, and there is nowhere of its own to write.
        std::fs::remove_file(root.join("tree")).unwrap();
        std::fs::create_dir(root.join("tree")).unwrap();
        std::fs::write(&git, "gitdir: elsewhere\n").unwrap();
        assert_eq!(record(&root, &one), Vec::<String>::new());
    }

    /// **What is kept of a file made for a box only reads it** (SKEIN-2143): the start still has it
    /// when the box's first command runs, and a shim somebody has open to write cannot be run ("Text
    /// file busy"). It is that file, whatever its mode and whatever is at its name since.
    ///
    /// What makes it fail: the descriptor it was written through returned.
    #[test]
    fn what_is_kept_of_a_file_made_for_a_box_only_reads_it() {
        let dir = tempdir();
        let at = Held::open_path(dir.as_ref()).unwrap();
        for mode in [0o755, 0o000] {
            let kept = write_new_kept(&at, "shim", b"#!/bin/sh\n", mode, None).unwrap();
            std::fs::remove_file(dir.join("shim")).unwrap();
            // SAFETY: a valid descriptor, asked for its flags.
            let flags = unsafe { libc::fcntl(kept.as_raw_fd(), libc::F_GETFL) };
            assert_eq!(flags & libc::O_ACCMODE, libc::O_RDONLY, "mode {mode:o}");
            let mut said = String::new();
            std::fs::File::from(kept).read_to_string(&mut said).unwrap();
            assert_eq!(said, "#!/bin/sh\n");
        }
    }

    /// **A box started inside a box makes the outer box's containers, and touches no others**: one
    /// `docker run` in it reaches the daemon with the outer box's name and cgroup and no second pair,
    /// it stops what it made, and it is refused the containers of a box of the outer fleet that has
    /// its own name. A box inside that one is the same. The docker is a stub that writes down what
    /// reaches it; what bwrap would mount at `docker.real` is linked there.
    ///
    /// What makes it fail: the shim put over the outer box's shim (both stamp, and each refuses what
    /// the other made); the nested box's own name or fleet written into its shim.
    #[test]
    fn a_box_inside_a_box_makes_the_outer_boxs_containers_and_touches_no_others() {
        let _lock = crate::testutil::env_lock();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_TEST_DOCKER_ROOTLESS", "0");
        let dir = tempdir();
        let base = std::fs::canonicalize::<&Path>(dir.as_ref()).unwrap();
        let log = base.join("log");
        std::fs::create_dir_all(base.join("path")).unwrap();
        // Three containers: one made in `web-main`, one of a box named as the nested box is, and an
        // unlabelled one compose started in `web-main`'s checkout.
        let stub = r#"#!/bin/sh
# None of them has a volume.
case "$*" in *.Mounts*) exit ;; esac
case "$1 $2" in
  "container inspect")
    for c in "$@"; do
      case "$c" in
        made) echo '/made|web-main|' ;;
        other) echo '/other|inner|' ;;
        stack) echo '/stack||@FLEET@/web-main/tree' ;;
      esac
    done ;;
  *) printf '%s\n' "$*" >> '@LOG@' ;;
esac
"#;
        let outer_fleet = base.join("outer fleet");
        crate::testutil::write_executable(
            base.join("path/docker"),
            stub.replace("@LOG@", log.to_str().unwrap())
                .replace("@FLEET@", outer_fleet.to_str().unwrap()),
        );
        let mut path = base.join("path");
        for (name, fleet) in [
            ("web-main", &outer_fleet),
            ("inner", &base.join("nested")),
            ("innermost", &base.join("nested again")),
        ] {
            let root = fleet.join(name);
            let bin = root.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let words = command_binds(&CommandsOf {
                box_name: name,
                root: root.to_str().unwrap(),
                bin: &Held::open_path(&bin).unwrap(),
                fleet_root: fleet.to_str().unwrap(),
                fleet_name: "a-fleet",
                own_repo: "",
                path: path.to_str().unwrap(),
                agent_sock: None,
                docker: None,
            })
            .unwrap();
            let [_, runs, at, _, fd, _] = words.as_slice() else {
                panic!("{name}: not one command, bound with its shim: {words:?}");
            };
            // SAFETY: a descriptor left open for bwrap, owned by nothing here.
            drop(unsafe { OwnedFd::from_raw_fd(fd.parse().unwrap()) });
            std::fs::remove_file(at).unwrap();
            std::os::unix::fs::symlink(runs, at).unwrap();

            // `docker <args>` in the box: whether it ran, what it said, and what reached the daemon.
            let docker = |args: &str| {
                std::fs::write(&log, "").unwrap();
                let out = std::process::Command::new("sh")
                    .arg(bin.join("docker"))
                    .args(args.split(' '))
                    .env_remove("SKEIN_DOCKER_ANY_BOX")
                    .output()
                    .unwrap();
                let said = String::from_utf8(out.stderr).unwrap();
                let reached = std::fs::read_to_string(&log).unwrap();
                (out.status.success(), said, reached)
            };
            let ran = |reached: &str| (true, String::new(), format!("{reached}\n"));
            assert_eq!(
                docker("run -d img"),
                ran("run --label skein.box=web-main --cgroup-parent /skein/containers/web-main -d img"),
                "{name}"
            );
            for mine in ["stop made", "rm -f stack"] {
                assert_eq!(docker(mine), ran(mine), "{name}");
            }
            let (ok, said, reached) = docker("stop other");
            assert!(
                !ok && reached.is_empty() && said.contains("other (box inner)"),
                "{name}: another box's container was reached: {reached}{said}"
            );
            path = bin;
        }
    }

    /// **The `gh`, `git` and `docker` a box runs and the ssh-agent's cover, word for word, and the
    /// files behind them** (SKEIN-1518, slice 9 step 4): [`command_binds`] with every command there,
    /// each behind a link, `gh` itself an outer box's shim, and an agent listening; then with none of
    /// them. The box left a link where each file is written. A descriptor is read back as the file it
    /// holds, so the words prove what is bound and not that a number was used.
    ///
    /// What makes it fail: a shim bound over the link rather than what it resolves to; `gh` run
    /// through the outer box's shim, whose token is that box's (SKEIN-1342); a file written through
    /// the box's link; the agent's cover left out, or bound where there is no agent; a value a shell
    /// reads back differently; a container's parent that is not the daemon's kind, rootful or
    /// rootless; a shim that cannot be written passed over.
    #[test]
    fn a_box_runs_its_own_gh_git_and_docker_and_reaches_no_agent() {
        use std::os::unix::fs::PermissionsExt;
        let _lock = crate::testutil::env_lock();
        let mut env = crate::testutil::env_pins();
        let dir = tempdir();
        let base = std::fs::canonicalize::<&Path>(dir.as_ref()).unwrap();
        let link = |to: &Path, at: &Path| std::os::unix::fs::symlink(to, at).unwrap();
        // The fleet's own skein, which the `git` shim asks through.
        let fleet = base.join("a fleet's root").to_string_lossy().into_owned();
        let asks = format!("{fleet}/.skein/skein");
        std::fs::create_dir_all(format!("{fleet}/.skein")).unwrap();
        std::fs::write(&asks, "").unwrap();
        let sock = base.join("agent.sock");
        let _agent = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let decoy = base.join("decoy");
        std::fs::write(&decoy, "nothing may write here").unwrap();
        for (what, there, rootless) in [
            ("everything there", true, "0"),
            ("rootless Docker", true, "1"),
            ("nothing there", false, "0"),
        ] {
            env.set("SKEIN_TEST_DOCKER_ROOTLESS", rootless);
            let at = |rel: &str| base.join(what).join(rel);
            for d in ["path", "real", "box/bin"] {
                std::fs::create_dir_all(at(d)).unwrap();
            }
            for name in ["gh", "git", "docker"].into_iter().filter(|_| there) {
                std::fs::write(at("real").join(name), "#!/bin/sh\n").unwrap();
                link(&at("real").join(name), &at("path").join(name));
            }
            if there {
                std::fs::write(at("real/inner"), "").unwrap();
                let outer = format!("#!/bin/sh\nskein_gh={}\n", at("real/inner").display());
                // Only a name the shell would leave bare is one this line can carry unquoted.
                std::fs::write(at("real/gh"), outer).unwrap();
            }
            let files = ["bin/gh", "bin/gh.real", "bin/git", "bin/git.real"];
            for f in files.iter().chain(&["bin/docker", "no-ssh-agent"]) {
                link(&decoy, &at("box").join(f));
            }
            let (root, path) = (at("box"), at("path"));
            let (root, path) = (root.to_string_lossy(), path.to_string_lossy());
            let bin = Held::open_path(&at("box/bin")).unwrap();
            let of = |sock| CommandsOf {
                box_name: "web-main",
                root: &root,
                bin: &bin,
                fleet_root: &fleet,
                fleet_name: "o'fleet",
                own_repo: "acme/web app",
                path: &path,
                agent_sock: sock,
                docker: None,
            };
            let agent = if there { sock.to_str() } else { None };
            let words = command_binds(&of(agent)).unwrap_or_else(|e| panic!("{what}: {e}"));

            let mut said: Vec<String> = Vec::new();
            for w in &words {
                let from_fd = said.last().is_some_and(|l| l == "--ro-bind-fd");
                said.push(match from_fd {
                    true => {
                        // SAFETY: a descriptor left open for bwrap, owned by nothing here.
                        let fd = unsafe { OwnedFd::from_raw_fd(w.parse().unwrap()) };
                        let file = format!("/proc/self/fd/{}", fd.as_raw_fd());
                        std::fs::read_link(file).unwrap().display().to_string()
                    }
                    false => w.clone(),
                });
            }
            let bound = |name: &str, runs: &str| {
                let (real, runs) = (at("real").join(name), at("real").join(runs));
                [
                    "--ro-bind".to_string(),
                    runs.display().to_string(),
                    format!("{root}/bin/{name}.real"),
                    "--ro-bind-fd".into(),
                    format!("{root}/bin/{name}"),
                    real.display().to_string(),
                ]
                .to_vec()
            };
            let cover = vec![
                "--ro-bind-fd".to_string(),
                format!("{root}/no-ssh-agent"),
                sock.display().to_string(),
            ];
            let want = match there {
                true => [
                    bound("gh", "inner"),
                    cover,
                    bound("git", "git"),
                    bound("docker", "docker"),
                ]
                .concat(),
                false => Vec::new(),
            };
            assert_eq!(said, want, "{what}");
            assert_eq!(
                std::fs::read_to_string(&decoy).unwrap(),
                "nothing may write here",
                "{what}: written through the box's link"
            );
            let cover = std::fs::symlink_metadata(at("box/no-ssh-agent")).unwrap();
            assert!(cover.is_file() && cover.len() == 0, "{what}: no cover file");
            if !there {
                assert!(command_binds(&of(Some("/nonexistent/agent")))
                    .unwrap()
                    .is_empty());
                continue;
            }

            let parent = match rootless {
                "1" => "skein-containers-web\\x2dmain.slice",
                _ => "/skein/containers/web-main",
            };
            let real = |name: &str| format!("{root}/bin/{name}.real");
            for (name, values, body) in [
                (
                    "gh",
                    vec![
                        ("skein_gh", real("gh")),
                        (
                            "skein_gh_helper",
                            format!("{fleet}/.skein/git-credential-skein"),
                        ),
                        ("skein_gh_own", "acme/web app".into()),
                    ],
                    super::super::kit::GH_SHIM_SH,
                ),
                (
                    "git",
                    vec![
                        ("skein_box", "web-main".into()),
                        ("skein_asks", asks.clone()),
                        ("skein_git", real("git")),
                        (
                            "skein_blocked",
                            crate::place::Way::here().github_walled_in_a_box("o'fleet"),
                        ),
                        (
                            "skein_unreached",
                            crate::place::Way::here().github_unreached_in_a_box("o'fleet"),
                        ),
                    ],
                    super::super::kit::GIT_SHIM_SH,
                ),
                (
                    "docker",
                    vec![
                        ("skein_box", "web-main".into()),
                        ("skein_docker", real("docker")),
                        ("skein_fleet", fleet.clone()),
                        ("skein_cgroup_parent", parent.into()),
                    ],
                    super::super::kit::DOCKER_SHIM_SH,
                ),
            ] {
                let file = at("box/bin").join(name);
                let text = std::fs::read_to_string(&file).unwrap();
                let mode = std::fs::metadata(&file).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o755, "{what}: {name}");
                let head = text.strip_suffix(body).unwrap_or_else(|| {
                    panic!("{what}: the {name} shim does not end in its static body")
                });
                let names: Vec<String> = values.iter().map(|(n, _)| format!("\"${n}\"")).collect();
                let read = std::process::Command::new("sh")
                    .arg("-c")
                    .arg(format!("{head}\nprintf '%s\\n' {}", names.join(" ")))
                    .output()
                    .unwrap();
                let read = String::from_utf8(read.stdout).unwrap();
                let want: Vec<&str> = values.iter().map(|(_, v)| v.as_str()).collect();
                assert_eq!(read.lines().collect::<Vec<_>>(), want, "{what}: {name}");
            }
            assert!(
                std::fs::read_to_string(at("box/bin/gh"))
                    .unwrap()
                    .lines()
                    .nth(1)
                    .is_some_and(|l| l.starts_with("skein_gh=")),
                "a box started from this one would not find the gh behind its shim"
            );

            // A directory where a shim goes: the box does not start without its shim.
            std::fs::remove_file(at("box/bin/git")).unwrap();
            std::fs::create_dir_all(at("box/bin/git/x")).unwrap();
            let why = command_binds(&of(None)).unwrap_err();
            assert!(why.contains("cannot start: its git shim"), "{what}: {why}");
        }
    }
}

//! The Linux jail, modelled on Firecracker's jailer but unprivileged: everything here is done as
//! the person's own user, through a user namespace, with no setuid helper and no root.
//!
//! The order matters and is the order below. The parent makes the cgroup, then clones one child
//! straight into it and into new user, mount, PID, IPC, UTS, network and cgroup namespaces. The
//! parent writes the child's id maps. The child, which is PID 1 of its namespace, then:
//!
//! 0. leaves its caller's session for one of its own, so it has no controlling terminal;
//! 1. forbids nested user namespaces;
//! 2. builds a new root on a tmpfs: each image entry bound read-only, the share and the socket
//!    directory bound read-write with nosuid, nodev and noexec, each `--disk` file bound read-write
//!    the same way under `/disks`, a `/dev` holding only `kvm`, and a
//!    `/proc` of the new PID namespace with nothing but process directories in it;
//! 3. `pivot_root`s into it, detaches the old root and makes the new one read-only;
//! 4. sets rlimits, marks every inherited descriptor close-on-exec;
//! 5. drops every capability, locks the securebits and sets no-new-privileges;
//! 6. applies Landlock, then the seccomp filter, and execs the program.
//!
//! The child ends when the parent does. The terminal's Ctrl-C reaches only the parent, which is in
//! the terminal's session, and PID 1 of a namespace ignores a signal it has no handler for.
//!
//! A failure in the child before the exec is written to a close-on-exec pipe, so the parent can
//! tell "the jail could not be built" (exit 125, with the reason) from "the program ran and
//! failed" (its own exit status).

mod cgroup;
mod landlock;
pub mod seccomp;

use crate::{Config, SeccompMode};
use std::ffi::CString;
use std::fs;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Names in the jail's root that the jail itself owns, so no image entry may take them.
const RESERVED: [&str; 5] = ["share", "sockets", "disks", "dev", "proc"];

fn errno() -> std::io::Error {
    std::io::Error::last_os_error()
}

fn cstr(p: impl AsRef<std::ffi::OsStr>) -> CString {
    CString::new(p.as_ref().as_bytes()).expect("a path with a NUL byte cannot be named")
}

/// Run the program in the jail and return the exit code to pass on: the program's own, or 128 plus
/// the signal that ended it, as a shell would report it.
pub fn run(cfg: &Config) -> Result<u8, String> {
    let image = check_dir(&cfg.image, "--image")?;
    let share = check_dir(&cfg.share, "--share")?;
    let sockets = check_dir(&cfg.sockets, "--sockets")?;
    check_socket_dir(&sockets)?;
    let entries = image_entries(&image)?;
    let disks = disk_files(&cfg.disks)?;
    if cfg.kvm && !Path::new("/dev/kvm").exists() {
        return Err(
            "/dev/kvm does not exist on this machine (pass --no-kvm only for a stand-in)".into(),
        );
    }

    let group = if cfg.no_cgroup {
        eprintln!("skein-vmmjail: running WITHOUT cpu, memory and pids limits (--no-cgroup)");
        None
    } else {
        Some(cgroup::Jail::create(cfg)?)
    };

    // `go` releases the child once its id maps are written; `fail` carries a setup error back.
    let (go_r, go_w) = pipe()?;
    let (fail_r, fail_w) = pipe()?;

    let flags = libc::CLONE_NEWUSER
        | libc::CLONE_NEWNS
        | libc::CLONE_NEWPID
        | libc::CLONE_NEWIPC
        | libc::CLONE_NEWUTS
        | libc::CLONE_NEWNET
        | libc::CLONE_NEWCGROUP;
    let pid = clone3(flags as u64, group.as_ref().map(|g| g.fd()))?;
    if pid == 0 {
        drop(go_w);
        drop(fail_r);
        let mut fail = fs::File::from(fail_w);
        let err = child(cfg, &entries, &disks, &share, &sockets, go_r);
        let _ = fail.write_all(err.as_bytes());
        unsafe { libc::_exit(125) };
    }
    drop(go_r);
    drop(fail_w);

    let mapped = write_id_maps(pid);
    // If the maps failed the child sees EOF without the byte and stops. Otherwise this end stays open
    // for as long as this process lives, which is how the child sees that it does.
    let _alive = mapped.is_ok().then(|| {
        let mut go = fs::File::from(go_w);
        let _ = go.write_all(b"g");
        go
    });
    let mut why = String::new();
    let _ = fs::File::from(fail_r).read_to_string(&mut why);
    let status = wait(pid)?;
    let oom = group.as_ref().map(|g| g.oom_kills()).unwrap_or(0);
    drop(group);
    mapped?;
    if !why.is_empty() {
        return Err(format!("the jail could not be built: {why}"));
    }
    if oom > 0 {
        eprintln!("skein-vmmjail: the program was killed by the memory limit (oom_kill={oom})");
    }
    Ok(status)
}

fn check_dir(p: &Path, flag: &str) -> Result<PathBuf, String> {
    let c = fs::canonicalize(p).map_err(|e| format!("{flag} {}: {e}", p.display()))?;
    if !c.is_dir() {
        return Err(format!("{flag} {} is not a directory", p.display()));
    }
    Ok(c)
}

/// The control socket's directory must be this user's alone: anything that can enter it can talk
/// to the VMM.
fn check_socket_dir(p: &Path) -> Result<(), String> {
    let m = fs::metadata(p).map_err(|e| format!("--sockets {}: {e}", p.display()))?;
    let uid = unsafe { libc::geteuid() };
    if m.uid() != uid || m.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "--sockets {} must be owned by uid {uid} with mode 0700 (it is uid {} mode {:o})",
            p.display(),
            m.uid(),
            m.permissions().mode() & 0o7777
        ));
    }
    Ok(())
}

/// One top-level entry of the image: its name and what it is.
struct Entry {
    name: String,
    kind: Kind,
}

enum Kind {
    Dir(PathBuf),
    File(PathBuf),
    Symlink(PathBuf),
}

fn image_entries(image: &Path) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    for e in fs::read_dir(image).map_err(|e| format!("--image: {e}"))? {
        let e = e.map_err(|e| format!("--image: {e}"))?;
        let name = e.file_name().to_string_lossy().into_owned();
        if RESERVED.contains(&name.as_str()) {
            return Err(format!(
                "the image has an entry named {name:?}, which the jail keeps for itself"
            ));
        }
        let path = e.path();
        let t = e.file_type().map_err(|e| format!("--image {name}: {e}"))?;
        let kind = if t.is_symlink() {
            Kind::Symlink(fs::read_link(&path).map_err(|e| format!("--image {name}: {e}"))?)
        } else if t.is_dir() {
            Kind::Dir(path)
        } else if t.is_file() {
            Kind::File(path)
        } else {
            return Err(format!(
                "the image entry {name:?} is not a file, directory or symlink"
            ));
        };
        out.push(Entry { name, kind });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Each `--disk`: a regular file, by its canonical path, with a file name no other disk has.
fn disk_files(disks: &[PathBuf]) -> Result<Vec<(String, PathBuf)>, String> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for d in disks {
        let c = fs::canonicalize(d).map_err(|e| format!("--disk {}: {e}", d.display()))?;
        if !fs::metadata(&c)
            .map_err(|e| format!("--disk {}: {e}", d.display()))?
            .is_file()
        {
            return Err(format!("--disk {} is not a regular file", d.display()));
        }
        let name = c
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| format!("--disk {} has no file name", d.display()))?;
        if out.iter().any(|(n, _)| *n == name) {
            return Err(format!("two --disk files are named {name:?}"));
        }
        out.push((name, c));
    }
    Ok(out)
}

fn pipe() -> Result<(OwnedFd, OwnedFd), String> {
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(format!("pipe: {}", errno()));
    }
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// The kernel's `struct clone_args`, as far as `CLONE_INTO_CGROUP` (Linux 5.7).
#[repr(C)]
#[derive(Default)]
struct CloneArgs {
    flags: u64,
    pidfd: u64,
    child_tid: u64,
    parent_tid: u64,
    exit_signal: u64,
    stack: u64,
    stack_size: u64,
    tls: u64,
    set_tid: u64,
    set_tid_size: u64,
    cgroup: u64,
}

const CLONE_INTO_CGROUP: u64 = 0x2_0000_0000;

/// Fork into new namespaces, and straight into the cgroup when there is one, so the child is never
/// for an instant outside its limits. With no stack given, clone3 returns twice, like fork.
fn clone3(flags: u64, cgroup: Option<RawFd>) -> Result<libc::pid_t, String> {
    let mut args = CloneArgs {
        flags,
        exit_signal: libc::SIGCHLD as u64,
        ..Default::default()
    };
    if let Some(fd) = cgroup {
        args.flags |= CLONE_INTO_CGROUP;
        args.cgroup = fd as u64;
    }
    let r = unsafe {
        libc::syscall(
            libc::SYS_clone3,
            &mut args as *mut CloneArgs,
            std::mem::size_of::<CloneArgs>(),
        )
    };
    if r < 0 {
        let e = errno();
        let hint =
            if e.raw_os_error() == Some(libc::EPERM) || e.raw_os_error() == Some(libc::EACCES) {
                " (on Ubuntu, load vmmjail/apparmor/skein-vmmjail for this binary: \
             kernel.apparmor_restrict_unprivileged_userns refuses user namespaces otherwise)"
            } else {
                ""
            };
        return Err(format!("clone3 into new namespaces: {e}{hint}"));
    }
    Ok(r as libc::pid_t)
}

/// Map the person's uid and gid to 0 inside. Root inside holds no capability once the child has
/// dropped them, and an empty bounding set means an exec cannot give any back.
fn write_id_maps(pid: libc::pid_t) -> Result<(), String> {
    let uid = unsafe { libc::geteuid() };
    let gid = unsafe { libc::getegid() };
    let w = |file: &str, s: String| {
        fs::write(format!("/proc/{pid}/{file}"), s).map_err(|e| format!("write {file}: {e}"))
    };
    w("setgroups", "deny".into())?;
    w("uid_map", format!("0 {uid} 1"))?;
    w("gid_map", format!("0 {gid} 1"))
}

fn wait(pid: libc::pid_t) -> Result<u8, String> {
    let mut status = 0;
    loop {
        let r = unsafe { libc::waitpid(pid, &mut status, 0) };
        if r == pid {
            break;
        }
        let e = errno();
        if e.raw_os_error() != Some(libc::EINTR) {
            return Err(format!("waitpid: {e}"));
        }
    }
    Ok(if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status) as u8
    } else {
        (128 + libc::WTERMSIG(status)) as u8
    })
}

// ---------------------------------------------------------------------------------------------
// The child. Everything below runs in the new namespaces, single-threaded, and returns only on
// failure, with the reason.
// ---------------------------------------------------------------------------------------------

fn child(
    cfg: &Config,
    entries: &[Entry],
    disks: &[(String, PathBuf)],
    share: &Path,
    sockets: &Path,
    go: OwnedFd,
) -> String {
    // Before anything else, so no part of the jail is ever in the caller's session.
    if unsafe { libc::setsid() } < 0 {
        return format!("setsid: {}", errno());
    }
    let mut byte = [0u8; 1];
    let mut go = fs::File::from(go);
    match go.read(&mut byte) {
        Ok(1) => {}
        _ => return "the parent could not write the id maps".into(),
    }
    match build(cfg, entries, disks, share, sockets, &go) {
        Ok(never) => match never {},
        Err(e) => e,
    }
}

enum Never {}

fn build(
    cfg: &Config,
    entries: &[Entry],
    disks: &[(String, PathBuf)],
    share: &Path,
    sockets: &Path,
    parent: &fs::File,
) -> Result<Never, String> {
    // Nested user namespaces are how an unprivileged process gets capabilities back over new
    // namespaces of its own; this namespace may hold none. Written while /proc is still the
    // host's, and resolved against this process's own user namespace.
    fs::write("/proc/sys/user/max_user_namespaces", "0")
        .map_err(|e| format!("forbid nested user namespaces: {e}"))?;

    // Open every source before anything is mounted over the place it lives.
    let open = |p: &Path| -> Result<OwnedFd, String> {
        let fd = unsafe {
            libc::open(
                cstr(p).as_ptr(),
                libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            return Err(format!("open {}: {}", p.display(), errno()));
        }
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    };
    let mut sources = Vec::new();
    for e in entries {
        match &e.kind {
            Kind::Dir(p) | Kind::File(p) => sources.push(Some(open(p)?)),
            Kind::Symlink(_) => sources.push(None),
        }
    }
    let disk_fds = disks
        .iter()
        .map(|(_, p)| open(p))
        .collect::<Result<Vec<_>, _>>()?;
    let share_fd = open(share)?;
    let sockets_fd = open(sockets)?;
    let kvm_fd = if cfg.kvm {
        Some(open(Path::new("/dev/kvm"))?)
    } else {
        None
    };

    mount(None, "/", None, libc::MS_REC | libc::MS_PRIVATE, None)?;
    let root = "/tmp";
    mount(
        Some("tmpfs"),
        root,
        Some("tmpfs"),
        libc::MS_NOSUID | libc::MS_NODEV,
        Some("mode=0755,size=1m"),
    )?;

    for (e, src) in entries.iter().zip(&sources) {
        let target = format!("{root}/{}", e.name);
        match (&e.kind, src) {
            (Kind::Symlink(to), _) => {
                if unsafe { libc::symlink(cstr(to).as_ptr(), cstr(&target).as_ptr()) } != 0 {
                    return Err(format!("symlink {target}: {}", errno()));
                }
            }
            (Kind::Dir(_), Some(fd)) => {
                mkdir(&target)?;
                bind(
                    fd,
                    &target,
                    libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV,
                )?;
            }
            (Kind::File(_), Some(fd)) => {
                touch(&target)?;
                bind(
                    fd,
                    &target,
                    libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV,
                )?;
            }
            _ => unreachable!("a source is opened for every directory and file"),
        }
    }
    let private = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    for (name, fd) in [("share", &share_fd), ("sockets", &sockets_fd)] {
        let target = format!("{root}/{name}");
        mkdir(&target)?;
        bind(fd, &target, private)?;
    }
    if !disks.is_empty() {
        let dir = format!("{root}/disks");
        mkdir(&dir)?;
        for ((name, _), fd) in disks.iter().zip(&disk_fds) {
            let target = format!("{dir}/{name}");
            touch(&target)?;
            bind(fd, &target, private)?;
        }
    }
    let dev = format!("{root}/dev");
    mkdir(&dev)?;
    mount(
        Some("tmpfs"),
        &dev,
        Some("tmpfs"),
        libc::MS_NOSUID | libc::MS_NOEXEC,
        Some("mode=0755,size=4k"),
    )?;
    // A procfs of the new PID namespace, holding process directories only (`subset=pid`), so
    // `/proc/sys`, `/proc/kcore` and the rest of the kernel's files are not in it. libkrun's
    // shared-folder server reopens files through `/proc/self/fd`.
    let proc_dir = format!("{root}/proc");
    mkdir(&proc_dir)?;
    mount(
        Some("proc"),
        &proc_dir,
        Some("proc"),
        libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
        Some("subset=pid,hidepid=invisible"),
    )?;
    if let Some(fd) = &kvm_fd {
        let target = format!("{dev}/kvm");
        touch(&target)?;
        bind(fd, &target, libc::MS_NOSUID | libc::MS_NOEXEC)?;
    }
    mount(
        None,
        &dev,
        None,
        libc::MS_REMOUNT | libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NOEXEC,
        None,
    )?;
    drop(sources);
    drop((disk_fds, share_fd, sockets_fd, kvm_fd));

    // pivot_root(".", ".") stacks the old root under the new one; detaching it leaves nothing of the
    // host's tree reachable by any path.
    chdir(root)?;
    let dot = cstr(".");
    if unsafe { libc::syscall(libc::SYS_pivot_root, dot.as_ptr(), dot.as_ptr()) } != 0 {
        return Err(format!("pivot_root: {}", errno()));
    }
    if unsafe { libc::umount2(dot.as_ptr(), libc::MNT_DETACH) } != 0 {
        return Err(format!("detach the old root: {}", errno()));
    }
    chdir("/")?;
    mount(
        None,
        "/",
        None,
        libc::MS_REMOUNT | libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV,
        None,
    )?;

    let host = b"vmm";
    unsafe { libc::sethostname(host.as_ptr().cast(), host.len()) };

    rlimit(libc::RLIMIT_NOFILE, cfg.nofile)?;
    rlimit(libc::RLIMIT_CORE, 0)?;
    // Every descriptor this process inherited closes at the exec: an open directory from the host
    // would be a way back out of the new root.
    if unsafe {
        libc::syscall(
            libc::SYS_close_range,
            3u32,
            u32::MAX,
            libc::CLOSE_RANGE_CLOEXEC,
        )
    } != 0
    {
        return Err(format!("close_range: {}", errno()));
    }

    drop_privileges()?;
    end_with_the_parent(parent)?;
    landlock::restrict(
        entries
            .iter()
            .filter(|e| !matches!(e.kind, Kind::Symlink(_)))
            .map(|e| e.name.as_str()),
        disks.iter().map(|(n, _)| n.as_str()),
        cfg.kvm,
    )?;

    let program = cstr(&cfg.program);
    let mut argv: Vec<CString> = vec![program.clone()];
    argv.extend(cfg.args.iter().map(cstr));
    let envp: Vec<CString> = cfg.env.iter().map(cstr).collect();
    let mut argv_p: Vec<*const libc::c_char> = argv.iter().map(|s| s.as_ptr()).collect();
    argv_p.push(std::ptr::null());
    let mut envp_p: Vec<*const libc::c_char> = envp.iter().map(|s| s.as_ptr()).collect();
    envp_p.push(std::ptr::null());

    // Last, so nothing above needs a place on the list; execve itself is on it.
    seccomp::install(cfg.seccomp == SeccompMode::Enforce)?;
    unsafe { libc::execve(program.as_ptr(), argv_p.as_ptr(), envp_p.as_ptr()) };
    Err(format!("exec {} inside the jail: {}", cfg.program, errno()))
}

/// Have the kernel kill this process when its parent ends, however that ends. After the privileges
/// are dropped, since a change of credentials clears it. `parent` is a pipe the parent holds the
/// other end of: hung up, the parent ended before the kernel was asked, and nothing would come.
fn end_with_the_parent(parent: &fs::File) -> Result<(), String> {
    if unsafe {
        libc::prctl(
            libc::PR_SET_PDEATHSIG,
            libc::SIGKILL as libc::c_ulong,
            0,
            0,
            0,
        )
    } != 0
    {
        return Err(format!("end with the parent: {}", errno()));
    }
    let mut fd = libc::pollfd {
        fd: parent.as_raw_fd(),
        events: 0,
        revents: 0,
    };
    match unsafe { libc::poll(&mut fd, 1, 0) } {
        0 => Ok(()),
        _ => Err("the parent has ended".into()),
    }
}

fn mount(
    src: Option<&str>,
    target: &str,
    fstype: Option<&str>,
    flags: libc::c_ulong,
    data: Option<&str>,
) -> Result<(), String> {
    let src_c = src.map(cstr);
    let fs_c = fstype.map(cstr);
    let data_c = data.map(cstr);
    let p = |c: &Option<CString>| c.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
    let r = unsafe {
        libc::mount(
            p(&src_c),
            cstr(target).as_ptr(),
            p(&fs_c),
            flags,
            p(&data_c).cast(),
        )
    };
    if r != 0 {
        return Err(format!("mount {target}: {}", errno()));
    }
    Ok(())
}

/// Bind an opened source at `target`, then remount the bind with `flags`. A remount inside a user
/// namespace must keep every flag the kernel locked on the source mount, or it is refused, so those
/// are read off the new bind and kept.
fn bind(src: &OwnedFd, target: &str, flags: libc::c_ulong) -> Result<(), String> {
    let from = format!("/proc/self/fd/{}", src.as_raw_fd());
    mount(Some(&from), target, None, libc::MS_BIND, None)?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(cstr(target).as_ptr(), &mut st) } != 0 {
        return Err(format!("statvfs {target}: {}", errno()));
    }
    let locked = st.f_flag;
    let mut keep: libc::c_ulong = 0;
    for (st_flag, ms_flag) in [
        (libc::ST_NOSUID, libc::MS_NOSUID),
        (libc::ST_NODEV, libc::MS_NODEV),
        (libc::ST_NOEXEC, libc::MS_NOEXEC),
        (libc::ST_RDONLY, libc::MS_RDONLY),
    ] {
        if locked & st_flag != 0 {
            keep |= ms_flag;
        }
    }
    mount(
        None,
        target,
        None,
        libc::MS_REMOUNT | libc::MS_BIND | flags | keep,
        None,
    )
}

fn mkdir(p: &str) -> Result<(), String> {
    if unsafe { libc::mkdir(cstr(p).as_ptr(), 0o755) } != 0 {
        return Err(format!("mkdir {p}: {}", errno()));
    }
    Ok(())
}

fn touch(p: &str) -> Result<(), String> {
    let fd = unsafe {
        libc::open(
            cstr(p).as_ptr(),
            libc::O_CREAT | libc::O_CLOEXEC | libc::O_WRONLY,
            0o644,
        )
    };
    if fd < 0 {
        return Err(format!("create {p}: {}", errno()));
    }
    unsafe { libc::close(fd) };
    Ok(())
}

fn chdir(p: &str) -> Result<(), String> {
    if unsafe { libc::chdir(cstr(p).as_ptr()) } != 0 {
        return Err(format!("chdir {p}: {}", errno()));
    }
    Ok(())
}

fn rlimit(resource: libc::__rlimit_resource_t, n: u64) -> Result<(), String> {
    let lim = libc::rlimit {
        rlim_cur: n,
        rlim_max: n,
    };
    if unsafe { libc::setrlimit(resource, &lim) } != 0 {
        return Err(format!("setrlimit {resource}: {}", errno()));
    }
    Ok(())
}

/// Drop every capability for good. The securebits make uid 0 ordinary at exec and lock that in;
/// an empty bounding set means no file can grant a capability back; no-new-privileges closes
/// setuid files and is what lets Landlock and seccomp apply without a capability.
fn drop_privileges() -> Result<(), String> {
    let bits = libc::SECBIT_NOROOT
        | libc::SECBIT_NOROOT_LOCKED
        | libc::SECBIT_NO_SETUID_FIXUP
        | libc::SECBIT_NO_SETUID_FIXUP_LOCKED
        | libc::SECBIT_KEEP_CAPS_LOCKED
        | libc::SECBIT_NO_CAP_AMBIENT_RAISE
        | libc::SECBIT_NO_CAP_AMBIENT_RAISE_LOCKED;
    if unsafe { libc::prctl(libc::PR_SET_SECUREBITS, bits as libc::c_ulong, 0, 0, 0) } != 0 {
        return Err(format!("set securebits: {}", errno()));
    }
    let mut cap = 0;
    loop {
        if unsafe { libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0) } != 0 {
            if errno().raw_os_error() == Some(libc::EINVAL) && cap > 0 {
                break;
            }
            return Err(format!(
                "drop capability {cap} from the bounding set: {}",
                errno()
            ));
        }
        cap += 1;
    }
    unsafe {
        libc::prctl(
            libc::PR_CAP_AMBIENT,
            libc::PR_CAP_AMBIENT_CLEAR_ALL,
            0,
            0,
            0,
        );
    }
    #[repr(C)]
    struct Header {
        version: u32,
        pid: i32,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Data {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }
    let header = Header {
        version: 0x2008_0522,
        pid: 0,
    };
    let data = [Data {
        effective: 0,
        permitted: 0,
        inheritable: 0,
    }; 2];
    if unsafe { libc::syscall(libc::SYS_capset, &header, data.as_ptr()) } != 0 {
        return Err(format!("capset: {}", errno()));
    }
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err(format!("no_new_privs: {}", errno()));
    }
    Ok(())
}

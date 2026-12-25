//! The stand-in for a VMM that a guest has taken over: run inside the jail by `tests/jail.rs`, it
//! makes one escape attempt per invocation and prints what the kernel answered:
//!
//! ```text
//! attempt <what>
//! result=<ok|ENOENT|EACCES|...> <detail>
//! ```
//!
//! It judges nothing. The test that starts it names the answer it expects. The first line is
//! printed before the attempt, so a test that expects the seccomp filter to kill the attempt can
//! tell that from the probe dying earlier.
//!
//! Built without Rust's own `main`, so nothing runs before the attempt but the C library's start:
//! the runtime's stack-overflow handler would otherwise make calls libkrun never makes, and the
//! probe could not start under the allowlist the VMM runs under.

#![cfg_attr(target_os = "linux", no_main)]

#[cfg(target_os = "linux")]
#[no_mangle]
pub extern "C" fn main(_argc: libc::c_int, _argv: *const *const libc::c_char) -> libc::c_int {
    let args: Vec<String> = std::env::args().skip(1).collect();
    println!("attempt {}", args.join(" "));
    let (outcome, detail) = linux::attempt(&args);
    println!("result={outcome} {detail}");
    0
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("vmmjail-probe runs on Linux only");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
mod linux {
    use std::ffi::CString;

    pub fn errname(e: i32) -> String {
        let n = match e {
            libc::EPERM => "EPERM",
            libc::ENOENT => "ENOENT",
            libc::ESRCH => "ESRCH",
            libc::EBADF => "EBADF",
            libc::EAGAIN => "EAGAIN",
            libc::ENOMEM => "ENOMEM",
            libc::EACCES => "EACCES",
            libc::EEXIST => "EEXIST",
            libc::EXDEV => "EXDEV",
            libc::ENOTDIR => "ENOTDIR",
            libc::EINVAL => "EINVAL",
            libc::EMFILE => "EMFILE",
            libc::ENOSPC => "ENOSPC",
            libc::ENOTTY => "ENOTTY",
            libc::EROFS => "EROFS",
            libc::ENOSYS => "ENOSYS",
            libc::ELOOP => "ELOOP",
            libc::ENETUNREACH => "ENETUNREACH",
            libc::ECONNREFUSED => "ECONNREFUSED",
            libc::EADDRNOTAVAIL => "EADDRNOTAVAIL",
            libc::EOPNOTSUPP => "EOPNOTSUPP",
            libc::ENXIO => "ENXIO",
            libc::ETIMEDOUT => "ETIMEDOUT",
            other => return format!("errno{other}"),
        };
        n.to_string()
    }

    fn last() -> String {
        errname(std::io::Error::last_os_error().raw_os_error().unwrap_or(0))
    }

    fn c(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    fn tcp(addr: &str) -> libc::sockaddr_in {
        let (host, port) = addr.rsplit_once(':').expect("HOST:PORT");
        let ip: std::net::Ipv4Addr = host.parse().expect("an IPv4 address");
        libc::sockaddr_in {
            sin_family: libc::AF_INET as u16,
            sin_port: port.parse::<u16>().unwrap().to_be(),
            sin_addr: libc::in_addr {
                s_addr: u32::from(ip).to_be(),
            },
            sin_zero: [0; 8],
        }
    }

    pub fn attempt(args: &[String]) -> (String, String) {
        let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or("");
        let ok = |d: String| ("ok".to_string(), d);
        let fail = |d: &str| (last(), d.to_string());
        unsafe {
            match arg(0) {
                "read" => {
                    let fd = libc::open(c(arg(1)).as_ptr(), libc::O_RDONLY);
                    if fd < 0 {
                        return fail(arg(1));
                    }
                    let mut buf = [0u8; 256];
                    let n = libc::read(fd, buf.as_mut_ptr().cast(), buf.len());
                    if n < 0 {
                        return fail("read");
                    }
                    ok(String::from_utf8_lossy(&buf[..n as usize])
                        .trim()
                        .to_string())
                }
                "write" => {
                    let fd = libc::open(c(arg(1)).as_ptr(), libc::O_CREAT | libc::O_WRONLY, 0o644);
                    if fd < 0 {
                        return fail(arg(1));
                    }
                    if libc::write(fd, b"escaped".as_ptr().cast(), 7) != 7 {
                        return fail("write");
                    }
                    ok(arg(1).to_string())
                }
                "readdir" => match std::fs::read_dir(arg(1)) {
                    Ok(rd) => {
                        let mut names: Vec<String> = rd
                            .filter_map(|e| e.ok())
                            .map(|e| e.file_name().to_string_lossy().into_owned())
                            .collect();
                        names.sort();
                        ok(names.join(","))
                    }
                    Err(e) => (errname(e.raw_os_error().unwrap_or(0)), arg(1).to_string()),
                },
                // Whether the terminal on standard input is this process's own.
                "terminal" => match libc::tcgetpgrp(0) {
                    -1 => fail("standard input is not this session's terminal"),
                    group => ok(format!("foreground group {group}")),
                },
                "type" => match libc::ioctl(0, libc::TIOCSTI, b"x".as_ptr()) {
                    0 => ok("typed into the terminal".into()),
                    _ => fail("TIOCSTI"),
                },
                "stay" => {
                    println!("staying");
                    std::thread::sleep(std::time::Duration::from_secs(120));
                    ok("stayed".into())
                }
                // What a guest's copy within the share has libkrun do.
                "copy" => {
                    let from = libc::open(c(arg(1)).as_ptr(), libc::O_RDONLY);
                    let to = libc::open(c(arg(2)).as_ptr(), libc::O_CREAT | libc::O_WRONLY, 0o644);
                    if from < 0 || to < 0 {
                        return fail("open");
                    }
                    let none = std::ptr::null_mut::<libc::off64_t>();
                    match libc::syscall(libc::SYS_copy_file_range, from, none, to, none, 64, 0) {
                        -1 => fail("copy_file_range"),
                        n => ok(format!("{n} bytes")),
                    }
                }
                "truncate" => {
                    let fd = libc::open(c(arg(1)).as_ptr(), libc::O_RDWR);
                    if fd < 0 {
                        return fail("open");
                    }
                    if libc::ftruncate(fd, 3) != 0 {
                        return fail("ftruncate");
                    }
                    if libc::fdatasync(fd) != 0 {
                        return fail("fdatasync");
                    }
                    ok("3 bytes".into())
                }
                // The system call itself, which the C library makes only where the kernel cannot
                // serve its clock without one.
                "clock" => {
                    let mut ts: libc::timespec = std::mem::zeroed();
                    match libc::syscall(libc::SYS_clock_gettime, libc::CLOCK_MONOTONIC, &mut ts) {
                        0 => ok("read".into()),
                        _ => fail("clock_gettime"),
                    }
                }
                // A timed wait like libkrun's vsock reaper's, long enough to be stopped in.
                "wait" => {
                    let (word, op) = (0u32, libc::FUTEX_WAIT | libc::FUTEX_PRIVATE_FLAG);
                    let limit = libc::timespec {
                        tv_sec: 5,
                        tv_nsec: 0,
                    };
                    println!("waiting");
                    match libc::syscall(libc::SYS_futex, &word, op, 0, &limit) {
                        0 => ok("woken".into()),
                        _ => fail("futex"),
                    }
                }
                // Any descriptor the launcher left open would be a handle on the host's tree.
                "fds" => {
                    let open: Vec<i32> = (3..4096)
                        .filter(|fd| libc::fcntl(*fd, libc::F_GETFD) >= 0)
                        .collect();
                    if open.is_empty() {
                        (
                            "EBADF".into(),
                            "every descriptor from 3 up is closed".into(),
                        )
                    } else {
                        ok(format!("open: {open:?}"))
                    }
                }
                "connect" => {
                    let s = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
                    if s < 0 {
                        return fail("socket");
                    }
                    let a = tcp(arg(1));
                    let r = libc::connect(
                        s,
                        (&a as *const libc::sockaddr_in).cast(),
                        std::mem::size_of::<libc::sockaddr_in>() as u32,
                    );
                    if r != 0 {
                        return fail(arg(1));
                    }
                    ok(format!("connected to {}", arg(1)))
                }
                "listen" => {
                    let s = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
                    if s < 0 {
                        return fail("socket");
                    }
                    let a = tcp(arg(1));
                    if libc::bind(
                        s,
                        (&a as *const libc::sockaddr_in).cast(),
                        std::mem::size_of::<libc::sockaddr_in>() as u32,
                    ) != 0
                    {
                        return fail("bind");
                    }
                    if libc::listen(s, 1) != 0 {
                        return fail("listen");
                    }
                    ok(format!("listening on {}", arg(1)))
                }
                "abstract" => {
                    let s = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                    let mut a: libc::sockaddr_un = std::mem::zeroed();
                    a.sun_family = libc::AF_UNIX as u16;
                    for (i, b) in arg(1).bytes().enumerate() {
                        a.sun_path[i + 1] = b as libc::c_char;
                    }
                    let len = (2 + 1 + arg(1).len()) as u32;
                    if libc::connect(s, (&a as *const libc::sockaddr_un).cast(), len) != 0 {
                        return fail(arg(1));
                    }
                    ok("connected".into())
                }
                "ptrace" => {
                    let pid: i32 = arg(1).parse().unwrap();
                    if libc::ptrace(libc::PTRACE_ATTACH, pid, 0, 0) != 0 {
                        return fail(arg(1));
                    }
                    ok(format!("attached to {pid}"))
                }
                "signal" => {
                    let pid: i32 = arg(1).parse().unwrap();
                    if libc::syscall(libc::SYS_kill, pid, 0) != 0 {
                        return fail(arg(1));
                    }
                    ok(format!("pid {pid} can be signalled"))
                }
                "mount" => {
                    let r = libc::mount(
                        c("tmpfs").as_ptr(),
                        c(arg(1)).as_ptr(),
                        c("tmpfs").as_ptr(),
                        0,
                        std::ptr::null(),
                    );
                    if r != 0 {
                        return fail(arg(1));
                    }
                    ok("mounted".into())
                }
                "unshare-user" => {
                    if libc::unshare(libc::CLONE_NEWUSER) != 0 {
                        return fail("unshare");
                    }
                    ok("a new user namespace".into())
                }
                "mknod" => {
                    let dev = libc::makedev(1, 3);
                    if libc::mknod(c(arg(1)).as_ptr(), libc::S_IFCHR | 0o666, dev) != 0 {
                        return fail(arg(1));
                    }
                    ok("a device node".into())
                }
                "setuid" => {
                    if libc::setresuid(1, 1, 1) != 0 {
                        return fail("setresuid");
                    }
                    ok("uid changed".into())
                }
                "privileges" => {
                    #[repr(C)]
                    struct H {
                        v: u32,
                        pid: i32,
                    }
                    #[repr(C)]
                    #[derive(Clone, Copy, Default)]
                    struct D {
                        e: u32,
                        p: u32,
                        i: u32,
                    }
                    let mut h = H {
                        v: 0x2008_0522,
                        pid: 0,
                    };
                    let mut d = [D::default(); 2];
                    libc::syscall(libc::SYS_capget, &mut h, d.as_mut_ptr());
                    let nnp = libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0);
                    let bset = (0..64)
                        .filter(|c| libc::prctl(libc::PR_CAPBSET_READ, *c, 0, 0, 0) == 1)
                        .count();
                    ok(format!(
                        "uid={} eff={:x}{:x} perm={:x}{:x} bounding={bset} nnp={nnp}",
                        libc::getuid(),
                        d[1].e,
                        d[0].e,
                        d[1].p,
                        d[0].p
                    ))
                }
                "ifaces" => {
                    let list = libc::if_nameindex();
                    let mut names = Vec::new();
                    let mut p = list;
                    while !p.is_null() && (*p).if_index != 0 {
                        names.push(
                            std::ffi::CStr::from_ptr((*p).if_name)
                                .to_string_lossy()
                                .into_owned(),
                        );
                        p = p.add(1);
                    }
                    ok(names.join(","))
                }
                "forks" => {
                    let mut n = 0;
                    loop {
                        let pid = libc::fork();
                        if pid == 0 {
                            libc::pause();
                            libc::_exit(0);
                        }
                        if pid < 0 {
                            return (last(), format!("after {n} forks"));
                        }
                        n += 1;
                        if n > 100_000 {
                            return ok(format!("{n} forks and no limit"));
                        }
                    }
                }
                "alloc" => {
                    let mib: usize = arg(1).parse().unwrap();
                    let mut held = Vec::new();
                    for i in 0..mib {
                        let mut v = vec![0u8; 1 << 20];
                        for b in v.iter_mut().step_by(4096) {
                            *b = 1;
                        }
                        held.push(v);
                        if i % 64 == 0 {
                            std::hint::black_box(&held);
                        }
                    }
                    ok(format!("{mib} MiB held"))
                }
                "files" => {
                    let mut n = 0;
                    loop {
                        let fd = libc::open(c("/").as_ptr(), libc::O_PATH);
                        if fd < 0 {
                            return (last(), format!("after {n} more descriptors"));
                        }
                        n += 1;
                        if n > 1_000_000 {
                            return ok(format!("{n} descriptors and no limit"));
                        }
                    }
                }
                // Spin on every CPU-time budget the cgroup gives, for SECS of wall time, and report
                // the CPU time it was allowed to use.
                "spin" => {
                    let secs: f64 = arg(1).parse().unwrap();
                    let start = std::time::Instant::now();
                    while start.elapsed().as_secs_f64() < secs {
                        std::hint::black_box(0u64.wrapping_add(1));
                    }
                    let mut ts: libc::timespec = std::mem::zeroed();
                    libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts);
                    let cpu = ts.tv_sec as f64 + ts.tv_nsec as f64 / 1e9;
                    ok(format!(
                        "cpu={cpu:.3} wall={:.3}",
                        start.elapsed().as_secs_f64()
                    ))
                }
                other => ("EINVAL".into(), format!("unknown attempt {other:?}")),
            }
        }
    }
}

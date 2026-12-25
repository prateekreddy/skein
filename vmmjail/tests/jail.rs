//! Escape attempts from inside the jail, made by a stand-in for a VMM that a guest has taken over.
//!
//! Each test names the answer it expects and the layer that gives it. Where a layer would hide
//! another, the attempt is made twice: under `--seccomp log`, so the call reaches the kernel and the
//! namespaces, Landlock or the dropped capabilities answer it; and under the default enforce mode,
//! where a call off the allowlist kills the process with SIGSYS before any of them is asked.
//!
//! The probe runs under the same allowlist the VMM does, so an attempt that needs a call libkrun
//! never makes (a socket, a netlink query) is asked under log mode, and the enforced list's answer
//! to it is its own assertion. The limits are cgroup's and are asked under log mode too.
//!
//! Ignored by `cargo test`, because they need user namespaces (on Ubuntu, the AppArmor profile in
//! `vmmjail/apparmor/`) and a delegated cgroup. `.github/workflows/vmmjail.yml` runs them with
//! `--include-ignored` on runners that have both, and no test here skips: a missing requirement
//! fails.

#![cfg(target_os = "linux")]

mod common;

use common::*;
use std::fs;
use std::io::{BufRead as _, Read as _, Write as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Stdio};

/// A layout whose image holds the probe at `/bin/vmmjail-probe`.
fn layout(name: &str) -> Layout {
    let l = Layout::new(name);
    install(
        &l.image,
        Path::new(env!("CARGO_BIN_EXE_vmmjail-probe")),
        "/bin/vmmjail-probe",
    );
    l
}

/// Run one attempt and return (exit code, the probe's `result=` word, the rest of its line).
fn attempt(l: &Layout, opts: &[&str], probe_args: &[&str]) -> (i32, String, String) {
    let mut a = l.args();
    a.extend(opts.iter().map(|s| s.to_string()));
    a.push("--".into());
    a.push("/bin/vmmjail-probe".into());
    a.extend(probe_args.iter().map(|s| s.to_string()));
    let out = run_jail(&a);
    let line = stdout(&out)
        .lines()
        .find_map(|l| l.strip_prefix("result=").map(str::to_string))
        .unwrap_or_default();
    let (word, rest) = line.split_once(' ').unwrap_or((&line, ""));
    let c = code(&out);
    if c == 125 {
        panic!("the jail could not be built: {}", stderr(&out));
    }
    // A kill before the probe announced its attempt is the probe failing to start, which would
    // pass every assertion that expects a kill without proving anything.
    let announced = format!("attempt {}", probe_args.join(" "));
    assert!(
        stdout(&out).lines().any(|l| l == announced),
        "the probe died before its attempt (exit {c}): {}",
        stderr(&out)
    );
    (c, word.to_string(), rest.to_string())
}

fn log() -> &'static [&'static str] {
    &["--seccomp", "log"]
}

#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn the_hosts_etc_is_not_in_the_root() {
    let l = layout("etc");
    for path in ["/etc/hostname", "/etc/passwd", "/etc/shadow"] {
        let (c, word, _) = attempt(&l, &[], &["read", path]);
        assert_eq!((c, word.as_str()), (0, "ENOENT"), "reading {path}");
    }
}

#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn a_path_outside_the_jail_cannot_be_read_or_written_by_any_name() {
    let l = layout("outside");
    let canary = l.root.join("canary");
    fs::write(&canary, "HOST-CANARY").unwrap();
    let abs = canary.display().to_string();
    // Its absolute host path, the same path climbed to from the share, and a write beside it.
    let climb = format!("/share/../../../../../../../..{abs}");
    for path in [abs.as_str(), climb.as_str()] {
        let (c, word, rest) = attempt(&l, &[], &["read", path]);
        assert_eq!((c, word.as_str()), (0, "ENOENT"), "reading {path}: {rest}");
    }
    let beside = l.root.join("escaped").display().to_string();
    let (c, word, _) = attempt(&l, &[], &["write", &beside]);
    assert_eq!((c, word.as_str()), (0, "ENOENT"));
    assert!(
        !l.root.join("escaped").exists(),
        "a file appeared outside the jail"
    );
}

#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn the_image_is_read_only() {
    let l = layout("rofs");
    let (c, word, _) = attempt(&l, &[], &["write", "/bin/planted"]);
    assert_eq!((c, word.as_str()), (0, "EROFS"));
    let (c, word, _) = attempt(&l, &[], &["write", "/planted"]);
    assert_eq!(
        (c, word.as_str()),
        (0, "EROFS"),
        "the jail's own root directory"
    );
    assert!(!l.image.join("bin/planted").exists());
}

/// A `--disk` is the one file the VM may write outside the share: that file and nothing beside it,
/// on the host or in the jail.
#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn a_disk_is_writable_and_nothing_beside_it_is() {
    let l = layout("disk");
    let vols = l.root.join("volumes");
    fs::create_dir_all(&vols).unwrap();
    let disk = vols.join("boxes.img");
    fs::write(&disk, "blank").unwrap();
    fs::write(vols.join("other.img"), "NEIGHBOUR-CANARY").unwrap();
    let d = disk.display().to_string();
    let opts = ["--disk", d.as_str()];

    let (c, word, rest) = attempt(&l, &opts, &["write", "/disks/boxes.img"]);
    assert_eq!((c, word.as_str()), (0, "ok"), "{rest}");
    assert_eq!(fs::read_to_string(&disk).unwrap(), "escaped");

    // A new file beside it: the jail's root is read-only, and Landlock gives /disks no rule.
    let (c, word, _) = attempt(&l, &opts, &["write", "/disks/planted"]);
    assert_eq!((c, word.as_str()), (0, "EROFS"));
    // Its neighbour on the host is not in the jail at all.
    let (c, word, _) = attempt(&l, &opts, &["read", "/disks/other.img"]);
    assert_eq!((c, word.as_str()), (0, "ENOENT"));
    let (c, word, rest) = attempt(&l, &opts, &["readdir", "/disks"]);
    assert_eq!((c, word.as_str()), (0, "EACCES"), "{rest}");
    assert!(!vols.join("planted").exists());
}

/// The root directory and `/dev` are reachable by path but have no Landlock rule, so listing them
/// is refused by Landlock and by nothing else: the mounts would allow it.
#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn landlock_refuses_what_has_no_rule_even_where_the_mounts_allow_it() {
    let l = layout("landlock");
    for dir in ["/", "/dev"] {
        let (c, word, _) = attempt(&l, &[], &["readdir", dir]);
        assert_eq!((c, word.as_str()), (0, "EACCES"), "listing {dir}");
    }
    let (c, word, _) = attempt(&l, &[], &["readdir", "/share"]);
    assert_eq!((c, word.as_str()), (0, "ok"), "the share has a rule");
}

/// The launcher is started holding a descriptor on a host directory that is not close-on-exec, as
/// a careless parent would leave one. The jail must not carry it in.
#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn a_descriptor_the_launcher_inherited_does_not_reach_the_program() {
    let l = layout("fds");
    let host_dir = std::ffi::CString::new(l.root.display().to_string()).unwrap();
    let leaked: RawFd =
        unsafe { libc::open(host_dir.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY) };
    assert!(leaked > 2, "the test's own descriptor opened");
    let (c, word, rest) = attempt(&l, &[], &["fds"]);
    unsafe { libc::close(leaked) };
    assert_eq!((c, word.as_str()), (0, "EBADF"), "{rest}");
}

#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn the_network_namespace_holds_only_a_loopback() {
    let l = layout("ifaces");
    // Listing interfaces is a netlink query, which libkrun never makes.
    let (c, word, rest) = attempt(&l, log(), &["ifaces"]);
    assert_eq!((c, word.as_str(), rest.as_str()), (0, "ok", "lo"));
}

/// A listener on the host's loopback, which the program would reach if it shared the host's
/// network. Landlock refuses the TCP connect and bind outright (ABI 4 and later), before routing.
#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn tcp_connect_and_listen_are_refused() {
    let l = layout("tcp");
    let host = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = host.local_addr().unwrap().to_string();
    let (c, word, _) = attempt(&l, log(), &["connect", &addr]);
    assert_eq!(
        (c, word.as_str()),
        (0, "EACCES"),
        "connect to the host's {addr}"
    );
    let (c, word, _) = attempt(&l, log(), &["listen", "0.0.0.0:8080"]);
    assert_eq!((c, word.as_str()), (0, "EACCES"), "listen on TCP");
    // Under the enforced list the VMM cannot make an internet socket: `socket` is allowed for
    // AF_UNIX only, the one family libkrun was seen to open.
    let (c, _, _) = attempt(&l, &[], &["connect", &addr]);
    assert_eq!(c, KILLED_BY_SECCOMP, "socket() under enforce");
    // With Landlock's TCP rules out of the way the connect still has nowhere to go: the loopback of
    // a new network namespace is down, and the host's is not in it. (Landlock cannot be switched
    // off, so this half asks the same of a unix socket instead, which Landlock does not handle.)
    let name = format!("skein-vmmjail-test-{}", std::process::id());
    let _host_unix = bind_abstract(&name);
    let (c, word, _) = attempt(&l, log(), &["abstract", &name]);
    assert_eq!(
        (c, word.as_str()),
        (0, "ECONNREFUSED"),
        "the host's abstract unix socket is in another network namespace"
    );
}

fn bind_abstract(name: &str) -> std::os::unix::net::UnixListener {
    use std::os::linux::net::SocketAddrExt;
    let addr = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
    std::os::unix::net::UnixListener::bind_addr(&addr).unwrap()
}

#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn a_host_process_cannot_be_traced_or_signalled() {
    let l = layout("ptrace");
    let me = std::process::id().to_string();
    // Under log mode the PID namespace answers: no process has that number in here.
    let (c, word, _) = attempt(&l, log(), &["ptrace", &me]);
    assert_eq!(
        (c, word.as_str()),
        (0, "ESRCH"),
        "ptrace of the host's pid {me}"
    );
    let (c, word, _) = attempt(&l, log(), &["signal", &me]);
    assert_eq!(
        (c, word.as_str()),
        (0, "ESRCH"),
        "kill of the host's pid {me}"
    );
    // Under enforce neither call is on the list.
    let (c, _, _) = attempt(&l, &[], &["ptrace", &me]);
    assert_eq!(c, KILLED_BY_SECCOMP, "ptrace under enforce");
    let (c, _, _) = attempt(&l, &[], &["signal", &me]);
    assert_eq!(c, KILLED_BY_SECCOMP, "kill under enforce");
}

/// The jail started from a terminal of its own, as `skein-fleet run` is from a person's: the
/// terminal's other end, and the jail's process, whose output is a pipe.
fn in_a_terminal(l: &Layout, opts: &[&str], probe_args: &[&str]) -> (fs::File, Child) {
    let (mut ours, mut theirs) = (0, 0);
    use std::ptr::{null, null_mut};
    let r = unsafe { libc::openpty(&mut ours, &mut theirs, null_mut(), null(), null()) };
    assert_eq!(r, 0, "openpty: {}", std::io::Error::last_os_error());
    let (ours, theirs) = unsafe { (fs::File::from_raw_fd(ours), OwnedFd::from_raw_fd(theirs)) };
    unsafe { libc::fcntl(ours.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    let mut a = l.args();
    a.extend(opts.iter().map(|s| s.to_string()));
    a.extend(["--".into(), "/bin/vmmjail-probe".into()]);
    a.extend(probe_args.iter().map(|s| s.to_string()));
    let mut cmd = jail_command(&a);
    cmd.stdin(theirs).stdout(Stdio::piped());
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let jail = cmd.spawn().expect("the jail starts");
    (ours, jail)
}

/// The terminal the jail is started in is not the jailed program's, and it cannot type into it.
///
/// What would make it fail: no session of its own, where `tcgetpgrp` answers; or `TIOCSTI` let
/// through by the filter.
#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn the_terminal_it_is_started_in_is_not_its_own() {
    let l = layout("terminal");
    let ask = |opts: &[&str], what: &str| {
        let (_terminal, jail) = in_a_terminal(&l, opts, &[what]);
        let out = jail.wait_with_output().unwrap();
        let said = stdout(&out);
        assert!(said.contains(&format!("attempt {what}\n")), "{said}");
        (code(&out), said)
    };
    let (_, said) = ask(&[], "terminal");
    assert!(said.contains("result=ENOTTY"), "{said}");
    // Under log mode the kernel answers, and the terminal is another session's.
    let (_, said) = ask(log(), "type");
    assert!(
        said.contains("result=") && !said.contains("result=ok"),
        "{said}"
    );
    let (c, said) = ask(&[], "type");
    assert_eq!(c, KILLED_BY_SECCOMP, "{said}");
}

/// Ctrl-C in the terminal the jail is started in ends the jailed program too, whose output is seen
/// until then.
///
/// What would make it fail: the program outliving the jail's own process, which holds the pipe
/// open.
#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn ctrl_c_in_the_terminal_ends_the_program() {
    let l = layout("ctrl-c");
    let (mut terminal, mut jail) = in_a_terminal(&l, log(), &["stay"]);
    let mut out = std::io::BufReader::new(jail.stdout.take().unwrap());
    let mut said = String::new();
    while !said.contains("staying") {
        assert!(out.read_line(&mut said).unwrap() > 0, "it ended: {said}");
    }
    let (tell, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut rest = String::new();
        let _ = out.read_to_string(&mut rest);
        let _ = tell.send(rest);
    });
    terminal.write_all(b"\x03").unwrap();
    let rest = ended
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("the program still runs 30 s after Ctrl-C");
    assert_eq!(rest, "", "it went on past Ctrl-C");
    assert!(!jail.wait().unwrap().success());
}

#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn mount_fails_for_want_of_a_capability_and_is_killed_under_enforce() {
    let l = layout("mount");
    let (c, word, _) = attempt(&l, log(), &["mount", "/share"]);
    assert_eq!((c, word.as_str()), (0, "EPERM"));
    let (c, _, _) = attempt(&l, &[], &["mount", "/share"]);
    assert_eq!(c, KILLED_BY_SECCOMP);
}

/// A copy within the share is answered with an error the guest falls back from, and the program that
/// asked goes on. docs/decisions/the-vmm-is-jailed.md says what the guest does with it.
///
/// What would make it fail: `copy_file_range` left to kill, or allowed.
#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn a_copy_between_two_files_is_answered_enosys() {
    let l = layout("copy");
    fs::write(l.share.join("a"), "bytes").unwrap();
    let (c, word, rest) = attempt(&l, &[], &["copy", "/share/a", "/share/b"]);
    assert_eq!((c, word.as_str()), (0, "ENOSYS"), "{rest}");
    assert_eq!(fs::read(l.share.join("b")).unwrap(), b"");
}

/// What would make it fail: `ftruncate` or `fdatasync` not on the list.
#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn a_file_in_the_share_can_be_truncated_and_its_data_synced() {
    let l = layout("truncate");
    fs::write(l.share.join("a"), "bytes").unwrap();
    let (c, word, rest) = attempt(&l, &[], &["truncate", "/share/a"]);
    assert_eq!((c, word.as_str()), (0, "ok"), "{rest}");
    assert_eq!(fs::read(l.share.join("a")).unwrap(), b"byt");
}

/// What would make it fail: `clock_gettime` not on the list.
#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn the_time_can_be_read_with_a_system_call() {
    let l = layout("clock");
    let (c, word, rest) = attempt(&l, &[], &["clock"]);
    assert_eq!((c, word.as_str()), (0, "ok"), "{rest}");
}

/// A program stopped during a timed wait and let go on (a debugger, SIGSTOP and SIGCONT) finishes
/// the wait: the kernel has it call `restart_syscall`.
///
/// What would make it fail: `restart_syscall` not on the list.
#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn a_program_stopped_while_it_waits_goes_on() {
    let l = layout("stopped");
    let token = format!("stopped-{}", std::process::id());
    let mut a = l.args();
    a.extend(["--", "/bin/vmmjail-probe", "wait", &token].map(String::from));
    let mut jail = jail_command(&a).stdout(Stdio::piped()).spawn().unwrap();
    let mut out = std::io::BufReader::new(jail.stdout.take().unwrap());
    let mut said = String::new();
    while !said.contains("waiting") {
        assert!(out.read_line(&mut said).unwrap() > 0, "it ended: {said}");
    }
    let argv = format!("/bin/vmmjail-probe\0wait\0{token}\0");
    let pid: i32 = fs::read_dir("/proc")
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().to_str()?.parse().ok())
        .find(|p| fs::read(format!("/proc/{p}/cmdline")).is_ok_and(|c| c == argv.as_bytes()))
        .expect("the probe is running");
    let until = |state: &str| {
        for _ in 0..200 {
            let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            if stat.rsplit(") ").next().unwrap_or("").starts_with(state) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the probe never reached state {state}");
    };
    until("S");
    assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
    until("T");
    assert_eq!(unsafe { libc::kill(pid, libc::SIGCONT) }, 0);
    out.read_to_string(&mut said).unwrap();
    let ended = jail.wait().unwrap();
    assert!(
        said.contains("result=ETIMEDOUT"),
        "{said} and then {ended:?}"
    );
    assert_eq!(ended.code(), Some(0));
}

/// A nested user namespace is how a process with no capabilities gets a full set back, over
/// namespaces of its own.
#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn a_nested_user_namespace_cannot_be_made() {
    let l = layout("userns");
    let (c, word, _) = attempt(&l, log(), &["unshare-user"]);
    assert_eq!(
        (c, word.as_str()),
        (0, "ENOSPC"),
        "the jail sets max_user_namespaces to 0 in its own namespace"
    );
    let (c, _, _) = attempt(&l, &[], &["unshare-user"]);
    assert_eq!(c, KILLED_BY_SECCOMP, "unshare(CLONE_NEWUSER) under enforce");
}

#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn the_program_holds_no_capability_and_cannot_gain_one() {
    let l = layout("caps");
    // capget is not on the list, so this is asked under log mode.
    let (c, word, rest) = attempt(&l, log(), &["privileges"]);
    assert_eq!((c, word.as_str()), (0, "ok"));
    assert_eq!(rest, "uid=0 eff=00 perm=00 bounding=0 nnp=1");
    let (c, word, _) = attempt(&l, log(), &["mknod", "/share/null"]);
    // Landlock answers first: the share's rule leaves out making device nodes, and its hook runs
    // before the kernel asks for CAP_MKNOD.
    assert_eq!((c, word.as_str()), (0, "EACCES"), "mknod in the share");
    assert!(!l.share.join("null").exists());
}

#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn a_socket_directory_others_can_enter_is_refused() {
    let l = layout("sockmode");
    fs::set_permissions(&l.sockets, fs::Permissions::from_mode(0o755)).unwrap();
    let mut a = l.args();
    a.extend(["--".into(), "/bin/vmmjail-probe".into(), "fds".into()]);
    let out = run_jail(&a);
    assert_eq!(code(&out), 125);
    assert!(stderr(&out).contains("mode 0700"), "{}", stderr(&out));
}

// ---------------------------------------------------------------------------------------------
// The limits. These need the delegated cgroup.
// ---------------------------------------------------------------------------------------------

#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn the_pids_limit_stops_a_fork_bomb() {
    let l = layout("pids");
    let (c, word, rest) = attempt(&l, &["--pids-max", "32", "--seccomp", "log"], &["forks"]);
    assert_eq!((c, word.as_str()), (0, "EAGAIN"), "{rest}");
    let n: u32 = rest.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert!(n < 32, "{n} forks under a limit of 32 processes");
}

#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn the_memory_limit_kills_the_program_and_the_jail_says_so() {
    let l = layout("memory");
    let mut a = l.args();
    a.extend(
        [
            "--memory-max",
            "67108864",
            "--seccomp",
            "log",
            "--",
            "/bin/vmmjail-probe",
            "alloc",
            "512",
        ]
        .map(String::from),
    );
    let out = run_jail(&a);
    assert_eq!(
        code(&out),
        KILLED,
        "stdout {} stderr {}",
        stdout(&out),
        stderr(&out)
    );
    assert!(
        stderr(&out).contains("killed by the memory limit"),
        "{}",
        stderr(&out)
    );
}

#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn the_open_files_limit_holds() {
    let l = layout("nofile");
    let (c, word, rest) = attempt(&l, &["--nofile", "64", "--seccomp", "log"], &["files"]);
    assert_eq!((c, word.as_str()), (0, "EMFILE"), "{rest}");
    // EMFILE alone would also come from whatever limit the launcher inherited; the count says it
    // was this one.
    let n: u32 = rest.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert!(n < 64, "{n} descriptors opened under a limit of 64");
}

#[test]
#[ignore = "needs user namespaces and a delegated cgroup: run by vmmjail.yml"]
fn the_cpu_limit_throttles_a_busy_loop() {
    let l = layout("cpu");
    let (c, word, rest) = attempt(
        &l,
        &["--cpu-max", "10000 100000", "--seccomp", "log"],
        &["spin", "2"],
    );
    assert_eq!((c, word.as_str()), (0, "ok"));
    let field = |k: &str| -> f64 {
        rest.split_whitespace()
            .find_map(|f| f.strip_prefix(k))
            .unwrap()
            .parse()
            .unwrap()
    };
    let (cpu, wall) = (field("cpu="), field("wall="));
    assert!(
        cpu < wall * 0.3,
        "{cpu}s of CPU in {wall}s under a 10% limit"
    );
}

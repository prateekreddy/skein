//! The seccomp allowlist the jailed program runs under, as a classic BPF program built here.
//!
//! **Where the list comes from.** It starts from what libkrun was seen to call:
//! `vmmjail/ci/derive-seccomp.py` runs the real VMM in this jail with `--seccomp log` under
//! `strace -f`, booting a guest and running the shared-folder escape suite in it, and prints every
//! system call made after the program's own `execve`. `krunboot.yml` does the same with the fleet's own
//! image and `skein-krun`, whose guest also runs `krunboot/ci/files.py`, and
//! `tests/krun.rs` boots the same guest under `--seccomp enforce`, so a call libkrun needs and the
//! list lacks kills the boot there. docs/decisions/the-vmm-is-jailed.md has the derivation run and
//! the libkrun version it was made against; re-derive it whenever that version moves, and when the
//! VMM is given a device this run did not use (a network through passt, a disk image, vsock).
//!
//! A boot shows only what that guest did, and a call it never caused ends the VM of the guest that
//! does cause it. So the list is also read against libkrun's source (2.0.0, as `skein-krun` sets it
//! up), and each call a guest can bring about is one of three things:
//! - **allowed, because the guest's own work needs it.** `ftruncate` is a guest's `truncate`, and
//!   `fdatasync` is its `fdatasync`, which databases use. Neither has an answer to fall back from:
//!   refused, a truncate fails, and the guest kernel takes ENOSYS for a sync as "nothing to do" and
//!   reports data as safe that is not. The VMM can already write, punch and sync the same
//!   descriptors.
//! - **answered ENOSYS, because the guest has another way** ([`answered`]). `copy_file_range` is
//!   what the guest kernel sends for a copy within the share. On ENOSYS it stops asking and copies
//!   with reads and writes itself, and the program that copied sees nothing.
//! - **left to kill, because no guest's ordinary work causes it.** With one fixed owner for the
//!   share (`krunboot/src/vmm.rs`), libkrun answers the extended attribute requests itself, keeps no
//!   change of owner and never changes its own uid, so `fsetxattr`, `flistxattr`, `fremovexattr`,
//!   their `l` forms, `fchownat`, `setresuid` and `setresgid` are not made. `fchmod` is, but only for
//!   a mode change sent with an open file, which Linux guests do not send (theirs is `fchmodat`).
//!
//! Two more are allowed that no guest asks for by name. `clock_gettime` reads the time without a
//! system call on most machines, and with one where the kernel cannot serve its clock that way. The
//! kernel makes a thread call `restart_syscall` to go on with a timed wait that a stop interrupted
//! (a debugger, or SIGSTOP and SIGCONT). They give the VMM the time it can read anyway, and a wait
//! it was already in.
//!
//! Four calls are judged on more than their number:
//! - `clone` is allowed only without a namespace flag, so threads work and a new namespace does
//!   not;
//! - `socket` is allowed only for `AF_UNIX`, the one family the VMM was seen to open (its control
//!   and ready sockets, passt, the vsock ports): the jail's empty network namespace already leaves
//!   an internet socket nowhere to go, and this keeps the kernel's other protocol code out of
//!   reach;
//! - `ioctl` is refused for the two requests that put characters into a terminal's input, `TIOCSTI`
//!   and `TIOCLINUX`: the VMM's output goes to the terminal it was started in, and what that
//!   terminal reads next is the person's shell's;
//! - `clone3` passes its flags behind a pointer seccomp cannot read, so it answers ENOSYS and the C
//!   library falls back to `clone`, which can be judged.
//!
//! In enforce mode anything else kills the whole process with SIGSYS. In log mode it is allowed and
//! the kernel logs it, which is how a new libkrun's needs are found.

/// Names the BPF program resolves, per architecture. A name with no number on an architecture is
/// a call that architecture does not have (x86_64's `open` is `openat` on aarch64).
macro_rules! allowlist {
    (common: [$($c:ident),* $(,)?], x86_64: [$($x:ident),* $(,)?], aarch64: [$($a:ident),* $(,)?] $(,)?) => {
        /// Every allowed call on this architecture, by name and number.
        pub fn allowlist() -> Vec<(&'static str, i64)> {
            #[allow(unused_mut)]
            let mut v = vec![$((stringify!($c), libc::$c as i64)),*];
            #[cfg(target_arch = "x86_64")]
            v.extend_from_slice(&[$((stringify!($x), libc::$x as i64)),*] as &[(&str, i64)]);
            #[cfg(target_arch = "aarch64")]
            v.extend_from_slice(&[$((stringify!($a), libc::$a as i64)),*] as &[(&str, i64)]);
            v.iter().map(|(n, nr)| (n.trim_start_matches("SYS_"), *nr)).collect()
        }
    };
}

allowlist! {
    common: [
        SYS_accept4, SYS_bind, SYS_brk, SYS_capget, SYS_clock_gettime, SYS_clone, SYS_close,
        SYS_connect, SYS_dup, SYS_epoll_create1, SYS_epoll_ctl, SYS_eventfd2, SYS_execve, SYS_exit,
        SYS_exit_group, SYS_fallocate, SYS_fchmodat, SYS_fcntl, SYS_fdatasync, SYS_fgetxattr,
        SYS_fstat, SYS_fstatfs, SYS_fsync, SYS_ftruncate, SYS_futex, SYS_getdents64, SYS_getgid, SYS_getpid, SYS_getrandom,
        SYS_getsockopt, SYS_gettid, SYS_getuid, SYS_ioctl, SYS_linkat, SYS_listen, SYS_lseek,
        SYS_madvise, SYS_mkdirat, SYS_mknodat, SYS_mmap, SYS_mprotect, SYS_mremap, SYS_munmap,
        SYS_newfstatat, SYS_openat, SYS_prctl, SYS_preadv, SYS_prlimit64, SYS_pwritev, SYS_pwritev2,
        SYS_read, SYS_readlinkat, SYS_recvfrom, SYS_renameat2, SYS_restart_syscall, SYS_rseq, SYS_rt_sigaction,
        SYS_rt_sigprocmask, SYS_rt_sigreturn, SYS_sched_getaffinity, SYS_sched_yield, SYS_sendto,
        SYS_set_robust_list, SYS_set_tid_address, SYS_setsockopt, SYS_shutdown, SYS_sigaltstack,
        SYS_socket, SYS_statx, SYS_symlinkat, SYS_tgkill, SYS_umask, SYS_unlinkat, SYS_utimensat,
        SYS_write,
    ],
    // Seen on x86_64 under these names; aarch64 has only the *at and p* forms (unlinkat is common).
    x86_64: [SYS_access, SYS_arch_prctl, SYS_epoll_wait, SYS_poll, SYS_unlink],
    aarch64: [SYS_faccessat, SYS_epoll_pwait, SYS_ppoll],
}

/// The calls answered ENOSYS, in both modes, by name and number: whoever made one has another way
/// (the module's comment says which), so it is neither allowed nor a reason to end the VM.
pub fn answered() -> [(&'static str, i64); 2] {
    [
        ("clone3", libc::SYS_clone3),
        ("copy_file_range", libc::SYS_copy_file_range),
    ]
}

/// The namespace flags `clone` may not carry. Not `CLONE_NEWTIME` (0x80): in
/// `clone`'s flags those bits are the exit signal.
const NAMESPACE_FLAGS: u32 = (libc::CLONE_NEWNS
    | libc::CLONE_NEWCGROUP
    | libc::CLONE_NEWUTS
    | libc::CLONE_NEWIPC
    | libc::CLONE_NEWUSER
    | libc::CLONE_NEWPID
    | libc::CLONE_NEWNET) as u32;

#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH: u32 = 0xc000_00b7;

const RET_KILL_PROCESS: u32 = 0x8000_0000;
const RET_ERRNO: u32 = 0x0005_0000;
const RET_LOG: u32 = 0x7ffc_0000;
const RET_ALLOW: u32 = 0x7fff_0000;

const LD_W_ABS: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
const JEQ_K: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
#[cfg(target_arch = "x86_64")]
const JGE_K: u16 = (libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K) as u16;
const JSET_K: u16 = (libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K) as u16;
const RET_K: u16 = (libc::BPF_RET | libc::BPF_K) as u16;

// `struct seccomp_data`: nr at 0, arch at 4, instruction pointer at 8, args from 16. The low word
// of args[0] is at 16 on both little-endian architectures this builds for.
const OFF_NR: u32 = 0;
const OFF_ARCH: u32 = 4;
const OFF_ARG0_LO: u32 = 16;
const OFF_ARG1_LO: u32 = 24;

fn op(code: u16, jt: u8, jf: u8, k: u32) -> libc::sock_filter {
    libc::sock_filter { code, jt, jf, k }
}

/// The BPF program. `enforce` picks what an off-list call meets: death, or a log line.
pub fn program(enforce: bool) -> Vec<libc::sock_filter> {
    let refuse = if enforce { RET_KILL_PROCESS } else { RET_LOG };
    let mut p = vec![
        op(LD_W_ABS, 0, 0, OFF_ARCH),
        op(JEQ_K, 1, 0, AUDIT_ARCH),
        op(RET_K, 0, 0, RET_KILL_PROCESS),
        op(LD_W_ABS, 0, 0, OFF_NR),
    ];
    // x32 system calls reach the same kernel with this bit set, and none of them is on the list.
    #[cfg(target_arch = "x86_64")]
    p.extend([
        op(JGE_K, 0, 1, 0x4000_0000),
        op(RET_K, 0, 0, RET_KILL_PROCESS),
    ]);

    p.extend([
        op(JEQ_K, 0, 4, libc::SYS_clone as u32),
        op(LD_W_ABS, 0, 0, OFF_ARG0_LO),
        op(JSET_K, 0, 1, NAMESPACE_FLAGS),
        op(RET_K, 0, 0, refuse),
        op(RET_K, 0, 0, RET_ALLOW),
    ]);
    p.extend([
        op(JEQ_K, 0, 4, libc::SYS_socket as u32),
        op(LD_W_ABS, 0, 0, OFF_ARG0_LO),
        op(JEQ_K, 1, 0, libc::AF_UNIX as u32),
        op(RET_K, 0, 0, refuse),
        op(RET_K, 0, 0, RET_ALLOW),
    ]);
    // The kernel takes the request as 32 bits, so the low word is all of it.
    p.extend([
        op(JEQ_K, 0, 5, libc::SYS_ioctl as u32),
        op(LD_W_ABS, 0, 0, OFF_ARG1_LO),
        op(JEQ_K, 1, 0, libc::TIOCSTI as u32),
        op(JEQ_K, 0, 1, libc::TIOCLINUX as u32),
        op(RET_K, 0, 0, refuse),
        op(RET_K, 0, 0, RET_ALLOW),
    ]);
    for (_, nr) in answered() {
        p.extend([
            op(JEQ_K, 0, 1, nr as u32),
            op(RET_K, 0, 0, RET_ERRNO | libc::ENOSYS as u32),
        ]);
    }
    for (_, nr) in allowlist() {
        if [libc::SYS_clone, libc::SYS_socket, libc::SYS_ioctl].contains(&nr) {
            continue;
        }
        p.extend([op(JEQ_K, 0, 1, nr as u32), op(RET_K, 0, 0, RET_ALLOW)]);
    }
    p.push(op(RET_K, 0, 0, refuse));
    p
}

/// Install the filter on this process. No-new-privileges must already be set.
pub fn install(enforce: bool) -> Result<(), String> {
    let prog = program(enforce);
    let fprog = libc::sock_fprog {
        len: prog.len() as u16,
        filter: prog.as_ptr() as *mut libc::sock_filter,
    };
    let r = unsafe {
        libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER as libc::c_ulong,
            &fprog as *const libc::sock_fprog,
            0,
            0,
        )
    };
    if r != 0 {
        return Err(format!(
            "install the seccomp filter: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The calls a guest that broke into the VMM would reach for first. None of them is something
    /// libkrun was seen to make, and each would undo a layer of the jail if it were allowed.
    #[test]
    fn the_calls_that_would_undo_the_jail_are_not_on_the_list() {
        let names: Vec<&str> = allowlist().iter().map(|(n, _)| *n).collect();
        for forbidden in [
            "ptrace",
            "mount",
            "umount2",
            "pivot_root",
            "chroot",
            "setns",
            "bpf",
            "keyctl",
            "add_key",
            "init_module",
            "finit_module",
            "kexec_load",
            "perf_event_open",
            "process_vm_readv",
            "process_vm_writev",
            "userfaultfd",
            "open_by_handle_at",
            "name_to_handle_at",
            "fsopen",
            "fsmount",
            "move_mount",
            "open_tree",
            "kill",
            "unshare",
        ] {
            assert!(
                !names.contains(&forbidden),
                "{forbidden} is on the allowlist"
            );
        }
    }

    /// What the filter answers for call `nr` with these low argument words.
    fn answer(nr: i64, args: [u32; 2]) -> u32 {
        let p = program(true);
        let (mut at, mut acc) = (0, 0);
        loop {
            let ins = p[at];
            at += 1;
            let jump = |yes: bool| usize::from(if yes { ins.jt } else { ins.jf });
            match ins.code {
                LD_W_ABS => {
                    acc = match ins.k {
                        OFF_NR => nr as u32,
                        OFF_ARCH => AUDIT_ARCH,
                        OFF_ARG0_LO => args[0],
                        OFF_ARG1_LO => args[1],
                        other => panic!("a load from {other}"),
                    }
                }
                JEQ_K => at += jump(acc == ins.k),
                JSET_K => at += jump(acc & ins.k != 0),
                #[cfg(target_arch = "x86_64")]
                JGE_K => at += jump(acc >= ins.k),
                RET_K => return ins.k,
                other => panic!("an instruction this does not know: {other}"),
            }
        }
    }

    /// What would make it fail: `ioctl` allowed by its number alone, or the VMM's other requests
    /// refused with these two.
    #[test]
    fn an_ioctl_that_types_into_a_terminal_is_refused_and_others_are_not() {
        for typing in [libc::TIOCSTI, libc::TIOCLINUX] {
            let said = answer(libc::SYS_ioctl, [1, typing as u32]);
            assert_eq!(said, RET_KILL_PROCESS, "request {typing:#x}");
        }
        // KVM_RUN, and the terminal's size.
        for used in [0xae80, libc::TIOCGWINSZ as u32] {
            assert_eq!(answer(libc::SYS_ioctl, [1, used]), RET_ALLOW, "{used:#x}");
        }
        assert_eq!(
            answer(libc::SYS_socket, [libc::AF_UNIX as u32, 0]),
            RET_ALLOW
        );
        assert_eq!(answer(libc::SYS_read, [0, 0]), RET_ALLOW);
        assert_eq!(answer(libc::SYS_ptrace, [0, 0]), RET_KILL_PROCESS);
    }

    /// What would make it fail: either call left to kill, or allowed.
    #[test]
    fn a_call_with_another_way_is_answered_enosys() {
        for (name, nr) in answered() {
            assert_eq!(
                answer(nr, [0, 0]),
                RET_ERRNO | libc::ENOSYS as u32,
                "{name}"
            );
            assert!(allowlist().iter().all(|(_, a)| *a != nr), "{name}");
        }
    }

    #[test]
    fn every_jump_stays_inside_the_program() {
        let p = program(true);
        for (i, ins) in p.iter().enumerate() {
            if ins.code & libc::BPF_JMP as u16 != 0 && ins.code & 0x07 == libc::BPF_JMP as u16 {
                assert!(
                    i + 1 + (ins.jt.max(ins.jf) as usize) < p.len(),
                    "jump at {i} runs off"
                );
            }
        }
        assert_eq!(p.last().unwrap().k, RET_KILL_PROCESS);
        assert!(
            p.len() < 4096,
            "BPF programs are capped at 4096 instructions"
        );
    }
}

//! The seccomp allowlist the jailed program runs under, as a classic BPF program built here.
//!
//! **Where the list comes from.** It is what libkrun was seen to call, not what it might call:
//! `vmmjail/ci/derive-seccomp.py` runs the real VMM in this jail with `--seccomp log` under
//! `strace -f`, booting a guest and running the shared-folder escape suite in it, and prints every
//! system call made after the program's own `execve`. The list below is that output, and
//! `tests/krun.rs` boots the same guest under `--seccomp enforce`, so a call libkrun needs and the
//! list lacks kills the boot there. docs/decisions/the-vmm-is-jailed.md has the derivation run and
//! the libkrun version it was made against; re-derive it whenever that version moves.
//!
//! Three calls are judged on more than their number:
//! - `clone` and `unshare` are allowed only without a namespace flag, so threads and `CLONE_FS`
//!   work and a new namespace does not;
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
        SYS_read, SYS_write, SYS_readv, SYS_writev, SYS_pread64, SYS_pwrite64, SYS_preadv,
        SYS_pwritev, SYS_preadv2, SYS_pwritev2, SYS_close, SYS_close_range, SYS_openat,
        SYS_newfstatat, SYS_fstat, SYS_statx, SYS_lseek, SYS_mmap, SYS_munmap, SYS_mprotect,
        SYS_mremap, SYS_madvise, SYS_brk, SYS_rt_sigaction, SYS_rt_sigprocmask, SYS_rt_sigreturn,
        SYS_sigaltstack, SYS_ioctl, SYS_fcntl, SYS_dup, SYS_dup3, SYS_pipe2, SYS_eventfd2,
        SYS_epoll_create1, SYS_epoll_ctl, SYS_epoll_pwait, SYS_ppoll, SYS_pselect6, SYS_futex,
        SYS_set_robust_list, SYS_set_tid_address, SYS_rseq, SYS_exit, SYS_exit_group, SYS_gettid,
        SYS_getpid, SYS_getuid, SYS_geteuid, SYS_getgid, SYS_getegid, SYS_tgkill,
        SYS_sched_getaffinity, SYS_sched_yield, SYS_nanosleep, SYS_clock_nanosleep,
        SYS_clock_gettime, SYS_getrandom, SYS_prlimit64, SYS_uname, SYS_prctl, SYS_socket,
        SYS_socketpair, SYS_bind, SYS_listen, SYS_accept4, SYS_connect, SYS_sendmsg, SYS_recvmsg,
        SYS_sendto, SYS_recvfrom, SYS_shutdown, SYS_getsockopt, SYS_setsockopt, SYS_getsockname,
        SYS_fsync, SYS_fdatasync, SYS_ftruncate, SYS_fallocate, SYS_getdents64, SYS_mkdirat,
        SYS_unlinkat, SYS_renameat2, SYS_linkat, SYS_symlinkat, SYS_readlinkat, SYS_fchmod,
        SYS_fchmodat, SYS_fchownat, SYS_utimensat, SYS_faccessat, SYS_faccessat2, SYS_fstatfs,
        SYS_fgetxattr, SYS_fsetxattr, SYS_flistxattr, SYS_fremovexattr, SYS_mknodat, SYS_fchdir,
        SYS_umask, SYS_memfd_create, SYS_timerfd_create, SYS_timerfd_settime, SYS_execve,
        SYS_clone, SYS_clone3, SYS_unshare, SYS_setresuid, SYS_setresgid, SYS_copy_file_range,
        SYS_flock, SYS_getcwd, SYS_restart_syscall,
    ],
    x86_64: [
        SYS_open, SYS_stat, SYS_lstat, SYS_poll, SYS_access, SYS_arch_prctl, SYS_readlink,
        SYS_epoll_wait,
    ],
    aarch64: [],
}

/// The namespace flags `clone` and `unshare` may not carry. Not `CLONE_NEWTIME` (0x80): in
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

    for nr in [libc::SYS_clone, libc::SYS_unshare] {
        p.extend([
            op(JEQ_K, 0, 4, nr as u32),
            op(LD_W_ABS, 0, 0, OFF_ARG0_LO),
            op(JSET_K, 0, 1, NAMESPACE_FLAGS),
            op(RET_K, 0, 0, refuse),
            op(RET_K, 0, 0, RET_ALLOW),
        ]);
    }
    p.extend([
        op(JEQ_K, 0, 1, libc::SYS_clone3 as u32),
        op(RET_K, 0, 0, RET_ERRNO | libc::ENOSYS as u32),
    ]);
    for (_, nr) in allowlist() {
        if nr == libc::SYS_clone || nr == libc::SYS_unshare || nr == libc::SYS_clone3 {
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
        ] {
            assert!(
                !names.contains(&forbidden),
                "{forbidden} is on the allowlist"
            );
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

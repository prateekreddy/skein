# The VMM runs in a jail skein builds

**Decision.** The process that runs the fleet's VM, libkrun's VMM, is started by `skein-vmmjail`
(the `vmmjail/` crate), never directly. On Linux the jail is unprivileged and modelled on
Firecracker's jailer: new user, mount, PID, IPC, UTS, network and cgroup namespaces; a read-only
root holding only the image's files, the one shared folder, the socket directory (mode 0700), a
`/dev` with only `kvm` and a process-only `/proc`; every capability dropped and no-new-privileges;
Landlock; a seccomp allowlist derived from what libkrun calls; cgroup limits on cpu, memory (no
swap) and pids; and rlimits. Nothing listens on TCP: the network namespace has only a loopback that
is down, and Landlock refuses TCP bind and connect. On macOS the VMM runs under a deny-default
Seatbelt profile, `vmmjail/macos/vmm.sb`.

**Date.** 2026-12-21 (SKEIN-2001).

**Decided by.** The design in own-the-vm.md §5, which the owner agreed with the direction of; this
record is how it was built.

**Why.** libkrun's own security model says the VMM acts for the guest with its own host
permissions, so a guest that escapes into the VMM gets whatever that process can reach. Escapes of
that shape are real: Docker's sbx had a virtio-fs symlink escape this year (CVE-2026-77179), and
libkrun's fix for path resolution on macOS (PR #953) is still a draft. None of libkrun's users
(sbx, krunkit, microsandbox, muvm) documents a jail of its own, so there is nothing to adopt.

The layers are chosen so that each holds without the others:

| Escape | What answers it, first | What answers it if that fails |
|---|---|---|
| Read the host's files | the mount namespace: they are not in the root | Landlock: no rule |
| Write the image | the read-only bind | Landlock: read and execute only |
| A descriptor inherited from the host | close-on-exec on every inherited descriptor | Landlock: nothing of the host's tree has a rule |
| Reach the network | Landlock refuses TCP outright | an empty network namespace |
| Trace or signal a host process | seccomp: not on the list | the PID namespace: no such process |
| Type into the terminal it was started in | seccomp: `ioctl` is refused for `TIOCSTI` and `TIOCLINUX` | a session of its own: that terminal is another session's |
| Mount, or a nested user namespace | seccomp: not on the list | no capability; `max_user_namespaces` is 0 |
| Use up the host | cgroup cpu, memory and pids limits | `RLIMIT_NOFILE` |

**It ends with what started it.** In a session of its own the VMM gets no Ctrl-C from the terminal
`skein-fleet run` is in. The jail's own process does, and the kernel kills the VMM when that process
ends, however it ends. `skein-fleet stop` and the service still ask the guest to power off first.

**Rootless, on purpose.** The jail runs as the person's own user, through a user namespace, with no
setuid helper. own-the-vm.md §5 asks for "a dedicated unprivileged uid", which only root can create
and switch to. What a separate uid would add is kept off by the namespaces instead: the jailed
process sees no other process of the person's (PID namespace), no abstract socket of theirs
(network namespace) and none of their files (mount namespace, Landlock). If the owner wants the
separate uid anyway, it is a `newuidmap` range at install time, which needs root once.

**How the seccomp list was derived.** `vmmjail/ci/derive-seccomp.py` reads `strace -f` of one jail
run under `--seccomp log` in which libkrun boots a guest and the guest runs the escape suite, and
lists every call the jailed program and its threads made after its `execve`. The list in
`vmmjail/src/linux/seccomp.rs` began as the union of two such runs on x86_64: `vmmjail.yml`'s, with
libkrun 1.19.8 and libkrunfw 5.6.2 (Fedora 45's packages) and no network, disk image or vsock; and `krunboot.yml`'s, with `skein-krun` (libkrun
2.0.0's crate) booting the fleet image with passt, four disk images, vsock and its control sockets,
which added `socket`, `bind`, `listen`, `accept4`, `recvfrom`, `sendto`, `setsockopt` and
`getsockopt` (the control and ready sockets, passt), `connect` (passt and the guest's vsock port),
`fallocate` (virtio-blk discard), `shutdown` and `unlink` (stopping), `fchmodat`, `pwritev2`,
`unlinkat` and `utimensat` (the share, under git), and `gettid`, `mremap` and `sigaltstack` (Rust's
runtime and libkrun 2.0's threads). Two are allowed without a run that used them, `clock_gettime`
and `restart_syscall`; the reason is in that file.
Each workflow derives it again on every change and fails if the VMM called anything the list
lacks, and boots under the enforced list. `clone` is allowed only without namespace flags,
`clone3` answers ENOSYS so the C library falls back to `clone`, whose flags seccomp can read, and
`socket` only for AF_UNIX, and `ioctl` for anything but typing into a terminal. GitHub's aarch64 runners have no KVM, so the aarch64 list is the same
calls under that architecture's names (faccessat, ppoll and epoll_pwait for access, poll and
epoll_wait), proved only by the stand-in tests there. A new device, or a new libkrun, means
deriving again.

**A trace shows only what that guest did.** The first list lacked what the traced guests had never
caused, and an ordinary act by a person ended the whole VM: a `cp` within `~/.skein`
(`copy_file_range`), a `truncate` (`ftruncate`), a database's commit (`fdatasync`) (SKEIN-2098). So
`krunboot/ci/files.py` does in the traced guest what people's tools do to files, and the list was
read against libkrun 2.0.0's source: every call its virtio-fs, disk, network, vsock, console,
balloon and random-number devices can make for a guest is allowed, answered with an error, or left
to kill, and `vmmjail/src/linux/seccomp.rs` says why at its top.

`copy_file_range` is answered ENOSYS rather than allowed. libkrun passes the error to the guest, whose
kernel (its FUSE client) then stops asking for that mount and copies with its own reads and writes,
inside the same call: `cp` succeeds, and the bytes go through the VMM as any other write does. The
cost is that a large copy within the share passes through the guest.

macOS has no such trap. Seatbelt judges paths and operations, not system calls, and a refusal is an
error to the caller, not the end of the process; and libkrun's macOS virtio-fs never copies for the
guest at all, so the guest gets the same ENOSYS from libkrun itself.

**Rules out.**

- Starting the VMM outside `skein-vmmjail`, or with `--seccomp log` outside a derivation run.
- A control endpoint on TCP. The control socket lives in the socket directory, which the jail
  refuses unless it is the person's own and mode 0700.
- Widening the image, share or socket mounts, or the Landlock rules, to fix a VMM that fails: a
  call the VMM needs is added to the allowlist from a fresh derivation, with the libkrun version.
- Allowing a call whose ENOSYS the guest falls back from.
- Relaxing `kernel.apparmor_restrict_unprivileged_userns` on Ubuntu. The jail ships an AppArmor
  profile, `vmmjail/apparmor/skein-vmmjail`, for one root-owned path.

**Enforced at.** `vmmjail/tests/jail.rs` makes each escape above from inside the jail with a
stand-in and names the answer it expects; `vmmjail/tests/krun.rs` boots libkrun in the jail and runs
`vmmjail/src/bin/escape.rs` in the guest against the share (`..`, absolute names, symlinks out,
symlink swaps during open, rename races, hard links, device nodes). Both run in
`.github/workflows/vmmjail.yml`, on x86_64 with KVM and on aarch64 without it. On macOS,
`vmmjail/tests/seatbelt.rs` runs a stand-in under the profile on a hosted runner and shows it reads
the share and not the person's files; **libkrun under the profile is untested**, because hosted
macOS runners have no nested virtualisation, and is checked in the Mac trial (own-the-vm.md §10).

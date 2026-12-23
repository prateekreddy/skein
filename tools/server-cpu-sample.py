#!/usr/bin/env python3
"""Where a running skein-server's threads spend their time, counted: read-only, about 30 seconds.

Run once on the machine the server runs on, as root, so that the kernel stacks can be read (a box
cannot read them: SKEIN-2029). From the owner's host, the fleet sandbox being `skein-fleet`:

    sbx exec -i skein-fleet sudo python3 - < tools/server-cpu-sample.py

It only reads `/proc/<pid>/task/<tid>/{stat,comm,syscall,wchan,stack}` and the links in
`/proc/<pid>/fd` for the one process named `skein-server`, and runs `perf` against that pid if `perf` is installed. Every 10 ms it reads each
thread's `stat`. For a thread that is running or in an uninterruptible wait, it then records the
syscall the thread is in, its wait channel and the functions on its kernel stack. It prints counts
of thread names, syscall names and kernel function names, plus perf's top symbols.

And it says which directories the server is in: ten times a second it reads which directories the
process has open, and which directories the regular files it has open are in; and when a thread is
inside `getdents64`, which directories are open at that moment. It prints directory names cut to the
first few levels and counted together, and leaves out every path with a `private` directory in it. It
opens none of them, and prints no file names, file contents, environment or memory. It signals nothing, attaches nothing
(perf samples the pid and does not stop it) and writes nothing except perf's data file, which it
deletes.
"""

import collections
import os
import platform
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import time

SECONDS = 30
EVERY = 0.01
# How often the open directories are read, in looks: every tenth, so ten times a second.
FDS_EVERY = 10
# How many levels of a directory's name are printed: `/boxes/<box>/tree/target/debug`. Under a skein
# home they are counted from the home, so `<home>/boxes/<box>/inbox` says which record it is.
LEVELS = 5

# Syscall numbers to names for the two architectures skein is built for, for the calls a server
# makes. A number not here is printed as `#<n>`.
AARCH64 = {
    17: "getcwd", 19: "eventfd2", 20: "epoll_create1", 21: "epoll_ctl", 22: "epoll_pwait",
    23: "dup", 24: "dup3", 25: "fcntl", 29: "ioctl", 34: "mkdirat", 35: "unlinkat",
    37: "linkat", 38: "renameat", 46: "ftruncate", 48: "faccessat", 49: "chdir",
    56: "openat", 57: "close", 59: "pipe2", 61: "getdents64", 62: "lseek", 63: "read",
    64: "write", 65: "readv", 66: "writev", 67: "pread64", 68: "pwrite64", 72: "pselect6",
    73: "ppoll", 78: "readlinkat", 79: "newfstatat", 80: "fstat", 82: "fsync",
    93: "exit", 94: "exit_group", 95: "waitid", 96: "set_tid_address", 98: "futex",
    101: "nanosleep", 113: "clock_gettime", 115: "clock_nanosleep", 124: "sched_yield",
    129: "kill", 131: "tgkill", 134: "rt_sigaction", 135: "rt_sigprocmask",
    139: "rt_sigreturn", 153: "times", 160: "uname", 165: "getrusage", 172: "getpid",
    178: "gettid", 198: "socket", 200: "bind", 201: "listen", 202: "accept", 203: "connect",
    206: "sendto", 207: "recvfrom", 208: "setsockopt", 209: "getsockopt", 210: "shutdown",
    211: "sendmsg", 212: "recvmsg", 214: "brk", 215: "munmap", 216: "mremap", 220: "clone",
    221: "execve", 222: "mmap", 226: "mprotect", 233: "madvise", 242: "accept4",
    260: "wait4", 261: "prlimit64", 278: "getrandom", 279: "memfd_create", 281: "execveat",
    291: "statx", 424: "pidfd_send_signal", 435: "clone3",
    436: "close_range", 439: "faccessat2", 441: "epoll_pwait2",
}
X86_64 = {
    0: "read", 1: "write", 2: "open", 3: "close", 4: "stat", 5: "fstat", 6: "lstat",
    7: "poll", 8: "lseek", 9: "mmap", 10: "mprotect", 11: "munmap", 12: "brk",
    13: "rt_sigaction", 14: "rt_sigprocmask", 16: "ioctl", 17: "pread64", 18: "pwrite64",
    19: "readv", 20: "writev", 21: "access", 22: "pipe", 23: "select", 24: "sched_yield",
    25: "mremap", 28: "madvise", 32: "dup", 33: "dup2", 35: "nanosleep", 39: "getpid",
    41: "socket", 42: "connect", 43: "accept", 44: "sendto", 45: "recvfrom", 46: "sendmsg",
    47: "recvmsg", 48: "shutdown", 49: "bind", 50: "listen", 54: "setsockopt",
    55: "getsockopt", 56: "clone", 57: "fork", 58: "vfork", 59: "execve", 60: "exit",
    61: "wait4", 62: "kill", 72: "fcntl", 74: "fsync", 77: "ftruncate", 78: "getdents",
    79: "getcwd", 80: "chdir", 82: "rename", 83: "mkdir", 84: "rmdir", 87: "unlink",
    89: "readlink", 96: "gettimeofday", 98: "getrusage", 186: "gettid", 202: "futex",
    217: "getdents64", 228: "clock_gettime", 230: "clock_nanosleep", 231: "exit_group",
    232: "epoll_wait", 233: "epoll_ctl", 234: "tgkill", 247: "waitid", 257: "openat",
    262: "newfstatat", 267: "readlinkat", 270: "pselect6", 271: "ppoll", 281: "epoll_pwait",
    288: "accept4", 290: "eventfd2", 291: "epoll_create1", 292: "dup3", 293: "pipe2",
    302: "prlimit64", 318: "getrandom", 319: "memfd_create", 332: "statx",
    424: "pidfd_send_signal", 435: "clone3", 436: "close_range",
    439: "faccessat2", 441: "epoll_pwait2",
}
NAMES = AARCH64 if platform.machine() in ("aarch64", "arm64") else X86_64


def server_pid():
    if len(sys.argv) > 1:
        return sys.argv[1]
    found = []
    for entry in os.listdir("/proc"):
        if entry.isdigit():
            try:
                with open(f"/proc/{entry}/comm") as f:
                    if f.read().strip() == "skein-server":
                        found.append(entry)
            except OSError:
                pass
    if not found:
        sys.exit("no process named skein-server here: run this where the server runs")
    if len(found) > 1:
        print(f"{len(found)} skein-servers; sampling the oldest, pid {min(found, key=int)}")
    return min(found, key=int)


def read(path):
    try:
        with open(path) as f:
            return f.read()
    except OSError:
        return None


def cut(path):
    """The first LEVELS levels of a directory's path, or None for one that is not to be printed."""
    parts = path.split("/")[1:]
    if not path.startswith("/") or any(p.lower() == "private" for p in parts):
        return None
    if parts[0] == "proc":
        return "/proc"
    levels = LEVELS + (parts.index(".skein") if ".skein" in parts else 0)
    return "/" + "/".join(parts[:levels]) + ("/..." if len(parts) > levels else "")


def open_now(pid):
    """What the process has open: its directories, and the directories its regular files are in,
    each cut; or None when they cannot be read."""
    try:
        fds = os.listdir(f"/proc/{pid}/fd")
    except OSError:
        return None
    dirs, files = set(), set()
    for fd in fds:
        at = f"/proc/{pid}/fd/{fd}"
        try:
            path = os.readlink(at).removesuffix(" (deleted)")
            mode = os.stat(at).st_mode
        except OSError:
            continue
        if stat.S_ISDIR(mode):
            dirs.add(cut(path))
        elif stat.S_ISREG(mode):
            files.add(cut(os.path.dirname(path)))
    return dirs - {None}, files - {None}


def in_syscall(call, frames):
    """The syscall a thread is in. `/proc/<tid>/syscall` says only `running` of a thread on a core,
    in the kernel or not, so then it is the kernel's own entry function on the stack, as
    `__arm64_sys_openat`. That stack is read while the thread runs, so it can be a moment old."""
    first = call.split()[0] if call and call.split() else "?"
    if first.lstrip("-").isdigit():
        n = int(first)
        return "(none)" if n < 0 else NAMES.get(n, f"#{n}")
    for name in frames:
        for entry in ("__arm64_sys_", "__x64_sys_", "__se_sys_", "__do_sys_"):
            if name.startswith(entry):
                return name.removeprefix(entry)
    return "(running, no syscall seen)"


def cpu_ticks(pid):
    line = read(f"/proc/{pid}/stat")
    fields = line.rsplit(")", 1)[1].split()
    return int(fields[11]), int(fields[12])


def sample(pid):
    syscalls = collections.Counter()
    wchans = collections.Counter()
    stacks = collections.Counter()
    leaves = collections.Counter()
    states = collections.Counter()
    threads = collections.Counter()
    opened = collections.Counter()
    listing = collections.Counter()
    files_in = collections.Counter()
    listed_at = 0.0
    unreadable = set()
    looks = 0
    end = time.monotonic() + SECONDS
    while time.monotonic() < end:
        looks += 1
        if looks % FDS_EVERY == 1:
            now = open_now(pid)
            if now is None:
                unreadable.add("fd")
            else:
                opened.update(now[0])
                files_in.update(now[1])
        try:
            tids = os.listdir(f"/proc/{pid}/task")
        except OSError:
            sys.exit("the server exited while it was being sampled")
        for tid in tids:
            at = f"/proc/{pid}/task/{tid}"
            line = read(f"{at}/stat")
            if line is None:
                continue
            state = line.rsplit(")", 1)[1].split()[0]
            if state not in ("R", "D"):
                continue
            states[state] += 1
            comm = (read(f"{at}/comm") or "?").strip()
            threads[comm] += 1
            call = read(f"{at}/syscall")
            if call is None:
                unreadable.add("syscall")
            wchan = read(f"{at}/wchan")
            if wchan is not None and wchan.strip() not in ("", "0"):
                wchans[wchan.strip()] += 1
            stack = read(f"{at}/stack")
            if stack is None:
                unreadable.add("stack")
            frames = []
            for line in (stack or "").splitlines():
                # `[<0>] function+0x1c/0x40`: the function name only.
                word = line.split("] ", 1)[-1].split("+", 1)[0].strip()
                if word:
                    frames.append(word)
            if call is not None:
                name = in_syscall(call, frames)
                syscalls[name] += 1
                # At most ten times a second, as reading every descriptor is not free.
                if name == "getdents64" and time.monotonic() - listed_at > 0.1:
                    listed_at = time.monotonic()
                    for d in (open_now(pid) or (set(), set()))[0]:
                        listing[f"{comm}: {d}"] += 1
            if frames:
                leaves[frames[0]] += 1
                for name in set(frames):
                    stacks[name] += 1
        time.sleep(EVERY)
    return (looks, states, syscalls, wchans, leaves, stacks, unreadable, threads, opened, listing,
            files_in)


def perf(pid):
    tool = shutil.which("perf")
    if tool is None:
        return "perf is not installed here: skipped"
    out_dir = tempfile.mkdtemp(prefix="skein-sample.")
    data = os.path.join(out_dir, "perf.data")
    try:
        rec = subprocess.run(
            [tool, "record", "-q", "-F", "199", "-g", "-p", pid, "-o", data, "--",
             "sleep", str(SECONDS)],
            capture_output=True, text=True, timeout=SECONDS + 5,
        )
        if rec.returncode != 0:
            said = rec.stderr.strip().splitlines()
            return "perf record failed" + (f": {said[-1]}" if said else "")
        rep = subprocess.run(
            [tool, "report", "-i", data, "--stdio", "--no-children", "--sort", "sym",
             "-g", "none", "--percent-limit", "0.5"],
            capture_output=True, text=True, timeout=5,
        )
        lines = [l for l in rep.stdout.splitlines() if l.strip() and not l.startswith("#")]
        return "\n".join(lines[:50])
    except subprocess.TimeoutExpired:
        return "perf took too long: skipped"
    finally:
        shutil.rmtree(out_dir, ignore_errors=True)


def top(title, counter, total, n=30):
    print(f"\n{title}")
    for name, count in counter.most_common(n):
        print(f"  {100.0 * count / max(total, 1):6.1f}%  {name}")


def main():
    pid = server_pid()
    threads = len(os.listdir(f"/proc/{pid}/task"))
    u0, s0 = cpu_ticks(pid)
    t0 = time.monotonic()
    # perf runs alongside the /proc sampling, over the same 30 seconds.
    perf_result = {}

    worker = threading.Thread(target=lambda: perf_result.setdefault("out", perf(pid)))
    worker.start()
    (looks, states, syscalls, wchans, leaves, stacks, unreadable, names, opened, listing,
     files_in) = sample(pid)
    worker.join()
    u1, s1 = cpu_ticks(pid)
    secs = time.monotonic() - t0
    hz = os.sysconf("SC_CLK_TCK")
    print(f"skein-server pid {pid}, {threads} threads, {secs:.0f} s on {platform.machine()}")
    print(f"CPU: {100.0 * (u1 - u0) / hz / secs:.0f}% of a core in user space, "
          f"{100.0 * (s1 - s0) / hz / secs:.0f}% in the kernel")
    busy = sum(states.values())
    print(f"{looks} looks, {busy} thread-samples running (R) or in an uninterruptible wait (D): "
          f"{states['R']} R, {states['D']} D")
    if unreadable:
        print("not readable here (run as root): " + ", ".join(sorted(unreadable)))
    top("busy threads, by name", names, busy)
    top("directories open while a thread was listing one (thread: directory)", listing,
        sum(listing.values()), 40)
    top("directories open, by share of the times looked", opened, looks / FDS_EVERY, 40)
    top("files open, by the directory they are in, share of the times looked", files_in,
        looks / FDS_EVERY, 40)
    top("syscall the busy threads were in", syscalls, busy)
    top("wait channel", wchans, busy, 15)
    top("innermost kernel function", leaves, busy)
    top("kernel functions anywhere on the stack", stacks, busy, 40)
    print("\nperf, top symbols (self time):")
    print(perf_result.get("out", "perf did not run"))


main()

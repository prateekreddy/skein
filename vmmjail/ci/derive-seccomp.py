#!/usr/bin/env python3
"""Derive the jail's seccomp allowlist from what the VMM actually calls.

    derive-seccomp.py TRACE... JAIL_BINARY

Each TRACE is `strace -f -qq -o TRACE` of one jail run under `--seccomp log`, which `vmmjail.yml`
makes by booting libkrun 1.19.8 with the escape suite in the guest, and `krunboot.yml` by booting
the fleet image through `skein-krun` (libkrun 2.0.0, with network, disks and vsock) and doing in it
what a person's tools do to files (`krunboot/ci/files.py`): what no traced guest did is what the
list can lack. Only calls made by the jailed program
count: every traced process but the launcher, from the first `execve` of the program on. The jail's
own setup before that exec is not on the list, because the filter is installed after it.

Prints the derived list, then compares it with `JAIL_BINARY --allowlist`:
  seen, not on the list   the VMM needs it and enforce mode would kill it: exit 1;
  on the list, not seen   allowed without this run having needed it: reported, so the list can
                          be trimmed when a run that exercises more of libkrun agrees.
"""
import re
import subprocess
import sys

LINE = re.compile(r"^(\d+)\s+(?:<\.\.\. (\w+) resumed>|(\w+)\()")
# The jailed programs: vmmjail's own test VMM and probe, and skein-krun's VMM (krunboot/).
EXEC = re.compile(r'^(\d+)\s+execve\("(/vmm|/bin/vmmjail-probe|/skein-krun)"')
LAUNCHER = re.compile(r'^(\d+)\s+execve\("[^"]*skein-vmmjail"')


def derive(trace):
    """The jailed program and its threads are every traced process but the launcher, from the
    moment the program is exec'd. strace reports a clone's return value in the child's PID
    namespace (2, 4, ...), not as the host pid the thread's own lines carry, so the tree is not read
    from the clone lines. The launcher is the pid that ran the jail binary (systemd-run execs it in
    place). The jail's child does its setup before the exec, and the trace is in time order, so
    nothing before the first exec of the program counts."""
    launcher, started, seen = set(), False, set()
    for line in open(trace):
        m = LAUNCHER.match(line)
        if m:
            launcher.add(m.group(1))
        if EXEC.match(line):
            started = True
        m = LINE.match(line)
        if started and m and m.group(1) not in launcher:
            seen.add(m.group(2) or m.group(3))
    return seen


def main():
    traces, jail = sys.argv[1:-1], sys.argv[-1]
    seen = set()
    for trace in traces:
        seen |= derive(trace)
    if not seen:
        print("derive-seccomp: no call was traced after the program's exec; the trace is not of a jail run")
        return 2
    # `NAME`, or `NAME ENOSYS` for a call the filter answers instead of allowing.
    out = subprocess.run([jail, "--allowlist"], capture_output=True, text=True, check=True).stdout
    listed = {line.split()[0]: line.split()[1:] for line in out.splitlines()}
    print("derived (%d): %s" % (len(seen), " ".join(sorted(seen))))
    missing = sorted(seen - set(listed))
    unused = sorted(set(listed) - seen)
    print("answered ENOSYS, and called in this run: %s" % " ".join(sorted(n for n in seen if listed.get(n))))
    print("on the list, not seen in this run (%d): %s" % (len(unused), " ".join(unused)))
    if missing:
        print("SEEN, NOT ON THE LIST (%d): %s" % (len(missing), " ".join(missing)))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

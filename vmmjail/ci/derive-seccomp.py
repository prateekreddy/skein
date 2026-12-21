#!/usr/bin/env python3
"""Derive the jail's seccomp allowlist from what the VMM actually calls.

    derive-seccomp.py TRACE JAIL_BINARY

TRACE is `strace -f -qq -o TRACE` of one jail run under `--seccomp log`, which `vmmjail.yml`
makes by booting libkrun with the escape suite in the guest. Only calls made by the jailed program
count: the first `execve` of a program inside the jail starts the count for that process, and every
thread or child it clones afterwards is counted with it. The jail's own setup before that exec is
not on the list, because the filter is installed after it.

Prints the derived list, then compares it with `JAIL_BINARY --allowlist`:
  seen, not on the list   the VMM needs it and enforce mode would kill it: exit 1;
  on the list, not seen   allowed without this run having needed it: reported, so the list can
                          be trimmed when a run that exercises more of libkrun agrees.
"""
import re
import subprocess
import sys

LINE = re.compile(r"^(\d+)\s+(?:<\.\.\. (\w+) resumed>|(\w+)\()")
EXEC = re.compile(r'^(\d+)\s+execve\("(/vmm|/bin/vmmjail-probe)"')
CLONE = re.compile(r"^(\d+)\s+(?:<\.\.\. )?(clone3?|fork|vfork)\b.*= (\d+)")


def derive(trace):
    """Two passes, because with -f strace prints a new thread's first calls before the
    `<... clone resumed> = PID` line that names it: first the tree, then the calls."""
    lines = open(trace).read().splitlines()
    children, roots = {}, set()
    for line in lines:
        m = EXEC.match(line)
        if m:
            roots.add(m.group(1))
        m = CLONE.match(line)
        if m:
            children.setdefault(m.group(1), set()).add(m.group(3))
    counted, todo = set(), list(roots)
    while todo:
        pid = todo.pop()
        if pid not in counted:
            counted.add(pid)
            todo.extend(children.get(pid, ()))
    # A root's calls count only from its exec of the program on; a thread's, all of them.
    started, seen = set(), set()
    for line in lines:
        m = EXEC.match(line)
        if m:
            started.add(m.group(1))
        m = LINE.match(line)
        if not m:
            continue
        pid = m.group(1)
        if pid in counted and (pid not in roots or pid in started):
            seen.add(m.group(2) or m.group(3))
    return seen


def main():
    trace, jail = sys.argv[1], sys.argv[2]
    seen = derive(trace)
    if not seen:
        print("derive-seccomp: no call was traced after the program's exec; the trace is not of a jail run")
        return 2
    listed = set(subprocess.run([jail, "--allowlist"], capture_output=True, text=True, check=True).stdout.split())
    print("derived (%d): %s" % (len(seen), " ".join(sorted(seen))))
    missing = sorted(seen - listed)
    unused = sorted(listed - seen)
    print("on the list, not seen in this run (%d): %s" % (len(unused), " ".join(unused)))
    if missing:
        print("SEEN, NOT ON THE LIST (%d): %s" % (len(missing), " ".join(missing)))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

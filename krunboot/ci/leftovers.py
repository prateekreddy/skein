#!/usr/bin/env python3
"""What an install leaves behind after its uninstall: a snapshot of the machine, and a comparison.

    leftovers.py snapshot OUT.json     before the install, and again after the uninstall
    leftovers.py compare BEFORE AFTER  exit 1, naming each difference, if the two differ

A snapshot holds what an install could add and an uninstall could forget:

- files: every path under the home, /etc, /usr/local, /usr/bin and /usr/lib/systemd, with its type
  and, for a link, where it points. Links are files here, so a link left behind is a difference.
  The runner's own directories are left out: its work directory, where the job's checkout and
  build live, and the runner program itself, which writes its diagnostics while the job runs.
- AppArmor profiles loaded in the kernel, which outlive their file in /etc/apparmor.d.
- systemd units: the system's and the user's unit files, and the user's units the manager knows
  of, loaded or failed (a transient scope left behind is one of those).
- Debian packages installed, with their versions.
- the people whose user manager runs without them logged in (systemd's lingering).

Run as the person who installs, with sudo available for the profile list and systemd's reload.
"""

import json
import os
import subprocess
import sys

ROOTS = ["/etc", "/usr/local", "/usr/bin", "/usr/lib/systemd"]


def out(*cmd):
    return subprocess.run(cmd, capture_output=True, text=True, check=False).stdout


def files():
    home = os.path.expanduser("~")
    # The runner's own: the job's work directory, and the runner program's diagnostics, which it
    # writes while the job runs.
    skip = {os.path.join(home, "work"), os.path.join(home, "actions-runner")}
    seen = {}
    for root in ROOTS + [home]:
        for d, dirs, names in os.walk(root, onerror=lambda e: None):
            dirs[:] = [x for x in dirs if os.path.join(d, x) not in skip]
            for n in dirs + names:
                p = os.path.join(d, n)
                if os.path.islink(p):
                    seen[p] = "link -> " + os.readlink(p)
                elif os.path.isdir(p):
                    seen[p] = "dir"
                else:
                    seen[p] = "file"
    return seen


def snapshot():
    # systemd makes units from /etc/fstab when it reloads, and a runner may have written its swap file
    # there since: read before the install's own reload, that unit would count as left behind.
    subprocess.run(["sudo", "systemctl", "daemon-reload"], check=True)
    units_user = out("systemctl", "--user", "list-units", "--all", "--no-legend", "--plain")
    return {
        "files": files(),
        "apparmor": sorted(
            set(out("sudo", "cat", "/sys/kernel/security/apparmor/profiles").splitlines())
        ),
        "unit-files": sorted(out("systemctl", "list-unit-files", "--no-legend").splitlines()),
        "user-unit-files": sorted(
            out("systemctl", "--user", "list-unit-files", "--no-legend").splitlines()
        ),
        # Not the devices: those are the machine's hardware, and a runner may be given a network card
        # while the job runs.
        "user-units": sorted(
            line.split()[0]
            for line in units_user.splitlines()
            if line.strip() and not line.split()[0].endswith(".device")
        ),
        "linger": sorted(out("ls", "/var/lib/systemd/linger").splitlines()),
        "packages": sorted(out("dpkg-query", "-W").splitlines()),
    }


def compare(before, after):
    bad = 0
    for key in before:
        b, a = before[key], after[key]
        if isinstance(b, dict):
            added = sorted(set(a) - set(b))
            changed = sorted(p for p in set(a) & set(b) if a[p] != b[p])
            gone = sorted(set(b) - set(a))
            for p in added:
                print(f"left behind ({key}): {p} [{a[p]}]")
            for p in changed:
                print(f"changed ({key}): {p} [{b[p]} -> {a[p]}]")
            for p in gone:
                print(f"taken away ({key}): {p} [{b[p]}]")
            bad += len(added) + len(changed) + len(gone)
        else:
            for x in sorted(set(a) - set(b)):
                print(f"left behind ({key}): {x}")
                bad += 1
            for x in sorted(set(b) - set(a)):
                # A transient unit is a running program's, and goes when it ends: the runner's own
                # (`collect-logs.scope`) may end while the job runs. One left behind still counts.
                if key == "unit-files" and x.split()[1:2] == ["transient"]:
                    continue
                print(f"taken away ({key}): {x}")
                bad += 1
    counts = ", ".join(f"{len(v)} {k}" for k, v in after.items())
    print(f"compared {counts}: {bad} difference(s)")
    return 1 if bad else 0


def main(argv):
    if len(argv) == 3 and argv[1] == "snapshot":
        with open(argv[2], "w") as f:
            json.dump(snapshot(), f)
        return 0
    if len(argv) == 4 and argv[1] == "compare":
        with open(argv[2]) as f:
            before = json.load(f)
        with open(argv[3]) as f:
            after = json.load(f)
        return compare(before, after)
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))

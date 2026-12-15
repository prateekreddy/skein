#!/usr/bin/env python3
"""Every package install skein runs is `src/package-install.sh` (SKEIN-1198).

There were five, and they had drifted: two ways of waiting out the dpkg lock, install timeouts of
120, 240 and 600 seconds, a retry in one, output kept, deleted or thrown away, and npm run as root
into a prefix no box runs from (SKEIN-968). The Rust callers embed the file and start with it, which
`fleet::substrate`'s `every_rust_package_install_starts_with_the_shared_file` runs. The two shell
callers run before any skein binary exists, so they carry it pasted in. The rules here are about
their lines, and about lines nobody has written yet:

  1. **One copy, byte for byte.** `bootstrap.sh` and `src/kit/skein-startup.sh` each hold exactly one
     block between a `# >>> package-install.sh` line and a `# <<< package-install.sh` line, and that
     block is `src/package-install.sh` whole. An edit to the file not pasted into both, or an edit
     made inside a copy, fails.
  2. **No sixth copy.** Outside `src/package-install.sh` and the marked blocks, no line of a `.rs` or
     `.sh` file under `src/`, or of `bootstrap.sh`, runs `apt-get install -y` or `npm install -g`
     behind `sudo`, `timeout` or `_skein_bounded`. A comment, or advice printed with `say`/`echo`,
     runs nothing and is not read. `npm install -g <` is a usage line, not a command.

WHY A GATE AND NOT A TEST: both are rules about lines, a copy edited by hand or a new install typed
somewhere, and running the installs as they stand cannot see either.

REFUSES WHEN IT DERIVES NOTHING: fewer than 100 files walked, or a scanner that cannot see a planted
install line, is exit 2.

Usage:
    python3 tools/package-install-check.py     # non-zero, and each copy that differs or line that installs
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SHARED = "src/package-install.sh"
CARRIERS = ["bootstrap.sh", "src/kit/skein-startup.sh"]
BEGIN = "# >>> package-install.sh"
END = "# <<< package-install.sh\n"


def refuse(why):
    print(f"package-install-check: {why}", file=sys.stderr)
    sys.exit(2)


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def runs_an_install(line):
    l = line.lstrip()
    if any(l.startswith(c) for c in ("#", "//", "say ", "echo ")):
        return False
    for lead in ("sudo ", "sudo -n ", "timeout ", "_skein_bounded "):
        for m in re.finditer(re.escape(lead), l):
            after = l[m.end():].lstrip("0123456789").lstrip()
            for s in ("sudo -n ", "sudo "):
                if after.startswith(s):
                    after = after[len(s):]
            if after.startswith("apt-get install -y"):
                return True
            if after.startswith("npm install -g ") and not after[len("npm install -g "):].startswith("<"):
                return True
    return False


def outside_copy(text):
    b, e = text.find(BEGIN), text.find(END)
    if b >= 0 and e >= 0:
        return text[:b] + text[e:]
    return text


def findings():
    shared = read(SHARED)
    out = []
    for rel in CARRIERS:
        text = read(rel)
        if text.count(BEGIN) != 1:
            out.append(f"{rel} must carry exactly one copy of {SHARED}; it opens {text.count(BEGIN)}")
            continue
        begin = text.index(BEGIN)
        body = begin + text[begin:].index("\n") + 1
        end = text.find(END, body)
        if end < 0:
            out.append(f"{rel} opens its copy of {SHARED} and never closes it")
            continue
        if text[body:end] != shared:
            out.append(f"{rel}'s copy of {SHARED} differs from the file. Edit {SHARED} and paste it "
                       f"between the markers, whole.")

    if not runs_an_install("  timeout 600 sudo -n apt-get " + "install -y -qq tmux"):
        refuse("the scan cannot see the line it is looking for")
    files = ["bootstrap.sh"]
    for at, _, names in os.walk(os.path.join(ROOT, "src")):
        files.extend(os.path.relpath(os.path.join(at, n), ROOT) for n in names if n.endswith((".rs", ".sh")))
    if len(files) < 100:
        refuse(f"walked {len(files)} files, so the reading broke")
    for rel in sorted(files):
        if rel == SHARED:
            continue
        for n, line in enumerate(outside_copy(read(rel)).splitlines(), 1):
            if runs_an_install(line):
                out.append(f"{rel}: a package install outside {SHARED}, call skein_apt_install or "
                           f"skein_npm_install instead: {line.strip()}")
    return out, len(files)


def main():
    wrong, walked = findings()
    for line in wrong:
        print(f"package-install-check: {line}")
    if wrong:
        return 1
    print(f"package-install-check: {', '.join(CARRIERS)} carry {SHARED} byte for byte, and none of "
          f"{walked} files installs a package any other way")
    return 0


if __name__ == "__main__":
    sys.exit(main())

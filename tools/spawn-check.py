#!/usr/bin/env python3
"""Every `skein-server` a test starts is started through `tests/common`, which pins it away from the
real warden; and the browser suites' harness pins the server it starts the same way.

A server asks the warden at every start (SKEIN-1130), and one with no `$SKEIN_WARDEN` asks the
default address: the owner's warden on any machine running one. `common::skein_server` and
`common::skein_server_behind` pin it to `NO_WARDEN`, which `tests/harness.rs` checks by reading the
pin off the commands they hand out. What a test can do around them is the rule here:

  1. The binary's path (`CARGO_BIN_EXE_` + `skein-server`) is named on exactly one code line of the
     `.rs` files under `tests/`, and that line is in `tests/common/mod.rs`. A test that builds its own
     `Command` for the binary is a server nobody pinned.
  2. `tests/ui/harness/server.mjs`, which starts the server from node, holds the line
     `childEnv.SKEIN_WARDEN = "<NO_WARDEN>";`, with `NO_WARDEN` read from `tests/common/mod.rs`.

WHY A GATE AND NOT A TEST: both are rules about lines nobody has written yet, a test that names the
binary or a harness edit that drops the pin, and a run of the existing helpers cannot see either.

Usage:
    python3 tools/spawn-check.py      # non-zero, and each place that starts an unpinned server
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
COMMON = "tests/common/mod.rs"
HARNESS = "tests/ui/harness/server.mjs"
NEEDLE = "CARGO_BIN_EXE_" + "skein-server"


def test_files(root):
    out = []
    for at, dirs, files in os.walk(os.path.join(root, "tests")):
        dirs[:] = [d for d in dirs if d != "node_modules"]
        out.extend(os.path.join(at, f) for f in files if f.endswith(".rs"))
    return sorted(out)


def named(root, files):
    """`rel:line` for each code line under `files` that names the binary's path."""
    out = []
    for path in files:
        with open(path, encoding="utf-8") as f:
            for n, line in enumerate(f, 1):
                if NEEDLE in line and not line.lstrip().startswith("//"):
                    out.append(f"{os.path.relpath(path, root)}:{n}")
    return out


def no_warden(common_text):
    m = re.search(r'pub const NO_WARDEN: &str = "([^"]+)";', common_text)
    return m.group(1) if m else None


def findings(root):
    files = test_files(root)
    if len(files) < 2:
        sys.exit(f"spawn-check: read {len(files)} .rs file(s) under tests/, so this checks nothing")
    out = []
    sites = named(root, files)
    if len(sites) != 1 or not sites[0].startswith(COMMON + ":"):
        out.append(
            f"the skein-server binary is named at {sites}: it must be named once, in {COMMON}, and "
            f"started through common::skein_server or common::skein_server_behind, which pin "
            f"$SKEIN_WARDEN"
        )
    with open(os.path.join(root, COMMON), encoding="utf-8") as f:
        warden = no_warden(f.read())
    if warden is None:
        sys.exit(f"spawn-check: no `pub const NO_WARDEN` in {COMMON}, so the harness pin cannot be checked")
    pinned = f'childEnv.SKEIN_WARDEN = "{warden}";'
    with open(os.path.join(root, HARNESS), encoding="utf-8") as f:
        if not any(line.strip() == pinned for line in f):
            out.append(f"{HARNESS} no longer pins the server it starts with `{pinned}`")
    return out, len(files)


def main():
    wrong, read = findings(ROOT)
    for line in wrong:
        print(f"spawn-check: {line}")
    if wrong:
        return 1
    print(f"spawn-check: {read} .rs files under tests/ start skein-server only through {COMMON}, and {HARNESS} pins its own")
    return 0


if __name__ == "__main__":
    sys.exit(main())

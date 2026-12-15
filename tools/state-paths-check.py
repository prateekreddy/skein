#!/usr/bin/env python3
"""The paths under skein's home that `src/state/` owns are reached only through it (SKEIN-1974,
SKEIN-1975).

`places/`, `starts/`, `declared/` and `boxes/` under the skein home each have one module that owns
the path, the file format and the write discipline: `state::places`, `state::starts`,
`state::declared` and `state::boxes`, each a function given the home. The files and locks at the
top of the home (`config.json`, `repos.json`, `identities.json`, the single-owner files, `locks/`)
are `state::home`'s, and the two grants files `state::access`'s: `OWNED` below is the list. Before them the same `join("places")` was spelled in fourteen
files, so a rename, a new file beside the records or a change of format had fourteen places to be
missed in, and nothing said which one was the owner.

WHAT IT REFUSES. A `.join` of any name in `OWNED` (`.join("boxes")`, `.join("config.json")`),
or a join whose path starts with one of them (`.join("boxes/web-main/inbox")`), in any Rust file under `src/` outside
`src/state/`, tests in those files included: a test that builds the path by hand is a second copy of
the layout, which is what this exists to stop. The string may be on the line after `.join(`.

A JOIN THAT IS NOT THE SKEIN HOME'S. A test's fleet root is often `<home>/boxes`, the same spelling
for a different directory. Such a line says so with a `state-paths: <why>` comment on it or on the
line above, and the reason is the record; `testutil::fleet_root_beside` is the one helper for it.

WHAT IT DOES NOT. `tests/` is not read: an integration test is the outside observer of the volume's
layout, and building a fixture through the function under test would make the layout untestable. A
join that only ends in one of the names (`dir.join("home/places")`, a staged volume's own home) is
not one of these directories under this skein's home, and the shell scripts that write a box's state
are not Rust.

Usage:
    python3 tools/state-paths-check.py              # non-zero, and every join that should be a call
    python3 tools/state-paths-check.py --self-test  # the sabotage it must refuse, run in memory;
                                                    # the plain run runs it first too
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# Each name `src/state/` owns under the home, and the module that owns it.
OWNED = {
    "places": "places",
    "starts": "starts",
    "declared": "declared",
    "boxes": "boxes",
    "git-grants.json": "access",
    "git-pair-grants.json": "access",
    **{
        name: "home"
        for name in (
            "config.json", ".config.lock", "repos.json", ".repos.lock", "identities.json",
            "connections.json", "tracking-revocations", "versions.json", "ci.json",
            "browsers.json", "substrate.json", "queue-refs.json", "github-app-reads.json",
            "disk-announced.json", "usage.json", "usage-digests.json", "update.log",
            "update.done", "update.run", "first-tasks", "fleet-kit", "moves", ".skein-unsealed",
            ".skein-import-files", "locks", "private", "warden", "rules", "repo-folders",
            "memory-history", "gitgate", "gitconfig", "substrate", "jobs", "outbox", "repos",
            "asks", "launch", "server.log", "server-started.json",
        )
    },
}
MARK = re.compile(r"//.*state-paths:\s*\S")
OWNER = "src/state/"
JOIN = re.compile(r'\.join\(\s*"(%s)(?:/[^"]*)?"\s*,?\s*\)' % "|".join(map(re.escape, OWNED)))


def findings(path, text):
    """`(path, line, the directory)` for every join `path` may not spell."""
    if not path.startswith("src/") or not path.endswith(".rs") or path.startswith(OWNER):
        return []
    lines = text.split("\n")
    out = []
    for m in JOIN.finditer(text):
        n = text.count("\n", 0, m.start()) + 1
        if MARK.search(lines[n - 1]) or (n > 1 and MARK.search(lines[n - 2])):
            continue
        out.append((path, n, m.group(1)))
    return out


def tree():
    for base, dirs, files in os.walk(os.path.join(ROOT, "src")):
        dirs.sort()
        for f in sorted(files):
            full = os.path.join(base, f)
            rel = os.path.relpath(full, ROOT).replace(os.sep, "/")
            if rel.endswith(".rs"):
                with open(full, encoding="utf-8") as fh:
                    yield rel, fh.read()


def self_test():
    """The sabotage, in memory: each spelling this gate exists for is refused, and each thing it
    leaves alone is left alone. Exits non-zero naming the case that was judged wrong."""
    refused = [
        ("src/fleet/start.rs", 'let d = skein_home().join("starts");'),
        ("src/place/record.rs", 'home.join(\n        "places",\n    )'),
        ("src/volume.rs", 'home.join("declared/web-main")'),
        ("src/bin/skein.rs", 'home.join( "places" )'),
        ("src/tracking.rs", 'skein_home().join("boxes").join(name)'),
        ("src/inbox.rs", 'home.join("boxes/web-main/inbox")'),
        ("src/board.rs", 'home.join("boxes") // state-paths:'),
        ("src/config.rs", 'skein_home().join("config.json")'),
        ("src/mailbox.rs", 'skein_home()\n        .join("locks")\n        .join("inbox")'),
        ("src/gitgate/decide.rs", 'skein_home().join("git-pair-grants.json")'),
    ]
    allowed = [
        ("src/state/places.rs", 'home.join("places")'),
        ("tests/fleet_move.rs", 'home.join("starts")'),
        ("src/fleet/versions.rs", 'dir.join("home/places")'),
        ("src/board.rs", 'let says = "places";'),
        ("src/fleet/disk.rs", 'home.join("placesx")'),
        ("src/config.rs", 'home.join("configxjson")'),
        ("src/board.rs", 'home.join("boxes") // state-paths: the fleet root, not the home'),
        ("src/board.rs", '// state-paths: the fleet root\nlet root = home.join("boxes");'),
    ]
    wrong = []
    for path, text in refused:
        if not findings(path, text):
            wrong.append(f"not refused: {path}: {text!r}")
    for path, text in allowed:
        if findings(path, text):
            wrong.append(f"refused: {path}: {text!r}")
    for w in wrong:
        print(f"state-paths-check --self-test: {w}", file=sys.stderr)
    if wrong:
        return 1
    print(f"state-paths-check --self-test: {len(refused)} refused, {len(allowed)} left alone, as meant")
    return 0


def main():
    # The sabotage runs first, every time, so a gate whose pattern stopped matching fails here
    # rather than passing a tree it can no longer read.
    bad = self_test()
    if bad or sys.argv[1:] == ["--self-test"]:
        return bad
    found = [f for path, text in tree() for f in findings(path, text)]
    for path, line, owned in found:
        print(
            f"{path}:{line}: `{owned}` under the skein home is `state::{OWNED[owned]}`'s; call "
            f"it rather than joining the name here",
            file=sys.stderr,
        )
    if found:
        print(
            f"\nstate-paths-check: {len(found)} join(s) of a path `src/state/` owns. The rule: "
            "each name in `OWNED` is reached through the `state::` module it names, given the "
            "home, and a join that is not the home's says so with a `state-paths: <why>` comment.",
            file=sys.stderr,
        )
        return 1
    print(
        f"state-paths-check: {len(OWNED)} names under the skein home are joined only in src/state/"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""The placement records, the start records and the declared state are reached only through
`src/state/` (SKEIN-1974).

`places/`, `starts/` and `declared/` under the skein home each have one module that owns the path,
the file format and the write discipline: `state::places`, `state::starts` and `state::declared`,
each a function given the home. Before them the same `join("places")` was spelled in fourteen
files, so a rename, a new file beside the records or a change of format had fourteen places to be
missed in, and nothing said which one was the owner.

WHAT IT REFUSES. A `.join("places")`, `.join("starts")` or `.join("declared")`, or a join whose path
starts with one of them (`.join("declared/web-main")`), in any Rust file under `src/` outside
`src/state/`, tests in those files included: a test that builds the path by hand is a second copy of
the layout, which is what this exists to stop. The string may be on the line after `.join(`.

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
OWNED = ("places", "starts", "declared")
OWNER = "src/state/"
JOIN = re.compile(r'\.join\(\s*"(%s)(?:/[^"]*)?"\s*,?\s*\)' % "|".join(OWNED))


def findings(path, text):
    """`(path, line, the directory)` for every join `path` may not spell."""
    if not path.startswith("src/") or not path.endswith(".rs") or path.startswith(OWNER):
        return []
    return [
        (path, text.count("\n", 0, m.start()) + 1, m.group(1))
        for m in JOIN.finditer(text)
    ]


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
    ]
    allowed = [
        ("src/state/places.rs", 'home.join("places")'),
        ("tests/fleet_move.rs", 'home.join("starts")'),
        ("src/fleet/versions.rs", 'dir.join("home/places")'),
        ("src/board.rs", 'let says = "places";'),
        ("src/fleet/disk.rs", 'home.join("placesx")'),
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
            f"{path}:{line}: `{owned}/` under the skein home is `state::{owned}`'s; call it "
            f"rather than joining the name here",
            file=sys.stderr,
        )
    if found:
        print(
            f"\nstate-paths-check: {len(found)} join(s) of a path `src/state/` owns. The rule: "
            "places/, starts/ and declared/ are reached through `state::places`, `state::starts` "
            "and `state::declared`, each given the home (SKEIN-1974).",
            file=sys.stderr,
        )
        return 1
    print(
        "state-paths-check: places/, starts/ and declared/ are joined only in src/state/ "
        f"({', '.join(OWNED)})"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())

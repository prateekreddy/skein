#!/usr/bin/env python3
"""A retired environment variable stays unread (SKEIN-1957).

The single-repo route was configured by environment variables, and they outlived it: for months
`.env.example` documented five of them under "legacy", one of which nothing read at all, and two of
which were still read by code that served the managed route — `$SKEIN_REPO` moved the working
directory of every tool skein ran, `$SKEIN_AGENT` overrode the runtime of every new box — with
nothing setting either. A variable that is cut comes back the easy way: someone reads it again "as a
fallback", and the dead configuration is live once more with no document saying so.

A READ is what this looks for — `env::var`/`var_os`/`env!`/`option_env!` in Rust,
`$NAME`/`${NAME`/`printenv NAME` in shell (and in the shell Rust carries in its strings),
`environ`/`getenv` in Python, `process.env` in JS/TS. Setting one is allowed: a test that sets
`$SKEIN_REGISTRY` to prove it is ignored is the proof this asks for. Comments are blanked first, so a
sentence explaining what a retired variable used to do is history, not a read.

    python3 tools/retired-env-check.py
"""

import os, re, sys, tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rustcut  # noqa: E402 — the one cutter every gate shares, self-checked at import

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


class Blind(Exception):
    """The check cannot see what it is supposed to judge: neither a finding nor a pass."""


# Each name carries why it went. A name that comes back needs that reason argued with, here.
RETIRED = {
    "SKEIN_REGISTRY": "named the single-repo `sandboxes.json`; the repo list is the only place a store is named (SKEIN-1950)",
    "SKEIN_SHARED": "the same registry, by its directory (SKEIN-1950)",
    "SKEIN_KIT": "the single-repo route's kit; nothing has read it since that route went (SKEIN-1957)",
    "SKEIN_REPO": "moved the working directory of every tool skein ran, for a repo skein did not manage; every caller names its paths (SKEIN-1957)",
    "SKEIN_AGENT": "a fleet-wide runtime override nothing set; a box's runtime is picked per box, or the one default (SKEIN-1957)",
}

# Where code runs from. `cockpit/` and `tools/` are left out: a gate or a build script naming a
# retired variable is not skein reading it, and this file is one of them.
RETIRED_DIRS = ["src", "tests", "warden"]
RETIRED_SUFFIXES = (".rs", ".sh", ".py", ".js", ".mjs", ".ts", ".tsx")


def retired_reads_in(text, suffix, names=RETIRED):
    """`(line, name, spelling)` for every read of a retired name in one file's text."""
    if suffix == ".rs":
        text = rustcut.blanked(text)
    else:
        # A line that is wholly a comment, in the languages that are not Rust. A trailing comment is
        # left in: a read before it is a read, and a mention after it is rare enough to be argued.
        text = "\n".join(
            "" if ln.lstrip().startswith(("#", "//", "*", "/*")) and not ln.lstrip().startswith("#!") else ln
            for ln in text.split("\n")
        )
    found = []
    for name in names:
        if name not in text:
            continue
        n = re.escape(name)
        spellings = [
            rf'\b(?:var|var_os|env!|option_env!)\s*\(\s*"{n}"',
            rf"\${{?{n}\b",
            rf"\bprintenv\s+{n}\b",
            rf"""\b(?:getenv|environ\.get|environ\s*\[)\s*\(?\s*["']{n}["']""",
            rf"""\benv\s*(?:\.\s*{n}\b|\[\s*["']{n}["'])""",
        ]
        for pat in spellings:
            for m in re.finditer(pat, text):
                found.append((text.count("\n", 0, m.start()) + 1, name, m.group(0)))
    return sorted(set(found))


def retired_findings(root=ROOT, names=RETIRED):
    """Every read of a retired name under `RETIRED_DIRS`, as `path:line: $NAME (spelling)`."""
    out = []
    looked = 0
    for top in RETIRED_DIRS:
        for dirpath, dirnames, filenames in os.walk(os.path.join(root, top)):
            dirnames[:] = sorted(d for d in dirnames if d not in ("node_modules", ".git", "target"))
            for f in sorted(filenames):
                suffix = os.path.splitext(f)[1]
                if suffix not in RETIRED_SUFFIXES:
                    continue
                path = os.path.join(dirpath, f)
                looked += 1
                text = open(path, encoding="utf-8", errors="replace").read()
                for line, name, spelling in retired_reads_in(text, suffix, names):
                    out.append(f"{os.path.relpath(path, root)}:{line}: ${name} ({spelling})")
    if looked == 0:
        raise Blind(f"no source files under {RETIRED_DIRS} in {root}")
    return out, looked


# Each spelling above must be seen, and each shape that is not a read must not. The names are made
# up, so the self-check cannot be satisfied by the tree happening to read nothing.
SELF_CHECK_RETIRED_TREE = {
    "src/a.rs": 'fn f() { let _ = std::env::var("OLD_ONE"); }\n'
                '// $OLD_ONE in a comment is history\n'
                'fn g() { std::env::set_var("OLD_ONE", "x"); }\n',
    "src/b.rs": 'fn f() -> &str { "OLD_ONE=1 bash -c \'echo ${OLD_ONE}\'" }\n',
    "src/c.sh": '# $OLD_ONE explained\nx="$(printenv OLD_ONE)"\n',
    "src/d.py": 'import os\nx = os.environ.get("OLD_ONE")\n',
    "src/e.mjs": 'const x = process.env.OLD_ONE;\n',
    "src/f.rs": 'fn f() { let _ = std::env::var("OLD_ONE_STILL_LIVE"); }\n',
}
# (file, line) pairs, for files that exist only in the self-check's temp directory.
SELF_CHECK_RETIRED_EXPECT = {("src/a.rs", 1), ("src/b.rs", 1), ("src/c.sh", 2), ("src/d.py", 2), ("src/e.mjs", 1)}


def self_check():
    with tempfile.TemporaryDirectory(prefix="retired-env-self-check-") as root:
        for rel, body in SELF_CHECK_RETIRED_TREE.items():
            path = os.path.join(root, rel)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w", encoding="utf-8") as f:
                f.write(body)
        got, _ = retired_findings(root, {"OLD_ONE": "self-check"})
    where = set()
    for g in got:
        path, line = g.split(": ")[0].rsplit(":", 1)
        where.add((path, int(line)))
    return [
        f"self-check: a read of a retired name in {path}, line {line}, was not seen"
        for path, line in sorted(SELF_CHECK_RETIRED_EXPECT - where)
    ] + [
        f"self-check: {path}, line {line}, was called a read and is not one"
        for path, line in sorted(where - SELF_CHECK_RETIRED_EXPECT)
    ]


def main():
    problems = self_check()
    found, looked = retired_findings()
    for r in found:
        name = r.split("$", 1)[1].split(" ", 1)[0]
        problems.append(
            f"{r} reads a retired variable\n"
            f"    {name} is retired — {RETIRED[name]}. Do not read it again; if it must come back, "
            f"take it out of RETIRED in tools/retired-env-check.py with the reason."
        )
    for p in problems:
        print(f"retired-env-check: {p}")
    if problems:
        return 1
    print(
        f"no retired variable is read ({len(RETIRED)} retired, {looked} source files under "
        f"{', '.join(RETIRED_DIRS)} looked at)"
    )
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Blind as blind:
        print(f"retired-env-check: REFUSING TO RUN — {blind}", file=sys.stderr)
        sys.exit(2)

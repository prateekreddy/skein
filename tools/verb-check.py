#!/usr/bin/env python3
"""Every command skein tells somebody to run is a command skein has.

A backticked `skein <verb>` anywhere under `src/`, in `cockpit/src` or in `bootstrap.sh` is somebody being told what to type: a fault's
fix, a refusal, an error, or a comment a contributor follows. For three faults that line was
`skein restart <box>` while `skein restart` was not a verb, and the CLI answered
`unknown command "restart" (try: skein help)`. A line that does not run reads as skein being broken
a second time, and the next line it prints is not believed either.

WHY THIS IS A GATE AND NOT A TEST. It was a test in `tests/`, which read the source. The faults
`health` builds are now run instead, by
`health::report::tests::every_fault_names_only_listed_commands_and_says_what_leaving_it_costs`,
which builds each one and checks its words against `skein help`. What that cannot reach is the
rest: about ninety other places, refusals and errors deep in a fleet start or a resize that need a
fleet to arise, and the comments that cite a verb. That is a property of the text in the
repository, which is what the gates in `tools/` hold (CONTRIBUTING.md, "Comments and tests").

The verbs are read from the CLI's dispatch in `src/bin/skein.rs`: a quoted lower-case word on a line
with a `=>`, before it. Crude on purpose, since a stricter parse of Rust would be a second thing to
keep in step with the first. Plus the verbs `main` answers before its dispatch, each read from its
constant while `main` still compares with it: `skein::scope::VERB` (SKEIN-1898),
`skein::fleet::boxstart::VERB`, `skein::fleet::boxrequest::VERB` and
`skein::fleet::boxcgroup::VERB` (SKEIN-1518), and `skein::apiauth::VERB`.

Usage:
    python3 tools/verb-check.py      # non-zero, and every line that names a verb skein lacks
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WORD = re.compile(r'"([a-z-]+)"')
TOLD = re.compile(r"`skein ([a-z-]+)")


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def verbs():
    cli = read("src/bin/skein.rs")
    found = set()
    for line in cli.splitlines():
        if "=>" in line:
            found.update(WORD.findall(line.split("=>", 1)[0]))
    for path, module in (
        ("src/scope.rs", "scope"),
        ("src/fleet/boxstart.rs", "fleet::boxstart"),
        ("src/fleet/boxrequest.rs", "fleet::boxrequest"),
        ("src/fleet/boxcgroup.rs", "fleet::boxcgroup"),
        ("src/apiauth.rs", "apiauth"),
    ):
        if f"== Some(skein::{module}::VERB)" in cli:
            m = re.search(r'^\s*pub const VERB: &str = "([a-z-]+)";', read(path), re.M)
            if m:
                found.add(m.group(1))
    return found


def told():
    for top, _, files in os.walk(os.path.join(ROOT, "src")):
        for name in sorted(files):
            yield from told_in(os.path.join(top, name))
    for top, _, files in os.walk(os.path.join(ROOT, "cockpit/src")):
        for name in sorted(files):
            yield from told_in(os.path.join(top, name))
    yield from told_in(os.path.join(ROOT, "bootstrap.sh"))


# The page's parts, the plugin and the shell scripts, less what is built from them.
BUILT = ("src/web/vendor/", "src/web/next.html")
SPEAKS = re.compile(r"(\.(rs|js|mjs|ts|sh|py)|/bin/[^./]+)$")
COMMENT = re.compile(r"\s*(//|\*|/\*)")


def told_in(path):
    rel = os.path.relpath(path, ROOT)
    if rel.startswith(BUILT) or not SPEAKS.search(rel):
        return
    # In JavaScript a bare backtick opens a string, whose first word may be "skein": only an escaped
    # one, or one in a comment, is a command's.
    script = rel.endswith((".js", ".mjs", ".ts"))
    with open(path, encoding="utf-8") as f:
        for n, line in enumerate(f, 1):
            for m in TOLD.finditer(line):
                if not script or COMMENT.match(line) or line[: m.start()].endswith("\\"):
                    yield m.group(1), f"{rel}:{n}"


def main():
    known = verbs()
    # The parse is what is most likely to break silently: a dispatch read as empty would make every
    # line below look wrong, and one read as nothing at all would make this pass by comparing
    # against nothing.
    missed = [v for v in ("start", "attach", "doctor", "ls", "restart", "stop") if v not in known]
    if missed:
        print(f"verb-check: the dispatch parse missed {missed}, so this proves nothing: {sorted(known)}")
        return 2
    lines = list(told())
    if len(lines) < 3:
        print("verb-check: no `skein <verb>` was found under src/ at all, so this proves nothing")
        return 2
    wrong = [f"{at} tells somebody to run `skein {verb}`" for verb, at in lines if verb not in known]
    if wrong:
        print(
            "skein tells somebody to run a command it does not have. Add the verb to the CLI's "
            "dispatch, or say something a person can actually type:\n  " + "\n  ".join(wrong)
        )
        return 1
    print(f"verb-check: {len(lines)} commands named, every one a verb the CLI has")
    return 0


if __name__ == "__main__":
    sys.exit(main())

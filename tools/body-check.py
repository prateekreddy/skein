#!/usr/bin/env python3
"""Two items whose safety is a property of what their body contains, not of what it computes.

Each rule names one item by its exact declaration, cuts its body out of the file (from the
declaration to the first `}` at column 0 after it), and says what the body may not contain, must
contain, or must contain before something else. A rule whose declaration is not found fails: an item
that moved or was renamed is a rule that checks nothing, not one that passed.

WHY THESE ARE GATES AND NOT TESTS.

  * `place::seam`, the execution seam a test installs to stand in for what a fleet-scope command
    runs. Nothing a box can set may select it: `~/.local/bin` is bound read-write into every box on a
    shared uid, and a seam that read an environment variable, a file or a config key would let a box
    change what a fleet-scope script resolves to (ISO-1). That is a rule about every way of asking
    the world, including ones nobody has written yet, so a test that sets one variable and watches it
    be ignored would pass beside the next one. And a release build has no seam to select: the
    module that replaces it answers `None` and holds nothing, which `cargo test`, a debug build,
    cannot run. That the seam stands in when installed is a test,
    `place::tests::the_seam_stands_in_for_what_a_fleet_scope_command_would_have_run`.
  * `util::write_atomic` flushes the bytes before the rename, in `placed_by`, the write it makes. A crash after a rename whose data is
    still in the page cache leaves the file present and zero-length on ext4, and every caller parses
    JSON. Running the function cannot show a flush; only a crash could. The directory flush after
    the rename does not count, so the order is checked, not the presence. That a failed write leaves
    no temporary behind is a test,
    `util::tests::a_failed_atomic_write_leaves_no_temp_behind`.

Usage:
    python3 tools/body-check.py      # non-zero, and each rule the tree breaks
"""
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# Every spelling this codebase uses for asking the world what to do.
REACHES = [
    "std::env::var",
    "env::var",
    "var_os",
    "read_to_string",
    "File::open",
    "load_config",
    "fleet_sandbox()",
    "PATH",
]

# (file, the item's exact declaration, why, [(kind, text, before)]), where kind is `none` (the body
# holds no `text`), `has` (it holds `text`), or `before` (it holds `text` ahead of `before`).
RULES = [
    (
        "src/place/mod.rs",
        "#[cfg(debug_assertions)]\npub mod seam {",
        "the execution seam would be selectable from outside this process, and a box writes into "
        "`~/.local/bin` on a shared uid (ISO-1)",
        [("none", reach, None) for reach in REACHES],
    ),
    (
        "src/place/mod.rs",
        "#[cfg(not(debug_assertions))]\npub mod seam {",
        "a release build would carry a seam that can hold a substitution",
        [("none", "static", None), ("none", "Mutex", None), ("has", "None", None)],
    ),
    (
        "src/util.rs",
        "fn placed_by(",
        "a crash after the rename would leave a zero-length file, which every caller reads as "
        "unparseable",
        [("before", "sync_all()", "fs::rename")],
    ),
]


def body(text, declaration):
    at = text.find(declaration)
    if at < 0:
        return None
    end = text.find("\n}\n", at)
    return text[at:] if end < 0 else text[at:end]


def check(rules, read):
    """Every broken rule as a line; a rule whose item is gone is one of them."""
    wrong = []
    for path, declaration, why, asks in rules:
        found = body(read(path), declaration)
        head = declaration.replace("\n", " ")
        if found is None:
            wrong.append(f"{path}: no `{head}`, so this rule checks nothing; follow the item")
            continue
        for kind, text, before in asks:
            if kind == "none" and text in found:
                wrong.append(f"{path}: `{head}` holds `{text}`: {why}")
            elif kind == "has" and text not in found:
                wrong.append(f"{path}: `{head}` does not hold `{text}`: {why}")
            elif kind == "before":
                cut = found.find(before)
                if cut < 0:
                    wrong.append(f"{path}: `{head}` no longer has `{before}`; re-read this rule")
                elif text not in found[:cut]:
                    wrong.append(f"{path}: `{head}` has no `{text}` before `{before}`: {why}")
    return wrong


def read_from(root):
    def read(path):
        with open(os.path.join(root, path), encoding="utf-8") as f:
            return f.read()

    return read


# Run on every invocation: a rule of this shape fails by finding nothing and being believed.
SELF_CHECK = {
    "ok.rs": "pub(crate) fn write_atomic() {\n    f.sync_all()?;\n    fs::rename(a, b)?;\n}\n",
    "late.rs": "pub(crate) fn write_atomic() {\n    fs::rename(a, b)?;\n    d.sync_all();\n}\n",
}


def self_check():
    rule = lambda f: [(f, "pub(crate) fn write_atomic(", "why", [("before", "sync_all()", "fs::rename")])]
    read = SELF_CHECK.__getitem__
    if check(rule("ok.rs"), read) or len(check(rule("late.rs"), read)) != 1:
        sys.exit("body-check: the self-check failed, so this reader is broken")


def main():
    self_check()
    wrong = check(RULES, read_from(ROOT))
    for line in wrong:
        print(line)
    if wrong:
        print(f"body-check: {len(wrong)} rule(s) broken", file=sys.stderr)
        return 1
    print(f"body-check: {len(RULES)} item(s), each holding what it must")
    return 0


if __name__ == "__main__":
    sys.exit(main())

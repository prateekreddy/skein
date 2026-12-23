#!/usr/bin/env python3
"""Every `sudo` the launcher runs passes `-n`, so a sudo that wants a password refuses at once.

`src/box-session.sh` runs at fleet scope with nobody at a terminal. A `sudo` without `-n`, on a
machine whose sudo wants a password, blocks on a prompt nobody is watching and the box never starts
(SKEIN-555).

WHY THIS IS A GATE AND NOT A TEST. Most of the launcher's `sudo` calls are in branches a test
cannot reach without a real fleet, and the rule is about every call, including the next one an edit
adds. What a call does when it runs is tested: `tests/fleet_launch/sudo.rs` runs
the cgroup work the launcher hands to `skein box-cgroup` against a stub `sudo` that blocks where a
password prompt would, and watches it not wait.

WHAT IS A CALL. `grep sudo` is the fragile check CONTRIBUTING.md calls worse than none: most of the
launcher's `sudo`s are prose about the shim and the sandbox's own sudo, some are inside heredocs the
shim prints to a person (`sudo apt-get install <package>` is advice, not a command this script
runs), and some are `sudo` as a word (`command -v sudo`, `"$root/bin/sudo"`). So heredoc bodies are
skipped whole, whole-line and trailing comments are cut with quoting respected (the launcher writes
shell inside single quotes, and a `#` there is text), and an occurrence counts only where `sudo`
stands in command position: at the start of a line, or after an operator or keyword that begins a
command. Sudo's own options are the words after it that start with `-`; `-n` after the first word
that does not is an argument to the command sudo runs.

Usage:
    python3 tools/sudo-check.py      # non-zero, and every sudo call that could wait for a password
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LAUNCHER = "src/box-session.sh"
OPENS_A_COMMAND = ";&|()"
KEYWORDS = {"if", "then", "else", "elif", "do", "while", "until", "!"}


def code_before_comment(line):
    single = double = False
    for j, ch in enumerate(line):
        if ch == "'" and not double:
            single = not single
        elif ch == '"' and not single:
            double = not double
        elif ch == "#" and not single and not double and (j == 0 or line[j - 1] in " \t"):
            return line[:j]
    return line


def heredoc_terminator(code):
    at = code.find("<<")
    if at < 0:
        return None
    rest = code[at + 2 :].lstrip("-").lstrip()
    rest = rest[1:] if rest[:1] in ("'", '"') else rest
    m = re.match(r"[A-Za-z_][A-Za-z0-9_]*", rest)
    return m.group(0) if m else None


def sudo_positions(code):
    for m in re.finditer("sudo", code):
        at = m.start()
        if code[at + 4 : at + 5] not in (" ", "\t"):
            continue
        before = code[:at].rstrip()
        if not before or before[-1] in OPENS_A_COMMAND:
            yield at
        elif re.split(r"[ \t]", before)[-1] in KEYWORDS:
            yield at


def calls(script):
    """`(line number, the command from `sudo` on)` for every sudo the script runs."""
    out, here = [], None
    for n, raw in enumerate(script.splitlines(), 1):
        if here is not None:
            if raw.strip() == here:
                here = None
            continue
        if raw.lstrip().startswith("#"):
            continue
        code = code_before_comment(raw)
        out.extend((n, code[at:].rstrip()) for at in sudo_positions(code))
        here = heredoc_terminator(code)
    return out


def own_options(call):
    opts = []
    for w in call.split()[1:]:
        if not w.startswith("-"):
            break
        opts.append(w)
    return opts


def main():
    with open(os.path.join(ROOT, LAUNCHER), encoding="utf-8") as f:
        found = calls(f.read())
    # Non-vacuity: since SKEIN-1518 the launcher runs no sudo of its own (its cgroup writes are
    # `skein box-cgroup`'s), so finding none is the expected answer, and what proves the reader is
    # not broken is that it still finds the calls in a launcher-shaped sample, and none in prose.
    sample = "# sudo mkdir in a comment\nif sudo mkdir -p \"$d\"; then :; fi\nx || sudo -n sh -c 'echo # x'\n"
    if [c for _, c in calls(sample)] != ['sudo mkdir -p "$d"; then :; fi', "sudo -n sh -c 'echo # x'"]:
        sys.exit(f"sudo-check: the reader no longer finds the sudo calls in a sample: {calls(sample)}")
    wrong = [
        f"{LAUNCHER}:{n}: sudo without -n, which waits for a password nobody can type: {call}"
        for n, call in found
        if not {"-n", "--non-interactive"} & set(own_options(call))
    ]
    for line in wrong:
        print(line)
    if wrong:
        print(f"sudo-check: {len(wrong)} sudo call(s) could wait for a password", file=sys.stderr)
        return 1
    print(f"sudo-check: {len(found)} sudo calls in {LAUNCHER}, each with -n")
    return 0


if __name__ == "__main__":
    sys.exit(main())

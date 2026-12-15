#!/usr/bin/env python3
"""The cockpit's door is written once, in src/door.sh, and no process is ended by a pattern.

`src/door.sh` starts the cockpit's supervisor, finds and reloads its doorway, and stops it. skein
runs it two ways: `fleet::start_server`, `door_pid`, `reload_server` and `stop_server` embed it with
`include_str!`, and `bootstrap.sh`'s `start-door.sh`, which runs before any skein binary exists,
carries a copy of it between the `# >>> door.sh` and `# <<< door.sh` marker lines. When the loop and
the reload were typed a second time beside it, the two ways into a cockpit picked different
processes (SKEIN-1199, SKEIN-1202).

WHY THIS IS A GATE AND NOT A TEST. Each rule is about what the repository does NOT contain: a
second copy, a signal sent from somewhere else, a `pkill` anywhere. No test can run a line nobody
has written yet. What the door does when it runs is tested: `fleet::server`'s tests run door.sh's
stop and reload, `fleet::install`'s run a first install and the `start-door.sh` it leaves, and
`tests/fleet_move.rs` runs a real doorway.

THE RULES, over every line that is not a comment (`#` or `//` first) of `bootstrap.sh` and of every
`.rs`, `.sh` and `.py` file under `src/`, `warden/src/` and `tools/`, other than `src/door.sh`,
bootstrap.sh's copy of it, and this file:

  * bootstrap.sh carries exactly one copy of src/door.sh, and it is byte for byte the file;
  * no line runs a doorway with `python3`, or carries the supervisor loop's back-off
    (`-lt 5 ] && sleep 2`): call `skein_door_start`;
  * no line sends `kill -USR1`: call `skein_door_reload`;
  * no line runs `pkill` or `pgrep`, which find a process by a pattern over its name or command
    line and so also find a box's process that mentions the same path. A pid skein recorded, or
    the group it made (`util::end_group`, `skein_door_stop`), is how skein ends a process. The one
    exception is `PATTERN_KILL_ALLOWED`: `warden_client::Act::Untunnel`'s line, which ends an `ssh`
    the person started themselves and so has no pid skein could know, anchored at the command's
    first word; and `machine/tunnel.rs`, whose test runs that line.

Usage:
    python3 tools/door-check.py      # non-zero, and every line that breaks a rule
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BEGIN = "# >>> door.sh"
END = "# <<< door.sh\n"
SELF = "tools/door-check.py"
PATTERN_KILL_ALLOWED = ("src/warden_client.rs", "src/machine/tunnel.rs")


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def scanned():
    """`bootstrap.sh` and every script under the three trees, as paths relative to the root."""
    files = ["bootstrap.sh"]
    for top in ("src", "warden/src", "tools"):
        for d, _, names in os.walk(os.path.join(ROOT, top)):
            for n in names:
                if n.endswith((".rs", ".sh", ".py")):
                    files.append(os.path.relpath(os.path.join(d, n), ROOT))
    return sorted(f for f in files if f not in ("src/door.sh", SELF))


def code_lines(rel):
    """`(line number, line)` for each line of `rel` that is not a comment, door.sh's copy cut."""
    text = read(rel)
    b, e = text.find(BEGIN), text.find(END)
    skip = (text[:b].count("\n") + 1, text[:e].count("\n") + 1) if b >= 0 and e >= 0 else (0, -1)
    for n, line in enumerate(text.splitlines(), 1):
        if skip[0] <= n <= skip[1]:
            continue
        if line.lstrip().startswith(("#", "//")):
            continue
        yield n, line


def runs_a_doorway(line):
    words = line.split()
    return any(
        w.endswith("python3") and "doorway" in nxt.lower() for w, nxt in zip(words, words[1:])
    )


def main():
    wrong = []
    door = read("src/door.sh")
    boot = read("bootstrap.sh")
    if boot.count(BEGIN) != 1:
        wrong.append(f"bootstrap.sh: {boot.count(BEGIN)} copies of src/door.sh, where start-door.sh needs one")
    else:
        body = boot.index("\n", boot.index(BEGIN)) + 1
        end = boot.find(END, body)
        if end < 0:
            wrong.append("bootstrap.sh: start-door.sh opens its copy of src/door.sh and never closes it")
        elif boot[body:end] != door:
            wrong.append(
                "bootstrap.sh: start-door.sh's copy of src/door.sh differs from the file. Edit "
                "src/door.sh and paste it between the markers, whole."
            )

    files = scanned()
    # Non-vacuity: a walk that found little would pass everything.
    if len(files) <= 100:
        sys.exit(f"door-check: the walk found {len(files)} files, so it read the wrong tree")
    backoff = re.compile(r"-lt 5 \] && sleep 2")
    usr1 = re.compile(r"\bkill -USR1\b")
    pattern = re.compile(r"(?<![\w])(pkill|pgrep)(?![\w])")
    for rel in files:
        for n, line in code_lines(rel):
            if backoff.search(line) or runs_a_doorway(line):
                wrong.append(f"{rel}:{n}: the supervisor loop, outside src/door.sh — call skein_door_start")
            if usr1.search(line):
                wrong.append(f"{rel}:{n}: the doorway signalled outside src/door.sh — call skein_door_reload")
            if rel not in PATTERN_KILL_ALLOWED and pattern.search(line):
                wrong.append(
                    f"{rel}:{n}: a process found by a pattern over its command line — record its pid"
                )
    for line in wrong:
        print(line)
    if wrong:
        print(f"door-check: {len(wrong)} finding(s)", file=sys.stderr)
        return 1
    print(f"door-check: {len(files)} files, one door")
    return 0


if __name__ == "__main__":
    sys.exit(main())

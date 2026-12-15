#!/usr/bin/env python3
"""The three deadlines a box start depends on are in the one order that works:

    the kit's own bounds  <  PROVISION_BUDGET  <  the agent launch's setup wait

A start runs three clocks, and any pair inverted kills a start that was going to succeed. Both
inversions have happened. `PROVISION_BUDGET` was 300s while `skein-startup.sh` allowed itself 600
(240 waiting for the image's background `apt`, then 120 to install, 120 to update, 120 to install
again), so a box that started while apt was busy was killed at five minutes, by design. And the
setup wait was 600s against a budget of 900, worse than it looks because that wait OPENS FIRST:
`start_box_inner` starts the session and provisions last. Equal is not good enough.

WHAT IS READ, from where it is written. `PROVISION_BUDGET` and `SETUP_WAIT_MARGIN` from
`src/fleet/start.rs`, each a `Duration::from_secs(<n>)`; the setup wait is their sum, as
`setup_wait_secs` computes it. The kit's bounds from `src/kit/skein-startup.sh`, summed, which is
deliberately conservative (some are alternatives on one path): being generous costs a start that
takes longer to fail, being tight costs the bug above.

  * `timeout <n> …` and `_skein_bounded <n> …`: the number, written or named. A name is resolved
    from a plain `name=<n>` assignment in the script; `timeout "$sync_budget" bash …` names one
    because the same number is handed to the script it bounds.
  * `timeout -k <n> <bound>`: the kill-after is time the script may ALSO spend, so it is added.
  * `command -v timeout` asks whether the tool exists and bounds nothing: the one exemption.
  * `-lt <n>` on a line that names `waited`: the wait before apt is tried at all.
  * The shared package install (`src/package-install.sh`, carried between marker lines) is read the
    way it runs: `_skein_bounded`'s own body is `timeout "$@"` and is not read again, and a function
    the script defines and never calls bounds nothing it does.

A bound this cannot read is a REFUSAL (exit 2), not a zero: a silently unread bound is a bound that
is not checked, which is the whole failure this exists to end. So is a kit with no bound at all.

WHY A GATE AND NOT A TEST: the rule is about lines, a new `timeout` written into the kit, and the
script is read rather than run (running it is a box start).

Usage:
    python3 tools/provision-budget-check.py     # non-zero, and the three numbers, when out of order
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
START = "src/fleet/start.rs"
KIT = "src/kit/skein-startup.sh"


def refuse(why):
    print(f"provision-budget-check: {why}", file=sys.stderr)
    sys.exit(2)


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def secs(rust, name):
    m = re.search(r"const " + name + r": [\w:]*Duration = [\w:]*Duration::from_secs\((\d+)\);", rust)
    if not m:
        refuse(f"no `const {name}: Duration = Duration::from_secs(<n>)` in {START}")
    return int(m.group(1))


def bounds_in(script):
    """Every bound the script allows itself, summed; or the line it cannot read, as a refusal."""
    lines = script.splitlines()
    known = {}
    for line in lines:
        t = line.strip()
        if t.startswith("#"):
            continue
        name, eq, value = t.partition("=")
        if eq and name and re.fullmatch(r"\w+", name) and re.fullmatch(r"\d+", value.strip()):
            known[name] = int(value.strip())

    def called(function, at):
        return any(
            not other.strip().startswith("#") and other != at and function in other.split()
            for other in lines
        )

    allows, skipping = 0, False
    for line in lines:
        if line.strip().startswith("#"):
            continue
        if skipping:
            skipping = line != "}"
            continue
        if line.endswith("() {"):
            function = line[: -len("() {")]
            if re.fullmatch(r"\w+", function) and (function == "_skein_bounded" or not called(function, line)):
                skipping = True
                continue
        words = line.split()
        i = 0
        while i < len(words):
            word, previous = words[i], words[i - 1] if i else None
            i += 1
            if word not in ("timeout", "_skein_bounded"):
                continue
            if previous == "-v":
                continue
            if i < len(words) and words[i] == "-k":
                after = words[i + 1] if i + 1 < len(words) else None
                i += 2
                if after is None:
                    continue
                if not after.strip('"').isdigit():
                    refuse(f"`timeout -k {after}`: the kill-after cannot be read, so the total would "
                           f"be short by however long it is.\n  {line.strip()}")
                allows += int(after.strip('"'))
            if i >= len(words):
                continue
            raw = words[i]
            bare = raw.strip('"').lstrip("$").strip("{}")
            if bare.isdigit():
                allows += int(bare)
            elif bare in known:
                allows += known[bare]
            else:
                refuse(f"`timeout {raw}` cannot be read, so it is not counted. Write the number, or "
                       f"set it as `name=<seconds>` in the script.\n  {line.strip()}")
        if "waited" in line and "-lt " in line:
            n = line.split("-lt ", 1)[1].split()
            if n and n[0].isdigit():
                allows += int(n[0])
    return allows


def check(rust, kit):
    """`[]` when the three are in order, else the one line that says they are not."""
    budget = secs(rust, "PROVISION_BUDGET")
    wait = budget + secs(rust, "SETUP_WAIT_MARGIN")
    script = bounds_in(kit)
    if script == 0:
        refuse(f"no bounded wait found in {KIT}, so this checks nothing: the shapes it reads "
               f"(`timeout <n>`, `-lt <n>`) must have changed")
    if script < budget < wait:
        return [], (script, budget, wait)
    return [
        f"the kit allows itself {script}s, provisioning is given {budget}s (PROVISION_BUDGET), and the "
        f"agent launch waits {wait}s (PROVISION_BUDGET + SETUP_WAIT_MARGIN) for the marker "
        f"provisioning writes. They have to increase in that order: whichever outer clock fires "
        f"first turns the inner one's answer into a failure on a healthy fleet."
    ], (script, budget, wait)


def main():
    wrong, (script, budget, wait) = check(read(START), read(KIT))
    for line in wrong:
        print(f"provision-budget-check: {line}")
    if wrong:
        return 1
    print(f"provision-budget-check: the kit allows itself {script}s < provisioning's {budget}s < "
          f"the setup wait's {wait}s")
    return 0


if __name__ == "__main__":
    sys.exit(main())

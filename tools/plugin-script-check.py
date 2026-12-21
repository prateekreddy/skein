#!/usr/bin/env python3
"""Every script skein's read-only plugin installs runs nothing out of the store, and every sibling it
runs beside itself is installed with it; and the kit runs those scripts only from the plugin.

The store is writable by every box of its repo, so a script run out of it is a script a sibling box
can rewrite and this box then executes (SKEIN-1144, SKEIN-1149). The plugin is bound read-only under
the fleet root's `.skein`. What the plugin installs is `src/probes.rs`'s two lists:
`plugin_probe_scripts()`, into every variant's `probe/`, and `start_helpers()`, into the turn-state
variant's only. The rules:

  1. **No code line names the store's `bin`.** In every listed script and in the kit
     (`src/kit/skein-startup.sh`), a line that is not a comment names neither `skein/bin` nor runs
     `bash "$store…`.
  2. **A sibling run beside itself is installed beside it.** Every `$here/<name>.sh` a script names
     is a script installed in the same directory: one of `plugin_probe_scripts()` for a script in
     that list, and one of either list for a start helper, which only the turn-state variant has.
  3. **The kit finds them in the plugin.** The kit names its helpers' directory on exactly one line,
     `skein_probe="$(cd "$(dirname "$0")" 2>/dev/null && pwd)/<turn-state plugin>/probe"`, with the
     variant's name read from `src/runtime.rs`, and every listed script the kit names is spelled
     `$skein_probe/<name>`. That the fleet runs the kit from `.skein` is the Rust test
     `every_start_helper_runs_from_the_read_only_plugin`'s to say.

WHY A GATE AND NOT A TEST: each is a rule about a line nobody has written yet, a store path or a
new sibling put into one of these scripts, and no run of the scripts as they stand can see it.

DERIVED, AND REFUSES WHEN IT DERIVES NOTHING. Both lists, the constants they name and the files
those `include_str!`, are read from `src/probes.rs`; fewer than the scripts this was written
against, or no sibling found, is a refusal (exit 2), never a pass.

Usage:
    python3 tools/plugin-script-check.py      # non-zero, and each line that breaks a rule
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PROBES = "src/probes.rs"
RUNTIME = "src/runtime.rs"
KIT = "src/kit/skein-startup.sh"


def refuse(why):
    print(f"plugin-script-check: {why}", file=sys.stderr)
    sys.exit(2)


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def listed(probes, fn):
    """`[(name, src-relative path)]` for the `("name.sh", CONST)` rows of `fn <fn>()`."""
    m = re.search(r"\nfn " + fn + r"\(\)[^{]*\{(.*?)\n\}\n", probes, re.S)
    if not m:
        refuse(f"no `fn {fn}()` in {PROBES}")
    consts = dict(
        re.findall(r'const ([A-Z_]+): &str = include_str!\("([^"]+\.sh)"\);', probes)
    )
    rows = []
    for name, const in re.findall(r'\(\s*"([\w.-]+\.sh)",\s*([A-Z_]+),?\s*\)', m.group(1)):
        if const not in consts:
            refuse(f"{fn}() names {const}, which {PROBES} does not include_str! from a .sh file")
        rows.append((name, os.path.join("src", consts[const])))
    return rows


def code(line):
    """The line without its comment, or None when it is all comment."""
    if line.lstrip().startswith("#"):
        return None
    return line.split(" #")[0]


def check_script(rel, text, installed, out):
    """Rules 1 and 2 over one script; returns how many siblings it names."""
    siblings = 0
    for n, line in enumerate(text.splitlines(), 1):
        c = code(line)
        if c is None:
            continue
        if "skein/bin" in c or 'bash "$store' in c:
            out.append(f"{rel}:{n} runs something out of the store, which every box can write: {line.strip()}")
        for helper in re.findall(r"\$here/([\w.-]+\.sh)", c):
            siblings += 1
            if helper not in installed:
                out.append(f"{rel}:{n} runs {helper} beside itself, and the plugin does not install it there")
    return siblings


def findings():
    probes = read(PROBES)
    probe_scripts = listed(probes, "plugin_probe_scripts")
    start = listed(probes, "start_helpers")
    if len(probe_scripts) < 11 or len(start) < 4:
        refuse(f"read {len(probe_scripts)} plugin probe scripts and {len(start)} start helpers, "
               f"fewer than were written against, so the reading broke")
    probe_names = {n for n, _ in probe_scripts}
    every = probe_names | {n for n, _ in start}

    out, siblings = [], 0
    for scripts, installed in ((probe_scripts, probe_names), (start, every)):
        for name, rel in scripts:
            siblings += check_script(rel, read(rel), installed, out)
    if siblings < 3:
        refuse(f"found {siblings} `$here/<name>.sh` siblings; sandbox-bootstrap.sh alone runs three, "
               f"so the reading broke")

    m = re.search(r'pub\(crate\) const TURN_STATE_PLUGIN: &str = "([^"]+)";', read(RUNTIME))
    if not m:
        refuse(f"no TURN_STATE_PLUGIN in {RUNTIME}")
    want = f'skein_probe="$(cd "$(dirname "$0")" 2>/dev/null && pwd)/{m.group(1)}/probe"'
    kit = read(KIT)
    defined = [l for l in kit.splitlines() if l.startswith("skein_probe=")]
    if defined != [want]:
        out.append(f"{KIT} must name its helpers' directory on one line, `{want}`; it has {defined}")
    named = 0
    for n, line in enumerate(kit.splitlines(), 1):
        c = code(line)
        if c is None:
            continue
        if "skein/bin" in c or 'bash "$store' in c:
            out.append(f"{KIT}:{n} runs something out of the store, which every box can write: {line.strip()}")
        for at in re.finditer(r"[\w.-]+\.sh\b", c):
            if at.group(0) not in every:
                continue
            named += 1
            if not c[: at.start()].endswith("$skein_probe/"):
                out.append(f"{KIT}:{n} names {at.group(0)} other than as $skein_probe/{at.group(0)}: {line.strip()}")
    if named == 0:
        refuse(f"{KIT} names none of the plugin's scripts, so rule 3 checked nothing")
    return out, len(every), siblings, named


def main():
    wrong, scripts, siblings, named = findings()
    for line in wrong:
        print(f"plugin-script-check: {line}")
    if wrong:
        return 1
    print(f"plugin-script-check: {scripts} plugin scripts run nothing from the store and their "
          f"{siblings} siblings are installed; the kit names them {named} times, all from the plugin")
    return 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Every install command the docs show still runs against the tree that publishes it.

The install is the one command nothing can prompt for, because skein does not exist yet when a
person pastes it: download one file, hand it to `sbx` (docs/decisions/install-is-one-sandbox-command.md).
It is written by hand in `README.md`, and the person it fails has no skein and no way to debug it.
That record said so in as many words — "a change to the install that forgets to update those lines
is caught by no gate today" — and this is that gate (SKEIN-453). It does not run `sbx`; nothing in
CI can. It checks what can be checked without it.

WHAT IS READ. Every line of a fenced block in a tracked `*.md` outside the `upstream/` submodule,
and the comment header of the bootstrap itself, which shows the install too. A line is an install
command when, after any `NAME=value` assignments, it runs `sbx`, or runs `curl` on a
`raw.githubusercontent.com` URL. Backslash continuations are joined and every token keeps the line
it was written on, so a finding names the line a person would edit. Inline code spans in prose are
not read: they are fragments (`sbx exec … true`), not commands to paste.

WHAT FAILS, and where the right answer comes from. Nothing here is a literal of this file's own.

  * **The bootstrap's name and URL.** The bootstrap is the file `src/fleet/install.rs` compiles in
    as `BOOTSTRAP_SH` — its path is a published interface, and that `include_str!` is where the tree
    says which file it is. A fetch must be
    `https://raw.githubusercontent.com/<owner>/<repo>/HEAD/<that path>`, where `<owner>/<repo>` is
    the repository the bootstrap itself clones by default (its `url=` line): a fetch from one
    repository that builds another is not the install anybody published. `HEAD` because a branch
    name is a fact about one remote (SKEIN-461). The fetch must save it under the bootstrap's own
    name (`-o`), and every `< file` fed to a shell must be that name, so the two lines agree.
  * **What the bootstrap is told.** `sbx exec … env NAME=value … bash < bootstrap.sh` passes the
    bootstrap its inputs. Each NAME must be one the bootstrap READS — a `$NAME` or `${NAME` on a
    line that is not a comment. Rename `SKEIN_FLEET_MEMORY` there and every pasted install that
    still says the old name is a refusal for a reason its reader cannot see.
  * **What sbx is told.** Every verb, flag and `sbx`-bound environment variable must be listed in
    `docs/sbx-flags.toml`, and each entry says where its authority comes from, one of two ways:
      - `source = "<file>::<fn>"`: skein's own code passes this flag to sbx, and that function must
        still contain it as a string literal. This is the stronger kind, because it is what the
        warden runs on real hosts and what `skein doctor` prints, so the pasted line and the line
        skein would have run cannot drift apart. Drop `--kit` from `create_argv` and every README
        line still passing it fails here, naming the line and the flag.
      - `help = "<what was read, and when>"`: skein never runs this verb itself — `exec`, `stop`
        and `run -d` are host acts that the fleet cannot perform on itself — so the only authority
        is sbx's own usage, read on a named version. This is a pinned list and says so: it catches
        a typo or a flag nobody vetted, and it cannot catch sbx changing under it.
    Where sbx stops reading flags is a property of the verb and is checked too: after `create`'s
    agent, a flag is an argument to the agent's subcommand (SKEIN-456), and after `exec`'s
    sandbox everything is the command run inside it.
  * **Names that must agree with the code.** The sandbox `--name` and every sandbox operand must
    be the fleet name skein assumes when nobody configured one (`default_fleet_sandbox` in
    `src/state/settings.rs`); `create`'s agent must be the one `create_argv` passes; and `--kit` must
    end in the directory both writers of the fleet kit use — `state::home::fleet_kit` and the bootstrap's
    `fleet_kit=` line.
  * **The ledger itself.** An entry no command uses fails, as `docs/links.toml`'s do, so the list
    cannot outlive what it excuses. Reading zero install commands in `README.md` refuses rather than
    passes: that is a README this no longer knows how to read, not one with nothing to check.

Exit 0 when every command checks, 1 with each finding as `file:line: …`, 2 when something this
derives its answers from could not be read.
"""
import os
import re
import shlex
import subprocess
import sys
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LEDGER = "docs/sbx-flags.toml"
INSTALL_RS = "src/fleet/install.rs"
CONFIG_RS = "src/state/settings.rs"
KIT_RS = "src/state/home.rs"
RAW = "raw.githubusercontent.com"
ASSIGN = re.compile(r"^([A-Za-z_][A-Za-z0-9_]*)=(.*)$")


class Refused(Exception):
    """Something this derives its answers from could not be read: exit 2, never a pass."""


# ------------------------------------------------------------------------------------------------
# What the tree says
# ------------------------------------------------------------------------------------------------

def read(rel):
    try:
        with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
            return f.read()
    except OSError as exc:
        raise Refused(f"{rel} could not be read ({exc})")


def one(pattern, text, what, where):
    m = re.search(pattern, text, re.S | re.M)
    if not m:
        raise Refused(f"{where} no longer says {what} in a shape this reads; teach "
                      f"tools/install-check.py the new one rather than dropping the check")
    return m.group(1)


def fn_body(text, name):
    """The brace-matched body of `fn name`, or None. Strings are not parsed: a brace inside a string
    literal in these functions would mis-match, which the self-check below would not catch, so the
    functions this is pointed at are short and checked by eye."""
    m = re.search(r"\bfn\s+" + re.escape(name) + r"\b[^{]*\{", text)
    if not m:
        return None
    depth, i = 1, m.end()
    while i < len(text) and depth:
        depth += {"{": 1, "}": -1}.get(text[i], 0)
        i += 1
    return text[m.end():i - 1] if depth == 0 else None


def bootstrap_reads(text):
    """Every NAME the bootstrap expands on a line that is not a comment."""
    names = set()
    for line in text.splitlines():
        if line.lstrip().startswith("#"):
            continue
        names.update(re.findall(r"\$\{?([A-Za-z_][A-Za-z0-9_]*)", line))
    return names


def world_from_tree():
    install = read(INSTALL_RS)
    rel = one(r'const\s+BOOTSTRAP_SH\s*:\s*&str\s*=\s*include_str!\("([^"]+)"\)', install,
              "which file the bootstrap is (`const BOOTSTRAP_SH = include_str!(…)`)", INSTALL_RS)
    path = os.path.relpath(os.path.normpath(os.path.join(os.path.dirname(INSTALL_RS), rel)))
    boot = read(path)
    slug = one(r'^url="\$\{SKEIN_SOURCE_URL:-' + re.escape("https://github.com/")
               + r'([^/"]+/[^/"]+?)(?:\.git)?\}"',
               boot, "the repository it clones by default (`url=\"${SKEIN_SOURCE_URL:-…}\"`)", path)
    kit_boot = one(r'^fleet_kit="\$skein_home/([^"/]+)"', boot,
                   "where it writes the fleet kit (`fleet_kit=\"$skein_home/…\"`)", path)
    # `fleet::kit::fleet_kit_dir` asks `state::home::fleet_kit`, which owns the path (SKEIN-1975).
    kit_body = fn_body(read(KIT_RS), "fleet_kit")
    if kit_body is None:
        raise Refused(f"{KIT_RS} has no `fn fleet_kit` to read the kit's directory from")
    kit_rs = one(r'\.join\("([^"]+)"\)', kit_body, "the kit's directory (`.join(\"…\")`)",
                 f"{KIT_RS}::fleet_kit")
    fleet = one(r'fn\s+default_fleet_sandbox\(\)\s*->\s*String\s*\{\s*"([^"]+)"', read(CONFIG_RS),
                "the default fleet name (`fn default_fleet_sandbox`)", CONFIG_RS)
    try:
        with open(os.path.join(ROOT, LEDGER), "rb") as fh:
            ledger = tomllib.load(fh)
    except (OSError, tomllib.TOMLDecodeError) as exc:
        raise Refused(f"{LEDGER} could not be read ({exc})")
    return {
        "bootstrap": path, "bootstrap_text": boot, "reads": bootstrap_reads(boot), "slug": slug,
        "kits": {f"{path} (fleet_kit=)": kit_boot, f"{KIT_RS}::fleet_kit": kit_rs},
        "fleet": fleet, "ledger": ledger, "source": source_reader(),
    }


def source_reader():
    cache = {}

    def body(cite):
        if cite not in cache:
            path, _, fn = cite.partition("::")
            try:
                text = read(path)
            except Refused:
                text = ""
            cache[cite] = fn_body(text, fn) if fn else text or None
        return cache[cite]
    return body


# ------------------------------------------------------------------------------------------------
# Finding the commands
# ------------------------------------------------------------------------------------------------

def fenced_lines(text):
    """(line number, text) for every line inside a ``` or ~~~ fence."""
    out, fence = [], None
    for n, line in enumerate(text.splitlines(), 1):
        s = line.lstrip()
        if fence is None and (s.startswith("```") or s.startswith("~~~")):
            fence = s[:3]
        elif fence is not None and s.startswith(fence):
            fence = None
        elif fence is not None:
            out.append((n, line))
    return out


def header_lines(text):
    """The bootstrap's leading comment block, with the `#` taken off."""
    out = []
    for n, line in enumerate(text.splitlines(), 1):
        if n == 1 and line.startswith("#!"):
            continue
        if not line.startswith("#"):
            break
        out.append((n, line[1:]))
    return out


def commands(lines):
    """Join continuations and split into commands, each a list of (token, line). A line that does
    not tokenise is returned as an error rather than skipped."""
    cmds, errors, cur = [], [], []
    for n, line in lines:
        body = line.rstrip()
        cont = body.endswith("\\")
        if cont:
            body = body[:-1]
        try:
            toks = shlex.split(body, comments=True)
        except ValueError as exc:
            if re.search(r"\bsbx\b|" + re.escape(RAW), body):
                errors.append((n, f"does not tokenise as shell ({exc}), so it was not checked"))
            toks = []
        for t in toks:
            if t in ("&&", "||", ";", "|"):
                if cur:
                    cmds.append(cur)
                cur = []
            else:
                cur.append((t, n))
        if not cont and cur:
            cmds.append(cur)
            cur = []
    if cur:
        cmds.append(cur)
    return cmds, errors


def strip_env(cmd):
    i = 0
    while i < len(cmd) and ASSIGN.match(cmd[i][0]):
        i += 1
    return cmd[:i], cmd[i:]


def is_install(cmd):
    _, rest = strip_env(cmd)
    if not rest:
        return None
    if rest[0][0] == "sbx":
        return "sbx"
    if rest[0][0] == "curl" and any(RAW in t for t, _ in rest):
        return "curl"
    return None


# ------------------------------------------------------------------------------------------------
# Checking them
# ------------------------------------------------------------------------------------------------

def authority(world, entry):
    """None when the entry's authority holds, else why it does not."""
    if not isinstance(entry, dict) or ("source" in entry) == ("help" in entry):
        return "its entry needs exactly one of `source` or `help`"
    if "help" in entry:
        return None if str(entry["help"]).strip() else "its `help` is empty"
    return None


def source_holds(world, entry, literal):
    if "source" not in entry:
        return None
    body = world["source"](entry["source"])
    if body is None:
        return f"{entry['source']} is not there to read"
    if f'"{literal}"' not in body:
        return f"{entry['source']} no longer passes \"{literal}\" to sbx"
    return None


def check_flag_entry(world, verb, flag):
    entry = world["ledger"].get(verb, {}).get(flag)
    if entry is None:
        return None, f"`{flag}` is not a flag {LEDGER} lists for `sbx {verb}`"
    why = authority(world, entry) or source_holds(world, entry, flag)
    if why:
        return entry, f"`{flag}` on `sbx {verb}` is not vetted any more: {why}"
    return entry, None


def check_name(world, verb, tok, n, bad):
    if tok.startswith("<"):
        return
    if tok != world["fleet"]:
        bad.append((n, f"`sbx {verb}` names the sandbox `{tok}`, and the fleet skein assumes when "
                       f"nobody configured one is `{world['fleet']}` ({CONFIG_RS}::default_fleet_sandbox)"))


def check_sbx(world, cmd, used, bad):
    env, rest = strip_env(cmd)
    if len(rest) < 2:
        bad.append((rest[0][1], "`sbx` with no verb"))
        return
    verb, vline = rest[1]
    ledger = world["ledger"]
    if verb not in ledger or verb == "env":
        bad.append((vline, f"`sbx {verb}` is not a verb {LEDGER} lists"))
        return
    used.add((verb, None))
    for tok, n in env:
        name = ASSIGN.match(tok).group(1)
        entry = ledger.get("env", {}).get(name)
        used.add(("env", name))
        why = None
        if entry is None:
            why = f"`{name}` is not an sbx environment variable {LEDGER} lists"
        elif entry.get("verb") != verb:
            why = f"`{name}` is listed for `sbx {entry.get('verb')}`, not `sbx {verb}`"
        else:
            why = authority(world, entry) or source_holds(world, entry, name)
            why = why and f"`{name}` on `sbx {verb}` is not vetted any more: {why}"
        if why:
            bad.append((n, why))
    args, i, operands = rest[2:], 0, []
    while i < len(args):
        tok, n = args[i]
        if tok == "<":
            if i + 1 < len(args):
                check_redirect(world, args[i + 1], bad)
            i += 2
            continue
        if tok.startswith("-") and tok != "-":
            if verb == "create" and operands:
                bad.append((n, f"`{tok}` comes after `create`'s agent `{operands[0][0]}`, where sbx "
                               f"reads it as an argument to the agent rather than a flag to create"))
                i += 1
                continue
            flag, eq, val = tok.partition("=")
            entry, why = check_flag_entry(world, verb, flag)
            used.add((verb, flag))
            if why:
                bad.append((n, why))
            if entry is None:
                # Whether an unknown flag takes a value is unknowable, so everything after it is
                # unreadable: one finding naming the flag, not a cascade blaming its value.
                return
            value = None
            if entry is not None and entry.get("value") and not eq:
                if i + 1 >= len(args):
                    bad.append((n, f"`{flag}` takes a value and has none"))
                else:
                    value = args[i + 1]
                    i += 1
            elif eq:
                value = (val, n)
            if value is not None:
                check_value(world, verb, flag, value, bad)
            i += 1
            continue
        operands.append((tok, n))
        i += 1
        if verb == "exec":
            check_exec_command(world, args[i:], bad)
            break
    if verb == "create":
        check_agent(world, operands, vline, bad)
    elif verb in ("exec", "stop", "ports", "rm") and operands:
        check_name(world, verb, operands[0][0], operands[0][1], bad)


def check_value(world, verb, flag, value, bad):
    tok, n = value
    if flag == "--name":
        check_name(world, verb, tok, n, bad)
    if flag == "--kit":
        last = tok.rstrip("/").rsplit("/", 1)[-1]
        for where, kit in sorted(world["kits"].items()):
            if last != kit:
                bad.append((n, f"`--kit {tok}` names a directory `{last}`, and {where} writes the "
                               f"fleet kit to `{kit}`"))


def check_agent(world, operands, n, bad):
    entry = world["ledger"].get("create", {})
    agent = entry.get("agent") if isinstance(entry.get("agent"), dict) else None
    if not operands:
        bad.append((n, "`sbx create` names no agent"))
        return
    tok, an = operands[0]
    if agent is None:
        bad.append((an, f"{LEDGER} [create] has no `agent` entry to check `{tok}` against"))
        return
    if tok != agent.get("name"):
        bad.append((an, f"`sbx create`'s agent is `{tok}`, and {LEDGER} pins `{agent.get('name')}`"))
        return
    why = authority(world, agent) or source_holds(world, agent, tok)
    if why:
        bad.append((an, f"`sbx create`'s agent `{tok}` is not vetted any more: {why}"))


def check_exec_command(world, rest, bad):
    """`env NAME=value … bash < file` inside the sandbox: the names are the bootstrap's inputs."""
    toks = list(rest)
    if toks and toks[0][0] == "env":
        for tok, n in toks[1:]:
            m = ASSIGN.match(tok)
            if not m:
                break
            if m.group(1) not in world["reads"]:
                bad.append((n, f"`{m.group(1)}` is passed to {world['bootstrap']}, which no longer "
                               f"reads it, so the install ignores it"))
    for j, (tok, n) in enumerate(toks):
        if tok == "<" and j + 1 < len(toks):
            check_redirect(world, toks[j + 1], bad)


def check_redirect(world, target, bad):
    tok, n = target
    want = os.path.basename(world["bootstrap"])
    if os.path.basename(tok) != want:
        bad.append((n, f"feeds `{tok}` to a shell, and the bootstrap is `{want}` ({world['bootstrap']})"))


def check_curl(world, cmd, bad):
    _, rest = strip_env(cmd)
    want = os.path.basename(world["bootstrap"])
    out = None
    for j, (tok, n) in enumerate(rest):
        if RAW in tok:
            m = re.match(r"^https://" + re.escape(RAW) + r"/([^/]+/[^/]+)/([^/]+)/(.+)$", tok)
            if not m:
                bad.append((n, f"`{tok}` is not https://{RAW}/<owner>/<repo>/HEAD/<path>"))
                continue
            slug, ref, path = m.groups()
            if slug != world["slug"]:
                bad.append((n, f"fetches from `{slug}`, and {world['bootstrap']} clones "
                               f"`{world['slug']}` by default"))
            if ref != "HEAD":
                bad.append((n, f"fetches from the branch `{ref}` rather than `HEAD` (SKEIN-461)"))
            if path != world["bootstrap"]:
                bad.append((n, f"fetches `{path}`, and the bootstrap is `{world['bootstrap']}` "
                               f"({INSTALL_RS}::BOOTSTRAP_SH)"))
        if tok in ("-o", "--output") and j + 1 < len(rest):
            out = rest[j + 1]
        elif tok == "-O" or tok == "--remote-name":
            out = (want, n)
        elif tok.startswith("-") and not tok.startswith("--") and tok.endswith("o") and j + 1 < len(rest):
            out = rest[j + 1]  # `-fsSLo name`
    if out is None:
        bad.append((rest[0][1], f"fetches the bootstrap without saving it as `{want}` (`-o {want}`), "
                                f"so the line that runs it has nothing by that name"))
    elif os.path.basename(out[0]) != want:
        bad.append((out[1], f"saves the bootstrap as `{out[0]}`, and the line that runs it, and "
                            f"every message the bootstrap prints, call it `{want}`"))


def check(world, sources):
    """sources: [(file, [(line, text)])]. Returns (findings, counts per file, used ledger keys)."""
    bad, counts, used = [], {}, set()
    for rel, lines in sources:
        cmds, errors = commands(lines)
        here = [(n, msg) for n, msg in errors]
        for cmd in cmds:
            kind = is_install(cmd)
            if kind is None:
                continue
            counts.setdefault(rel, {"sbx": 0, "curl": 0, "create": 0, "exec": 0})
            counts[rel][kind] += 1
            _, rest = strip_env(cmd)
            if kind == "sbx" and len(rest) > 1 and rest[1][0] in ("create", "exec"):
                counts[rel][rest[1][0]] += 1
            if kind == "sbx":
                check_sbx(world, cmd, used, here)
            else:
                check_curl(world, cmd, here)
        bad.extend((rel, n, msg) for n, msg in here)
    return bad, counts, used


def stale(world, used):
    out = []
    for verb, table in sorted(world["ledger"].items()):
        if verb == "env":
            for name in sorted(table):
                if ("env", name) not in used:
                    out.append(f"[env] \"{name}\" is used by no install command; delete it")
            continue
        if (verb, None) not in used:
            out.append(f"[{verb}] is a verb no install command uses; delete it")
            continue
        for flag in sorted(table):
            if flag != "agent" and (verb, flag) not in used:
                out.append(f"[{verb}] \"{flag}\" is used by no install command; delete it")
    return out


# ------------------------------------------------------------------------------------------------
# Self-check: each case is a change this gate exists to catch
# ------------------------------------------------------------------------------------------------

def self_check():
    fns = {"src/c.rs::create_argv": '"--name" "-m" "--kit" "shell"', "src/c.rs::create_env": '"ROOT"'}
    world = {
        "bootstrap": "bootstrap.sh", "reads": {"MEM"}, "slug": "o/r", "fleet": "fl",
        "kits": {"a": "kit", "b": "kit"}, "source": lambda cite: fns.get(cite),
        "ledger": {
            "create": {"--name": {"value": True, "source": "src/c.rs::create_argv"},
                       "-m": {"value": True, "source": "src/c.rs::create_argv"},
                       "-p": {"value": True, "source": "src/c.rs::create_argv"},
                       "--kit": {"value": True, "source": "src/c.rs::create_argv"},
                       "agent": {"name": "shell", "source": "src/c.rs::create_argv"}},
            "exec": {"-i": {"value": False, "help": "sbx exec --help"}},
            "run": {"-d": {"value": False, "help": "sbx run --help"}},
            "stop": {},
            "env": {"ROOT": {"verb": "create", "source": "src/c.rs::create_env"}},
        },
    }
    good = [
        (1, "curl -fsSL https://" + RAW + "/o/r/HEAD/bootstrap.sh -o bootstrap.sh"),
        (2, "ROOT=1 \\"),
        (3, "  sbx create --name fl -m 2g --kit \"$HOME/x/kit\" shell \"$HOME/.s\""),
        (4, "sbx exec -i fl env MEM=2g bash < bootstrap.sh"),
        (5, "sbx stop fl"),
    ]
    bad, counts, used = check(world, [("R.md", good)])
    got = sorted((n, m) for _, n, m in bad)
    assert got == [], f"install-check self-check: a good block was refused: {got}"
    assert counts["R.md"] == {"sbx": 3, "curl": 1, "create": 1, "exec": 1}, counts
    # A ledger entry no command uses is reported, whether a flag or a whole verb.
    assert stale(world, used) == ["[create] \"-p\" is used by no install command; delete it",
                                  "[run] is a verb no install command uses; delete it"], stale(world, used)

    def finds(line, text, needle):
        b, _, _ = check(world, [("R.md", [(line, text)])])
        hits = [(n, m) for _, n, m in b if needle in m]
        assert hits and all(n == line for n, _ in hits), \
            f"install-check self-check: `{text}` should fail on line {line} with {needle!r}: {b}"

    finds(7, "sbx create --nmae fl shell /h", "`--nmae` is not a flag")           # a typo'd flag
    b, _, _ = check(world, [("R.md", [(7, "sbx create --cpuz 7 shell /h")])])
    assert len(b) == 1, f"install-check self-check: one typo'd flag is one finding, not {b}"
    finds(7, "sbx exec -i fl env MEMORY=2g bash < bootstrap.sh", "`MEMORY`")      # renamed input
    finds(7, "sbx exec -i fl bash < boot.sh", "feeds `boot.sh`")                  # wrong file fed
    finds(7, "curl -fsSL https://" + RAW + "/o/r/HEAD/install.sh -o bootstrap.sh", "fetches `install.sh`")
    finds(7, "curl -fsSL https://" + RAW + "/x/r/HEAD/bootstrap.sh -o bootstrap.sh", "fetches from `x/r`")
    finds(7, "curl -fsSL https://" + RAW + "/o/r/main/bootstrap.sh -o bootstrap.sh", "branch `main`")
    finds(7, "curl -fsSL https://" + RAW + "/o/r/HEAD/bootstrap.sh -o boot.sh", "saves the bootstrap as")
    finds(7, "curl -fsSL https://" + RAW + "/o/r/HEAD/bootstrap.sh", "without saving it")
    finds(7, "sbx create --name fl shell -m 2g /h", "comes after `create`'s agent")  # SKEIN-456
    finds(7, "sbx create --name other shell /h", "names the sandbox `other`")
    finds(7, "sbx create --name fl --kit /h/kits shell /h", "`kits`")
    finds(7, "sbx create --name fl docker /h", "agent is `docker`")
    finds(7, "sbx stop other", "names the sandbox `other`")
    finds(7, "sbx destroy fl", "not a verb")
    finds(7, "OTHER=1 sbx create --name fl shell /h", "`OTHER` is not an sbx environment")
    finds(7, "ROOT=1 sbx exec -i fl true", "listed for `sbx create`")
    # skein's own code stops passing a flag: every line still using it fails, naming line and flag.
    fns["src/c.rs::create_argv"] = '"--name" "-m" "shell"'
    finds(7, "sbx create --name fl --kit /h/kit shell /h", "no longer passes \"--kit\"")
    fns.pop("src/c.rs::create_env")
    finds(7, "ROOT=1 sbx create --name fl shell /h", "src/c.rs::create_env is not there")
    # Unrelated fenced lines are not commands; a fence's own lines are not read outside it.
    assert fenced_lines("a\n```sh\nsbx stop fl\n```\nsbx stop x\n") == [(3, "sbx stop fl")]
    assert is_install([("curl", 1), ("https://example.com/x", 1)]) is None
    assert fn_body("fn a() { if x { y } }\nfn b() {}", "a") == " if x { y } "


# ------------------------------------------------------------------------------------------------

def tracked_markdown():
    try:
        out = subprocess.run(["git", "-C", ROOT, "ls-files", "*.md"], capture_output=True,
                             text=True, check=True).stdout.split()
    except (OSError, subprocess.CalledProcessError) as exc:
        raise Refused(f"git could not list the tree ({exc})")
    return sorted(p for p in out if not p.startswith("upstream/"))


def main():
    self_check()
    try:
        world = world_from_tree()
        docs = tracked_markdown()
        sources = [(rel, fenced_lines(read(rel))) for rel in docs]
        sources.append((world["bootstrap"], header_lines(world["bootstrap_text"])))
    except Refused as exc:
        print(f"install-check: {exc}", file=sys.stderr)
        return 2
    if not docs:
        print("install-check: git listed no markdown, which cannot be a clean tree", file=sys.stderr)
        return 2
    bad, counts, used = check(world, sources)
    readme = counts.get("README.md", {})
    if not (readme.get("curl") and readme.get("create") and readme.get("exec")):
        print("install-check: README.md shows no bootstrap fetch, `sbx create` and `sbx exec` this "
              f"could read (found {readme or 'nothing'}), so its install is not one this knows how "
              "to check", file=sys.stderr)
        return 2
    for rel, n, msg in bad:
        print(f"{rel}:{n}: {msg}")
    old = stale(world, used)
    for msg in old:
        print(f"{LEDGER}: {msg}")
    if bad or old:
        print(f"install-check: {len(bad)} finding(s), {len(old)} stale ledger entr(ies)", file=sys.stderr)
        return 1
    total = sum(c["sbx"] + c["curl"] for c in counts.values())
    where = ", ".join(f"{rel} {c['sbx'] + c['curl']}" for rel, c in sorted(counts.items()))
    print(f"install-check: {total} install command(s) ({where}) check against {world['bootstrap']}, "
          f"{world['slug']} and {LEDGER}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

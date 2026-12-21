#!/usr/bin/env python3
"""The Source law, made checkable: nothing reaches anything except through a Source.

`docs/architecture.md` §2.3 names four Sources — `enter`, `socket`, `file`, `http` — and says the
law becomes enforceable once they exist. A law nothing checks is a paragraph. This is the check,
and it is the same shape as `tools/module-check.py`: an allow-list of where each Source is spelled
today, generated from the code and then reviewed, so that a NEW way of reaching something is a line
in a diff rather than a call nobody looked at.

What it does not claim: that today's spread is right. `enter` is spelled in six files and belongs
in one. The point is that the spread cannot quietly get wider while the rewrite is under way.

**The allow-list records a COUNT, not a membership** (SKEIN-478). A list of unit names only ever
answers "may this unit reach at all", and every unit that reaches is already on it — so the reach
somebody adds tomorrow is added to a unit that is already allowed, and nothing anywhere changes.
That is the condition this gate exists to end, and for as long as the file held bare names the gate
could not see it: `fleet` was allowed to spell `sbx`, so a second, third or tenth `sbx` spawn in
`fleet` was a clean run. The count makes each one a line in a diff.

Test code is cut before matching, for the same reason module-check cuts it: a fixture that spells
`nsenter` in an assertion is describing the code, not reaching anything. The cut comes from
`tools/rustcut.py`, the one cutter all three text gates share — it is brace-matched rather than
"everything after the marker" because the cheap version stops reading at the test module and every
item below it becomes invisible, and it ends a brace-less `#[cfg(test)] const` at its `;` rather
than at the next `{`, which used to take the production function after it (WTS-9). It steps over
strings, chars and comments: `src/fleet.rs`'s test module opens with a shell fixture full of
braces, and a cutter that counted those braces closed the module 254 lines in instead of 11,822,
which is how `--show` once reported `sbx fleet(18)` where the true figure was 3.

Both crates are read: `src/` and `warden/src/`. The warden runs the privileged commands, so a
checker that stopped at skein would be silent about the reaches that matter most.

  python3 tools/source-check.py           check
  python3 tools/source-check.py --update  merge the code's counts into the allow-list
  python3 tools/source-check.py --update --prune   …and apply the removals it otherwise refuses
  python3 tools/source-check.py --show    print where each Source is spelled, and what it records
  python3 tools/source-check.py --tests   print where each Source is spelled in TEST code; not gated

**The test half is counted on request and never gated** (SKEIN-910). The cut above throws it away,
and until `--tests` nothing reported it either, so a test spawning `tmux` or `curl` was invisible
to every tool here. It is reported rather than checked for three reasons. The law is about what
ships: `docs/architecture.md` §2.3 governs how skein reaches a box, and a test that starts its own
`tmux -S` on a temp socket or talks to a fixture server on 127.0.0.1 reaches nothing of anybody's.
The spelling cannot tell a reach from a mention in test code, which is the reason the cut exists at
all: a fixture that writes `nsenter` into an expected string counts exactly as a spawn does, so a
gated test count would mostly be counting assertions. And what makes a test reach dangerous is not
which Source it spells but where it points — the live fleet — and that is closed where a test
resolves `$SKEIN_HOME` and `$SKEIN_FLEET_ROOT` (a test that has not pinned them panics;
`docs/decisions/tests-never-reach-a-live-fleet.md`), which a count of spellings could not do. So
`--tests` is for reading: to find a test's reaches when you are asking that question, counted the
way the gate counts the shipped half. The integration tests under `tests/` are not read: they
belong to no unit of either crate.
"""

import os, re, sys, collections, tomllib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rustcut  # noqa: E402 — the one cutter every gate shares, self-checked at import

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "src")
# The warden is a separate crate (architecture §6, "separate binary"), and it is the ONE component
# whose reaches matter most: it is the process on the host that runs `sbx create` and `sbx rm`. A
# checker that stopped at `src/` would go quiet exactly there, which is the condition it exists to
# end. Its units are prefixed so `warden/doer` and `doer` can never be confused for each other.
WARDEN = os.path.join(ROOT, "warden", "src")
SPEC = os.path.join(ROOT, "docs", "sources.toml")

# Where `rustcut.test_only_files` derives the whole-file test modules from: BOTH crates, because
# both are what this gate reads. `module-check` names `src/` alone for the same reason — the
# refusal these dirs buy ("no `#[cfg(test)] mod X;` anywhere, so the reader has broken") should be
# about the tree the gate makes claims over.
CRATE_DIRS = [SRC, WARDEN]

# curl as a command word followed by what a command takes next: an option, a quoted or `$`
# argument, or a URL. Requiring the argument is what keeps `command -v curl >/dev/null`, which asks
# whether curl exists and reaches nothing, and prose that names curl, off the count. Shared by the
# Rust spelling below and the embedded-shell reader.
CURL_COMMAND = r"""\bcurl\s+(?:-|["'$]|https?://)"""

# How each Source is spelled in Rust. Deliberately the PRIMITIVE, not the wrapper: `place.exec()` is
# skein's own front door and finding it proves nothing, while `nsenter` is the syscall dressed as a
# command and cannot be spelled by accident.
SPELLINGS = {
    "enter": [r"\bnsenter\b"],
    "socket": [r"tmux -S", r'Command::new\("tmux"\)'],
    "file": [],  # every module reads files; the law here is about what a file read may REACH, not
                 # about `fs::read`. Left empty on purpose rather than made up.
    "http": [
        r'Command::new\("curl"\)',
        # curl spelled as a COMMAND inside a string: a script run under `sh -c`, where the spawn
        # the pattern above looks for is `Command::new("sh")` and the reach is in the argument.
        # `tracking` minted and revoked sync tokens this way and was on no list.
        CURL_COMMAND,
        r'Command::new\("gh"\)',
        r"\bTcpStream\b",
        r"\breqwest\b",
        r"\bureq\b",
    ],
    # Not a Source of its own: `sbx` is how the host reaches the SANDBOX, which is the outer shell
    # of every `enter`. Tracked separately so the two do not get confused when the transport moves
    # in-fleet and `sbx` stops being on the path at all.
    #
    # `\("sbx"` rather than `Command::new("sbx")`, because skein does not spawn it that way. It goes
    # through `run_capture_for`, `run_attached_env` and friends, and the narrower pattern saw NONE of
    # them: `fleet` spawned `sbx` six times — including the fleet create and the resize's destroy,
    # the two most privileged calls in the system — and the checker reported it as reaching nothing.
    # The program name as the first argument of a call is what "spawning it" looks like here.
    #
    # `\(\s*` and not `\(`, because the same reach goes invisible when rustfmt puts the program name
    # on its own line. Seen: SKEIN-104 split the login into a `(program, argv)` tuple, `fleet`'s
    # count silently fell from two to one, and the call it stopped counting was the one that still
    # runs `sbx`. A pattern that depends on formatting is a law that a reformat can repeal.
    "sbx": [r'\(\s*"sbx"'],
    # Tracked for `sbx`'s reason: `incus` is how the host reaches the fleet on a Linux machine with
    # no hypervisor, where the fleet is an Incus system container (README, "Linux without
    # virtualisation"). Spelled the same way, the program name first in a call.
    "incus": [r'\(\s*"incus"'],
    # Not a Source of its own either, and tracked for the same reason as `sbx`: `ssh` is how the
    # warden carries one machine's port to another's (SKEIN-1752), a road for an `http` reach rather
    # than a reach, and it uses the host's own keys. Its spelling is the literal program, which
    # `warden/src/tunnel.rs` keeps for this pattern's sake.
    "ssh": [r'Command::new\("ssh"\)'],
}


# **Every GitHub write is spelled in one unit, `github`** (SKEIN-1524, checkpoint 6.7). The `http`
# count above says a unit reaches out; it cannot say a reach WRITES to GitHub, and a curl added to a
# unit that already has one moves a number that `--update` then accepts. So a write is its own law,
# with no allow-list: outside `github` (its Rust and the scripts it embeds) these never appear in
# shipped code.
#
# - `send_json`, the private transport of `github`'s writes. The compiler refuses a call to it from
#   elsewhere; this refuses a copy of it, or a re-widening of its visibility used from elsewhere.
# - `gh` run with a verb that changes GitHub, in shell or as Rust arguments. `gh auth token` and
#   `gh pr list` read, and are not refused.
# - `gh api` with a write method or a field (a field makes gh POST), as a line or as Rust
#   arguments, and curl sending a write or a body on a line that names GitHub.
#
# A box's own `gh pr create` is not skein's write: the agent runs it as the person, and skein's
# code never spells it. If a shipped script ever does, it is refused here, and that is the point.
GH_WRITE_VERB = (
    r"(?:pr|issue|release|repo|label|gist)",
    r"(?:create|merge|comment|review|edit|close|reopen|delete|ready|upload|archive|rename)",
)
WRITE_METHOD = r"""(?:-X\s*["']?|--request[ =]|--method[ =])(?:POST|PUT|PATCH|DELETE)"""
GITHUB_WRITES = [
    r"\bsend_json\b",
    rf"\bgh\s+{GH_WRITE_VERB[0]}\s+{GH_WRITE_VERB[1]}\b",
    rf'"{GH_WRITE_VERB[0]}"\s*,\s*"{GH_WRITE_VERB[1]}"',
    rf"\bgh\s+api\b[^\n]*?\s(?:{WRITE_METHOD}|(?:-f|-F|--field|--raw-field|--input)\s)",
    r'"api"\s*,[^\n]*?"(?:-X|--method|--request|-f|-F|--field|--raw-field|--input)"',
    rf"""\bcurl\s[^\n]*github\.com[^\n]*(?:{WRITE_METHOD}|--data|\s-d\s)""",
    rf"""\bcurl\s[^\n]*(?:{WRITE_METHOD}|--data|\s-d\s)[^\n]*github\.com""",
]
GITHUB_UNIT = "github"


def github_writes_in(text):
    """Each GitHub write spelled in one already-cut text, as the matched words, in order."""
    found = []
    for pattern in GITHUB_WRITES:
        found += [(m.start(), m.group(0)) for m in re.finditer(pattern, text)]
    return [said for _, said in sorted(found)]


def read_github_writes():
    """[(unit, file, words)] for every GitHub write spelled outside `github`, shipped code only."""
    found = []
    for unit, paths in units():
        if unit == GITHUB_UNIT:
            continue
        for said in github_writes_in(shipped_in(paths)):
            found.append((unit, "its Rust", said))
        for script, text in embedded_shell(paths).items():
            for said in github_writes_in(text):
                found.append((unit, os.path.relpath(script, ROOT), said))
    return found


def units():
    """Every unit as (name, [paths]), from the one cutter — `src/<name>.rs` AND `src/<name>/**`.

    The local version enumerated with `os.listdir(SRC)` and yielded one path each, so the day
    `src/fleet.rs` becomes `src/fleet/` the unit would have vanished from this gate and every
    reach inside it with it — the allow-list would then have named a unit that no longer reaches
    anything, which reads as an improvement.
    """
    return rustcut.units(SRC, WARDEN)


def shipped_code(text):
    """The part of a unit's text that runs in production: no `#[cfg(test)]`, no comments."""
    return rustcut.uncommented(rustcut.split_tests(text)[0])


def shipped_in(paths):
    """The production half of a whole unit — and a WHOLE-FILE test module is not in it.

    `shipped_code` above reads one string and cuts the `#[cfg(test)]` written IN it. A file that is
    test code because its PARENT declares it `#[cfg(test)] mod X;` carries no attribute anywhere in
    itself, so until SKEIN-905 this gate judged all 70,000 characters of the four such files
    against the Source law as if they shipped — `src/review/testkit.rs`'s fixture HTTP server
    included.

    The law is about what production reaches, and this gate's own doc has always said so for the
    other shape: "a fixture that spells `nsenter` in an assertion is describing the code, not
    reaching anything". Which spelling of test code it is — an attribute in the file or an
    attribute in the parent — is a fact about where somebody typed it, not about what ships.

    The counts do not move today, and that is a measurement rather than a hope: of the four files,
    only `src/review/testkit.rs` spells a Source at all (`TcpStream`, at :17), and it happens to
    carry a `#[cfg(test)]` of its own so the old cutter reached it anyway. Nothing about that was
    structural — `src/prwork/testkit.rs` has no `#[cfg(test)]` item in it at all, so a fixture
    there that spawned `sbx` used to be a production reach and now is not.
    """
    return rustcut.uncommented(rustcut.split_unit(paths, CRATE_DIRS)[0])


def tests_in(paths):
    """The TEST half of a whole unit: `#[cfg(test)]` items and whole-file test modules, uncommented.

    The other half of the same `split_unit` call `shipped_in` makes, so the two can never disagree
    about where the line between them is. Read only by `--tests`; see the module doc for why it is
    reported and not gated (SKEIN-910).
    """
    return rustcut.uncommented(rustcut.split_unit(paths, CRATE_DIRS)[1])


# How a Source is spelled in the shell scripts a unit embeds with `include_str!`. A script that
# ships inside a unit's binary and runs in a box or a sandbox reaches as surely as a spawn in the
# unit's Rust does, and the Rust patterns never see it: `box-session.sh`'s git shim probes GitHub
# with curl, `bootstrap.sh` fetches rustup with it, and neither was counted anywhere.
#
# The Rust patterns cannot simply be reused for the other Sources (SKEIN-1214). A bare `tmux` in
# shell is a server on the default socket, not `tmux -S`, and the scripts name `tmux`, `sbx` and
# `nsenter` far more often than they run them: `command -v tmux`, `for tool in jq tmux`, and the
# `sbx run -d …` lines `bootstrap.sh` hands a person to type on the host. So `socket`, `sbx` and
# `enter` are counted only where the program is a COMMAND: at the start of a line or a pipeline,
# after `;`, `&`, `|`, `(`, `{`, `!` or `$(`, or after `if`, `then`, `do`, `else`, `elif`, `while`,
# `until` or `exec`. A tmux run through a variable that holds its path (`"$tmux_bin" -S …`,
# `exec "$_start_tmux" -S …`) is the same reach and has its own pattern. What is not seen, and is
# said so: a program run after `env`, `nice` or `setsid`, which none of these scripts does today.
#
# Comment lines are dropped first, as `uncommented` does for Rust, and so is the body of a heredoc
# fed to `cat >&2`: that is a message to a person, never a script, and `bootstrap.sh`'s closing
# instructions spell `sbx stop`, `sbx run` and `sbx ports` at the start of a line inside one. A
# heredoc written to a FILE is kept, because that file is a script: `bootstrap.sh` writes
# start-door.sh that way, and `box-session.sh` writes its package-install shim.
SHELL_COMMAND_AT = r"(?:^|[;&|({!]|\$\(|\b(?:then|do|else|elif|if|while|until|exec))[ \t]*"
SHELL_SPELLINGS = {
    "http": [CURL_COMMAND],
    "socket": [
        SHELL_COMMAND_AT + r"tmux(?=\s|$)",
        SHELL_COMMAND_AT + r'"\$\{?[A-Za-z_]*tmux[A-Za-z_]*\}?"(?=\s)',
    ],
    "sbx": [SHELL_COMMAND_AT + r"sbx(?=\s|$)"],
    "enter": [SHELL_COMMAND_AT + r"nsenter(?=\s|$)"],
}
INCLUDED = re.compile(r'include_str!\(\s*"([^"]+\.sh)"\s*\)')
TO_STDERR = re.compile(r"""^\s*cat\s+>&2\s+<<-?\s*['"]?(\w+)['"]?""")


def shell_text(raw):
    """A script as the shell patterns read it: comment lines and `cat >&2` heredoc bodies blanked.

    Blanked rather than removed, so a line number counted here is the script's own.
    """
    out, end = [], None
    for line in raw.splitlines():
        if end is not None:
            end = None if line.strip() == end else end
            out.append("")
            continue
        if line.lstrip().startswith("#"):
            out.append("")
            continue
        m = TO_STDERR.match(line)
        end = m.group(1) if m else None
        out.append(line)
    return "\n".join(out)


def embedded_shell(paths):
    """The shell scripts one unit's shipped code embeds, as {path: text without comment lines}.

    Resolved against each file of the unit in turn, the way `include_str!` resolves them against
    the file that names them. A named script that is not on disk is an error rather than a zero,
    for the same reason as everywhere else in this gate: an unread reach is an unchecked one.
    """
    found = {}
    for path in paths:
        for name in INCLUDED.findall(shipped_in([path])):
            script = os.path.normpath(os.path.join(os.path.dirname(path), name))
            if not os.path.isfile(script):
                raise SystemExit(
                    f"source-check: {os.path.relpath(path, ROOT)} embeds {name}, which is not at "
                    f"{os.path.relpath(script, ROOT)}, so its reaches cannot be counted"
                )
            with open(script) as f:
                found[script] = shell_text(f.read())
    return found


def shell_reaches_in(text):
    """{source: hits} for one embedded script's text, by `SHELL_SPELLINGS`."""
    found = {}
    for source, patterns in SHELL_SPELLINGS.items():
        hits = sum(len(re.findall(pattern, text, re.M)) for pattern in patterns)
        if hits:
            found[source] = hits
    return found


def reaches_in(text):
    """{source: hits} for one unit's already-cut text. Split out so the self-check can count."""
    found = {}
    for source, patterns in SPELLINGS.items():
        hits = sum(len(re.findall(pattern, text)) for pattern in patterns)
        if hits:
            found[source] = hits
    return found


def read_reaches():
    """{source: Counter(unit -> hits)} over non-test, non-comment code."""
    found = {name: collections.Counter() for name in SPELLINGS}
    for unit, paths in units():
        # `source.rs` is where the Sources are DESCRIBED, and it reaches nothing. It names `nsenter`
        # in a string — the "reaches" column of docs/decisions/five-nouns-replace-the-primitives.md §2.3's table — and counting that would put the
        # taxonomy on the list of things that cross into boxes.
        if unit == "source":
            continue
        body = shipped_in(paths)
        for source, hits in reaches_in(body).items():
            found[source][unit] += hits
        for script in embedded_shell(paths).values():
            for source, hits in shell_reaches_in(script).items():
                found[source][unit] += hits
    return found


def read_test_reaches():
    """{source: Counter(unit -> hits)} over the test half of every unit — `--tests` only.

    `source` is skipped for the reason `read_reaches` gives. Embedded shell is not read: an
    `include_str!` in test code is a fixture script, and its reaches are the fixture's.
    """
    found = {name: collections.Counter() for name in SPELLINGS}
    for unit, paths in units():
        if unit == "source":
            continue
        for source, hits in reaches_in(tests_in(paths)).items():
            found[source][unit] += hits
    return found


def load_spec():
    if not os.path.exists(SPEC):
        return {}
    with open(SPEC, "rb") as f:
        return tomllib.load(f)


def recorded_in(spec, source):
    """{unit: count} the allow-list records for one Source, or None if it has no row at all."""
    section = spec.get(source)
    if section is None:
        return None
    return section.get("reaches")


# ---------------------------------------------------------------------------------------------
# Rendering and merging the allow-list.
#
# `--update` MERGES; it does not regenerate. It used to write the whole file out of the counts,
# which deleted every per-unit comment — the review that says why a unit is allowed to reach — on
# the command whose name says it is how you keep the file current. `tools/module-check.py` learned
# this first and the note it carries is the argument (SKEIN-614): the file is an argument, not an
# inventory, and a regenerator that keeps the numbers and drops the arguments leaves a file that
# passes its own gate having lost the point of it. Counts move far more often than names do, so
# `--update` is now a command somebody runs routinely — which is exactly when a destructive one
# does its damage.
# ---------------------------------------------------------------------------------------------

BARE_KEY = re.compile(r"[A-Za-z0-9_-]+")
HEADER = re.compile(r"^\[([^\[\]\s]+)\][ \t]*$")
# One line by construction: TOML gives an inline table no second line, so the statement can be
# found and rewritten without parsing the file around it.
REACHES = re.compile(r"^reaches[ \t]*=[ \t]*\{[^}\n]*\}[ \t]*\n?", re.M)

NEW_ROW_NOTE = (
    "# TODO: say why this Source may be spelled in each unit below. A row with no argument above\n"
    "# it is a permission nobody granted.\n"
)


def toml_key(unit):
    """A unit name as a TOML key: bare where it can be, quoted where it cannot (`warden/doer`)."""
    return unit if BARE_KEY.fullmatch(unit) else f'"{unit}"'


def render_reaches(counts):
    """The one generated statement in the file: `reaches = { unit = n, … }`, sorted by unit."""
    if not counts:
        return "reaches = {}\n"
    body = ", ".join(f"{toml_key(u)} = {n}" for u, n in sorted(counts.items()))
    return f"reaches = {{ {body} }}\n"


def split_blocks(text):
    """(preamble, [(source, text)]) — every block keeping its own bytes, in the file's own order.

    A run of comments and blank lines immediately above a header belongs to the block BELOW it:
    that is where this file's arguments are written, and where a reader expects to find them.
    """
    lines = text.splitlines(keepends=True)
    heads = [i for i, line in enumerate(lines) if HEADER.match(line)]
    if not heads:
        return text, []
    starts = []
    for n, head in enumerate(heads):
        start, floor = head, heads[n - 1] + 1 if n else 0
        while start > floor and (
            not lines[start - 1].strip() or lines[start - 1].lstrip().startswith("#")
        ):
            start -= 1
        starts.append(start)
    blocks = []
    for n, start in enumerate(starts):
        end = starts[n + 1] if n + 1 < len(starts) else len(lines)
        blocks.append((HEADER.match(lines[heads[n]]).group(1), "".join(lines[start:end])))
    return "".join(lines[: starts[0]]), blocks


def reaches_span(block):
    """({unit: count}, (start, end)) for a block's `reaches` statement; (None, None) if it has none."""
    match = REACHES.search(block)
    if not match:
        return None, None
    try:
        return tomllib.loads(match.group(0)).get("reaches", {}), match.span()
    except tomllib.TOMLDecodeError:
        return None, match.span()


def merge(text, found, prune=False):
    """The allow-list with the code's counts merged in, and every hand-written byte still in it.

    Returns `(text, applied, refused)`. Only the `reaches` statements are rewritten, in place.

    A count that MOVED is applied and printed, because the row and the sentence above it survive
    either way — but printed loudly, since a count falling from 3 to 1 usually means the prose
    above it now describes a tree that no longer exists. A unit that has LEFT is a decision about
    somebody's writing: `--update` reports it and leaves it, and only `--prune` applies it, because
    no tool can tell which sentence argued for the name it is about to delete.
    """
    preamble, blocks = split_blocks(text)
    out, applied, refused, seen = [preamble], [], [], set()
    for source, block in blocks:
        seen.add(source)
        have, span = reaches_span(block)
        want = dict(found.get(source, {}))
        if have is None:
            refused.append(
                f"[{source}] has no `reaches = {{ … }}` statement to write into"
                + (" — the one it has does not parse" if span else "")
            )
            out.append(block)
            continue
        keep = dict(want) if prune else {**have, **want}
        for unit in sorted(set(want) - set(have)):
            applied.append(
                f"wrote `{unit}` = {want[unit]} into [{source}] — a unit that reaches this way and "
                f"was not on the list. The note above it does not argue for `{unit}`"
            )
        for unit in sorted(set(want) & set(have)):
            if want[unit] != have[unit]:
                applied.append(
                    f"[{source}] `{unit}`: {have[unit]} -> {want[unit]}. Read the call sites — the "
                    f"note above this row may still be describing the old number"
                )
        for unit in sorted(set(have) - set(want)):
            if prune:
                applied.append(
                    f"removed `{unit}` from [{source}], which no code reaches this way any more — "
                    f"the note above the row may still argue for it"
                )
            else:
                refused.append(
                    f"docs/sources.toml records `{unit}` reaching by `{source}` and no code does. "
                    f"Removing the entry means the sentence that argued for it is now describing "
                    f"nothing, and no tool can tell which sentence that is — edit by hand, or "
                    f"--prune."
                )
        if keep != have:
            block = block[: span[0]] + render_reaches(keep) + block[span[1] :]
        out.append(block)
    for source in SPELLINGS:
        if source in seen:
            continue
        if not "".join(out).endswith("\n\n"):
            out.append("\n")
        out.append(f"[{source}]\n{NEW_ROW_NOTE}{render_reaches(found.get(source, {}))}")
        applied.append(f"added a row for [{source}], with a TODO where its reason goes")
    return "".join(out), applied, refused


PREAMBLE = """# Where each Source is spelled today, and HOW MANY TIMES. Read by `tools/source-check.py`,
# which fails the build on a reach from a unit that is not listed — and on a count that has moved,
# because a unit already on the list is where the next new reach hides (SKEIN-478).
#
# Merged from the code (`--update`) and then reviewed. The list is not an argument that today's
# spread is right — `enter` is spelled in several files and belongs in one. It is there so the
# spread cannot quietly get wider while the rewrite is under way.
#
# architecture.md §2.3 is the design; `src/source.rs` is the taxonomy, and its own test
# checks itself against docs/decisions/five-nouns-replace-the-primitives.md §2.3.
"""


def render(found):
    """The whole file, for the case where there is none. `--update` MERGES into an existing one."""
    out = [PREAMBLE]
    for source in SPELLINGS:
        out.append(f"\n[{source}]\n{NEW_ROW_NOTE}{render_reaches(found.get(source, {}))}")
    return "".join(out)


# The cut this gate depends on, held as a fixture and run on every invocation. `rustcut`'s own
# self-check pins the cutter; this one pins the way THIS gate uses it, which is the pair of
# opposite errors that both end in a wrong count:
#
#   * a reach spelled in a fixture counted as production — the allow-list gets wider than the code;
#   * a reach in production code that the cut swallowed — the allow-list looks clean because part
#     of the crate is invisible. That is WTS-9: `#[cfg(test)] const TMUX_COMMAND_CEILING` at
#     `src/fleet/server.rs:226` is brace-less, and cutting to "the next `{`" took `fn detached_script_path`
#     (`:245`) with it. That function spells no Source today, so the count was right by luck.
#
# The fixture's braces are UNBALANCED on purpose. They used to be `{{}}` — balanced — so the two
# assertions about them held whether or not the cutter skipped strings at all, which is this
# repository's rule 3 in the gate whose own defect was that its numbers counted fixtures
# (SKEIN-478). One stray `}` closes the module early, and everything below it — `nsenter`, a
# second `curl` — is then read as shipped code.
SELF_CHECK = r'''#[cfg(test)]
const TEST_CEILING: usize = 4;

fn detached_script_path() -> String {
    let _ = std::process::Command::new("curl");
    String::new()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_fixture_that_merely_NAMES_a_source_reaches_nothing() {
        let shell = format!("#!/bin/sh\nif [ -x . ]; then }} fi");
        let fixture = format!("nsenter --target {} --mount", 1);
        let _ = std::process::Command::new("curl");
    }
}

fn after_the_tests() {
    let _ = std::process::Command::new("tmux");
}
'''

# An allow-list in miniature: prose, a row whose count has moved, a row whose unit has left, and a
# row whose emptiness is the claim. Held as a fixture rather than as a comment because the failure
# it guards against is silent by construction — a file with the counts kept and the arguments gone
# still passes every check in this tool.
SELF_CHECK_ALLOW_LIST = """
[enter]
# `place` because a reader has to be able to find out WHY. This sentence is the deliverable: the
# file exists so that a reach somebody adds later is argued against a written reason.
reaches = { place = 3, gone = 1 }

[file]
# Nothing, and that is the claim rather than an accident.
reaches = {}
"""
SELF_CHECK_FOUND = {"enter": {"place": 4}, "socket": {"fleet": 1}}


def self_check():
    """This gate's own eyes, proved before it says anything about the crate.

    Each assertion names the sabotage that makes it fail: drop the `}` from the fixture's shell
    string and the first two go green whatever the cutter does, which is how the balanced version
    of this fixture came to prove nothing.
    """
    body = shipped_code(SELF_CHECK)
    if 'Command::new("curl")' not in body:
        raise SystemExit(
            "source-check: its own cut is broken — the production item after a brace-less "
            "`#[cfg(test)] const` was deleted, so a reach inside it is invisible and this gate "
            "reports a clean tree for the wrong reason (WTS-9)."
        )
    if "nsenter" in body:
        raise SystemExit(
            "source-check: its own cut is broken — a `#[cfg(test)]` fixture that merely NAMES a "
            "Source was counted as a production reach, which is how the allow-list gets wider "
            "than the code (SKEIN-412)."
        )
    if 'Command::new("tmux")' not in body:
        raise SystemExit(
            "source-check: its own cut is broken — the test module swallowed the code BELOW it, "
            "so part of the crate is invisible."
        )
    # Presence is not the measurement this gate makes. `http` is spelled twice in the fixture and
    # once in its shipped half, and only a COUNT can tell those apart — which is the whole of
    # SKEIN-478: the reach that hides is the second one in a unit that already has a first.
    if reaches_in(body) != {"http": 1, "socket": 1}:
        raise SystemExit(
            "source-check: its own counting is broken — the fixture's shipped half spells `http` "
            "once and `socket` once, and this gate counted %r. A count that includes test "
            "fixtures is how `sbx fleet(18)` was reported for a file with three reaches "
            "(SKEIN-478)." % (reaches_in(body),)
        )
    # `--tests` counts the other half of the same fixture (SKEIN-910): the test module spells
    # `nsenter` once and `curl` once, and the `TEST_CEILING` const spells nothing. Read through
    # `tests_in`, the function `--tests` calls, from a file, because that is what it takes.
    # Falsify by reading `[0]` in `tests_in` — it then counts the shipped half, `http` and
    # `socket` — or by giving `read_test_reaches` anything but `tests_in`.
    import inspect, tempfile
    with tempfile.TemporaryDirectory(prefix="source-check-self-") as tmp:
        fixture = os.path.join(tmp, "fixture.rs")
        with open(fixture, "w", encoding="utf-8") as f:
            f.write(SELF_CHECK)
        tested = reaches_in(tests_in([fixture]))
    if tested != {"enter": 1, "http": 1} or "tests_in(paths)" not in inspect.getsource(read_test_reaches):
        raise SystemExit(
            "source-check: its own `--tests` count is broken — the fixture's test half spells "
            "`enter` once and `http` once, and this gate counted %r, or `read_test_reaches` no "
            "longer reads `tests_in` (SKEIN-910)." % (tested,)
        )
    if len(body.split("\n")) != len(SELF_CHECK.split("\n")):
        raise SystemExit(
            "source-check: its own cut is broken — the cut moved line numbers, so nothing this "
            "gate reports can be located."
        )
    self_check_curl()
    self_check_github_writes()
    self_check_shell()
    self_check_whole_file_tests()
    self_check_counts()
    self_check_merge()


def self_check_curl():
    """curl reached through a shell is counted, and asking whether curl exists is not.

    Each case names what makes it fail: drop `CURL_COMMAND` from `SPELLINGS["http"]` and the
    `sh -c` string reads as nothing, which is how `tracking` reached the sync gateway unlisted;
    loosen it to a bare `\\bcurl\\b` and `command -v curl` is counted as a reach; stop adding
    `embedded_shell` in `read_reaches` and the last assertion goes red.
    """
    string = 'let script = format!("curl -sS -m 30 -X POST {}/v1/agent-tokens", base);'
    if reaches_in(string) != {"http": 1}:
        raise SystemExit(
            "source-check: its own counting is broken — curl run from a `sh -c` string was "
            "counted as %r, not one `http` reach" % (reaches_in(string),)
        )
    shell = "command -v curl >/dev/null 2>&1 || exit 0\nif curl -sS --noproxy '*' \"$u\"; then :; fi\n"
    if shell_reaches_in(shell) != {"http": 1}:
        raise SystemExit(
            "source-check: its own counting is broken — a script that asks whether curl exists "
            "and then runs it once was counted as %r, not one `http` reach" % (shell_reaches_in(shell),)
        )
    import inspect
    if "embedded_shell(paths)" not in inspect.getsource(read_reaches):
        raise SystemExit(
            "source-check: its own reader is broken — `read_reaches` does not read the shell "
            "scripts a unit embeds, so a curl in `box-session.sh` reaches nothing on this list"
        )


# One script per shell pattern, each spelling its program once as a command and then again in the
# ways that reach nothing: asked about, listed, quoted to a person, or told to them in a `cat >&2`
# heredoc. Read through `shell_text`, which is what `embedded_shell` hands `read_reaches`.
SELF_CHECK_SHELL = {
    # bare `tmux` on a `-S` socket, after `{` — `bootstrap.sh`'s `supervising`
    "socket (a bare tmux)": (
        'command -v tmux >/dev/null 2>&1 || need="$need tmux"\n'
        'supervising() { tmux -S "$1" has-session -t skein-server 2>/dev/null; }\n'
        'echo "add a session with: tmux -S $sock new-session -d -s $session" >&2\n',
        {"socket": 1},
    ),
    # tmux through the variable holding its path — `box-session.sh`'s `"$tmux_bin"`
    "socket (tmux through a variable)": (
        'tmux_bin="$(command -v tmux || true)"\n'
        'anchor="$("$tmux_bin" -S "$sock" display -p "#{pid}")" || exit 1\n',
        {"socket": 1},
    ),
    "sbx": (
        'if sbx ls >/dev/null 2>&1; then :; fi\n'
        'say "    sbx rm <sandbox>"\n'
        "cat >&2 <<EOF\n    sbx stop <sandbox>\nEOF\n",
        {"sbx": 1},
    ),
    "enter": (
        'need="$need nsenter"\n'
        'exec nsenter --target "$pid" --mount --user -- "$@"\n',
        {"enter": 1},
    ),
    # A heredoc written to a FILE is a script, and its reaches count.
    "a heredoc written to a file": (
        "cat > \"$dir/start-door.sh\" <<'DOOR'\ntmux -S \"$sock\" has-session -t s\nDOOR\n",
        {"socket": 1},
    ),
}


def self_check_github_writes():
    """Each spelling of a GitHub write is seen, and the reads beside it are not.

    What makes it fail: drop a pattern from `GITHUB_WRITES` and its line below goes unseen; loosen
    the `gh` verbs to any word and `gh pr list` or `gh auth token` is refused; stop skipping
    `GITHUB_UNIT` in `read_github_writes` and the tree itself fails, since `github` spells
    `send_json`.
    """
    writes = [
        'crate::github::send_json("POST", "/x", &t, &b)',
        'run(&["gh", "pr", "create", "--fill"])',
        "gh issue comment 7 --body hi",
        'Command::new("gh").args(["api", "-X", "PATCH"])',
        "gh api repos/a/b/pulls -X POST",
        "gh api repos/a/b/issues/7/comments -f body=hi",
        "curl -sS -X POST https://api.github.com/repos/a/b/issues",
        'curl -sS -d "$body" "https://api.github.com/repos/a/b/pulls"',
        "curl https://api.github.com/repos/a/b/git/refs/heads/x --request DELETE",
    ]
    reads = [
        'Command::new("gh").args(["auth", "token"])',
        "timeout 8 gh pr list --head \"$B\" --state all",
        "gh api user",
        'Command::new("gh").args(["api", "user"])',
        "curl --noproxy '*' -m 5 https://api.github.com/rate_limit",
        "github::create_repository(org, name, private, &token)",
    ]
    missed = [w for w in writes if not github_writes_in(w)]
    seen = [r for r in reads if github_writes_in(r)]
    if missed or seen:
        raise SystemExit(
            "source-check: its own GitHub-write patterns are broken — unseen writes %r, reads "
            "taken for writes %r (SKEIN-1524)." % (missed, seen)
        )


def self_check_shell():
    """Each shell pattern counts the program run as a command, and nothing else (SKEIN-1214).

    Each case names what makes it fail: drop the bare-`tmux` pattern from `SHELL_SPELLINGS["socket"]`
    and the first case reads nothing; drop the variable pattern and the second does; drop
    `SHELL_SPELLINGS["sbx"]` or `["enter"]` and the third or fourth does. Loosen any of them to
    `\\bprogram\\b` and the mentions in the same case are counted. Stop `shell_text` blanking a
    `cat >&2` heredoc and the third counts `sbx` twice; let it blank every heredoc and the fifth
    reads nothing.
    """
    for name, (script, want) in SELF_CHECK_SHELL.items():
        got = shell_reaches_in(shell_text(script))
        if got != want:
            raise SystemExit(
                f"source-check: its own shell counting is broken — the {name} fixture should count"
                f" {want} and counted {got} (SKEIN-1214)"
            )


def self_check_whole_file_tests():
    """A file that is test code because its PARENT says so is not judged against the Source law.

    Read through `shipped_in`, which is what `read_reaches` calls, and over the REAL tree rather
    than a fixture: `rustcut`'s own self-check proves the cut, and what this adds is that this gate
    is wired to it. Falsify by putting `shipped_code(rustcut.read_unit(paths))` back into
    `read_reaches` — the shape this gate had before SKEIN-905 — and the first of the files below
    comes back with its whole body in the production half.

    Derived, never listed: `rustcut.test_only_files` reads the declarations out of the tree and
    refuses to run rather than answer none, so a rename it stops recognising fails loudly here
    instead of quietly checking nothing.
    """
    for path in sorted(rustcut.test_only_files(CRATE_DIRS)):
        body = shipped_in([path])
        if body.strip():
            raise SystemExit(
                "source-check: its own cut is broken — %s is test code in its entirety (its "
                "parent declares it `#[cfg(test)] mod ...;`) and %d character(s) of it reached "
                "the production half, where a fixture that names a Source is counted as a reach "
                "(SKEIN-905)." % (os.path.relpath(path, ROOT), len(body.strip()))
            )


def self_check_counts():
    """A SECOND reach in a unit the list already allows is a finding — the whole of SKEIN-478.

    This is the case the gate could not see for as long as `docs/sources.toml` held bare names:
    `fleet` was permitted to spell `sbx`, so the reach somebody adds tomorrow is compared against
    nothing. Named so it can be watched failing: delete the `elif allowed[unit] != hits[unit]`
    branch in `check` and the second assertion goes red, which is the tool as it shipped before.
    """
    allowed = {"sbx": {"reaches": {"fleet": 1}}}
    agrees = check({"sbx": {"fleet": 1}}, allowed)
    if agrees:
        raise SystemExit(
            "source-check: its own counting is broken — a unit whose count is exactly what the "
            "allow-list records was reported as a problem: %s" % agrees[0].splitlines()[0]
        )
    moved = check({"sbx": {"fleet": 2}}, allowed)
    if len(moved) != 1 or "records 1" not in moved[0]:
        raise SystemExit(
            "source-check: its own counting is broken — a unit that reaches TWICE where the "
            "allow-list records one was not reported (%d finding(s)). A new reach added to a unit "
            "that is already on the list is exactly what this gate exists to catch (SKEIN-478)."
            % len(moved)
        )
    gone = check({"sbx": {}}, allowed)
    if len(gone) != 1 or "no longer does" not in gone[0]:
        raise SystemExit(
            "source-check: its own counting is broken — an allow-list entry that no code reaches "
            "any more was not reported, so a permission outlives the call it was granted for."
        )


def self_check_merge():
    """`--update` keeps every line a person wrote, and moves the numbers (SKEIN-614, SKEIN-478).

    Named concretely so it can be watched failing: go back to rendering the file out of the counts
    and every one of these goes red at once.
    """
    def wrong(what):
        raise SystemExit(f"source-check: its own `--update` is broken — {what}.")

    prose = [ln for ln in SELF_CHECK_ALLOW_LIST.splitlines() if ln.startswith("#")]
    merged, applied, refused = merge(SELF_CHECK_ALLOW_LIST, SELF_CHECK_FOUND)
    lost = [ln for ln in prose if ln not in merged.splitlines()]
    if lost:
        wrong(
            f"{len(lost)} of {len(prose)} hand-written line(s) did not survive the merge, starting "
            f"with {lost[0]!r}. docs/sources.toml is an argument, not an inventory (SKEIN-614)"
        )
    if "place = 4" not in merged:
        wrong("a count that moved from 3 to 4 was not written — the count IS the check (SKEIN-478)")
    if "gone = 1" not in merged:
        wrong("it deleted somebody's row without --prune, which is the whole of SKEIN-614")
    if "[socket]" not in merged or "fleet = 1" not in merged:
        wrong("a Source with no row got none, so the gate would stay red after --update")
    if "reaches = {}" not in merged:
        wrong("a row whose `reaches` is empty was dropped — that row is a claim, not an absence")
    if len(refused) != 1 or not applied:
        wrong(f"it did not report the one removal it declined to make ({len(refused)} reported)")

    pruned, applied, refused = merge(SELF_CHECK_ALLOW_LIST, SELF_CHECK_FOUND, prune=True)
    if "gone = 1" in pruned:
        wrong("--prune left a row no code reaches any more")
    if "the deliverable" not in pruned:
        wrong("--prune took the prose out with the row it removed")
    if refused or not any("gone" in line for line in applied):
        wrong("--prune removed a row without printing it")


def check(found, spec):
    """Every problem the allow-list has with the code, as sentences."""
    problems = []
    for source, hits in found.items():
        allowed = recorded_in(spec, source)
        if allowed is None:
            problems.append(
                f"source-check: docs/sources.toml has no `reaches` for `{source}`\n"
                f"              rule: a Source with no row is a Source nothing checks — run "
                f"`python3 tools/source-check.py --update` and review what it writes"
            )
            allowed = {}
        for unit in sorted(hits):
            if unit not in allowed:
                problems.append(
                    f"source-check: `{unit}` reaches by `{source}` ({hits[unit]} references), and "
                    f"docs/sources.toml does not allow it\n"
                    f"              rule: a new way of reaching something is a decision — add "
                    f"`{unit}` to [{source}] and say why, or route it through an existing Source"
                )
            elif allowed[unit] != hits[unit]:
                problems.append(
                    f"source-check: `{unit}` reaches by `{source}` {hits[unit]} time(s), and "
                    f"docs/sources.toml records {allowed[unit]}\n"
                    f"              rule: the COUNT is the check. A unit already on this list is "
                    f"exactly where the next reach hides — read the {hits[unit]} call site(s), "
                    f"then `--update` and correct the note above the row"
                )
        for unit in sorted(set(allowed) - set(hits)):
            problems.append(
                f"source-check: docs/sources.toml says `{unit}` reaches by `{source}`, and it no "
                f"longer does\n"
                f"              rule: a stale allow-list is a permission nobody granted — drop the "
                f"entry"
            )
    return problems


def show(found, spec):
    """Where each Source is spelled, with the allow-list's number beside any that disagrees.

    The disagreement is printed rather than left for a reader to notice, because `--show` and the
    document drifting apart unnoticed is the defect this gate had: the file said `fleet` spelled
    `sbx` three times for as long as it took two of the three to be deleted from the code.
    """
    for source, hits in found.items():
        allowed = recorded_in(spec, source) or {}
        cells = []
        for unit, n in sorted(hits.items()):
            says = allowed.get(unit)
            if says == n:
                cells.append(f"{unit}({n})")
            else:
                cells.append(f"{unit}({n}, " + ("not on the list)" if says is None
                                                else f"doc says {says})"))
        for unit in sorted(set(allowed) - set(hits)):
            cells.append(f"{unit}(0, doc says {allowed[unit]})")
        print(f"{source:8} " + (", ".join(cells) or "nowhere"))


def update(found, prune=False):
    where = os.path.relpath(SPEC, ROOT)
    if not os.path.exists(SPEC):
        open(SPEC, "w", encoding="utf-8").write(render(found))
        print(f"{where}: written from the code. Every TODO in it is a reason to write.")
        return 0
    text = open(SPEC, encoding="utf-8").read()
    merged, applied, refused = merge(text, found, prune)
    if merged != text:
        open(SPEC, "w", encoding="utf-8").write(merged)
    for line in applied:
        print(f"{where}: {line}")
    if not applied and not refused:
        print(f"{where}: already says what the code does; nothing written")
    for line in refused:
        print(f"source-check: {line}", file=sys.stderr)
    if refused:
        print(
            f"\n{len(refused)} thing(s) NOT done. `--update` adds and corrects; it does not delete "
            f"what somebody wrote — this file is an argument, not an inventory (SKEIN-614). "
            f"`--update --prune` applies the removals above and prints each one.",
            file=sys.stderr,
        )
    return 1 if refused else 0


def main():
    self_check()
    found = read_reaches()
    spec = load_spec()
    if "--show" in sys.argv:
        show(found, spec)
        return 0
    if "--tests" in sys.argv:
        tested = read_test_reaches()
        for source, hits in tested.items():
            cells = [f"{unit}({n})" for unit, n in sorted(hits.items())]
            print(f"{source:8} " + (", ".join(cells) or "nowhere"))
        total = sum(sum(h.values()) for h in tested.values())
        print(
            f"\n{total} reach(es) spelled in test code across "
            f"{len({u for h in tested.values() for u in h})} units. Reported, not gated: see the "
            f"module doc of tools/source-check.py (SKEIN-910)."
        )
        return 0
    if "--update" in sys.argv:
        return update(found, prune="--prune" in sys.argv)

    problems = check(found, spec) if spec else [
        "source-check: docs/sources.toml is missing, so the law is unenforced\n"
        "              rule: run `python3 tools/source-check.py --update` and review it"
    ]
    for unit, where, said in read_github_writes():
        problems.append(
            f"source-check: `{unit}` writes to GitHub in {where}: {said!r}\n"
            f"              rule: every GitHub write is a function in src/github.rs (SKEIN-1524) "
            f"— add one there and call it"
        )
    for p in problems:
        print(p + "\n")
    if problems:
        print(
            f"{len(problems)} problem(s). docs/sources.toml is the allow-list; "
            f"`python3 tools/source-check.py --update` merges the code's counts into it."
        )
        return 1
    total = sum(sum(h.values()) for h in found.values())
    files = len({u for h in found.values() for u in h})
    print(f"every reach is declared in docs/sources.toml ({total} across {files} units)")
    return 0


if __name__ == "__main__":
    sys.exit(main())

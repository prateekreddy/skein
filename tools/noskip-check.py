#!/usr/bin/env python3
"""The no-skip run, and a verdict on the part of it this machine is actually able to host.

`$SKEIN_TESTS_NO_SKIP` turns every `common::skip` into a named panic, so a green run under it is a
proof that nothing was skipped — see `tests/common/mod.rs::skip`. CI has set it since SKEIN-558 and
written what it found into the job summary, and the step could not fail the build. The argument for
that was written beside it and it was not a bad one:

    The other honest option was a no-skip run scoped to the test binaries whose requirements this
    image genuinely meets. That needs a hand-kept list of what a runner image happens to provide,
    sitting beside `common::REQUIREMENTS`, which is derived — and a hand-kept list of somebody
    else's platform is exactly the thing that goes stale without saying so.

WHAT THAT ARGUMENT MISSES, WHICH IS WHY THIS FILE EXISTS. A hand-kept list is not the only
alternative to an unscoped run. Whether a runner has `tmux` is not a fact anybody has to write
down: it is a **question you ask the machine you are standing on**, at the moment you need the
answer. The requirements are already declared per binary in `common::REQUIREMENTS` and held against
the code in both directions by `tests/platform_gates.rs`. So both halves of the scope are derived —
the requirement from the source, its presence from a probe — and neither can go stale without
saying so. Nothing here is written down about any platform.

The consequence of the old step is what SKEIN-881 is about. Two `upstream/sync` drift guards skipped
on every run for as long as anyone had been running them; `$SKEIN_TESTS_NO_SKIP` DID find them, the
summary DID list them, and because the step could not fail they sat as expected failures until
somebody was sent to look (SKEIN-826). **Two failures everyone has learned to expect is how a switch
stops being run at all** (SKEIN-647, one surface further on).

WHAT IT DECIDES, IN ONE SENTENCE. A refusal coming out of a test binary that declares nothing this
machine lacks is a build failure; a refusal out of a binary this machine cannot fully host is
reported and nothing more — except in a run handed over in `$SKEIN_NOSKIP_FROM`, which is CI's, and
where every refusal is a failure (SKEIN-2009, below).

WHERE A REFUSAL COMES FROM, AND WHY THAT IS NOT A GUESS. `common::skip` and `testutil::skip` are
`#[track_caller]`, so the panic names the GUARD's own file and line —
`SKIPPED at tests/skein_job.rs:<line>: <the guard's reason>`. A site
under `src/` is the `--lib` binary (`common::LIB`), a site in `tests/<name>.rs` — or in any file of
`tests/<name>/` beside a `main.rs` — is the `<name>` binary. Anything else is attributed to nothing
and therefore blocks nothing — said out loud rather than assumed. That includes a site in another
workspace package: the warden package had one test binary of its own, mapped here from SKEIN-1148,
and SKEIN-1515 deleted it, so the mapping went too (SKEIN-1935) rather than stay untested.

NOTHING IS DECLARED HERE. Some guards ask the machine something no tool name can express: whether
`/sys/fs/cgroup` will give this run a subtree of its own, whether mode bits bind this user, whether
there is a `/proc`. Those used to be excused here, in
a table called `ENVIRONMENTAL`, one row per test — one file away from the guard, and excusing the
whole test body on every machine, so a machine that HAD the capability and skipped anyway was
excused too. Each is now a CAPABILITY in `common::REQUIREMENTS`, a `Tool` carrying the probe that
answers it (SKEIN-898), and is asked of this machine like any other requirement: where it is absent
the binary is reported, and where it is present a skip in that binary is a failure.

REFUSES TO RUN RATHER THAN PASS QUIETLY, in every derivation it makes:

  * the requirements come from `tests/common/mod.rs`. Deriving no entries, or one that declares no
    tools, means the reader broke — exit 2, not 0, because a scope derived from nothing would mark
    every binary hostable and turn every legitimate skip into a red.
  * the PROBES are the ones that file uses, because they are READ OUT OF IT. Which declared names
    are capabilities rather than PATH lookups is the `probe:` field of the `common::Tool` each one
    is declared as, and the command that probe runs is read from its body — see `capabilities()`.
    Nothing about `bwrap` or `chromium` is written down here. A `Tool` this cannot read, a probe
    naming a function that is not in that file, or a body it cannot parse, all mean this would be
    answering a different question than the guards do — exit 2.
  * and the RUN has to have happened. cargo-nextest's `Summary` line is the positive evidence, and
    without it this reports **Unknown** and fails rather than reading an
    all-clear into a silence (SKEIN-826). A `tools/gates.sh` exit code documented there as
    neither-a-pass-nor-a-failure is reported as a REFUSAL and does NOT fail, because that is that
    script's own contract — and WHICH codes those are is asked of that script rather than
    remembered here (`tools/gates.sh --exit-codes`, SKEIN-945). This used to be the literal tuple
    `(3, 4)`, which never learned about exit 5 or exit 6 and would have failed the build on either.
    Deriving nothing, or a set with no refusals in it, would make every refusal a red again — so
    that refuses too, like every other derivation above.

A RUN THAT JUDGED ITS SKIPS MUST NOT READ GREEN OVER ITS FAILURES (SKEIN-1273). Under the switch a
skip is a panic, so the run's exit status cannot tell a skip from a broken test, and this gate used
to look only at the skips. That was fine while the run it judged was its own and the `test` job ran
the suite beside it. It is not fine now that CI judges the coverage job's run instead of paying for
a third: a run whose failing tests nobody looked at is the coverage job's old `--ignore-run-fail`
green over again. So every test that failed is read out of the log and sorted — a skip's panic
says `SKIPPED at` on the line after `panicked at`, and anything else is a failure this gate
reports and fails on, a test whose process a signal ended included. So is a test the `Summary` line
does not count as passed and no failure names: it cannot be shown to be a skip.

IN A FULL `tools/gates.sh` RUN A SKIPPED TIER FAILS (SKEIN-1555). "Reported and nothing more" is
how cb262d49 reached master red: a fresh worktree had no browser packages, `browser_suites` was a
binary this machine could not host, and its skips were reported under a green. So when a full run
names its receipt in `$SKEIN_GATES_RECEIPT`, a skip in a binary this machine cannot host fails this
gate, unless the receipt carries an `allow-skip` line for that binary — which `tools/gates.sh`
writes from `$SKEIN_GATES_ALLOW_SKIP='<tier>:<reason>'` — and what was allowed, refused or left
unused goes back into that receipt (`judge_tiers`). `tools/gates.sh run noskip-check`, which is
what CI calls, unsets the variable, so CI judges exactly as before.

WHERE THE RUN COMES FROM. With `$SKEIN_NOSKIP_FROM` unset, this runs the suite itself, as it always
has — what a local `tools/gates.sh` does. With it set to a log, it judges that log instead, and runs
nothing: that is how CI's `coverage` job hands over the run `tools/coverage-check.py rust
--no-skip-log` made, so the suite runs once for both numbers. An environment variable rather than a
flag because CI calls this as `tools/gates.sh run noskip-check`, which takes no arguments. The log
must begin with the line that tool writes naming `SKEIN_TESTS_NO_SKIP=1`, or this refuses: a run
made without the switch has no skip panics in it, and judged here it would read as a run in which
nothing skipped.

A HANDED-OVER RUN FAILS ON EVERY SKIP (SKEIN-2009). Under the switch a skip is a failing test, and
the runner counts it as one. "Reported and nothing more" left CI's `coverage` job green over exactly such
a failure on every push: `tests/usage.rs` declared a capability, a named corpus of transcripts, that
no runner has, so its guard's panic was filed under "reported, not counted" while the run
said FAILED. The machine a handed-over log comes from is the one the suite is judged on, so nothing
there is excused: a skip in a binary it cannot host, or one attributed to no binary at all, fails
the gate beside the ones it has no excuse for. A tier that cannot run on CI has to be made runnable
there, not reported. A full `tools/gates.sh` run, which hands its log over with a receipt, is judged
by its receipt instead, as the next paragraph says.

  python3 tools/noskip-check.py            derive, run, judge — what a local run calls
  SKEIN_NOSKIP_FROM=<log> python3 tools/noskip-check.py
                                           derive, judge that log — what CI calls
  python3 tools/noskip-check.py --scope    print the derivation and stop, running nothing
"""

import os
import re
import shlex
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rustcut  # noqa: E402 — the one cutter every gate shares, self-checked at import

COMMON = "tests/common/mod.rs"
USAGE = (
    "usage: python3 tools/noskip-check.py [--scope] [<worktree>]\n"
    "       --scope prints the derivation and runs nothing"
)

class Refusal(Exception):
    """This gate cannot answer the question it exists to answer. Exit 2, never 0."""


# ---------------------------------------------------------------------------------------------
# Deriving the scope: what each binary needs, and what this machine has
# ---------------------------------------------------------------------------------------------


def read(root, rel):
    path = os.path.join(root, rel)
    try:
        with open(path, encoding="utf-8") as fh:
            return fh.read()
    except OSError as exc:
        raise Refusal(f"cannot read {rel}: {exc}") from exc


# One `pub const <NAME>: Tool = Tool { name: "…", probe: None | Some(<fn>) };` in
# `tests/common/mod.rs`. THE `probe:` FIELD IS THE WHOLE DISCRIMINATOR, and that is what SKEIN-915
# changed: it used to be the parameter list of a function whose NAME began with the tool's, which
# meant a deleted probe left a name that read exactly like `jq` and was silently probed with
# `command -v` (SKEIN-899, reintroduced). A declaration cannot be silent — `None` is somebody
# writing "PATH is the right question here", and a probe that has been deleted does not compile.
TOOL_CONST = re.compile(
    r"(?m)^pub const ([A-Za-z0-9_]+)\s*:\s*Tool\s*=\s*Tool\s*\{(.*?)\}\s*;", re.S
)


def tool_consts(src):
    """`{CONST: (tool name, probe function or None)}`, read out of `tests/common/mod.rs`.

    Refuses rather than guessing, because every wrong answer here is the same wrong answer: a
    capability quietly probed with `command -v`, which under-blocks in silence.
    """
    out = {}
    for konst, body in TOOL_CONST.findall(src):
        name = re.search(r'name\s*:\s*"([^"]+)"', body)
        if not name:
            raise Refusal(
                f"{COMMON} declares the tool `{konst}` with no readable `name:` — read: {body!r}"
            )
        probe = re.search(r"probe\s*:\s*(None|Some\(\s*([A-Za-z0-9_]+)\s*\))", body)
        if not probe:
            raise Refusal(
                f"{COMMON} declares the tool `{konst}` with a `probe:` that is neither `None` nor "
                f"`Some(<function>)` — read: {body!r}. A probe this cannot read must not be taken "
                f"for an absent one: that would put `{name.group(1)}` back on `command -v`"
            )
        out[konst] = (name.group(1), probe.group(2))
    if not out:
        raise Refusal(
            f"{COMMON} declares no `pub const …: Tool` at all, so either every requirement was "
            "deleted or this reader has stopped matching the declaration — in which case every "
            "capability falls back to `command -v` and under-blocks in silence, which is exactly "
            "what carrying the probe in the declaration (SKEIN-915) exists to end"
        )
    named = {}
    for konst, (name, _) in out.items():
        if name in named:
            raise Refusal(
                f"{COMMON} declares `{name}` twice, as `{named[name]}` and as `{konst}`, and which "
                "of the two answers for that name is not this file's to decide"
            )
        named[name] = konst
    return out


def requirements(root):
    """`(lib_binary_name, {binary: [tool, ...]}, {CONST: (tool, probe)})`, out of `tests/common/mod.rs`.

    Comments are cut first — the list carries several, and one of them names tools in prose.
    """
    src = rustcut.uncommented(read(root, COMMON))

    lib = re.search(r'pub const LIB:\s*&str\s*=\s*"([^"]+)"', src)
    if not lib:
        raise Refusal(
            f"{COMMON} no longer defines `LIB`, so the name of the library's test binary — the "
            "one thing here that is not a tests/*.rs — cannot be derived"
        )

    block = re.search(
        r"pub const REQUIREMENTS:[^=]*=\s*&\[(.*?)\n\];",
        src,
        re.S,
    )
    if not block:
        raise Refusal(
            f"{COMMON} no longer holds a `REQUIREMENTS` list this can read, so there is no scope "
            "to derive. Every binary would look hostable and every skip would become a red."
        )

    consts = tool_consts(src)
    found = {}
    for name, entries in re.findall(
        r'\(\s*(LIB|"[A-Za-z0-9_]+")\s*,\s*&\[([^\]]*)\]', block.group(1)
    ):
        binary = lib.group(1) if name == "LIB" else name.strip('"')
        tools = []
        for word in re.findall(r"[A-Za-z0-9_]+", entries):
            if word not in consts:
                raise Refusal(
                    f"`REQUIREMENTS` declares `{binary}` needing `{word}`, which is not one of the "
                    f"`Tool` constants in {COMMON} ({sorted(consts)}). A requirement this cannot "
                    "resolve is one whose probe this cannot read"
                )
            tools.append(consts[word][0])
        found[binary] = tools

    if len(found) < 2:
        raise Refusal(
            f"read {len(found)} entries out of `REQUIREMENTS` in {COMMON}, which is not a list — "
            "the reader has stopped matching its shape"
        )
    for binary, tools in found.items():
        if not tools:
            raise Refusal(
                f"`REQUIREMENTS` declares `{binary}` needing nothing, which this reader cannot "
                "tell apart from a parse that lost the tools"
            )
    return lib.group(1), found, consts


# A `pub fn` in `tests/common/mod.rs` that answers yes-or-no about this machine. Which of them is a
# capability probe is NOT decided here — `common::Tool` names it in its `probe:` field (SKEIN-915).
# This only finds the function the field named, and the parameter list is kept because a probe that
# has grown one asks about any name and can no longer answer for one: `have(tool: &str)` takes the
# name of the thing to look for; `bwrap_works()` takes nothing. See `capabilities()`.
PROBE_FN = re.compile(r"(?m)^pub fn ([A-Za-z0-9_]+)\(([^)]*)\)\s*->\s*bool\s*\{")

# `\n`, `\t`, … inside a Rust string literal. A `\` before a newline is the CONTINUATION and is
# handled separately, because it eats the newline and the next line's indentation rather than
# standing for a character — which is how `chromium_ready`'s node script is written.
ESCAPES = {"n": "\n", "r": "\r", "t": "\t", "0": "\0", "\\": "\\", '"': '"', "'": "'"}


def rust_string(lit, where):
    """The VALUE of a Rust string literal, given its source text including the quotes."""
    if lit.startswith(("r", "br")):
        hashes = lit[lit.index('"') - 1 :].split('"')[0]
        return lit[lit.index('"') + 1 : len(lit) - 1 - len(hashes)]
    body = lit[2:-1] if lit.startswith("b") else lit[1:-1]
    out, i = [], 0
    while i < len(body):
        if body[i] != "\\":
            out.append(body[i])
            i += 1
            continue
        nxt = body[i + 1 : i + 2]
        if nxt == "\n":
            i += 2
            while i < len(body) and body[i] in " \t\r\n":
                i += 1
            continue
        if nxt in ESCAPES:
            out.append(ESCAPES[nxt])
            i += 2
            continue
        raise Refusal(
            f"{where} contains the escape `\\{nxt}`, which this reader cannot decode — it would "
            "then run a command that is not the one the guard runs"
        )
    return "".join(out)


def literals_between(text, start, end, where):
    """Every string literal in `text[start:end]`, in source order, decoded.

    Tokenised with `rustcut.skip_token` rather than matched with a regex, so a `"` inside a char
    literal or a raw string cannot open one.
    """
    out, i = [], start
    while i < end:
        past = rustcut.skip_token(text, i)
        if past is not None and past > i:
            tok = text[i:past]
            if '"' in tok[:3]:
                out.append(rust_string(tok, where))
            i = past
            continue
        i += 1
    return out


def closes(text, start, opening, closing, where):
    """Index of the `closing` matching the first `opening` at or after `start`."""
    try:
        i = text.index(opening, start)
    except ValueError as exc:
        raise Refusal(f"{where}: expected a `{opening}` and there is none") from exc
    depth, j, n = 0, i, len(text)
    while j < n:
        past = rustcut.skip_token(text, j)
        if past is not None and past > j:
            j = past
            continue
        if text[j] == opening:
            depth += 1
        elif text[j] == closing:
            depth -= 1
            if depth == 0:
                return i + 1, j
        j += 1
    raise Refusal(f"{where}: a `{opening}` opened at {i} and never closes")


def probe_command(root, fn, body):
    """`(argv, cwd)` — the command a capability probe's BODY runs, read out of that body.

    The alternative was to write the two commands down here beside the two names. That is the
    second hand-kept list this file's header argues against, one surface in: `bwrap --dev-bind`
    and the node script are facts about `tests/common/mod.rs`, and a copy of a fact is a thing
    that drifts from it. So the body is parsed — `Command::new`, `.arg`/`.args`, and the
    `.current_dir` that makes `chromium_ready` resolve Playwright from `tests/ui` and not from the
    repository root — and a body this cannot parse is a REFUSAL rather than a fallback to
    `command -v`, which would be exactly the under-blocking SKEIN-899 was about.
    """
    where = f"{COMMON}::{fn}"
    at = body.find("Command::new(")
    if at < 0:
        raise Refusal(
            f"{where} is a capability probe and does not run a `Command`, so this cannot ask the "
            "machine what that guard asks"
        )
    lo, hi = closes(body, at, "(", ")", where)
    program = literals_between(body, lo, hi, where)
    if len(program) != 1:
        raise Refusal(
            f"{where} does not name its program as a single string literal, so the command this "
            f"would run is a guess (read: {program})"
        )
    argv = [program[0]]
    for m in re.finditer(r"\.args?\(", body):
        lo, hi = closes(body, m.start(), "(", ")", where)
        args = literals_between(body, lo, hi, where)
        if not args:
            raise Refusal(
                f"{where} passes an argument this reader cannot read as a string literal — the "
                f"command it would run is not the command the guard runs: {body[m.start():hi]!r}"
            )
        argv += args

    cwd = root
    dir_at = body.find(".current_dir(")
    if dir_at >= 0:
        lo, hi = closes(body, dir_at, "(", ")", where)
        parts = literals_between(body, lo, hi, where)
        if not parts or parts[0] != "CARGO_MANIFEST_DIR":
            raise Refusal(
                f"{where} sets a working directory this reader cannot resolve to a path in the "
                f"worktree (read: {parts}). `chromium_ready` asks from `tests/ui` because that is "
                "where `node_modules` is, and asking from the root reports `not installed` on a "
                "machine that has the browser"
            )
        cwd = os.path.join(root, *parts[1:])
    return argv, cwd


def capabilities(root, consts):
    """`{tool: (argv, cwd)}` — the capabilities, and the command each one's probe runs.

    `REQUIREMENTS` is a list of `common::Tool`s and most of them are tools on PATH, asked with
    `have()`, which is `command -v`. Some are not. `bwrap` installs cleanly on `ubuntu-24.04` and is
    then refused the user namespace it needs, Playwright's `chromium` lives in a cache and is never
    on PATH at all, and since SKEIN-898 some are not tools of any kind — whether mode bits bind this
    user, whether there is a `/proc` — and were excused guard by guard in a table here until then. Probing either with `command -v` answers a different question from the one
    the suite's own guard asks — which left two tests dead on CI for 27 days (SKEIN-549) and then
    left the whole browser tier report-only on the runner that installs the browser on purpose
    (SKEIN-899).

    **Which names those are is a FIELD, not a naming convention** (SKEIN-915). Until then a
    capability was a name in `REQUIREMENTS` beside a nullary `pub fn <tool>_<verb>() -> bool`, and
    this function rediscovered the pair from those two spellings — a rule that reads what is there
    and can say nothing about what is not. Deleting `chromium_ready` left `chromium` a name
    indistinguishable from `jq`, this fell back to `command -v chromium`, and the browser tier went
    back to report-only with no gate able to see it. Now `Tool { name: "chromium", probe:
    Some(chromium_ready) }` says it, the deletion does not compile, and `<tool>_<verb>` means
    nothing here: the probe is whatever the field names.

    **It refuses rather than guessing**, in every direction it can be wrong:

      * a `probe:` it cannot read, or a `Tool` it cannot read, is a refusal — see `tool_consts`. A
        capability read as an absent probe is the whole defect.
      * a probe naming a function that is not a nullary `pub fn … -> bool` in that file is a
        refusal. The compiler would have refused the same declaration, so what this catches is a
        READER that has drifted — and a reader that cannot see a probe probes with `command -v`.
      * and a body it cannot read is a refusal — see `probe_command`.
    """
    src = rustcut.uncommented(read(root, COMMON))
    nullary = {
        m.group(1): m for m in PROBE_FN.finditer(src) if not m.group(2).strip()
    }

    out = {}
    for konst, (tool, fn) in sorted(consts.items()):
        if fn is None:
            continue
        m = nullary.get(fn)
        if m is None:
            takes_a_name = sorted(
                x.group(1) for x in PROBE_FN.finditer(src) if x.group(2).strip()
            )
            raise Refusal(
                f"`{konst}` says `{tool}` is answered by `{fn}()`, and {COMMON} holds no nullary "
                f"`pub fn {fn}() -> bool`. The nullary ones it can see are {sorted(nullary)} and "
                f"the ones taking an argument are {takes_a_name}. Either that probe has grown a "
                "parameter — it then asks about any name and cannot answer for one — or this "
                "reader has stopped matching, and a probe it cannot find is a capability probed "
                "with `command -v`, which is the SKEIN-899 under-blocking"
            )
        lo = src.index("{", m.end() - 1)
        out[tool] = probe_command(root, fn, src[lo : rustcut.end_of_block(src, lo)])

    if "command -v {tool}" not in src:
        raise Refusal(
            f"{COMMON}'s `have()` no longer asks `command -v {{tool}}`, so this prober no longer "
            "asks what the guards ask about every name that is NOT a capability"
        )
    for tool, _ in consts.values():
        if tool not in out and not re.fullmatch(r"[A-Za-z0-9_.+-]+", tool):
            raise Refusal(
                f"`REQUIREMENTS` names `{tool}`, which is not a tool name this can safely probe"
            )
    return out


def probe(tool, caps):
    """Is this capability here, asked of this machine, now — the way the suite's own guard asks."""
    if tool in caps:
        cmd, cwd = caps[tool]
    else:
        cmd, cwd = ["sh", "-c", f"command -v {tool} >/dev/null 2>&1"], None
    try:
        return (
            subprocess.run(
                cmd, cwd=cwd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
            ).returncode
            == 0
        )
    except OSError:
        return False


# ---------------------------------------------------------------------------------------------
# Reading the run
# ---------------------------------------------------------------------------------------------

# cargo-nextest indents what a failing test printed.
REFUSED = re.compile(r"(?m)^ *SKIPPED at ([^\s:]+):(\d+): (.*)$")

# The variable that hands this gate a run instead of having it make one, and the text the first line
# of such a log must carry. `tools/coverage-check.py` writes that line; this is the other half of
# the same contract, and a log without it is refused rather than judged.
FROM_ENV = "SKEIN_NOSKIP_FROM"
NO_SKIP_MARK = "SKEIN_TESTS_NO_SKIP=1"

# How cargo-nextest reports a run (SKEIN-2121): `Starting N tests across B binaries`, then a line for
# each test as it ends, its status right-aligned in twelve columns,
#
#         PASS [   0.012s] (  1/  2) skein util::tests::a_name
#         FAIL [   0.100s] (  2/  2) skein::server asks::an_ask
#
# with what a failing test printed under its line, indented, and at the end
# `Summary [ 81.1s] N tests run: P passed, F failed, S skipped`, then the failures' lines again.
STARTING = re.compile(r"(?m)^ *Starting \d+ tests? across (\d+) binar")
SUMMARY = re.compile(r"(?m)^ *Summary \[ *[\d.]+s\] +(?:\d+/)?(\d+) tests? run: (\d+) passed")
STATUS = re.compile(r"(?m)^(?=.{12} \[) *([A-Z]\S*(?: \S+)*) \[[> ]*[\d.]+s\] (?:\( *\d+/ *\d+\) )?(\S+ .+)$")
# The statuses that are no failure. A name this does not know is one, a signal's (`SIGKILL`) included.
NO_FAILURE = ("PASS", "LEAK", "SLOW")
# The thread id in brackets is newer libtest's (`thread 'name' (2415581) panicked at …`), and older
# releases print none, so it is optional rather than assumed either way.
PANIC_LINE = re.compile(r"^thread '.*'(?: \(\d+\))? panicked at .*:$")
# The runner colours its lines on a GitHub runner, where cargo is told to, so the log is read with
# the colour taken out, or a line-anchored pattern misses it.
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def read_given_log(path):
    """The log `$SKEIN_NOSKIP_FROM` names, refused unless it says it was made under the switch."""
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            text = fh.read()
    except OSError as exc:
        raise Refusal(f"${FROM_ENV} names {path}, which cannot be read: {exc}") from exc
    first = text.split("\n", 1)[0]
    if NO_SKIP_MARK not in first:
        raise Refusal(
            f"${FROM_ENV} names {path}, whose first line does not say the run was made under "
            f"`{NO_SKIP_MARK}` (it says {first[:200]!r}). Without the switch a skip returns quietly "
            f"instead of panicking, so judging this log would report nothing skipped whatever did."
        )
    return text


def failed_tests(log):
    """`(not_skips, unmatched)` — what in the run failed for a reason that is not a skip.

    `not_skips` names each test that failed with no skip panic in what it printed; `unmatched` is how
    many tests the `Summary` lines do not count as passed beyond the failures there are to read.
    """
    # The failures are named again after the summary, and once is enough.
    told = SUMMARY.split(log)[0]
    lines = list(STATUS.finditer(told))
    not_skips, failed = [], 0
    for i, line in enumerate(lines):
        if line.group(1) in NO_FAILURE:
            continue
        failed += 1
        end = lines[i + 1].start() if i + 1 < len(lines) else len(told)
        body = [said.strip() for said in told[line.end():end].splitlines()]
        skipped = any(
            PANIC_LINE.match(said) and n + 1 < len(body) and body[n + 1].startswith("SKIPPED at ")
            for n, said in enumerate(body)
        )
        if not skipped:
            not_skips.append(line.group(2))
    counted = sum(int(ran) - int(passed) for ran, passed in SUMMARY.findall(log))
    return not_skips, max(0, counted - failed)


def attribute(root, path, lib):
    """Which test binary does a guard at `path` belong to? `None` when that cannot be answered.

    `src/**` is the library's binary, `tests/<name>.rs` is `<name>`, and so is every file of a
    `tests/<name>/` that holds a `main.rs` — cargo builds that directory as the one `<name>` binary
    (SKEIN-1109/1110 split two suites that way). A guard in `tests/common/` is compiled into every
    integration binary and belongs to none of them — it has no `main.rs`, which is the difference —
    so it is attributed to nothing, and a site attributed to nothing blocks nothing — outside a
    handed-over run, where every skip fails (SKEIN-2009).
    """
    if not os.path.exists(os.path.join(root, path)):
        return None
    if path.startswith("src/"):
        return lib
    m = re.fullmatch(r"tests/([A-Za-z0-9_]+)\.rs", path)
    if m:
        return m.group(1)
    m = re.fullmatch(r"tests/([A-Za-z0-9_]+)/[A-Za-z0-9_]+\.rs", path)
    if m and os.path.exists(os.path.join(root, "tests", m.group(1), "main.rs")):
        return m.group(1)
    return None


def non_verdict_codes(root):
    """`{code: what it means}` — the `tools/gates.sh` exit codes that are refusals, read from it.

    **This was a copy, and a copy of a set like this goes stale in one direction only: silently.**
    It read `status in (3, 4)`, written when 3 and 4 were all there was. `tools/gates.sh` grew exit
    5 (a gate's interpreter is missing, SKEIN-938) and exit 6 (a gate's artefacts are not on disk,
    SKEIN-941), and this file learned about neither — so a run REFUSED at either fell through to
    "the run reported on no test binary at all" and failed the build. That is the refusal rendered
    as exactly the red it exists to prevent, one layer up from the defect, which is the shape those
    codes were added to stop.

    Adding `5, 6` here would have fixed today and been wrong again at 7. The tuple was the defect,
    not its contents (SKEIN-945), so the set is asked of the script that owns it, whose header list
    is where a person adding a refusal already writes one down.

    Refuses rather than returning an empty set, like every other derivation in this file: a set
    with no refusals in it turns every refusal back into a red, and "gates.sh never refuses" and
    "I could not read what gates.sh refuses at" print the same nothing unless one of them says so.
    """
    path = os.path.join(root, "tools/gates.sh")
    try:
        proc = subprocess.run(
            [path, "--exit-codes"],
            cwd=root,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
    except OSError as exc:
        raise Refusal(f"cannot run `{path} --exit-codes`: {exc}") from exc
    if proc.returncode != 0:
        raise Refusal(
            f"`tools/gates.sh --exit-codes` exited {proc.returncode} and said: "
            f"{proc.stderr.strip() or '(nothing)'}"
        )
    codes = {}
    for line in proc.stdout.splitlines():
        parts = line.split("|", 2)
        if len(parts) != 3 or not parts[0].isdigit():
            raise Refusal(
                f"`tools/gates.sh --exit-codes` printed a line this cannot read: {line!r}"
            )
        if parts[1] == "refused":
            codes[int(parts[0])] = parts[2]
    if not codes:
        raise Refusal(
            "`tools/gates.sh --exit-codes` named no refusal at all. Believing that would make "
            "every refusal it can produce a build failure here, which is the whole of SKEIN-945."
        )
    return codes


def run_suite(root):
    """`SKEIN_TESTS_NO_SKIP=1 tools/gates.sh run test` — the `test` gate's own command, not a copy.

    The command is written down in `tools/gates.sh` and nowhere else, which is the point of that
    file. This gate adds one environment variable to it.
    """
    env = dict(os.environ, SKEIN_TESTS_NO_SKIP="1")
    proc = subprocess.run(
        [os.path.join(root, "tools/gates.sh"), "run", "test"],
        cwd=root,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    return proc.returncode, proc.stdout


# ---------------------------------------------------------------------------------------------
# The report
# ---------------------------------------------------------------------------------------------


# A full `tools/gates.sh` run names its receipt here (SKEIN-1555); `run <name>`, which CI calls,
# unsets it. With it, a skip in a tier this machine cannot host stops being report-only: it FAILS,
# unless the receipt carries an `allow-skip <tier> "<reason>"` line, which `tools/gates.sh` wrote
# from `$SKEIN_GATES_ALLOW_SKIP` — parsed there, once, and only read here.
RECEIPT_ENV = "SKEIN_GATES_RECEIPT"
ALLOW_ENV = "SKEIN_GATES_ALLOW_SKIP"
ALLOW_LINE = re.compile(r'^allow-skip ([A-Za-z0-9_-]+) "(.*)"$')


def judge_tiers(skipped_tiers, out):
    """The tiers that skipped with no allow, in a full run; `[]` outside one.

    Each skipped tier and each allow is written back into the receipt as a `skip …` line, which
    `tools/gates.sh` prints after the gates. Every one of those lines ends in `.` or a quote, never
    in a gate line's `ok` or `FAILED`, which `--verify` counts. An allow for a tier that did not
    skip is reported as unused — accepting it silently would let a stale allow outlive its reason.
    """
    receipt = os.environ.get(RECEIPT_ENV)
    if not receipt:
        return []
    try:
        with open(receipt, encoding="utf-8") as fh:
            text = fh.read()
    except OSError as exc:
        raise Refusal(f"${RECEIPT_ENV} names {receipt}, which cannot be read: {exc}") from exc
    allows = {}
    for line in text.splitlines():
        if line.startswith("allow-skip "):
            m = ALLOW_LINE.match(line)
            if not m or not m.group(2).strip():
                raise Refusal(
                    f"the receipt {receipt} carries an allow this cannot read: {line!r}. "
                    "`tools/gates.sh` writes them; one it did not write is not an allow"
                )
            allows[m.group(1)] = m.group(2)

    said, refused = [], []
    for tier in sorted(skipped_tiers):
        n = len(skipped_tiers[tier])
        if tier in allows:
            said.append(f'skip {tier} allowed, {n} test(s) skipped: "{allows[tier]}"')
        else:
            said.append(f"skip {tier} REFUSED, {n} test(s) skipped and no allow names it.")
            refused.append(tier)
    for tier in sorted(set(allows) - set(skipped_tiers)):
        said.append(f'skip {tier} allow unused, the tier did not skip: "{allows[tier]}"')
    try:
        with open(receipt, "a", encoding="utf-8") as fh:
            fh.write("".join(line + "\n" for line in said))
    except OSError as exc:
        raise Refusal(f"cannot write what this found into the receipt {receipt}: {exc}") from exc

    out.append("")
    out.append(
        f"**A full gate run** (`${RECEIPT_ENV}`): a skipped tier fails it unless `${ALLOW_ENV}` "
        "named that tier with a reason (SKEIN-1555)."
    )
    for line in said:
        out.append(f"- {line}")
    if not said:
        out.append("- no tier skipped, and no allow was given.")
    return refused


def emit(lines):
    text = "\n".join(lines)
    print(text)
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as fh:
            fh.write(text + "\n")


def main(argv):
    scope_only = "--scope" in argv
    rest = [a for a in argv if a != "--scope"]
    if len(rest) > 1:
        print(USAGE, file=sys.stderr)
        return 2
    root = os.path.abspath(rest[0]) if rest else os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

    lib, declared, consts = requirements(root)
    tools = sorted({t for ts in declared.values() for t in ts})
    caps = capabilities(root, consts)
    present = {t: probe(t, caps) for t in tools}

    # Derived BEFORE the suite runs: a set this cannot read is worth knowing about in a second
    # rather than after a full no-skip run (SKEIN-945).
    refused = non_verdict_codes(root)

    missing = {b: [t for t in ts if not present[t]] for b, ts in declared.items()}
    hostable = sorted(b for b, m in missing.items() if not m)
    unhostable = sorted(b for b, m in missing.items() if m)

    if scope_only:
        print(f"tools this suite declares, asked of this machine ({len(tools)}):")
        for tool in tools:
            how = "command -v"
            if tool in caps:
                argv, cwd = caps[tool]
                at = "" if cwd == root else f" in {os.path.relpath(cwd, root)}"
                said = shlex.join(argv)
                how = f"capability{at}: {said if len(said) <= 64 else said[:61] + '…'}"
            print(f"  {'present' if present[tool] else 'ABSENT '}  {tool}  [{how}]")
        print()
        print(
            f"{len(caps)} of those are CAPABILITIES, read from the `probe:` field of the "
            f"`common::Tool` each one is declared as in {COMMON} rather than declared here: "
            f"{', '.join(sorted(caps))}"
        )
        print()
        print(f"binaries this machine can fully host, where a skip is a FAILURE ({len(hostable)}):")
        for b in hostable:
            print(f"  {b} — declares {declared[b]}")
        others = sorted(
            os.path.splitext(f)[0]
            for f in os.listdir(os.path.join(root, "tests"))
            if (f.endswith(".rs") or os.path.exists(os.path.join(root, "tests", f, "main.rs")))
            and os.path.splitext(f)[0] not in declared
        )
        print(f"  and {len(others)} binaries that declare nothing: {', '.join(others)}")
        print()
        print(f"binaries this machine cannot fully host, report-only ({len(unhostable)}):")
        for b in unhostable:
            print(f"  {b} — missing {missing[b]}")
        print()
        print(
            f"`tools/gates.sh` exit codes that are refusals rather than verdicts, read from its "
            f"own header ({len(refused)}): {', '.join(str(c) for c in sorted(refused))}"
        )
        return 0

    given = os.environ.get(FROM_ENV)
    if given:
        # Judged, not run: `status` is no exit code of `tools/gates.sh`, so no refusal can match it.
        status, log, logpath = None, read_given_log(given), given
    else:
        status, log = run_suite(root)
        logpath = os.path.join(os.environ.get("RUNNER_TEMP", "/var/tmp"), "noskip.log")
        try:
            with open(logpath, "w", encoding="utf-8") as fh:
                fh.write(log)
        except OSError:
            logpath = "(not written)"
    log = ANSI.sub("", log)

    # None without a summary: a run that stopped before it is not one that can be judged.
    binaries = sum(int(n) for n in STARTING.findall(log)) if SUMMARY.search(log) else 0
    out = ["### What this run skipped, and what that costs"]

    # No test binary reported, so there is nothing to read a verdict out of — and the one thing
    # that must not happen here is reading an all-clear into that silence, which is what this step
    # did until SKEIN-826. It is a FAILURE: the switch asked for a run and did not get one.
    #
    # The exception is a code `tools/gates.sh` documents as neither a pass nor a failure. WHICH
    # codes those are is read from that script (`non_verdict_codes`) and not remembered here, which
    # is SKEIN-945: the literal `(3, 4)` that used to be on this line never learned about exit 5 or
    # exit 6 and would have failed the build on either.
    #
    # `run` mode exits with the gate's own status, so it normally carries cargo's rather than any of
    # them; they are honoured anyway, because the alternative is this gate deciding that a refusal
    # is a red, one layer up from the defect it exists for.
    if status in refused or binaries == 0:
        if status in refused:
            # **Said differently from the silence below it, and the difference is the point.** "the
            # run reported on no test binary at all" tells a reader the switch asked for a run and
            # did not get one, which sends them to the SUITE. A refusal is not that: gates.sh
            # declined on purpose and named the missing interpreter, or the full disk. Wearing the
            # Unknown wording, a deliberate refusal misdirects in the expensive direction.
            out.append(f"**Refused, not run — `tools/gates.sh` exited {status} on purpose.**")
            out.append(f"That script documents {status} as: {refused[status]}")
            out.append(
                "Neither a pass nor a failure, so this gate declines to make it one. Nothing here "
                "is a statement about the suite — the refusal below says what stopped the run, "
                "and that is what to act on."
            )
        else:
            said = f"exit {status}" if status is not None else f"read from {logpath}"
            out.append(f"**Unknown — the run reported on no test binary at all** ({said}).")
            out.append(
                "This is NOT an all-clear. The switch asked for a run with no skips and got no run."
            )
        out.append("```")
        out += log.splitlines()[-20:]
        out.append("```")
        out.append(f"Full log: `{logpath}`")
        emit(out)
        return 0 if status in refused else 1

    # A full gate run hands its log over too, and judges a skipped tier against its receipt's
    # allows (`judge_tiers`); the strict rule is for the run handed over without one, which is CI's.
    handed_over = bool(given) and not os.environ.get(RECEIPT_ENV)
    refusals = sorted({(f, int(n), why) for f, n, why in REFUSED.findall(log)})
    findings, reported = [], []
    skipped_tiers = {}
    for path, line, why in refusals:
        binary = attribute(root, path, lib)
        if binary is None:
            reported.append((path, line, why, "belongs to no single test binary"))
        elif missing.get(binary):
            reported.append(
                (path, line, why, f"`{binary}` is missing {missing[binary]} on this machine")
            )
            skipped_tiers.setdefault(binary, []).append((path, line, why))
        else:
            findings.append((path, line, why, binary))

    plural = "binary" if binaries == 1 else "binaries"
    out.append(
        f"Ran {binaries} test {plural} under `SKEIN_TESTS_NO_SKIP=1`. "
        f"{len(hostable)} of the {len(declared)} binaries with declared requirements are fully "
        f"hosted here, and every binary that declares nothing always is — a skip in any of them "
        f"fails this gate."
    )
    if findings:
        out.append("")
        out.append(f"**{len(findings)} skip(s) this machine has no excuse for:**")
        for path, line, why, binary in findings:
            out.append(f"- `{path}:{line}` ({binary}) — {why}")
        out.append("")
        out.append(
            "Every tool `common::REQUIREMENTS` declares for those binaries is present here, so "
            "these guards refused for a reason nothing has written down. Fix what they need, or "
            "declare the requirement."
        )
    if reported and handed_over:
        out.append("")
        out.append(
            f"**{len(reported)} skip(s) in a run handed over in `${FROM_ENV}`**, which is the run the "
            "suite is judged on, so this gate fails on them as well (SKEIN-2009):"
        )
        for path, line, why, because in reported:
            out.append(f"- `{path}:{line}` — {why} ({because})")
    elif reported:
        out.append("")
        out.append(f"**{len(reported)} skip(s) reported, not counted** — this machine cannot host them:")
        for path, line, why, because in reported:
            out.append(f"- `{path}:{line}` — {why} ({because})")
    if not refusals:
        out.append("")
        out.append(f"Nothing: every guard found what it needed, across {binaries} test {plural}.")
    not_skips, unmatched = failed_tests(log)
    if not_skips or unmatched:
        out.append("")
        out.append("**The run also FAILED, and not by skipping** — this gate fails on it (SKEIN-1273):")
        for name in not_skips:
            out.append(f"- `{name}`")
        if unmatched:
            out.append(f"- {unmatched} more test(s) the run does not count as passed, with no output to read")
    refused_tiers = judge_tiers(skipped_tiers, out)
    out.append("")
    out.append(f"Full log: `{logpath}`")
    emit(out)
    # `tools/gates.sh` shows the lines of a failed gate's log that NAME the failure, matching
    # `^error` among others. The report above is markdown for a job summary and matches none of
    # them, so the verdict is said again here in the shape that runner reads.
    for path, line, why, binary in findings:
        print(f"error: {path}:{line} skipped in `{binary}`, which this machine can fully host: {why}",
              file=sys.stderr)
    if handed_over:
        for path, line, why, because in reported:
            print(f"error: {path}:{line} skipped in a handed-over run ({because}): {why}",
                  file=sys.stderr)
    for name in not_skips:
        print(f"error: {name} failed, and not by skipping", file=sys.stderr)
    if unmatched:
        print(f"error: {unmatched} failure(s) in the run that no output names", file=sys.stderr)
    for tier in refused_tiers:
        print(
            f"error: the `{tier}` tier skipped in a full gate run, and no allow names it — it is "
            f"missing {missing[tier]} here. Make it runnable, or run again with "
            f"{ALLOW_ENV}='{tier}:<why this run may skip it>'",
            file=sys.stderr,
        )
    failed = findings or (handed_over and reported) or not_skips or unmatched or refused_tiers
    return 1 if failed else 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except Refusal as exc:
        print(f"error: noskip-check REFUSES TO RUN — {exc}", file=sys.stderr)
        print(
            "    No verdict was reached, and this is not a pass. A scope derived from nothing "
            "would mark every binary hostable.",
            file=sys.stderr,
        )
        sys.exit(2)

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
reported and nothing more.

WHERE A REFUSAL COMES FROM, AND WHY THAT IS NOT A GUESS. `common::skip` and `testutil::skip` are
`#[track_caller]`, so the panic names the GUARD's own file and line —
`SKIPPED at src/fleet/resources.rs:<line>: no box cgroups on this machine to sample`. A site
under `src/` is the `--lib` binary (`common::LIB`), a site in `tests/<name>.rs` — or in any file of
`tests/<name>/` beside a `main.rs` — is the `<name>` binary, and anything else is attributed to nothing and therefore blocks nothing — said out loud
rather than assumed.

THE ONE THING THAT IS DECLARED HERE, AND WHY IT HAS TO BE. `REQUIREMENTS` says what TOOLS a binary
needs, and a handful of guards in this tree ask the machine something a tool name cannot express:
whether `/sys/fs/cgroup/skein` exists, whether this run is root, whether the login shell keeps PATH,
whether there is a `/proc`. Those are legitimate refusals on a machine that has every declared tool,
so with no declaration they would be permanent reds — and a permanent red is the failure mode at the
top of this file, reintroduced by the thing meant to fix it. `ENVIRONMENTAL` below is that
declaration: one entry per guard, each with its reason, each **checked against the code** — the test
has to still exist and still skip, or this refuses to run. An entry cannot quietly describe a tree
that has moved on, which is the property a bare allow-list lacks. It is a statement about guards in
THIS repository, not about somebody else's runner image, and it is the list that should not exist:
see the note under `ENVIRONMENTAL` for what would delete it.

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
  * the environmental declaration is checked against the source, as above — exit 2.
  * and the RUN has to have happened. `^test result:` is the positive evidence, one line per test
    binary, and with none of them this reports **Unknown** and fails rather than reading an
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
reports and fails on. So does a failed count with no failure block to match it, and a test binary
that died without reporting a result: neither can be shown to be a skip.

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

# ---------------------------------------------------------------------------------------------
# The one declaration in this file
# ---------------------------------------------------------------------------------------------

# Guards that may refuse on a machine holding every tool their binary declares, with the reason
# `REQUIREMENTS` cannot express it. (file, test function, why.)
#
# **What would delete this table.** `REQUIREMENTS` holds `common::Tool`s, each either a name probed
# with `command -v` or a CAPABILITY carrying the probe that answers it, which `bwrap` and `chromium`
# both are. Every entry here is another capability of that shape that has no name yet. Give them one
# — `cgroups`, `not-root`, `login-shell-path`, `proc` — write the `pub fn … -> bool` beside
# `bwrap_works` and `chromium_ready`, declare a `Tool` that names it in its `probe:`, and each row
# here becomes an ordinary requirement that scopes the binary instead of excusing a guard inside it.
# **Nothing here or in `capabilities()` needs teaching the new name**: the probe and the command it
# runs are read out of that file. That is strictly better than this table, because it would also
# make the refusal FAIL on a machine that does have the capability.
ENVIRONMENTAL = [
    (
        "src/fleet/resources.rs",
        "the_load_script_and_its_parser_agree_on_real_cgroups",
        "runs the box-load script against real cgroups, which exist inside a fleet and on no "
        "ordinary runner: the guard asks whether /sys/fs/cgroup/skein is a directory",
    ),
    (
        "src/fleet/fleetlogin.rs",
        "the_login_terminal_brings_the_same_scratch_directory_the_model_call_does",
        "a login shell that rewrites PATH never reaches the stub the test plants, and which shell "
        "that is is a property of the machine rather than of this tree",
    ),
    (
        "src/fleet/resize.rs",
        "a_places_directory_that_cannot_be_listed_fails_the_census",
        "makes a directory unreadable and asks the census to fail on it — root ignores the mode "
        "bits, so the fixture is not unreadable and the test would prove nothing",
    ),
    (
        "tests/git_write_request.rs",
        "a_box_cannot_ask_for_write_access_in_another_boxs_name",
        "the same mode-bit fixture: `running_as_root()` is a uid question, not a tool question",
    ),
    (
        "tests/substrate_request.rs",
        "a_box_cannot_file_a_request_in_another_boxs_name",
        "the same mode-bit fixture, for the request path",
    ),
    (
        "tests/isolation_bwrap/homes.rs",
        "the_npm_prefix_a_box_runs_the_agent_from_is_read_only_inside_it",
        "asks whether a real write lands under /usr/local/share/npm-global (write_lands_under, "
        "SKEIN-1021) rather than reading its mode bits, so it correctly skips on a host that mounts "
        "that path read-only — a fact about how this machine mounted it, not about this tree",
    ),
    (
        "tests/skein_job.rs",
        "a_granted_job_has_its_own_cgroup_is_killed_with_its_box_and_is_measured_at_the_end",
        "makes a cgroup subtree of its own at the top of /sys/fs/cgroup with `sudo -n`, which "
        "works on a host with passwordless sudo and a cgroup v2 root that hands on cpu and memory, "
        "and never inside a box, whose user namespace sudo cannot leave",
    ),
    (
        "tests/usage.rs",
        "the_reader_reproduces_an_independent_tally_of_the_same_transcripts",
        "compares the reader against an oracle taken from a corpus of REAL transcripts, named by "
        "$SKEIN_USAGE_TRANSCRIPT_ROOT — somebody's own box, which is not a tool and cannot be "
        "installed on a runner",
    ),
    (
        "tests/server/fleet.rs",
        "an_uploaded_body_is_on_the_crossings_stdin_and_not_in_its_cmdline",
        "reads /proc/<pid>/cmdline, which is Linux's — the guard asks whether there is a /proc at "
        "all, and the suite is meant to stay runnable where there is not",
    ),
]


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
    `have()`, which is `command -v`. Two are not: `bwrap` installs cleanly on `ubuntu-24.04` and is
    then refused the user namespace it needs, and Playwright's `chromium` lives in a cache and is
    never on PATH at all. Probing either with `command -v` answers a different question from the one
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
# The environmental declaration, held against the code
# ---------------------------------------------------------------------------------------------


def fn_span(text, name):
    """`(first_line, last_line)` of `fn <name>`, 1-based and inclusive, or None.

    Found by INDENT, the way `tests/platform_gates.rs::lib_tests` finds one and for the same
    reason: `src/fleet.rs` embeds whole shell scripts in string literals, and a brace counter that
    does not tokenise Rust ran one span over 11,000 lines there.
    """
    lines = text.splitlines()
    for i, line in enumerate(lines):
        m = re.match(r"(\s*)(?:pub(?:\(\w+\))?\s+)?(?:async\s+)?fn\s+" + re.escape(name) + r"\s*\(", line)
        if not m:
            continue
        close = m.group(1) + "}"
        for j in range(i + 1, len(lines)):
            if lines[j] == close:
                return i + 1, j + 1
        return i + 1, len(lines)
    return None


def calls_skip(body):
    """Is `skip` *called* here — as opposed to `.skip(2)` or `.skip_while(…)`?

    The same two spellings and the same test as `tests/platform_gates.rs::calls_skip`.
    """
    for line in body.splitlines():
        for at in (m.start() for m in re.finditer(re.escape("skip("), line)):
            if at == 0 or not (line[at - 1] in "._" or line[at - 1].isalnum()):
                return True
    return False


def environmental_spans(root):
    """`{(file, first, last): why}` — and each entry proved against the source first."""
    spans = {}
    for path, name, why in ENVIRONMENTAL:
        if not why.strip():
            raise Refusal(f"{path}:{name} is declared environmental with no reason")
        text = read(root, path)
        span = fn_span(text, name)
        if span is None:
            raise Refusal(
                f"this file declares `{name}` in {path} as a guard that may refuse anywhere, and "
                "there is no such test there any more. A declaration that describes a tree which "
                "has moved on is the thing it exists to prevent: delete the entry or fix the name."
            )
        body = "\n".join(text.splitlines()[span[0] : span[1]])
        if not calls_skip(body):
            raise Refusal(
                f"`{name}` in {path} is declared here as a guard that may refuse, and it no longer "
                "skips at all — delete the entry rather than leaving it excusing nothing."
            )
        spans[(path, span[0], span[1])] = why
    return spans


# ---------------------------------------------------------------------------------------------
# Reading the run
# ---------------------------------------------------------------------------------------------

REFUSED = re.compile(r"(?m)^SKIPPED at ([^\s:]+):(\d+): (.*)$")
RESULT = re.compile(r"(?m)^test result:")

# The variable that hands this gate a run instead of having it make one, and the text the first line
# of such a log must carry. `tools/coverage-check.py` writes that line; this is the other half of
# the same contract, and a log without it is refused rather than judged.
FROM_ENV = "SKEIN_NOSKIP_FROM"
NO_SKIP_MARK = "SKEIN_TESTS_NO_SKIP=1"

# How libtest reports a failure: a `---- <name> stdout ----` block holding what the test printed
# and its panic, then per binary `test result: FAILED. P passed; F failed; …`, and cargo's own
# `error: test failed, to rerun pass …` for each binary that failed.
FAILURE_BLOCK = re.compile(r"(?m)^---- (.+) stdout ----$")
FAILED_RESULT = re.compile(r"(?m)^test result: FAILED\. \d+ passed; (\d+) failed;")
FAILED_BINARY = re.compile(r"(?m)^error: test failed, to rerun pass")
# The thread id in brackets is newer libtest's (`thread 'name' (2415581) panicked at …`), and older
# releases print none, so it is optional rather than assumed either way.
PANIC_LINE = re.compile(r"^thread '.*'(?: \(\d+\))? panicked at .*:$")
# Cargo colours its own lines when it thinks a person is reading — on a GitHub runner its
# `error: test failed` arrives as `\x1b[1m\x1b[91merror\x1b[0m: test failed` (run 39863157406) —
# so the log is read with the colour taken out, or a line-anchored pattern misses it.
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
    """`(not_skips, unmatched, died)` — what in the run failed for a reason that is not a skip.

    `not_skips` names each test whose failure block holds no skip panic; `unmatched` is how many
    failures the `test result:` lines count beyond the blocks there are to read; `died` is how many
    binaries cargo says failed beyond those that reported a result at all.
    """
    heads = list(FAILURE_BLOCK.finditer(log))
    not_skips = []
    for i, head in enumerate(heads):
        end = heads[i + 1].start() if i + 1 < len(heads) else len(log)
        body = log[head.end():end]
        # A binary's last block runs on into its summary, which is not the test's output.
        summary = re.search(r"(?m)^(failures:|test result:)", body)
        if summary:
            body = body[: summary.start()]
        lines = body.splitlines()
        skipped = any(
            PANIC_LINE.match(line) and n + 1 < len(lines) and lines[n + 1].startswith("SKIPPED at ")
            for n, line in enumerate(lines)
        )
        if not skipped:
            not_skips.append(head.group(1))
    results = FAILED_RESULT.findall(log)
    unmatched = max(0, sum(int(n) for n in results) - len(heads))
    died = max(0, len(FAILED_BINARY.findall(log)) - len(results))
    return not_skips, unmatched, died


def attribute(root, path, lib):
    """Which test binary does a guard at `path` belong to? `None` when that cannot be answered.

    `src/**` is the library's binary, `tests/<name>.rs` is `<name>`, and so is every file of a
    `tests/<name>/` that holds a `main.rs` — cargo builds that directory as the one `<name>` binary
    (SKEIN-1109/1110 split two suites that way). A guard in `tests/common/` is compiled into every
    integration binary and belongs to none of them — it has no `main.rs`, which is the difference —
    so it is attributed to nothing, and a site attributed to nothing blocks nothing.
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
    spans = environmental_spans(root)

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
        print()
        print(f"guards declared environmental ({len(spans)}):")
        for (path, first, last), why in sorted(spans.items()):
            print(f"  {path}:{first}-{last}  {why}")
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

    binaries = len(RESULT.findall(log))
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
    # `run` mode execs the gate's command and so normally carries cargo's status rather than any of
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

    refusals = sorted({(f, int(n), why) for f, n, why in REFUSED.findall(log)})
    findings, expected, reported = [], [], []
    skipped_tiers = {}
    for path, line, why in refusals:
        binary = attribute(root, path, lib)
        excuse = next(
            (w for (p, a, b), w in spans.items() if p == path and a <= line <= b),
            None,
        )
        if excuse:
            expected.append((path, line, why, excuse))
        elif binary is None:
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
    if reported:
        out.append("")
        out.append(f"**{len(reported)} skip(s) reported, not counted** — this machine cannot host them:")
        for path, line, why, because in reported:
            out.append(f"- `{path}:{line}` — {why} ({because})")
    if expected:
        out.append("")
        out.append(f"**{len(expected)} declared environmental refusal(s):**")
        for path, line, why, excuse in expected:
            out.append(f"- `{path}:{line}` — {why} ({excuse})")
    if not refusals:
        out.append("")
        out.append(f"Nothing: every guard found what it needed, across {binaries} test {plural}.")
    not_skips, unmatched, died = failed_tests(log)
    if not_skips or unmatched or died:
        out.append("")
        out.append("**The run also FAILED, and not by skipping** — this gate fails on it (SKEIN-1273):")
        for name in not_skips:
            out.append(f"- `{name}`")
        if unmatched:
            out.append(f"- {unmatched} more failure(s) counted by `test result:` with no output to read")
        if died:
            out.append(f"- {died} test binar{'y' if died == 1 else 'ies'} that failed without reporting a result")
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
    for name in not_skips:
        print(f"error: {name} failed, and not by skipping", file=sys.stderr)
    if unmatched or died:
        print(f"error: {unmatched + died} failure(s) in the run that no output names", file=sys.stderr)
    for tier in refused_tiers:
        print(
            f"error: the `{tier}` tier skipped in a full gate run, and no allow names it — it is "
            f"missing {missing[tier]} here. Make it runnable, or run again with "
            f"{ALLOW_ENV}='{tier}:<why this run may skip it>'",
            file=sys.stderr,
        )
    return 1 if findings or not_skips or unmatched or died or refused_tiers else 0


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

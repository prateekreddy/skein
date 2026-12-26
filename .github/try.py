#!/usr/bin/env python3
"""Run ONE test, N times, on a GitHub runner, and judge the runs against what was expected.

`.github/workflows/try.yml` calls this; CONTRIBUTING.md, "Trying one test on CI", says how to use it.
It exists so a lane proves a sabotage and loops a flake on the CI runner, the machine the suite is
judged on, rather than on the owner's (SKEIN-1904).

    python3 .github/try.py platform   the kernel and the Landlock ABI, so a skip is explained
    python3 .github/try.py plan       read the request, check it, print it, keep it for `run`
    python3 .github/try.py run        list what the filter names, run it N times, judge, summarise

The request is `.ci-try.toml` at the root of the pushed branch, or, for a `workflow_dispatch`, the
inputs (`TRY_BINARY`, `TRY_FILTER`, `TRY_EXACT`, `TRY_REPEATS`, `TRY_EXPECT` in the environment):

    binary  = "lib"                     # or "skein-server", its own unit tests, or a tests/ binary by
                                        # name: "cli_add_local"
    filter  = "cockpit::tests::the_cockpit_bundle_is_not_stale"  # given after `--`
    exact   = true                      # optional: pass `--exact`, so the filter is one full name
    repeats = 3                         # 1 to 200
    expect  = "pass"                    # or "fail": every run must fail ON A TEST, not a build or skip

or, for one of the cockpit's node unit tests (the `cockpit-tests` gate, SKEIN-1930), `node` in place
of `binary`, and `filter` optional:

    node    = "cockpit/test/ago.test.mjs"  # one file of the gate's `cockpit/test/*.test.mjs`
    filter  = "is not `just now`"       # optional: `node --test --test-name-pattern`, a regex
    exact   = true                      # optional: the filter is one test's whole name, not a regex
    repeats = 3
    expect  = "fail"

or, for one file of skein's plugin tests (`claude plugin test`, which `ci.yml`'s `plugin` job runs
through `tools/plugin-check.sh`), `plugin` in place of `binary`, and `filter` optional:

    plugin  = "src/plugin/tests/ci.test.ts"  # one file of src/plugin/tests/*.test.ts(x)
    filter  = "wakes an idle box"       # optional: a regex over the test names the run prints
    exact   = true                      # optional: the filter is one test's whole name, not a regex
    repeats = 3
    expect  = "fail"

`claude plugin test` takes a folder and runs every test file in it, so the plugin is copied once and
every test file but the one named is left out of the copy; the helpers beside it stay. Each run is
judged from the lines it prints for each test, `(pass) <name>` and `(fail) <name>`: a filter, or a
file, that names no test is refused; a `(skip)` or `(todo)` is a skip; and a run that failed with no
named test failing (the module would not load, or only a test the filter leaves out failed) is
`broken`. Either satisfies neither `expect`. The Claude Code is the pinned one, as the `plugin` job
installs it.

**A run's verdict is its exit status.** Output is read for one thing only: whether a failed run was a
skip. The runs are made under `$SKEIN_TESTS_NO_SKIP`, so a guard that would have quietly returned
panics instead, naming itself (`SKIPPED at …`, tests/common/mod.rs and src/testutil.rs). A skip is
then neither a pass nor the failure a sabotage is meant to cause, so it satisfies neither `expect`.

**A filter that matches nothing is refused, not passed.** So the filter is listed first, and a list
with no test in it, or with an `#[ignore]`d one (which a run leaves out), stops the job before any
run. The runs are cargo-nextest's, as the `test` gate's is: a filter that names several tests runs
each in a process of its own (SKEIN-2121).

**A node run is judged the same way, from its TAP.** `node --test` has no `--list`, and it reports a
file that ran no test of its own as one passing test named by the file's path — a pattern that
matched nothing — or one failing test of that name — a file that failed to load, node's build
error. So each run is read: a run whose only result is the file itself is refused (nothing matched)
or counted as `broken` (the file would not load), neither of which satisfies either `expect`; a
skipped or todo test is a skip; and a failure is a run that exited non-zero with a failing test in
it. The runner's node is the `check` job's, `actions/setup-node` at the same major.
"""

import ctypes
import json
import os
import platform as _platform
import re
import subprocess
import sys
import tomllib

ROOT = os.getcwd()
TRY_FILE = ".ci-try.toml"
PLAN = os.path.join(os.environ.get("RUNNER_TEMP", "/tmp"), "try-plan.json")
LOGS = os.path.join(os.environ.get("RUNNER_TEMP", "/tmp"), "try-logs")
SUMMARY_BUDGET = 900_000  # GitHub refuses a step summary over 1 MiB
SKIP_LINE = re.compile(r"(?m)^ *SKIPPED at \S+: ")
TESTS_FAILED = 100  # what cargo-nextest exits with when a test failed; every other failure is its own


def summary(text):
    path = os.environ.get("GITHUB_STEP_SUMMARY")
    if path:
        with open(path, "a") as f:
            f.write(text + "\n")


def die(msg):
    print(f"::error::{msg}")
    summary(f"**try refused:** {msg}")
    sys.exit(1)


# --- platform ----------------------------------------------------------------------------------


def landlock_abi():
    """`landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)`: syscall 444 on every
    architecture, which answers the highest ABI the kernel speaks, or fails with ENOSYS (no such
    syscall) or EOPNOTSUPP (built in and switched off at boot)."""
    libc = ctypes.CDLL(None, use_errno=True)
    libc.syscall.restype = ctypes.c_long
    got = libc.syscall(ctypes.c_long(444), None, ctypes.c_size_t(0), ctypes.c_uint32(1))
    if got >= 0:
        return f"ABI {got}"
    err = ctypes.get_errno()
    return f"unavailable ({os.strerror(err)}, errno {err})"


def do_platform():
    kernel = _platform.release()
    abi = landlock_abi()
    lsm = ""
    try:
        with open("/sys/kernel/security/lsm") as f:
            lsm = f.read().strip()
    except OSError as e:
        lsm = f"unreadable ({e.strerror})"
    userns = ""
    try:
        with open("/proc/sys/kernel/apparmor_restrict_unprivileged_userns") as f:
            userns = f.read().strip()
    except OSError:
        userns = "no such key"
    lines = [
        f"kernel {kernel} ({_platform.machine()})",
        f"Landlock: {abi}",
        f"LSMs: {lsm}",
        f"apparmor_restrict_unprivileged_userns: {userns}",
    ]
    for line in lines:
        print(line)
    summary("### The runner\n\n" + "\n".join(f"- {line}" for line in lines) + "\n")


# --- plan --------------------------------------------------------------------------------------


def read_request():
    if os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch":
        exact = os.environ.get("TRY_EXACT", "false").strip().lower()
        return "the workflow_dispatch inputs", {
            "binary": os.environ.get("TRY_BINARY", ""),
            "filter": os.environ.get("TRY_FILTER", ""),
            "exact": exact == "true",
            "repeats": os.environ.get("TRY_REPEATS", ""),
            "expect": os.environ.get("TRY_EXPECT", ""),
        }
    if not os.path.exists(TRY_FILE):
        die(f"no {TRY_FILE} at the root of this branch; CONTRIBUTING.md, 'Trying one test on CI', shows one")
    try:
        with open(TRY_FILE, "rb") as f:
            return TRY_FILE, tomllib.load(f)
    except tomllib.TOMLDecodeError as e:
        die(f"{TRY_FILE} is not TOML: {e}")


def check(source, req):
    known = {"binary", "node", "plugin", "filter", "exact", "repeats", "expect"}
    extra = sorted(set(req) - known)
    if extra:
        die(f"{source} has keys this does not read: {', '.join(extra)} (it reads {', '.join(sorted(known))})")
    binary = str(req.get("binary", "")).strip()
    node = str(req.get("node", "")).strip()
    plugin = str(req.get("plugin", "")).strip()
    named = [f"{k} = {v!r}" for k, v in (("binary", binary), ("node", node), ("plugin", plugin)) if v]
    if len(named) > 1:
        die(f"{source} names {' and '.join(named)}: one test, so one of them")
    if plugin:
        if not re.fullmatch(r"src/plugin/tests/[A-Za-z0-9_.-]+\.test\.tsx?", plugin) or not os.path.isfile(plugin):
            die(f"plugin = {plugin!r}: give one existing file of src/plugin/tests/, e.g. \"src/plugin/tests/wake.test.ts\"")
        cargo = []
        binary = plugin
    elif node:
        if not re.fullmatch(r"cockpit/test/[A-Za-z0-9_.-]+\.test\.mjs", node) or not os.path.isfile(node):
            die(f"node = {node!r}: give one existing file of the cockpit-tests gate, e.g. \"cockpit/test/ago.test.mjs\"")
        cargo = []
        binary = node
    elif binary in ("lib", "--lib"):
        cargo = ["--lib"]
        binary = "lib"
    elif binary == "skein-server":
        cargo = ["--bin", binary]
    elif re.fullmatch(r"[a-z0-9_]+", binary):
        if not (os.path.isfile(f"tests/{binary}.rs") or os.path.isfile(f"tests/{binary}/main.rs")):
            die(f"binary = {binary!r}: there is no tests/{binary}.rs or tests/{binary}/main.rs")
        cargo = ["--test", binary]
    else:
        die(f"binary = {binary!r}: give \"lib\", \"skein-server\" for that program's own unit tests, or a tests/ binary's name such as \"cli_add_local\"")
    flt = str(req.get("filter", "")).strip()
    if (node or plugin) and not flt:
        pass  # the whole file, as the gate runs it
    elif not flt or flt.startswith("-"):
        die(f"filter = {flt!r}: give a test name or part of one, not empty and not a flag")
    exact = req.get("exact", False)
    if not isinstance(exact, bool):
        die(f"exact = {exact!r}: true or false")
    if exact and not flt:
        die("exact = true with no filter: there is no name for it to make exact")
    try:
        repeats = int(req.get("repeats", ""))
    except (TypeError, ValueError):
        die(f"repeats = {req.get('repeats')!r}: a whole number from 1 to 200")
    if not 1 <= repeats <= 200:
        die(f"repeats = {repeats}: from 1 to 200")
    expect = str(req.get("expect", "")).strip()
    if expect not in ("pass", "fail"):
        die(f"expect = {expect!r}: \"pass\" or \"fail\"")
    kind = "node" if node else "plugin" if plugin else "cargo"
    return {"kind": kind, "binary": binary, "cargo": cargo, "filter": flt, "exact": exact, "repeats": repeats, "expect": expect}


def node_cmd(plan):
    """The gate's own command, `node --test <file>`, narrowed to one file and, if asked, one name.
    TAP because it is what a run is judged from; `exact` anchors and escapes the name, since
    `--test-name-pattern` is a regular expression and test names here hold backticks and brackets."""
    cmd = ["node", "--test", "--test-reporter=tap"]
    if plan["filter"]:
        pat = f"^{re.escape(plan['filter'])}$" if plan["exact"] else plan["filter"]
        cmd.append(f"--test-name-pattern={pat}")
    return cmd + [plan["binary"]]


PLUGIN_COPY = os.path.join(os.environ.get("RUNNER_TEMP", "/tmp"), "try-plugin")
PLUGIN_HOME = os.path.join(os.environ.get("RUNNER_TEMP", "/tmp"), "try-plugin-home")


def plugin_cmd(plan):
    """`claude plugin test` on the copy that holds the one named test file (the head of this file)."""
    return ["claude", "plugin", "test", os.path.join(PLUGIN_COPY, "plugin")]


def plugin_copy(plan):
    """src/plugin copied once, with every test file left out but the one named."""
    import shutil

    if os.path.exists(PLUGIN_COPY):
        shutil.rmtree(PLUGIN_COPY)
    dest = os.path.join(PLUGIN_COPY, "plugin")
    shutil.copytree("src/plugin", dest, symlinks=True)
    keep = os.path.basename(plan["binary"])
    for top, _dirs, files in os.walk(dest):
        for name in files:
            if re.search(r"\.test\.tsx?$", name) and not (top == os.path.join(dest, "tests") and name == keep):
                os.remove(os.path.join(top, name))
    os.makedirs(PLUGIN_HOME, exist_ok=True)


PLUGIN_RESULT = re.compile(r"(?m)^\((pass|fail|skip|todo)\) (.*?)(?: \[[\d.]+m?s\])?\s*$")


def plugin_judge(plan, got, text):
    """One plugin run's kind, and the names of the tests the filter chose, from the lines it prints."""
    results = {}
    for state, name in PLUGIN_RESULT.findall(text):
        # A failing test is printed again in the summary: its worst state is its state.
        if results.get(name) != "fail":
            results[name] = state
    if plan["filter"]:
        pat = f"^{re.escape(plan['filter'])}$" if plan["exact"] else plan["filter"]
        chosen = {n: st for n, st in results.items() if re.search(pat, n)}
    else:
        chosen = results
    names = sorted(chosen)
    if not chosen:
        # Tests ran and none is the one asked for, or nothing ran and nothing failed: refused. Nothing
        # printed by a run that failed is the module not loading.
        return ("empty" if results or got == 0 else "broken"), []
    if any(st in ("skip", "todo") for st in chosen.values()):
        return "skipped", names
    if got != 0 and any(st == "fail" for st in chosen.values()):
        return "failed", names
    if got == 0 and all(st == "pass" for st in chosen.values()):
        return "passed", names
    if got == 0:
        return "broken", names
    # A failed run with none of the chosen failing: another test of the file, or the module.
    return "broken", names


def do_plan():
    source, req = read_request()
    plan = check(source, req)
    with open(PLAN, "w") as f:
        json.dump(plan, f)
    out = os.environ.get("GITHUB_OUTPUT")
    if out:
        with open(out, "a") as f:
            f.write(f"kind={plan['kind']}\n")
    if plan["kind"] == "node":
        what = f"`{' '.join(node_cmd(plan))}`"
    elif plan["kind"] == "plugin":
        what = f"`claude plugin test` on src/plugin with only `{plan['binary']}`" + (
            f", the tests matching {plan['filter']!r}" if plan["filter"] else ""
        )
    else:
        what = f"`{' '.join(['cargo', 'nextest', 'run', *plan['cargo'], *test_args(plan)])}`"
    print(f"from {source}: {what}, {plan['repeats']} time(s), expecting every run to {plan['expect']}")
    summary(f"### The request, from {source}\n\n{what}, **{plan['repeats']}** time(s), expecting every run to **{plan['expect']}**.\n")


# --- run ---------------------------------------------------------------------------------------


def test_args(plan):
    return ["--", plan["filter"]] + (["--exact"] if plan["exact"] else [])


def listed(plan, *extra):
    out = subprocess.run(
        ["cargo", "nextest", "list", "--locked", *plan["cargo"], *extra, "--message-format", "json", *test_args(plan)],
        capture_output=True,
        text=True,
    )
    if out.returncode != 0:
        print(out.stdout + out.stderr)
        die(f"listing the tests failed (exit {out.returncode}), so nothing was run")
    suites = json.loads(out.stdout)["rust-suites"].values()
    return [n for s in suites for n, t in s["testcases"].items() if t["filter-match"]["status"] == "matches"]


TAP_RESULT = re.compile(r"(?m)^(not ok|ok) \d+ - (.*?)(?: # (?:SKIP|TODO)\b.*)?$")
TAP_COUNT = re.compile(r"(?m)^# (tests|pass|fail|cancelled|skipped|todo) (\d+)$")


def tap_unescape(name):
    return re.sub(r"\\(.)", r"\1", name)


def node_judge(plan, got, text):
    """One node run's kind, and the names of the tests it ran, from its TAP. Only the top level is
    read (TAP nests a subtest by indenting it): the names a run reports are its tests or suites."""
    results = [(m.group(1), tap_unescape(m.group(2))) for m in TAP_RESULT.finditer(text)]
    count = {k: int(v) for k, v in TAP_COUNT.findall(text)}
    names = [name for _, name in results]
    if results and all(name == plan["binary"] for _, name in results):
        # No test of the file's own reported: node stands the file in for one.
        return ("broken" if any(ok == "not ok" for ok, _ in results) else "empty"), []
    if not results or "tests" not in count:
        return ("empty" if got == 0 else "broken"), []
    if count.get("skipped", 0) or count.get("todo", 0):
        return "skipped", names
    if got == 0:
        return "passed", names
    if count.get("fail", 0):
        return "failed", names
    return "broken", names


def fence(text):
    return "````text\n" + text.replace("````", "` ```") + "\n````"


def do_run():
    with open(PLAN) as f:
        plan = json.load(f)
    node = plan.get("kind") == "node"
    plugin = plan.get("kind") == "plugin"
    if node:
        names = []  # node has no --list: the first run's TAP says what the filter named
        cmd = node_cmd(plan)
    elif plugin:
        names = []  # nor has `claude plugin test`: the first run says what the filter named
        plugin_copy(plan)
        cmd = plugin_cmd(plan)
    else:
        names = listed(plan)
        if not names:
            die(f"the filter {plan['filter']!r} names no test in {plan['binary']}, so every run would pass having run nothing")
        ignored = listed(plan, "--run-ignored", "only")
        if ignored:
            die(f"the filter names #[ignore]d tests, which a run skips and reports as ok: {', '.join(ignored)}")
        print(f"the filter names {len(names)} test(s): {', '.join(names)}")
        cmd = ["cargo", "nextest", "run", "--locked", "--no-fail-fast", *plan["cargo"], *test_args(plan)]

    os.makedirs(LOGS, exist_ok=True)
    env = dict(os.environ, SKEIN_TESTS_NO_SKIP="1")
    if plugin:
        # As tools/plugin-check.sh runs it: a home of its own, and a key that is visibly not one.
        env.update(HOME=PLUGIN_HOME, CLAUDE_CODE_TMPDIR=PLUGIN_HOME, DISABLE_AUTOUPDATER="1",
                   DISABLE_TELEMETRY="1", ANTHROPIC_API_KEY="skein-test-not-a-key")
    runs = []  # (number, kind, exit status, log path)
    for n in range(1, plan["repeats"] + 1):
        log = os.path.join(LOGS, f"run-{n:03}.log")
        with open(log, "w") as f:
            got = subprocess.run(cmd, env=env, stdout=f, stderr=subprocess.STDOUT).returncode
        with open(log, errors="replace") as f:
            text = f.read()
        if node or plugin:
            kind, ran = (node_judge if node else plugin_judge)(plan, got, text)
            if kind == "empty":
                sys.stdout.write(text)
                what = f"the filter {plan['filter']!r}" if plan["filter"] else "the file"
                die(f"{what} names no test in {plan['binary']}, so every run would pass having run nothing")
            names = names or ran
        elif got == 0:
            kind = "passed"
        else:
            kind = "skipped" if SKIP_LINE.search(text) else "failed" if got == TESTS_FAILED else "broken"
        runs.append((n, kind, got, log))
        print(f"::group::run {n} of {plan['repeats']}: {kind} (exit {got})")
        with open(log, errors="replace") as f:
            sys.stdout.write(f.read())
        print("::endgroup::")
        sys.stdout.flush()

    count = {k: sum(1 for r in runs if r[1] == k) for k in ("passed", "failed", "skipped", "broken")}
    total = len(runs)
    if plan["expect"] == "pass":
        ok = count["passed"] == total
        verdict = f"expected every run to pass; {count['passed']} of {total} did"
    else:
        ok = count["failed"] == total
        verdict = f"expected every run to fail on a test; {count['failed']} of {total} did"
    tests = ", ".join(f"`{n}`" for n in names)
    head = f"## {'GREEN' if ok else 'RED'}: {count['passed']} of {total} passed"
    parts = [
        head,
        "",
        f"{tests} in `{plan['binary']}`: {count['passed']} passed, {count['failed']} failed, "
        f"{count['skipped']} skipped"
        + (
            f", {count['broken']} broken (a skipped or todo test is a skip; broken is a file that would not load, or a non-zero exit with no failing test)."
            if node
            else f", {count['broken']} broken (a `(skip)` or `(todo)` is a skip; broken is a run that failed with no chosen test failing)."
            if plugin
            else f", {count['broken']} broken (a skip is a `SKIPPED at` panic under `$SKEIN_TESTS_NO_SKIP`; broken is a run that failed with no test failing)."
        ),
        "",
        f"**{verdict}.** Every run's log is in this run's `try-logs` artifact.",
        "",
    ]
    budget = SUMMARY_BUDGET - sum(len(p) for p in parts)
    for n, kind, got, log in runs:
        if kind == "passed":
            continue
        with open(log, errors="replace") as f:
            text = f.read()
        block = f"<details><summary>run {n}: {kind}, exit {got}</summary>\n\n{fence(text[-20000:])}\n\n</details>\n"
        if len(block) > budget:
            parts.append(f"(the remaining failing runs' output is in the artifact only: the summary is full)")
            break
        parts.append(block)
        budget -= len(block)
    summary("\n".join(parts))
    print(f"{count['passed']} of {total} passed; {verdict}")
    if not ok:
        print(f"::error::{plan['binary']} {', '.join(names)}: {verdict}")
        sys.exit(1)


if __name__ == "__main__":
    cmd = sys.argv[1] if len(sys.argv) > 1 else ""
    {"platform": do_platform, "plan": do_plan, "run": do_run}.get(cmd, lambda: sys.exit(f"usage: {sys.argv[0]} platform|plan|run"))()

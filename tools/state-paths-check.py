#!/usr/bin/env python3
"""The paths under skein's home that `src/state/` owns are reached only through it (SKEIN-1974,
SKEIN-1975).

`places/`, `starts/`, `declared/` and `boxes/` under the skein home each have one module that owns
the path, the file format and the write discipline: `state::places`, `state::starts`,
`state::declared` and `state::boxes`, each a function given the home. The files and locks at the
top of the home (`config.json`, `repos.json`, `identities.json`, the single-owner files, `locks/`)
are `state::home`'s, and the two grants files `state::access`'s: `OWNED` below is the list. Before them the same `join("places")` was spelled in fourteen
files, so a rename, a new file beside the records or a change of format had fourteen places to be
missed in, and nothing said which one was the owner.

WHAT IT REFUSES. A `.join` of any name in `OWNED` (`.join("boxes")`, `.join("config.json")`),
or a join whose path starts with one of them (`.join("boxes/web-main/inbox")`), in any Rust file under `src/` outside
`src/state/`, tests in those files included: a test that builds the path by hand is a second copy of
the layout, which is what this exists to stop. The string may be on the line after `.join(`.

A JOIN THAT IS NOT THE SKEIN HOME'S. A test's fleet root is often `<home>/boxes`, the same spelling
for a different directory. Such a line says so with a `state-paths: <why>` comment on it or on the
line above, and the reason is the record; `testutil::fleet_root_beside` is the one helper for it.

THE HOME ITSELF. A literal name is only half of it: `let h = skein_home(); h.join(x)` with a name
held in a variable is a path under the home that no list of names sees. So `skein_home()` itself
is refused outside `src/state/` and `src/config.rs`, except as the home handed straight to a
`state::` function (`state::home::config(&skein_home())`). A file that works on the home as a
whole (the volume move, the fence, pairing) is in `HOME_USERS` with how many calls it makes and
why; the count is exact both ways, so a new call is refused and a converted one must shrink the
list. `src/apiauth.rs` is in it and in `NAMES_ELSEWHERE` while its token paths are on another
branch.

A LOCK. Every lock skein takes on a file is named and taken by `state::locks`; `clippy.toml`
refuses `File`'s lock methods everywhere else (a lint, so it reads types, which this cannot), and
this check fails when `clippy.toml` stops refusing any of them.

A FILE WHOSE FORMAT STATE OWNS. For the files in `FORMATS`, `src/state/` owns the type and the one
read and the one write as well as the path (SKEIN-1516), so code outside it asks for the value and
not the path: a call of the path function (`state::home::config(`) outside `src/state/` is refused
in code that is not a test module. A test may still write a file by hand, a malformed one most of
all, which only the path reaches. A call that needs the path and not what is in it (to say whether
the file is there, to remove it, to lock beside it) says so with a `state-paths: <why>` comment.
Each entry names the `src/state/` module that must hold its `pub fn read` and `pub fn write`, and
the check fails if it does not, so the list cannot name a reader that is not there.

WHAT IT DOES NOT. `tests/` is not read: an integration test is the outside observer of the volume's
layout, and building a fixture through the function under test would make the layout untestable. A
join that only ends in one of the names (`dir.join("home/places")`, a staged volume's own home) is
not one of these directories under this skein's home, and the shell scripts that write a box's state
are not Rust.

Usage:
    python3 tools/state-paths-check.py              # non-zero, and every join that should be a call
    python3 tools/state-paths-check.py --self-test  # the sabotage it must refuse, run in memory;
                                                    # the plain run runs it first too
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# Each name `src/state/` owns under the home, and the module that owns it.
OWNED = {
    "places": "places",
    "starts": "starts",
    "declared": "declared",
    "boxes": "boxes",
    "git-grants.json": "access",
    "git-pair-grants.json": "access",
    **{
        name: "home"
        for name in (
            "config.json", ".config.lock", "repos.json", ".repos.lock", "identities.json",
            "connections.json", "tracking-revocations", "versions.json", "restarts.json", "pauses.json",
            "ci.json",
            "browsers.json", "substrate.json", "substrate-failed.json", "queue-refs.json",
            "github-app-reads.json", "inbox-seen.json",
            "disk-announced.json", "usage.json", "usage-digests.json", "update.log",
            "update.done", "update.run", "first-tasks", "fleet-kit", "moves", ".skein-unsealed",
            ".skein-import-files", "locks", "private", "warden", "rules", "repo-folders",
            "memory-history", "gitgate", "gitconfig", "substrate", "jobs", "outbox", "repos",
            "asks", "launch", "server.log", "server-started.json", "VERSION", "MIGRATING",
            "moved-to", "written-at",
        )
    },
}
# Files that call `skein_home()` for the home as a whole, how many times, and why. Exact: a call
# more or fewer fails, so this list only shrinks by converting a call.
HOME_USERS = {
    "src/apiauth.rs": (3, "its token paths, `private/api-token` and `private/chat-token`, move with "
                          "the hostfloor branch, which owns this file now"),
    "src/fleet/client.rs": (1, "reads the API token through `apiauth::token_path_in`, as above"),
    "src/bin/skein-server/fenced.rs": (3, "the fence's standing, which reads the whole home"),
    "src/bin/skein-server/main.rs": (5, "the fence check before serving, the machine port "
                                        "and the GitHub broker, which are given the home, and "
                                        "the move of stray credential files under `private/` and "
                                        "the removal of old pairing secrets, which `secret` and "
                                        "`machine::pair` are given it for"),
    "src/bin/skein-server/ghbroker.rs": (1, "a box's egress log is the GitHub broker's, which is "
                                            "given the home"),
    "src/bin/skein-server/boxsettings.rs": (3, "a box's GitHub broker switch, the broker's to read "
                                               "and write, which is given the home"),
    "src/gitgate/mint.rs": (1, "the GitHub broker's half of a box's tokens reads the box's token "
                               "directory and the broker's own `private/ghbroker/`, so it is given "
                               "the home"),
    "src/fleet/spec.rs": (2, "the GitHub broker a box goes through: its switch, its listen file "
                             "and the box's key, which the broker is given the home for"),
    "src/health/report.rs": (1, "whether the GitHub broker the fleet started answers, from its "
                                "listen file, which the broker is given the home for"),
    "src/place/crossing.rs": (1, "whether the fleet has started its GitHub broker, from its listen "
                                 "file, so a crossing carries no GH_TOKEN; given the home as above"),
    "src/bin/skein-server/letin.rs": (2, "the switch for other machines is given the home; its "
                                     "paths are `state::home::machine`'s"),
    "src/bin/skein-server/pairing.rs": (9, "pairing is given the home; its paths are "
                                           "`state::home::machine`"),
    "src/bin/skein-server/reconcilers.rs": (1, "the paired-machine look is a reconciler given the "
                                               "home; its paths are `state::home::machine`"),
    "src/bin/skein-server/remotejob.rs": (4, "a remote job is given the home; its paths are "
                                             "`state::home::machine`"),
    "src/bin/skein-server/repomove.rs": (2, "the peer a repo moves to is read from the home"),
    "src/bin/skein-server/update.rs": (2, "sealing an update seals the whole home"),
    "src/bin/skein.rs": (3, "`skein fence` and a move's hold, which act on the whole home"),
    "src/fleet/create.rs": (3, "the home is one of the sandbox's mounts, by its whole path"),
    "src/fleet/launcher.rs": (3, "the GitHub broker route a box runs against its switch, and whether the broker runs; and the home a covered box's recorded manifest must name for the "
                              "box to have been walled off from it (SKEIN-2012)"),
    "src/fleet/server.rs": (3, "the server is started with `SKEIN_HOME` set to the home"),
    "src/fleet/start.rs": (1, "the fence's may-start check, given the home, before a terminal ends or starts anything"),
    "src/fleet/start/steps.rs": (4, "the fence's may-start check and the box's counts, given the home; and the GitHub route a start expects and settles (`ghbroker::expect_route`)"),
    "src/fleet/login.rs": (1, "the visiting list is given the home"),
    "src/fleet/stop.rs": (1, "a stopped box's run is filed in its repo's directory by `reports`, which is "
                             "given the home; its paths are `state::runs`"),
    "src/probes.rs": (1, "clearing the stores of old records files what outlives a box through "
                         "`reports`, which is given the home; its paths are `state::runs`"),
    "src/sandbox.rs": (1, "a destroyed box's record is filed by `reports`, given the home as above"),
    "src/health/volume.rs": (1, "how full the disk the home is on is"),
    "src/machine/pair.rs": (1, "a pairing carries the home it was made in"),
    "src/remotejob.rs": (3, "a remote job is given the home; its paths are `state::home::machine`"),
    "src/repos/visiting.rs": (1, "the visiting list is given the home"),
    "src/volume.rs": (4, "the volume's owner and usability checks, and the move, repoint and settle, which "
                       "act on the home as the volume it is; its files are `state::home`'s"),
    "src/volume/repo.rs": (5, "a repo's move between volumes reads the home whole and spells it in its manifest"),
    "src/volume/receive.rs": (1, "a move received onto this fleet lands skein's half in the home whole"),
    "src/volume/rollback.rs": (1, "the volume move's rollback, which restores the whole home"),
    "src/volume/send.rs": (4, "a backup reads the home whole and refuses a destination inside it"),
}
# Names test fixtures join onto a scratch home that skein itself never keeps there, and why each is
# not in `OWNED`. A name here must not be owned, and must still be used, so the list cannot hide an
# owned name nor outlive its fixture.
FIXTURE_NAMES = {
    "layout-moved": "a marker a volume test's own migration writes, to see the migration ran",
    "app.pem": "a key file a test hands the App setup by path; skein keeps its own under `private/`",
    "upload": "a folder a test uploads from, which only happens to sit in the scratch home",
    "claude.log": "a log a test's stand-in `claude` writes, not skein",
    "monitor.json": "a resource test's own record of what it watched",
    "fleet": "a test's fleet root beside its home, which is not under the home in production",
    "store": "a repo's store given by the test, which is the repo's own and not the home's",
    ".claude": "a box's or a store's `.claude`, never the home's",
}
# Files whose joins of an owned name are not this lane's to convert, and why.
# The files whose type, read and write are in `src/state/`, by the path function outside code may not
# call, each with the module that reads and writes it (`docs/designs/state-files.md` is the list of
# every file under the home and whose each one is).
FORMATS = {
    "home::config": "settings",
    "home::connections": "connections",
    "home::launch_spec": "launch",
    "home::repos": "repos",
    "home::identities": "identities",
    "home::versions": "versions",
    "home::restarts": "notice",
    "home::start_record": "server_start",
}

NAMES_ELSEWHERE = {
    "src/apiauth.rs": "the hostfloor branch owns this file's `private/` token paths",
}
HOME_CALL = re.compile(r"\bskein_home\(\)")
STATE_ARG = re.compile(r"state::\w+::\w+\(\s*&?(?:(?:crate|skein)::config::)?$")
STRING = re.compile(r'"(?:[^"\\\n]|\\.)*"')
MARK = re.compile(r"//.*state-paths:\s*\S")
OWNER = "src/state/"
JOIN = re.compile(r'\.join\(\s*"(%s)(?:/[^"]*)?"\s*,?\s*\)' % "|".join(map(re.escape, OWNED)))


def fixture_findings(files):
    """What `FIXTURE_NAMES` says against the tree: an owned name in it, or a name nothing joins."""
    out = [f"{n}: in both `FIXTURE_NAMES` and `OWNED`" for n in FIXTURE_NAMES if n in OWNED]
    for n in FIXTURE_NAMES:
        joined = re.compile(r'\.join\(\s*"' + re.escape(n) + r'(?:/[^"]*)?"')
        if not any(joined.search(text) for _, text in files):
            out.append(f"{n}: `FIXTURE_NAMES` lists it and nothing under src/ joins it; delete it")
    return out


TEST_MODULE = re.compile(r"#\[cfg\(test\)\]\s*\n\s*(?:pub(?:\([^)]*\))?\s+)?mod\s")
FORMAT_CALL = re.compile(r"state::(%s)\(" % "|".join(map(re.escape, FORMATS)))


def format_calls(path, text):
    """`(path, line, the path function)` for every call outside `src/state/`, in code that is not a
    test module, of the path of a file whose format `src/state/` owns."""
    if not path.startswith("src/") or not path.endswith(".rs") or path.startswith(OWNER):
        return []
    cut = TEST_MODULE.search(text)
    code = text[:cut.start()] if cut else text
    code = STRING.sub(lambda m: '"' + " " * (len(m.group(0)) - 2) + '"', code)
    lines = code.split("\n")
    out = []
    for m in FORMAT_CALL.finditer(code):
        n = code.count("\n", 0, m.start()) + 1
        start = code.rfind("\n", 0, m.start()) + 1
        if "//" in code[start:m.start()]:
            continue
        if MARK.search(lines[n - 1]) or (n > 1 and MARK.search(lines[n - 2])):
            continue
        out.append((path, n, m.group(1)))
    return out


def format_owner_findings(read):
    """Each `FORMATS` module that is not there, or holds no `pub fn read` or `pub fn write`."""
    out = []
    for fn, module in sorted(FORMATS.items()):
        text = read(f"{OWNER}{module}.rs")
        if text is None:
            out.append(f"{fn}: `FORMATS` names `state::{module}`, and {OWNER}{module}.rs is not there")
            continue
        for want in ("read", "write"):
            if not re.search(r"^pub fn %s\(" % want, text, re.M):
                out.append(f"{fn}: `state::{module}` holds no `pub fn {want}(`, so the file's "
                           f"{want} is not in `src/state/`")
    return out


# What `clippy.toml` must refuse outside `state::locks`, so a file lock is taken only through it.
LOCK_METHODS = ["std::fs::File::lock", "std::fs::File::try_lock", "std::fs::File::lock_shared",
                "std::fs::File::try_lock_shared", "std::fs::File::unlock"]


def lock_findings(clippy_toml):
    """Each lock method `clippy.toml` does not refuse, given its text (`None`: no file)."""
    if clippy_toml is None:
        return ["clippy.toml is not there, so nothing refuses a file lock taken outside "
                "`state::locks`"]
    return [f"clippy.toml does not refuse `{m}`, so a lock can be taken outside `state::locks`"
            for m in LOCK_METHODS if not re.search(r'path\s*=\s*"%s"' % re.escape(m), clippy_toml)]


def home_calls(path, text):
    """`(path, line)` for every `skein_home()` call `path` makes that is not the home handed
    straight to a `state::` function."""
    if not path.startswith("src/") or not path.endswith(".rs") or path.startswith(OWNER):
        return []
    if path == "src/config.rs":
        return []
    bare = STRING.sub(lambda m: '"' + " " * (len(m.group(0)) - 2) + '"', text)
    lines = bare.split("\n")
    out = []
    for m in HOME_CALL.finditer(bare):
        n = bare.count("\n", 0, m.start()) + 1
        start = bare.rfind("\n", 0, m.start()) + 1
        if "//" in bare[start:m.start()] or bare[max(0, m.start() - 3):m.start()] == "fn ":
            continue
        if STATE_ARG.search(bare[max(0, m.start() - 200):m.start()].replace("\n", " ")):
            continue
        # Naming the home in a sentence builds no path under it.
        if bare[m.end():m.end() + 10] == ".display()":
            continue
        if MARK.search(lines[n - 1]) or (n > 1 and MARK.search(lines[n - 2])):
            continue
        out.append((path, n))
    return out


def home_findings(calls):
    """What `HOME_USERS` says against the calls found: a file not in it, or a count that moved."""
    by_file = {}
    for path, n in calls:
        by_file.setdefault(path, []).append(n)
    out = []
    for path, ns in sorted(by_file.items()):
        if path not in HOME_USERS:
            out += [f"{path}:{n}: `skein_home()` outside `src/state/`; ask the `state::` function "
                    "for the path, handing it the home" for n in ns]
        elif HOME_USERS[path][0] != len(ns):
            out.append(f"{path}: `HOME_USERS` says {HOME_USERS[path][0]} `skein_home()` call(s) "
                       f"and the file makes {len(ns)}; a converted call shrinks the entry, a new "
                       "one asks `state::`")
    for path in sorted(set(HOME_USERS) - set(by_file)):
        out.append(f"{path}: `HOME_USERS` lists it and it calls `skein_home()` no more; delete "
                   "the entry")
    return out


def findings(path, text):
    """`(path, line, the directory)` for every join `path` may not spell."""
    if not path.startswith("src/") or not path.endswith(".rs") or path.startswith(OWNER):
        return []
    if path in NAMES_ELSEWHERE:
        return []
    lines = text.split("\n")
    out = []
    for m in JOIN.finditer(text):
        n = text.count("\n", 0, m.start()) + 1
        if MARK.search(lines[n - 1]) or (n > 1 and MARK.search(lines[n - 2])):
            continue
        out.append((path, n, m.group(1)))
    return out


def tree():
    for base, dirs, files in os.walk(os.path.join(ROOT, "src")):
        dirs.sort()
        for f in sorted(files):
            full = os.path.join(base, f)
            rel = os.path.relpath(full, ROOT).replace(os.sep, "/")
            if rel.endswith(".rs"):
                with open(full, encoding="utf-8") as fh:
                    yield rel, fh.read()


def self_test():
    """The sabotage, in memory: each spelling this gate exists for is refused, and each thing it
    leaves alone is left alone. Exits non-zero naming the case that was judged wrong."""
    refused = [
        ("src/fleet/start.rs", 'let d = skein_home().join("starts");'),
        ("src/place/record.rs", 'home.join(\n        "places",\n    )'),
        ("src/volume.rs", 'home.join("declared/web-main")'),
        ("src/bin/skein.rs", 'home.join( "places" )'),
        ("src/tracking.rs", 'skein_home().join("boxes").join(name)'),
        ("src/inbox.rs", 'home.join("boxes/web-main/inbox")'),
        ("src/board.rs", 'home.join("boxes") // state-paths:'),
        ("src/config.rs", 'skein_home().join("config.json")'),
        ("src/mailbox.rs", 'skein_home()\n        .join("locks")\n        .join("inbox")'),
        ("src/gitgate/decide.rs", 'skein_home().join("git-pair-grants.json")'),
    ]
    allowed = [
        ("src/state/places.rs", 'home.join("places")'),
        ("tests/fleet_move.rs", 'home.join("starts")'),
        ("src/fleet/versions.rs", 'dir.join("home/places")'),
        ("src/board.rs", 'let says = "places";'),
        ("src/fleet/disk.rs", 'home.join("placesx")'),
        ("src/config.rs", 'home.join("configxjson")'),
        ("src/board.rs", 'home.join("boxes") // state-paths: the fleet root, not the home'),
        ("src/board.rs", '// state-paths: the fleet root\nlet root = home.join("boxes");'),
    ]
    home_refused = [
        ("src/tracking.rs", "let h = skein_home();\nh.join(name)"),
        ("src/bin/skein.rs", "let h = skein::config::skein_home();"),
        ("src/fleet/disk.rs", "f(&crate::config::skein_home())"),
        ("src/fleet/disk.rs", "skein_home().display_name()"),
    ]
    home_allowed = [
        ("src/tracking.rs", "crate::state::home::config(&crate::config::skein_home())"),
        ("src/tracking.rs", "crate::state::boxes::inbox(\n    &skein_home(),\n    name)"),
        ("src/config.rs", "let h = skein_home();"),
        ("src/state/home.rs", "let h = skein_home();"),
        ("src/board.rs", "// the skein_home() of the box"),
        ("src/board.rs", 'let site = "start(skein_home())";'),
        ("src/board.rs", "pub fn skein_home() -> PathBuf {"),
        ("src/board.rs", "let h = skein_home(); // state-paths: a reason"),
        ("src/board.rs", 'format!("{} is full", skein_home().display())'),
    ]
    format_refused = [
        ("src/fleet/create.rs", "let c = std::fs::read_to_string(crate::state::home::config(&h));"),
        ("src/board.rs", "skein::state::home::launch_spec(\n    &home, name)"),
        ("src/tracking.rs", "fn x() {}\n#[cfg(test)]\nfn y() { state::home::connections(&h); }"),
    ]
    format_allowed = [
        ("src/state/settings.rs", "std::fs::read_to_string(super::home::config(home))"),
        ("src/fleet/create.rs", "fn x() {}\n#[cfg(test)]\nmod tests { state::home::config(&h); }"),
        ("src/volume.rs", "// state-paths: whether it is there\nstate::home::config(&target),"),
        ("src/board.rs", "// read through state::home::config(home)"),
        ("tests/fleet_move.rs", "std::fs::write(skein::state::home::config(&h), x)"),
    ]
    wrong = []
    for path, text in format_refused:
        if not format_calls(path, text):
            wrong.append(f"format call not refused: {path}: {text!r}")
    for path, text in format_allowed:
        if format_calls(path, text):
            wrong.append(f"format call refused: {path}: {text!r}")
    if not lock_findings('disallowed-methods = [{ path = "std::fs::File::lock" }]'):
        wrong.append("a `clippy.toml` that lets `File::try_lock` through was not refused")
    if lock_findings("".join(f'{{ path = "{m}" }}' for m in LOCK_METHODS)):
        wrong.append("a `clippy.toml` refusing every lock method was refused")
    if not format_owner_findings(lambda p: "pub fn read(home: &Path) {}" if p.endswith("settings.rs") else None):
        wrong.append("a `FORMATS` module with no writer, or not there, was not refused")
    for path, text in home_refused:
        if not home_calls(path, text):
            wrong.append(f"home call not refused: {path}: {text!r}")
    for path, text in home_allowed:
        if home_calls(path, text):
            wrong.append(f"home call refused: {path}: {text!r}")
    if not fixture_findings([("src/x.rs", 'h.join("config.json")')]):
        wrong.append("a `FIXTURE_NAMES` entry nothing joins was not refused")
    if not home_findings([("src/volume.rs", 1)]):
        wrong.append("a `HOME_USERS` count that moved was not refused")
    for path, text in refused:
        if not findings(path, text):
            wrong.append(f"not refused: {path}: {text!r}")
    for path, text in allowed:
        if findings(path, text):
            wrong.append(f"refused: {path}: {text!r}")
    for w in wrong:
        print(f"state-paths-check --self-test: {w}", file=sys.stderr)
    if wrong:
        return 1
    print(
        f"state-paths-check --self-test: "
        f"{len(refused) + len(home_refused) + len(format_refused) + 4} refused, "
        f"{len(allowed) + len(home_allowed) + len(format_allowed) + 1} left alone, as meant"
    )
    return 0


def main():
    # The sabotage runs first, every time, so a gate whose pattern stopped matching fails here
    # rather than passing a tree it can no longer read.
    bad = self_test()
    if bad or sys.argv[1:] == ["--self-test"]:
        return bad
    files = list(tree())
    found = [f for path, text in files for f in findings(path, text)]
    home = home_findings([c for path, text in files for c in home_calls(path, text)])
    home += fixture_findings(files)
    by_path = dict(files)
    home += format_owner_findings(by_path.get)
    clippy = os.path.join(ROOT, "clippy.toml")
    home += lock_findings(open(clippy, encoding="utf-8").read() if os.path.exists(clippy) else None)
    home += [
        f"{path}:{n}: `{fn}` is the path of a file whose type, read and write are "
        f"`state::{FORMATS[fn]}`'s; ask it for the value, or say why the path with a "
        "`state-paths: <why>` comment"
        for path, text in files
        for path, n, fn in format_calls(path, text)
    ]
    for line in home:
        print(line, file=sys.stderr)
    for path, line, owned in found:
        print(
            f"{path}:{line}: `{owned}` under the skein home is `state::{OWNED[owned]}`'s; call "
            f"it rather than joining the name here",
            file=sys.stderr,
        )
    if home and not found:
        print(
            f"\nstate-paths-check: {len(home)} finding(s) about `skein_home()` or a file whose "
            "format `src/state/` owns. The rule: outside `src/state/` and `src/config.rs` the home "
            "is only handed straight to a `state::` function, or the file is in `HOME_USERS` with "
            "its count and why; and a file in `FORMATS` is read and written by the `state::` "
            "module it names, not opened by its path.",
            file=sys.stderr,
        )
        return 1
    if found:
        print(
            f"\nstate-paths-check: {len(found)} join(s) of a path `src/state/` owns. The rule: "
            "each name in `OWNED` is reached through the `state::` module it names, given the "
            "home, and a join that is not the home's says so with a `state-paths: <why>` comment.",
            file=sys.stderr,
        )
        return 1
    print(
        f"state-paths-check: {len(OWNED)} names under the skein home are joined only in "
        f"src/state/, and `skein_home()` is called outside it only as a `state::` argument or by "
        f"the {len(HOME_USERS)} file(s) in `HOME_USERS`; the {len(FORMATS)} file(s) in `FORMATS` "
        f"are read and written only by their `state::` module, and clippy.toml refuses a file "
        f"lock taken outside `state::locks`"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())

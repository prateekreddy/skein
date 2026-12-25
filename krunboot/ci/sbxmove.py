#!/usr/bin/env python3
"""A fixture sbx fleet, moved onto skein's own VM by `skein-fleet migrate`, and the checks after.

    sbxmove.py plant HOME FLEET            lay out an sbx fleet's volume and boxes, with made-up
                                           credentials, as tests/migrate_fleetmove.rs does
    sbxmove.py snapshot HOME FLEET OUT     every file of the sbx fleet's root and of the volume
    sbxmove.py same BEFORE AFTER           exit 1 on any difference in the sbx fleet's root, the
                                           sandbox's own disk, between two snapshots
    sbxmove.py arrived HOME FLEET BOX_COPY REPORTS_COPY BEFORE
                                           exit 1 unless every class of thing arrived: BOX_COPY is
                                           the box as it is on the VM's skein-boxes volume (read
                                           off the disk image), REPORTS_COPY what it reports about
                                           itself there, BEFORE the sbx side's snapshot
    sbxmove.py vmwork HOME BOX REPORTS     work done while the VM owns the volume: a file and a
                                           rule in BOX, the box on the VM's volume (mounted), a
                                           line of its journal in REPORTS, its reports there, and a rule,
                                           a memory and a refreshed login on the volume
    sbxmove.py back HOME FLEET BEFORE      after `skein-fleet migrate --back`: exit 1 unless the
                                           box in FLEET is the VM's, with that work, the sbx copy
                                           from BEFORE is set aside whole, and the volume holds the
                                           VM's work and points where the sbx fleet sees it

The classes, and where each is after the move. The volume (~/.skein) is shared by both fleets, so
what is on it stays where it is and must be byte for byte what it was; the boxes move.

  on the VM's volume, moved   the box's checkout (its branch, a commit, a stash, uncommitted and
                              untracked work), its home, its own record of its rules, and of its
                              reports its journal and its last words
  on the shared volume        the repo's store (its memory), the
                              repo's rules, the owner's rules for the box, its conversation,
                              identities.json, the identity's GitHub token and the fleet's login

A credential never travels in a backup: the box's own Claude login stays behind, and the move
fails this check if it arrives. Nothing that holds a credential may be readable by anyone but the
person, on either side. The made-up secrets below are the only ones in the fixture, and this
prints none of them.
"""

import json
import os
import stat
import subprocess
import sys

TOKEN = "skein-ci-sbxmove-github-token"
LOGIN = '{"claudeAiOauth":{"accessToken":"skein-ci-sbxmove-claude-login"}}'
SECRETS = [TOKEN.encode(), b"skein-ci-sbxmove-claude-login"]
ORIGIN = "https://github.example/acme/web.git"
BOX = "web-main"
VM_HOME = "/mnt/host/.skein"

# Each class on the shared volume, by one file of it.
ON_VOLUME = {
    "the repo's memory": "repos/web/store/data/memory/MEMORY.md",
    "the repo's rules": "rules/web.jsonl",
    "the owner's rules for the box": f"boxes/{BOX}/rules.jsonl",
    "the box's conversation": f"boxes/{BOX}/claude-projects/-boxes-{BOX}-tree/s1.jsonl",
    "the identities": "identities.json",
    "the identity's GitHub token": "private/github-pats/acme-bot",
    "the fleet's Claude login": "private/fleet-home/.claude/.credentials.json",
}
# What a box's scripts once wrote into the repo's store. A server start takes it out of there, where
# every box of the repo can write (`src/reports.rs`, `clear_stores`).
OUT_OF_THE_STORE = f"repos/web/store/data/status/{BOX}.json"
# Each class that moves with the box, by one file of it, relative to the box's directory.
MOVED = {
    "the box's checkout": "tree/parser.rs",
    "the box's untracked work": "tree/notes.txt",
    "the box's home": "home/.config/notes",
    "the box's own rules": "home/.local/state/skein/rules.jsonl",
}
# What the box reports about itself, under the fleet root. Its history moves with it; its turn does
# not, since it is not running where it arrives.
REPORTS = f".skein/reports/{BOX}"
JOURNAL = "journal.md"
REPORTED = {JOURNAL: "did the parser\n", "session.json": '{"kind":"stop","lastMessage":"the parser is half done"}\n'}
TURN = {"turn.json": '{"status":"working","ts":"2026-12-01T10:00:00Z"}\n'}
JOURNAL_ON_THE_VM = "did the parser, then the tests\n"
STAYS_BEHIND = "home/.claude/.credentials.json"
# Work done while the VM owns the volume, appended to files the fixture plants: in the box, which
# a move back must carry, and on the volume, which both fleets see.
VM_WORK = {
    "tree/notes.txt": "written on the VM\n",
    "home/.local/state/skein/rules.jsonl": '{"rule":"set on the VM"}\n',
}
VOLUME_WORK = {
    "rules/web.jsonl": '{"rule":"set while the VM owned the volume"}\n',
    "repos/web/store/data/memory/MEMORY.md": "- remembered on the VM\n",
}
LOGIN_REFRESHED = '{"claudeAiOauth":{"accessToken":"skein-ci-sbxmove-claude-login-refreshed"}}'


def git(cwd, *args):
    env = dict(os.environ, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="/dev/null", GIT_OPTIONAL_LOCKS="0")
    out = subprocess.run(
        ["git", "-C", cwd, "-c", "user.name=t", "-c", "user.email=t@example.invalid", *args],
        capture_output=True,
        text=True,
        env=env,
    )
    if out.returncode != 0:
        raise SystemExit(f"git {args} in {cwd}: {out.stderr}")
    return out.stdout


def write(path, text, mode=None):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)
    if mode is not None:
        os.chmod(path, mode)


def plant(home, fleet):
    write(f"{home}/VERSION", "1\n")
    write(f"{home}/config.json", "{}\n")
    repos = [{"id": "web", "source": ORIGIN, "store": f"{home}/repos/web/store/data", "identity": "acme"}]
    write(f"{home}/repos.json", json.dumps(repos, indent=2) + "\n")
    write(f"{home}/identities.json", '{"identities":[{"id":"acme","credentials":[{"id":"acme-bot"}]}]}\n')
    os.makedirs(f"{home}/private", mode=0o700, exist_ok=True)
    os.chmod(f"{home}/private", 0o700)
    write(f"{home}/private/github-pats/acme-bot", TOKEN, 0o600)
    write(f"{home}/private/fleet-home/.claude/.credentials.json", LOGIN, 0o600)
    for name, rel in ON_VOLUME.items():
        if not os.path.exists(f"{home}/{rel}"):
            write(f"{home}/{rel}", json.dumps({"class": name}) + "\n")
    write(f"{home}/{OUT_OF_THE_STORE}", '{"status":"idle"}\n')

    base = os.path.dirname(os.path.abspath(fleet))
    seed = f"{base}/seed"
    os.makedirs(seed, exist_ok=True)
    git(seed, "init", "-q", "-b", "main")
    write(f"{seed}/parser.rs", "fn parse() {}\n")
    git(seed, "add", "parser.rs")
    git(seed, "commit", "-qm", "first")
    mirror = f"{home}/repos/web/mirror"
    git(base, "clone", "-q", "--mirror", seed, mirror)
    tree = f"{fleet}/{BOX}/tree"
    os.makedirs(os.path.dirname(tree), exist_ok=True)
    git(base, "clone", "-q", mirror, tree)
    git(tree, "remote", "add", "local", mirror)
    git(tree, "remote", "set-url", "origin", ORIGIN)
    git(tree, "checkout", "-q", "-b", "parser")
    write(f"{tree}/parser.rs", "fn parse() { todo!() }\n")
    git(tree, "commit", "-qam", "parser: start")
    write(f"{tree}/parser.rs", "fn parse() { stashed() }\n")
    git(tree, "stash", "push", "-q", "-m", "half an idea")
    write(f"{tree}/parser.rs", "fn parse() { uncommitted() }\n")
    write(f"{tree}/notes.txt", "untracked\n")
    write(f"{fleet}/{BOX}/home/.config/notes", "the box's own home\n")
    write(f"{fleet}/{BOX}/home/.local/state/skein/rules.jsonl", '{"rule":"the box keeps to src/"}\n')
    write(f"{fleet}/{BOX}/{STAYS_BEHIND}", LOGIN, 0o600)
    for name, text in {**REPORTED, **TURN}.items():
        write(f"{fleet}/{REPORTS}/{name}", text)


def print_of(top):
    """Relative path -> [mode, size, mtime, sha-ish content] of everything under top."""
    out = {}
    for d, dirs, files in os.walk(top):
        for n in sorted(dirs + files):
            p = os.path.join(d, n)
            st = os.lstat(p)
            if stat.S_ISLNK(st.st_mode):
                body = "link:" + os.readlink(p)
            elif stat.S_ISREG(st.st_mode):
                with open(p, "rb") as f:
                    body = f.read().hex()
            else:
                body = ""
            out[os.path.relpath(p, top)] = [st.st_mode, st.st_size if stat.S_ISREG(st.st_mode) else 0, int(st.st_mtime), body]
    return out


def snapshot(home, fleet):
    return {"fleet": print_of(fleet), "home": print_of(home)}


def differences(before, after, label):
    bad = []
    for key in sorted(set(before) | set(after)):
        if key not in after:
            bad.append(f"{label}: {key} is gone")
        elif key not in before:
            bad.append(f"{label}: {key} is new")
        elif before[key] != after[key]:
            what = ["mode", "size", "mtime", "content"]
            changed = [w for w, x, y in zip(what, before[key], after[key]) if x != y]
            bad.append(f"{label}: {key} differs in {', '.join(changed)}")
    return bad


def holds_secret(path):
    try:
        with open(path, "rb") as f:
            data = f.read()
    except OSError:
        return False
    return any(s in data for s in SECRETS)


def readable_secrets(top):
    """Files under top that hold a credential and that a group or others can read: the file grants
    it, and no directory on the way to it, below top, shuts them out."""
    bad = []
    for d, _, files in os.walk(top):
        for n in files:
            p = os.path.join(d, n)
            if os.path.islink(p) or not holds_secret(p):
                continue
            exposed = os.stat(p).st_mode & 0o044
            at = os.path.dirname(p)
            while exposed and at != top and at.startswith(top):
                if not os.stat(at).st_mode & 0o011:
                    exposed = 0
                at = os.path.dirname(at)
            if exposed:
                bad.append(f"{p} holds a credential and others can read it")
    return bad


def said_in(reports, name):
    """What the report `name` holds, or None when there is none."""
    try:
        with open(f"{reports}/{name}") as f:
            return f.read()
    except FileNotFoundError:
        return None


def arrived(home, fleet, copy, reports, before_file):
    with open(before_file) as f:
        before = json.load(f)
    bad = []
    old_box = {k[len(BOX) + 1 :]: v for k, v in before["fleet"].items() if k.startswith(BOX + "/")}
    new_box = print_of(copy)
    for name, rel in MOVED.items():
        if rel not in new_box:
            bad.append(f"{name} did not arrive: no {rel} on the VM's volume")
    if STAYS_BEHIND in new_box:
        bad.append("the box's Claude login travelled in the backup")
    old_box.pop(STAYS_BEHIND, None)
    # The one file a move rewrites: the `local` remote, from the path sbx saw the volume at.
    old_box.pop("tree/.git/config", None)
    new_box.pop("tree/.git/config", None)
    bad += differences(old_box, new_box, "the box")
    for name, text in REPORTED.items():
        if said_in(reports, name) != text:
            bad.append(f"the box's report {name} did not arrive as it was: {said_in(reports, name)!r}")
    for name, text in TURN.items():
        if said_in(reports, name) == text:
            bad.append(f"the box's report {name}, about a turn on the sbx fleet, arrived")
    for args in (["rev-parse", "--abbrev-ref", "HEAD"], ["stash", "list", "--format=%gs"],
                 ["status", "--porcelain=v1", "--untracked-files=all"]):
        if git(f"{fleet}/{BOX}/tree", *args) != git(f"{copy}/tree", *args):
            bad.append(f"the box's git {' '.join(args)} differs")
    with open(f"{copy}/tree/.git/config") as f:
        config = f.read()
    if f"{home}/repos/web/mirror" in config or f"{VM_HOME}/repos/web/mirror" not in config:
        bad.append("the box's `local` remote does not name the volume where the VM sees it")

    # The fleet now running on the volume owns it and may write to it, so each class is held to
    # its bytes and mode, not the whole volume to its snapshot.
    for name, rel in ON_VOLUME.items():
        was = before["home"].get(rel)
        if not os.path.exists(f"{home}/{rel}"):
            bad.append(f"{name} is gone from the volume ({rel})")
        elif was is None:
            bad.append(f"{name} was not in the snapshot ({rel})")
        else:
            now = print_of(os.path.dirname(f"{home}/{rel}")).get(os.path.basename(rel), was)
            if now[0] != was[0] or now[3] != was[3]:
                bad.append(f"{name} changed on the volume ({rel})")
    with open(f"{home}/repos.json") as f:
        repos = json.load(f)
    if repos[0]["store"] != f"{VM_HOME}/repos/web/store/data":
        bad.append(f"the repo's store still names {repos[0]['store']}, not the volume where the VM sees it")
    if repos[0].get("identity") != "acme":
        bad.append("the repo lost its identity")

    bad += readable_secrets(home)
    for d, _, files in os.walk(copy):
        for n in files:
            if holds_secret(os.path.join(d, n)):
                bad.append(f"a credential arrived on the VM's volume at {os.path.relpath(os.path.join(d, n), copy)}")
    if os.stat(f"{home}/private").st_mode & 0o077:
        bad.append(f"{home}/private is open to others ({oct(os.stat(home + '/private').st_mode & 0o777)})")

    for line in bad:
        print(line)
    classes = len(MOVED) + len(REPORTED) + len(ON_VOLUME)
    print(f"{classes} classes checked, {len(new_box)} files of the box compared: {len(bad)} problem(s)")
    return 1 if bad else 0


def vmwork(home, box, reports):
    # Appended in place, so each file keeps its owner, mode and project.
    for rel, line in VM_WORK.items():
        with open(f"{box}/{rel}", "a") as f:
            f.write(line)
    for rel, line in VOLUME_WORK.items():
        with open(f"{home}/{rel}", "a") as f:
            f.write(line)
    with open(f"{reports}/{JOURNAL}", "w") as f:
        f.write(JOURNAL_ON_THE_VM)
    with open(f"{home}/private/fleet-home/.claude/.credentials.json", "w") as f:
        f.write(LOGIN_REFRESHED)


def back(home, fleet, before_file):
    with open(before_file) as f:
        before = json.load(f)
    bad = []
    was = {k[len(BOX) + 1 :]: v for k, v in before["fleet"].items() if k.startswith(BOX + "/")}
    now = print_of(f"{fleet}/{BOX}")
    asides = sorted(os.listdir(f"{fleet}/.skein/set-aside")) if os.path.isdir(f"{fleet}/.skein/set-aside") else []
    if len(asides) != 1:
        bad.append(f"expected one set-aside copy of the sbx fleet from before the move, found {asides}")
    else:
        aside = f"{fleet}/.skein/set-aside/{asides[0]}/{BOX}"
        bad += differences(was, print_of(aside), "the sbx copy set aside")
        reported = {k[len(REPORTS) + 1 :]: v for k, v in before["fleet"].items() if k.startswith(REPORTS + "/")}
        aside_reports = f"{fleet}/.skein/set-aside/{asides[0]}/{REPORTS}"
        bad += differences(reported, print_of(aside_reports), "the sbx fleet's reports set aside")
        for args in (["rev-parse", "--abbrev-ref", "HEAD"], ["for-each-ref", "--format=%(refname) %(objectname)"],
                     ["stash", "list", "--format=%gs"], ["status", "--porcelain=v1", "--untracked-files=all"]):
            if git(f"{aside}/tree", *args) != git(f"{fleet}/{BOX}/tree", *args):
                bad.append(f"the box's git {' '.join(args)} differs from before the move")
    for rel, line in VM_WORK.items():
        expected = bytes.fromhex(was[rel][3]).decode() + line
        if rel not in now or bytes.fromhex(now[rel][3]).decode() != expected:
            bad.append(f"{rel}, written on the VM, did not come back as the VM wrote it")
        was.pop(rel)
        now.pop(rel, None)
    for name, text in {**REPORTED, JOURNAL: JOURNAL_ON_THE_VM}.items():
        if said_in(f"{fleet}/{REPORTS}", name) != text:
            bad.append(f"the box's report {name} did not come back as the VM had it")
    if STAYS_BEHIND in now:
        bad.append("the box's Claude login travelled in the backup")
    was.pop(STAYS_BEHIND, None)
    was.pop("tree/.git/config", None)
    now.pop("tree/.git/config", None)
    bad += differences(was, now, "the box come back")
    with open(f"{fleet}/{BOX}/tree/.git/config") as f:
        config = f.read()
    if f"{home}/repos/web/mirror" not in config or VM_HOME in config:
        bad.append("the box's `local` remote does not name the volume where the sbx fleet sees it")

    for rel, line in VOLUME_WORK.items():
        with open(f"{home}/{rel}") as f:
            if not f.read().endswith(line):
                bad.append(f"{rel}, written while the VM owned the volume, is not on it")
    with open(f"{home}/private/fleet-home/.claude/.credentials.json") as f:
        if f.read() != LOGIN_REFRESHED:
            bad.append("the login refreshed while the VM owned the volume is not on it")
    with open(f"{home}/repos.json") as f:
        repos = json.load(f)
    if repos[0]["store"] != f"{home}/repos/web/store/data":
        bad.append(f"the repo's store names {repos[0]['store']}, not the volume where the sbx fleet sees it")
    bad += readable_secrets(home)
    for d, _, files in os.walk(f"{fleet}/{BOX}"):
        for n in files:
            if holds_secret(os.path.join(d, n)):
                bad.append(f"a credential came back in the box at {os.path.relpath(os.path.join(d, n), fleet)}")

    for line in bad:
        print(line)
    print(f"{len(VM_WORK) + len(VOLUME_WORK) + 2} pieces of the VM's work and {len(was)} files of the box checked: {len(bad)} problem(s)")
    return 1 if bad else 0


def main(argv):
    if len(argv) == 4 and argv[1] == "plant":
        plant(argv[2], argv[3])
        return 0
    if len(argv) == 5 and argv[1] == "snapshot":
        with open(argv[4], "w") as f:
            json.dump(snapshot(argv[2], argv[3]), f)
        return 0
    if len(argv) == 4 and argv[1] == "same":
        with open(argv[2]) as f:
            before = json.load(f)
        with open(argv[3]) as f:
            after = json.load(f)
        # The sandbox's own disk: its boxes, exactly as they were. The volume is the fleet's that
        # took it over, and `arrived` holds what is on it to its classes.
        bad = differences(before["fleet"], after["fleet"], "the sbx fleet's root")
        for line in bad:
            print(line)
        print(f"the sbx fleet's root: {len(before['fleet'])} entries compared, {len(bad)} difference(s)")
        return 1 if bad else 0
    if len(argv) == 7 and argv[1] == "arrived":
        return arrived(argv[2], argv[3], argv[4], argv[5], argv[6])
    if len(argv) == 5 and argv[1] == "vmwork":
        vmwork(argv[2], argv[3], argv[4])
        return 0
    if len(argv) == 5 and argv[1] == "back":
        return back(argv[2], argv[3], argv[4])
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))

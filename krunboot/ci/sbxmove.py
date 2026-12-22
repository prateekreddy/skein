#!/usr/bin/env python3
"""A fixture sbx fleet, moved onto skein's own VM by `skein-fleet migrate`, and the checks after.

    sbxmove.py plant HOME FLEET            lay out an sbx fleet's volume and boxes, with made-up
                                           credentials, as tests/migrate_fleetmove.rs does
    sbxmove.py snapshot HOME FLEET OUT     every file of the sbx fleet's root and of the volume
    sbxmove.py same BEFORE AFTER           exit 1 on any difference in the sbx fleet's root, the
                                           sandbox's own disk, between two snapshots
    sbxmove.py arrived HOME FLEET BOX_COPY BEFORE
                                           exit 1 unless every class of thing arrived: BOX_COPY is
                                           the box as it is on the VM's skein-boxes volume (read
                                           off the disk image), BEFORE the sbx side's snapshot

The classes, and where each is after the move. The volume (~/.skein) is shared by both fleets, so
what is on it stays where it is and must be byte for byte what it was; the boxes move.

  on the VM's volume, moved   the box's checkout (its branch, a commit, a stash, uncommitted and
                              untracked work), its home, and its own record of its rules
  on the shared volume        the repo's store (its memory and the box's status report), the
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
    "the box's status report": f"repos/web/store/data/status/{BOX}.json",
    "the repo's rules": "rules/web.jsonl",
    "the owner's rules for the box": f"boxes/{BOX}/rules.jsonl",
    "the box's conversation": f"boxes/{BOX}/claude-projects/-boxes-{BOX}-tree/s1.jsonl",
    "the identities": "identities.json",
    "the identity's GitHub token": "private/github-pats/acme-bot",
    "the fleet's Claude login": "private/fleet-home/.claude/.credentials.json",
}
# Each class that moves with the box, by one file of it, relative to the box's directory.
MOVED = {
    "the box's checkout": "tree/parser.rs",
    "the box's untracked work": "tree/notes.txt",
    "the box's home": "home/.config/notes",
    "the box's own rules": "home/.local/state/skein/rules.jsonl",
}
STAYS_BEHIND = "home/.claude/.credentials.json"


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
    os.makedirs(f"{fleet}/.skein", exist_ok=True)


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


def arrived(home, fleet, copy, before_file):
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
    classes = len(MOVED) + len(ON_VOLUME)
    print(f"{classes} classes checked, {len(new_box)} files of the box compared: {len(bad)} problem(s)")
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
    if len(argv) == 6 and argv[1] == "arrived":
        return arrived(argv[2], argv[3], argv[4], argv[5])
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))

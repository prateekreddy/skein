#!/usr/bin/env python3
"""The archives the boot test's security-update check installs from (security.sh), made on the host.

    secrepo.py OUT

OUT/debs holds version 1 of each package, which the guest starts with. The archives beside it are:
  one     Debian's security archive by its Release file, with version 2 of a service's package and of
          a `linux-image-` package;
  two     the same, and version 2 of a package whose install is cut off part way;
  forged  the same as `two`, signed by a key that is not the archive's;
  other   Debian's main archive by its Release file, with version 2 of one more package.
OUT/key.gpg is the key that signs all but `forged`.
"""
import hashlib
import os
import shutil
import subprocess
import sys
import tempfile

SERVICE = """[Unit]
Description=boot test: a service that holds work

[Service]
ExecStart=/usr/lib/skein-ci/held 100000

[Install]
WantedBy=multi-user.target
"""

# What debhelper puts in a package with a service, by hand: a new version asks for a restart.
SERVICE_POSTINST = """#!/bin/sh
set -e
systemctl daemon-reload
systemctl enable -q skein-ci-held.service
if [ -n "$2" ]; then act=restart; else act=start; fi
deb-systemd-invoke $act skein-ci-held.service || true
"""

# The first install of version 2 ends with dpkg killed under it, as by the machine going off.
CUT_POSTINST = """#!/bin/sh
set -e
[ "$2" = 1 ] || exit 0
[ ! -e /var/lib/skein-ci-cut ] || exit 0
touch /var/lib/skein-ci-cut
kill -9 $PPID
sleep 5
"""


def run(*argv, **kw):
    return subprocess.run(argv, check=True, stdout=subprocess.PIPE, **kw).stdout


def deb(into, arch, name, version, files, postinst=None):
    """Build one package in `into`; `files` is path to (mode, bytes). Returns its Packages entry."""
    with tempfile.TemporaryDirectory() as top:
        os.chmod(top, 0o755)
        files = dict(files)
        files["usr/share/%s/version" % name] = (0o644, version.encode())
        control = ("Package: %s\nVersion: %s\nArchitecture: %s\nMaintainer: boot test <root@localhost>\n"
                   "Section: admin\nPriority: optional\nDescription: made for skein's boot test\n"
                   % (name, version, arch))
        files["DEBIAN/control"] = (0o644, control.encode())
        if postinst:
            files["DEBIAN/postinst"] = (0o755, postinst.encode())
        for path, (mode, body) in files.items():
            at = os.path.join(top, path)
            os.makedirs(os.path.dirname(at), exist_ok=True)
            with open(at, "wb") as f:
                f.write(body)
            os.chmod(at, mode)
        for d, _, _ in os.walk(top):
            os.chmod(d, 0o755)
        file = "%s_%s_%s.deb" % (name, version, arch)
        run("dpkg-deb", "--root-owner-group", "-b", top, os.path.join(into, file))
    body = open(os.path.join(into, file), "rb").read()
    return control + "Filename: pool/%s\nSize: %d\nSHA256: %s\n" % (
        file, len(body), hashlib.sha256(body).hexdigest())


def archive(at, arch, suite, codename, label, packages, home):
    """An archive at `at` with `packages` (deb()'s arguments), signed with the key in `home`."""
    pool = os.path.join(at, "pool")
    dist = os.path.join(at, "dists", codename)
    index = "main/binary-%s/Packages" % arch
    os.makedirs(pool)
    os.makedirs(os.path.join(dist, os.path.dirname(index)))
    body = "\n".join(deb(pool, arch, *p) for p in packages).encode()
    with open(os.path.join(dist, index), "wb") as f:
        f.write(body)
    release = ("Origin: Debian\nLabel: %s\nSuite: %s\nCodename: %s\nDate: %s\nArchitectures: %s\n"
               "Components: main\nSHA256:\n %s %d %s\n" % (
                   label, suite, codename, run("date", "-Ru").decode().strip().replace("+0000", "UTC"),
                   arch, hashlib.sha256(body).hexdigest(), len(body), index))
    run("gpg", "--homedir", home, "--batch", "--yes", "--digest-algo", "SHA512", "--clearsign",
        "-o", os.path.join(dist, "InRelease"), input=release.encode())


def key(name):
    """A new key in a home of its own, whose path is short enough for gpg-agent's socket."""
    home = tempfile.mkdtemp(prefix="gk", dir="/tmp")
    run("gpg", "--homedir", home, "--batch", "--pinentry-mode", "loopback", "--passphrase", "",
        "--quick-gen-key", name, "rsa3072", "sign", "1d", stderr=subprocess.DEVNULL)
    return home


def main():
    out = sys.argv[1]
    arch = run("dpkg", "--print-architecture").decode().strip()
    held = {
        "usr/lib/skein-ci/held": (0o755, open(shutil.which("sleep"), "rb").read()),
        "usr/lib/systemd/system/skein-ci-held.service": (0o644, SERVICE.encode()),
    }
    of = {
        "held": lambda v: ("skein-ci-held", v, held, SERVICE_POSTINST),
        "kernel": lambda v: ("linux-image-skein-ci", v, {}),
        "cut": lambda v: ("skein-ci-cut", v, {}, CUT_POSTINST),
        "other": lambda v: ("skein-ci-other", v, {}),
    }
    debs = os.path.join(out, "debs")
    os.makedirs(debs)
    for make in of.values():
        deb(debs, arch, *make("1"))
    ours, theirs = key("skein boot test archive"), key("somebody else")
    try:
        security = ("stable-security", "trixie-security", "Debian-Security")
        one, two = [of["held"]("2"), of["kernel"]("2")], [of["cut"]("2")]
        archive(os.path.join(out, "one"), arch, *security, one, ours)
        archive(os.path.join(out, "two"), arch, *security, one + two, ours)
        archive(os.path.join(out, "forged"), arch, *security, one + two, theirs)
        archive(os.path.join(out, "other"), arch, "stable", "trixie", "Debian", [of["other"]("2")], ours)
        with open(os.path.join(out, "key.gpg"), "wb") as f:
            f.write(run("gpg", "--homedir", ours, "--batch", "--export"))
    finally:
        for home in (ours, theirs):
            subprocess.run(["gpgconf", "--homedir", home, "--kill", "all"], check=False)
            shutil.rmtree(home, ignore_errors=True)


if __name__ == "__main__":
    main()

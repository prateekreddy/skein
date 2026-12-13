"""Where a tool that runs cargo builds, asked of `tools/gates.sh` rather than derived a second time.

`tools/gates.sh`'s `build_env` is the one derivation (SKEIN-1808): an explicit `$CARGO_TARGET_DIR`
wins; inside a linked worktree the default is the MAIN checkout's `.target`, with
`$CARGO_PROFILE_DEV_DEBUG=line-tables-only` unless that is set too; anywhere else it is the checkout's
own `.target`. `alone-check.py` and `coverage-check.py` run cargo themselves, and run by hand they
used to inherit whatever the shell had — in a lane that had not exported it, nothing, so cargo
built `target/` in the worktree: a second copy of every dependency beside the shared one, which is
the disk this rule exists to save. Run from `gates.sh` they already had its export, and this returns it unchanged.

Not a gate: it has no verdict, and `gates.sh --check` declares it in `not_a_gate` for that reason.
"""

import os
import subprocess
import sys

TOOLS = os.path.dirname(os.path.abspath(__file__))


def cargo_env(root, environ=None):
    """`environ` (default: this process's) with the cargo settings `gates.sh` would build `root` with.

    Exits with the script's own words if it cannot answer: building somewhere unasked is the defect
    this exists to stop, so a guess is worse than no build.
    """
    env = dict(os.environ if environ is None else environ)
    proc = subprocess.run(
        ["bash", os.path.join(TOOLS, "gates.sh"), "--build-env", root],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    if proc.returncode != 0:
        sys.exit(
            "`tools/gates.sh --build-env` exited %d and said: %s"
            % (proc.returncode, proc.stderr.strip() or "(nothing)")
        )
    for line in proc.stdout.splitlines():
        name, sep, value = line.partition("=")
        if not sep or not name.startswith("CARGO_"):
            sys.exit("`tools/gates.sh --build-env` printed a line this cannot read: %r" % line)
        env[name] = value
    if "CARGO_TARGET_DIR" not in env or not env["CARGO_TARGET_DIR"]:
        sys.exit("`tools/gates.sh --build-env` named no CARGO_TARGET_DIR")
    return env


if __name__ == "__main__":
    # `python3 tools/buildenv.py [<worktree>]`: the settings, as the tools that import this see them.
    got = cargo_env(sys.argv[1] if len(sys.argv) > 1 else os.path.dirname(TOOLS))
    for key in ("CARGO_TARGET_DIR", "CARGO_PROFILE_DEV_DEBUG"):
        if got.get(key):
            print("%s=%s" % (key, got[key]))

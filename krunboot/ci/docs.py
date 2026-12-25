#!/usr/bin/env python3
"""Run the commands README.md and docs/operating.md give for skein's own VM, as they are written there.

    docs.py run STEP...   run each step's blocks, in the order the documents have them
    docs.py check         every such command is in a marked block, and install.yml runs each step

A block is run when the line above its fence is `<!-- run: STEP -->`, which a reader does not see.
Blocks of one step are one bash session, so what one exports the next has. The one thing changed on
the way is where a release is fetched from: $RELEASE_URL, the release install.yml serves, in place of
GitHub's.
"""

import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
DOCS = ["README.md", "docs/operating.md"]
WORKFLOW = ".github/workflows/install.yml"
RELEASES = "https://github.com/prateekreddy/skein/releases/latest/download"
BLOCK = re.compile(r"(?:^ *<!-- run: (\w+) -->\n)?^( *)```\w*\n(.*?)^ *```$", re.M | re.S)
OURS = re.compile(r"^ *skein-fleet |" + re.escape(RELEASES), re.M)


def read(path):
    with open(os.path.join(ROOT, path), encoding="utf-8") as f:
        return f.read()


def blocks():
    """(document, step or None, commands) for each fenced block, in order."""
    for doc in DOCS:
        for step, indent, body in BLOCK.findall(read(doc)):
            yield doc, step or None, re.sub("^" + indent, "", body, flags=re.M)


def check():
    bad = [f"{doc}: no step runs this:\n{body}" for doc, step, body in blocks() if not step and OURS.search(body)]
    said = {step for _, step, _ in blocks() if step}
    ran = {s for line in re.findall(r"ci/docs\.py run ([a-z]+(?: [a-z]+)*)", read(WORKFLOW)) for s in line.split()}
    bad += [f"the documents have the step {s}, and {WORKFLOW} does not run it" for s in sorted(said - ran)]
    bad += [f"{WORKFLOW} runs the step {s}, and the documents have none" for s in sorted(ran - said)]
    if not said:
        bad.append("the documents have no step at all")
    return bad


def run(step):
    found = [body for _, s, body in blocks() if s == step]
    if not found:
        sys.exit(f"docs.py: the documents have no step {step}")
    script = "".join(found)
    print(f"docs.py: {step}, as the documents have it:\n{script}", flush=True)
    script = script.replace(RELEASES, os.environ["RELEASE_URL"])
    done = subprocess.run(["bash", "-euo", "pipefail", "-c", script], check=False)
    if done.returncode:
        sys.exit(f"docs.py: the step {step} ended with {done.returncode}")


if __name__ == "__main__":
    if sys.argv[1:] == ["check"]:
        wrong = check()
        print("\n".join(wrong) or "docs.py: every command for the VM is one install.yml runs")
        sys.exit(bool(wrong))
    if len(sys.argv) < 3 or sys.argv[1] != "run":
        sys.exit(__doc__)
    for name in sys.argv[2:]:
        run(name)

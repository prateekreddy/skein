#!/usr/bin/env python3
"""List the assertions that pin a refusal by its words. An enumerator, NOT a gate.

`docs/refusal-pins.md` is the triage of these sites (SKEIN-946): for each one, whether the action it
drives has another real refusal that can fire on some machines, and so whether the pin has to say
which others it recognises (`testutil::pinned_refusal`). That document says why this is not a gate
and cannot be made into one. This script is how its population is derived rather than asserted.

THE SHAPE, as read here. An `assert!` (or `debug_assert!`) whose condition contains a POSITIVE
`<name>[.<method>()...].contains(` (one with no `!` in front of it), where `<name>` is bound, in the
same function and above the assert, by a statement that mentions `unwrap_err`, `expect_err`,
`.err()` or `Err(` (kind `err`), or failing that one that mentions `stderr` (kind `stderr`).
Everything else is kind `other`. One row per assert: an assert with an `err` receiver is `err`.

WHAT IT MISSES, ON PURPOSE AND BY CONSTRUCTION. The reading is text, not types, so a refusal that
does not arrive through one of those words is `other`: an `Option<String>` returned by a
`refuse_*` function, a `match` arm that binds the reason, a closure parameter, a helper that
returns the stderr it read. Counted at the commit the document was written against: 1,441 asserts
of the shape, 294 of them `err` or `stderr`, and 253 of the `other` 1,147 with a receiver named
`err`, `e`, `why`, `refusal`, `refused`, `error`, `said`, `msg` or `message`. That gap is the first
half of the document's answer to "can a gate find this".

  python3 tools/refusal-pins.py             the counts, per kind and per file
  python3 tools/refusal-pins.py --list      one row per `err`/`stderr` site: path:line, receiver,
                                            kind, and the binding statement's first line
  python3 tools/refusal-pins.py --list --all   every kind, `other` included
"""

import bisect
import collections
import os
import re
import sys

ROOTS = ("src/", "tests/", "warden/")
ASSERT = re.compile(r"\b(?:debug_)?assert!\s*\(")
RECEIVER = re.compile(
    r"(!?)\s*(?:&)?\(?\s*([A-Za-z_]\w*)((?:\s*\.\s*\w+(?:::<[^>]*>)?\([^()]*\))*)\s*\.\s*contains\("
)
FN = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s")


def close_of(text, i):
    """The index of the `)` that closes the `(` at `i`, stepping over string literals."""
    depth, j, in_str = 0, i, False
    while j < len(text):
        c = text[j]
        if in_str:
            if c == "\\":
                j += 2
                continue
            if c == '"':
                in_str = False
        elif c == '"':
            in_str = True
        elif c == "(":
            depth += 1
        elif c == ")":
            depth -= 1
            if depth == 0:
                return j
        j += 1
    return len(text)


def first_argument(body):
    depth, k, in_str = 0, 0, False
    while k < len(body):
        c = body[k]
        if in_str:
            if c == "\\":
                k += 2
                continue
            if c == '"':
                in_str = False
        elif c == '"':
            in_str = True
        elif c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
        elif c == "," and depth == 0:
            return body[:k]
        k += 1
    return body


def binding(lines, at, name):
    """The statement above line `at`, in the same function, that binds `name`: (line, text)."""
    n_ = re.escape(name)
    binds = re.compile(
        rf"\blet\s+(?:mut\s+)?{n_}\b|Err\(\s*(?:ref\s+)?{n_}\s*\)|\|\s*{n_}\s*\||\bfn\s+\w+[^)]*\b{n_}\s*:"
    )
    for n in range(at, max(-1, at - 600), -1):
        here = binds.search(lines[n])
        if here and (n < at or re.search(r"\b(?:let|Err)\b", lines[n])):
            stmt, m = lines[n], n
            while (
                ";" not in stmt
                and "=>" not in stmt
                and "{" not in stmt.split("=")[-1]
                and m + 1 < len(lines)
                and m - n < 12
            ):
                m += 1
                stmt += "\n" + lines[m]
            return n + 1, stmt
        if FN.match(lines[n]):
            return None, ""
    return None, ""


def kind_of(chain, stmt):
    text = chain + " " + stmt
    if re.search(r"unwrap_err|expect_err|\.err\(\)|Err\(", text):
        return "err"
    if "stderr" in text:
        return "stderr"
    return "other"


def sites(root):
    rank = {"err": 0, "stderr": 1, "other": 2}
    best = {}
    for top in ROOTS:
        for dirpath, dirnames, filenames in os.walk(os.path.join(root, top)):
            dirnames[:] = [d for d in dirnames if d not in ("target", "node_modules")]
            for f in sorted(filenames):
                if not f.endswith(".rs"):
                    continue
                path = os.path.join(dirpath, f)
                rel = os.path.relpath(path, root)
                text = open(path, encoding="utf-8", errors="replace").read()
                lines = text.split("\n")
                starts = [0]
                for line in lines:
                    starts.append(starts[-1] + len(line) + 1)
                for m in ASSERT.finditer(text):
                    opening = m.end() - 1
                    cond = first_argument(text[opening + 1 : close_of(text, opening)])
                    for r in RECEIVER.finditer(cond):
                        negated, name, chain = r.group(1), r.group(2), r.group(3) or ""
                        if negated or name == "self":
                            continue
                        at = bisect.bisect_right(starts, opening + 1 + r.start(2)) - 1
                        bound_at, stmt = binding(lines, at, name)
                        row = (
                            rel,
                            bisect.bisect_right(starts, m.start()),
                            name,
                            kind_of(chain, stmt),
                            stmt.strip().split("\n")[0][:110],
                        )
                        key = row[:2]
                        if key not in best or rank[row[3]] < rank[best[key][3]]:
                            best[key] = row
    return sorted(best.values())


def main(argv):
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    rows = sites(root)
    if "--list" in argv:
        for rel, line, name, kind, stmt in rows:
            if kind != "other" or "--all" in argv:
                print(f"{rel}:{line}\t{name}\t{kind}\t{stmt}")
        return 0
    kinds = collections.Counter(r[3] for r in rows)
    print(f"{len(rows)} asserts pin a string by .contains(): " + ", ".join(f"{k} {kinds[k]}" for k in ("err", "stderr", "other")))
    for kind in ("err", "stderr"):
        files = collections.Counter(r[0] for r in rows if r[3] == kind)
        print(f"\n{kind}: {sum(files.values())} sites in {len(files)} files")
        for f, n in sorted(files.items(), key=lambda x: (-x[1], x[0])):
            print(f"  {n:4d}  {f}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

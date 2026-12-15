#!/usr/bin/env python3
"""No timer in the page asks an `/api/` route on a clock, unless a comment says why no event can.

The page draws from one event stream (`/api/events`, src/stream.rs): the board, the Inbox, the
rail's gauges and the loops skein runs arrive on it, and a route whose answer changed is named on it
(`stale`), so the page asks that route then and not before (SKEIN-1523). A `setInterval` that asks
a route every few seconds is the shape that replaced: every tab asks whether or not anything moved,
and what it shows is as old as the clock allows.

**What is left on a clock, and why each may be.** A few answers are samples that only exist when
somebody asks — a box's load over the last half second, the bytes a move has written so far, whether
a tunnel's near end answers a handshake — or are asked by a page the stream will not serve (one with
no token yet). Each such timer carries, in the comment block directly above it or above the function
it is in, a line with `poll-check:` and the reason. A marker on a timer that asks no route is
refused too, so a reason cannot outlive the poll it excused.

WHY THIS IS A GATE AND NOT A TEST. The rule is about the next timer somebody writes, and a browser
test can only see the timers that exist. `tests/ui/stream.mjs` proves the stream's own wiring asks
nothing on a timer; this proves nothing outside it does either.

WHAT COUNTS AS ASKING A ROUTE. The timer's callback is read up to its closing parenthesis. It asks a
route if its text holds `/api/`, or if a function it names does — called, or handed on as a
callback, as `setInterval(askAgain, 2000)` hands one: each name in it is looked up
as a `function NAME(` or a `const`/`let NAME = … =>` anywhere in `src/web/next/*.js`, and that body is
read the same way, four calls deep. A route built from a variable with no `/api/` in sight is not
seen; the page builds none.

Usage:
    python3 tools/poll-check.py      # non-zero, and every timer that polls without a reason
"""
import glob
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PAGE = "src/web/next"
MARKER = "poll-check:"
DEPTH = 4

DEF = re.compile(
    r"(?:^|[^\w$.])(?:async\s+)?function\s+([A-Za-z_$][\w$]*)\s*\("
    r"|(?:^|[^\w$.])(?:const|let)\s+([A-Za-z_$][\w$]*)\s*=\s*(?:async\s*)?(?:\([^)]*\)|[A-Za-z_$][\w$]*)\s*=>"
)
NAMED = re.compile(r"(?<![\w$.])([A-Za-z_$][\w$]*)")
KEYWORDS = {"if", "for", "while", "switch", "catch", "function", "return", "typeof", "await", "new"}


def strip_comment(line):
    """The line without a `//` comment, outside quotes. Good enough for this page's code."""
    quote = None
    for i, ch in enumerate(line):
        if quote:
            if ch == "\\":
                continue
            if ch == quote:
                quote = None
        elif ch in "'\"`":
            quote = ch
        elif line.startswith("//", i) and (i == 0 or line[i - 1] != ":"):
            return line[:i]
    return line


def matching(text, start, open_ch, close_ch):
    """Index just past the bracket closing the one at `start`, skipping quoted text."""
    depth, quote, i = 0, None, start
    while i < len(text):
        ch = text[i]
        if quote:
            if ch == "\\":
                i += 2
                continue
            if ch == quote:
                quote = None
        elif ch in "'\"`":
            quote = ch
        elif ch == open_ch:
            depth += 1
        elif ch == close_ch:
            depth -= 1
            if depth == 0:
                return i + 1
        i += 1
    return len(text)


def bodies(files):
    """Every named function's body across the page, by name (a name defined twice keeps both)."""
    out = {}
    for text in files.values():
        for m in DEF.finditer(text):
            name = m.group(1) or m.group(2)
            brace = text.find("{", m.end())
            line_end = text.find("\n", m.end())
            if brace < 0 or (m.group(2) and line_end >= 0 and brace > line_end):
                body = text[m.end() : line_end if line_end >= 0 else len(text)]
            else:
                body = text[brace : matching(text, brace, "{", "}")]
            out.setdefault(name, []).append(body)
    return out


def asks_a_route(text, defs, depth=0, seen=None):
    seen = set() if seen is None else seen
    if "/api/" in text:
        return True
    if depth >= DEPTH:
        return False
    for name in NAMED.findall(text):
        if name in KEYWORDS or name in seen or name not in defs:
            continue
        seen.add(name)
        if any(asks_a_route(b, defs, depth + 1, seen) for b in defs[name]):
            return True
    return False


def comment_above(lines, at):
    """The contiguous `//` block directly above line `at` (0-based)."""
    out = []
    i = at - 1
    while i >= 0 and lines[i].lstrip().startswith("//"):
        out.append(lines[i])
        i -= 1
    return out


def enclosing_function(lines, at):
    """The line of the nearest function definition above `at` that is still open there."""
    depth = 0
    for i in range(at, -1, -1):
        code = strip_comment(lines[i])
        if i != at:
            depth += code.count("}") - code.count("{")
        if depth < 0 and DEF.search(code):
            return i
        if depth < 0:
            depth = 0
    return None


def check(root=ROOT):
    files = {}
    for path in sorted(glob.glob(os.path.join(root, PAGE, "*.js"))):
        with open(path, encoding="utf-8") as f:
            files[os.path.relpath(path, root)] = f.read()
    defs = bodies({p: "\n".join(strip_comment(l) for l in t.split("\n")) for p, t in files.items()})
    problems, excused = [], 0
    for rel, text in files.items():
        lines = text.split("\n")
        code = "\n".join(strip_comment(l) for l in lines)
        for m in re.finditer(r"(?<![\w$.])setInterval\s*\(", code):
            line = code.count("\n", 0, m.start())
            callback = code[m.end() - 1 : matching(code, m.end() - 1, "(", ")")]
            reasons = comment_above(lines, line)
            fn = enclosing_function(lines, line)
            if fn is not None:
                reasons += comment_above(lines, fn)
            marked = [r for r in reasons if MARKER in r]
            polls = asks_a_route(callback, defs)
            where = f"{rel}:{line + 1}"
            if polls and not marked:
                problems.append(
                    f"{where}: a timer asks an /api/ route on a clock. Carry it on the event stream "
                    f"(a `stale` from whatever writes it, or the value itself, src/stream.rs), or say "
                    f"in the comment above why no event can, on a line with `{MARKER}`"
                )
            elif polls:
                if not any(r.split(MARKER, 1)[1].strip() for r in marked):
                    problems.append(f"{where}: `{MARKER}` with no reason after it")
                excused += 1
            elif marked:
                problems.append(
                    f"{where}: `{MARKER}` on a timer that asks no /api/ route — the reason has "
                    f"outlived the poll it excused; remove it"
                )
    return problems, excused, len(files)


def main():
    problems, excused, n = check()
    for p in problems:
        print(f"poll-check: {p}")
    if problems:
        print(f"\n{len(problems)} problem(s) in {PAGE}/*.js")
        return 1
    print(f"poll-check: no timer in {n} file(s) of {PAGE} asks a route on a clock but the {excused} that say why")
    return 0


if __name__ == "__main__":
    sys.exit(main())

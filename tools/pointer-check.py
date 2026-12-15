#!/usr/bin/env python3
"""Every "Settings → X" a person can read names a place the cockpit has.

A pointer is only worth anything if following it arrives somewhere. They are written in Rust error
strings, shell scripts and the page, far from where the pages are declared, so they drift: "Settings
→ Repos" on a button whose pane reads "Repositories", "Settings → GitHub App ID" with the pane
between them left out, and, when /next became the only cockpit, every pointer into the old page's
panes naming a place that was gone (SKEIN-1188, SKEIN-1733).

WHY THIS IS A GATE AND NOT A TEST. It was a cockpit node test, which read the source. What it
holds is a property of the text in the repository: a pointer is a sentence in a Rust refusal that may
need a fleet to arise, a line in `bootstrap.sh`, a string in the page, and no test can make every one
of them be said. That is what the gates in `tools/` hold (CONTRIBUTING.md, "Comments and tests"), as
`verb-check` holds every `skein <verb>` a line tells somebody to type.

The rule, read out of the markup rather than kept here: the words after "Settings → " (or
"Settings, under ") start with the label of one of /next's Settings pages, each a row of
`SETTING_PAGES` in src/web/next/settings.js. A further "→ X" whose X starts with a capital names a
place too, and has to be something that page draws: a heading, a label, a field or a button, read
out of its page part (src/web/next/<id>.js) and its module (cockpit/src/<id>.mjs), the id being its
body's, or its key's where no part is named after its body. A lower-case one is an instruction
("→ add a GitHub App…") and is not a place. And no string names a place only the old cockpit had.

Only what a person reads is checked: comments are skipped, and so are a Rust file's tests. The built
files (src/web/vendor/, src/web/next.html) are not read: they are these parts.

Usage:
    python3 tools/pointer-check.py      # non-zero, and every pointer that leads nowhere
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def decode(s):
    return s.replace("&amp;", "&").replace("&rarr;", "→").replace("&#39;", "'")


# What a page draws that a pointer could name. Read loosely on purpose, since the page is drawn by
# script: a place is any of these spelled out in the page part or its module.
PLACE = [
    re.compile(r"<h1>([^<$]+)</h1>"),
    re.compile(r'class="lab">([^<$]+)<'),
    re.compile(r"<label>([^<$]+)<"),
    re.compile(r">([A-Z][^<>$]{1,60})</button>"),
    re.compile(r'\b(?:label|title|offer|button): "([^"]+)"'),
]


def drawn(part):
    out = set()
    for rel in (f"src/web/next/{part}.js", f"cockpit/src/{part}.mjs"):
        if not os.path.exists(os.path.join(ROOT, rel)):
            continue
        body = read(rel)
        for pattern in PLACE:
            for m in pattern.finditer(body):
                out.add(decode(m.group(1)).strip())
    return [p for p in out if p]


ROW = re.compile(r'\{\s*key: "([^"]+)",\s*label: "([^"]+)",[^\n]*?\bbody: "([^"]+)"')


def pages():
    """/next's Settings pages, by the name a pointer uses, each with what it draws."""
    src = read("src/web/next/settings.js")
    start = src.find("const SETTING_PAGES = [")
    end = src.find("\n];\n", start)
    if start < 0 or end < 0:
        sys.exit("pointer-check: src/web/next/settings.js has no SETTING_PAGES list")
    found = {}
    for key, label, body in ROW.findall(src[start:end]):
        part = body if os.path.exists(os.path.join(ROOT, f"src/web/next/{body}.js")) else key
        found[label] = drawn(part)
    return found


SKIP = ("src/web/vendor/", "src/web/next.html")
SPEAKS = re.compile(r"\.(rs|js|mjs|sh|html)$")
SHEBANG = re.compile(r"^#!.*\b(python3?|sh|bash)\b")


def sources():
    """Every file a person-facing string can come from, less the built files."""
    out = []
    for top in ("src", "cockpit/src"):
        for dirpath, dirs, files in os.walk(os.path.join(ROOT, top)):
            dirs.sort()
            rel_dir = os.path.relpath(dirpath, ROOT)
            for name in sorted(files):
                rel = os.path.join(rel_dir, name)
                if rel.startswith(SKIP):
                    continue
                # A script with no extension under a bin folder (src/plugin/bin/skein-mcp) speaks too.
                script = (
                    "." not in name
                    and rel_dir.endswith("/bin")
                    and SHEBANG.match(read(rel).split("\n", 1)[0])
                )
                if SPEAKS.search(name) or script:
                    out.append(rel)
    out.append("bootstrap.sh")
    return out


def readable(rel):
    """A file's text with its comments (and a Rust file's tests) gone and its Rust `\\`
    continuations joined, so a pointer broken across two source lines is read as one sentence."""
    body = read(rel)
    if rel.endswith(".html"):
        body = re.sub(r"<!--[\s\S]*?-->", "", body)
    hashed = rel.endswith(".sh") or "." not in os.path.basename(rel)
    comment = re.compile(r"^\s*#") if hashed else re.compile(r"^\s*(//|\*|/\*)")
    lines = body.split("\n")
    if rel.endswith(".rs") and "#[cfg(test)]" in [l.strip() for l in lines]:
        lines = lines[: [l.strip() for l in lines].index("#[cfg(test)]")]
    text = "\n".join(l for l in lines if not comment.match(l))
    return re.sub(r"\\\n\s*", "", text) if rel.endswith(".rs") else text


# Pointers into OTHER products' settings, which are not the cockpit's to have. Named, each with where
# it is, so this list cannot quietly become a way to excuse the cockpit's own.
ELSEWHERE = [
    "Developer settings",  # github.com's, in src/health/token.rs and cockpit/src/identities.mjs
    "Personal access tokens",  # Plane's, in src/web/next/tracking.js
]

# The old page's own words for where things were, which no place on /next is called. A string that
# says one sends a person to a page that is gone, whether or not it says "Settings →" first.
OLD_PLACES = ["GitHub & keys", "Your GitHub identity", "Write tokens", "the current cockpit"]

POINTER = re.compile(r"Settings(?: →| ->|, under) ([^\"`<\n]{1,120})")
DEEPER = re.compile(r"^ (?:→|->) (.*)$")


def main():
    known = pages()
    # The markup was read, not assumed: a parse that found no pages would pass everything.
    for want in ("Cost", "Fleet", "GitHub identities"):
        if want not in known:
            sys.exit(f"pointer-check: no {want} page was read from SETTING_PAGES: {list(known)}")
    if "Replace token" not in known["GitHub identities"] or "Memory" not in known["Fleet"]:
        sys.exit("pointer-check: the identities page's buttons or the Fleet page's rows were not read")

    wrong = []
    seen = 0
    for rel in sources():
        body = readable(rel)
        for old in OLD_PLACES:
            if old in body:
                wrong.append(f'{rel}: "{old}" — a place only the old cockpit had')
        for m in POINTER.finditer(body):
            said = decode(m.group(1))
            if any(said.startswith(e) for e in ELSEWHERE):
                continue
            seen += 1
            page = next(
                (p for p in known if said.startswith(p) and not re.match(r"\w", said[len(p) :])),
                None,
            )
            if page is None:
                wrong.append(
                    f'{rel}: "Settings → {said[:50]}" — the cockpit has no Settings page called that'
                )
                continue
            deeper = DEEPER.match(said[len(page) :])
            if deeper and re.match(r"[A-Z]", deeper.group(1)):
                place = deeper.group(1).lower()
                if not any(place.startswith(p.lower()) for p in known[page]):
                    wrong.append(
                        f'{rel}: "Settings → {page} → {deeper.group(1)[:50]}" — {page} draws '
                        "nothing called that"
                    )
    # Non-vacuity: a scan that matched nothing would pass everything.
    if seen <= 20:
        sys.exit(f"pointer-check: only {seen} pointers were found, so this read the wrong files")
    for line in wrong:
        print(line)
    if wrong:
        print(f"pointer-check: {len(wrong)} pointer(s) lead nowhere", file=sys.stderr)
        return 1
    print(f"pointer-check: {seen} pointers, each names a place the cockpit draws")
    return 0


if __name__ == "__main__":
    sys.exit(main())

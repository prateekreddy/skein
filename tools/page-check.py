#!/usr/bin/env python3
"""Four rules about lines of the cockpit's page that nobody has written yet.

The page is `src/web/next.html`, which `cockpit/build.mjs` assembles from `src/web/next/` with the
bundle of `cockpit/src/` at `src/web/vendor/cockpit.js`. Each rule is a bug that shipped once.

  * **No handler attribute builds a JavaScript string by quoting an interpolation.**
    `onclick="f('${esc(x)}')"` is an XSS site, and the `'` that `esc` encodes does not close it: an
    attribute value is entity-decoded *before* the JS parser reads it, so `&#39;` reaches the parser
    as a quote and ends the string. Measured in Chromium with `x` = `x'+(window.PWNED=1)+'y`: the
    hand-quoted button ran the payload, the `esc(JSON.stringify(x))` button received the text.
    Forty-six sites were once written that way. Whole-line comments are not read: the rule is
    written down beside `esc`, which means spelling out the shape it forbids.

  * **The page declares every function it calls by bare name.** A `refresh()` on the success path
    of a fleet rebuild was never declared; both calls sat inside a `.then` whose `.catch` reported
    `e.message`, so a rebuild that worked toasted "resize failed: refresh is not defined". Only
    zero-argument statement calls (`name();`) are read, which is what makes this exact rather than a
    parser; a name counts as declared by `function`, `const`, `let`, `var` or `class`, by
    `name = (` or `name = function`, or as a function's parameter (`frDo(key, work)` calls the
    `work()` it was handed), in the page or the bundle.

  * **No navigation the page performs takes a URL nothing judged** (SKEIN-602). Every
    `window.open(<first argument>)` opens a quoted literal, or a name declared from a `safeHref(`
    call. An `href` is not the only thing a browser navigates: the keyboard's "open this pull
    request" once opened `pr.url` directly, beside anchors that asked `safeHref` about the same
    string. The page has no `window.open` today, assigns no `location`, and has no form or frame;
    this holds the first `window.open` to the rule, and a site of the others belongs here when one
    appears.

  * **No anchor takes its `href` straight from `esc`** (SKEIN-602). `esc` encodes `& < > " '`,
    which is right for text and not enough for a URL: `javascript:alert(1)` has none of them. The
    page once built eight anchors that way, each from a URL the GitHub API sent. An
    `href="${esc(` is excused only where the line, or the one above it, judges the address first:
    `safeHref(`, or `idnSsoUrl(` (cockpit/src/identities.mjs), which passes only a page on
    `https://github.com/`. Anything else goes through `link(url, inner)`.

WHY A GATE AND NOT A TEST: each is about a line somebody may write next, read off the page's text;
nothing the page does when run would show a site that is not reached in the run.

Usage:
    python3 tools/page-check.py      # non-zero, naming each site, when a rule is broken
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PAGE = "src/web/next.html"
BUNDLE = "src/web/vendor/cockpit.js"
NAME = r"[A-Za-z_$][\w$]*"


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


def code_of(text):
    """The text without its whole-line comments."""
    return "\n".join(l for l in text.split("\n") if not l.lstrip().startswith("//"))


def quoted_interpolations(page):
    code = code_of(page)
    return [code[m.start():m.start() + 60] for m in re.finditer(r"'\$\{", code)]


def undeclared_calls(page, bundle):
    declared = set()
    for src in (page, bundle):
        declared.update(re.findall(rf"(?:^|\s)(?:function|const|let|var|class)\s+({NAME})", src))
        declared.update(re.findall(rf"({NAME})\s*=\s*(?:async\s*)?(?:function|\()", src))
        for params in re.findall(r"function\s*[A-Za-z_$]*[\w$]*\s*\(([^)]*)\)", src):
            for p in params.split(","):
                m = re.match(NAME, p.strip())
                if m:
                    declared.add(m.group(0))
    called = set()
    for m in re.finditer(rf"(?:^|[;{{}}\s])({NAME})\(\)\s*;", page, re.M):
        before = page[max(0, m.start(1) - 5):m.start(1)]
        if not re.search(r"\bnew\s+$", before):
            called.add(m.group(1))
    return sorted(called - declared)


def unjudged_opens(page):
    code = code_of(page)
    judged = {m.group(1) for m in re.finditer(rf"(?:const|let|var)\s+({NAME})\s*=\s*([^;]*safeHref\s*\()", code)}
    out = []
    for m in re.finditer(r"window\.open\(", code):
        i, depth = m.end(), 0
        while i < len(code):
            c = code[i]
            if c in "([{":
                depth += 1
            elif c in ")]}":
                if depth == 0:
                    break
                depth -= 1
            elif c == "," and depth == 0:
                break
            i += 1
        arg = code[m.end():i].strip()
        if re.match(r"""["'`]""", arg) or arg in judged:
            continue
        out.append(arg)
    return out


def unjudged_hrefs(page):
    lines = page.split("\n")
    judged = lambda l: "safeHref(" in l or "idnSsoUrl(" in l
    return [(i + 1, l.strip()) for i, l in enumerate(lines)
            if 'href="${esc(' in l and not judged(l) and not (i > 0 and judged(lines[i - 1]))]


def problems(page, bundle):
    said = []
    for site in quoted_interpolations(page):
        said.append(f"a handler builds a JavaScript string by quoting an interpolation; pass esc(JSON.stringify(x)): {site!r}")
    for name in undeclared_calls(page, bundle):
        said.append(f"`{name}();` is called and declared nowhere in {PAGE} or {BUNDLE}")
    for arg in unjudged_opens(page):
        said.append(f"window.open({arg}, …) navigates to a URL nothing judged: ask `safeHref` and open what it hands back, the way `link` does")
    for n, line in unjudged_hrefs(page):
        said.append(f"{PAGE}:{n} takes an href straight from `esc`, which passes `javascript:` through: use `link(url, inner)`, which asks `safeHref` first: {line}")
    return said


def main():
    page, bundle = read(PAGE), read(BUNDLE)
    if "<script" not in page or "function esc" not in page and "const esc" not in page:
        print(f"page-check: {PAGE} has no script with `esc` in it; this would read nothing (run node cockpit/build.mjs)", file=sys.stderr)
        return 2
    said = problems(page, bundle)
    for s in said:
        print(f"page-check: {s}")
    if said:
        return 1
    print("page-check: no quoted interpolation in a handler, every bare call declared, every window.open and href judged")
    return 0


if __name__ == "__main__":
    sys.exit(main())

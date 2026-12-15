#!/usr/bin/env python3
"""The cockpit asks only for routes and methods skein-server registers, and every registered
handler has a caller in the pages or a declared reason it has none.

THE THREE RULES.

  1. Every `/api/…` path the pages build is a path the router serves. A path no route answers is a
     404 the page reports as its own generic failure (SKEIN-246: `/api/pr/:repo/:n/shape` against a
     router holding `/api/repos/:id/review/:number/shape`, while two tests asserted the wrong string).
  2. Where the path is served, the method the page sends is one the matching route registers. A
     POST where the router took only a GET is a bare 405. A literal ending in `/` is half a URL built
     by concatenation, and its method is not judged.
  3. Every registered `(path, method)` the pages never ask for is in `DECLARED`, with why; and every
     line of `DECLARED` is still unasked. A handler reachable only by typing its URL is not dead code
     to the compiler and no failure will mention it (SKEIN-308: the drafter's POST, whose only page
     caller had gone, while the page's bare fetches of the same path were GETs).

WHY THIS IS A GATE AND NOT A TEST. axum's `Router` does not enumerate its paths, and the pages'
requests are URLs a person writes in JavaScript; both sides are text before either runs, and the
rules are about requests and routes nobody has written yet. What a route does when asked is tested
under `tests/server/`.

WHAT IS READ.

  * The router: every `.rs` file of `src/bin/skein-server/`, `main.rs` first. Each `.route(` call is
    walked to its matching paren; its first string literal is the path, kept when it starts `/api/`
    and holds no `{` or `$`; its methods are the `get(`, `post(`, `put(`, `delete(`, `patch(` after
    the path that are not the tail of a longer name (`get(api_critique_get)` holds the word twice).
  * The pages: `SCANNED`, which is everything the browser runs — the page and the bundle
    `cockpit/build.mjs` writes from `cockpit/src`, so a URL built in a module is a URL asked for.
    A request is `/api/` right after a quote or a backtick, on a line that does not start a `//`,
    `*` or `/*` comment, after HTML and block comments are blanked (`without_comments`). `${…}`
    is kept as a placeholder, brace-counted. The method is the first `method: "X"` written after
    the URL, in a window of 400 characters that stops at the next `fetch(`; absent means GET, which
    is fetch's own rule. A URL that is the second argument of `hostLine("X", …)` is asked for with
    method X: the request the page shows to send from the Mac, for a route the host terminal's
    floor holds (`cockpit/src/hostfloor.mjs`, SKEIN-1944). It is the page's caller of that route.

  A comment is blanked rather than deleted, so line numbers stay true. A `<!--` or `/*` opens a
  span only where it begins its line (or what is left of a line after a span closed on it), so one
  inside a string or a regex cannot swallow the code after it; an opener with no closer blanks its
  own line and nothing else.

  A ` ${…}` segment in an ask matches a `:param` or a literal; a `:param` matches anything.

THE SELF-CHECK runs on every invocation: the shapes each rule was written for, the comment shapes
that must and must not hide a request, and two plants into the real pages, measured on the mask.
Floors refuse a run that reads fewer than `MIN_ROUTES` routes or `MIN_ASKS` requests.

Usage:
    python3 tools/route-check.py      # non-zero, and each request or handler that breaks a rule
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SERVER = "src/bin/skein-server"
SCANNED = ["src/web/next.html", "src/web/vendor/cockpit.js", "src/web/vendor/fence.js"]
MIN_ROUTES = 60
MIN_ASKS = 80
VERBS = ["get", "post", "put", "delete", "patch"]

# (path, method, why no page fetches it). Exact both ways: a new unasked handler is declared here,
# and a line the pages now call is deleted.
DECLARED = [
    (
        "/api/reconcilers",
        "GET",
        "each reconciler's last pass, result and error (SKEIN-1523, checkpoint 6.6); read through "
        "the API until the Fleet page lists the unattended jobs, which lane turnstate2 builds",
    ),
    (
        "/api/repos/:id/ci-builds",
        "GET",
        "a repo's declared CI build output and its cap (SKEIN-1476), set by the owner through the "
        "API until the repo card has its control, SKEIN-1478",
    ),
    (
        "/api/repos/:id/ci-builds",
        "POST",
        "a repo's declared CI build output and its cap (SKEIN-1476), set by the owner through the "
        "API until the repo card has its control, SKEIN-1478",
    ),
    ("/api/machine/doorstep", "GET", "asked by `skein doctor` and by the host, not by a page"),
    ("/api/acts/:id/stream", "GET", "an EventSource, not a fetch; this reads fetch calls"),
    ("/api/boxes/:name/terminal", "GET", "a WebSocket upgrade: xterm opens it, no fetch"),
    (
        "/api/fleet/resize",
        "POST",
        "nothing asks it and nothing may: a resize is a destroy followed by a create, and skein is "
        "inside the sandbox it would destroy (architecture §5, SKEIN-467). The route stays "
        "because the post can still arrive, from a tab on an older build or a script, and what "
        "should meet it is the refusal with the host lines to run, not a 404",
    ),
    (
        "/api/login/:runtime/terminal",
        "GET",
        "a WebSocket upgrade: `src/web/next/login.js` opens it, no fetch",
    ),
]


def lines_of(text):
    """Rust's `str::lines`: split on `\\n`, drop one trailing `\\r` per line, no empty last line."""
    out = text.split("\n")
    if out and out[-1] == "":
        out.pop()
    return [l[:-1] if l.endswith("\r") else l for l in out]


# --- the router -------------------------------------------------------------------------------


def entries(server):
    """`[(path, [methods])]` for every `/api/` registration in `server`."""
    call_at = ".route("
    out, at = [], 0
    while True:
        found = server.find(call_at, at)
        if found < 0:
            return out
        opened = found + len(call_at)
        depth, end = 1, len(server)
        for i in range(opened, len(server)):
            c = server[i]
            if c == "(":
                depth += 1
            elif c == ")":
                depth -= 1
                if depth == 0:
                    end = i
                    break
        at = end
        call = server[opened:end]
        quote = call.find('"')
        if quote < 0:
            continue
        shut = call.find('"', quote + 1)
        if shut < 0:
            continue
        path = call[quote + 1 : shut]
        if not path.startswith("/api/") or "{" in path or "$" in path:
            continue
        handlers = call[shut:]
        methods = [
            verb
            for verb in VERBS
            if any(
                handlers[m.end() :].startswith("(")
                and not (m.start() > 0 and (handlers[m.start() - 1].isalnum() or handlers[m.start() - 1] == "_"))
                for m in re.finditer(re.escape(verb), handlers)
            )
        ]
        out.append((path, methods))


def server_source(root=ROOT):
    d = os.path.join(root, SERVER)
    names = sorted((n for n in os.listdir(d) if n.endswith(".rs")), key=lambda n: (n != "main.rs", n))
    if len(names) < 2 or names[0] != "main.rs":
        sys.exit(f"route-check: read {names} out of {SERVER}, which is not the server's source")
    text = ""
    for n in names:
        with open(os.path.join(d, n), encoding="utf-8") as f:
            text += f.read()
    return text


# --- the pages --------------------------------------------------------------------------------


def blanked(line, start, stop):
    return line[:start] + " " * (stop - start) + line[stop:]


def opens_html_comment(line):
    t = line.lstrip()
    return len(line) - len(t) if t.startswith("<!--") else None


def without_html_comments(page):
    lines = lines_of(page)
    out = list(lines)
    i = 0
    while i < len(lines):
        opened = opens_html_comment(lines[i])
        if opened is None:
            i += 1
            continue
        closed = None
        for j in range(i, len(lines)):
            start = opened + 4 if j == i else 0
            k = lines[j].find("-->", start)
            if k >= 0:
                closed = (j, k + 3)
                break
        if closed is None:
            out[i] = blanked(out[i], opened, len(out[i]))
            i += 1
            continue
        j, end = closed
        for m in range(i, j + 1):
            out[m] = blanked(out[m], opened if m == i else 0, end if m == j else len(out[m]))
        i = j + 1
    return "\n".join(out)


def without_block_comments(page):
    lines = lines_of(page)
    spans = [[] for _ in lines]
    i, col = 0, 0
    while i < len(lines):
        rest = lines[i][col:]
        t = rest.lstrip()
        if not t.startswith("/*"):
            i, col = i + 1, 0
            continue
        opened = col + len(rest) - len(t)
        closed = None
        for j in range(i, len(lines)):
            start = opened + 2 if j == i else 0
            k = lines[j].find("*/", start)
            if k >= 0:
                closed = (j, k + 2)
                break
        if closed is None:
            spans[i].append((opened, len(lines[i])))
            i, col = i + 1, 0
            continue
        j, end = closed
        for m in range(i, j + 1):
            spans[m].append((opened if m == i else 0, end if m == j else len(lines[m])))
        # Carry on from the closer, so `*/ /* next` opens again: masking twice equals once.
        i, col = j, end
    out = []
    for line, line_spans in zip(lines, spans):
        for start, stop in reversed(line_spans):
            line = blanked(line, start, stop)
        out.append(line)
    return "\n".join(out)


def without_comments(page):
    return without_block_comments(without_html_comments(page))


def url_at(rest):
    """One URL literal from its first character, with `${…}` as `${}`; and where it stopped."""
    out, i = [], 0
    while i < len(rest):
        if rest[i] == "$" and rest[i + 1 : i + 2] == "{":
            depth, j = 0, i + 1
            while j < len(rest):
                if rest[j] == "{":
                    depth += 1
                elif rest[j] == "}":
                    depth -= 1
                    if depth == 0:
                        break
                j += 1
            out.append("${}")
            i = j + 1
            continue
        c = rest[i]
        if not c.isascii() or c in "\"'`?# \t,)":
            break
        out.append(c)
        i += 1
    return "".join(out), i


def method_at(after):
    rest = after.lstrip("\"'`")
    if rest.lstrip().startswith(")"):
        return "GET"
    window = rest[:400]
    cut = window.find("fetch(")
    if cut >= 0:
        window = window[:cut]
    best = None
    for verb in ["POST", "PUT", "DELETE", "PATCH", "GET"]:
        for spelled in (f'method: "{verb}"', f'method:"{verb}"'):
            at = window.find(spelled)
            if at >= 0 and (best is None or at < best[0]):
                best = (at, verb)
    return best[1] if best else "GET"


# `hostLine("DELETE", ` right before a URL: the method is the line's own, not a `method:` near it.
HOST_LINE = re.compile(r'hostLine\(\s*"([A-Z]+)",\s*$')


def asked_for(page):
    """`[(1-based line, path, method)]` for every `/api/` request `page` makes."""
    lines = lines_of(without_comments(page))
    out = []
    for n, line in enumerate(lines):
        t = line.lstrip()
        if t.startswith("//") or t.startswith("*") or t.startswith("/*"):
            continue
        for i, c in enumerate(line):
            if c in "\"'`" and line.startswith("/api/", i + 1):
                path, used = url_at(line[i + 1 :])
                shown = HOST_LINE.search(line[:i])
                after = "\n".join([line[i + 1 + used :]] + lines[n + 1 : n + 13])
                out.append((n + 1, path, shown.group(1) if shown else method_at(after)))
    return out


def serves(route, asked):
    r, a = route.split("/")[1:], asked.split("/")[1:]
    if len(r) != len(a):
        return False
    for rs, as_ in zip(r, a):
        k = as_.find("${")
        if k == 0:
            continue
        if k > 0:
            if not (rs.startswith(":") or rs == as_[:k]):
                return False
        elif not (rs.startswith(":") or rs == as_):
            return False
    return True


def unasked(routes, asks):
    """Every `(path, method)` in `routes` that no ask in `asks` requests."""
    return [
        (path, m)
        for path, methods in routes
        for m in methods
        if not any(am.lower() == m.lower() and serves(path, ask) for _, _, ask, am in asks)
    ]


# --- the rules --------------------------------------------------------------------------------


def findings(routes, asks, declared):
    out = []
    for name, line, path, _ in asks:
        if not any(serves(r, path) for r, _ in routes):
            out.append(f"{name}:{line} asks {path}, and no route answers it: a 404 the page reports as its own failure")
    for name, line, path, method in asks:
        if path.endswith("/"):
            continue
        matching = [ms for r, ms in routes if serves(r, path)]
        if matching and not any(m.lower() == method.lower() for ms in matching for m in ms):
            out.append(f"{name}:{line} sends {method} to {path}, which the matching route does not register: a 405")
    uncalled = unasked(routes, asks)
    for path, method in uncalled:
        if not any(p == path and m.lower() == method.lower() for p, m, _ in declared):
            out.append(
                f"{method.upper()} {path} is registered and no page asks for it: give it a caller, or "
                f"add it to DECLARED in tools/route-check.py with why"
            )
    for path, method, _ in declared:
        if not any(p == path and m.lower() == method.lower() for p, m in uncalled):
            out.append(f"DECLARED says {method} {path} has no caller, and the pages call it now: delete the line")
    return out


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8") as f:
        return f.read()


# --- the self-check ---------------------------------------------------------------------------


def expect(got, want, why):
    if got != want:
        sys.exit(f"route-check: the self-check failed: {why}\n  wanted {want!r}\n  got    {got!r}")


def self_check(pages):
    paths = lambda page: [p for _, p, _ in asked_for(page)]
    as_asks = lambda page: [("fixture", n, p, m) for n, p, m in asked_for(page)]

    # The method scan: SKEIN-308's bare fetch, both spellings of a method, no borrowing from the
    # request below, and a non-fetch helper that does not cut the window (SKEIN-1711).
    expect(asked_for("  fetch(`/api/repos/${id}/review/${n}/critique`)\n    .then(r => r.json());")[0][2], "GET", "a bare fetch")
    expect(asked_for('  fetch(`/api/x/act`, {\n      method: "POST",\n    body: b,\n  });')[0][2], "POST", "a method under the call")
    expect(asked_for('  fetch(`/api/x`, {method:"DELETE"})')[0][2], "DELETE", "the unspaced spelling")
    seen = asked_for('  fetch(`/api/a`, { headers: h })\n    .then(r => r.json());\n  fetch(`/api/b`, { method: "POST" });')
    expect([(p, m) for _, p, m in seen], [("/api/a", "GET"), ("/api/b", "POST")], "a request borrowed the method below it")
    seen = asked_for('  hostLine("DELETE", `/api/c/${i}`)\n  fetch(`/api/d`, { method: "POST" });')
    expect([(p, m) for _, p, m in seen], [("/api/c/${}", "DELETE"), ("/api/d", "POST")], "a host line's method was not its own")
    seen = asked_for('  idsSend(`/api/x`, { method: "DELETE" });\n  idsSend("/api/y", { method: "POST" });')
    expect([(p, m) for _, p, m in seen], [("/api/x", "DELETE"), ("/api/y", "POST")], "a DELETE read the POST below it")
    expect(asked_for("  fetch(`/api/c`);")[0][2], "GET", "the no-argument fetch")

    # The router scan: a method written under its path, and a handler named after a verb.
    router = ' .route(\n "/api/repos/:id/review/:number/critique",\n get(api_critique_get).post(api_critique_draft),\n ) '
    expect(entries(router), [("/api/repos/:id/review/:number/critique", ["get", "post"])], "the router scan")
    expect(entries(' .route("/api/x/${y}", get(h)) .route("/api/z/{a}", get(h)) '), [], "a quoted URL read as a route")

    # SKEIN-246: the URL that 404'd, the one that works, and prose.
    routes = entries(' .route("/api/repos/:id/review/:number/shape", get(api_pr_shape)) ')
    wrong = asked_for("  return `/api/pr/${encodeURIComponent(r.repo)}/${encodeURIComponent(n)}/shape`;")
    expect([p for _, p, _ in wrong], ["/api/pr/${}/${}/shape"], "the 404's URL")
    expect(
        [f for f in findings(routes, as_asks("  return `/api/pr/${a}/${b}/shape`;"), []) if "no route answers" in f],
        ["fixture:1 asks /api/pr/${}/${}/shape, and no route answers it: a 404 the page reports as its own failure"],
        "the 404 was not reported with its line",
    )
    right = asked_for("  return `/api/repos/${encodeURIComponent(r.repo)}/review/${n}/shape`;")
    expect(serves(routes[0][0], right[0][1]), True, "the URL that works was refused")
    expect(asked_for("  // used to send the pump to `/api/repos/undefined/x`"), [], "a // comment read as a request")

    # Rule 2: a POST where only a GET is registered, and half a URL not judged.
    expect(
        [f for f in findings(routes, as_asks('  fetch(`/api/repos/${i}/review/${n}/shape`, { method: "POST" });'), []) if "a 405" in f],
        ["fixture:1 sends POST to /api/repos/${}/review/${}/shape, which the matching route does not register: a 405"],
        "a 405 was not reported",
    )
    expect(
        [f for f in findings(entries(' .route("/api/g/:a", get(h)) '), as_asks('  fetch("/api/g/" + a, { method: "POST" });'), []) if "a 405" in f],
        [],
        "half a URL had its method judged",
    )

    # Comments that only name a route leave it unasked; code beside a comment is still read.
    for page in (
        "          <!-- The pane is rendered from `/api/c` rather than written here. -->",
        "        <!-- Where the pane comes from:\n             the line is `/api/c`,\n             verbatim. -->",
        '  /* The old pane polled:\n     fetch("/api/c") — which is why it is gone. */',
    ):
        expect(asked_for(page), [], "a route named in a comment was read as a request")
        expect(unasked(entries(' .route("/api/c", get(h)) '), as_asks(page)), [("/api/c", "get")], "a comment made a route read as called")
    for page, path in (
        ('  <!-- gone --> fetch("/api/after");', "/api/after"),
        ('  <!-- never closed\n  fetch("/api/after");', "/api/after"),
        ("  page.innerHTML = '<!-- ' + x;\n  fetch(\"/api/after\");", "/api/after"),
        ('  /* gone */ fetch("/api/after");', "/api/after"),
        ('  /* never closed\n  fetch("/api/after");', "/api/after"),
        ('  const s = "/*";\n  fetch("/api/after");\n  /* a closer */', "/api/after"),
        ('  const re = /\\/*/;\n  fetch("/api/after");\n  /* a closer */', "/api/after"),
    ):
        expect(paths(page), [path], "a comment opener hid the code after it")

    # Planted into the real pages and measured on the mask: a stray opener inside a string or a
    # regex blanks no line that was not already blank.
    def changed(text, mask):
        return sum(1 for raw, cooked in zip(lines_of(text), lines_of(mask(text))) if raw != cooked)

    plantable = 0
    for name, page in pages:
        closed = page + "\n<!-- a comment that closes -->\n"
        expect(
            changed("  page.innerHTML = '<!-- ' + x;\n" + closed, without_html_comments),
            changed(closed, without_html_comments),
            f"{name}: a `<!--` inside a string blanked lines",
        )
        if "*/" not in page:
            continue
        plantable += 1
        before = changed(page, without_comments)
        for plant in ('  const s = "/*";', "  const re = /\\/*/;"):
            expect(changed(plant + "\n" + page, without_comments), before, f"{name}: `{plant}` opened a block comment")
        masked = without_comments(page)
        expect(without_comments(masked), masked, f"{name}: masking twice is not masking once")
    if plantable == 0:
        sys.exit("route-check: no scanned page holds a `*/`, so the block-comment plant measures nothing")


def main():
    pages = [(rel, read(rel)) for rel in SCANNED]
    self_check(pages)
    routes = entries(server_source())
    asks = [(name, n, p, m) for name, page in pages for n, p, m in asked_for(page)]
    if len(routes) < MIN_ROUTES or len(asks) < MIN_ASKS:
        sys.exit(
            f"route-check: read {len(routes)} routes and {len(asks)} requests, under the floors of "
            f"{MIN_ROUTES} and {MIN_ASKS}: the scan stopped reading, so a pass would prove nothing"
        )
    wrong = findings(routes, asks, DECLARED)
    for line in wrong:
        print(line)
    if wrong:
        print(f"route-check: {len(wrong)} finding(s)", file=sys.stderr)
        return 1
    print(
        f"route-check: {len(asks)} requests in {len(pages)} files, each to a route and method "
        f"{len(routes)} registrations serve; every unasked handler declared ({len(DECLARED)})"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())

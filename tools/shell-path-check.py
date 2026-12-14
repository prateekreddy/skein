#!/usr/bin/env python3
"""One rule about a test that writes `$PATH` into its own process: **a shell stays on it.**

`PATH` is process-global. `env_lock()` serialises the tests that WRITE it and does nothing for the
ones that read it — and every spawn is a read, because `Command::new("sh")` looks the program up in
the PATH the whole process has at that instant. So for as long as one test held the lock with
`PATH=""` (`src/sbx.rs`) or `PATH=<one stub directory>` (`src/ai.rs`), no test anywhere in that
process could start a shell, and under a harness that held those two narrowings at a high duty
cycle `cargo test --lib` failed 10 runs in 10 with 21 distinct tests red across 7 modules, every
one of them in a file nobody had touched (SKEIN-428). `env-lock-check` was green throughout: the
lock was held. This gate is the half that lock cannot be (SKEIN-437).

WHAT IS JUDGED. Every write of the process environment in test code — every file under `tests/`,
and every `#[cfg(test)]` item and whole-file test module under `src/` — in each of the spellings
this tree has:

  * `set_var(NAME, VALUE)`, however it is qualified (`std::env::`, `env::`, bare);
  * `.set(NAME, VALUE)`, which is `EnvPins::set` (`src/testutil.rs`, `tests/common/mod.rs`, the
    server binary's own copy) and anything else with that shape — a one-argument `.set(x)` is a
    `Cell` and is not read;
  * `remove_var(NAME)` and `.unset(NAME)`;
  * `.pin(NAME, VALUE)`, `tests/fleet_move.rs`'s pass-through to `EnvPins::set`.

`Command::env("PATH", …)`, `.envs(…)` and `--setenv PATH …` are NOT judged: they reach one child,
not the process, and a child given a PATH with no shell on it is that test's own business.

THE NAME, read as the set of names the write could target. A string literal is read as written. A
constant (`crate::util::TEST_DISK`) is read from every `const NAME: &str = "…"` of that bare name in
`src/` or `tests/` — every one, since two files may each have their own. A local is read from its
`let` in the enclosing `fn`, from `let (a, b) = f();` when `fn f()` returns a tuple of string
literals (`common::roomy_disk`), or from an enclosing `for x in ["…", …]`. The write is judged
further only when `PATH` is in the set. A name none of those resolve is refused — it could be `PATH`
— unless the function it is in is one of the declared generic writers in `WRITERS` below:
`EnvPins::set` and `unset` themselves, pass-throughs to them, and the `Drop`s that put back what was
there before. Those are judged at their call sites instead (a pass-through's method is in
`METHODS`), and a row in `WRITERS` that matches nothing is refused as stale.

THE VALUE, read as a list of pieces and split into directories at every `:` in its literal text:

  * a string literal, or `"…".repeat(n)` (the same directories, so the same verdict);
  * `format!("…", …)`, positional `{}` and named `{x}` alike, each argument read by these rules;
  * THE EXISTING PATH: `env::var("PATH")` or `env::var_os("PATH")`, whatever is chained after it,
    or a local `let`-bound to one — `let real = env::var("PATH").unwrap_or_default()`;
  * A DIRECTORY: a `.display()`, `.to_string_lossy()`, `.path()`, a `.join(…)` or a `tempdir()`,
    or a local bound to one. One directory, and never a shell directory: a test's temp dir is
    not `/bin`;
  * a constant, read from its definition as above;
  * anything else is UNKNOWN.

ALLOWED: the value keeps the existing PATH as a whole directory list of its own (not glued to text
on either side — `{dir}:{path}`, `{path}:{dir}`, or `{path}` followed by text that starts with
`:`), or it names `/bin` or `/usr/bin` as one of its directories — the two directories glibc falls
back to when `PATH` is unset, and where every Linux and macOS machine keeps `sh`.

REFUSED, each with the file, the line and the reason: a literal `""`; a single directory with
nothing appended; any other value with no shell directory on it; a removal of `PATH`, because a
reader that does `env::var("PATH").unwrap()` panics and what a spawn falls back to is the libc's
choice, not the test's. **A value this cannot judge is refused too, never passed**: an UNKNOWN
piece with no shell directory beside it says "cannot be judged" and names the expression. The fix
is to write it in a shape that can be read — prepend to `env::var("PATH")`, append `/bin:/usr/bin`
— or, better, to keep the narrowing off the process altogether: give the one child that needs it
`.env("PATH", …)`, or give the lookup the PATH as an argument (`util::program_in`).

DERIVED, AND REFUSES WHEN IT DERIVES NOTHING. `self_check` judges a planted file of every shape
above and refuses to run (exit 2) if any verdict differs from the one written beside it. Then the
tree: no `PATH` write found at all is a refusal too — this tree has more than a dozen, and a reader
that finds none has stopped matching.

LIMITS. Text, not types: a local is followed through `let` in the same `fn` only, so a PATH handed
in as a parameter is UNKNOWN and therefore refused. A `.set(` on something that is not `EnvPins`
but takes `"PATH"` as its first argument would be judged as if it were. Production code is not
read: `secret-check`'s `env` rule already refuses every `set_var` there.

Usage: python3 tools/shell-path-check.py [--list]   (`--list` prints every judged write)
"""

import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rustcut  # noqa: E402 — the one cutter every gate shares, self-checked at import

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "src")
TESTS = os.path.join(ROOT, "tests")

SHELL_DIRS = ("/bin", "/usr/bin")

# The generic writers: functions whose `set_var`/`remove_var` takes a name it was handed, so the
# name cannot be read here and the CALL is what is judged. `(file, fn)` → why. A row that matches no
# write is refused as stale.
WRITERS = {
    ("src/testutil.rs", "drop"): "`EnvGuard` and `EnvPins` put back what was there before the test",
    ("src/testutil.rs", "set"): "`EnvPins::set` itself; every `.set(\"PATH\", …)` call is judged",
    ("src/testutil.rs", "unset"): "`EnvPins::unset` itself; every `.unset(\"PATH\")` call is judged",
    ("tests/common/mod.rs", "put"): "the one writer behind `tests/common`'s `EnvPins::set` and its `Drop`",
    ("tests/fleet_move.rs", "pin"): "`Staged::pin`, a pass-through to `EnvPins::set`; every `.pin(…)` call is judged",
    ("src/bin/skein.rs", "drop"): "two tests' `PutBack`, restoring `$SKEIN_HOME` and `$SKEIN_FLEET_ROOT`",
    ("src/bin/skein-server/main.rs", "set"): "the server binary's own `EnvPins::set`; its calls are judged",
    ("src/bin/skein-server/main.rs", "drop"): "the server binary's own `EnvPins` putting back what was there",
}

# Methods that write the variable they are handed, judged at every call as `.set` is: each generic
# writer above that callers reach by a method name of its own must have that name here.
METHODS = ("set", "unset", "pin")

FN = re.compile(r"\bfn\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)")
CALL = re.compile(
    r"(?<![\w.])(?P<free>set_var|remove_var)\s*\(|\.(?P<method>" + "|".join(METHODS) + r")\s*\("
)
CONST = re.compile(
    r"\bconst\s+(?P<name>[A-Z][A-Z0-9_]*)\s*:\s*&(?:'static\s+)?str\s*=\s*\"(?P<value>[^\"\\]*)\"\s*;"
)
FOR_LITERALS = re.compile(r"\bfor\s+(?P<name>[a-z_][a-z0-9_]*)\s+in\s+\[(?P<items>[^\]]*)\]")
TUPLE_FN = re.compile(
    r"\bfn\s+(?P<name>[a-z_][a-z0-9_]*)\s*\(\s*\)\s*->\s*\([^)]*\)\s*\{\s*\(\s*"
    r"(?P<items>\"[^\"\\]*\"(?:\s*,\s*\"[^\"\\]*\")*)\s*,?\s*\)\s*\}"
)
ENV_READ = re.compile(r'^(?:std::)?(?:env::)?var(?:_os)?\(\s*"PATH"\s*\)')
LITERAL = re.compile(r'^"((?:[^"\\]|\\.)*)"$')
REPEAT = re.compile(r'^"((?:[^"\\]|\\.)*)"\s*\.\s*repeat\s*\(.*\)$', re.S)
IDENT = re.compile(r"^[a-z_][a-z0-9_]*$")
CONST_PATH = re.compile(r"^(?:[A-Za-z_][A-Za-z0-9_]*::)*(?P<name>[A-Z][A-Z0-9_]*)$")
SUFFIXES = (
    ".to_string()", ".to_owned()", ".clone()", ".into()", ".as_str()", ".as_ref()",
    ".as_os_str()", ".as_path()", ".to_path_buf()",
)
PATHY_SUFFIXES = (".display()", ".to_string_lossy()", ".path()", ".into_owned()")


class Blind(Exception):
    pass


# ---------------------------------------------------------------------------------------------
# Reading the text
# ---------------------------------------------------------------------------------------------

def call_args(text, at):
    """The top-level arguments of the call whose `(` is just before `at`: [(text, offset)], end."""
    args, depth, i, start, n = [], 0, at, at, len(text)
    while i < n:
        past = rustcut.skip_token(text, i)
        if past is not None and past > i:
            i = past
            continue
        c = text[i]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            if depth == 0:
                if text[start:i].strip():
                    args.append((text[start:i], start))
                return args, i + 1
            depth -= 1
        elif c == "," and depth == 0:
            args.append((text[start:i], start))
            start = i + 1
        i += 1
    return args, n


def functions(text, lo, hi):
    out = []
    for m in FN.finditer(text, lo, hi):
        body = text.find("{", m.end())
        semi = text.find(";", m.end())
        if body < 0 or (0 <= semi < body):
            continue
        end = rustcut.match_brace(text, m.end())
        if end < 0 or end > hi:
            continue
        out.append((m.group("name"), body, end))
    return out


def innermost(fns, pos):
    best = None
    for fn in fns:
        if fn[1] <= pos < fn[2] and (best is None or fn[1] > best[1]):
            best = fn
    return best


def unescape(s):
    return s.replace('\\"', '"').replace("\\\\", "\\")


def binding(text, fn, pos, ident):
    """The expression `ident` was last `let`-bound to in `fn` before `pos`, or None."""
    if fn is None:
        return None
    pat = re.compile(
        r"\blet\s+(?:mut\s+)?" + re.escape(ident) + r"\s*(?::[^=;]*)?=(?!=)"
    )
    found = None
    for m in pat.finditer(text, fn[1], pos):
        found = m
    if found is None:
        return None
    end = found.end()
    depth, i = 0, end
    while i < pos:
        past = rustcut.skip_token(text, i)
        if past is not None and past > i:
            i = past
            continue
        c = text[i]
        if c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
        elif c == ";" and depth == 0:
            return text[end:i].strip()
        i += 1
    return None


def tuple_binding(text, fn, pos, ident):
    """`let (a, b) = f();` → ("f", index of `ident`), or None."""
    if fn is None:
        return None
    pat = re.compile(r"\blet\s+\(([^)]*)\)\s*=\s*(?P<call>[\w:]+)\s*\(\s*\)\s*;")
    found = None
    for m in pat.finditer(text, fn[1], pos):
        names = [n.strip().removeprefix("mut ").strip() for n in m.group(1).split(",")]
        if ident in names:
            found = (m.group("call").split("::")[-1], names.index(ident))
    return found


# ---------------------------------------------------------------------------------------------
# The tree's constants, read once
# ---------------------------------------------------------------------------------------------

class Tree:
    """String constants and string-tuple functions, by bare name, across the texts given."""

    def __init__(self, texts):
        self.consts, self.tuples = {}, {}
        for text in texts:
            for m in CONST.finditer(text):
                self.consts.setdefault(m.group("name"), set()).add(unescape(m.group("value")))
            for m in TUPLE_FN.finditer(text):
                items = [unescape(s) for s in re.findall(r'"((?:[^"\\]|\\.)*)"', m.group("items"))]
                self.tuples.setdefault(m.group("name"), []).append(items)

    def const(self, name):
        """Every value a constant of this bare name holds anywhere — a set, since two files may
        each have their own (`IN_BOX` is one thing in `src/apiauth.rs` and another in
        `src/fleet/clean.rs`), and the write is judged as PATH if ANY of them is."""
        return set(self.consts.get(name, set()))

    def tuple_item(self, fn, index):
        defs = self.tuples.get(fn, [])
        vals = {tuple(d)[index] for d in defs if index < len(d)}
        return next(iter(vals)) if len(vals) == 1 else None


# ---------------------------------------------------------------------------------------------
# Judging
# ---------------------------------------------------------------------------------------------

def strip(expr):
    """`expr` without borrows, whitespace and the conversions that change no value, and whether a
    path-shaped conversion was among them."""
    e = " ".join(expr.split())
    pathy = False
    changed = True
    while changed:
        changed = False
        for pre in ("&*", "&mut ", "&", "*"):
            if e.startswith(pre):
                e, changed = e[len(pre):].strip(), True
        if e.startswith("(") and e.endswith(")") and call_args(e, 1)[1] == len(e):
            inner = e[1:-1]
            if " as " in inner:
                inner = inner[: inner.index(" as ")]
            e, changed = inner.strip(), True
        for suf in SUFFIXES:
            if e.endswith(suf):
                e, changed = e[: -len(suf)].strip(), True
        for suf in PATHY_SUFFIXES:
            if e.endswith(suf):
                e, changed, pathy = e[: -len(suf)].strip(), True, True
    return e, pathy


def for_binding(text, fn, pos, ident):
    """`for ident in ["a", "b"]` enclosing `pos` in `fn` → {"a", "b"}, or None."""
    if fn is None:
        return None
    found = None
    for m in FOR_LITERALS.finditer(text, fn[1], pos):
        if m.group("name") != ident:
            continue
        body = text.find("{", m.end())
        if body < 0 or not (body < pos < rustcut.end_of_block(text, body)):
            continue
        items = [i.strip() for i in m.group("items").split(",") if i.strip()]
        if items and all(LITERAL.match(i) for i in items):
            found = {unescape(LITERAL.match(i).group(1)) for i in items}
    return found


def name_of(expr, text, fn, pos, tree):
    """Every name a write could target, as a set; empty when it cannot be read."""
    e, _ = strip(expr)
    m = LITERAL.match(e)
    if m:
        return {unescape(m.group(1))}
    m = CONST_PATH.match(e)
    if m:
        return tree.const(m.group("name"))
    if IDENT.match(e):
        bound = binding(text, fn, pos, e)
        if bound is not None:
            return name_of(bound, text, fn, pos, tree)
        t = tuple_binding(text, fn, pos, e)
        if t is not None:
            v = tree.tuple_item(*t)
            return {v} if v is not None else set()
        loop = for_binding(text, fn, pos, e)
        if loop is not None:
            return loop
    return set()


def pieces(expr, text, fn, pos, tree, depth=0):
    """The value as [("lit", s) | ("existing", e) | ("dir", e) | ("unknown", e)]."""
    raw = " ".join(expr.split())
    if depth > 8:
        return [("unknown", raw)]
    e, pathy = strip(expr)
    m = LITERAL.match(e)
    if m:
        return [("lit", unescape(m.group(1)))]
    m = REPEAT.match(e)
    if m:
        return [("lit", unescape(m.group(1)))]
    if ENV_READ.match(e):
        return [("existing", raw)]
    if e.startswith("format!(") or e.startswith("format! ("):
        return format_pieces(e, text, fn, pos, tree, depth)
    m = CONST_PATH.match(e)
    if m:
        v = tree.const(m.group("name"))
        return [("lit", v)] if v is not None else [("unknown", raw)]
    if IDENT.match(e):
        bound = binding(text, fn, pos, e)
        if bound is not None:
            got = pieces(bound, text, fn, pos, tree, depth + 1)
            if pathy and all(k == "unknown" for k, _ in got):
                return [("dir", raw)]
            return got
    if pathy or ".join(" in e or re.search(r"\btempdir\s*\(", e) or "TempDir" in e:
        return [("dir", raw)]
    return [("unknown", raw)]


def format_pieces(e, text, fn, pos, tree, depth):
    open_at = e.index("(") + 1
    args, _ = call_args(e, open_at)
    if not args:
        return [("unknown", e)]
    tmpl = LITERAL.match(args[0][0].strip())
    if not tmpl:
        return [("unknown", e)]
    t = tmpl.group(1)
    positional, named = [], {}
    for a, _ in args[1:]:
        nm = re.match(r"\s*([a-z_][a-z0-9_]*)\s*=(?!=)\s*(.*)$", a, re.S)
        if nm:
            named[nm.group(1)] = nm.group(2)
        else:
            positional.append(a)
    out, i, nxt = [], 0, 0
    buf = ""
    while i < len(t):
        if t.startswith("{{", i):
            buf, i = buf + "{", i + 2
            continue
        if t.startswith("}}", i):
            buf, i = buf + "}", i + 2
            continue
        if t[i] == "{":
            close = t.find("}", i)
            if close < 0:
                return [("unknown", e)]
            inner = t[i + 1:close]
            arg, spec = (inner.split(":", 1) + [""])[:2]
            if buf:
                out.append(("lit", unescape(buf)))
                buf = ""
            if spec:
                got = [("unknown", "{" + inner + "}")]
            elif arg == "":
                got = (pieces(positional[nxt], text, fn, pos, tree, depth + 1)
                       if nxt < len(positional) else [("unknown", "{}")])
                nxt += 1
            elif arg.isdigit():
                k = int(arg)
                got = (pieces(positional[k], text, fn, pos, tree, depth + 1)
                       if k < len(positional) else [("unknown", "{" + arg + "}")])
            elif arg in named:
                got = pieces(named[arg], text, fn, pos, tree, depth + 1)
            else:
                got = pieces(arg, text, fn, pos, tree, depth + 1)
            out.extend(got)
            i = close + 1
            continue
        buf += t[i]
        i += 1
    if buf:
        out.append(("lit", unescape(buf)))
    return out


def directories(ps):
    """Split the pieces at every `:` in literal text: [[piece, …], …], one list per directory."""
    dirs, cur = [], []
    for kind, v in ps:
        if kind != "lit":
            cur.append((kind, v))
            continue
        parts = v.split(":")
        for j, part in enumerate(parts):
            if j > 0:
                dirs.append(cur)
                cur = []
            if part:
                cur.append(("lit", part))
    dirs.append(cur)
    return dirs


def verdict(ps):
    """(ok, reason)."""
    dirs = directories(ps)
    for d in dirs:
        if len(d) == 1 and d[0][0] == "existing":
            return True, "keeps the existing PATH"
        if len(d) == 1 and d[0][0] == "lit" and d[0][1].rstrip("/") in SHELL_DIRS:
            return True, f"names {d[0][1]}"
    unknown = [v for k, v in ps if k == "unknown"]
    if unknown:
        return False, (
            f"its value cannot be judged here — `{unknown[0]}` is not a literal, a `format!`, the "
            f"existing PATH or a directory this check can read — and nothing beside it is a shell "
            f"directory, so this may leave no shell on the whole process's PATH"
        )
    if all(k == "lit" for k, _ in ps) and "".join(v for _, v in ps) == "":
        return False, "it empties PATH, so no test in this process can start `sh` while it stands"
    real = [d for d in dirs if d]
    glued = any(k == "existing" for k, _ in ps)
    if glued:
        return False, (
            "the existing PATH is glued to other text, so its first or last directory is no longer "
            "a directory, and no other part of the value is a shell directory"
        )
    if len(real) <= 1:
        return False, (
            "it narrows PATH to a single directory with nothing appended, so no test in this "
            "process can start `sh` while it stands"
        )
    return False, "none of its directories is /bin or /usr/bin, so no shell is on it"


def code_only(text):
    """`text` (already comment-blanked) with every string and char literal blanked as well — same
    length, same lines — so a call spelled inside a fixture string is not read as a call."""
    out, i, n = [], 0, len(text)
    while i < n:
        past = rustcut.skip_token(text, i)
        if past is not None and past > i:
            out.append(re.sub(r"[^\n]", " ", text[i:past]))
            i = past
            continue
        out.append(text[i])
        i += 1
    return "".join(out)


def regions_of(path, whole, text):
    return [(0, len(text))] if whole else rustcut.cfg_test_spans(text)


def judge(raw, rel, whole, tree):
    """Every env write in `raw`'s test code: [(rel, line, fn, kind, verdict-or-None, reason)].

    `verdict` is True (allowed), False (refused) or None (not a PATH write).
    """
    text = rustcut.blanked(raw)
    code = code_only(text)
    out = []
    for lo, hi in regions_of(rel, whole, text):
        fns = functions(text, lo, hi)
        for m in CALL.finditer(code, lo, hi):
            fn = innermost(fns, m.start())
            fname = fn[0] if fn else "<item>"
            line = text.count("\n", 0, m.start()) + 1
            args, _ = call_args(text, m.end())
            removal = m.group("free") == "remove_var" or m.group("method") == "unset"
            if m.group("method") in ("set", "pin") and len(args) != 2:
                continue
            if not args:
                continue
            spelled = m.group("free") or "." + m.group("method")
            names = name_of(args[0][0], text, fn, m.start(), tree)
            if not names:
                if (rel, fname) in WRITERS:
                    out.append((rel, line, fname, spelled, None, "declared generic writer"))
                    continue
                out.append((rel, line, fname, spelled, False,
                            f"its variable name `{' '.join(args[0][0].split())}` cannot be read, "
                            f"so it may be PATH — use a literal or a `const`, or, for a helper "
                            f"that writes whatever name it is handed, declare it in WRITERS in "
                            f"tools/shell-path-check.py with the reason"))
                continue
            if "PATH" not in names:
                out.append((rel, line, fname, spelled, None, ", ".join(sorted(names))))
                continue
            if removal:
                out.append((rel, line, fname, spelled, False,
                            "it removes PATH: a reader doing `env::var(\"PATH\").unwrap()` "
                            "panics, and what a spawn falls back to is the libc's choice"))
                continue
            if len(args) < 2:
                continue
            ok, why = verdict(pieces(args[1][0], text, fn, m.start(), tree))
            out.append((rel, line, fname, spelled, ok, why))
    return out


def files():
    wholly = {os.path.realpath(p) for p in rustcut.test_only_files([SRC])}
    for path in rustcut.crate_files([TESTS]):
        yield path, True
    for path in rustcut.crate_files([SRC]):
        yield path, os.path.realpath(path) in wholly


# ---------------------------------------------------------------------------------------------
# The self-check: one plant per shape, with the verdict it must get
# ---------------------------------------------------------------------------------------------

SELF_CHECK = r'''
const OTHER: &str = "SKEIN_OTHER";
const PATH_VAR: &str = "PATH";
const IN_TWO: &str = "SKEIN_IN_TWO";
mod other { const IN_TWO: &str = "PATH"; }
fn pair() -> (&'static str, &'static str) {
    ("SKEIN_TEST_DISK", "1 2 3")
}
fn empty() { std::env::set_var("PATH", ""); }
fn lone_tempdir() {
    let dir = tempdir();
    let mut pins = env_pins();
    pins.set("PATH", &*dir);
}
fn lone_display() { env::set_var("PATH", bin.display().to_string()); }
fn lone_format() { env::set_var("PATH", format!("{}", bin.display())); }
fn prepend() {
    env::set_var("PATH", format!("{}:{}", bin.display(), env::var("PATH").unwrap()));
}
fn prepend_bound() {
    let real = std::env::var("PATH").unwrap_or_default();
    env.set("PATH", format!("{}:{real}", root.join("bin").display()));
}
fn shell_tail() { env::set_var("PATH", format!("{}:/bin:/usr/bin", bin.display())); }
fn literal_shell() { set_var("PATH", "/usr/bin:/bin"); }
fn literal_no_shell() { set_var("PATH", "/opt/a:/opt/b"); }
fn appended_repeat() {
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{path}{}", ":/opt/none".repeat(24)));
}
fn glued() {
    let path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{path}x"));
}
fn restore_bound() {
    let real = env::var("PATH").unwrap_or_default();
    env::set_var("PATH", real);
}
fn unknown_value() { env::set_var("PATH", somebody_elses_path()); }
fn unknown_beside_shell() { env::set_var("PATH", format!("{}:/usr/bin", mystery())); }
fn through_const() { env::set_var(PATH_VAR, ""); }
fn other_const() { pins.set(OTHER, ""); }
fn tuple_name() {
    let (disk, figures) = pair();
    pins.set(disk, figures);
}
fn ambiguous_const() { pins.set(IN_TWO, ""); }
fn loop_names() {
    for var in ["SKEIN_A", "SKEIN_B"] {
        std::env::remove_var(var);
    }
}
fn loop_with_path() {
    for var in ["SKEIN_A", "PATH"] {
        std::env::remove_var(var);
    }
}
fn pinned() { staged.pin("PATH", &*dir); }
fn removed() { std::env::remove_var("PATH"); }
fn unset() { pins.unset("PATH"); }
fn unread_name(name: &str) { std::env::set_var(name, ""); }
fn cell() { seen.set(true); }
fn commented() {
    // std::env::set_var("PATH", "");
    let s = "set_var(\"PATH\", \"\")";
}
'''

# fn → the verdict every PATH write in it must get: True allowed, False refused, None not judged.
SELF_CHECK_EXPECT = {
    "empty": False,
    "lone_tempdir": False,
    "lone_display": False,
    "lone_format": False,
    "prepend": True,
    "prepend_bound": True,
    "shell_tail": True,
    "literal_shell": True,
    "literal_no_shell": False,
    "appended_repeat": True,
    "glued": False,
    "restore_bound": True,
    "unknown_value": False,
    "unknown_beside_shell": True,
    "through_const": False,
    "other_const": None,
    "tuple_name": None,
    "ambiguous_const": False,
    "loop_names": None,
    "loop_with_path": False,
    "pinned": False,
    "removed": False,
    "unset": False,
    "unread_name": False,
}


def self_check():
    tree = Tree([SELF_CHECK])
    got = {}
    for _, _, fn, _, ok, why in judge(SELF_CHECK, "self-check.rs", True, tree):
        got.setdefault(fn, []).append((ok, why))
    problems = []
    for fn, want in SELF_CHECK_EXPECT.items():
        if fn not in got:
            problems.append(f"{fn}: no env write found in it at all")
            continue
        for ok, why in got[fn]:
            if ok is not want:
                problems.append(f"{fn}: judged {ok}, expected {want} — {why}")
    for fn in sorted(set(got) - set(SELF_CHECK_EXPECT)):
        problems.append(f"{fn}: an env write the self-check did not plant — {got[fn]}")
    if "empty" in got and "it empties PATH" not in got["empty"][0][1]:
        problems.append(f"empty: refused for the wrong reason — {got['empty'][0][1]}")
    if "lone_tempdir" in got and "single directory" not in got["lone_tempdir"][0][1]:
        problems.append(f"lone_tempdir: refused for the wrong reason — {got['lone_tempdir'][0][1]}")
    if "unknown_value" in got and "cannot be judged" not in got["unknown_value"][0][1]:
        problems.append(f"unknown_value: refused for the wrong reason — {got['unknown_value'][0][1]}")
    return problems


# ---------------------------------------------------------------------------------------------
# The tree
# ---------------------------------------------------------------------------------------------

def main(argv):
    problems = self_check()
    if problems:
        print("shell-path-check: SELF-CHECK FAILED — the gate misjudges a case it was built to "
              "read, so its verdicts on this tree cannot be trusted:", file=sys.stderr)
        for p in problems:
            print(f"  · {p}", file=sys.stderr)
        return 2
    sources = list(files())
    texts = {p: open(p, encoding="utf-8").read() for p, _ in sources}
    tree = Tree(texts.values())
    writes = []
    for path, whole in sources:
        writes += judge(texts[path], os.path.relpath(path, ROOT), whole, tree)
    judged = [w for w in writes if w[4] is not None]
    if not any(w[3] in ("set_var", ".set") and w[4] is not None for w in writes):
        raise Blind("no write of PATH found in any test — the reader has stopped matching")
    used = {(w[0], w[2]) for w in writes if w[5] == "declared generic writer"}
    stale = sorted(set(WRITERS) - used)
    if "--list" in argv:
        for rel, line, fn, spelled, ok, why in judged:
            print(f"{'ok  ' if ok else 'BAD '} {rel}:{line}: fn {fn}: `{spelled}` — {why}")
    bad = [w for w in judged if not w[4]]
    print(
        f"shell-path-check: {len(writes)} env writes in test code, {len(judged)} of them PATH, "
        f"{len(writes) - len(judged)} other names or declared generic writers "
        f"({len(used)} of {len(WRITERS)} declared)"
    )
    for rel, line, fn, spelled, _, why in bad:
        print(f"{rel}:{line}: fn {fn}, `{spelled}` — refused: {why} (SKEIN-428). Prepend to "
              f"`env::var(\"PATH\")`, keep /bin:/usr/bin on it, or give the one child that needs "
              f"a narrow PATH `.env(\"PATH\", …)` instead; the rules are at the top of "
              f"tools/shell-path-check.py")
    for rel, fn in stale:
        print(f"tools/shell-path-check.py: WRITERS declares `{rel}` fn {fn}, which writes no "
              f"variable it was handed any more — delete the row; a stale permission is one "
              f"nobody granted")
    if bad or stale:
        print(f"shell-path-check: {len(bad)} PATH write(s) that may leave no shell, "
              f"{len(stale)} stale declaration(s)")
        return 1
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except (Blind, rustcut.Blind) as e:
        print(f"shell-path-check: REFUSED — {e}")
        sys.exit(2)

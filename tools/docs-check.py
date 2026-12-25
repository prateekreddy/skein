#!/usr/bin/env python3
"""The files, tests and commands the documents name exist.

Three rules, over every Markdown file git tracks:

  * a link, or a backticked path under one of this repository's top-level directories, names a file
    git tracks; and every record in `docs/decisions/` is a row of that directory's README;
  * a backticked snake_case name with three underscores or more, the shape of this repository's test
    names, occurs in some tracked file that is not a document;
  * a `skein <verb>` is a verb the CLI has, and a `tools/gates.sh run <gate>` a gate the list has,
    in backticks or in a code block.

It reads names, not sentences: whether what is said about a file is true is the reader's to judge.
`docs/links.toml` lists what a document names on purpose although it is not here, each with why;
an entry nothing uses fails. CHANGELOG.md is history and only its links are read.
"""
import importlib.util
import os
import re
import subprocess
import sys
import tomllib
from urllib.parse import unquote

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FENCE = re.compile(r"^\s*(```|~~~)")
SPAN = re.compile(r"(`+)(.+?)\1")
LINK = re.compile(r"\]\(\s*(<[^>]*>|[^)\s]+)")
REF = re.compile(r"^\s{0,3}\[[^\]]+\]:\s*(\S+)")
PATH = re.compile(r"^[\w.-]+(?:/[\w.@+-]+)*/[\w.@+-]*\.[A-Za-z0-9]+$")
NAME = re.compile(r"^(?:\w+::)*([a-z0-9]+(?:_[a-z0-9]+){3,})(?:\(\))?$")
VERB = re.compile(r"(?:^|[|;&(]\s*|\$ )skein ([a-z][a-z-]+)")
GATE = re.compile(r"gates\.sh run ([a-z][a-z-]+)")


def names_in(text):
    """(line, kind, name) for everything one document names."""
    fence = None
    for n, line in enumerate(text.split("\n"), 1):
        m = FENCE.match(line)
        if m:
            fence = None if fence == m[1] else fence or m[1]
            continue
        spans = [line.strip()] if fence else [m[2].strip() for m in SPAN.finditer(line)]
        for s in spans:
            for kind, rule in (("verb", VERB), ("gate", GATE)):
                yield from ((n, kind, m[1]) for m in rule.finditer(s))
        if fence:
            continue
        for s in spans:
            if PATH.match(s):
                yield n, "path", s
            elif m := NAME.match(s):
                yield n, "name", m[1]
        bare = SPAN.sub("", line)
        for m in [*LINK.finditer(bare), *REF.finditer(bare)]:
            target = unquote(m[1].strip("<>").split("#")[0].split("?")[0])
            if target and not re.match(r"[a-z]+:", target, re.I):
                yield n, "link", target


def missing(docs, files, words, verbs, gates, excused):
    """(source, line, name, what) for each name that is not here, and the exceptions used."""
    known = {"/".join(f.split("/")[:i]) for f in files for i in range(1, f.count("/") + 2)} | {"."}
    top = {f.split("/")[0] for f in files}
    bad, used = [], set()
    for source, text in docs.items():
        for n, kind, name in names_in(text):
            if kind in ("path", "link"):
                if kind == "path" and name.split("/")[0] not in top:
                    continue
                here = os.path.join(os.path.dirname(source), name)
                ok = any(os.path.normpath(p.lstrip("/")) in known for p in (here, name))
            elif source == "CHANGELOG.md":
                continue
            else:
                ok = name in {"name": words, "verb": verbs, "gate": gates}[kind]
            if not ok and name in excused.get(source, {}):
                used.add((source, name))
            elif not ok:
                bad.append((source, n, name, {"name": "is in no file that is not a document",
                                              "verb": "is not a verb skein has",
                                              "gate": "is not a gate"}.get(kind, "is not a tracked file")))
    return bad, used


def unlisted(files, index):
    """The decision records with no row in `docs/decisions/README.md`."""
    rows = " ".join(line for line in index.split("\n") if line.startswith("|"))
    return [f for f in files if re.fullmatch(r"docs/decisions/[^/]+\.md", f)
            and not f.endswith("/README.md") and f"]({os.path.basename(f)})" not in rows]


def self_check():
    """Each rule finds its own planted fault and nothing else."""
    text = ("[a](b.md) [x](gone.md) [w](https://example.com/z.md)\n`docs/b.md` `docs/no.md` `~/.x/y.md`\n"
            "`a_test_that_is_here` `a_test_that_is_not`\n```\nskein start\nskein fly\n```\n"
            "`tools/gates.sh run fmt` `tools/gates.sh run nope` `skein ls <x>`")
    bad, _ = missing({"docs/a.md": text}, ["docs/a.md", "docs/b.md"], {"a_test_that_is_here"},
                     {"start", "ls"}, {"fmt"}, {})
    got = [b[2] for b in bad]
    assert got == ["gone.md", "docs/no.md", "a_test_that_is_not", "fly", "nope"], got
    files = ["docs/decisions/README.md", "docs/decisions/a.md", "docs/decisions/b.md"]
    assert unlisted(files, "| [a.md](a.md) | x |\nsee [b.md](b.md)") == files[2:]


def git(*args):
    return subprocess.run(["git", "-C", ROOT, "ls-files", "-z", *args], capture_output=True,
                          check=True, text=True).stdout.split("\0")[:-1]


def read(rel):
    with open(os.path.join(ROOT, rel), encoding="utf-8", errors="replace") as f:
        return f.read()


def cli_verbs():
    """`verb-check` reads the CLI's dispatch; this asks it rather than reading it again."""
    spec = importlib.util.spec_from_file_location("verb_check", os.path.join(ROOT, "tools/verb-check.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.verbs()


def main():
    self_check()
    own = [f for f in git() if os.path.isfile(os.path.join(ROOT, f))]
    docs = {f: read(f) for f in own if f.endswith(".md") and not os.path.islink(os.path.join(ROOT, f))}
    words = set()
    for f in own:
        # The exceptions' own file does not count: a name would exist by being excused.
        if not f.endswith(".md") and f != "docs/links.toml":
            words.update(re.findall(r"[a-z0-9]+(?:_[a-z0-9]+){3,}", read(f)))
    gates = set(re.findall(r'^    "([a-z-]+)\|', read("tools/gates.sh"), re.M))
    verbs = cli_verbs()
    if not docs or "fmt" not in gates or "start" not in verbs or len(words) < 100:
        print("docs-check: read no documents, gates, verbs or test names, so this proves nothing")
        return 2
    excused = tomllib.loads(read("docs/links.toml"))
    bad, used = missing(docs, git("--recurse-submodules") or own, words, verbs, gates, excused)
    for source, n, name, what in bad:
        print(f"{source}:{n}: `{name}` {what}")
    stale = [(s, p) for s in excused for p in excused[s] if (s, p) not in used]
    for source, name in stale:
        print(f'docs/links.toml: ["{source}"] "{name}" excuses nothing any more; delete it')
    lost = unlisted(own, docs.get("docs/decisions/README.md", ""))
    for record in lost:
        print(f"{record}: docs/decisions/README.md's table has no row for it")
    if bad or stale or lost:
        return 1
    print(f"docs-check: {len(docs)} documents name only files, tests and commands that exist "
          f"({len(used)} declared exceptions)")
    return 0


if __name__ == "__main__":
    sys.exit(main())

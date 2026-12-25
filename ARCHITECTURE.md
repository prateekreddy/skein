# skein — architecture

**This page is a signpost. It contains no architecture.** Its only job is to send you to the right
document, and it makes no claim about the code, so there is nothing in it to go stale. This table is
the only list of them; every other document that mentions them points here. Read them in this order
if you are new:

| document | what it is |
|---|---|
| [`docs/architecture.md`](docs/architecture.md) | **what skein is built from** — five nouns (state, request, signal, act, reconciler), as the code on `master` has them |
| [`docs/threat-model.md`](docs/threat-model.md) | **what a box can and cannot reach**, with the check that shows each |
| [`docs/operating.md`](docs/operating.md) | **how to run it**: repos, settings, the agent runtime, and what only a live fleet can answer |
| [`docs/decisions/`](docs/decisions/README.md) | **why it is this way**: one record per decision that should not be made twice |

Protocols that are built in slices have a design of their own under `docs/designs/`.
[`README.md`](README.md) sits beside them: it is how you *use* skein rather than how it is built. The
open items are in the project's work tracker, not in this repository.

`tools/docs-check.py` fails the build when a document names a file that does not exist, this page
included. Two more gates hold the documents to the code:

```sh
python3 tools/module-check.py     # the module graph against docs/modules.toml
python3 tools/source-check.py     # every cross-unit reach against docs/sources.toml
```

If you are about to add a paragraph here explaining how some part of skein works, that paragraph
belongs in `docs/architecture.md`, which will make you cite something. A design that is not yet code
does not belong there either: it waits in its tracker item. This page once described the system
itself, went stale, and was believed because it is the first file anybody reads. The rule the
documents are written under is **derive, do not assert**, stated once at the top of
[`CONTRIBUTING.md`](CONTRIBUTING.md).

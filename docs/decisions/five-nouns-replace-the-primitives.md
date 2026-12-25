# Five nouns replace the five primitives

**Decision.** skein is described with five nouns: **state**, **request**, **signal**, **act** and
**reconciler**. They replace the five primitives the in-fleet rewrite was designed around (state,
signal, source, operation and act). A source is now part of a signal: it is how an observation
reached its subject. An operation's three-valued check is what a reconciler asks before it acts.
A request is new: it is what a box asks of skein. [`docs/architecture.md`](../architecture.md)
says only what the code on `master` does, and the reasons and the history live in this directory.

**Date.** 2026-11-22, for the nouns. The architecture document was rewritten around them on
2026-12-15.

**Decided by.** The project owner, in the November 2026 checkpoint (decision 15, "Yes: replace
with state, request, signal, act, reconciler"), on SKEIN-1490. The rewrite is SKEIN-1530.

**Why.** The checkpoint read the code against the design and found that "the five primitives are
mostly not in the code. `Operation` has one caller, and `signal.rs` is a cost ledger of zeros."
The document described a destination as well as the code. At 30,000 words it no longer told a
reader what exists. The five things the code does have are the ones named above. The volume and
its records are state. One outbox per box carries every request (SKEIN-1517), where there used to be
five hand-built queues. Turn state, resources and health are signals. The four interactions in
`act::Act` are acts. The loops `skein-server` starts are reconcilers.

**Rules out.**

- Writing a design into `docs/architecture.md` before it is code. A design waits in its tracker
  item, and the document changes in the same commit that makes the design real.
- History in `docs/architecture.md`. "This used to…" and why something changed belong in a record
  here.
- A mechanism beside the five. A feature that cannot be written with them means the set is wrong,
  and the set is amended on purpose.

**Enforced at.** `tools/module-check.py` checks the module graph the code has against
`docs/modules.toml`. `tools/source-check.py` holds every reach to
the four sources `src/source.rs` names. `tools/docs-check.py` holds that the
files, tests and commands `docs/architecture.md` names exist.

**The design text behind this record** is in `git show 1de8092f:docs/architecture.md`.

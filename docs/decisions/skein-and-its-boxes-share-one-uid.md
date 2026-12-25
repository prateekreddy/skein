# skein and its boxes share one uid

**Decision.** skein and every box run as the same uid. A design that gave skein a uid of its own,
and crossed into a box by becoming that box's uid, was worked out in full and declined. One part of
it was built and stays: skein never reads a box's address from a file the box can write. It keeps
each box's anchor in a placement record, stamped with the sandbox's boot id and the anchor's start
time, and the crossing checks both in the process that enters the box.

**Date.** The split was declined on 2026-11-22. The anchor fix landed in August 2026 (`6a4371b` and
`94c3426`).

**Decided by.** The project owner, in the November 2026 checkpoint (decision 1: a box is
accident-prone, not hostile), on SKEIN-1490.

**Why.** The split only closes threats from a box that means harm: a box signalling skein, or a box
that escapes its mount namespace becoming skein's peer. The owner does not defend against a hostile
box ([`repos-are-the-trust-boundary.md`](repos-are-the-trust-boundary.md)). The anchor fix is
different. Before it, a box could write a sibling's pid into its own anchor file, and skein's next
crossing would enter the sibling. That can happen by accident.

**Rules out.**

- Reading a box's anchor from its own tree.
- Entering a box whose placement record has no generation stamp or start time.

**Enforced at.** `adopt_anchor` in `src/fleet/stop.rs`; the `generation` and `ns_start` fields of
`PlaceRecord` in `src/place/record.rs`.

**The design text behind this record** is in `git show 1de8092f:docs/architecture.md`.

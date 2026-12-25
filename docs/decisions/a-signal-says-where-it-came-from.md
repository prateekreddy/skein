# A signal says where it came from, and what it cost

**Decision.** A displayed state may rest on an edge alone, but it must then say so. Turn state
fuses a box's hooks (edges) with what its screen says (the level), and every answer carries its
provenance. A signal is keyed by its subject, never by whoever observed it. Each signal the board
reads declares what it costs and which sources reach it. Each observation goes through a gate, and
the event stream has one producer that sends what changed.

**Date.** Settled through August and September 2026, with the design of the in-fleet rewrite
(revised 2026-08-20) and the code that followed it. Recorded here on 2026-12-15.

**Decided by.** The design of the in-fleet rewrite, reviewed three times, and the project owner.

**Why.** Each rule was bought by an incident. Turn state keyed by box but written by session let a
helper process overwrite the agent's state, which produced seventeen spurious `ended` events in 114
seconds. A state that rested on an edge nothing cleared was shown for twenty minutes. A board
refresh that walked four gates in series took 31 seconds. Every browser tab ran its own snapshot
every two seconds. And a branch fallback forked `git` once per box per tick until its cost had to be
written down.

**Rules out.**

- A progress edge overriding a level observation. Only an outcome edge newer than the sample leads.
- A signal on the board that forks a process and has no gate.
- A cost declared without its basis.
- A producer per client in the event stream.

**Enforced at.** The tests beside `signals::turn_state`; the cost declarations in `src/signal.rs`
and their tests; `tests/board_cost.rs`, which counts the forks of a board tick; and
`tools/source-check.py` for the sources.

**The design text behind this record** is in `git show 1de8092f:docs/architecture.md`.

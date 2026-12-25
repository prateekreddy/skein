# Surfaces are designed from five jobs

**Decision.** The cockpit and the CLI are designed from what a person does with them: triage, talk
to an agent, understand a change, recover from a break, and set things up. The board is a queue
ranked by what each row waits for, not a dashboard. Nothing needing you is a calm state of its own.
A problem is never shown without the action that resolves it. The cockpit's page functions are
leaf modules under `cockpit/src`, built into one committed bundle with no dependency.

**Date.** Designed in August 2026 with the in-fleet rewrite. The change view it planned was
withdrawn by the owner on 2026-11-24 (SKEIN-1607).

**Decided by.** The design of the in-fleet rewrite, and the project owner.

**Why.** Attention is the scarce resource, not screen space. Separate lists merged in a template
order rows inconsistently: a pull request "waiting" on others once risked outranking a box waiting
on you, because the word matched. Page logic that could not be imported could only be tested by
string matches.

**Rules out.**

- Ranking a row by which subsystem produced it.
- An `import` in a `cockpit/src` module.
- A second copy in the page of what the bundle defines.

**Enforced at.** `queue::Need` and `queue::Standing` in `src/queue.rs`, which is the Inbox's
headline and counts what the Inbox lists (`cockpit::tests::the_headline_counts_what_the_inbox_lists`,
SKEIN-1961); `cockpit/build.mjs` and its `--check`; the node suites over `cockpit/src`.

**The design text behind this record** is in `git show 1de8092f:docs/architecture.md`.

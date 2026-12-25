# Surfaces are designed from five jobs

**Decision.** The cockpit and the CLI are designed from what a person does with them: triage, talk
to an agent, understand a change, recover from a break, and set things up. The board is a queue
ranked by what each row waits for, not a dashboard. Nothing needing you is a calm state of its own.
A problem is never shown without the action that resolves it. The cockpit's page functions are
leaf modules under `cockpit/src`, built into one committed bundle with no dependency.

The Inbox is home, and its list has four groups (the owner, 2026-12-25, SKEIN-2085): **Needs you**;
**Finished, waiting for you**; **Silent**; and **Working now**, always shown. A box is in one of them
at most.

- Only Needs you is counted in the headline's standing and the tab title. The finished boxes have
  their own count beside it, quieter: a turn that ended asks nothing, and most of them never did
  (SKEIN-1569), but its box does nothing more until its owner writes to it.
- A finished box leaves its group when it is answered from the Inbox, dismissed, or at work again,
  and is back at its next finish.
- Silent is a box whose agent has stopped reporting, and no heavy job of its is queued or running. A
  long turn whose agent still reports is working.
- Every item about a box takes the owner's words. Where the ask takes free text they are its answer;
  anywhere else they go to the box as a message, the ask stays open, and the page says which.
- What came since the last visit is marked new. A visit is while the Inbox is on a screen, and
  leaving it for less than five minutes does not end one. There is one mark, on disk and stamped by
  the server, for the reasons §11.3 below gives.
- The first answer key is the narrowest yes. A gauge or a key hint is shown when it matters.

On a phone, up to 720px wide, the cockpit shows one screen at a time over a bar with Inbox, Boxes and
Fleet (the owner, 2026-12-25, SKEIN-2086). An ask fills the screen with its answers held at the
bottom, Settings is a list of its pages and a page is the next screen, a terminal has Esc, up, down and Enter, every control is 44px tall, and the first Inbox row is
on the first screen. This takes back the 2026-12 review's cut of the phone's terminal keys, for those
four.

**Date.** Designed in August 2026 with the in-fleet rewrite. The change view it planned was
withdrawn by the owner on 2026-11-24 (SKEIN-1607). The Inbox's groups were approved by the owner on
2026-12-25.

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
SKEIN-1961); `inboxBoxes` in `cockpit/src/inbox.mjs`, which puts each box in its group, and
`src/seen.rs`, which keeps the visit and the dismissals, with `tests/ui/next-inboxgroups.mjs` over
the page and `tests/server/reply.rs` over the routes; `src/web/next/phone.css` and `src/web/next/phone.js`, with `tests/ui/next-phone.mjs` over
them; `cockpit/build.mjs` and its `--check`; the node suites over `cockpit/src`.

**The design text behind this record** is in `git show 1de8092f:docs/architecture.md`.

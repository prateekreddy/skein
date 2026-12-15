# Less structure around the agent

**Decision.** skein keeps structure around its agents for four things only:

1. **Accidents.** One agent's mistake must not reach another's work, the person's machine or skein
   itself. That is the cover around each box, the wall between repos, and the guards on a
   machine-only repo's master copy ([`repos-are-the-trust-boundary.md`](repos-are-the-trust-boundary.md)).
2. **Resources.** Disk, memory, CPU and heavy work are shared by every box, and an agent cannot see
   the others using them. That is the per-box ceilings, the disk limits and the job queue.
3. **Credentials.** A token or a login is never the agent's to mint, widen or choose. That is the
   write requests, the package requests, and the token refresher.
4. **The person's attention.** Reaching the person is a scarce thing that an agent asks for. That
   is the questions a box asks, the queue of what needs you, and the cap on how many questions a box
   may have waiting.

For everything else the agent has control. skein gives it context and tools, not a pipeline, a
state machine, a score or a detector that polices it.

**Date.** 2026-11-22, restated by the owner on 2026-12-15.

**Decided by.** The project owner. In the November 2026 checkpoint (SKEIN-1490): "adding more
unnecessary structure to AI adds friction and might not always be necessary". The checkpoint wrote
it down as a test for every proposal: "Review and merging work best when the AI is given control
rather than a deterministic system. In general, adding unnecessary structure around AI adds
friction. Judge every proposal against this." On 2026-12-15, cancelling SKEIN-1377: "it adds more
structure while the claude article says explicitly that it is not needed for newer models".

**Why.** Three incidents.

- **The review engine and the merge train were built and not used.** skein had a workflow engine
  that labelled, rebased, approved and merged pull requests on a sweep, and an AI review engine
  that read each pull request under a budget. The owner found that neither was used. Review and
  merging went better when an agent simply did the work with its own tools. Both were removed
  ([`review-engine-removed.md`](review-engine-removed.md)).
- **SKEIN-1377 was cancelled.** It was a detector for a stuck box, with tuned thresholds, and the
  owner had approved it in October 2026. He cancelled it on 2026-12-15 before it was built, with
  the words above. An item approved before this principle was written down is not wanted just
  because it was approved.
- **The primitives were mostly vocabulary.** The checkpoint found that most of the five primitives
  were not in the code, and that the design document had grown to describe structure nothing used.
  The five nouns that replaced them name only what the code has
  ([`five-nouns-replace-the-primitives.md`](five-nouns-replace-the-primitives.md)).

**Rules out.**

- A mechanism that watches, scores or polices what an agent does, where a capable agent with the
  right context would do the job without it. Before proposing a pipeline, a gate, a state machine
  or a nag for agent work, ask whether an agent with the right tools would manage without it.
- Reading this as permission to drop a guard of the four kinds above. Those stay, and so does
  every guard that prevents an accident.

**Enforced at.** Nothing mechanical. It is a judgement made when an item is planned and when a
change is reviewed, and this record is what that judgement cites. The second standing rule in
`CLAUDE.md` points here.

# The approving side keeps the bytes it showed

**Decision.** What a box writes when it asks for something is input, never state. skein reads a
request once, keeps its own copy of the bytes it read, shows the person that copy, and acts on what
it showed. The answer is written where only skein can write, and whatever carries out the request
reads only that answer. No `state` or `answer` a box writes into its own request is ever believed.

**Date.** The package and git-write paths were closed by `2dfb32c` and `3a462f2` in August 2026.
One outbox per box, copied once, followed in December 2026 (SKEIN-1517).

**Decided by.** The security review of the in-fleet rewrite's design, and the project owner.

**Why.** Two live defects. The package installer re-read the box's request when it installed, so a
box could have `jq` approved and then rewrite its file to put any package name into a root
`apt-get`. The git-write path did not trust a `state` field, but it wrote the grant from a re-read
by id after the person clicked. A box could rewrite its request between the page being drawn and
the click, and get a real token for a repository of its choosing.

**Rules out.**

- Re-reading a request by its id after a person has decided. An id correlates an answer with a
  request. It is never what the answer is read from.
- A request queue that is also a state machine the box can write.
- A package name containing `/`, unless it is an npm scope.

**Enforced at.** `outbox::copy_box`, which copies each envelope once into skein's own record;
`decided_over`, which `substrate`, `gitgate` and `asks` each have, and which lets the host's answer
win over the box's file; `substrate::decide` and `gitgate::decide`, which act on the request as it
was shown; and `box_rules::change_box_rules`, which carries out a rule ask from skein's copy and
refuses an accept when the box's own record says something else.

**The design text behind this record** is in `git show 1de8092f:docs/architecture.md`.

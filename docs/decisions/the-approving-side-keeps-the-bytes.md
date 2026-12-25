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

## History

Moved here from `docs/architecture.md` on 2026-12-15. It is §8.4 as that document had it at
`1de8092f`. Section numbers in it are that document's numbers at that commit, which
`git show 1de8092f:docs/architecture.md` reads in full. The request queues it describes have since
become one outbox per box. Where the text and today's code disagree, the code and the current
`docs/architecture.md` are right.

#### 8.4 The approving side writes the artifact, not a flag

§8.1's rule needs its sharper half, because the code had the weaker one and a live defect to show
for it. **The defect below is closed** — the "Done" further down names the commits; it is written
out because the rule is only legible next to the thing it forbids.

`substrate::install` re-read the whole request at install time and checked `state` and the *shape* of
the package names — but `packages` came from that same re-read, and the comment above it said the
file "is writable by every box in the fleet". Approve `jq`, rewrite the file, get arbitrary names in
a root `apt-get`. And the result is recorded into a manifest replayed as root on every fleet ensure,
so one window buys permanent root execution.

**Three steps, not two.** Bind the artifact, make the request path **per box**
(`requests/<box>/`, bound into that box only), *then* unmask. The per-box cover machinery already
exists, so this costs nothing if it is decided now and cannot be fixed in place later.

Making the queue writable to fix the masking bug makes the TOCTOU
live — and once *every* box can write the queue, each can also overwrite, delete or flip the state of
every *other* box's requests. So: **artifact binding first, then unmask the queue.**

**Both queues are masked the same way today, so neither is exploitable as things stand** — an
earlier draft said the git-write one was. And the shim does not claim to have filed a request; what it
does is tell the agent to file one by running the command that just failed, which is its own kind of
misleading.

The masking: `/boxes/.skein` is read-only in every non-privileged box,
so the request never lands at all — while the shim prints that it filed one. **Fixing either alone is
worse than fixing neither.**

> **Approval writes the approved artifact to a location only the approving side can write. The actor
> reads only that. The requester's file is input, never state** (§2.1, *requested*).

That covers the payload, not just the boolean — which is the difference between the rule as stated
before and the rule that would have prevented this.

**And the rule as stated is necessary but not sufficient.** `gitgate::decide` *already* implemented it
— it never trusted a `state` field and wrote a `Grant` to a host-side file the refresher alone reads —
and it was exploitable, because the artifact was written from a **re-read by id after the human
clicks**:

1. a box files a request naming a repo you own;
2. the cockpit renders it, you read it, you approve;
3. the handler re-reads the file **by id** — and the box rewrote it in between;
4. a grant is written for the other repo, and a real installation token lands in the box.

The window is render→click: **human-scale, seconds to minutes**, where the substrate window is
machine-scale. So moving the hazard from approve→install to render→click made it *larger*.

> **An operation id correlates a decision to a request. It must never be what the decision re-reads
> by.** The approving side **keeps the bytes it rendered and acts on those**. It does not re-open the
> file; a digest check is the fallback for a design that still does.

**Done** — `2dfb32c` (packages) and `3a462f2` (git write). No digest was needed, because nothing
re-opens the file: the cockpit sends back the fields it rendered, and the decision is made on those.
`install` reads a host-side artifact under `~/.skein/substrate/` and the grant refresher reads the
host-side grant; neither consults the queue. `substrate::decided_over` makes the host's decision win
over the box's copy of it, so a box that rewrites its request after approval changes neither what is
shown nor what runs.

Four ways to implement that and still be wrong, all four closed:

- **there are three reads on the package path, not two** — the decision re-reads by id, and the
  install re-reads by id *again*. Closing render→click leaves click→install open. Both need the same
  binding.
- **digesting the wrong bytes.** The queue is read through a JSON normaliser before it is parsed, so a
  digest over the parsed value — or over the normaliser's output — is a digest of something the
  requester can steer. It must be over the **file bytes, read once**, and that same read must be what
  was rendered.
- **the artifact must carry every field the actor uses.** The git grant is built from the re-read's
  *box* as well as its repo, so the swap is not only "another repo" — it is "put a live token in a box
  of my choosing". Box, repo and expiry all travel in the artifact.
- **the requester's file must stop being a state machine.** The decision is currently written back
  into the box's own file by id, so a box can drop the state change or resurrect a request. Once the
  artifact is authoritative, the requester's copy is a message, not a record.

And the artifact should carry the **resolved argv**, not a name list: if the actor re-splices names
into a command, the splice is still the trust boundary.

**This one is deliberately not implemented literally, and the divergence is recorded rather than
glossed.** The artifact carries the kind and the names. The splice happens host-side over host-owned
bytes, each name `sh_quote`d and re-checked by `Request::problem` immediately before it reaches the
command line — so the remaining exposure is a hand-edited artifact, which that check covers. A
resolved argv was rejected because the *manifest replay* needs names: a rebuilt sandbox reinstalls
from the manifest, and an argv frozen at approval time would replay a command rather than a
dependency.

**One more the shape check missed, now fixed.** The package-name whitelist admitted `/`, and both
`apt-get install ./x.deb` and `npm install -g /path/pkg` install a *local* package and run its
maintainer or lifecycle scripts as root — then persist into the replayed manifest, so one approval
becomes root execution at every future launch. The whitelist's own comment claimed the rejected set
covered "the only two that matter"; there was a third. It is per-kind now, and `/` is admitted only
as an npm scope — with the scope required to *be* a scope, since "at most one slash" admits `@a/../b`.

**And the deeper point is now on the card rather than left to be inferred.** *Any* approved apt or npm
package is arbitrary root code by design — maintainer and lifecycle scripts run as root, fleet-wide,
and a remembered one runs them again at every launch. The whitelist is an argv-injection guard and
never a privilege guard. Package approval is a grant of root code execution at fleet scope,
permanently, and the cockpit says so next to the button.

Two more that follow, and neither is an implementation detail:

- **the request channel and the approval channel are different paths, and §5 must lay them out that
  way.** The requester writes the first and cannot write the second. Covering the whole of
  `substrate/` would enshrine today's masking bug as a requirement — requests would never land, while
  the shim still says one was filed. The layout: **`substrate/requests/` box-writable and the only
  box-writable thing under it; `substrate/approved` and the replayed manifest owned by the approving side
  (skein, not root — R1) and under the cover.** Same for the git-write queue. The code already gets this right and splits them; the
  document previously merged them into one line.
- **an operation id is correlation, not content.** The warden must render **the resolved arguments it
  will itself execute**, derived from its own parse — never display text the requester supplied.
  Stated the other way round in an earlier draft, which made it an obstacle sold as a boundary.

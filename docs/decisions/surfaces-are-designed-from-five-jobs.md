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
the page and `tests/server/reply.rs` over the routes; `cockpit/build.mjs` and its `--check`; the node suites over `cockpit/src`.

## History

Moved here from `docs/architecture.md` on 2026-12-15. It is §11 as that document had it at
`1de8092f`. Section numbers in it are that document's numbers at that commit, which
`git show 1de8092f:docs/architecture.md` reads in full. Where the text and today's code disagree,
the code and the current `docs/architecture.md` are right.

### 11. Surfaces

Designed from the five jobs, not ported from the current layout. `docs/parity.md` governs *what*;
this governs *how*.

| job | frequency | needs |
|---|---|---|
| **triage** — who needs me? | constant | a ranked queue, a calm empty state |
| **converse** — talk to an agent | often | terminals that never lie about freshness |
| **understand** — what did it change? | often | the *shape* of the change: modules, decomposition, drill-down |
| **recover** — something broke | rare, high-stakes | the failing check and the command that fixes it |
| **set up** — add a repo, make a box | rare | one action, no configuration exercise |

**Attention is the scarce resource, not screen space.**

#### 11.1 Understanding a change is architectural, not textual

The job is **not** reading a diff. Agentic coding is good enough at writing code that line-by-line
reading is rarely where the value is; what matters is **which modules changed, how the design
decomposes now, and the ability to drill to code when something warrants it.** Mostly the code is not
read at all.

So **skein does not compete with GitHub on diff rendering.** If someone wants the text, GitHub has
it, and it is one click away. What skein owes is the layer above it:

```
web-main · warden owns fleet lifecycle           3 modules · +412 −180

  ▸ warden        NEW      the host side of create and destroy
  ▸ operation     CHANGED  checks become tri-state; doers optional
  ▸ fleet         SHRANK   lifecycle moved out

  ⚠ operation::check changed shape — 12 mentions
```

Each row opens: the module's **standing note** (what it is for), then what this change did to it, then
the files, then the code. Four levels, and most of the time you stop at the first.

Two things in the codebase were the primitives, and they were previously filed as review features
rather than architecture ones (both removed since; see the end of this section):

- **standing module notes**, whose freshness is keyed to the commit the module was at, so a stale
  note is never used. That is a continuously-maintained description of how the system decomposes —
  exactly the artifact this job needs, and it already exists.
- **contract signals**, a mechanical scanner over the diff that escalates a change the model called
  boring. That is what fills the `⚠` line: the structural consequence a summary would miss.

  The mock-up above said **call sites**, and the number is **mentions** — lines of the base tree that
  name the symbol. The scanner recorded the symbol it matched, which is what made any count
  possible at all; what `git grep` can then answer is how many lines name it,
  not how many of them are calls, because it cannot tell a call from a comment or a string. A
  reviewer who trusts "12 call sites" and finds four is worse off than one who was told what was
  counted. A signal whose detector could not name a symbol — a deleted file, a rename — shows **no
  count**, never a zero: "0 mentions" reads as "nothing uses this", which is the opposite of "we did
  not look".

Both are **signals whose subject is a module** (§2.2). No new machinery.

The mock-up's three classifications were computed — `NEW`, `CHANGED`, `SHRANK`, and `GONE` beside
them — and **`SHRANK` earned its own word rather than being a negative number**: a module that lost more
than it gained is usually a deletion or an extraction, and it is the one shape a reviewer reads
differently.

**The order was what is worth looking at, not what is biggest.** A module carrying a contract
signal came first however small its change, because the signal is exactly the structural consequence a
summary missed — a one-line change that moved a default outranks a thousand-line rename that moved
nothing. That rule was its own function with its own test, which is how the first version's inverted
comparison was caught: it had put the rename first, and the end-to-end test could not see it because
its fixture produced no signals.

**"N call sites" was not built, and that was a decision rather than an omission.** A contract signal
carries prose — "the default changed" — not a symbol, so there is nothing to search the repository
for without inventing one, and a confident count about the wrong symbol is worse than no count. It
needs the scanner to name what moved before the number can be honest.

The consequence for scope: the diff pane and its inline comment composer are not ported. Commenting
back to an agent is an Act against a *box*, which the terminal already is.

**The pull-request queue is kept whole** — decided — and that is consistent rather than in tension
with the above. Its six actions (approve, request-changes, comment, **merge**, ask, draft) do not need
skein to render a diff: what they need is to know *what the change is*, which is what this section
supplies. So the loop is **skein tells you the shape, you act from skein, and the text is one click
away on GitHub.** Merge is an Operation of class `destructive`, not an Act (§3).

**Withdrawn (the owner's product review, 2026-11-24, D5 and I7; SKEIN-1607).** The layer this
section describes was begun — a join of the contract signals onto the module notes, served for a
pull request and for a box's own branch, and drawn as `/v2`'s change tab — and neither primitive
was used, so the change view, the module notes, CODEOWNERS reading and the contract scanner were all
removed. The job stated at the top of this section stands, and nothing in the tree serves it now.

#### 11.2 One queue, many sources

The board is a **queue, not a dashboard**, ranked by who needs you; a box that needs nothing is
recessive. Because "needs you" is a predicate over signals and the review queue is a signal source, a
pull request awaiting review belongs in the same queue as a box awaiting an answer — they are the
same thing to the user, and separate today only because they were built separately.

**The queue groups by repo, and grouping is not cosmetic.** Today's board has collapsible per-repo
sections with counts, persisted collapse state, and per-group pull and new-box actions. At two repos
that is decoration; at eight it *is* the board. A flat three-section list is a different product, and
the first draft's mock-up quietly chose it.

**Rank by what a row is waiting for, never by which subsystem produced it** — and there is a concrete
trap in this exact merge. A box's turn-state `waiting` means *waiting on you*: the agent asked
something and stopped. A pull request's `Waiting` lane means *waiting on everyone else*: you have
already reviewed it and it moves without you. Same word, opposite meanings — and a merge that mapped
them onto each other because they matched would put the thing you have finished with above the thing
that is asking you a question. `queue::Need` is the one ladder both are mapped onto, with the
argument written at each arm.

The tie-break inside a rank is **how long it has waited, longest first**, because the thing that has
been waiting longest is the thing most likely to have been forgotten. An unknown age sorts *last*:
"we do not know how long" is the absence of evidence, not evidence of urgency.

**It is not on the board's tick.** The pull-request half comes from the review queue's own
sixty-second cache, and the merge is a surface's call rather than the board's — which is what keeps
§10's measured tick cost honest while adding a source to the queue.

#### 11.3 Three states most tools botch

- **Nothing needs you.** Say so, plainly and calmly. A dashboard that looks the same whether or not
  anything is wrong has failed at its only job.
- **You were away.** Continuity across absence is a requirement, not a nicety, and it needs
  server-side transitions (§3) rather than a client-side delta on tab focus.
- **Setup is incomplete.** Failing checks at the top of the same queue — but see §11.5, because the
  cockpit is not where a new user starts.

**They are one value, not three renderings.** `queue::Standing` is `setup-incomplete`, `needs-you`
or `calm`, derived from the rows the board would draw — so the headline and the list cannot disagree,
which is what a separate "all clear" banner invites. Calm is not "the busy case with a zero in it":
a fleet of working boxes is calm, because the machine is busy and nothing is owed.

**Why "you were away" is server-side, stated as the three things a client-side delta cannot do.** A
mark in a tab's memory dies on reload. A mark per tab makes two tabs disagree. A mark computed from
"when this tab gained focus" cannot tell a box that finished while you were out from one that
finished before you opened the tab. All three look like the feature working. So there is **one mark,
on disk**, and the server answers *what happened since it* from a bounded journal of state changes —
state, not any field, because a digest of every diffstat and headline is a log, and would be re-read
as noise on every reload.

Two details that are decisions rather than mechanics. The acknowledgement is stamped **by the
server**: a client supplying its own timestamp is choosing which moments it will never be shown, and
a clock a minute fast silently swallows a minute of them. And a mark that cannot be read shows
**everything** rather than nothing — a digest that silently shows nothing is indistinguishable from a
quiet night, and only one of those is true.

A box with no previous state has not transitioned, which covers the producer's first tick *and* a box
that has just been created: it arrived, it did not move.

#### 11.4 The laws

1. **Never report a problem without the action that resolves it.**
2. **Never show an observation without its freshness.** A stale signal must *look* stale.
3. **The board answers one question: who needs me.**
4. **Every Operation and every Act has a CLI form, named identically to its cockpit form.** Scoped
   deliberately: "anything doable in one is doable in the other" against ~80 capabilities was the
   largest uncosted item in the first draft.
5. **Destructive actions say what is lost** — including when the answer is "nothing".
6. **No modal onboarding.** Onboarding is the blocked state rendered well.
7. **The first screen has exactly one action**, which requires prerequisite collapsing (§11.6).
8. **Quiet by default.** Colour, badges and motion are an attention budget.

#### 11.5 The blocked state is three components, not one

Onboarding needs *sequence and prerequisites*; breakage needs *what changed and when it last passed*;
approval needs *what will happen, who asked, and a timeout* — and lives on the host (§8.1). They share
a visual language and two primitives (the recipe block, the live check pip). They are not one card
with eleven optional props.

#### 11.6 First run is the CLI

The blocked state renders in the cockpit; the cockpit needs the fleet created and the port published
— privileged operations. So **the first-run surface is `skein doctor` in a terminal**, and check cards
must render as text. Law 6 is preserved: it is still the blocked state, just not in a browser.

Because operations form a DAG (§2.4), **a failing prerequisite collapses its dependents**: a missing
fleet shows one card, not five, which is what makes law 7 achievable.

#### 11.7 Identity and build

Fresh, and mostly monochrome: **warm means a human is needed, cool means the machine is working,
muted green means finished, grey means nothing is happening.** Learned in one glance, and it leaves
the whole colour budget for the only thing colour has to say.

Density is adaptive — dense when the fleet is large, comfortable when it is small. Same components,
two spacing scales.

**The cockpit has a build step.** The current single 6516-line `index.html` cannot support both the
pure-function testing law (§13) and a reviewed component library; a build makes both achievable and
removes the third source of truth. The component library lives in a Claude Design project and is the
source the cockpit is assembled from.

Begun: `cockpit/src` holds the pure functions as modules, `cockpit/build.mjs` concatenates them into
the one bundle the page loads, and `node --test` runs over them in CI. **No dependency**, which is
the point rather than an economy — a build step for leaf functions that needed a package tree would
cost more trust than it bought, and the cockpit is served from a binary to a browser on the same
machine for the same reason `xterm` is vendored.

**The build refuses a module with an `import` in it**, and that is the constraint the modules keep
rather than a limitation of the build: what belongs there is leaf functions — all inputs as
arguments, no module state, no DOM — which is exactly the set §13's law is about. Making `boardRows`
pure meant its foreign rows became an argument instead of module state it reached for, which is what
had made it untestable.

**The bundle is committed and checked.** `cargo build` does not run node, so a build artefact in the
tree can go stale silently — which here means a cockpit quietly running last week's code. A test
rebuilds it and compares, and a second asserts the page carries no second copy of what the bundle
defines: two sources of truth is worse than one, because the page keeps working while the tested copy
drifts and every node test passes against code nobody runs.

Two kinds of assertion remain in `src/cockpit.rs`, and they are not the same kind. A **wire**
assertion — the page reads a field the server sends — is about a join between two languages and
nothing but a string match can make it; those stay. A **logic** assertion is a string match standing
in for a test, because the function could not be imported; those are what this retires, and the ones
still there are DOM-coupled.

**Assets are embedded, and overridable from a directory.** A build emits files whose names carry
content hashes, so neither the count nor the names are known at compile time — which is why there is
one route over a table generated from a directory rather than a constant and a handler per file.
Embedded is the default because skein is one binary that cannot be half-upgraded, and a cockpit
whose scripts came from somewhere else is one that can talk to an API that has moved.
`$SKEIN_COCKPIT_ASSETS` overrides it, because most of what a build step buys during development is
that changing a stylesheet is a reload rather than a `cargo build`. It **overrides rather than
replaces**: a directory holding one file is a developer editing one file.

The root is resolved **once, at startup, and canonicalised**, and every candidate is canonicalised
again after joining. The hazard is precise — a root taken per request from anything a caller sends is
a way to serve a box's files through skein's own authenticated origin — and the check has to be on
the resolved path, because a symlink inside the directory passes every test done on the request.
A path that climbs is refused rather than sanitised: stripping `..` turns a check into a
transformation, and a transformation is something somebody later finds a way through.

Two cache rules: a name carrying a content hash is `immutable` for a year, and everything else is
`no-store`, for the same reason the document is. The conservative one is the default, because an
asset wrongly cached for a year is a cockpit that restarting the server cannot fix.

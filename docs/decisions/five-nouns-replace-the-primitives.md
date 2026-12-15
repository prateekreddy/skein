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
`docs/modules.toml`. The future graph it also checked, the `[destination.*]` table, was removed with
this rewrite, and its rows are in the history below. `tools/source-check.py` holds every reach to
the four sources `src/source.rs` names. `tools/prose-check.py` and `tools/line-cite-check.py` hold
what `docs/architecture.md` names and cites.

## History

Moved here from `docs/architecture.md` on 2026-12-15. It is the text as that document had it at
`1de8092f`: its opening, §2 without §2.2, §3, §12, §13, §13a, §13b, §14 without §14.1, and §15.
Section numbers in it are that document's numbers at that commit, which
`git show 1de8092f:docs/architecture.md` reads in full. The text describes the design of the time
and the code of the time. Where it and today's code disagree, the code and the current
`docs/architecture.md` are right.

### The document's opening

The destination design. Revised 2026-08-20 against three independent reviews (architecture,
security, delivery), each of which found real defects in the first draft. Where a claim below
contradicts something skein does today, it is because the current behaviour was checked and found
to be the better answer — not because it was overlooked.

Companion documents: `docs/delivery.md` (sequence, migration, landmines) and `docs/parity.md` (the
audited capability inventory of the old cockpit page, retired with that page at the swap,
SKEIN-1734; every mention of it below reads it at `53e4d198`). The root `ARCHITECTURE.md` no longer describes anything: it was
retired to a signpost pointing here (SKEIN-222), after the version that described ratatui, Svelte and
per-box microVM kernels had to be disclaimed in `CLAUDE.md`.

Organised primitives-first: §2 states the five things skein is built from, §3 shows every feature as
a composition. **A feature that cannot be written as a composition means the primitive set is wrong**,
and the correct response is to fix the primitive set — not to add a mechanism beside it.

### 2. The primitives

Five primitives. Two nouns, one reach, two verbs — and **State has four kinds**, not two.

| | idempotent / self-healing | lossy / one-shot |
|---|---|---|
| **durable** | State: *declared* (sole writer, locked) · *artifact* (privileged-written, read-only to the reader) | State: *recorded* (many writers) · *requested* (untrusted writer, never authoritative) |
| **observed** | Signal: *level* | Signal: *edge* |
| **acting** | Operation | Act |
| **reaching** | Source | |

#### 2.1 State — what is written down

Durable, on the volume (§5). **Four kinds, with different rules** — treating them alike is a defect
the first draft shipped, and each rule below is one the code had to learn:

**Declared** — what the user told skein. Repo remotes, box identities, config, branch choices.
Small, versioned, **sole writer**, guarded by a lock or an owning process.

**Requested** — written by an **untrusted party**, read by an approving side, **never authoritative**,
and **never in the same directory as the artifact it produces**. The package queue and the git-write
queue are both this. Giving them no rules is the category error behind §8.4, and it has a live exploit
today (below).

**Artifact** — written by an approving or privileged side, **read** by an untrusted one. A box's git
token is this: the box must read it, and must never be able to write it. Bound **read-only**; it is
the output side of a *requested* decision, and conflating the two is what §9.5.8 exists to prevent.

**Recorded** — what skein and the boxes write as they work. Conversations, transcripts, journals,
hook logs, per-box status, mailbox messages. **Many writers by design** — every box writes these
continuously — so the rule is one file per writer, or a documented lock protocol, never "one writer".

Today's code already needs this discipline (`flock` on `.sandboxes.lock`, one never-deleted `.lock`
for the whole mailbox — per-message lock files that their holder deleted lost `seenBy` marks,
SKEIN-1284) and today's code also violates it where it matters most: `config.json` and
`repos.json` are unsynchronised read-modify-write with no locking, so two cockpit tabs saving
settings is silent last-write-wins. Declared state gets a lock or an owner. That is not optional.

**Every durable file carries `"schema": N`, and the volume carries a `VERSION`.** The volume is the
only survivor of a fleet rebuild, so a volume written by version N *will* routinely be opened by
N+k. skein refuses to open a volume newer than it understands, with a printable recipe (§11 law 1
applies to skein itself). There are zero version fields in the codebase today and exactly one
migration, which fires on *unparseable* as well as absent — so a corrupt file silently re-migrates.
Retrofitting this after users have volumes is what kills a project in year two.

#### 2.3 Source — how a subject is reached

A Source is a way of observing and acting on something. Four, and each declares its cost and its
failure modes:

| source | reaches |
|---|---|
| `enter` | a box's namespace, via nsenter |
| `socket` | a box's tmux server, without entering |
| `file` | the volume, and paths visible in the fleet |
| `http` | GitHub, and the warden |

Each carries the modes it can support — **not** a 4×3 matrix, because `http`×pty and `file`×pty are
meaningless and asserting a clean product invites someone to implement the empty cells:

| | exec | stream | pty |
|---|---|---|---|
| `enter` | ✓ | ✓ | ✓ |
| `socket` | ✓ | | ✓ |
| `file` | | ✓ | |
| `http` | ✓ | ✓ | |

`stream` exists because "execute" does not cover stdin or stdout as bytes, up to gigabytes, never
buffered whole.

Source exists as a primitive because the first draft promoted `enter` to one and that was wrong twice
over. The cheapest and most-used signal in the whole system reaches a box **by socket, without
nsenter** — so "nothing reaches a box except through `enter`" broke on day one. And `github` is a
world-facing transport that was left outside the primitive set entirely. With Source, the law becomes
enforceable: **no code reaches anything except through a Source.**

`enter` has two load-bearing details, learned from a real box: the user and mount namespaces must be
joined **together** — joining mount alone is refused — and credentials must be preserved, or
`setgroups` fails for an unprivileged caller.

#### 2.4 Operation — an idempotent intent

| | |
|---|---|
| **desired** | the declared state that should hold |
| **check** | a **tri-state** level signal: `satisfied \| unsatisfied \| unknown` |
| **recipe** | the exact command, with environment. Always present, always printable |
| **doer** | performing it. **Optional** |
| **requires** | prerequisite operations — operations form a **DAG**, not a list |
| **class** | `idempotent` or `destructive` |
| **lease** | an in-flight attempt: id, started_at, deadline |

**`unknown` may never drive a doer.** It may only be reported. A binary check makes "the daemon is
wedged" and "the fleet is absent" indistinguishable, and the reconciler responds by creating a fleet
that already exists. Today's `fleet_exists` returns `Option<bool>` with exactly this comment; the
first draft threw that knowledge away.

**A lease distinguishes owed from in flight.** Creating a fleet takes minutes, during which its check
fails; without a lease a reconciler fires it repeatedly.

**The failure model, which an earlier draft left to be invented twice:**

- **partial progress** is a lease heartbeat from the doer, never inferred from the check.
- **check passes but the doer errored** → the operation is satisfied; the error is recorded and shown
  once. The world is what the check says, not what the doer claims.
- **stuck versus slow** is the lease deadline — the most important distinction in this codebase,
  since a slow daemon asked again is where the gate story begins.
- **the lease lives in recorded state on the volume**, keyed by operation id, holding
  `(holder, started_at, deadline, last_heartbeat)`. A dead holder's lease expires by deadline;
  nothing else reclaims it.

**`destructive` operations are never auto-driven**, even when a doer exists and the check is
unsatisfied. Re-running a destroy is not "running it once".

What this buys, and only with all four qualifications above: crash recovery is re-running the
reconcile; partial failure leaves nothing the next reconcile cannot see; manual operation is the same
path with the doer removed; and **skein can never be blocked without saying what would unblock it,
because the check is how it knows.**

**This exists in the code now** (`src/operation.rs`, SKEIN-574), with the three qualifications that
make the pattern safe rather than merely tidy and nothing else: `Check` is three-valued, the doer is
`Option<Doer>`, and `Operation::may_drive` refuses on `unknown`, on `destructive`, and on the absent
doer — all three from the value alone.

**The optional doer is not decoration, and the second operation is what proved it** (SKEIN-576).
Publishing the cockpit's port was *idempotent*, so the class did not withhold it, and on a host the
check answered `unsatisfied` rather than `unknown`, so the check did not either. What withheld it
was the absent doer. Without that third refusal `may_drive` grants permission for an operation
nobody is to drive, and the caller then has to invent a performer — which is `sbx`, the fallback
`docs/delivery.md` says must not exist "because that fallback would be taken on exactly the day
something was wrong". `Doer` names who may act rather than carrying a closure; the performing stays
in `warden_client::perform`, where the approval and the audit are.

That operation is gone (SKEIN-1835). A publish became a repair (SKEIN-1140): the create already
publishes the port, nothing skein can observe says a mapping is missing, and the repair is asked of
the warden's `publish` doer once per server start, by `fleet::ask_warden_to_publish_cockpit_port_at_start`,
without an Operation between them. The fleet-create route that ended with the printable recipe
was its last caller and was deleted. The one operation left, `volume::move_to`, is destructive and
names no doer, so **no production operation names `Doer::Warden` today**, and `may_drive` is false
for every operation skein builds.

The lease, `requires` and a registry remain deliberately absent. No operation has a lease today:
the last that did, the fleet create, was deleted with its route and `crate::attempt`, the lease it
held, went with it (SKEIN-1826). A list nothing iterates is a second place to keep in step.

#### 2.5 Act — a non-idempotent interaction

Sending a message to an agent. Answering its question. Interrupting a turn. Uploading a file.
Attaching a terminal. Taking a box over onto another runtime.

These have no `desired` and no `check`. They are streaming, unacknowledged, and doing them twice is
doing them twice. Forcing them into Operation makes "`ensure`, never `do`" a lie; leaving them
unnamed makes them grow *beside* the primitives, which is the debt §12.8 exists to prevent.

**An Act emits an edge signal as a side effect** — skein knows it delivered the keystroke, and that
knowledge is what makes an optimistic state clear correct.

**An Act outlives its watchers, and that is what makes it a primitive rather than a stream.** The
registry that keeps an act's transcript (`act::begin`) was built for box creation, which lived
inside the terminal WebSocket that watched it: a surface that never opened a terminal could not
create a box at all, and a browser that reloaded mid-create reconnected to a closed terminal and
found nothing. (`fleet::remember_start_failure` exists because of exactly that, and keeps the
*reason*; the registry keeps the transcript.) Creating a box is an Operation all the same (§3): a
start adopts the checkout and the session it finds, so starting twice is not doing it twice. The
registry is how a surface watches that Operation's doer, and today that is its only use
(SKEIN-1893).

So: begin it, watch it, poll it, or come back after its stream has closed. Many watchers, one run —
§10.1's "one producer, fanned out", and the same lesson as check-then-act giving every browser tab
its own subprocess. A watcher that falls behind is **told** rather than silently skipped. The
transcript is bounded and says where it dropped, because an act that prints a gigabyte is a build
with a broken progress bar and a cockpit that dies of it is worse than one showing the last megabyte.

And the guard cannot be "check whether it is needed", because an Act has no check: **an id already
running is refused**, and the caller is handed the one that is running.

#### 2.6 Reconciliation

Not a cube — `desired` is meaningful only when `declared = present`, so calling it an orthogonal
axis would repeat the 2×2's error one dimension up. It is **`declared`, then `desired` where it
applies, against `observed`**: four declared-and-desired states (`absent`, `present/running`,
`present/stopped`, `deleted`) against four observed values — **sixteen**, not twenty-four. An earlier
revision said eight, which is the number of cells *removed*.

- **declared** ∈ `absent | present | deleted`
- **desired** ∈ `running | stopped` — *only when declared is present*
- **observed** ∈ `present | absent | unknown | failed(reason)`

The cases the square got wrong, each of which is a real feature today:

| situation | the 2×2 said | this says |
|---|---|---|
| a box you deliberately stopped | "an operation is owed — start it", forever | declared present, **desired stopped** — nothing owed |
| a box whose start failed | same cell, so retry forever | `observed = failed(reason)`, and the reason is shown |
| a half-completed destroy | "foreign — never touch", so skein cannot clean up its own corpse | `declared = deleted` — a tombstone, and cleanup is owed |
| sbx unreachable | "absent" | `observed = unknown` — report, drive nothing |

Two the earlier list still missed: **declared present, desired stopped, observed present** — you
stopped a box and something restarted it — is drift in the opposite direction and is owed a *stop*.
And the tombstone needs retiring or it is immortal: `declared = deleted ∧ observed = absent` is
complete, and the record goes with the box's directory.

`failed(reason)` is how a start failure is displayed without violating §2.2: the reason is an edge,
but the *cell* is a level signal, and the cell is what is rendered.

---

### 3. Features as compositions

| feature | composition |
|---|---|
| the board | level signals per subject, ranked by attention |
| "what needs me" | a predicate over signals |
| turn state | level (pane grammar) fused with edges (hooks) that only accelerate it |
| the review queue | signals whose Source is `http`, subject a pull request |
| module notes, contract signals (removed, §11.1) | signals whose subject is a **module** — §11.1 |
| understanding a change | those signals, ranked, with drill-down |
| voice, notifications, the away digest | signal **transitions** — see below |
| `doctor` | every operation's check, reported, including `unknown` |
| onboarding, breakage, approval | failing checks with their recipes — three components, one language (§11.5) |
| converse, answer, interrupt | **Acts** |
| upload | an Act **with an outcome channel** — see below |
| merging a pull request | an Operation, class `destructive` — Acts have no class, and this is the one destructive verb in the review surface |
| launching a box | an Operation whose check is "the box's tmux server is alive" (§6) |
| foreign detection | `declared absent ∧ observed present` |
| crash recovery | reconcile the DAG |

**Acts need an outcome channel.** §2.5 called them "unacknowledged", and upload is the counter-example
that matters: an empty piece mid-stream terminates the stream and silently truncates the file. An
unacknowledged upload with a silent-truncation mode is the defect, not the design. So: an Act is
non-idempotent and streaming, and it **reports what it did** — it simply has no `check`, which is a
different thing from having no result.

**This table is not the whole surface.** `docs/parity.md` lists roughly ninety capabilities; the rows
here are the ones whose decomposition was in doubt. A row's absence is not a claim that a feature
decomposes — it is a claim that nobody has argued it does not. The test in the preamble applies to
any of them on demand.

**Transitions need durable state that neither noun covers**, and the first draft had nowhere to put
it. A transition requires the retained previous value per `(subject, signal)`, plus a watermark for
"what changed since I last looked". That is **recorded** state (§2.1) on the volume, written by
skein. It must be server-side: the away digest once computed the delta client-side on tab re-focus,
which is why a box that turned while you were looking elsewhere was never announced. It then read a
server-side journal and mark, until the digest went with the old page (SKEIN-1735); the rule stands
for whatever reports a transition next.

### 12. Rules that keep it clean

Each is a specific way this codebase has previously accumulated debt.

1. **Declared state has one writer. Recorded state has a documented protocol.** Not "one writer per
   fact", which is false for most of the volume.
2. **No dual code paths to the same outcome.** One deliberate exemption: `$SKEIN_LAUNCH_CMD`,
   `$SKEIN_ATTACH_CMD`, `$SKEIN_SHELL_CMD` and `$SKEIN_RESUME_CMD` replace the command skein would
   run, and so go around Place. They are documented operator settings (`docs/operating.md`), not
   test hooks, and the owner kept them as such (SKEIN-1212, 2026-09-27).
3. **Every Operation is idempotent, or marked `destructive` and never auto-driven.**
4. **No displayed state from an edge alone *without saying so*** (§2.2 — the absolute form was wrong
   and the shipped code is right).
5. **Every signal is keyed by its subject, not its observer.**
6. **Every signal declares its budget, its cadence and its staleness threshold.**
7. **Everything a human might do by hand has a printable recipe.**
8. **A new feature is a composition of primitives — or it adds a primitive deliberately and amends
   this document.**
9. **A requester's file is input, never state. The approving side writes the approved artifact, and
   the actor reads only that** (§2.1, §8.4).
10. **Trust-boundary capabilities are modules that can be left unbuilt**, and they never reference one
   another.
11. **Every durable file carries a schema version, and skein refuses a volume it does not understand.**

---

### 13. Testing

- **Every check has a test that it fails when the thing is absent.** A check that passes
  unconditionally is worse than no check: it makes a broken system report as healthy.
- **Every check has a test for `unknown`** — that an unreachable source reports rather than drives.
- **Signal fusion is a scenario matrix**, including every missing-edge case.
- **Anything the UI computes is a pure function tested in node.** The build step (§11.7) is what makes
  this possible.
- **Browser tests run in a box.** Correcting the first draft: this was fixed, and
  `tests/ui/README.md` names the libraries Playwright's own list omits.
- **The warden is built and tested once per doer, plus the minimal build and the default**:
sink-and-observation only (the minimal build — not "empty", since two endpoints are never
removable), plus each doer alone, plus the default set. Said this way rather than as a count,
because it was written as "four ways" when there were two doers and a third (`unpublish`) made the
number wrong while the rule it was standing for stayed exactly right.
- **Screen grammars are verified against a real box**, never a clean-room one — a bare tmux session
  has no configured statusline, a short pane and no scrollback, which hides exactly the defects that
  matter.

---

### 13a. What the rewrite deletes

Restored, because an earlier draft removed the whole list after one entry was found wrong — which
made the other seven unauditable rather than fixing the one. **Every entry here is a mechanism.
Anything user-visible went to `docs/parity.md` §7 instead, which is why the transport *readout* is
there; since the swap retired that file (SKEIN-1734), what a person stops being told is said beside
the code that stopped telling them.**

| deleted | why it can go |
|---|---|
| the in-sandbox agent and its transport | it exists to survive a host-to-guest hop that no longer happens — **true as written, and it was not until the two jobs the same file had grown moved out**: the Docker watchdog and the machine-pressure counters are now `skein-server`'s, which is the long-lived in-sandbox process the agent used to be (SKEIN-573) |
| its port publishing, healing loop and backoff | **done** (SKEIN-576). Same reason, and it was also the one thing built around a supposed no-unpublish trap that `sbx ports --unpublish` turns out not to be (§7.4). What replaced it was first an Operation with a printable recipe and no doer, and is now the warden's `publish` doer, asked once per server start (`fleet::ask_warden_to_publish_cockpit_port_at_start`, SKEIN-1130); the Operation lost its last caller with the fleet-create route and was deleted (SKEIN-1835). §9.4's stamp guard, `fleet::door_holds_port`, runs before that ask — it decides whether the warden is asked to publish at all, which is the same hazard with a different hand on it |
| every `sbx exec` path **and its fallback twin** | **done** (SKEIN-576): a crossing's first hop, `Place::reach` in `src/place/argv.rs`, is empty, because skein is already in the sandbox and `sbx` is host-only. With them went the transport-failure-versus-command-failure distinction that made the pairing necessary — but see below |
| two placement shapes | one remains |
| sandbox listing as the truth about boxes | replaced by the box's own anchor (§6) |
| the machine-global secret store | with it, two fleets on one host sharing one token |
| host-absolute mount path translation | no host mounts of repos remain |
| adopt-in-place mounts | nothing replaced them, and this row used to say local-path remotes had: a repo is a remote, a path is refused at registration, and the host checkout is not mounted into the sandbox at all (§6) |

**The hazard the fallback twin guarded is not deleted, it moves.** "Did it run or not?" becomes a
timeout on a warden request, and §8.2's operation ids are what answer it there. Deleting the
distinction without carrying the safety property forward is how this becomes worse than what it
replaced. It is carried and it is checked: `warden_client::operation_id` is **derived** from the
verb, the sandbox and the argv rather than minted per attempt — so a retry after a restart names the
same operation instead of making a second one, and §8.2 says what keeps a later request for the same
work from being answered as that retry — and `Answered::happened` is three-valued, with
`Undecided` and `Unknown` mapping to `None` and never to `false`, because for a destroy "we do not
know" and "it did not happen" license opposite actions.

**And the same rule applied to the agent's deletion.** Two of its jobs were never transport, so
neither went with it: the Docker watchdog (`dockerd` runs pid-1-parented in the sandbox, and a
container that kills it costs a rebuild of the whole fleet) and the cgroup/`vmstat` counters behind
`Signal::MachinePressure`. Both are `src/dockerd.rs` now, driven by `skein-server`. A deletion that
had taken them would have removed a safety mechanism and a first-class signal under cover of
removing a transport, which is the same mistake one level up.

**How they retired**: the `sbx exec` twin survived until delivery step 4, because until skein was in
the fleet there was still a hop, and it went *with* the move rather than before or after it —
`docs/delivery.md` §3, step 4c.

### 13b. Debugging skein itself

Law 1 applies to skein's own failures, and today there is no structured logging anywhere — `eprintln!`
only, no request log, no metrics. A design whose central claims are a reconciler, a set of gates and a
trust boundary needs to be able to answer:

- **which check failed, when it last passed, and what it returned** — the check history is recorded
  state, bounded and rotated.
- **which operations hold leases, and since when** (§2.4).
- **which gate is degraded and how long it has been serving stale.** `degraded()` exists and *two of
  four* production gates surface it — the fleet gate drives the health card's "showing last successful
  snapshot", and the resource gate marks the gauges stale. The disk and liveness gates surface
  nothing, and no gate reports *how long*.
- **what the warden was asked, what was approved, by whom** — the host-side audit log (§5).

`skein doctor` is the read surface for the first three; it is already every check, reported.

### 14. Modules

| module | owns | depends on |
|---|---|---|
| `state` | the volume: **declared, requested, artifact, recorded** — and the different rule each carries (sole writer / lock protocol / box-writable / read-only bind); schema; generation stamp | — |
| `source` | `enter`, `socket`, `file`, `http` | — |
| `signal` | kinds, freshness, budgets, cadence, gates, fusion | `source`, `state` |
| `operation` | desired, tri-state check, recipe, doer, DAG, leases | `state`, `signal` |
| `act` | streaming interactions; emits edges; reports outcomes | `source`, `signal`, `state` |
| `warden-client` | protocol, operation ids | `operation` |
| `warden` | the host service: capabilities, approval surface, outcome store, audit log | — (separate binary) |
| `box` | box identity and lifecycle | `state`, `operation`, `act`, `source`, `signal` |
| `fleet` | **fleet** lifecycle — create, destroy, resize as their composition | `operation`, `warden-client`, `state` |
| `grant` | **who may do what, and with which credential**: the git-write and package decisions (§8.4's three steps), the agent-login comparison (R7), the installation-token refresher and `artifacts/` (R8), the approved-artifact writes | `state`, `source`, `warden-client` |
| `mailbox` | cross-box and cross-project messaging, and its provenance (R10) | `state` |
| `github` | HTTP client, review queue, CODEOWNERS, contract signals, summary cache and its throttle | `state`, `source` |
| `probes` | the in-box probe scripts and hook merging — installed into every store, and the highest-blast-radius write in the system; owns the probe/binary compatibility contract | `state`, `source` |
| `api` | HTTP transport, auth, routes, the WebSocket | every module above, plus `stream` — **not** `cockpit`, `migrate` or `cli` |
| `stream` | the **single** event producer and its fan-out (§10.1), and transitions | `signal`, `state` |
| `cockpit` | the page, its build, and the component library (§11.7) | `api` (over the wire only) |
| `migrate` | the one-shot: snapshot, carry, rewrite hooks, refuse (see `docs/delivery.md` §4.3) | `state`, `operation`, `box` |
| `cli` | `skein` | `state`, `operation`, `act`, `signal`, `box`, `fleet`, `warden-client` |

`grant` exists because nothing owned the *deciding*. `state` owns the rules an artifact obeys;
until this row, no module owned who decides — which is where §8.4's three-step fix, R6, R7 and most of
R8 live. Two people decomposing without it would invent two different owners.

`server` was one row owning "everything", which cannot be decomposed against — it is split into
`api`, `stream` and `cockpit`, because the single-producer fan-out and the cockpit build are separate
deliverables with separate owners. `github` and `probes` were absent while `docs/delivery.md`
schedules both as parallel work.

The `cli` row carries `act` because law §11.4.4 requires every Act to have a CLI form, and
`warden-client` because first run is `skein doctor` (§11.6) against a fleet that does not exist yet.
`fleet` exists because otherwise nothing owns the two privileged operations.

`state` and `source` depend on nothing. `source` never depends on `operation` — reaching a subject
must never require privilege. The **warden is a separate binary** with no dependency on skein's
modules; an earlier draft gave it no row while §13 required it be built four ways.

#### 14.2 What had to be dismantled before any of this became checkable

`src/lib.rs` re-exported sixteen modules with `pub use <mod>::*`, so cross-module references went
through a flat root namespace — `grep -rn "crate::signals::"` from other modules returned **zero**,
not because nothing used it but because everything used the re-exports. Every dependency rule above
was unverifiable against the code, which is why removing the façade was the first task of extraction
rather than a tidy-up afterwards.

**Done** — commit `9d1ddf5`. The modules are `pub mod`, there are no re-exports at the root, and
every cross-module reference is a qualified `crate::<mod>::` path or an explicit
`use crate::<mod>::…`. Check: `grep -c 'pub use' src/lib.rs` → **2**, and **both are comments** —
lines 14 and 20, which explain what was removed and why the `use` below is not a `pub use`. There is
no re-export. (`grep -cE '^ *pub use' src/lib.rs` → 0 is the version of the check that answers the
question it was asked; the loose one counts the prose about itself.) The edge set is now readable
straight off the imports.

The catch-all went with it (`a8edef1`). `src/lib.rs` is now **78** lines (`wc -l src/lib.rs`,
2026-09-06), every one a module declaration or the doc that says why; the ~2,570 lines of implementation it held became `registry`,
`sbx`, `board`, `kit`, `probes`, `digest`, `handoff`, `takeover`, `sharedhome` and `cockpit`.
Check: `wc -l src/lib.rs`, and `grep -cE '^(pub )?(fn|struct|enum|impl) ' src/lib.rs` → **0**.

**And the table above is now enforced.** `docs/modules.toml` is this section in machine-readable
form, and `tools/module-check.py` runs in CI. It holds three lines:

- every edge in `src/` is in the allow-list, so a new dependency is a reviewed diff;
- no module joins a dependency cycle that is not already recorded;
- **this table is consistent with itself** — every dependency it names is a module it declares, and
  the graph is acyclic. That is what enforces "`state` and `source` depend on nothing" and
  "`source` never depends on `operation`": both are properties of a DAG with those rows empty, and
  an edit that breaks either one fails the build with the cycle spelled out.

What neither change fixed is larger than the `place → fleet` edge §14.2 was written about — that
edge has since been removed (SKEIN-22) and the knot did not shrink, which is the point. The exact
graph has **two cycles, and the larger holds eighteen of the fifty-six modules** (2026-09-06;
`python3 tools/module-check.py` prints the graph's size and `docs/modules.toml` records both cycles
by name) — see `docs/inventory.md` §6. That is the condition this section exists to end, and it ends
by extraction into the modules above rather than by untangling the ones below.

### 15. Open

- **Per-box subuid isolation** (§9.5.1, second step). Files are covered; control is not (§9.2).
- **Narrowing the workshop box** (§9.2.3). Kept as-is for now; whether developing skein needs *full*
  fleet root, or a named set of capabilities, is a smaller-blast-radius question worth revisiting once
  the privilege split lands.
- **The agent-credential proxy** (§9.6). Unbuilt, and the only real defence for the credential that
  matters most.
- **Multiple fleets on one host.** The volume makes it clean; the cockpit port and the warden's
  addressing both assume one.
- **API authentication in-fleet** (§9.4 answers the box→skein direction; the five gaps listed there are open). Today it is one shared bearer token, and its own comment says
  *"not a login — one shared secret"*. It exists because a box reached the host cockpit. In-fleet it
  matters more, and §9.5.3 changes its shape rather than answering it.

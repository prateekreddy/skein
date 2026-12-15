# The warden is a separate host service

**Decision.** Creating and destroying the fleet cannot be done from inside it, because both end the
skein that would do them. So those acts, and the few other acts that need the host, belong to the
warden: a separate binary on the host, sharing no code with skein. It asks the person at its own
terminal, and they approve by typing the operation id. It answers a repeated operation id from its
record while the host is still as that run left it. Each doer is a Cargo feature that a build can
leave out, and the audit sink and fleet observation are always built. It listens on loopback and on
the host's own address on each Docker bridge, never on `0.0.0.0`, and checks a shared secret before
it routes anything. Whether a warden runs at all is optional: without one, skein prompts the person
with the command ([`warden-or-prompt.md`](warden-or-prompt.md)).

**Date.** Designed in August 2026. The listening address was decided by the owner when skein moved
into the fleet, and the record check before a replay came with SKEIN-1493 in November 2026.

**Decided by.** The design of the in-fleet rewrite, and the project owner.

**Changing.** SKEIN-1515 is cutting the warden down to audit and observe. This record says what was
decided and why. `docs/architecture.md` says what the code does at any moment.

**Why.** An approval rendered by the cockpit is an approval a compromised skein can forge, so the
warden renders its own. A timeout on a destroy means "did it happen or not?", so the warden keeps a
durable outcome per operation id. A second resize of a fleet was once told "destroyed" from a stale
record with nothing run, which is why a record is checked against the host before it answers. The
first reasoning about the listening address was wrong on Docker Desktop, and was corrected by
measurement.

**Rules out.**

- An `approved` field on the wire. The request struct refuses unknown fields.
- skein falling back to `sbx` itself when the warden refuses or is absent.
- A warden that depends on the `skein` crate.

**Enforced at.** `warden/src/approval.rs`, `warden/src/serve.rs` (`bind`), `warden/src/secret.rs`,
`warden_client::operation_id`, and the separate-crate check in `tools/module-check.py`. The outcome record, the compiled-out
capabilities and the flooding doorway were enforced in their own warden modules until SKEIN-1515
cut the doers they served ([warden-audits-and-observes.md](warden-audits-and-observes.md)).

## History

Moved here from `docs/architecture.md` on 2026-12-15. It is §4, §7, §8 without §8.4, and
requirements 5 and 6 of §9.5, as that document had them at `1de8092f`. Section numbers in it are that
document's numbers at that commit, which `git show 1de8092f:docs/architecture.md` reads in full.
Where the text and today's code disagree, the code and the current `docs/architecture.md` are right.

### 4. Topology

```
host
  └── warden          creates and destroys fleets. Nothing else.
        │             owns its own approval surface (§8)
        ▼
  fleet sandbox
    ├── volume        mounted at create; the only thing that persists
    ├── skein         cockpit, board, signals, operations, acts
    └── boxes         namespaces; skein reaches them by socket and by enter
```

The warden is **not optional convenience**. It exists because the two remaining privileged operations
(§7) both terminate skein, so skein cannot be the thing that performs them. Fleet lifecycle lives
outside the fleet, permanently, and that is a boundary rather than a limitation.

### 7. Privilege — two domains

Derived from `docs/inventory.md` §1, which counted call sites rather than operations. Two earlier
drafts said "six operations", then "two", and both added "nothing in normal operation is privileged".
That was false: it counted one domain and forgot the other.

#### 7.1 Host privilege — needs something outside the sandbox

| operation | today | after |
|---|---|---|
| create the fleet | `sbx create` | **warden** |
| destroy the fleet | `sbx rm -f` | **warden** |
| publish a port | `sbx ports --publish` | folds into create — §7.4 |
| seed the fleet credential | `sbx secret set -g`, token on the argv | dissolves: a file write on the volume |

**Two, after the two that dissolve.** This is the collapse an earlier draft claimed for everything;
it is true here and only here.

`sbx` is the substrate and is named deliberately, because its quirks are load-bearing: **no verb
adds a mount to an existing sandbox and none resizes one** (`sbx --help`; `cp` copies *into* a
sandbox, it does not mount), so the mount set and the resource numbers are fixed at create and
changing either destroys the sandbox; and `sbx create` prompts before mounting host directories,
which is why fleet creation carries a microVM-sized budget rather than an action timeout.

**Ports are the exception, and this document used to get it backwards.** Earlier revisions asserted
*"there is no unpublish"* and reasoned from it — a mapping permanent, every publish a one-way bet.
`sbx ports --help` takes `--unpublish`; a mis-aimed host mapping is recoverable. The claim was
quoted from a nine-verb list recalled from memory, which is also short (`sbx --help`). Where the old
claim did work below, the work has been redone from what is actually true, and §9.4's port-squat
argument survives it — see there for why.

#### 7.2 Sandbox root — used constantly, in normal operation

`grep -c "sudo " src/box-session.sh` → **27**; tree-wide (`grep -rn "sudo " src/ | wc -l`,
`grep -rc "sudo " src/ | grep -v ':0$'`) **85 lines across 11 files**, measured 2026-09-06 — and
those greps count comments as well as calls, which `docs/inventory.md` §1.2 breaks down. Four kinds:

| kind | when |
|---|---|
| **resource ceilings** — create the box's cgroup, write `memory.max`/`high`/`pids.max`, move the session in; and `rmdir` it on destroy | every box start and every box destroy; plus server start, through `heal_fleet` → the launcher's ceilings path, which is a *different mechanism* from the per-box writes |
| **package installation** — `apt-get` **and `npm install -g`** (whose root prefix is unverified — §9.5.4) | on approval; replaying the approved manifest on **every box start** (via `ensure_fleet`), not every server start; plus the takeover-tools installer and the box startup kit |
| **filesystem ownership** — create and chown the fleet root; `tar` a box out and back | every box start (fleet root); resize |
| **container runtime config** — write `/etc/docker/daemon.json` | every box start *and* every server start (it runs in both the ensure and the heal paths) |

Four kinds, not three. And note `npm install -g` is not a spelling variant of `apt-get`: it writes
into the toolchain that is shared read-write with every box, which is what makes it violate §9.5.4.

**skein performs this domain with `sudo`, exactly as it does today** — and that is unchanged by the
privilege split (§9.5.1), which is about separating skein from *boxes*, not about giving skein root.
An earlier revision claimed root "supplies this whole domain directly"; root turned out to be
self-defeating for a different reason (§9.5.1), and the claim went with it.

The asymmetry that matters is already built and is the thing to preserve: **skein can escalate;
a box cannot.** Inside a box the `sudo` shim has nothing to escalate to — the box is in an
unprivileged user namespace mapping only its own uid — so the shim is a *message*, not a boundary,
and the boundary is the namespace. The split gives skein a uid of its own so that a box cannot reach
skein's files or signal it; neither side's relationship to `sudo` changes.

#### 7.3 Resize is a byte copy, and that was a decision

The bundle-and-patches snapshot — a git bundle plus two patches plus an ignored-file sweep — had no
production caller and is deleted (SKEIN-1289). Real resize is `sudo tar` of the whole box tree and `tar -xf` back (`archive_script` and
`restore_script` in `src/fleet/resize.rs`), which is why it demands 1.2× the box size free before starting.
`box_archive`'s doc comment records the move away from reconstruction: *"the reconstruction is
slower, less faithful, and it is where the fragility lives."* (Cited by name, not by line: the line
number here drifted twice, by thousands of lines each time, before anybody noticed — and parity's
own rule is that a citation nobody can follow reads the same as a capability that vanished.
`grep -n 'fn box_archive' src/fleet/resize.rs`.)

An earlier draft called resize "a composition carrying a small delta … what today's snapshot already
does". It prescribed a regression and described it as the status quo. **Resize starts from the byte
copy.** It is destroy + create around a `tar`, it is `destructive` (§2.4), and it needs a doer that
can outlive skein (§7.5).

Also unstated before: the fleet's **mount set is a function of registered repos**, so adding a repo
after create makes its store unreachable and skein's own remedy is a rebuild. That is a third trigger
for resize wearing another name — and it disappears once repos are clones on the volume (§6), which
is a reason for §6 beyond the ones already given.

#### 7.4 Port publishing folds into create — conditionally

Only because the cockpit is the sole port. Publishing was a **recurring, self-healing host
operation**, re-run from `heal_fleet` on every server start, and it was built in that shape on the
belief that sbx cannot unpublish, so a failed attempt was permanent — `sbx ports --help` takes
`--unpublish`, so it is not, and a wrong guess is withdrawable rather than burned. The agent's half
of that loop is gone with the agent (§13a); the cockpit's mapping is what is left.
Host-side skein escapes the loop entirely by binding loopback.

**If skein ever needs a second port in-fleet, it inherits that machinery whole** — the healing loop,
the backoff and the candidate-port search. What it no longer inherits is a cannot-withdraw trap. The
fold is a consequence of the one-port decision, not an independent simplification.

#### 7.5 The two operations that terminate their own reconciler

Create and destroy both kill skein — create because it does not exist yet, destroy because it will
not afterwards. So **fleet lifecycle cannot live inside the fleet**, permanently. That is the
warden's reason to exist (§8), and it is a boundary rather than a limitation.

**This is about where the *doer* runs, and never about who may ask** (SKEIN-576). In-fleet skein
asks the warden over `http` — §2.3 already lists that Source as reaching "GitHub, and the warden" —
and the warden performs on the host with its own approval. Reading this paragraph as "in-fleet skein
must refuse" put the create inside `ensure_fleet`, where it was a *side effect of starting a box*
and, in-fleet, unreachable: `ensure_fleet` asks about the fleet the process is inside, a question
that answers itself. Creating a fleet is an explicit act a person takes on the host, with the line
`skein doctor` prints (`fleet::create_line`); the cockpit route that asked the warden for one had
no caller and was deleted (SKEIN-1826). Nothing in skein falls back to `sbx` — `docs/delivery.md`
step 3 says why that fallback must not exist.

Package approval is different and must not be confused with it: it needs sandbox root, not host
privilege, so the warden is not involved — but the *authority* question is real, and §8.4 answers it.

### 8. The host warden

A small host service owning fleet create and destroy. **Three removable doers, and two endpoints that are not removable** (§8.3).

#### 8.1 Its approval surface is its own, on the host

The first draft made the warden's approval card the same component as the cockpit's check card. The
cockpit is served by skein, inside the fleet, beside coding agents. That closes a loop: box →
compromise skein → skein asserts "a human approved" → warden runs a privileged host command.

So: **the warden renders and confirms its own approvals, on the host, outside the fleet.** It never
trusts an `approved` field on the wire. Requests carry an operation id it echoes into the approval
text, so what you see is what will run.

Generalised, because this is the shape of the whole class: **approval is a fact the approving side
writes, never a field the requester supplies.** The current package queue is a box-writable JSON file
carrying a `state` field; whether that is safe depends entirely on the host re-deriving approval
rather than trusting the field. It must re-derive.

**The surface is `/dev/tty`, and that choice carries the test for whether anyone is there.** Not
stdin: `/dev/tty` reaches the person's terminal even when the warden's output is redirected to a log,
and — the half that matters — it *fails to open when there is no terminal*. A warden started by a
supervisor therefore has no approval surface, refuses every doer, and says so at startup. There is
deliberately no configuration that turns that into a yes.

**Approving is typing the operation id, not `y`.** It makes "what you see is what will run" literal,
because answering requires reading the line; it stops a person clearing a queue of prompts approving
the wrong one by rhythm; and it is the only confirmation that cannot be given by a keystroke already
in the buffer. §8.5's flooding is a real risk against a surface where the answer is one character.

**And the request has nowhere to put an approval, or a description.** The wire struct refuses unknown
fields rather than ignoring them — serde's default would make `{"approved": true}` a field silently
dropped, which is the same outcome as one that does not exist and a very different message. A
requester who sends it has misunderstood the boundary and is told so.

**What this does not buy, without the uid split.** Any process running as the same uid can reach the
warden's file descriptors. skein runs as that uid, so the guarantee is against a *box* — not against
a compromised skein on the same machine. §9.5.1, delivery step 4b, would have closed the rest, and
it was declined ([`docs/decisions/repos-are-the-trust-boundary.md`](repos-are-the-trust-boundary.md), 2026-11-22). This is the
strongest form without it, and it is strictly stronger than a flag on a request.

#### 8.2 Requests are at-most-once

A timeout on `destroy-fleet` means exactly "did it happen or not?". The first draft congratulated
itself on deleting the transport-failure-versus-command-failure distinction; that distinction is a
**safety property**, not redundancy, and moving to HTTP relocates the hazard rather than removing it.
Operation ids, and the warden answers a repeated id with the original outcome — which means the
warden has **durable state of its own**, on the host: an outcome store keyed by operation id, with a
retention window (an id older than the window is answered "unknown" rather than re-executed). It is
a module in §14 and a thing to back up, not an implementation detail.

**A record answers a repeat only while the host is still as that run left it** (SKEIN-1493). The id
is derived from the work, so it says what is asked and not which time: `destroy skein-fleet` is one
id for ever, and a create with the same arguments is another. Answered from the record
unconditionally, the second resize of a fleet was told "destroyed" with nobody asked and nothing
run, and after the window it was "unknown" for good. So before a finished record is used the warden
looks — `sbx ls` for create and destroy, `sbx ports` for the two port doers (`warden/src/doer.rs`,
`undone`). The sandbox a destroy removed is still gone: that is a retry, and it is answered. It is
standing again: the record is about a fleet that no longer exists, so it is retired with a
`superseded` line in the audit log, and the request is put to a person like a first one. A listing
that cannot be read is neither answer; nothing is replayed and nothing runs.

The property is therefore **one approval, one execution**, and it does not depend on the caller
remembering which attempt it is on — which skein could not do across a destroy, because the destroy
ends it. A caller that crashed after sending a destroy and retries once the fleet has been recreated
does not get the old "destroyed", and does not get a second destroy either: it gets the approval
prompt, and the person at the host decides. An operation still in flight is not judged from the
host: a warden killed inside `sbx` leaves the command running, so it stays "undecided" until
`DOER_DEADLINE`, and only then can a host that contradicts it send it back to a person.

#### 8.3 Capabilities are compiled

Each capability is its own module; a warden that does not need one is built without it. Not gated,
not configured — absent. A runtime check falls to a bug in the check; absent code falls to nothing.

Only the **doer** is removable. Recipes and checks live in skein, always compiled, never privileged —
they are needed precisely when the doer is absent.

**Doers and two reporters, and only the doers are removable.** The doers are `create`, `destroy`,
`publish` and `unpublish` — one Cargo feature each — and the default build ships every one
(`warden/Cargo.toml` and the warden's capability module, as it then was). `publish` came last (SKEIN-1130), and it is a
doer like the others: nothing runs until the person types the operation id at the warden's
terminal. Written as a shape rather than a total for §13's
reason. The total had already been unified once — `48d2f7c1`, *"one warden count, everywhere"*,
2026-08-20 — and nine days later `6256aba7` added `unpublish` and made every copy of it wrong at the
same instant. No gate catches that: `tools/prose-check.py` fails on a symbol the code does not have,
and every symbol here is real; it is the number that rotted (SKEIN-607).

The other two are neither privileged nor optional, so they are **never compilable-out**:

- **the audit sink** (§5): skein's own approval decisions append to the host-side log, because skein
  cannot audit itself.
- **fleet observation**: `fleet_exists` today is `sbx ls`, which is **host-only** — so in-fleet skein
  cannot run the check that gates its own first run. That check becomes a `Source: http` call to the
  warden. It reads; it decides nothing; §8.5's one-outstanding-request rule does not apply to it.

This is the exception to §12.10, and it is stated rather than left implicit: a capability that
*performs* something may be left unbuilt; one that only *reports* may not, or the design loses the
ability to see and to account for itself. An earlier draft shipped only `create` — but
resize is destroy + create (§7.3), so a create-only warden cannot resize, which is the commonest
lifecycle operation after create, and cannot retire a tombstone (§2.6). Making `destroy` optional
made `resize` optional by accident.

What compile-time removal is *for* here is a warden built for a machine that should never destroy a
fleet — a shared or long-lived host. That is a deliberate choice someone makes, not the default.

The capability set is derived from what is linked, not read from config. But skein must not extend
*trust* on the strength of an advertised list — a malicious endpoint advertises whatever makes skein
offer a button. Advertisement decides what skein *offers*; it never decides what skein *believes*.

#### 8.5 Flooding

A compromised skein controls *what* is proposed and *when*. Every individual operation is confirmed
by a person, so the attack that survives is **volume**: enough prompts that somebody approves the
wrong one, or so many that the real one is buried. One outstanding request at a time, a rate limit,
and the timeout §11.5 already names.

**A second request is refused and told which operation is in front of the person** — not queued and
not dropped. Queueing is the flood with extra steps; dropping silently leaves a caller unable to tell
"busy" from "lost", which is the ambiguity §8.2 exists to remove. The slot is a guard that releases
on every path out, a panic included: forgetting one turns "one at a time" into "one, ever", and it
would look like a warden that had simply stopped answering.

**The rate limit counts arrivals, not approvals.** A flood of *refused* proposals is the attack, so
counting only the ones that got through would count nothing while it was happening.

**The reading endpoints are exempt, and this is the part worth getting right.** Fleet observation is
the check that gates skein's own first run (§8.3). Rate-limiting it into unavailability would let a
flood achieve by refusal what it could not achieve by approval — skein unable to start at all. The
audit sink is exempt for the mirror reason: the account of what just happened has to survive the
thing it is accounting for.

**The timeout is the approval surface's, not the doorway's**, and it is not built. A prompt nobody
answers holds the one outstanding slot for ever, which is the same denial by another route; the seat
lock in the console approver is where it belongs.

#### 8.6 Where it listens, and what it is spoken to in

Left open by every earlier draft; decided here, and both halves have a reason rather than a
preference.

**Loopback, and the host's own address on each Docker bridge. Never `0.0.0.0`.** The owner decided
that when the move made it live; §9.5 R5 records the decision and `warden::serve::bind` implements it.

**The paragraph this replaces was wrong, and the way it was wrong is the point.** It said: a box
reaches the host through the gateway address rather than through `127.0.0.1`, so a loopback listener
answers host processes and nothing inside the sandbox — therefore bind narrow and let step 4 open it
deliberately. The first half is true of a **Linux** host and false of **Docker Desktop**, which
proxies the gateway address from the host side, so the connection arrives at the host's own loopback.
Measured, from inside the fleet sandbox against a warden bound to `Ipv4Addr::LOCALHOST` on a macOS
host: `host.docker.internal` resolves to `169.254.1.1`, port 7879 answers, and what it answers is
this warden's own 401. The barrier the sentence described was never there on the machine skein was
being moved onto — and it had been copied into `warden/src/serve.rs`, `src/health.rs` and the
Sources list before anybody opened a socket to check. §1's rule is *derive, do not assert*, and a
claim about what a kernel does is exactly the kind that reproduces or drifts.

**So why widen at all.** Because the claim is right where it was always right. On a Linux host the
gateway is a real bridge address, a loopback listener genuinely answers nothing inside the sandbox,
and fleet create and destroy would have no path at all. Binding the bridge gives that host what
Docker Desktop hands this one for free, and the derivation finds nothing on a host that has no
bridge — so one implementation is correct on both.

**Why not `0.0.0.0`.** It is one line, it works everywhere, and it puts port 7879 on whatever network
the laptop is attached to, with the shared secret as the only thing between a café and `sbx rm -f`.
The bridge is reachable from the sandbox and from nowhere else. The exposure §9.4 names — "reach to
the warden over the gateway, indistinguishable from skein by address or uid" — is the one this
deliberately accepts, and R5's secret is what pays for it: it is checked before anything is routed,
so reaching the port and being skein are different things.

**And the bridge is found rather than guessed.** `/proc/net/route` says which subnets belong to an
interface named `docker0` or `br-*`; `/proc/net/fib_trie` says which addresses are the host's own;
the answer is the intersection. The shortcut — "the bridge is the `.1` of its subnet" — is true of
every Docker install anybody has seen and is still a guess. A subnet rule instead of a name rule
would be worse than a guess: `172.16.0.0/12` is a range a corporate VPN hands out too, so the bind
would widen onto somebody's office network the day their VPN changed, which is the outcome choosing
the bridge over `0.0.0.0` exists to avoid.

**And the secret now exists** (`warden/src/secret.rs`, §9.5 R5). It is checked before anything is
routed, so the two reporting endpoints are not readable by whoever can open the port and §8.5's
doorway cannot be spent by a caller who was never going to be approved. It proves possession of a
file and nothing more — **a doer still runs because a person at the host said so** (§8.1), and the
narrow bind still stands beside it. What it buys is that the bind can widen at 4c without the
exposure above arriving with it. A warden that cannot read its own copy refuses everything and says
so, because the alternative is "no secret" quietly meaning "no checking" — a failure that would
arrive by a file being deleted rather than by anybody deciding anything.

**A hand-written HTTP subset, and this is the one place that trade is made.** skein's rule is
"compose, don't reinvent — standard wheels only", and it is right for skein. The warden is the
exception because of what it is *for*: it exists to be the thing a compromised skein has to get past,
so its dependency list is part of its argument, and `axum` would bring tokio, hyper, tower and their
tree into the one process on the host that runs privileged commands. What is needed is one method,
one path, a `Content-Length` body under a cap, from one client, on an address only a sandbox on this
machine can reach.

The subset is strict, and each restriction removes a class of bug rather than a feature: **one
request per connection** (no keep-alive, no pipelining — which makes request smuggling impossible by
construction rather than by two length rules agreeing), **`Content-Length` only** (`Transfer-Encoding`
refused outright), **a duplicate `Content-Length` refused** rather than first-or-last winning, and
caps on the request line, the headers and the body, all read through a bounded reader.

**A doer that was not built answers 404, not 403.** "This warden cannot" and "this warden will not"
are different facts, and a client told the wrong one retries the wrong thing.

**`state` and `ok` are two fields on every reply**, because they are two questions: `state` is what
the *warden* did — ran it, answered from the record, cannot say — and `ok` is what the *operation*
did. Collapsing them makes a replayed failure indistinguishable from a fresh one, which is the whole
of §8.2 lost in a rendering decision.

5. **The warden authenticates with a secret under the cover of requirement 2.** A mount cover hides
   it regardless of uid; cross-userns `/proc` access is already denied, so a box cannot lift it out of
   skein's memory either.

   "Under the cover" holds by construction, not by coincidence of defaults: both ends derive the
   secret's home from the volume root — `{$SKEIN_HOME | ~/.skein}/warden` (`warden/src/lib.rs`
   `home()`, `src/warden_client.rs` `secret()`) — the same root the cover is derived over, so R5
   is established for every volume location, not only `~/.skein`. A secret found at the old fixed
   default is **moved** to the derived home by the warden at start — moved rather than re-minted,
   so the existing pairing survives and nothing secret-shaped stays at an uncovered path — and it
   is instance-scoped on the volume: a migration drops it and the warden re-mints
   (`src/volume.rs` `INSTANCE_SCOPED`). `$SKEIN_WARDEN_HOME` still overrides both ends, for tests
   and development, and setting it is the operator explicitly stepping outside the cover.

   **And this is what the secret bought, now that it has been spent.** The bind was narrow because
   the secret did not exist; §8.6 promised the move would open it deliberately. The move landed, so
   here is the decision, made by the owner rather than derived: **the warden binds loopback and the
   host's own address on each Docker bridge, and never `0.0.0.0`.** The bridge is reachable from a
   sandbox on this machine and from nowhere else, where `0.0.0.0` would put fleet destroy on
   whatever network the laptop is attached to with the secret as the only control. §8.6 carries the
   mechanism, the measurement that corrected its old reasoning, and why the bridge is derived from
   two kernel tables rather than guessed from a subnet.

   Two residuals, named rather than left implied. The **workshop box can read the secret** — the
   launcher exempts it from the cover (`grep -n 'SKEIN_BOX_PRIVILEGED' src/box-session.sh` — the two
   `!= "1"` guards are the cover and the credential tmpfs), which is what makes it a workshop —
   so a workshop box can authenticate as skein. That is a property of the exemption, not of the
   bind, and it was true before the widening. And a box can now **open the port** on a Linux host
   where it previously could not, which is the §9.4 exposure this spends: reaching the port and
   being skein are different things, and only the second one gets past `warden/src/secret.rs`.
6. **The audit log is written by the warden, on the host, on a path no box's mount view includes.**
   "Append-only" is unenforceable on a path a uid-1000 box can reach — there is no `chattr +a`
   without `CAP_LINUX_IMMUTABLE`.

   **So the warden's home splits, and the two halves want opposite things** (SKEIN-218). R5 puts the
   secret under the cover, which means following the volume root; delivery §3 4c mounts that volume
   *into* the fleet, where skein runs. The record therefore lives beside the volume rather than on
   it: `warden/src/lib.rs` `audit_home()` derives `$SKEIN_WARDEN_AUDIT | ~/.skein-warden` — a
   sibling of the volume, so it stays outside wherever the volume is pointed — and a log or an
   outcome left under the volume by an earlier warden is **moved out** at start
   (`warden/src/audit.rs` `adopt_left_behind`). The outcomes travel with the log rather than the
   secret, and not only for tidiness: an outcome the audited thing can write is an answer the warden
   would then serve as its own. `$SKEIN_WARDEN_HOME` still keeps both halves in one directory, since
   that override is a test or a development run saying where everything goes.

   **The sink existed and nothing reported into it**, which is the same as not having one with the
   reassurance of the code being present. skein now reports the acts it takes *without* asking the
   warden to take them — **a box destroyed, a push credential granted or withdrawn, a box handed to
   another agent** — after the fact and carrying the outcome, because "it was destroyed" can be
   checked against a box that is gone and "it is about to be" can be checked against nothing.

   What is deliberately **not** logged, so an empty stretch is not read as silence: the fleet
   lifecycle, which the warden records itself because it runs it; a token *rotation*, which happens
   on a cadence and would be a line an hour per box; and starting or stopping a box, which is
   reversible and visible on the board. And the cost of reporting after: a crash between the act and
   the entry leaves no line, which is why the acts chosen are ones whose result is visible elsewhere.

   It cannot fail what it records — nothing is returned, the failure goes to stderr, and the
   timeouts are its own rather than a doer's, since an audit sink that could hold a box destroy open
   for half an hour would be a reason to stop auditing.

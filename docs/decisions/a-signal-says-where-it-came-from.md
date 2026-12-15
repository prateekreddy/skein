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

**Enforced at.** The tests beside `signals::fuse_status`; the cost declarations in `src/signal.rs`
and their tests; `tests/board_cost.rs`, which counts the forks of a board tick; and
`tools/source-check.py` for the sources.

## History

Moved here from `docs/architecture.md` on 2026-12-15. It is §2.2, §10 and §10.1 as that document had
them at `1de8092f`. Section numbers in it are that document's numbers at that commit, which
`git show 1de8092f:docs/architecture.md` reads in full. Where the text and today's code disagree,
the code and the current `docs/architecture.md` are right. How the screen is read is
`docs/inventory.md` §9.1.

#### 2.2 Signal — what can be observed

Every signal declares six things. The declaration is part of its definition, not documentation:

| | |
|---|---|
| **subject** | what it is about — a **box, a module, a pull request, the fleet, or the machine**. **Keyed by subject, never by observer.** |
| **kind** | `level` or `edge` |
| **source** | which Source produced it (§2.3) |
| **observed_at** | freshness is never implicit |
| **cost** | in which budget, and how much (§10) |
| **cadence** | interval, staleness threshold, and the Gate contract below |

**Level** signals are re-readable and self-healing. Missing one observation costs nothing.
**Edge** signals are events and are **lossy** — a hook that never fired, a process that died before
writing.

> **An edge-triggered latch with incomplete edge coverage cannot recover. A state nobody clears is
> shown forever.**

Therefore: **no displayed state may rest on an edge alone *without saying so*.**

The absolute form was wrong and the shipped code is right. `fuse_status` has four rules and three
display an edge with no level behind it: no level observation at all, an unrecognised screen, and a
newer edge carrying an outcome. Each is correct — showing nothing would be worse, and the third is
the fresher observation winning. What makes it honest is **provenance, rendered**: `hooks only`,
`screen lost`, `screen unread`. A runtime with no screen grammar runs on edges by design, and the
display says so. The law is about disclosure, not grounding.

The third case had no disclosure at all until it was given one, and its absence is instructive: the
other two are visible *because the observer is broken*, so the screen-health flag names them for
free. A newer edge wins with the observer perfectly healthy — the flag is empty precisely because
the screen is being read — so the row showed an edge-derived state and said nothing anywhere.
`fuse_status` returns a provenance of its own now (`StatusFrom::EdgeAheadOfScreen`) and the row
carries an `unconfirmed` caveat, which clears when the next sample confirms or corrects it. It is
not a fault: showing the event at once is the whole point of the rule. It is a state nothing had
yet seen.

And the keying rule is its
own bug: turn state keyed by box but written by session let any helper process overwrite the agent's
state, producing seventeen spurious `ended` events in 114 seconds.

**The machine is a fifth subject, and it is not "fleet" stretched.** "What fleets are on this machine"
is a question somebody running more than one asks, and it cannot be about *a* fleet: the answer
includes fleets this skein does not own and could not reach. The other four are all things skein
manages; this one is the ground they stand on. Nothing on the board carries it — a machine's other
fleets are not the board's business, which is why the sandbox listing left the tick — and it is named
because a subject a signal can have and the type cannot express is one that arrives as an
unclassified call.

The subject being open is what lets one mechanism carry things that otherwise need bespoke features:
a module's standing note and a diff's contract signals are signals *about a module*, and a review
request is a signal *about a pull request*. Assuming the subject was always a box is what made those
look like separate machinery.

**`source` is how a fact was reached, not which copy of it was read.** A signal reached by `enter`
and one reached by `socket` are both *the box*; a value read from the host's clone is reached by
`file` like any store file. `Answer` carries `reach` for §2.3's Source, and a fallback to another
copy says so in its `note` ("read from the host clone — this box isn't running"). It once carried a
`vantage` enum for which copy as well; nothing in `/next` read it, and it was cut (SKEIN-1804).

**`sbx exec` is not a Source, and §2.3 is not short one.** The question was real: three of the
board's signals were reached by `sbx exec <sandbox>`, which reaches the *sandbox* and not a box, and
§2.3 names nothing for that. Rule 2 says a thing that cannot be composed from the primitives means
the primitive set is wrong — so it had to be settled rather than assumed. It is settled by §13a,
which already puts "every `sbx exec` path" and "sandbox listing as the truth about boxes" on the
delete list and says they survive only until skein moves into the fleet. `sbx exec` is the
**transport** around a reach. What a signal declares is what the script inside it touches, which is
the same answer before and after the move: the liveness sweep is `file` and `socket` today, and
`file` and `socket` when the shell is gone.

The one signal that names no Source is the sandbox listing, and it is the one §13a deletes — nothing
in §2.3 reaches a sandbox *manager*, and §8.3 has already decided what replaces it (a `Source: http`
call to the warden). It is not on the board, and a test requires every signal that *is* to name one.

**A signal declares Sources, plural.** The liveness sweep reads `/proc` for every anchored box and
falls back to each undecided box's socket, so which one answered is per box and per tick. This
section says "which Source produced it", singular — which is right for an *observation* and wrong for
a *declaration*. The one that answered belongs beside `observed_at`; the set a signal may use belongs
in its definition.

**A signal's value is five-valued, not two**: `value | none | stale | unreadable | unsupported`.
"Could not observe" is not "observed absent", and collapsing them is what drives spurious action.
`none` — no observer was ever started, so reattach — is not `stale`, which is observations having
stopped; the shipped code distinguishes them and an earlier draft of this document did not.

**Fusion, defined** — because §13 mandates a scenario matrix for it and an earlier draft never said
what it was. Given a level observation `(screen, t_level)` and an edge `(status, t_edge)`:

1. no level observation → the edge
2. level is `Unknown` → the edge
3. `t_edge > t_level + 1` **and** the edge is an *outcome* (blocked, needs-input, needs-decision,
   error, ended, done, waiting) → the edge; the fresher observation wins. The `+1` is a deliberate
   one-second tie-break, not a `>`.
4. level is `Dead` **and** the edge is `done` → `done` — a human-set outcome a screen cannot
   contradict. The edge wins here *without* being newer, which is why this is its own rule.
5. otherwise → the level, mapped to a displayed state

Rule 3's outcome list is load-bearing: a *progress* edge must never override a level, or a stale hook
re-latches the bug this primitive exists to prevent.

**Above fusion, the engine's own word, while it is still speaking.** A Claude box running skein's
mod writes the state its engine is in, entered on the event itself (a permission a person must
answer, a question opened, a turn's end and why), with a heartbeat. While the heartbeat is fresh
that state is shown, with provenance `engine`, and fusion is not consulted; past it, or with no
such signal, fusion decides as above. It is not an edge in fusion's sense: the heartbeat makes it
re-readable and self-healing, which is what a level is, and a session that dies is seen to stop.
Its six things are declared on `signals::EngineSignal` (SKEIN-1360).

**Where the disclosure law is currently violated, and it is rule 3.** Provenance is a *separate*
function from fusion — it reports `hooks only`, `screen lost`, `screen unread` on its own conditions.
Rules 1, 2 and 4 land on one of those, so they disclose. **Rule 3 does not**: the screen is fresh and
readable, provenance returns empty, the badge renders nothing, and the board shows a state derived
solely from an edge while saying so nowhere. An earlier revision cited provenance as the reason the
relaxed law was safe; that is true of three rules and false of the one it leaned on. **Rule 3 needs a
provenance value of its own** — the law is right, and the code does not yet meet it here.

**The Gate contract.** Every signal's observation is mediated by a gate that provides: single-flight
(concurrent askers share one observation), serve-stale-refresh-behind (the last good value is
returned immediately while a refresh runs), exponential backoff on failure, a sticky last-good value
so a wedged source does not blank the board, and **`invalidate`** — the one property that couples
acting to observing. Without it the board serves the pre-Act value and "an Act emits an edge" is not
enough; resize already depends on it. This exists today in `util.rs` and is load-bearing
— check-then-act previously gave every browser tab its own subprocess every tick, and a board refresh
walked four gates in series and took 31 seconds. Cadence without a gate is not a cadence.

### 10. Budgets

**skein must never be expensive enough to disturb development on the machine it runs on.** Measured,
not asserted: the in-box observer costs 0.11% of a core.

Cost is **not one number**. Five budgets, each with its own unit and its own enforcement:

| budget | unit | note |
|---|---|---|
| CPU | core-fraction | the observer's; the host side is already zero |
| wall-clock | ms per board refresh | gates, single-flight, backoff |
| GitHub | API units | 403 with a reset time, not a slowdown |
| model | dollars | AI summaries, narrate, the resume safety gate |
| volume I/O | writes/s | mounted writes are expensive; the observer shapes its writes for this |
| delivery | boxes × transitions × clients | the event stream — §10.1 |

**The board tick, measured.** `src/signal.rs` declares what each of the board's eleven signals
spends, and `tests/board_cost.rs` runs a tick under a `PATH` of counting wrappers and compares the
tally with the sum. A twelve-box fleet forks **two** processes on a cold tick — one `du` over the
fleet root, one liveness sweep — and **the same two at fifty boxes**, because each answers for the
whole fleet in one call. Warm, inside every gate's window, it forks **nothing**.

It was three. `sbx ls` rode on every tick as the source of record for which boxes exist, which was
true in the per-VM model and false in this one: **a box is not a sandbox**, and `sbx ls` has never
heard of one. The placement records answer that question for nothing, so the listing became what it
is actually good for — *what sandboxes are on this machine*, another skein fleet beside this one
included — and that was a question somebody asked: `machine::sandboxes` and
`GET /api/machine/sandboxes` answered it for the old page's `foreign:` filter, and went with that
page (SKEIN-1735). Neither the name nor the subject was the one this started with. The rows were kept alive as
`BoxView`s at first, so that the filter did not silently return nothing, and that is the **foreign
sandbox display** `docs/parity.md` §7 removes: a sandbox is reported as a sandbox now — a name, a
run state, and whether it is a skein fleet — because a box with an empty branch and no signals read
as a fleet full of broken ones.

The count found one thing, which is what counting is for. **The branch fallback forked per box and
had no gate**: when the registry, the launch spec and the repo all failed to name a box's branch,
`git rev-parse` was asked per row, every tick, per open tab — twelve boxes measured at twelve forks
on a *warm* tick. It was the only per-box fork on the board and invisible until the costs had to be
written down. `HEAD` is a symref in a text file, so the fork was never buying anything; it is a file
read now, and the same measurement reports zero. **No signal on the board is both ungated and
forking**, and `signal.rs` asserts that quadrant stays empty.

A cost declares its **basis** — the file and line, or the measurement — and one with an empty basis
fails a test. That is the "measured, not asserted" line above, made into something that can fail.

Correcting the first draft: in-fleet mode does **not** make observation cheaper, because host cost was
already zero by design. What it does is put skein's web server, SSE fan-out, git operations and
GitHub polling **inside the fleet's memory reservation** — the reservation whose summing is the entire
reason the one-VM design exists. Every byte skein takes is a byte a box cannot have. That is the real
cost and nobody had costed it.

#### 10.1 Delivery, and what the design owes it

The event stream today re-sends the whole fleet every two seconds: no deltas, no bounded channel, no
lag counter, no connection cap, and a missed-tick policy that bursts at a drained slow client. The
diagnosis is easy and an earlier draft stopped there. The design:

- **one producer, fanned out.** ~~Today there is no broadcast channel at all~~ — **done**: every SSE
  client used to run the fleet snapshot on the blocking pool every two seconds, so five tabs were
  five snapshots a tick. A gate could not have fixed it; the work was per client by construction.
  One producer now, **started by the first client and stopped when the last one leaves**, so a server
  nobody is watching does no work at all — a property the old shape could not have, because there was
  nobody to notice.
- **transitions, not snapshots.** Done: a full snapshot on connect, and after that only what moved.
  `gone` is its own list rather than an absence, because "not in this update" and "no longer there"
  are different facts and conflating them means re-sending everything to express one. A tick where
  nothing moved sends **nothing** — which is what lets "nothing needs you" be a state rather than an
  absence. The comparison is over the serialised form, because a hand-written one stops noticing the
  newest field silently, and in the direction of showing a stale row.

  **Except the fields derived from the clock**, and the first version left them in: a box's `age`
  moves every second whether or not anything happened to it, so every box changed on every tick and
  transitions cost exactly what snapshots did, plus the machinery. It surfaced as a test that hung,
  because the stream never stopped sending. *Changed* has to mean something happened, not that time
  passed.

  The cost was a displayed age that froze between real changes, and **the client ages its own rows**
  now: the server sends `age_secs` — the age at the moment of the observation — and the client knows
  when it received it, so the age is the sum, recomputed on a timer that costs no traffic at all. One
  formatter, in the language the person reads it in, tested in node. A row whose update did not
  mention it keeps the moment it was last seen, which is what makes its age keep advancing rather
  than resetting every tick.

  The periodic full snapshot survives for a different reason and is far rarer: a client whose applied
  deltas have drifted has no way to notice on its own, and a quiet fleet gives it nothing to correct
  against.
- **a bounded per-client channel with a lag counter.** Done: the client is told how many ticks it
  missed and re-syncs from a snapshot. A hole is worse than a gap you can see — the board would look
  current and be wrong.
- **a connection cap**, as the PTY path already has. Done, and **it is post-auth**, like the PTY one.
  That bounds authenticated clients and says nothing about the connections before them — which is
  stated here rather than implied, because a cap that looks like it covers that is worse than one
  that admits it does not. The pre-auth half is a **different mechanism in a different place**, not
  a bigger number here: it is at the accept loop, it evicts rather than refuses, and §9.4 is where
  it and its remaining hole are written down.

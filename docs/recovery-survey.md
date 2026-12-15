# Where skein tells a person something went wrong — and whether they can get out

A survey, not a fix. SKEIN-752 set the standard it measures against:

- leaving a person with no way to recover is the worst thing a surface can do;
- so a surface must at least tell them what they are supposed to do;
- and once they have done it, skein should detect that and recover without being asked.

Three requirements, in the order they get missed:

1. **Say what happened.** Largely done here, and the reason this document is mostly about the
   other two.
2. **Say what to do about it.** Often missing.
3. **Notice when they have done it, and recover unasked.** Almost never done.

**"Try again" is the fallback, not the mechanism.** A surface must either *be watching for
something specific and say what*, or *not be watching and offer a control*. A spinner that waits
for nothing is worse than a button.

**A path that cannot say what to do next is a defect in that path, not a constraint to design
around.** Nothing below is marked "no next step possible" as an acceptable state; where a path has
none, that is the finding. One row was the written-down exception, and said why: §7's Write token
row for a repo on another host (SKEIN-812), which went with the old page (see §7).

---

## Summary

**244 rows**, drawn from **465 candidate sites** enumerated by the twelve commands in
[§0](#0-how-this-was-enumerated). Rows are fewer than candidates because identical strings are
collapsed into one row (the eighteen `invalid box name` returns are one row), and because the
candidate sets deliberately over-collect — an enumeration that only catches what is already known
to be a message catches nothing new. Of those rows:

**A row used to name every site, and that is what the `where` column stopped doing** (SKEIN-876).
It named the extra ones as relative addresses — `` `src/fleet/stop.rs:357` (+ `:8958`, `:8964`) `` —
which carry no path, so no citation reader ever saw one, the ledger could hold no anchor for one and
`--relocate` had never moved one. 101 of the column's 345 addresses were in that form: numbers only
a person re-reading the row could check, and of the 77 of them SKEIN-876 measured against the
commit that wrote this document, 66 were already naming the wrong line. The column carries 310
addresses now and every one of them is a `path:line` the gate reads.

**What replaced the lists is the command that enumerates the family**, which is
[§0](#0-how-this-was-enumerated)'s own habit and cannot be stale between two readings; a row still
names the sites whose words it quotes, because those are the addresses the gate can compare with the
row. Doing it turned up **31 addresses in this column that named a line holding no message of their
row's family** — eight of them caught by the gate itself once the site-cell reader stopped being
blinded (see the `where` row of [the rubric](#the-rubric)), three found by reading, and twenty in
the hand-typed lists. The three family rows were wrong in both directions: `invalid box name` named
thirteen addresses for eighteen sites and eight of the thirteen held no message at all, `no such
repo` said seven and is thirteen, and `usage: skein` said eight subcommands and is nine.

| verdict | rows | what it means |
|---|---:|---|
| **C** — conforms | 58 | says what to do, and either the condition is already watched or there is genuinely nothing to watch because the person's own next keystroke is the recovery |
| **W** — says what to do; watchable, not watched | 42 | requirement 2 met, requirement 3 open. A named, cheap condition exists and nothing polls it |
| **N** — names no next step | 130 | the finding. States a failure and stops |
| **U** — says what to do, and it cannot be watched | 12 | the act is off this machine, or it is a person's deliberate "no" |

**The counts in this table are the survey as measured on 2026-09-09.** SKEIN-752's fixes of
2026-12 turned five of its **N** rows into **C** or **W** (two runtime rows in §4, three App rows
in §10) and added the rows [§12](#12-rows-the-survey-lacked-as-skein-752s-fixes-found-them-2026-12)
lists, for the families the enumeration's globs never reached: adding, moving and giving a repo an
identity, and starting a box. Their second pass turned twelve more: three in §6 (the server's box
name, repo and runtime refusals), two in §8 (the older cover and the fleet-scope badge), three in §9
(the uncapped box, the stale launcher, the missing HOME) and four in §10 (the tracker's gateway,
the box wired up while stopped, and the unreadable repo and connection lists, which every caller
already wrapped in a step), and split §10's Files row in two. A third pass took §2, §3, §4 and §11
and turned twenty-seven: five `unknown`s, eight of `skein doctor`'s own lines, three of the CLI's
and eleven of the warden's. Where no step exists it says so — no cgroup delegation is the sandbox's
answer, which no setting changes — rather than inventing one. What those four sections still mark
**N** is eight rows: six nobody can be shown (a test fixture, two kept tripwires and three arms
already deleted), and two the warden forwards from `sbx` or aims at a skein developer. A fourth
pass took §8 and §10 and turned seven: the board's state word and the reason under it, the dialog
a box is held by, the hook and memory-ceiling tokens (read where they reach a person, on the health
checks), and the mirror's two refusals. It dequeued ten more as **X**: four board tokens the /next
page draws nowhere, and six §10 sites whose words are gone from the tree or that no page can reach.
What those two sections still mark **N** is **X** alone.

A fifth pass took §5 and §6. In §5 it turned six: `pump_pty`'s four to **C**, re-read against the
/next page, where a box terminal tries again by itself and then offers Try again, and the login
modal's copy, which named a Try again its terminal does not have, now says to start the sign-in
again; the post-login tail that falls over, which now says the heal tick hands the login on; and
`ensure_box_session`'s bare error to **W**, since it now says to open the terminal again but
nothing watches for the session. In §6 it turned six to **C** — five of the server's startup
failures, which now end on restarting the server that runs them again, and a refused inherited
socket, which now states the convention — and dequeued three as **X**: the two `ssh_key` lines,
gone with the setting, and the cross-origin refusals, which a browser never shows (since shown, and **C**: SKEIN-1822). One **N** is
left in §6, the 500s of a panicking task, whose reach is still **?**.

A sixth pass took §9 and §11. In §9 it turned fourteen: thirteen to **C** — `skein save`'s four
(a name with no checkout, nothing on disk, a bad name, a room it could not measure), a directory it
could not list, which now carries its step inside the error so every wrapping caller inherits it, the
destroy refusal's failed census and the unplaced checkouts under it, which now say `skein save`
does not need the count, `skein login` left early, the door, dockerd's config and the fleet kit,
each now naming what writes it again, the four short-of-something lines of a box start, and the four
login-sync lines, which skein retries by itself once a minute or at the next box start — and the
uncovered box to **W**, since it now names re-registering the repo and the restart but nothing
watches for either. It dequeued two as **X**: `creating fleet sandbox`, behind a route no page or
verb posted to (the route and the line were deleted by SKEIN-1826), and the SSH host-key line, gone
with SSH. In §11 the two `sbx` failures are **U**,
re-read as what they are: a person sees them inside skein's prompt, beside the command to run by
hand. The developer-facing argv refusals are **X**, now that skein's own builders are shown always to
produce the shape. What §9 and §11 still mark **N** is **X** alone.

A seventh pass (SKEIN-1827) took every **W** row, the third requirement's whole queue: 62 of them,
listed by script rather than from memory, and 58 re-read against the tree on 2026-12-14 and marked
in their `watchable?` cells. Fifty-three are **C** now. Nine are **C, watched**, and seven of
those were watched already and only measured as not: the terminal's slot and its missing box
(`wait-pty`, `wait-box`, the box in two rows), the board's event stream, which says "reconnecting"
and opens again by itself, the uncovered box, which the board marks for its Restart once its
repository is registered again, the App's missing key, an Inbox row the health poll clears, and an
App key that will not sign, which the server's twenty-minute tick mints past. Two the pass made
watched: Wire up, held back for a stopped box, is now offered on the board read that shows it
running, and a token withdrawal that could not finish says, truly, that the next refresh finishes
it. Thirty-four are **C** on the keystroke arm, a command or a press refused with nothing left
waiting, and four on the control arm, a pane that is not watching and keeps its control beside the
reason. Six are **C** with no condition left to watch: a sandbox's HOME and the server-start door
check, which nothing can change within the life that reads them, the App id, which every caller
reads afresh, and three warden lines that report rather than wait. Three rows were of code already
gone, found by looking for it — the doctor's model line and per-box resume's two refusals
(SKEIN-1735) — and their reach is **X** now. Two stay **W** for other lanes of the same item: the
missing checkout, whose cockpit half is `session_not_restored`'s, and the fleet create's warden
refusal, whose route is being cut. The four the pass did not touch are `session_not_restored`
itself, another lane's, and three rows already **X**. What it left for a decision rather than
building: provisioning again unasked, minting the warden's secret on a later request, and an
upload that resumes by itself once there is room.

Two further rows carry no verdict. The Write token row (§7, SKEIN-812, dropped with the old page) is the one documented
exception to SKEIN-752, added after the 2026-09-09 measurement; and `src/fleet/disk.rs:460` is a
well-written refusal that `src/health/disk.rs:189` swallows, so nobody ever reads it.

**Requirement 1 is met almost everywhere and requirement 3 almost nowhere.** 100 rows say what to
do; 42 of those name a condition skein could watch and does not, and only a handful of the
remaining 58 are watched because somebody built the watching — the health poll, `revStaleTimer`,
the accept-loop retry, and the fleet-create lease.

**The fourth verdict, `W`, is this survey's and not SKEIN-752's**, and it is the whole shape of the gap.
SKEIN-752 offers *conforms* / *names no next step* / *says what to do but cannot be watched*.
Collapsing `W` into *conforms* would hide requirement 3 entirely — 42 surfaces name a step and then
sit there — and collapsing it into *cannot be watched* would be false, because in every one of the
42 the condition is named in the row and is a poll skein already knows how to write.

### And whether anybody can get there (SKEIN-767)

**Every count above is about the wording of a message, and none of it asked whether a person can be
shown one.** The `reach` column added later answers that, one row at a time, and the whole method is
in [§0a](#0a-whether-anybody-can-get-there--the-reach-column).

| reach | rows | |
|---|---:|---|
| **R** — a person can be shown this | 223 | with the concrete trigger in the cell |
| **X** — they cannot | 17 | with the file:line that forecloses it |
| **?** — not established | 4 | with what would settle it |

Against the verdicts above:

| | C | W | N | U | — |
|---|---:|---:|---:|---:|---:|
| **R** | 58 | 39 | 114 | 11 | 1 |
| **X** | 0 | 3 | 12 | 1 | 1 |
| **?** | 0 | 0 | 4 | 0 | 0 |

**Twelve of the 130 `N` rows are unreachable**, and those twelve are the ones worth acting on first
— by taking them off SKEIN-752's queue. A wording fix to a branch nobody can take is effort spent on
text no user will see, and the assertion it comes with is a test that cannot fail, which
`CONTRIBUTING.md` names as worse than no test. Twelve rows is more sites than it sounds: row
`src/fleet.rs:2059` alone stands for six, and every one of them has now been deleted rather than
reworded (SKEIN-756).

**All seventeen `X` rows are now off that queue** (SKEIN-777), each one's `reach` cell saying so in
its own words, and the twelve `N` ones are the point of the exercise. What the dequeue cost in code
is in [§0b](#0b-what-the-dequeue-did-to-the-code-skein-777) — two messages deleted, four already
gone before it looked, and eleven kept, each with a reason. **Nothing in the tables above moved**: they are
the 2026-09-09 measurement still, and §0a's script reproduces every figure in this section against
the document as it now stands.

**The four `?` rows are all one shape** — a handler's `JoinError` arm, reached only if a
`spawn_blocking` closure panics. Settling them means finding a panic in those call trees or proving
there is none, and neither was done here.

### The three worst offenders

**Re-ranked against `reach`, and the old second entry is gone from the list entirely** — it was
`no fleet sandbox configured`, ranked second in the tree on its wording, and it is **X**. That is
what the column is for. What follows is the ranking as it stands after the pass; the original is
still readable in this document's history.

Ranked by reachability × severity — how easily an ordinary session lands here, times how stuck the
person is when it does.

**1. The terminal reconnect overlay waits for a click, over a sentence it hides.**
The old page's `board.js` painted *"session not connected / click to reconnect"* on any box terminal
whose socket drops with a code that is not `CLOSE_CHILD_ENDED`. There was no retry timer
when this was written: `reconnectSession` had four call sites, and every one of them was a person
acting — a restart, a tab click, the overlay itself, a file drop. **That is no longer true**
(re-read 2026-09-23, `grep -n 'reconnectSession('` over the old page's scripts printed its
definition and six calls: five in its `board.js`, one of them the recovery card's *Try again*, and
one in its `boot.js`) — and the fifth is not a person: `retryWaiting` reconnects every pane
waiting on a condition the moment the board tick or a `pty-freed` event says it cleared. Worse,
the six failure sentences in `terminal_session`, `login_session` and `pump_pty`
(`src/bin/skein-server.rs:4253`, `src/bin/skein-server.rs:4307`, `src/bin/skein-server.rs:4491`,
`src/bin/skein-server.rs:4501`, `src/bin/skein-server.rs:4512`, `src/bin/skein-server.rs:4521`) are
written to the socket and then the socket is *dropped without a close code* — so the browser reads 1006, decides
the connection went away, and lays the 82%-opaque card over the one line that said why. This is
SKEIN-702's defect, and it is the most reachable failure in the product: a server restart, a stopped
box or an exhausted PTY pool all land here.

**Fixed, after this survey was written — see the note in [§5](#5-the-websocket-refusals--terminal_session-login_session-pump_pty).**
The rest of this document is left as it was measured; that section says what changed and what it
means for the two rows this paragraph names.

**2. A reachable message that is FALSE about why it is there** — a category this ranking did not
have, because a survey of wording cannot see it. `src/health/disk.rs:61` said *"no fleet sandbox is
configured, so there is no filesystem to measure"*. `fleet_resources()` had two ways to answer
`None`, and the blank-name one was already impossible (`load_config` repairs the name); SKEIN-756 has
now deleted that arm outright, so the only reason left is **the sandbox did not answer** — which the
honest sentence one function away, at `src/health/disk.rs:227`, already says. A person was sent to
Settings to fix a field that holds a name. SKEIN-770.

Worse than *names no next step*, because a step is given and it is the wrong one. It ranks here on
that alone rather than on how often it fires — the wording columns cannot express "this sentence is
untrue", and it is the one defect in this document that a reader could not have found by reading the
sentences.

**Fixed, after this survey was written**, and the row in [§2](#2-healthcheckunknown--the-fix-field-is-empty-by-construction)
carries what it says now. Two things were established before the words changed, and both belong
here because getting the first one wrong *was* the original defect:

- **Every remaining path to `None` was enumerated rather than assumed.** They all funnel through the
  one `?` on `measured()` (`src/fleet/resources.rs:250`), which is the `RESOURCE_GATE.get`, and the closure behind it answers `None` in
  exactly two ways: the measuring command did not run — could not be spawned, outlived its 20s
  deadline, or exited non-zero (`src/place/run.rs:142`, `src/place/run.rs:143`) — or it ran and printed nothing
  `parse_resources` could read (`src/fleet/resources.rs:360`). `Option` has no room to tell those apart, so
  the sentence says so rather than picking one. There is no third path: `unreachable_from_fleet`
  cannot refuse this address, because the sandbox in it and the one it is checked against are the
  same `fleet_sandbox()` call.
- **`None` also means nothing has arrived since the process started**, which the `disk_total == 0`
  row below cannot say. `Gate::invalidate` expires the clock and never the last good answer
  (`src/util.rs:1619`), so a fleet that has answered once never comes back here.

The new sentence carries a next step and a watchable condition, which no `HealthCheck::unknown` in
[§2](#2-healthcheckunknown--the-fix-field-is-empty-by-construction) had: it names
`df -Pm <fleet root>` — interpolated from `fleet_root()`, so it is the filesystem actually measured
and not a hard-coded `/boxes` — and says skein re-asks at most every 30 seconds and clears the row
itself, so nobody goes hunting for something to restart.
`health::tests::a_disk_that_could_not_be_measured_blames_the_sandbox_and_not_the_settings` asserts
both halves, and reaches this arm through `seam::doing_nothing`.

**Its near-twin is NOT a defect, and the difference is worth stating** (it was nearly filed as one
here). `src/volume.rs:607` refuses `skein move` with *"the fleet sandbox {sandbox} is up"* and never
checks whether anything is up — `fleet_exists(sandbox)` compares that name against `fleet_sandbox()`
and `sandbox` came from the same place, so it is true by construction and every `skein move` refuses.
That is the settled design, not an accident: SKEIN-574 made moving the volume an Operation skein
reports and never performs, the refusal renders the host recipe rather than a sentence about it, and
`src/volume.rs:558` says "the fleet is up, which is now always" in as many words. The message is
honest about the consequence; only its grammar reads as a condition.

**3. `skein doctor` reported the three things a box cannot start without, and did not say what to
do about any of them.** It printed *"{tool} missing in the sandbox — {why}"* for `bwrap`, `tmux`
and `git`, and *"no cgroup delegation — boxes run UNCAPPED, so one runaway build can kill every
other box"*. Both are diagnoses of a fleet that cannot work, printed by the command a person runs
precisely because nothing else is working, with no next line. `skein doctor` prints
`HealthCheck::unsatisfied`'s `fix` field wherever it has one (`src/bin/skein.rs:1885`) — these four
faults were the ones that bypassed that machinery by being hand-rolled `println!`s. **Fixed
(SKEIN-752, 2026-12):** `src/bin/skein.rs:1647` now names the `apt-get install` that puts the tool
there, and `src/bin/skein.rs:1756` says plainly that no setting changes it — the sandbox's answer,
as `docs/architecture.md` calls it — and names the probe that would have to succeed.

### Which to fix first

**Offender 1** — and specifically its second half, the missing close code on the six refusal paths
in `src/bin/skein-server.rs`. Reason: it is the only one of the three where skein *already wrote the
right sentence* and then destroyed it. `absent_box_reason` (`src/fleet/start.rs:1815`) is the best
recovery message in the tree — it names the exact command, and it named the command *not* to run
until SKEIN-1919 took that line out, since nothing on its path reaches sbx any more —
and a person reaching it through the cockpit sees "session not connected" instead. Fixing the
overlay's auto-retry is the larger win; fixing the close code is the one that turns work already
done into work a person can see, and it is decided already (SKEIN-702).

### One-line and egregious

Three, noted for a decision rather than fixed here:

- **Fixed (SKEIN-752, 2026-12).** `src/bin/skein.rs:2191` and `src/bin/skein.rs:2386` said
  *"unsupported runtime {x}"* while a third site in the same file printed the list. All of them, and
  the library's others, now say `runtime_refusal` (`src/runtime.rs:167`), list included, and so
  does the server's login websocket (`src/bin/skein-server/terminal.rs:762`), which said
  *"unsupported runtime"* and nothing else.
- **Fixed (SKEIN-752, 2026-12).** `src/bin/skein.rs:1194` printed *"{prog} not on PATH — {why}
  unavailable"* and stopped, while the health report answered the identical condition with
  *"install {name}, or start the server from a shell whose PATH has it"*. It reaches for the same
  step now. The health report's half of that sentence went with SKEIN-840, which starts the server
  on a fixed PATH no shell reaches: it says *"install {name} in a directory on the server's PATH:
  {path}"* (`src/health/report.rs:1015`).
- `src/bin/skein-server/boxes.rs:41` and sixteen sibling sites returned *"invalid box name"* with no
  grammar. `warden/src/serve.rs:676` answers the same class of input with the grammar spelled out.
  **Fixed (SKEIN-752, 2026-12):** the library's twenty-one sites and the server's seventeen now say
  `box_name_refusal` (`src/util.rs:1822`), the grammar and `skein ls`.

---

## 0. How this was enumerated

Twelve enumerations, each counted whole before anything was concluded from it. Run from the
repository root. Each comment gives what the line printed on 2026-12-14, then what it printed when
this survey was taken: at `e8ff1468` (2026-09-09), the commit that added this document, except the
`src/fleet/` loop, which was rewritten for the split and printed 37 at `d55a92b3` (2026-09-23). The
second number is the one everything below this block is derived from.

```sh
grep -rn 'HealthCheck::unsatisfied(' src/ --include='*.rs' | wc -l                    # 35, was 18
grep -rn 'HealthCheck::unknown('     src/ --include='*.rs' | wc -l                    # 16, was 20
grep -c  '{BAD}\|{WARN}'             src/bin/skein.rs                                 # 20, was 24
grep -c  'Err("\|Err(format!'        src/bin/skein.rs                                 # 25, was 21
cat src/bin/skein-server/*.rs | grep -c  'eprintln!'                                  # 59, was 22
cat src/bin/skein-server/*.rs | grep -cE '\(StatusCode::[A-Z_]+, "'                   # 18, was 32
git show e8ff1468:src/web/index.html | grep -cE 'toast\((`|")[^`"]*(fail|could not|couldn|not connected|refused|blocked|did not|went wrong)'   # historical: 32 at e8ff1468
cat src/web/next/*.js | grep -cE '(innerHTML|textContent) *= *[^;]*(could not|couldn|fail|error|not read|no session|blocked)'   # 7, was 14
grep -rcE 'Response::fault\(|Err\(format!' warden/src/*.rs | awk -F: '{s+=$2} END {print s}'   # 49, was 41
grep -cE 'error|failed|refus'        src/board.rs                                     # 36, was 7
grep -rnE 'Err\((format!\(|")'       src/*.rs | wc -l                                 # 163, was 200
for f in src/fleet/*.rs; do awk '/^#\[cfg\(test\)\]/{exit} /eprintln!/{c++} END{print c+0}' "$f"; done \
  | awk '{s+=$1} END{print s}'                                                         # 43, was 37
```

`src/bin/skein-server.rs` became the `src/bin/skein-server/` directory, so those two lines read
every file in it. `src/web/index.html` went at the swap (SKEIN-1734, `b440439a`). The cockpit that
replaced it has no `toast`, because it says these things through `notice()`, so the toast line is
historical and reads the old page out of `e8ff1468`. The `innerHTML`/`textContent` pattern still
matches in the new page's sources, `src/web/next/`, so that line reads them. This paragraph used
to say both lines ran against `53e4d198`, where they print 8 and 19.

**468 candidate sites, at `e8ff1468` (2026-09-09)** — the sum of the second numbers above, with the
`src/fleet/` loop's 37 from `d55a92b3`. Every figure in this paragraph and the next is from
`e8ff1468`, not today's tree. The 200 split 146 `format!` and 54 literal, and the two patterns are
disjoint. The `src/*.rs` glob is flat, so `src/bin/` is excluded from it automatically and counted
separately above; the `awk` bound on the fleet count is each file's own `#[cfg(test)]` line now
that `src/fleet.rs` is `src/fleet/` (SKEIN-934) — one cut per file rather than one line number.

191 of those 200 are outside `#[cfg(test)]`. How that was counted is not recorded, and it does not
reproduce: cutting each file at its `#[cfg(test)] mod` gives 195 at `e8ff1468`, and which four
further sites the 191 left out cannot now be told. They are not all rows: the test applied was *the
function is `pub`, and its `Err` is either returned to `main` in `src/bin/skein.rs`, which prints
it at `src/bin/skein.rs:222`, or returned from an axum handler as a body the cockpit renders.*
Where neither could be traced, the row says **not established** rather than guessing. The pure
input-validation guards behind `pub(crate)` writers are named in [§10](#10-the-rest-of-src) as
excluded, with the reason.

**What counts as a person seeing it.** A message on a startup path a person watches is in scope; a
line from a background ticker that only ever reaches a detached server's stderr is not. Where the
two cannot be told apart from the code, the row says so.

Every `file:line` below was re-read with `sed -n 'Np'` before it was written down, **and they are
followed against the working tree** — `sed -n 'Np' <path>`, not `git show`.

That sentence used to say the opposite: that the numbers were as of the commit that added this
document. It was overtaken within a day. `dbe2318` re-derived forty-four of them against the tree
rather than leaving them pinned, and this repository's one machine-readable way to declare a pin —
the sentence `tools/prose-check.py`'s `CITATIONS_AT` matches, which a dated product review of
2026-08 declared — was never written here. A citation a reader has to `git show` to follow is a
citation nobody follows, so the claim this document makes is the live one.

**It is no longer maintained by hand** (SKEIN-778). `tools/line-cite-check.py` records in
`docs/line-cites.toml` what each cited line said when it was cited, fails the build when a line
stops saying it, and `--relocate --write` moves the numbers when the code moves under them.
Seventy-five citations across `docs/` were already stale when it was written, fifty-five of them
in this file. Where a row here cites code this tree no longer has — the old *too many terminals
open* wording, `CLOSE_CHILD_ENDED` — the ledger says so with the reason, because the row is the
record of what was wrong and re-pointing it would destroy that.

## 0a. Whether anybody can get there — the `reach` column

**Added after the fact, because the ranking above it was wrong** (SKEIN-767).

Every other column in this document is about the *wording* of a message: does it name a next step,
is the condition watchable. None of them asks whether a person can be shown it at all — and without
that question a dead branch with bad wording outranks a live message with mediocre wording, which is
exactly what put `no fleet sandbox configured` second in the tree.

The row for it is the record of the method failing rather than of the author: it says
**"cannot tell without running it"** in as many words, and it was ranked anyway. Somebody then ran
it, and it is dead.

### How the verdicts were derived

**The cheap pass first, over all 243 rows: does this branch read a value that some other function
has already normalised, defaulted, repaired or made total?** That one question accounts for most of
the **X** column. Four shapes of it are in this tree:

* **A repaired value.** `place::fleet_sandbox()` is `load_config().fleet_sandbox.trim()`, and
  `load_config` repairs a blank or whitespace-only name to the literal `skein-fleet`
  (`src/config.rs:532-534`). So `fleet_sandbox().is_empty()` is false in every reachable state.
  Proven by running it, with both roots pinned and `skein cockpit-stop` as the probe because it
  branched on nothing else: `{"fleet_sandbox":""}` on disk reported *not running in **skein-fleet***,
  no `config.json` at all reported the same, and `{"fleet_sandbox":"probe-fleet"}` reported
  *probe-fleet* — so the probe reads the real value and the first two are the repair firing.
  SKEIN-756 deleted twenty-one guards on it.
* **A narrowed return.** `fleet::fleet_exists` was `(sandbox == fleet_sandbox()).then_some(true)`,
  which had only `Some(true)` and `None` to give (SKEIN-627, SKEIN-637). `fleet_lifecycle_refusal`
  had one exit and it was `Some`; `create_line` had one and it was `Ok`. SKEIN-787 narrowed
  `fleet_exists` to `bool` and `create_line` to `String`, SKEIN-788 `fleet_lifecycle_refusal` to
  `String`, and each deleted the arms its type forced.
* **A caller that always gates first.** `resize_fleet_inner`'s whole body was production-dead: both
  callers of `resize_fleet` — `cmd_resize` and `api_fleet_resize` — consulted
  `fleet_lifecycle_refusal` and returned before reaching it. SKEIN-1811 deleted the body, and both
  callers now refuse and do nothing else; `tests/resize_rules.rs` runs `skein resize` for real.
* **A cite inside `#[cfg(test)]`**, which is a fixture string rather than a message.

**The same question separates the dead from the live, which is why it is the right one rather than
a shortcut.** `fleet::memory_plan` returns `None` when `parse_mib(&load_config().fleet_memory)` does
— and `load_config` repairs `fleet_sandbox` and nothing else, so `{"fleet_memory":""}` reaches
`parse_mib`, which answers `None` at its first `chars().last()?`. Two rows one screen apart in
`src/health/report.rs`, the same shape, opposite verdicts, and only following the value tells them apart.

**And the cheap pass is not sufficient, which is why the ones it flagged were then run.** It called
`src/volume.rs:255` dead on the reasoning that nothing in this tree wrote a `VERSION` other than
`SCHEMA`. That was true then (sealing an update, SKEIN-1558, now writes a higher one), and beside the point: `schema_of` reads a *file*. `printf '2\n' > $SKEIN_HOME/VERSION`
and `skein-server` prints that sentence and exits, which is what a message about "a newer skein" is
for. It is **R**.

### What `?` means here

**`?` is a real answer and four rows carry it.** All four are the same shape — a handler's
`JoinError` arm, reached only if a `spawn_blocking` closure panics — and settling one means finding
a panic in that call tree or proving there is none. Guessing instead is what put a dead branch second
in the ranking, and **a wrong X is worse than a `?`**, because it takes work off SKEIN-752's queue
that should have stayed on it.

**All three verdicts are bolded, which they were not** (SKEIN-772). The four `?` rows were written
`| ? —` while every `R` and `X` row was `| **R**` / `| **X**`, so the one column added to be counted
mechanically could not be: a grep for the marker matched 239 of the 243 rows and silently missed
exactly the four whose whole point is that nobody has established them.

**Every count in [§Summary](#summary) is derived from the table, not maintained beside it.** This
prints the verdict totals, the `reach` totals and the cross-tab, and it reproduced the figures
already written here before anything on this branch changed. It reads every table row but the
headers, not only those whose `where` opens with a backtick: the row for `hosts.rs`, whose cell names
a deleted file in words, was a forty-first **X** the narrower test never saw (SKEIN-1818):

```sh
python3 - <<'EOF'
import collections
v, reach, cross = collections.Counter(), collections.Counter(), collections.Counter()
for line in open('docs/recovery-survey.md'):
    if not line.startswith('|') or line.startswith(('| where ', '|---')):
        continue
    cells = [c.strip() for c in line.strip().strip('|').split('|')]
    if len(cells) < 7:
        continue
    rk = next((k for k in 'RX?' if cells[2].startswith('**%s**' % k)), '-')
    v[cells[-1]] += 1; reach[rk] += 1; cross[rk, cells[-1]] += 1
print('rows', sum(v.values()), '| verdicts', dict(v), '| reach', dict(reach))
for rk in 'RX?':
    print(rk, [cross[rk, c] for c in ('C', 'W', 'N', 'U', '—')])
EOF
```

### The rubric

| column | meaning |
|---|---|
| where | `file:line`, verified against the tree — the sites whose words the row quotes, with a larger family given as the command that enumerates it rather than a hand-typed list ([§Summary](#summary), SKEIN-876) |
| what a person sees | the sentence, verbatim or elided at `…` |
| reach | **R** a person can be shown this · **X** they cannot, and the cell names what forecloses it · **?** not established, and the cell says what would settle it. See [§0a](#0a-whether-anybody-can-get-there--the-reach-column) |
| reachable how | the concrete thing a person does, or **not established** |
| to do? | **y** / **n** / **partly**, with the words that do it |
| watchable? | the condition skein could detect — named, or **none** with the reason |
| v | **C** conforms · **W** says what to do, watchable, not watched · **N** names no next step · **U** says what to do and it cannot be watched |

## 0b. What the dequeue did to the code (SKEIN-777)

**Re-verified against the tree on 2026-09-11**, three days after the column was measured, because
five of the seventeen were already *claimed* deleted and a claim about the tree ages. Every row was
re-established from what the code **is** rather than from the line number in its cell — and the
addresses in SKEIN-777's own table, copied out on 2026-09-10, were already wrong for two of the
seventeen (the `src/announce.rs` fixture and `substrate_strays`), because `dbe2318` and SKEIN-778
had moved them in this document meanwhile. That is the habit `tools/line-cite-check.py` exists to
make cheap, and it is why nothing below was acted on at the address it was reported at.

**No row turned out to be reachable.** That was the finding worth looking for, and it is absent.

**Each row is named by what it IS rather than by the address it was reported at**, for two
reasons: two of those addresses were stale before this started, and an address repeated here would
be a second citation the gates then have to keep true in both places, which is the duplication that
made the first two stale. The `where` cells in the tables below carry the live addresses, and every
one of them now says which line of this table it belongs to.

| the row | today | what happened to it |
|---|---|---|
| the `HealthCheck::unknown` fixture `announce_disk` is tested against | `src/announce.rs:784`, inside `#[cfg(test)]` (boundary `src/announce.rs:594`) | kept — a fixture is not a message, and the test needs one |
| `cmd_doctor`'s blank-`fleet_sandbox` line | `src/bin/skein.rs:1542` | **kept deliberately** — the tree's one statement of that invariant, and the line says so |
| `cmd_doctor`'s `Some(false)` arm on `fleet_exists` | **deleted** | folded into `_`, which is all the compiler wanted; SKEIN-787 then narrowed `fleet_exists` to `bool`, and the `_` is an `else` |
| `cmd_doctor`'s `Err` arm on `create_line` | **deleted** | the `match` became `if let Ok`; SKEIN-787 then narrowed `create_line` to `String`, and the line is printed unconditionally |
| `cmd_cockpit_stop`'s blank-name refusal | gone before this pass | SKEIN-756 |
| `run_attach`'s "nothing to run" | `src/bin/skein.rs:2221` | kept — the type does not forbid this one, two producers do |
| `cmd_resize`'s `.ok_or(…)` fallback | **deleted** | SKEIN-788 narrowed `fleet_lifecycle_refusal` to `String`, and the fallback went with the `Option`, as did the server's two `unwrap_or_else` copies and `start_box_inner`'s |
| `login_session`'s refusal arm on `login_spawn_argv` | gone before this pass | SKEIN-774 — `login_spawn_argv` returns a tuple now, so no caller has an `Err` arm to write |
| the six `no fleet sandbox configured` guards in `src/fleet.rs` | gone before this pass | SKEIN-756 |
| `save_boxes`'s copy of the same | gone before this pass | SKEIN-756 |
| `ensure_fleet`'s `!fleet_exists` refusal, `!= Some(true)` until SKEIN-787 | `src/fleet/create.rs:646` | kept — a guard with a residual path, and the module's own tests assert on it |
| the five inside `resize_fleet_inner` | **deleted** | SKEIN-1811, with the body: no caller ever reached it past `fleet_lifecycle_refusal` |
| `substrate_strays`'s two refusals | `src/fleet/disk.rs:456` onwards | kept — `expect_err` assertions are about exactly these strings |

**Two deletions out of the twelve `N` rows is the honest yield, and the other ten are the more
interesting half.** Four were already gone, which is what a three-day-old survey looks like, and six
are **kept**. Across all seventeen `X` rows it is 2 deleted, 4 already gone, 11 kept, and the split
is derived from the rows rather than counted here. Five of the eleven kept are the resize's, and
SKEIN-1811 deleted their code afterwards; the rows still read KEPT, because that is what this pass
decided, and their `where` cells say **deleted**.

**Every `X` row carries exactly one of the three markers, not only these seventeen** (SKEIN-1818).
Later passes dequeued rows too, and a marker records what the code was when its row was dequeued, by
whichever item dequeued it: `code DELETED` when that item deleted it, `code already gone` when it had
gone first for any reason (SKEIN-947's setting, SKEIN-1735's cut), and `code KEPT` when it was still
there. A row whose code went afterwards keeps the marker it was dequeued with, as the resize's do,
and its `where` cell says **deleted**; the three `scratch_verdict` rows are that shape too
(SKEIN-1817). So a deletion after the fact needs no fourth marker, and the script counts it from the
`where` cell. It prints SKEIN-777's seventeen, then every `X` row, and refuses to print a split at
all while any `X` row carries no marker or two — the script before this one stopped with a
`StopIteration` at the first unmarked row, and twenty-four had none, one of them the `hosts.rs` row
[§0a](#0a-whether-anybody-can-get-there--the-reach-column) describes, which it never read:

```sh
python3 - <<'EOF'
import collections, sys
marks = ('code DELETED', 'code already gone', 'code KEPT')
by777, every, since, bad = collections.Counter(), collections.Counter(), collections.Counter(), []
for n, line in enumerate(open('docs/recovery-survey.md'), 1):
    if not line.startswith('|') or line.startswith(('| where ', '|---')):
        continue
    c = [x.strip() for x in line.strip().strip('|').split('|')]
    if len(c) < 7 or not c[2].startswith('**X**'):
        continue
    found = [m for m in marks if m in c[2]]
    if len(found) != 1:
        bad.append((n, found))
        continue
    every[found[0], c[-1]] += 1
    if 'Dequeued by SKEIN-777' in c[2]:
        by777[found[0], c[-1]] += 1
    if '**deleted**' in c[0]:
        since[found[0]] += 1
if bad:
    sys.exit('X rows without exactly one marker (line, markers): %s' % bad)
for name, b in (('SKEIN-777', by777), ('every X', every)):
    print(name)
    for m in marks:
        print('  %-18s all X %2d   N only %2d' % (m, sum(v for (k, _), v in b.items() if k == m), b[m, 'N']))
print('since deleted, by marker', dict(since))
EOF
```

**The six kept `N` rows split into two shapes this column had been treating as one:**

* **Dead because the TYPE cannot hold the state.** `bool::then_some` has no `Some(false)`; a body
  with one `Ok` return has no `Err`. Those are the two that were deleted. Nothing but the compiler
  was asking for the arm, and a tripwire that cannot trip is not a tripwire.
* **Dead because an invariant holds.** A producer that is total, a caller that gates first. Those
  are kept, because an invariant can lapse and the message is the thing that would say so.
  `src/bin/skein.rs:1542` is the model, and its own comment makes the argument.

**Sorting the twelve by which shape they are is the part that could not be read off the `reach`
column**, because both shapes answer the same question — *can this be reached?* — with the same
**X**. The column is still right about the queue: no wording belongs on any of them. It is the
second question, *should the code go?*, that needs the distinction, and only two of the twelve
answer yes.

**And a dequeue does not end the work, it moves it.** The two deletions took the sentences and not
the types that forced them: `fleet_exists` still answered `Option<bool>` and `create_line` still
answered `Result`, so SKEIN-787 narrowed both, to `bool` and `String` — which also reached the
further dead `Err` arm those signatures forced outside this survey, `fleet_lifecycle_refusal`'s
"could not be worked out" fallback, and `src/volume.rs`'s `== Some(true)`. One
kept row was that shape rather than either of the two above: `cmd_resize`'s fallback existed only
because `fleet_lifecycle_refusal` was typed `Option` while its own doc opens "**Always**"; SKEIN-788
narrowed it to `String` and deleted the fallback. Both needed a file this pass did not own. The job changes from "write a better sentence" to "delete
the state that made a sentence necessary", which is smaller and does not come back.

---

## 1. `HealthCheck::unsatisfied` — the model, and it holds

This is the shape the rest of the tree should copy. `src/health/check.rs:110` takes the fix as its second
*argument*, so "a fault with no way out cannot be written without noticing", and `src/health/check.rs:54`
documents the field as never empty for an unsatisfied check. Twelve production sites, and **all
twelve carry a real fix**.

They are also the only family in this survey that satisfies requirement 3 by construction:
the old page's `boot.js` re-polled `/api/health` every 15 seconds, `loadHealth` removes the banner
when `health.ok`, and `skein doctor` prints the same `fix` at `src/bin/skein.rs:1885`. Recovery is
detected and the surface clears with nobody pressing anything.

| where | what a person sees | reach | reachable how | to do? | watchable? | v |
|---|---|---|---|---|---|---|
| `src/health/disk.rs:335` | the boxes' disk is N% full … | **R** — the sandbox's image store crosses `DISK_FULL_PCT`; a live `df` reading, nothing normalises it | health banner / `skein doctor`, above `DISK_FULL_PCT` | y — "`skein stop <box>` keeps its checkout, branch and conversation, or clear its build output in place"; the image-store arm adds a `docker system prune -af` line and is marked `destroys` | yes — the next 15s poll re-measures | C |
| `scratch_verdict`, **deleted** | {path} in {whose} belongs to uid {owner}, and the fleet runs as uid {mine} — a `claude` that derives its own temp directory refuses to start there | **X** — **code KEPT** when the row was dequeued, then **deleted by SKEIN-1817** (`be7e97d3`), with the rest of its file: `model_scratch_health` had no caller once SKEIN-1802 (2026-12) deleted `src/ai` and, with it, `skein doctor`'s block that asked, and nothing it guarded is left — the login terminal and every box session carry `CLAUDE_CODE_TMPDIR` under their own HOME, so only a `claude` started by hand meets the shared path, and the CLI's own refusal names it; before that: another uid holds the shared `/tmp` scratch directory; the probe's own three-word answer | health banner; a shared `/tmp` taken by another uid | y — names `rm -rf {path}` on that machine and says why skein will not do it | yes — re-derived each poll | C |
| `src/health/sandbox.rs:121` | none answering at {addr} — that is fine … (information since SKEIN-1184, not a fault: without a warden skein shows the command instead) | **R** — stop the host warden — `warden_client::sighting()` returns `None` | Diagnostics and the first-run checklist; warden not running | y — two arms: "something is answering on {addr} and it is not a warden this skein can use", with `$SKEIN_WARDEN` and `$SKEIN_WARDEN_PORT` named | yes — `warden_report` on the poll; also printed once at startup, `src/bin/skein-server/main.rs:452` | C |
| `src/health/sandbox.rs:156` | started before the current isolation and still running under the old one: {boxes} | **R** — upgrade the isolation with boxes still running: `uncovered` non-empty | health banner after an upgrade | y — "`skein restart {box}` … Its checkout and its branch are untouched; whatever the agent was part-way through is not, so pick the moment" | yes — `cover_is_current`, recomputed each poll | C |
| `src/health/sandbox.rs:500` | ON but nothing is scoped, so every box holds … | **R** — gitgate on with no usable credential — `gitgate::scope_status()` answers `Unusable` | health banner; gitgate on with no usable credential | y — "Settings → GitHub & keys → add a GitHub App, or a write token on the card of each repo in use under Settings → Repositories" | yes — `scope_status` on the poll | C |
| `src/health/report.rs:451` | … The kernel has killed N process(es) for memory since skein last looked | **R** — an OOM kill in the fleet; `pressure().killed > 0` is a kernel counter | health banner after an OOM kill | y — "give the fleet more memory (Settings → Fleet), or stop a box you are not …" | yes — the counter re-read each poll | C |
| `src/health/report.rs:569` | no memory ceiling anywhere: not per box, not on the boxes together, not on Docker … | **R** — `{"fleet_memory":""}` — `load_config` repairs `fleet_sandbox` and nothing else, so `parse_mib` returns `None` at its first `chars().last()?` and `memory_plan()` is `None` | health banner on a fleet created without limits | y — "skein save, then skein resize 26g (prints the host commands that rebuild the sandbox; it changes nothing itself. Settings → Fleet → Memory applies at the next create)", marked `destroys` | yes, but the fix is destructive and must not be driven | C |
| `src/health/report.rs:504` | {registry error} | **R** — `SKEIN_REGISTRY=/no/such/file` with no repos added | health banner; `$SKEIN_REGISTRY` pointing at an unreadable file | y — "it is named by $SKEIN_REGISTRY or $SKEIN_SHARED — unset whichever is set, or point it at a readable file" | yes | C |
| `src/health/report.rs:587` | `{name}` is not on PATH, and skein needs it | **R** — no `git` in any directory on the server's PATH, which in the fleet is the fixed one door.sh gives it | health banner; `git` missing | y — "install {name} in a directory on the server's PATH: {path}" (SKEIN-840; it said to start the server from a shell whose PATH has it) | yes — `program_on_path` each poll | C |
| `src/health/report.rs:612` | curl is not installed, and skein reads GitHub with it — pull requests, diffs, merges, and minting App tokens | **R** — the same, without `curl` | health banner | y — "install curl" | yes — `have_curl` each poll | C |
| `src/health/report.rs:737` | {box} durable agent guidance is unavailable; … | **R** — a box whose probe install did not run — `agent_guide != "installed"` | health banner; probes not installed | y — "restart the server, which recreates every repo's store and reinstalls the probes into it; a box that is missing tmux or jq needs `skein restart <box>` after that" | yes | C |
| `src/health/report.rs:750` | {mailbox errors} | **R** — a box missing `jq` or its mailbox directory | health banner | y — "a missing mailbox directory is created by restarting the server; a box missing jq needs `skein restart <box>`, which reprovisions it" | yes | C |

## 2. `HealthCheck::unknown` — the fix field is empty by construction

`src/health/check.rs:126` documents `unknown` as "could not be answered — `detail` says why it could not,
not what is wrong", and `src/health/check.rs:266` asserts the `fix` is empty. That is a defensible rule
for *not a fault*, and it is also how a person ends up reading a `!` on their board with nothing
under it. Every row here is watched by the same 15s poll, so requirement 3 is met and requirement 2
was not. The first row was the first to carry its next step inside `detail` (SKEIN-770), which is the
shape available to an `unknown`; SKEIN-752 (2026-12) gave it to every other row that a person can be
shown, and the one left **N** is a test fixture.

| where | what a person sees | reach | reachable how | to do? | watchable? | v |
|---|---|---|---|---|---|---|
| `src/health/disk.rs:61` | the sandbox has not answered the disk reading since skein started, and which half failed cannot be told apart from here … Ask the same question directly with `df -Pm {root}`; skein re-asks at most every 30 seconds and this clears itself the moment one reading arrives, with nothing to restart | **R** — and now for the reason it gives (SKEIN-770). It read *"no fleet sandbox is configured, so there is no filesystem to measure"*: `fleet_resources()` had two `None` paths, the blank-name one was foreclosed by `load_config` (`src/config.rs:532`) and SKEIN-756 deleted it, so what is left is the measurement failing — either the command did not run (`src/place/run.rs:142`, `src/place/run.rs:143`) or it printed nothing `parse_resources` could read (`src/fleet/resources.rs:360`), which this cannot tell apart and says so | health banner and `skein doctor`, whenever the fleet's own `/proc` and `df` reading has not landed once since startup | y — `df -Pm` against the root `resource_script` measures, and the row says nothing needs restarting | yes, and already: the 30s gate keeps asking and the 15s health poll (the old page's `boot.js`) redraws | C |
| `src/health/disk.rs:227` | the sandbox is not answering, so its disk figures are the last ones that arrived — and they carry no total · the sandbox answered without disk figures, so how full it is cannot be said — each now ending: Ask the same question directly with `df -Pm {root}`; skein re-asks at most every 30 seconds and this clears itself the moment a reading with a total arrives, with nothing to restart (SKEIN-752, 2026-12) | **R** — catch a poll while `sbx` is wedged: `r.disk_total == 0` with `r.stale` | health banner while `sbx` is wedged | y — the first row's step, which is the same question asked by hand | yes — `sbx` answering; already polled | C |
| `scratch_verdict`, **deleted** | {whose} could not be asked whether anything has taken the model's temp directory ({why}) — now ending: Look for yourself with `ls -ldn "${TMPDIR:-/tmp}/claude-$(id -u)"` here: nothing there, or a directory owned by `id -u`, is clear. `skein doctor` asks again each time it runs (SKEIN-752, 2026-12) | **X** — **code KEPT** when the row was dequeued, then **deleted by SKEIN-1817** (`be7e97d3`), with the rest of its file: `model_scratch_health` had no caller once SKEIN-1802 (2026-12) deleted `src/ai` and, with it, `skein doctor`'s block that asked, and nothing it guarded is left — the login terminal and every box session carry `CLAUDE_CODE_TMPDIR` under their own HOME, so only a `claude` started by hand meets the shared path, and the CLI's own refusal names it; before that: the scratch probe's `bash` fails | nothing now; it was a `skein doctor` line, re-read for SKEIN-752, and never reached the health banner | y — the probe runs where the doctor does, so the same question can be asked by hand there | yes — re-running the doctor is the poll | C |
| `scratch_verdict`, **deleted** | {whose} answered something this cannot read ({line}), so whether anything has taken the model's temp directory is unknown — with the same ending | **X** — **code KEPT** when the row was dequeued, then **deleted by SKEIN-1817** (`be7e97d3`), with the rest of its file: `model_scratch_health` had no caller once SKEIN-1802 (2026-12) deleted `src/ai` and, with it, `skein doctor`'s block that asked, and nothing it guarded is left — the login terminal and every box session carry `CLAUDE_CODE_TMPDIR` under their own HOME, so only a `claude` started by hand meets the shared path, and the CLI's own refusal names it; before that: the probe answers something that is neither one word nor three | nothing now; it was a `skein doctor` line | y — the same | yes — the same | C |
| `src/health/sandbox.rs:28` | `sbx ls` did not answer just now; showing the last successful snapshot (N boxes). The listing is whatever `$SKEIN_LS_CMD` runs, so running that by hand shows why; skein asks again the next time anything reads the fleet, and this clears the moment it answers (SKEIN-752, 2026-12) | **R** — only where `$SKEIN_LS_CMD` is set, which a test or a proxy does: without it `fleet_boxes` asks nothing and the row is satisfied. Then that command answers once and fails at a later read | board / health banner | y — the command the listing runs, by hand | yes — the next read of the fleet, and a success clears the gate's failure count | C |
| `src/announce.rs:783` | *(a fixture string, not a message)* | **X** — `src/announce.rs:783` is inside that file's `#[cfg(test)] mod tests`, which begins at `src/announce.rs:594`. This row quoted *"no fleet sandbox is configured"* as though it were something a person could be shown; it is a string handed to `HealthCheck::unknown` so `announce_disk` sees an `Unknown` **level**, and nothing has ever read the words. SKEIN-772 replaced it with "the disk could not be measured", because a fixture is the last place a deleted sentence survives — and the wording verdicts in the last three columns are therefore about a string nothing prints, kept as measured rather than restated. **Dequeued by SKEIN-777 — code KEPT**, on the strength of this cell: a `#[cfg(test)]` fixture is not a message, so there is no wording to fix. The fixture itself stays, because the test needs *some* string to hand `HealthCheck::unknown` | not reachable at all: no production path constructs it | n | yes | N |
| `src/bin/skein-server/health.rs:45` | the health check itself failed: {error}. What it panicked on is in the server's log, {log}; the page asks again every 15 seconds, and the first check that gets through replaces this, with nothing to restart — on all sixteen rows, which used to read the first sentence alone (SKEIN-752, 2026-12) | **?** — only on a `JoinError` from `spawn_blocking(health_report)`. No `unwrap`/`expect`/`panic!` outside `mod tests` in `src/health.rs`; a panic could still come from `fleet`, `sbx`, `gitgate` or `warden_client` underneath it. Settled by finding one panic site in that call tree, or by proving there is none | health banner, whenever `health_report` panics | y — the panic's place, `server_log_path`, where the server's stderr is kept, and that nothing needs restarting | yes, and already: `ok: false` keeps the banner up and the 15s poll clears it when the task next succeeds | C |

### The `no fleet sandbox` family, and the sites that stay

Rows 205 and 210 were the last two of a family of guards on a blank `fleet_sandbox`. SKEIN-756
deleted 21 of them, SKEIN-772 the remaining four in the files 756 did not own — `src/reviewbox.rs`
(`theirs`), the takeover module, since removed (where it was the *else* that was dead) and
`src/volume.rs` twice (`move_to`'s recipe and `migrate`'s refusal). Census before and after, whole
rather than headed:

```sh
grep -rn "sandbox.is_empty()\|sandbox\.trim()\.is_empty()\|fleet\.is_empty()" src/ | wc -l   # 10 on 2026-12-14; historical: 11 -> 8 across dbe2318f (SKEIN-772, 2026-09-10)
```

**At `dbe2318f` (2026-09-10) five of the eight that remained were code, and none of them was
dead.** They were the repair in `src/config.rs`, `skein doctor`'s line, `update::settle`, a filter
over *recorded placements* in the `place` module, then one file — where an empty sandbox is a recorded
value rather than an impossible configuration — and the fleet-create route's refusal; the other
three were comments. Two of the five have gone since: the placement filter with SKEIN-1735
(`9f302e29`, 2026-12-11), and the route with SKEIN-1826.

**On 2026-12-14 the census prints ten: six code and four comments, and none of the six can be cut
on the strength of the repair — read them before cutting.** The four comments are
`src/fleet/mod.rs`'s module doc and the doc of the test there that asserts the invariant once
(`src/fleet/mod.rs:146`), which record why the rest went, the note in `src/volume.rs` on the guard SKEIN-772 removed there, and a test's comment in
`src/config.rs` on the deleted route. The six:

- `src/config.rs:532` — the repair itself. Everything above rests on it.
- `src/config.rs:626` and `src/config.rs:641` — the same repair on the way into `config.json`, inside
  `update_config` (SKEIN-768): the first before its closure runs, for a closure that reads the name,
  the second after, for one that clears it, which `api_set_settings` does when a posted body carries
  `"fleet_sandbox": ""`. A blank on disk reaches the first and that body reaches the second, so
  both are live.
- `src/bin/skein.rs:1536` — `skein doctor`'s, kept deliberately: `src/fleet/mod.rs`'s module doc records
  that a command whose job is reporting on invariants is the one place to state this one.
- `src/update.rs:542` — `settle(sandbox: &str)` takes its argument, so a caller may pass anything.
  Its production callers pass `place::fleet_sandbox()`, which the repair makes non-empty, but the
  module's own tests call `log_from("", 0)`, and this half of the guard is what keeps them from
  asking a sandbox.
- `src/update.rs:804` — `cancel`'s refusal, "there is no fleet sandbox to stop an update in", added
  by SKEIN-1037 after the census above was first taken. The same shape as `settle`: `cancel` takes
  its argument, and its one caller, `api_update_cancel`, passes `place::fleet_sandbox()`. So no
  route in this tree reaches it; by [§0b](#0b-what-the-dequeue-did-to-the-code-skein-777)'s
  distinction it is dead because an invariant holds, not because the type forbids it, and that
  kind is kept.
- The fleet-create route's own refusal on an empty name, **deleted with the route (SKEIN-1826)**. It
  was reachable, the only live member left: it read the field inside `update_config`'s closure, and
  `update_config` loads through `read_config()` (`src/config.rs:604`) rather than `load_config()`, so
  until `update_config` grew its own repair a `config.json` carrying `"fleet_sandbox": ""` reached it.
  It was never a survey row (an `Err` string on a create request nothing sent).


## 3. `skein doctor`

`cmd_doctor` is a one-shot report, so requirement 3 reads differently: re-running the command *is*
the poll. Where a doctor line reproduces a `HealthCheck`, it prints that check's `fix`
(`src/bin/skein.rs:1213`, `src/bin/skein.rs:1344`, `src/bin/skein.rs:1367`,
`src/bin/skein.rs:1482`, `src/bin/skein.rs:1442`) and the row conforms by inheritance. The
rows below are doctor's own hand-rolled lines.

| where | what a person sees | reach | reachable how | to do? | watchable? | v |
|---|---|---|---|---|---|---|
| `src/bin/skein.rs:1133` | ✗ registry {error} — now `registry_health`'s line, the health report's own: a fault only when `$SKEIN_REGISTRY` or `$SKEIN_SHARED` names a file it cannot read, and then "from {origin} — it is named by $SKEIN_REGISTRY or $SKEIN_SHARED — unset whichever is set, or point it at a readable file" (SKEIN-752, 2026-12) | **R** — `skein doctor` with `$SKEIN_REGISTRY` unreadable. It also printed ✗ on every fleet that names no registry, which the health banner calls "not in use"; it is ✓ there now | `skein doctor` with an unreadable registry | y — the variable to unset | yes — re-running the doctor | C |
| `src/bin/skein.rs:1194` | ✗ {prog} not on PATH — {why} unavailable. Install {prog}, or run skein from a shell whose PATH has it (SKEIN-752, 2026-12) | **R** — `skein doctor` from a shell without `git` or `curl` | `skein doctor` without `git` or `curl` | y — the health report's own `git` fix, which this line now gives too | yes — re-running the doctor | C |
| `src/bin/skein.rs:937` | ✗ model {runtimes} on, and {reason} | **X** — gone: deleted by SKEIN-1735 (`1715a2bd`). **Dequeued by SKEIN-1827 — code already gone**. Measured as **R** — a model configured whose test call does not answer | `skein doctor` with a model configured that will not answer | partly — `src/bin/skein.rs:950` prints the transport's own detail, including the whole PATH, where there is room | yes — a test call answering · **seventh pass (SKEIN-1827):** **gone**: `skein doctor`'s model line went with the model call (`1715a2bd`, SKEIN-1735), so nothing is left to watch | W |
| `src/bin/skein.rs:1238` | ! github token none — the review queue reads PRs as you, and nothing here names a user | **R** — no GitHub credential anywhere — the fresh-fleet default | `skein doctor` with no GitHub credential | y — "`gh auth login` on this host, export GH_TOKEN, or add a read token in Settings → GitHub & keys" | yes | C |
| `src/bin/skein.rs:1305` | ✗ logins {runtime} expired {date} | **R** — a runtime credential that has expired | `skein doctor` after a fleet-wide logout | y (`src/bin/skein.rs:1305`) — "every box holds the same dead token … one `skein login {runtime}` heals the whole fleet" | yes — and the cockpit already watches it, see §7 | C |
| `src/bin/skein.rs:1316` | ! logins none (fine if the fleet runs on API keys), then "→ `skein login <runtime>` signs the fleet in once, and every box inherits it" | **R** — `skein doctor` on a fleet nobody has logged in on | `skein doctor` on a fleet with no login | y — the command is the message | yes | C |
| `src/bin/skein.rs:1383` | ✗ box ceilings N running outside the fleet's ceiling: {boxes} | **R** — `uncapped_boxes()` non-empty — real per-box cgroup state | `skein doctor` | y (`src/bin/skein.rs:1392`) — "`skein restart <box>` puts it under the current plan", and if you don't, one runaway build in any of them gets processes in every other box killed | yes — `uncapped_boxes` | C |
| `src/bin/skein.rs:1352` | ! kit not written yet (server startup / `skein add` installs it) | **X** — gone: SKEIN-1929 deleted the line once SKEIN-1513 left nothing writing `~/.skein/kit/spec.yaml`, so a fresh install warned on it forever; the fleet kit is written by `create_line` as doctor prints it. Measured as **R** — `skein doctor` before the first server start writes the kit | `skein doctor` before first start | y — names both things that install it | yes — the file appearing | C |
| `src/bin/skein.rs:1499` | ✗ settings unreadable — {why}, and under it: every setting below is a fallback default, not your choice; skein has not overwritten the file. Fix what it names, or move the file aside to run on defaults; `skein doctor` reads it again each time it runs (SKEIN-752, 2026-12) | **R** — a malformed `config.json` — `config_error()` is `Some` | `skein doctor` with a malformed config | y — "fix or move the file", which a refused save already says (`src/config.rs:607`) | yes — the file parsing, at the next doctor | C |
| `src/bin/skein.rs:1523` | ! boxes push nothing chosen — no GitHub credential is placed in a box | **R** — no box credential chosen; both paths are opt-in, so this is the fresh default | `skein doctor` | y (`src/bin/skein.rs:1525`) — "Add a GitHub App, or a write token ticked for each repo, to an identity under Settings → GitHub identities" | yes | C |
| `src/bin/skein.rs:1542` | ✗ fleet no sandbox named, which load_config is supposed to make impossible — the board will show this fleet as empty | **X** — `cfg` is `load_config()` (`src/bin/skein.rs:1494`), which repairs a blank `fleet_sandbox` (`src/config.rs:532-534`). Kept deliberately as this tree's ONE statement of that invariant — the line says so itself. **Dequeued by SKEIN-777 — code KEPT**, deliberately: re-verified 2026-09-11, still at this address and still the only place the tree states the invariant | unreachable by construction; the comment at `src/bin/skein.rs:1537` says `load_config` repairs a blank name and the line is kept as an invariant tripwire | n, deliberately | n/a | N |
| `src/bin/skein.rs:911` | ✗ sandbox reported absent, which cannot be true — skein is running inside this fleet, so this is a bug in the check and not a fact about the fleet | **X** — `fleet_exists` was `(sandbox == fleet_sandbox()).then_some(true)`, and `bool::then_some` yields only `Some(true)` or `None`, so `Some(false)` was not a producible value; SKEIN-787 narrowed it to the `bool` it always was (`src/fleet/create.rs:600`). **Dequeued by SKEIN-777 — code DELETED**: the arm is folded into `_`, so this address is historical. The `Option<bool>` that forced it is gone too (SKEIN-787) | unreachable by construction (`src/bin/skein.rs:1542` argues why) | n, deliberately | n/a | N |
| `src/bin/skein.rs:1560` | ! sandbox {name} is not the name the settings give now ({now}): they changed while this ran, so run `skein doctor` again to ask about the one they name — it read "✗ cannot tell if it exists — {sbx failure}", quoting a failure of a command this question never runs (SKEIN-752, 2026-12) | **R** — **and the survey's stated trigger is wrong** — in-fleet `fleet_exists` never calls `sbx`. The real one: save a different `fleet_sandbox` from the cockpit's Settings while `skein doctor` is between its `load_config()` at `src/bin/skein.rs:1491` and its `fleet_exists` call, a window seconds wide because the sandbox probes run in it | `skein doctor` while the fleet's name is being changed | y — run it again | yes — the next doctor reads one name | C |
| `src/bin/skein.rs` (arm deleted) | ! create line cannot be worked out — {why} | **X** — `create_line` (`src/fleet/create.rs:84`) has one return and it is `Ok(...)`; its only fallible call, `ensure_fleet_kit`, is `eprintln!`'d rather than propagated. **Dequeued by SKEIN-777 — code DELETED**: the `match` became `if let Ok`, so this address is historical. The `Result` that forced it is still there, with two more dead `Err` arms behind it in `src/fleet.rs` and `src/volume.rs` — SKEIN-787 | `skein doctor` | **n**, and this is the line a person is sent to when the cockpit is down | yes — `create_line` succeeding | N |
| `src/bin/skein.rs:1610` | ! this sandbox now reports {n} CPUs, so it is not the one that was approved ({stated}), and the next update will stop on it. If {n} is what you want, state it on the host: `sbx exec -i {fleet} env SKEIN_FLEET_MEMORY={memory} SKEIN_FLEET_CPUS={n} bash < bootstrap.sh`. If not, `skein resize` prints the host lines that rebuild the sandbox (SKEIN-752, 2026-12) | **R** — a sandbox whose CPU count no longer matches what was recorded | `skein doctor` on a fleet whose shape changed | y — `bootstrap.sh`'s own size refusal, which an update re-running it would print | no — both acts are on the host | U |
| `src/bin/skein.rs:1616` | ! fleet size nobody stated this fleet's memory or CPUs; it has {n} CPUs | **R** — any fleet predating `~/.skein/fleet-size`, or one whose bootstrap did not write it | `skein doctor` | partly (`src/bin/skein.rs:1516`) — "sbx fixes both at create and has no resize, so changing them means rebuilding the sandbox" is a constraint, not a step | no — it is a fact about `sbx`, not a condition | U |
| `src/bin/skein.rs:1633`, `src/bin/skein.rs:1931` | ✗ {tool} missing in the sandbox — {why}. Installing the `{package}` package in the fleet sandbox puts it there (`apt-get install -y {package}`, as root); `skein doctor` asks again each time it runs (SKEIN-752, 2026-12) | **R** — a sandbox image without `bwrap`, `tmux` or `git` — a live `command -v` probe | `skein doctor` on a fleet without `bwrap`, `tmux` or `git` | y — `apt`, which `bootstrap.sh` and the launch's substrate both install with; `bwrap`'s package is `bubblewrap` | yes — the probe finding it | C |
| `src/bin/skein.rs:1755` | ✗ ceilings no cgroup delegation — boxes run UNCAPPED, so one runaway build can kill every other box. No setting in skein changes this: it is the sandbox's answer, and ceilings come back only in a sandbox where `sudo -n mkdir -p /sys/fs/cgroup/skein` succeeds, which `skein doctor` tries each time it runs (SKEIN-752, 2026-12) | **R** — a host without cgroup delegation; the `sudo mkdir /sys/fs/cgroup/skein` probe fails there | `skein doctor` | n, said plainly — `docs/architecture.md` §7 calls this the sandbox's answer, which no setting changes, so the line names the condition rather than inventing a step | yes — the `mkdir` probe succeeding, at the next doctor | U |
| `src/bin/skein.rs:1771` | ✗ {cgroup} {said} — `ceiling_reading`'s: UNBOUNDED … Starting any box writes this ceiling, unless the `ceilings` line above says there is no cgroup delegation (SKEIN-752, 2026-12) · capped at {n} … An older skein wrote this; starting any box rewrites it | **R** — a cgroup left `max` that should be capped, or a numeric cap an older skein wrote | `skein doctor`; text comes from `ceiling_reading` | y — both arms: `fleet_limits` is written at every box start | yes — the cgroup file being rewritten, at the next doctor | C |
| `src/bin/skein.rs:1832`, `src/bin/skein.rs:1839` | ✗ mount {path} — not visible in the sandbox; boxes for it would come up with no store / NOT MOUNTED, though directories under it are … | **R** — a repo registered after the sandbox's mounts were fixed at create | `skein doctor` on a fleet created with a short create line | y — both arms end with "`skein resize {size}` rebuilds it with the create line above and carries every box across" | no — the rebuild is a host act | U |
| `src/bin/skein.rs:1852` | ! mount {path} — the directory is there, but nothing in this namespace is mounted at it | **R** — run `skein doctor` inside a box rather than at fleet scope | `skein doctor` run from inside a box | y — "Run this at fleet scope rather than inside a box" | yes — trivially, the scope it is run at | C |

## 4. The CLI funnel

Every subcommand's `Err(String)` lands at `src/bin/skein.rs:222`, printed as `skein: {e}` before
`exit(1)`. Twenty literal sites; the eight `usage:` strings are one row because they are the
same shape and all of them conform.

| where | what a person sees | reach | reachable how | to do? | watchable? | v |
|---|---|---|---|---|---|---|
| `src/bin/skein.rs:79` | usage: skein add `<git-url>` [--id `<id>`] … | **R** — mistype any of the nine subcommands that print one | mistyping any of the nine: `grep -n 'usage: skein' src/bin/skein.rs` prints eleven lines, ten of them a usage line and the eleventh (`unknown shared action`) carrying the phrase inside another sentence | y — the usage line is the step | no — the person's own next keystroke is the recovery | C |
| `src/bin/skein.rs:198` | no fleet sandbox is configured (fleet_sandbox in config.json) | **X** — `fleet_sandbox().is_empty()`; foreclosed by `src/config.rs:532-534`. Deleted by SKEIN-756. **Dequeued by SKEIN-777 — code already gone**, re-verified 2026-09-11: `grep -rn 'no fleet sandbox is configured' src/` returns no production site | `skein cockpit-stop` with a blank sandbox | partly — names the field, not how to set it or where | yes — config gaining a name | N |
| `src/bin/skein.rs:217` | unknown command {cmd} (try: skein help) | **R** — mistype a verb | mistyping a verb | y | no — a keystroke | C |
| `src/bin/skein.rs:469` | unknown shared action {action}; usage: skein shared import `<box>` | **R** — `skein shared <anything but import>` | `skein shared <anything else>` | y | no — a keystroke | C |
| `src/bin/skein.rs:2191` | unsupported runtime {agent}; available: {list} — `runtime_refusal` at `src/runtime.rs:161`, which every place that names a runtime now says (SKEIN-752, 2026-12) | **R** — `skein start --agent <typo>` | `skein start --agent <typo>` | y — the list is the step; it used to be withheld here while `skein attach` printed it | no — a keystroke | C |
| `src/bin/skein.rs:2221` | nothing to run | **X** — `argv.split_first()` is `None` only for an empty slice, and both producers are total: `Place::interactive_argv` (`src/place/argv.rs:587`) always pushes at least `wrap(script)`, and its early return `refusal_argv` (`src/sandbox.rs:1337`) is three elements. **Dequeued by SKEIN-777 — code KEPT** — this one is not the shape of the two deleted above it. Their deadness is the TYPE's (`then_some`, one `Ok` return); this one rests on two producers staying total, which a later edit can break. That makes it the `src/bin/skein.rs:1253` shape — a tripwire that can still trip — so the message stays and only the wording work stops | not established — an empty argv from `attach_argv` | n | none | N |
| `src/bin/skein.rs:2229` | {program} exited non-zero ({status}) — what it printed is above this line. `skein attach {name}` attaches again, and `skein ls` shows whether {name} is still running (SKEIN-752, 2026-12) | **R** — the attach command exits non-zero | `skein attach` where the attach command fails | y — `attach_failed`: a failed attach changes nothing in the box, so the attach again, and where a box that stopped meanwhile shows it. `skein start --attach` already said "`skein attach {name}` attaches again" through `settle_start` | yes — the box's session existing, which the attach itself ensures first | C |
| `src/bin/skein.rs:2232` | sbx not found on PATH — attaching from the host needs the sbx CLI | **R** — `skein attach` from a host without `sbx` on PATH | `skein attach` on a host without `sbx` | y — names what is needed | yes — `sbx` appearing on PATH · **seventh pass (SKEIN-1827):** C on the keystroke arm — a command or a press refused, and nothing is left waiting: the same command or press again is the recovery: `skein attach` exits on it, and run again once `sbx` is on PATH it attaches | C |
| `src/bin/skein.rs:2236` | running {program}: {io error} — it did not start, so nothing reached the box — then the same `skein attach {name}` / `skein ls` ending (SKEIN-752, 2026-12) | **R** — any other IO error spawning the attach program | `skein attach` with a broken program | partly — the retry, and that the box is untouched; what is wrong with the program on this machine is the error's to say | yes · **seventh pass (SKEIN-1827):** C on the keystroke arm — `skein attach` exits on it and names itself as the retry; nothing is left waiting | C |
| `src/bin/skein.rs:2331` | N of M boxes could not be copied out ({names}) — that work is still only inside {sandbox}, and a destroy would take it. Each one's NOT SAVED line above says why; `skein save {names}` tries just those again (SKEIN-752, 2026-12) | **R** — `skein save` where some boxes fail to copy out | `skein save` with a partial failure | y — `save_boxes` takes names, so the same command for the failed ones | yes — a re-run of `save_boxes` for the named boxes, which is the step; nothing runs it unasked · **seventh pass (SKEIN-1827):** C on the keystroke arm — `skein save` has exited, and the line names `skein save {names}` for just the boxes that failed | C |
| `src/bin/skein.rs:2366` | skein is running inside the fleet sandbox, so it cannot resize it from here — and no sandbox is named in the settings … `skein doctor` prints what it can work out about this installation | **X** — the `.ok_or(…)` fallback of `fleet_lifecycle_refusal`, which has one exit and it is `Some(why)` — its own doc says "**Always** (SKEIN-576)". SKEIN-756 removed its second `Some` return; there was never a `None`. **Dequeued by SKEIN-777 — code KEPT** for now, because deleting it means narrowing `fleet_lifecycle_refusal` to `String`, which needs `src/bin/skein-server/` — SKEIN-788 | `skein resize` with no sandbox configured | y | no — the act is on the host | U |
| `src/bin/skein.rs:2371` | {refusal}{note} — the `fleet_lifecycle_refusal` text plus "The size you asked for ({asked}) is not in that create line … Edit the flags in the line to the size you want." | **R** — `skein resize <anything>` from inside the fleet — it refuses every time, by design | `skein resize` | y — the refusal renders the destroy and create lines to run on the host | no — off this machine | U |
| `src/bin/skein.rs:2386` | unsupported runtime {runtime}; available: {list} — the same `runtime_refusal` | **R** — `skein login <typo>` | `skein login <typo>` | y — the list (SKEIN-752, 2026-12) | no — a keystroke | C |
| `src/bin/skein.rs:2404` | unsupported runtime {agent}; available: {list} — the same `runtime_refusal`, which this site's own list became | **R** — `skein attach --agent <typo>` | `skein attach --agent <typo>` | y — the list is the step | no — a keystroke | C |

## 5. The websocket refusals — `terminal_session`, `login_session`, `pump_pty`

**Already owned: SKEIN-702**, which is decided and blocked only on file ownership. Included so the
table is complete, and because measuring them changed one thing: the defect is not only that some
say nothing, it is that *none of the six early returns sends a close code*, so
the old page's `board.js` read 1006, decides the connection went away, and covers the sentence with
the reconnect card. `CLOSE_CHILD_ENDED` (`src/bin/skein-server.rs:4469`) is only sent at `src/bin/skein-server.rs:4405`,
which is reached solely when `pump_pty` returned a child's exit code.

> **This section landed (SKEIN-702). The table below began as the 2026-09-09 measurement and has
> been re-read since, so it holds two kinds of citation.** Where the code a row measured was
> replaced or deleted, the row keeps the address it was measured at, in `src/bin/skein-server.rs`
> (now a directory), because that address is the only record of what was wrong. Each of those is
> declared one by one in `docs/line-cites.toml`, as `historical = "<why>"` with its reason. Every
> other citation in the table, and every verdict letter, has been re-read against the tree since,
> by SKEIN-752's passes and SKEIN-1827's seventh, and `tools/line-cite-check.py` holds it to its
> line like any other in `docs/`. A pin on the whole section would take that check away from the
> citations kept current in order to cover the ones already declared, so there is none
> (SKEIN-785). What is true now, in one paragraph, so nothing here reads as an open defect:
>
> * There are **eight** early returns in these three functions, not six. The two the survey did not
>   count are `login_session`'s own pair — the PTY cap at `src/bin/skein-server.rs:4758` and `login_spawn_argv`'s refusal at
>   `src/bin/skein-server.rs:4768`, the row below that reads *no fleet sandbox configured*. Every one of the eight now writes
>   its sentence, closes with a code, and waits for the close to be read.
> * `CLOSE_CHILD_ENDED` **is now `CLOSE_NOTHING_TO_RECONNECT`**, the same 4001. The rename is the
>   fix rather than tidying: a refusal has no child and nothing ended, and the page's question was
>   only ever whether to offer a reconnect. Every mention of the old name in this document is
>   historical.
> * **Two of the conditions are now watched and recover with no click.** The PTY cap: the release of
>   a permit publishes `stream::Tick::PtyFreed`, and a pane refused for the cap reconnects on hearing
>   it. A missing box: the pane reconnects when the board reports that box. `pump_pty`'s four keep
>   the control and say that they keep it — which is the right pane for a condition nothing polls,
>   and is a different claim from there being nothing to poll. The verdicts below turn on that
>   difference.
> * **Verdicts, in the survey's own letters — and this bullet used to name its rows by the addresses
>   they were measured at, which is the habit §0b gave up.** Of the seven labels it carried, exactly
>   one still names the row it meant: `src/bin/skein-server.rs:4253`, the box terminal's cap, which stayed put because the
>   wording it names is gone and the ledger pins it there. Five (`src/bin/skein-server.rs:4307`, `src/bin/skein-server.rs:4758`, `src/bin/skein-server.rs:4501`, `src/bin/skein-server.rs:4512`,
>   `src/bin/skein-server.rs:4521`) are in no `where` cell at all, their citations having been repaired and moved. And
>   `src/bin/skein-server.rs:4491` is worse than either: it is still a `where` cell, one row further down, so that label
>   now resolves to `ensure_box_session`'s row — a verdict this bullet was not talking about. So each
>   row is named here by what it IS, re-read against the tree on 2026-09-12:
>   * **The box terminal's PTY cap — W → C.** `pty_limit_reached` quotes the limit and promises the
>     pane comes back (`src/bin/skein-server/terminal.rs:289`); the refusal closes with `AFTER_WAIT_PTY`
>     (`src/bin/skein-server/terminal.rs:86`); releasing a permit publishes `Tick::PtyFreed`
>     (`src/stream.rs:215`); the server forwards that as `pty-freed` (`src/bin/skein-server/events.rs:62`);
>     and the page reconnects every pane waiting on it (the old page's `boot.js`), offering no
>     control, because a control beside a promise to come back is an invitation to press something
>     that was not needed (the old page's `board.js`). Watched, and it recovers unasked.
>   * **The absent box — W → C.** The same shape one token along: the refusal adds
>     `watching_for_box` (`src/bin/skein-server/terminal.rs:295`) and the board's own ticks drive the
>     reconnect (the old page's `boot.js`).
>   * **The login modal's copy of the PTY cap — W → C on the other arm of C**: it is not watched,
>     deliberately, because that surface is a modal that closes with its socket and one that reopened
>     itself over whatever somebody had moved on to would be worse than the walk back
>     (`src/bin/skein-server/terminal.rs:783`), so it names the control still on screen behind it
>     (`src/bin/skein-server/terminal.rs:793`).
>   * **`pump_pty`'s own four — N → W, and NOT to C** (SKEIN-883, which is the poll). Requirement 2
>     is met: `skeins_own_fault` says whose failure it is, that nothing will reopen the pane by
>     itself, and which control to use (`src/bin/skein-server/terminal.rs:361`), and `AFTER_NO_WATCH`
>     (`src/bin/skein-server/terminal.rs:462`) is what puts that button on the page instead of a spinner
>     (the old page's `board.js`). Requirement 3 is open, and that is what W is for: three of the four
>     rows below already NAME the condition in their `watchable?` cell — a pty slot freeing, the
>     program appearing on PATH, fd pressure easing — and the fourth is that same fd pressure one
>     call later. Each is a poll this tree knows how to write, `openpty` being the cheapest of them
>     because nothing has been spawned yet when it fails. C asks for the condition to be watched, or
>     for there to be genuinely nothing to watch ([§Summary](#summary)); a button offered in place of
>     a poll is neither, and reading it as C is what would hide requirement 3 on four more surfaces.
>   * **And then W → C for a box terminal, by a bounded poll** (SKEIN-883). None of the four
>     conditions announces the moment it clears, so the poll is the retry itself: a box terminal's
>     pump failures now close with `retry` (`src/bin/skein-server/terminal.rs:473`), and the pane
>     tries again at 3s, 10s, 30s, 60s and 120s through `retryWaiting`, saying when the next try is
>     and offering no button, then hands over to the button after the fifth
>     (the old page's `board.js`). `openpty` failing spawns nothing, so a try risks nothing. The
>     login modal's copy of the same four stays `no-watch` and keeps its button, for the reason the
>     cap refusal above gives. `tests/ui/recovery.mjs` drives the whole run on Playwright's clock and
>     counts the tries off the wire. The row letters below are SKEIN-1827's re-reading.
> * **Row `src/bin/skein-server.rs:4768` is the one that did not move, and it is a finding rather than an omission.** Its
>   four words now carry what to do *with* the answer — "nothing here changes by itself … press log
>   in again once it is [fixed]" — but the sentence itself is written in `login_spawn_argv`, which
>   SKEIN-702 did not own, and the survey's complaint about it stands: it names no setting, no page
>   and no command. §2 of this document is where that belongs, and it is six copies wide.
> * **Row `src/bin/skein-server.rs:4768` did not need moving at all, and nothing here could have told you so** (SKEIN-767).
>   `login_spawn_argv`'s only `Err` was `fleet_sandbox().is_empty()`, which `load_config` had already
>   made impossible; SKEIN-756 deleted it, so seven of these eight early returns are real and this one
>   is an arm no value can inhabit. Its close code and its "press log in again" line are work spent on
>   a pane nobody can be shown. Narrowing the signature so the arm goes with it is SKEIN-774.
> * **Row `src/bin/skein-server.rs:4768` is now GONE rather than fixed** (SKEIN-774). `login_spawn_argv` returns
>   `(&'static str, Vec<String>)` rather than a `Result`, and the
>   `match` in `login_session` that held the refusal arm is a single `let`. So of the **eight** the
>   bullet above counts, **seven remain** — each still writing its sentence, closing with a code and
>   waiting for the close to be read — and the eighth was not improved, it was deleted, along with
>   the signature that made it expressible. The row below still says what the survey found on
>   2026-09-09; it is the measurement, and the code it measured is no longer there. That is why this
>   is a bullet and not a struck-through row: *fixed* and *gone* are different outcomes, and a table
>   edited in place could not tell you which one this was.
> * The summary counts at the top are the 2026-09-09 reading and are not restated here — a count that
>   is edited in place stops being a measurement.
> * `tests/ui/recovery.mjs` is the check, and it asserts in pixels: `elementFromPoint` over every
>   written row of each refusal, plus the two recoveries happening with no click on the page at all.

| where | what a person sees | reach | reachable how | to do? | watchable? | v |
|---|---|---|---|---|---|---|
| `src/bin/skein-server.rs:4253` | skein: too many terminals open — close one and retry | **R** — hold 24 PTY permits (`PTY_LIMIT`, `src/bin/skein-server/terminal.rs:15`), then open a 25th terminal | opening a box terminal with every `PTY_LIMIT` permit held | partly — "close one and retry" is manual · **reworded by SKEIN-702 — `pty_limit_reached` says what to do, so y now; §5's note re-reads this row's letter as C** | **yes, the cleanest in the tree** — a permit freeing. `try_acquire` is deliberate (`src/bin/skein-server/terminal.rs:83`); a bounded wait would recover with nobody involved · **seventh pass (SKEIN-1827):** **C, watched** — the refusal closes `wait-pty`, and /next reopens every pane waiting for a slot on the `pty-freed` event (`src/web/next/boot.js:88`). `tests/ui/recovery.mjs` checks "the pane comes back on its own when a terminal closes" and "and nobody had to click anything to make it" | C |
| `src/bin/skein-server/terminal.rs:118` | skein: box {name} does not exist … Run `skein start {name} --branch <branch>` on the host to try again. Do not run `sbx create` … | **R** — open `/terminal/<name>` for a box with no placement record — a stale bookmark, or one just destroyed | opening a terminal for a box with no placement | y — the best recovery sentence in the tree, and it names an anti-command too | yes — `shared_record` becoming `Some`; the browser already reconnects · **seventh pass (SKEIN-1827):** **C, watched** — the refusal adds `watching_for_box` and closes `wait-box`, and /next tries it again on each read of the box list once the box is on it (`src/web/next/boot.js:28`). `tests/ui/recovery.mjs` checks "the box arriving brings its pane back, with no click" | C |
| `src/bin/skein-server/terminal.rs:320` | skein: {e} from `ensure_box_session` — now followed by "skein could not start {name}'s session again, so this terminal may not open. Once what is above is fixed, reload this page: opening the terminal again starts the session again. `skein restart {name}` in a shell does the same." (`session_not_restored`, SKEIN-752, 2026-12) | **R** — reattach to a placed box whose tmux/session in the sandbox is erroring | reattaching to a box whose tmux server died with its sandbox | y — opening the terminal is what calls `ensure_box_session`, so a reload is the retry, and `skein restart` is the same start from a shell. `{e}` comes first and is often a step of its own: no checkout, an uncovered or archived repo · **re-read after SKEIN-1821 (`c8549b20`, 2026-12)**: the sentence now says the pane tries again by itself and then offers Try again, not to reload | yes — the box's session existing; nothing polls it, and the attach that follows usually exits and closes as `child-ended`, which offers no control · **now polled by the retry itself** (SKEIN-1821): an attach that exits non-zero after the session could not be restored closes as `not-restored` (`after_child`, `src/bin/skein-server/terminal.rs:253`), and the pane tries again at 3s, 10s, 30s, 60s and 120s, each try calling `ensure_box_session` again, then offers Try again (`termNext`, `cockpit/src/reconnect.mjs:54`); a child that exits 0 keeps `child-ended`. `tests/ui/recovery.mjs` section 4 drives it | C |
| `src/bin/skein-server/terminal.rs:225` | skein: {why} from `remember_launch_never_ran` | **R** — create a box in a sandbox with no working `skein` on PATH — the launch shell exits 127 or 126 | a create-a-box launch whose command never ran | inherits — this one *is* followed by the close code | yes · **seventh pass (SKEIN-1827):** C on the keystroke arm — `remember_launch_never_ran` keeps the reason through `remember_start_failure` (`src/sandbox.rs:234`), so the board shows the box as failed to start with it (`cockpit/src/boxview.mjs:60`); what is missing is a `skein` in the sandbox, which only a start uses, so starting it again is the recovery | C |
| `src/bin/skein-server.rs:4622` | skein: pty error: {e} | **R** — exhaust the host's pty/fd limit, then open a terminal | any terminal when `openpty` fails — host out of ptys | **n** · **reworded by SKEIN-702 — `skeins_own_fault` says what to do, so y now; §5's note re-reads this row's letter as W** · **re-read against /next (SKEIN-752, 2026-12)**: a box terminal closes as `retry` and its pane tries again at 3s, 10s, 30s, 60s and 120s, then offers Try again (`termNext`, `cockpit/src/reconnect.mjs:54`); the login modal's sentence named a Try again the /next login terminal does not have, since it closes with its socket, and now says to start the sign-in again (`src/bin/skein-server/terminal.rs:361`) | yes — a pty slot freeing; nothing was spawned, so a backoff retry is safe | C |
| `src/bin/skein-server.rs:4632` | skein: spawn failed: {e} | **R** — `$SKEIN_ATTACH_CMD` naming a program that is not there | `sbx` absent, or `$SKEIN_ATTACH_CMD` naming a missing program | **n** · **reworded by SKEIN-702 — `skeins_own_fault` says what to do, so y now; §5's note re-reads this row's letter as W** · **re-read against /next (SKEIN-752, 2026-12)**: a box terminal closes as `retry` and its pane tries again at 3s, 10s, 30s, 60s and 120s, then offers Try again (`termNext`, `cockpit/src/reconnect.mjs:54`); the login modal's sentence named a Try again the /next login terminal does not have, since it closes with its socket, and now says to start the sign-in again (`src/bin/skein-server/terminal.rs:361`) | yes — the named program appearing on PATH | C |
| `src/bin/skein-server.rs:4643` | skein: pty reader: {e} | **R** — fd exhaustion right after the child spawns | `try_clone_reader` failing after the child spawned | **n** · **reworded by SKEIN-702 — `skeins_own_fault` says what to do, so y now; §5's note re-reads this row's letter as W** · **re-read against /next (SKEIN-752, 2026-12)**: a box terminal closes as `retry` and its pane tries again at 3s, 10s, 30s, 60s and 120s, then offers Try again (`termNext`, `cockpit/src/reconnect.mjs:54`); the login modal's sentence named a Try again the /next login terminal does not have, since it closes with its socket, and now says to start the sign-in again (`src/bin/skein-server/terminal.rs:361`) | yes — fd pressure easing | C |
| `src/bin/skein-server.rs:4652` | skein: pty writer: {e} | **R** — the same, one call later | `take_writer` failing | **n** · **reworded by SKEIN-702 — `skeins_own_fault` says what to do, so y now; §5's note re-reads this row's letter as W** · **re-read against /next (SKEIN-752, 2026-12)**: a box terminal closes as `retry` and its pane tries again at 3s, 10s, 30s, 60s and 120s, then offers Try again (`termNext`, `cockpit/src/reconnect.mjs:54`); the login modal's sentence named a Try again the /next login terminal does not have, since it closes with its socket, and now says to start the sign-in again (`src/bin/skein-server/terminal.rs:361`) | yes | C |
| `src/bin/skein-server.rs:4889` | skein: too many terminals open — close one and retry | **R** — hold 24 PTY permits, then open the login pane | clicking "log in" with every permit held | partly · **reworded by SKEIN-702 — the `{PTY_MAX}` wording names the control, so y now; §5's note re-reads this row's letter as C** | yes — a permit freeing · **seventh pass (SKEIN-1827):** C on the control arm, as §5's note reads it — the login modal is deliberately not watched (`AFTER_NO_WATCH`, `src/bin/skein-server/terminal.rs:795`) and names its control, "press log in again" | C |
| `src/bin/skein-server.rs:4899` | skein: no fleet sandbox configured | **X** — the only `Err` `login_spawn_argv` could return was `fleet_sandbox().is_empty()`, foreclosed by `src/config.rs:532-534` and deleted by SKEIN-756 — so this arm is now dead by inhabitedness. SKEIN-774 is narrowing the signature. **Dequeued by SKEIN-777 — code already gone**, re-verified 2026-09-11: SKEIN-774 landed, and `login_spawn_argv` (`src/fleet/fleetlogin.rs:380`) returns a tuple, so there is no `Err` for a caller to render | clicking "log in" on a fleet with no sandbox | **n** — four words, no variable, no page, no command. It was written in `login_spawn_argv` itself, which SKEIN-756 emptied of it and SKEIN-774 narrowed, so no line in the tree writes it now — this `n` is the 2026-09-09 reading | yes — `fleet_sandbox()` becoming non-empty | N |
| `src/bin/skein-server/terminal.rs:334` | logged in, but the post-login share failed: {e} — now "logged in, but skein stopped while handing the login to the boxes already running ({e}). skein hands it to them by itself within a minute, and a box that starts meanwhile is given it as it starts; there is nothing to do" (`share_interrupted`, SKEIN-752, 2026-12) | **?** — the branch is a `JoinError` from `spawn_blocking(after_login)`; a REAL share failure is caught earlier and rendered as a different, softer sentence (`share_outcome`). Settled by finding a panic in `after_login`'s call tree, which was not done | finishing a cockpit login when `after_login`'s task falls over | y — the sentence now says the login is in the fleet and what hands it on | **yes, and it is watched**: `heal_logins` (`src/bin/skein-server/main.rs:366`) runs a 60s ticker that repairs exactly this, and the sentence says so | C |
| `src/bin/skein-server/terminal.rs:841` | skein: login exited {code} — nothing changed | **R** — abort the login TUI — `pump_pty` returns a non-zero code | aborting the runtime's login TUI | partly — "nothing changed" closes the loop | no — a person's own decision | U |

## 6. The server — startup stderr and HTTP bodies

A person watches `skein-server`'s startup output; the background tickers' lines reach a log. The
startup family shares one shape: **what broke, plus what will be worse later, and no step**. The
warden line in `main` (`src/bin/skein-server/main.rs`) is the only one that appends a `fix`, and it
does it by reaching for
`health::warden_report().fix` — the machinery §1 describes.

| where | what a person sees | reach | reachable how | to do? | watchable? | v |
|---|---|---|---|---|---|---|
| `src/bin/skein-server/main.rs:135` | skein-server: {argv complaint}, then exit 2 | **R** — `skein-server --not-a-flag` | a bad flag | y — the message is a usage complaint | no — a keystroke | C |
| `src/bin/skein-server/main.rs:199` | skein-server: {volume refusal}, then exit 1 | **R** — point `$SKEIN_HOME` at a moved or unreadable volume | starting against a moved or unreadable volume; text from `ensure_volume` | y — see §10, `src/volume.rs:229` and siblings name both branches | yes — `$SKEIN_HOME` matching · **seventh pass (SKEIN-1827):** C on the keystroke arm — the server has exited, so nothing is left to watch; its next start runs `ensure_volume` again, and the refusal says what to set | C |
| `src/bin/skein-server/main.rs:1194` | skein: turn-state probe not installed ({e}); boxes will show live/stale only — now ending: "Fix what it names, then restart skein's server, which installs it again as it starts" (SKEIN-752, 2026-12) | **R** — a store the probe install cannot write | server start | y — the install runs at every server start, so the restart is the retry | yes — the probe file appearing | C |
| `src/bin/skein-server/main.rs:1202` | skein: ensure_fleet_kit: {e} — it now reads "could not write the fleet kit ({e}); the fleet sandbox reads it as it starts, so its next start may run an older one or none. Fix what it names, then restart skein's server, which writes it again as it starts" (SKEIN-752, 2026-12) | **R** — the same, for the fleet kit | server start | y — a consequence and a step, where it had neither | yes | C |
| `src/bin/skein-server/main.rs:1203` | skein: kit not installed ({e}); boxes will fail to provision — now ending: "Fix what it names, then restart skein's server, which installs it again as it starts; `skein doctor` says whether it is there" (SKEIN-752, 2026-12) | **X** — these words are gone: SKEIN-1513 deleted the line with what it reported on, the sbx kit spec that only a box running as its own sandbox read (its ledger entry is historical) | server start | **n** | yes | N |
| `src/bin/skein-server/main.rs:1212` | skein: could not heal the fleet sandbox ({e}); boxes may start with a stale launcher or stale ceilings — now ending: "Restart skein's server to run this repair again; the Inbox shows it as a failed check until one works" (SKEIN-752, 2026-12) | **R** — `heal_fleet` failing at startup — it did so on this box while probing SKEIN-756 | server start | y — and it was never the only word: the `repairs` check (`src/health/repair.rs:27`) carries the same failure to the Inbox with the same step | yes | C |
| `src/bin/skein-server/main.rs:1222` | skein: the docker watchdog could not be started ({e}); a dockerd that dies will stay dead and cost a fleet rebuild — now ending: "Restart skein's server to start it again; if this repeats, the reason above is what to fix" (SKEIN-752, 2026-12) | **R** — OS thread creation failing (RLIMIT_NPROC) | server start | y — and this line is the only word on it: the `repairs` check reads the watchdog's state, and one that never started has none | yes | C |
| `src/bin/skein-server/main.rs:452` | skein: {warden detail} — the same words as §1, with no fix, since SKEIN-1184 made the warden optional | **R** — start the server with no host warden — the ordinary local state | server start with no warden | y — inherited from §1 | yes | C |
| `src/bin/skein-server.rs:285` | skein: ssh key not loaded ({e}); SSH git push from boxes may fail | **X** — these words are gone: SKEIN-947 deleted the line with the `ssh_key` setting, because skein in the fleet cannot read a key file on the host (its ledger entry is historical), and skein no longer speaks SSH to git hosts (SKEIN-1671). **Dequeued by SKEIN-752 — code already gone** (2026-12) | server start | n | yes — `ssh-add -l` listing a key | N |
| `src/bin/skein-server/main.rs:841` | {doorway::missing()}, then exit 1 | **R** — set the doorway's inherited-only variable and start the binary directly rather than through the supervisor | server start without the doorway | not established — text is `doorway`'s | yes — the doorway appearing · **seventh pass (SKEIN-1827):** C on the keystroke arm — the server has exited; the line names both ways to start it again | C |
| `src/doorway.rs:262` | skein-server: {why} for a bad inherited fd, then exit 1 — now ending: "Whatever starts skein-server must pass the cockpit's listening socket as descriptor 3 with LISTEN_FDS=1 and LISTEN_PID set to this process, or pass none and unset SKEIN_LISTEN_INHERITED_ONLY to bind" (`doorway::refused`, the convention `doorway::missing` already stated) (SKEIN-752, 2026-12) | **R** — **and the survey undersold it as "not established"** — a misconfigured socket-activation supervisor: `LISTEN_FDS=2`, or a `LISTEN_PID` naming another process (`src/doorway.rs:80-107`) | not established — a supervisor handing a bad fd | y — the convention the supervisor broke. Reached only by starting skein-server some other way than the fleet's doorway, which passes the socket right | none | C |
| `src/bin/skein-server/main.rs:951` | skein-server: cannot accept connections ({e}) — N in a row. The usual cause is running out of file descriptors; the cockpit keeps trying. | **R** — fd exhaustion (EMFILE) in the accept loop | a server under fd exhaustion | y — names the cause, and says it keeps trying | yes, and it *does*: this is a retry loop that narrates itself | C |
| `src/bin/skein-server/main.rs:957` | skein-server: N consecutive accept failures ({e}) and not one connection ever served … Exiting rather than sitting up and quiet, which is indistinguishable from working. | **R** — the same, before a single connection has been served | the same, never having served | y — both branches named | n/a — it exits deliberately | C |
| `src/bin/skein-server.rs:3245` | skein: ssh key not loaded ({e}) | **X** — these words are gone: SKEIN-947 deleted the line with the `ssh_key` setting, because skein in the fleet cannot read a key file on the host (its ledger entry is historical), and skein no longer speaks SSH to git hosts (SKEIN-1671). **Dequeued by SKEIN-752 — code already gone** (2026-12) | pressing Save in cockpit settings | **cannot tell** — a person causes it and a person will not see it: it goes to the server's stderr while the Save returns 200 | yes | N |
| `src/bin/skein-server/boxes.rs:41` | invalid box name {name}: a box name is at most 128 letters, digits, `.`, `_` and `-` … `skein ls` lists the boxes there are — `box_name_refusal` (`src/util.rs:1822`), which every server site now returns (SKEIN-752, 2026-12) | **R** — any API call carrying a box name with `/`, a space, a leading `-`/`.`, or `..`; seventeen sites, derived rather than listed: `awk '/box_name_refusal/{c++} END{print c}' src/bin/skein-server/*.rs` | any cockpit action on a name with a disallowed character | y — the grammar, as `warden/src/serve.rs:676` gives it for the same class, and where the names are | no — a keystroke | C |
| `src/bin/skein-server/memories.rs:51`, `src/bin/skein-server/repos.rs:731`, `src/bin/skein-server/repos.rs:405` | no repo with id {id}: `skein repos` lists the ones this machine holds — `no_such_repo` (`src/repos/list.rs:24`), for the memory pages, a repo's kinds and an identity picked for a repo removed meanwhile (SKEIN-752, 2026-12); derived rather than listed: `grep -n 'no_such_repo' src/bin/skein-server/*.rs` prints every return | **R** — remove a repo in Settings while a stale tab still names its id | a cockpit action against a repo that was removed | y — where the repos are listed | no — reading the list again is the recovery | C |
| `src/bin/skein-server/terminal.rs:48`, `src/bin/skein-server/terminal.rs:757`, `src/bin/skein-server/boxes.rs:256` | skein: this page is open at {origin}, which is not an address skein serves, so skein refused this connection. Open the cockpit at its own address instead: `skein doctor` prints it. If a proxy of yours serves skein at {host}, add {host} to SKEIN_ALLOWED_ORIGINS (comma-separated, in skein-server's environment or its .env) and restart skein-server. — `origin_refusal` (`src/bin/skein-server/door.rs:285`), where the three sites once answered the handshake 403 with "cross-origin terminal blocked" or "cross-origin stream blocked", which page script never sees (SKEIN-1822, 2026-12) | **R** through the page — the server now accepts the upgrade in order to refuse it: the sentence in a text frame, then close 4003 (`refuse_origin`, `src/bin/skein-server/door.rs:265`). On /next the box terminal keeps the sentence uncovered and the box's header says "skein does not serve this page's address", names the page's origin, `SKEIN_ALLOWED_ORIGINS` and the host to add, and offers Try again (`termOriginSays`, `cockpit/src/reconnect.mjs:115`); the sign-in modal reports the same sentence as its outcome. `tests/ui/origin.mjs` loads the page from a second origin. A client that sends no `Origin` is allowed as before (`origin_ok`, `src/bin/skein-server/door.rs:212`) | opening the cockpit on an origin not in `$SKEIN_ALLOWED_ORIGINS` | y — the cockpit's own address, or the host to add and the restart | no — the setting is read when skein-server starts, so the page tries nothing by itself and offers Try again, the person's own next press | C |
| `src/bin/skein-server/boxes.rs:239` | no such act — it may have finished longer ago than the warden keeps them | **R** — poll an act more than `RETENTION` (30 min) after it ended — a sleeping laptop | polling an act that has aged out | partly — names the cause | no — the act is gone | U |
| `src/bin/skein-server/events.rs:25` | too many live boards open — close one and retry | **R** — open 64 board event streams, then a 65th | opening more boards than `EVENT_LIMIT` | partly — manual | yes — a permit freeing, exactly as §5's two PTY rows · **seventh pass (SKEIN-1827):** **C, watched** — /next never shows this body: its event stream's error says "reconnecting" and opens the stream again after 4s (`follow` in `src/web/next/boot.js`), so the board comes back once another board closes. `tests/ui/stream.mjs` checks "an error says reconnecting" and "and the stream is opened again" | C |
| `src/bin/skein-server/terminal.rs:762` | unsupported runtime {runtime}; available: {list} — `runtime_refusal`, as every library site says it (SKEIN-752, 2026-12) | **R** — open the login websocket with a runtime id skein does not support | opening a login socket for an unknown runtime | y — the list is the step | no — a keystroke | C |
| `src/bin/skein-server/boxes.rs:223` | {tokio JoinError}, at 500 | **X** — settled by SKEIN-1823, which read every closure this row held, call by call. Of the three `spawn_blocking` sites (a fourth, the module notes', went in SKEIN-1607), `stream::acknowledge` has no panic path, `machine::sandboxes` went with its route (SKEIN-1735), and `fleet.rs`'s, `/api/machine/pressure`, was cut (`0fdfb532`): counted across `src/`, `tests/`, `src/web/next/`, `cockpit/src`, `src/plugin`, `warden` and `tools/`, nothing asked for it but its own route line and the route gate's declaration, and `skein doctor` reads `fleet::pressure` in process. The one left, `api_suggest_box_name` (a repo page's new box, and the first run's), cannot panic: `load_repos` recovers its cache lock from poison and turns every read or parse failure into an empty list; `suggest_short_name` asks `name_taken` → `live_box_names` (a directory listing and `place::placed_boxes`, each failure an `Err` read as "not taken") and `two_words`, which indexes two non-empty constant lists modulo their lengths; `box_key` is a `format!`. The asserts on the way, in `skein_home` and `fleet_root`, fire only in a test process, and the one counter, `(2u32..)` in `suggest_with`, overflows only after four billion taken names. **Dequeued by SKEIN-1823 — code KEPT** | a panicking blocking task | **cannot tell** how the cockpit renders it; either way it is not a sentence | yes | N |
| `src/bin/skein-server/fleet.rs:232` | {why}, at 503, forwarded from below | **R** — `sbx` wedged while the cockpit polls machine sandboxes | the cockpit polling sandboxes while `sbx` is wedged | inherits (the change view's shape route, the other site here, went in SKEIN-1607) | yes — and it is polled, so recovery is automatic | C |
| `src/bin/skein-server/boxes.rs:128` | {why}, at 409, from `act::begin` | **R** — double-submit a box create for the same name before the first act ends | starting an act while one is running | y — the comment at `src/bin/skein-server/boxes.rs:126` says the message names which act to watch | yes — the other act finishing | C |

## 7. The cockpit

**The page this section surveyed went at the swap (SKEIN-1734)**: `src/web/app/`, the
`src/web/index.html` it built, and `/v2`'s `src/web/v2.html`. Its 25 rows named lines of that page
and were dropped with it: 14 **N**, 8 **C**, 2 **W**, and the Write token row, which carried no
verdict (SKEIN-812's documented exception: a repo on another host has no next step, so the row said
whose limit it was and stopped). They read as they were measured in
`git show 53e4d198:docs/recovery-survey.md`, beside the page in the same tree. The counts in
[the summary](#summary) are the survey's as measured, those rows included.

The cockpit that replaced it, built from `src/web/next/`, has not been surveyed row by row.

## 8. The board's rows

`src/board.rs` has **no `Err(String)` sites at all**; its whole error surface is row fields, drawn
identically by the CLI table and the cockpit (module doc, `src/board.rs:3`). Every row here is
reached by *looking at the board* — no action needed, which makes them the most reachable
diagnoses in the product, and the least explained: each is a token, with the sentence that would
help sitting in a doc comment beside it.

**Re-read for SKEIN-752 (2026-12), against the /next page.** Six of the nine rows left are tokens
drawn nowhere now. Two of those reach a person by another road, the health checks, which carry the
step; four reach nobody, so they are dequeued as **X**. The other three now say what to do on the
box's page: the state word, the reason under it, and the dialog a box is held by.

| where | what a person sees | reach | reachable how | to do? | watchable? | v |
|---|---|---|---|---|---|---|
| `src/board.rs:472` | the word `error`, `ended` or `stale` in the state column — on the /next box's header, `stale` has a line under it: "It is not running. Opening its Agent or Shell tab starts it again, as it was left." (`cockpit/src/boxview.mjs:122`, SKEIN-752, 2026-12); and `error` and `ended` now have the row's headline under them, which is the reason and then the step (the row below); `skein ls`'s column is still the word alone | **R** — `skein stop` a box — `state_with` maps `Liveness::Stopped` to "stale"; a turn that stops on an API error; an agent that exits | looking at the board | y — on the box's page and the Fleet page's Doing now; `skein ls` prints the word alone | yes, and it is: the header is drawn again on every board tick, and the line goes with the state | C |
| `src/board.rs:499` | the reason the turn failed, verbatim from the box's own probe — now followed by the step, "… Its turn stopped there, and it is waiting at its prompt: tell it to carry on in the box's terminal." for `error` and "… Its session has ended: open the box's terminal to start it again." for `ended` (`outcome_line`, `src/board.rs:414`, SKEIN-752, 2026-12). The usage limit's and the launch record's own lines replace it, each with its step, and a clean exit's now has one: "{agent} exited, and its session with it. Open the box's terminal to start it again." (`src/signals.rs:359`) — the guard keeps a shell only after a failure | **R** — the probe reporting an `error`/`ended` turn outcome — the ordinary turn lifecycle | looking at the board, the box's page, the Inbox | y — telling it to carry on is the move for a turn over with the session up (the mod counts `error` among the turns that are over, `src/plugin/hooks/attention.ts:57`); attaching makes the agent's session when it has none | yes — a fresh non-outcome status, and the row is re-read each tick | C |
| `src/board.rs:505` | why the turn stopped | **X** — drawn nowhere now. The /next page reads no `pause`, `/api/queue`'s box rows do not carry it (`box_row`, `src/queue.rs:540`), and `skein ls` prints the state alone; the field only orders the rows (`src/board.rs:396`). The old page's "proceed?" chip that drew it went with that page (§7). **Dequeued by SKEIN-752 — code KEPT** (2026-12) | none | n | yes — a new turn starting | N |
| `src/board.rs:510` | `permission` or `question`, from the box's engine (`trust` and `auth` came only from the screen, and went with it in SKEIN-1523; those prompts are the `agent_trust` and `agent_login` checks) — the Inbox tags the row Permission, Question or Needs you, and its one answer is "Open its terminal", "Only its terminal can take this answer" (`cockpit/src/inbox.mjs:214`); the /next box's header now says under "needs you" which dialog it is and that its Agent tab answers it, `BOX_BLOCKED` (`cockpit/src/boxview.mjs:98`, SKEIN-752, 2026-12) | **R** — the agent's engine reporting a permission or question dialog | a blocked agent | y — the move for each kind, where the doc at `src/board.rs:507` named only the kind | yes, and it is: the dialog clearing changes the row on the next tick, and the Inbox row and the line go with it | C |
| `src/board.rs:515` | `never`, `misfiled` or `stale` for hooks — a token drawn nowhere now; `never` and `misfiled` reach a person as the `probes` check, "no signals from running boxes: {names}" with `` `skein restart <box>` `` (`src/health/report.rs:954`), and "hook signals filed under the wrong box's name, so they are refused: {names}" with the misfiled signal to remove and the box to reattach (`src/health/report.rs:992`) | **R** for `never` and `misfiled` — a box just started with no hook file yet, a reused name; **X** for `stale`, which only makes `/api/health`'s `ok` false (`src/health/report.rs:835`), and no page reads that | the Inbox's failed check, `skein doctor` | y — the doc at `src/board.rs:522` sent the reader to `hook_health`; the check carries the step (re-read for SKEIN-752, 2026-12) | yes, and it is: the health poll re-reads the rows | C |
| the screen-health field, removed | `none`, `corrupt`, `stale`, `unreadable`, `unsupported`, `newer`, `misfiled` | **X** — drawn nowhere: the screen badge went with the old page (§7) and the /next page never read it. **Dequeued by SKEIN-752** (2026-12); the field went with the screen it described in SKEIN-1523 | none | **n** | no — there is no screen observation to read | N |
| `src/board.rs:525` | `engine`, `edge`, `launcher` (`screen` and `edge-ahead` went with the screen, SKEIN-1523) | **X** — drawn nowhere: no page and no CLI verb reads `status_from`; the tests that pin turn state's sources do. **Dequeued by SKEIN-752 — code KEPT** (2026-12) | none | n | yes — the box's mod reporting | N |
| `src/board.rs:558` | a sandbox skein did not place, hidden until the `foreign:` filter reveals it | **X** — the `foreign:` filter went with the old page (§7), and no sandbox `sbx` made reaches the board since SKEIN-484: the names are the placements, the start records and the box skein runs in (`src/board.rs:65`), and a placement skein cannot read still names its box (`src/board.rs:89`, SKEIN-360). `foreign` is true now only for a box with a start record and no placement (`src/board.rs:356`), a start under way or failed, which says so in its own words. **Dequeued by SKEIN-752 — code KEPT** (2026-12) | none | n | yes — a placement record appearing | N |
| `src/board.rs:576` | `older` — the box's isolation cover is out of date; the /next box's header says under its state "It started before {reasons}, which only a restart of the whole box picks up: Restart does that." (`cockpit/src/boxview.mjs:139`, SKEIN-752, 2026-12) | **R** — upgrade the binary while an older-covered box is running | after an upgrade, on the box's page | y — and its Restart is that restart (`boxRestartPlan`), naming the same reasons and the cost | yes, and it is: `cover_is_current`, computed every tick, and the line goes when the board stops reading `older` | C |
| `src/board.rs:599` | `uncapped no-cgroup-delegation` (or `no-limit-computed`, `could-not-join-cgroup`) — a token drawn nowhere now; it reaches a person as the `memory` check, "{One box is, N boxes are} running outside that ceiling entirely: {names}" (`src/health/report.rs:905`), with `` `skein restart <box>` `` for `no-limit-computed` and, for the other two, "this sandbox does not delegate cgroups, so skein cannot bound a box in it …" (`src/health/report.rs:937`), and as `skein doctor`'s own line (§3) | **R** — start a box on a host without cgroup v2 delegation — `box-session.sh` writes the reason | the Inbox's failed check, `skein doctor` | y — the restart, or that no setting here changes it: the doc at `src/board.rs:594` says the two need a different fleet (re-read for SKEIN-752, 2026-12) | yes, and it is: the health poll, and the launcher writing `capped` at the next start | C |
| `src/board.rs:608` | `open` — this box was started holding the fleet-wide GitHub credential; the /next page draws no badge for it, and says it as the older cover's `scope` reason: "It started before its GitHub access was changed …: Restart does that." (SKEIN-752, 2026-12) | **R** — a box started at the fleet scope before it was removed (SKEIN-1643), still running | the box's page | y — the line, and Restart, which restarts the whole box | yes, and it is: the same tick as the row above | C |

## 9. `src/fleet/`

The largest module, and the one where the two halves are furthest apart: it holds both the best
recovery messages in the tree and the most-duplicated dead end.

**A correction, because the item that prompted this survey cites it.** SKEIN-679 records
`src/fleet/resize.rs` as telling a person "`skein resize 8g` is safe to re-run — creating the sandbox
is idempotent, so it retries only the step that failed". **That sentence is gone**, and so, since
SKEIN-1811, is the function it was written in. The test that asserted its absence,
`the_resize_stops_at_the_destroy_and_promises_nothing_beyond_it`, went with that function, because
there is no resize left for the sentence to come back into.

**A second finding worth its own line: a well-written family of refusals was unreachable, and is now
deleted.** `resize_fleet` had one caller in the server, gated by `fleet_lifecycle_refusal`, which
since SKEIN-576 always refuses, and since SKEIN-788 is typed to (`src/fleet/create.rs:127`). So every refusal inside
`resize_fleet_inner` was dead to a person. SKEIN-1811 deleted the body and every refusal in it. The
rows below are kept as the record of what was there, with each `where` cell reading **deleted**. The word **gated** used to sit in
their `where` column instead, which is exactly what blinded the misanchor gate to those rows
(SKEIN-876): unbackticked words in a site cell and `claimed` cannot tell the column from prose.

| where | what a person sees | reach | reachable how | to do? | watchable? | v |
|---|---|---|---|---|---|---|
| `src/fleet.rs:2059`, `src/fleet.rs:5112`, `src/fleet.rs:6941`, `src/fleet.rs:6998`, `src/fleet.rs:8329`, `src/fleet.rs:8346` | no fleet sandbox configured | **X** — `fleet_sandbox().is_empty()` at all six sites; foreclosed by `src/config.rs:532-534`, proven by running `skein cockpit-stop` three ways. **This is the row that was ranked second-worst in the tree.** All six deleted by SKEIN-756. **Dequeued by SKEIN-777 — code already gone**, re-verified 2026-09-11: §2's census command answers 11, and not one of the 11 is a production guard in `src/fleet.rs` | `skein start`, `skein login`, login sharing, cgroup application, and the cockpit's login socket | **n** — six identical copies, none naming Settings, a config key or `skein doctor` | yes — `load_config().fleet_sandbox` becoming non-empty. Note `src/board.rs:43` records that `load_config` repairs a blank name, so some of the six may be unreachable in practice — **cannot tell without running it** | N |
| `src/fleet.rs:6032` | no fleet sandbox is configured, so there is no box to save | **X** — the same guard in `save_boxes`. Deleted by SKEIN-756. **Dequeued by SKEIN-777 — code already gone**, re-verified 2026-09-11 by the same census | `skein save` | n — better worded, same absence · **the wording went with the guard (SKEIN-756): nothing prints it now, and this `n` is the 2026-09-09 reading** | yes | N |
| `src/fleet/start.rs:1817` (`absent_box_reason`) | box {name} does not exist … Run `skein start {name}` on the host to try again. (Its `sbx create` warning went in SKEIN-1919: nothing on this path reaches sbx, so it answered advice nobody was shown.) | **R** — open a cockpit terminal, or `skein attach`, for a box with no placement record | cockpit terminal for a missing box; `src/sandbox.rs:347`, `src/sandbox.rs:732` | **y — the model for this whole survey.** Command and reason (the anti-command went with sbx, SKEIN-1919) | yes — `shared_record` becoming `Some`; the best-instrumented condition in the file, and nothing polls it · **seventh pass (SKEIN-1827):** **C, watched** in the cockpit terminal — the row above (`src/bin/skein-server/terminal.rs:118`): `wait-box`, and the pane reopens itself once the box is on the board. `skein attach` exits on it, and a start is the recovery | C |
| `src/fleet/start.rs:1941` | box {name} has no checkout in {sandbox} — `skein start {name}` to build one | **R** — a placement record whose checkout tree is missing — an interrupted `skein start` | `ensure_box_session`, cockpit reconnect, `skein attach` | y | yes — the checkout directory appearing · **seventh pass (SKEIN-1827):** still W, and not this lane's: in a cockpit terminal this sentence arrives inside `session_not_restored` (`src/bin/skein-server/terminal.rs:145`), whose watch is SKEIN-1827's lane `tryagain`; from `skein attach` (`src/bin/skein.rs:2415`) it is a command's refusal and `skein start` the recovery | W |
| `src/fleet/stop.rs:357`, `src/fleet/stop.rs:363`, `src/fleet/stop.rs:369` | {name}'s placement record predates the anchor check … restart it with `skein restart {name}` · … anchor belongs to an earlier boot … · … anchor pid has been reused … | **R** — all three arms: a record written before the field existed, a sandbox rebooted without `skein restart`, or a reused pid | cockpit attach, `skein attach` | y — all three end in the same command | yes — a fresh `anchor_matches`, already computed on every attach · **seventh pass (SKEIN-1827):** C on the keystroke arm — re-read 2026-12-14: `anchor_matches` is reached only through `adopt_anchor`, by a start adopting a live session (`src/fleet/start.rs:1440`, `src/fleet/visiting.rs:53`), never by an attach. A failed start is kept and shown on the board as failed to start, and `skein restart` is the recovery | C |
| `src/fleet/create.rs` (`request_fleet_create`, deleted) | the fleet sandbox {sandbox} is already being created — that started {age} ago and takes a few minutes. Wait for it rather than starting a second one; if it never finishes, it is given up on automatically. | **X** — **code DELETED by SKEIN-1826**, so this address is historical: `request_fleet_create`'s one production caller was `POST /api/fleet/create`, which no page, `skein` verb or test posted to, and the route, the function and the attempt lease it held went together. It was read as **R**, pressing the fleet pane's create twice, but that pane had been gone since SKEIN-627 | none | n/a | n/a | N |
| `src/fleet/create.rs:648` | {sandbox} is not the fleet sandbox this skein is running inside … | **X** — `ensure_fleet`'s `fleet_exists(sandbox) != Some(true)`. Its one production caller is `start_box_inner` (`src/fleet/start.rs:1309`), which passes the `fleet_sandbox()` it computed on the line before — a self-comparison. Every other caller is inside `mod tests` (boundary `src/fleet/create.rs:738`). Residual path: `config.json` rewritten between those two adjacent statements. **Dequeued by SKEIN-777 — code KEPT**: it is a guard rather than a dead arm, this cell names a residual path, and the module's own tests observe the refusal directly (`ensure_fleet("some-other-fleet").unwrap_err()`). It now stands at `src/fleet/create.rs:648` | `ensure_fleet`, box launch | y — "ask for it from the cockpit's fleet pane, which puts the request to the warden and shows you the line to run if no warden answers" | yes — warden reachability | W |
| `src/fleet/create.rs` (`request_fleet_create`, deleted) | skein cannot create {sandbox} from here and will not guess. {rendered operation} | **X** — **code DELETED by SKEIN-1826** with the same route, so this address is historical. It was read as **R** (create pressed with the warden unreachable) from a cockpit fleet pane that no longer existed | none | n/a | n/a | N |
| `src/fleet/create.rs:135` (`fleet_lifecycle_refusal`) | skein is running inside the fleet sandbox, so it cannot {what} it from here … | **R** — unconditionally, on every `skein resize` and every cockpit Rebuild: the function has one exit, typed `String` since SKEIN-788 | `skein resize`, cockpit Rebuild | y — "On the host, destroy it first: … Then create it on the host with: {line}" — the fallback to "run `skein doctor` and copy the one it prints" went with `create_line`'s `Result` (SKEIN-787) | no — the act is off this machine | U |
| `src/fleet/create.rs:225` (`destroy_costs`) | Destroying it is not a restart: every box's checkout lives inside that sandbox and nowhere else … | **R** — the same call path, for any fleet with at least one box | the same | y — "Save that work first if any of it matters: `skein save` copies every box's whole tree onto the host …" | yes — `save_boxes` completing; the destroy line could be gated on a recent save · **seventh pass (SKEIN-1827):** C on the keystroke arm — part of `fleet_lifecycle_refusal`'s answer to a command or a press; the save is the person's own `skein save`, and the destroy is theirs, on the host | C |
| `src/fleet/create.rs:242` (`destroy_costs`, `uncounted`) | skein could not count the boxes in it ({why}) — and could not ask is not the same as nothing to lose, so read this as every box. `skein save` does not need that count: it copies every checkout on disk, whether or not a record names it (SKEIN-752, 2026-12) | **R** — `skein resize`, or a box start refused for a store the sandbox cannot see (`src/fleet/start.rs:1309`), with `places/` or the fleet root unreadable or a checkout with no record | `skein resize`, and a start refused for an unmounted store | y — the save the next paragraph offers, and why it still works: `save_boxes` lists checkouts on disk, not the census | no — the refusal is printed once by a command, and the person's own `skein save` is the step | C |
| `src/fleet/start.rs:1261` (`refuse_a_repurpose`) | {name} is already a {x} box, and this would start it as a {y} one. Nothing has been changed … | **R** — `skein start` on a branch whose derived box name collides with an auto-created review box (`<repo>-pr-<n>`) | `skein start`, cockpit Launch | y — "destroy {name} first if it is finished with, or start the new one under another name" | yes — the placement record disappearing · **seventh pass (SKEIN-1827):** C on the keystroke arm — a start refused before anything changed; either step the line names ends in pressing start again | C |
| `src/fleet/start.rs:1347` | the fleet sandbox cannot see {store}, so box {name} would come up with no store. | **R** — `skein start` for a repo registered after the sandbox's mounts were fixed | `skein start` for a repo whose store is outside the mounts | y — renders the create line and says why remaking is the fix | no — a host act | U |
| `src/fleet/start.rs:475` | {why} — {name} IS running … but it has no hooks or kit, so the board cannot see its turns. Run `skein restart {name}` again{…} | **R** — the provisioning `exec` failing after the session is already up | `skein start` / Launch whose provisioning failed, and `skein attach` or a cockpit reconnect that relaunched a box (`ensure_box_session`, SKEIN-1220) | y — and `what_to_look_at` appends kill-vs-timeout-specific advice | yes — the box-ready probe, a poll skein already has · **seventh pass (SKEIN-1827):** C on the keystroke arm — the line names `skein restart {name}`, which provisions again; provisioning again unasked, minutes of it inside a running box, is a decision this pass did not make | C |
| `src/fleet/resize.rs:328` (`room_to_copy_out`) | copying the boxes out needs about {n} MiB and the host has {m} MiB free … | **R** — `skein save` with host free space below `boxes + boxes/5` MiB | `skein save`, cockpit Save | y — "Freeing space, or `skein stop`ping boxes you do not need, makes room." | yes — free space crossing the threshold; a numeric poll · **seventh pass (SKEIN-1827):** C on the keystroke arm — only `skein save` reaches it (`save_boxes` has no server caller), which has exited; freeing space and running it again is the recovery | C |
| `src/fleet/disk.rs:461` (`stray_advice`) | N directories in {dir} … are neither skein's own nor any box's … if they are yours to delete: rm -rf {paths} | **R** — `skein doctor` above `DISK_FULL_PCT` with orphaned `target-<name>` directories present | `skein doctor` disk section, above `DISK_FULL_PCT` | y — a literal command | yes — the percentage dropping | C |
| `src/fleet/server.rs:495` (`door_refusal`, for the server-start ask; `cockpit_port_advice` was its other caller) | the cockpit's port :{port} in {sandbox} is not held by the doorway, so do not publish it … | **R** — a sandbox image without python3, so the doorway never starts | the cockpit port-publish flow | y — "check `tmux -S {sock} capture-pane -p -t {session}` in the sandbox, or that python3 is present" | yes — `door_settles` at `src/fleet/server.rs:300` is literally that poll, already written · **seventh pass (SKEIN-1827):** C — re-read 2026-12-14: on the server-start arm nothing can change within one server's life. The ask runs once per start (`src/bin/skein-server/main.rs:327`), and the doorway hands the server its socket (`skein::doorway::inherited`, `src/bin/skein-server/main.rs:828`), so a doorway coming to hold the port is a server started again behind it, which asks again. The `cockpit_port_advice` arm was `request_fleet_create`'s, and went after it (SKEIN-1835), so the server-start ask is the one arm left | C |
| `src/fleet/fleetlogin.rs:409` (`share_outcome`) | logged in, but could not hand it to the boxes already running ({why}) — they pick it up when their session next starts | **R** — `skein login` while the sandbox is too busy to answer the share `exec` | `skein login` tail | y — **and it is self-healing by design**, saying so | yes — already | C |
| `src/fleet/resize.rs:253` | there is no box named {name} in {sandbox} — {root} holds no checkout … Nothing was copied out. `skein ls` lists the boxes there are, and `skein save` with no name saves every one that has a checkout (SKEIN-752, 2026-12) | **R** — `skein save <box>` for a name with no checkout under the fleet root | `skein save <box>` | y — the listing, and the save with no name, which takes every checkout on disk and so cannot name one that is not there | no — the person's next keystroke is the recovery | C |
| `src/fleet/resize.rs:264` | no box in {sandbox} has a checkout, so there is nothing to save and nothing to do: no box's work is in there to lose (SKEIN-752, 2026-12) — it said no box was *placed*, which is not what `checkouts_on_disk` counts | **R** — `skein save` with no arguments on a fleet with no checkout on disk | `skein save` | y — says there is nothing to do, which is true: nothing of a box's is at risk | no — nothing to watch for | C |
| `src/fleet/resize.rs:204` | invalid box name {name}: a box name is at most 128 letters, digits, `.`, `_` and `-` … `skein ls` lists the boxes there are. Nothing was copied out. — `box_name_refusal`, the grammar every other box-name refusal gives (SKEIN-752, 2026-12) | **R** — `skein save "bad name!"` | `skein save <bad name>` | y — the grammar and the listing | no — a keystroke | C |
| `src/place/record.rs:433`, `src/fleet/resize.rs:421` | listing {dir}: {io error} — make it readable by the user skein runs as (`unlistable`, SKEIN-752, 2026-12) | **R** — `places/` or the fleet root unreadable | through `placed_boxes` (SKEIN-360) and every caller of it: `destroy_costs`, the board's rows, the per-box limits, the disk sweeps, `skein doctor`'s box-agent line; and `checkouts_on_disk` under `skein save` with no name. **Not "on every `skein save`" through the census, as this cell said**: `save_boxes` lists checkouts on disk and never takes the census (lane placed's correction) | y — the step now rides in the error itself, so every wrapping caller inherits it | yes — and the board, which reads `places/` on every refresh, clears the row by itself once it reads; the CLI paths are a re-run | C |
| `src/fleet/start.rs:2074` | the fleet sandbox reported no usable HOME ({home}); every box command would run with HOME unset and write to the filesystem root, so skein stopped here. skein cannot set it: HOME comes from the sandbox's image … once that is an absolute path, do again what this refused (SKEIN-752, 2026-12) | **R** — a sandbox image with `$HOME` unset; the doc records this having actually fired | any `sandbox_home` caller, through `skein start` and the cockpit's box routes | y — says plainly that skein has no repair, and gives the one-line check whose answer is the condition | yes — one line: the sandbox answering with a non-empty absolute path · **seventh pass (SKEIN-1827):** C — nothing to watch while this sandbox runs: `sandbox_home` asks the sandbox afresh at every call, and HOME is its image's, which changes only with another sandbox. "do again what this refused" is the recovery | C |
| `src/fleet/fleetlogin.rs:238` | login in {sandbox} exited {code}, so nothing was handed to the boxes. `skein login {runtime}` starts it again (SKEIN-752, 2026-12) | **R** — cancel the interactive login | `skein login` | y — the same command; `after_login` runs only on a clean exit, so nothing was half-done | no — a person's own exit, and the next keystroke is the recovery | C |
| `src/fleet/create.rs` (`create_through_warden`, deleted) | creating fleet sandbox {sandbox}: {warden detail} | **X** — `create_through_warden`'s one caller is `request_fleet_create`, whose one production caller is `api_fleet_create`, and no page posted to `/api/fleet/create`: the handler's own doc said no cockpit surface called it since SKEIN-627, the server's route census listed it as unasked, `src/web/next/` has no `fleet/create`, and no `skein` verb reaches it. Only a hand-written POST did (SKEIN-752, 2026-12). **Code DELETED by SKEIN-1826**: the route, `request_fleet_create` and this function went together, so this address is historical. **Dequeued by SKEIN-752 — code KEPT** (2026-12; deleted afterwards by SKEIN-1826) | `heal_fleet` / the warden create path, surfaced by `skein doctor` and the cockpit fleet pane | n — a prefix plus raw detail | yes — `fleet_exists` becoming `Some(true)`; the warden's uncertain outcome is explicitly re-pollable | N |
| `src/fleet/resize.rs:321` | skein: could not measure the space this needs, so it is copying without that check. A box that does not fit is reported below as NOT SAVED, with why (SKEIN-752, 2026-12) | **R** — `df` output missing the keys the parse wants, during `skein save` | `skein save` | y — the lever is the report `cmd_save` prints, one `NOT SAVED` line per box with its reason, and its own refusal names the re-run | no — the save goes on, and its per-box report is the reading | C |
| `src/fleet/start.rs:1740` | skein: {name} is running WITHOUT a memory ceiling ({why}); a runaway build in it can take down every other box in the fleet. — then, by the launcher's reason: `skein restart {name}` for skein's own plan giving it none, or, for the sandbox giving it no cgroup, that no setting of skein's changes that and `skein doctor` names the box until a start writes it a ceiling (SKEIN-752, 2026-12) | **R** — start a box on a host with no cgroup delegation — row 136's condition, at launch | `skein start` | y — the restart where one helps; where none does, says so, as `docs/architecture.md` does | yes — `uncapped_reason` returning `None`, which the board already renders, and the doctor's memory check already reads | C |
| `src/fleet/heal.rs:92` | skein: the cockpit's door is not open in {sandbox} ({e}); a box in this fleet can bind :{port} before skein does … `{doorway pane}` in the sandbox shows why the doorway did not start, and it needs python3 there; the next box start, or a restart of skein's server, opens it again (`door_not_open`, SKEIN-752, 2026-12) | **R** — a sandbox image without python3, at server start or box start | server start / fleet heal / box start — called at `src/fleet/heal.rs:59` and `src/fleet/create.rs:671` | y — where to look, what it needs, and the two acts that run `ensure_fleet_door` again | yes — and retried by skein itself on every box start (`ensure_fleet`) and server start (`heal_fleet`) | C |
| `src/fleet/heal.rs:106` | skein: could not point dockerd at the workload cgroup ({e}); containers in {sandbox} stay outside the ceiling. The next box start, or a restart of skein's server, writes it again, and the dockerd that starts after that keeps its containers inside (`docker_not_pointed`, SKEIN-752, 2026-12) | **R** — dockerd unreachable in the sandbox; seen while probing SKEIN-756 | server start / fleet heal / box start — called at `src/fleet/heal.rs:65` and `src/fleet/create.rs:684` | y — the two acts that write it again, and when it takes effect | yes — retried on every box start and server start | C |
| hosts.rs lines 74 and 91 under src/fleet, a file SKEIN-1671 deleted with SSH | skein: could not pin SSH host keys in {x} ({e}); a box cloning over SSH will fail host key verification | **X** — the file is gone with SSH (SKEIN-1671), and nothing in `src/` writes this sentence now (SKEIN-752, 2026-12). **Dequeued by SKEIN-752 — code already gone** | not reachable today | n | yes — the pinned hosts appearing in the sandbox's known hosts | N |
| `src/fleet/create.rs:253` | skein: could not write the fleet kit ({e}) — the create line below still names it, and the fleet will not put its own door back after a restart until it exists. Fix what that names; `skein doctor` writes the kit again as it prints the line (`kit_not_written`, SKEIN-752, 2026-12) | **R** — the fleet-kit directory unwritable, on every `skein resize` and every `skein doctor`, which prints the create line unconditionally | fleet create rendering | y — every rendering of the line runs `ensure_fleet_kit` first, so the doctor is the retry | no — the person's re-run is the recovery | C |
| `src/fleet/start.rs:1547`, `src/fleet/start.rs:1560` | skein: {name} matches no repository skein knows … Register its repository again (`skein add <git-url> --id <repo-id>` …) and `skein restart {name}` to cover it; `skein stop {name}` meanwhile keeps its checkout · skein: {mount} has a newline in it … Move it to a path without a newline and register it there; skein cannot pass this one to a box (SKEIN-752, 2026-12) | **R** — `skein repos remove <id>` while a box under it still exists, then restart it — `remove_repo` does not check for live boxes. The newline-in-mount arm needs a hand-edited `fleet_mounts` | box launch | y — both now name the act that closes the gap, and the first the stop that limits it meanwhile | yes — the repo record; the mount being renamed. Nothing polls either, and the cover is only set at start · **seventh pass (SKEIN-1827):** **C** — the uncovered arm is watched: the board asks `why_cover_is_stale` of every running box on every refresh, a box born uncovered reads `exposure` once its repository is registered again, and the cockpit offers its Restart for "its repository was added or removed" (`cockpit/src/boxview.mjs:476`); `an_uncovered_box_is_marked_for_restart_once_its_repository_is_registered_again` in `src/fleet/launcher.rs` pins it. The newline arm now names the restart it was missing (a box is given its mounts only as it starts), so it is the keystroke arm | C |
| `src/fleet/start.rs:1678`, `src/fleet/start.rs:1689`, `src/fleet/start.rs:1698`, `src/fleet/start.rs:1709` | skein: {name} is cloning from a mirror that could not be refreshed: {why}. … `git pull` in the box catches it up once that answers · has no write token yet — {problem}. skein tries again every 20 minutes, so once that is put right the box is given one without a restart · could not set {name}'s git identity ({e}) … `skein restart {name}` sets it again, or `git config user.name` and `git config user.email` in the box · came up, but its conversation could not be located ({e}) … `skein restart {name}` looks again once what is in brackets is put right (SKEIN-752, 2026-12) | **R** — all four: the mirror fetch failing, a GitHub App token failing, the git-identity `exec` failing, the transcript realign failing — all on `skein start` | `skein start` | y — each names its catch-up: a pull from the box's own `origin`, the token tick, a restart, which sets the identity and realigns the transcript on every start | the token is watched: `refresh_every_box` runs on the server's 20-minute tick and places it unasked. The other three are the person's next keystroke | C |
| `src/fleet/fleetlogin.rs:207`, `src/fleet/fleetlogin.rs:217`, `src/fleet/fleetlogin.rs:228` | could not read the {rel} login out of {sandbox} ({why}) — the host's kept copy is left exactly as it was … skein reads it again within a minute; if this keeps coming back, the reason in brackets is what to fix · … left alone. (the same) · could not save the {rel} login … skein saves it again within a minute; if this keeps coming back, {path} is what it cannot write · could not restore the {rel} login into {sandbox}: {e}. A box started now may have to sign in; the next box start tries again, and `skein login` signs the fleet in directly (SKEIN-752, 2026-12) | **R** — all four: an in-sandbox exec, read or write failing during a login heal | login sync | y — each says what retries it, and the first three what to fix if it repeats | **yes, and watched**: `heal_logins` reads and saves once a minute (`src/bin/skein-server/main.rs:361`), and every box start restores through `ensure_fleet` | C |
| `src/fleet/start.rs:1750` | skein: could not refresh the launcher in {sandbox} ({e}); {name} starts with whichever copy is already there. `skein restart {name}` refreshes it first, and stops saying why if it still cannot (SKEIN-752, 2026-12) | **R** — `install_launcher`'s write into the sandbox failing, on the relaunch `ensure_box_session` makes | an attach or reconnect that relaunched a box | y — a start runs `ensure_fleet` before it launches, so it is the retry and the diagnosis | yes — the board's `older` cover on a box whose launcher is behind | C |
| `src/fleet/start.rs:1920`, `src/fleet/start.rs:2018` | {name} has a session nothing can enter — {why} — so it is being ended and {name} started again · {name} had no live session, so it was restarted (its work is untouched) | **R** — the sandbox's tmux server cycling under a running session — the code names it "the common cause" | box reattach | y — **these narrate a recovery that already happened.** The pattern the rest of the module should copy. Said through `ensure_box_session_telling`'s sink since SKEIN-1837, so a relaunch made by opening a cockpit terminal says them in that terminal and not on skein-server's stderr | already recovered | C |
| `resize_fleet_inner`, **deleted** | box {name} belongs to no registered repo, so nothing could say where its work came from or put it back — resize aborted with the sandbox untouched | **X** — inside `resize_fleet_inner`, whose body was production-dead: BOTH callers of `resize_fleet` gated on `fleet_lifecycle_refusal` and returned first. **Dequeued by SKEIN-777 — code KEPT** then; **deleted by SKEIN-1811** with the body | not reachable today | **n** — names no verb; `skein add` is never mentioned | yes — the box gaining a repo | N |
| `resize_fleet_inner`, **deleted** | box {name} has no recorded branch to come back on — resize aborted with the sandbox untouched | **X** — same dead body. **Dequeued by SKEIN-777 — code KEPT**; same re-verification, same owner (SKEIN-575). **Removed by SKEIN-1649**: the archive carries the box's checkout, so no branch is needed to bring it back, and with no branch read out of a box's name the refusal would have stopped every box still on its base branch | not reachable today | **n** | yes — a branch being recorded | N |
| `resize_fleet_inner`, **deleted** | could not tell whether {sandbox} was destroyed: {detail} — every box's work is copied out to its own state directory as {run}.tar, and those copies are the only thing that survives the sandbox either way | **X** — same dead body. **Dequeued by SKEIN-777 — code KEPT** then; **deleted by SKEIN-1811** | not reachable today | partly, deliberately — the comment beside it argued "a destroy that may have happened is the one answer no command can be offered for" | yes — `fleet_exists` answering definitively; the uncertainty is exactly a re-askable question | N |
| `src/fleet/resize.rs:402` | {root} holds N checkout(s) that {dir} has no placement record for, so nothing could carry {them} out: {names} | **R** — **not** dead, and this is why reachability is per call site rather than per function: `census_placed_boxes` had two other live callers besides the dead resize, `destroy_costs` (row 146's always-run path) and `save_boxes`. Since SKEIN-1811 deleted the resize, and `save_boxes` moved to `checkouts_on_disk`, `destroy_costs` is its one caller. Trigger: an untracked checkout under the fleet root, then `skein resize` | `census_placed_boxes` runs under `destroy_costs`, where a person does see it, inside `uncounted`'s sentence | y — through `uncounted`, which now says `skein save` copies every checkout on disk, these included (SKEIN-752, 2026-12) | yes — a placement record appearing for each named checkout; nothing polls it, and the save is the step that matters before a destroy | C |
| `resize_fleet_inner`, **deleted** | could not check what Docker is holding ({why}), and a resize destroys /var/lib/docker — resize aborted with the sandbox untouched. | **X** — same dead body as row 174. **Dequeued by SKEIN-777 — code KEPT** then; **deleted by SKEIN-1811** | not reachable today | y — "Restart the daemon and try again, or pass --drop-docker to resize anyway and lose whatever is in there." | yes — dockerd answering | W |
| `docker_refusal`, **deleted** | a resize destroys /var/lib/docker, and it is holding N thing(s) nothing can put back … | **X** — `docker_refusal`'s only production call site was inside that dead body; its other two were in `mod tests`. **Dequeued by SKEIN-777 — code KEPT** then; **deleted by SKEIN-1811**, with `docker_state_at_risk` and `skein resize --drop-docker`, the flag that answered it | not reachable today | y — a full `docker save` line and a `docker run … tar` line, plus "--drop-docker" | yes — the Docker probe emptying | W |
| `src/fleet/disk.rs:460`, `src/fleet/disk.rs:473` | skein could not work out which directories under {dir} are its own … · skein can see no boxes at all … | **X** — confirmed against the survey's own note: `substrate_strays`'s one production reader is `src/health/disk.rs:285`, which does `strays().ok()` and drops the `Err` string. Every other caller is in `mod tests`. **Dequeued by SKEIN-777 — code KEPT**: both `Err`s are the subject of `expect_err` assertions in the module's own tests, so deleting them would delete what a test is about. The row was never on the queue anyway — it carries no verdict | **nobody** — `src/health/disk.rs:189` states outright that "an `Err` from `strays` is silence, not a sentence" | n/a | n/a | — |

## 10. The rest of `src/`

From the 191 production `Err(String)` sites outside `src/bin/`. Excluded as not person-facing, with
the reason: the input-validation one-liners guarding `pub(crate)` writers, whose callers map them —
`src/sandbox.rs:272`, `src/sandbox.rs:287`;
`src/gitgate/credentials.rs:333`,
`src/gitgate/credentials.rs:1505`, `src/gitgate/credentials.rs:1545`; `src/files.rs:105`,
`src/files.rs:112`, `src/files.rs:119`. For the name guards
in `src/fleet/` — `src/fleet/disk.rs:573` and
`src/fleet/create.rs:622` — **cannot tell**: the callers are
in-crate and were not all traced. Two more, the detached session's "invalid session name" guards
in `install.rs` and `server.rs`, are gone: their functions take a checked `util::Name`, so no
string reaches them unchecked and there is nothing left to refuse (SKEIN-537). Six more went the
same way (SKEIN-1841): the box-name guards in `stop_box`, `destroy_box`, `restart_agent_session`,
`start_box`, `list_box_files_in` and `read_box_file_in`. Each of those now takes a
checked name, minted where a route or `skein start|stop|restart|attach` receives the string, and
the mint refuses in the guard's own words. Six more after them (SKEIN-1844): the two `sandbox`
guards this paragraph listed, in `box_write_argv` and `delist_box`, and the four in `fleet/declared`
it listed as **cannot tell**, in `set_box_privileged`, `allow_uncovered`, `declared_write` and
`declared_clear`. Their callers did not need tracing in the end: each function takes a checked
name, minted at the route, the CLI or the directory read the name came from.

That list is derived, not carried (SKEIN-877). On 2026-12-14, after SKEIN-1841, this prints ten
lines: those six and four guards added after the list was written (`10d6160e`, 2026-09-23):

```sh
grep -rn -A1 'valid_name(' src/fleet/ | grep 'return Err('
```

Of those four, one is gated by its caller: `admit_new_box`'s refusal (`src/fleet/names.rs:173`)
is reached in production only from `api_create_box`, which refuses an invalid name itself
before calling it, so no person can be shown it while that check stands. The other three —
`box_cleanables`'s (`src/fleet/clean.rs:139`), `forget_failed_start`'s (`src/fleet/start.rs:967`)
and `record_repo`'s repo-id refusal (`src/fleet/names.rs:85`) — are **cannot tell** for the six's
reason: their callers were not all traced. None of the four has a row. Two the command used to
print are mints now, which it does not match: `save_boxes`'s refusal, whose sentence is
person-facing and has its own row below, and `start_visiting_box`'s.

This paragraph used to name four addresses in the old `src/fleet.rs`, and two
of them held doc comments on the day they were written, so what was meant by them cannot be
recovered; naming every guard of the kind replaces the guess.

| where | what a person sees | reach | reachable how | to do? | watchable? | v |
|---|---|---|---|---|---|---|
| `src/volume.rs:230` | this installation was moved to {target}, and $SKEIN_HOME still points at {home}. Set it and try again: export SKEIN_HOME={target}. Or, if you meant to keep using this one: rm {marker} | **R** — `skein move /new/path`, then run anything with `$SKEIN_HOME` still on the old location | any CLI verb, through `ensure_volume` at `src/bin/skein.rs:64` | y — two labelled branches, both copyable | yes — `$SKEIN_HOME` matching the recorded path · **seventh pass (SKEIN-1827):** C on the keystroke arm — every CLI verb and every server start runs `ensure_volume` and exits on it; nothing is left waiting, and the next one re-reads | C |
| `src/volume.rs:239` | … holds a half-finished move … Delete it and move again, or remove {marker} if you know the copy completed. | **R** — interrupt a `skein move` mid-copy, leaving the MIGRATING marker | the same, after an interrupted `skein move` | y | yes — the marker disappearing · **seventh pass (SKEIN-1827):** C on the keystroke arm — as the row above | C |
| `src/volume.rs:255`, `src/volume.rs:263` | Upgrade skein, or point $SKEIN_HOME at another volume. Reading it anyway would drop every field this binary does not know at the next write. · Use a skein that understands {found}. | **R** — **overturns the mechanical pass, and it took running it.** Since SKEIN-1558 sealing an update writes a higher `VERSION`, and a seal undone by Roll back meets exactly this refusal; before that no code wrote one, but `schema_of` reads a file, and the file is on disk: `printf '2\n' > $SKEIN_HOME/VERSION` and `skein-server` prints this sentence and exits. Which is what a message about "a newer skein" is for | a volume written by a newer or older skein | y | yes — the binary's schema matching · **seventh pass (SKEIN-1827):** C on the keystroke arm — as the rows above | C |
| `src/volume.rs:306` | … skein here would read and write the volume over there — and everything would look fine until that one was deleted. If you moved or copied it here: skein repoint | **R** — `cp -a` a whole `$SKEIN_HOME` elsewhere, outside `skein move`, then run skein there | starting against a copied volume | y — names the verb, which `src/bin/skein.rs:51` deliberately exempts from the guard so it can be run | yes — the recorded path matching · **seventh pass (SKEIN-1827):** C on the keystroke arm — as the rows above | C |
| `src/volume.rs:587` | Move onto an empty directory — merging two volumes is not something this can do safely. | **R** — `skein move` onto a directory that already holds `VERSION`/`config.json`/`repos.json`/`boxes`/`repos` | `skein move` onto a non-empty target | y | no — a keystroke | C |
| `src/volume.rs:608` | the fleet sandbox {sandbox} is up, and its boxes are reading the volume you are moving … This is a job for the host: {line}. The volume does not hold every box's work: checkouts stay in the sandbox. | **R** — unconditionally, on every `skein move`: `fleet_exists(sandbox)` compares that name against `fleet_sandbox()` and `sandbox` came from the same place. **Deliberate, not a defect** — SKEIN-574 made moving the volume an Operation skein reports and never performs, and `src/volume.rs:558` says "the fleet is up, which is now always". Only the grammar reads as a condition | `skein move` with the fleet running | y | no — a host act | U |
| `src/volume.rs:675` | … has {have} free and this needs about {need} … Free some room or choose another target. | **R** — `skein move` onto a filesystem with less free space than the source needs | `skein move` onto a full disk | y | yes — free space crossing the threshold · **seventh pass (SKEIN-1827):** C on the keystroke arm — `skein move` has exited; run again once there is room | C |
| `src/volume.rs:704` | copying to {target} failed, and the half-copy is left in place with its MIGRATING marker so nothing mistakes it for an installation: {stderr} | **X** since the in-fleet rewrite — `cp -a` failing mid-move, but `migrate` refuses first whenever the fleet is up, and skein runs inside it, so the copy is reached by nothing today: the doc on `carry_the_volume_to` says so and calls it the decision (SKEIN-574). Re-read for SKEIN-752 (2026-12) and left, since a step naming `skein migrate` would name a command that refuses. **Dequeued — code KEPT** | `skein move` | **n** — states the safety property, offers no move; contrast `src/volume.rs:239`, which does | yes — the marker being removed | N |
| `src/sandbox.rs:387`, `src/sandbox.rs:392` | box {name} is not running; attach/start it before resuming · cannot tell whether box {name} is running; attach/start it before resuming | **X** — gone: deleted by SKEIN-1735 (`9f302e29`). **Dequeued by SKEIN-1827 — code already gone**. Measured as **R** — stop a shared box, then press Continue | the cockpit's Continue button | partly — names an act, not a command | yes — `box_liveness` returning running · **seventh pass (SKEIN-1827):** **gone**: per-box resume and its Continue went with the old page (`9f302e29`, SKEIN-1735) | W |
| `src/sandbox.rs:460` | resume exited {code}{detail}; see {path} | **X** — gone: deleted by SKEIN-1735 (`9f302e29`). **Dequeued by SKEIN-1827 — code already gone**. Measured as **R** — a resume whose child exits non-zero within 500ms | cockpit Continue | partly — points at a file | yes · **seventh pass (SKEIN-1827):** **gone**: as the row above | W |
| `src/sandbox.rs:575` | stop failed (exit {code}): {stderr} | **X** — these words are gone: SKEIN-1200 deleted the line with `$SKEIN_STOP_CMD`, the test seam that ran a shell for a box skein had not placed, and Stop on such a name now refuses with `absent_box_reason` and runs nothing (its ledger entry is historical). **Dequeued by SKEIN-752 — code already gone** (2026-12) | cockpit Stop, `skein stop` | **n** | yes — `box_liveness` returning stopped | N |
| `src/sandbox.rs:781` | teardown failed (exit {code}): {stderr} | **X** — gone the same way, with `$SKEIN_DESTROY_CMD` (SKEIN-1200; its ledger entry is historical). **Dequeued by SKEIN-752 — code already gone** (2026-12) | cockpit Destroy, `skein destroy` | **n** | yes — the sandbox no longer being listed | N |
| `src/tracking.rs:1248`, `src/tracking.rs:968` | the gateway at {url} could not be reached ({status}) — the mint's adds: check that address in Settings → Work tracking, then wire the box up again (SKEIN-752, 2026-12) | **R** — Settings → Work tracking → revoke with the gateway unreachable | Settings → Work tracking, a box's Wire up | y — the mint names the address and the page; a revoke's callers each add theirs: `retire_minted` queues it and says skein will try again, a destroy says to revoke the agent at that gateway by hand | yes, and for a queued revocation it is: `retry_pending_revocations` runs on the server's tick | C |
| `src/tracking.rs:919` | the {label} connection has no gateway URL yet — add it in Settings → Work tracking — `no_gateway_url`, for the mint and the box's wiring (SKEIN-752, 2026-12) | **R** — save a connection with a token and no gateway — the cockpit's own label calls that a supported state — then press Track work | cockpit work-tracking panes | y — the page, as the missing-token sibling already said | yes — the config gaining a URL · **seventh pass (SKEIN-1827):** C on the control arm — Wire up stays offered beside the reason, and the fix is the person's own, on Settings → Work tracking | C |
| `src/tracking.rs:1033` | no Plane token stored for {label} — add one to that work-tracking connection | **R** — the same with the halves swapped: a gateway and no token | the same panes | y — the model its two siblings should follow | yes · **seventh pass (SKEIN-1827):** C on the control arm — as the row above | C |
| `src/tracking.rs:1039` | {name} is not running, and a box is wired up while it runs: start it with `skein start {name}` or by opening it in the cockpit, then wire it up again (SKEIN-752, 2026-12) | **R** — press Track work against a box that is not running | cockpit box registration, docs apply | y | yes — `box_liveness` · **seventh pass (SKEIN-1827):** **C, watched** (SKEIN-1827) — Wire up is held back and says "start it first" while the board reads the box stopped (`trkBoxWire`), and every read of the box list now redraws it (`boxWireOnBoard`, `src/web/next/box-settings.js`), so it is offered the moment the box runs. This refusal is the race behind it. `tests/ui/next-tracking.mjs` checks "Wire up held back for a stopped box is offered once the board reads it running, with no reopening" | C |
| `src/tracking.rs:1134` | token written, but registration did not confirm{detail} — the box can still be registered by hand against {url} | **R** — Track work on a box whose `.claude` store predates the sync installer | box registration, partial success | y — names the fallback | yes — a confirming re-registration · **seventh pass (SKEIN-1827):** C on the keystroke arm — the box now reads wired, and Wire up offers "Mint a new token", which registers it again | C |
| `src/tracking.rs:327` | {users} still {uses} it — point {them} at another connection first | **R** — Settings → Work tracking → Remove on a connection a repo still selects | removing a connection in use | y | no — a keystroke | C |
| `src/tracking.rs:150` (+ `src/repos/list.rs:97`) | reading {path}: {e} | **R** — truncate or hand-edit `connections.json` or `repos.json` into unparseable JSON | nearly every command, on an unparseable `repos.json` or `connections.json` | y — re-read for SKEIN-752 (2026-12): the raw words are never what a person is handed. Every caller wraps them — `load_repos` and `load_connections` once per process, the two `unreadable_refusal`s and the connection choice — and each ends "Fix or move the file", or "fix or move that file, then try again" | yes — the file parsing · **seventh pass (SKEIN-1827):** C on the keystroke arm — every command reads the file afresh | C |
| `src/gitgate/mint.rs:490`, `src/gitgate/mint.rs:501` | no GitHub App configured: set one up on an identity under Settings → GitHub identities · the GitHub App ID must be the numeric id, not {id} — set the App up again on its identity | **R** — leave the GitHub App ID blank (the default), or type non-digits into it — the field has no validation | Settings → GitHub App | y | yes — the setting arriving · **seventh pass (SKEIN-1827):** C — read afresh by every caller: the identities page asks `app_problem` on each load (`src/bin/skein-server/git.rs:75`), and setting the App up refreshes every box behind its answer (`api_github_app_setup`) | C |
| `src/gitgate/mint.rs:507` | the GitHub App key is not at {key}: set the App up again on its identity under Settings → GitHub identities, with its private key | **R** — set a valid App ID before putting the key at `~/.skein/github-app.pem` | the same | y (SKEIN-752, 2026-12) | yes — the file appearing at that path · **seventh pass (SKEIN-1827):** **C, watched** — an App id with no key is `ScopeStatus::Unusable`, an Inbox row the health poll asks on every tick, and it goes on the tick after the key is there; `the_apps_missing_key_clears_from_health_once_it_is_there` in `src/health/sandbox.rs` pins it | C |
| `src/gitgate/mint.rs:102` | could not sign the App JWT: {stderr}. The App's private key cannot be used: set the App up again on its identity under Settings → GitHub identities, with a key its settings page on GitHub makes under Private keys | **R** — a corrupted key at the configured path — existence is checked, validity is not | any token mint, so any push or PR from a box | y (SKEIN-752, 2026-12) | yes — a subsequent mint succeeding · **seventh pass (SKEIN-1827):** **C, watched** — the server mints for every box on its twenty-minute tick (`refresh_every_box`), and setting the App up again refreshes every box at once (`api_github_app_setup`) | C |
| `src/gitgate/mint.rs:863` | could not withdraw {failures}. Delete those files by hand: until they go, the box can still use them | **R** — a token path that cannot be removed — permission, or a read-only mount | credential withdrawal from the cockpit | y (SKEIN-752, 2026-12) | yes — the token files being absent from the box state directory · **seventh pass (SKEIN-1827):** **C, watched** (SKEIN-1827) — every refresh withdraws what is still there, and the server refreshes every box every twenty minutes; the sentence now says so, and by hand is only sooner. `a_withdrawal_that_could_not_finish_is_finished_by_the_next_refresh` in `src/gitgate/mint.rs` pins it | C |
| `src/files.rs:179` | the box could not read that ({other}) | **X** — the guest script this binary sends prints only `OK`, `ESCAPE`, `NOTDIR` or `NOTFILE` after `SKEIN_FS`, and a banner printed before the status line is refused one step earlier, at the prefix ("the box did not answer with a listing", `src/files.rs:164`). **Dequeued by SKEIN-752 — code KEPT** (2026-12): the `match` needs an arm for a word it does not know | the cockpit file browser | **n** — surfaces an opaque token | none — the token is the box's | N |
| `src/files.rs:170`, `src/files.rs:175` | not a directory: nothing is there now, or it is a file. Open the folder above it again to see what is · not a file: nothing is there now, or it is a folder. Open its folder again to see what is (SKEIN-752, 2026-12) | **R** — browse a path the agent deletes or replaces underneath | the /next box's Files, which shows the first line of a refusal | y — the page's own act | no — reading the folder again is the recovery | C |
| `src/files.rs:167`, `src/files.rs:305`, `src/files.rs:345`, `src/files.rs:393`, `src/files.rs:452` | path escapes the workspace · not a directory · not a file · invalid path — the guest's ESCAPE, and the host-side reads, which SKEIN-752's change left | **X** through the page — the /next Files tab asks only for the whole box (`?scope=box`, `src/web/next/box-files.js:60`), whose root is empty, so the guest's containment reads every absolute path as inside (`src/files.rs:69`) and ESCAPE cannot come back; the host-side arms are the checkout scope's, which no page asks for; and the page's own `filesResolve` takes `..` out before an "invalid path" could. R only for a request sent by hand. **Dequeued by SKEIN-752 — code KEPT** (2026-12) | none through the page | n | no — input | N |
| `src/repos.rs:1035`, `src/repos.rs:1114`, `src/repos.rs:1367` | mirroring {from}: {stderr} · fetching {id}: {stderr} · fetching {refspec} of {id}: {stderr} | **X** — these words are gone: SKEIN-951 and SKEIN-954 replaced all three with `git_refusal`, which names the repository, the credential files skein read and where to store one (each ledger entry is historical, and says so). **Dequeued by SKEIN-752 — code already gone** (2026-12) | a box start's log | **n** — raw git stderr, as measured | yes — a subsequent fetch succeeding | N |
| `src/repos/mirror.rs:148` | {id} has nothing to mirror from: its record in {repos.json} has no address. Put the repository's address back as its `source` there, and the next box start makes the mirror from it (SKEIN-752, 2026-12) | **R** — only by hand-editing `repos.json` to blank a `source`: `registrable_source("")` is false, so `add_repo` refuses one earlier, and the cockpit has no editable source field | a box start's log, and the server's | y — the file, since a hand edit is the only way here | yes, and it is: every read asks for the mirror again, and the next box start clones it from the address | C |
| `src/repos/mirror.rs:375` | the mirror at {path} has no readable HEAD — an empty repository, or a mirror that did not survive its clone. An empty one is read once something is pushed to its default branch and a box start fetches it; otherwise remove {path} … — so skein clones it again at its next read (SKEIN-752, 2026-12) | **R** — kill `git clone --mirror` after `HEAD` and `objects` exist, or add an empty repository, then read it; it reaches the server's log through `Tree::open`, and the repo page's kinds read carries it as `unread` and draws nothing of it | the server's log | y — one step for each cause: a box start fetches the mirror, and a half-made one passes `mirror_is_made` for ever, so only removing it gets a new clone | yes, and it is: every read opens the mirror again | C |
| `src/repos/add.rs:144` | {source} is a path, and skein registers repos by remote … Give the remote instead — `git -C {source} remote get-url origin` prints it. | **R** — `skein add /local/path` | `skein add <path>` | y — hands over the command that produces the right argument | no — a keystroke | C |
| `src/repos/add.rs:16` | unsupported runtime {runtime}; available: {list} | **R** — `skein add <url> --agent bogus` | `skein add --agent <typo>` | y — the list, which `src/bin/skein.rs:2191` and `src/bin/skein.rs:2386` omitted until SKEIN-752 | no — a keystroke | C |
| `src/repos/list.rs:337` | {id}'s per-pull-request triggers could not be read ({why}), so this would have replaced every one of them with a single entry. Nothing has been changed. | **X** — gone: the per-pull-request triggers were deleted with the engines, and this message with them (SKEIN-1787; its ledger entry is historical). **Dequeued by SKEIN-752 — code already gone** (2026-12) | none | **n** — an excellent "nothing changed" guarantee with no next step | yes — the override file parsing | N |

## 11. The warden

The warden is the most consistently well-worded surface in the tree: most of its refusals explain
the rule they are enforcing, and several print the allow-list. Its gap is different from everyone
else's — it is the one component whose failures are *most* watchable (a terminal appearing, a
secret path becoming writable, an outstanding turn releasing) and where **nothing watches at all**.

`warden/src/wire.rs` is excluded: its eleven terse refusals (`warden/src/wire.rs:115`, `warden/src/wire.rs:121`,
`warden/src/wire.rs:125`, `warden/src/wire.rs:132`, `warden/src/wire.rs:138`, `warden/src/wire.rs:141`, `warden/src/wire.rs:152`,
`warden/src/wire.rs:162`, `warden/src/wire.rs:170`, `warden/src/wire.rs:173`, `warden/src/wire.rs:178`) answer a malformed HTTP request and reach a client, not a
person.

| where | what a person sees | reach | reachable how | to do? | watchable? | v |
|---|---|---|---|---|---|---|
| `warden/src/doer.rs:78` | {what} for {sandbox} was not run: this warden has no approval surface, and a privileged host command needs a human at the host to confirm it (architecture §8.1). Operation {id}. Start skein-warden again from a terminal a person can answer at. (SKEIN-752, 2026-12) | **R** — `nohup skein-warden &` — no controlling terminal selects `Unattended` — then any Launch | pressing Launch against a warden started with no controlling terminal | y — the act `warden/src/main.rs:174` names at boot, now in the refusal too; and skein carries every refusal into a prompt with the command to run by hand (`src/warden_client.rs:1248`) | no — the console is chosen once, at start, so nothing in this warden can see a terminal arrive | U |
| `warden/src/serve.rs:179` | this warden has no secret to check against ({path}), so it refuses everything — it mints one at start when that path is writable | **R** — make the warden's secret path unwritable before it starts, then send any request | every request, on a warden whose secret path is unwritable | y — names the path and the restart | yes — the path becoming writable; nothing retries the mint after start · **seventh pass (SKEIN-1827):** C on the keystroke arm — the warden is restarted with the path fixed. Minting on a later request instead is a change to the warden's secret handling, left for a decision | C |
| `warden/src/serve.rs:189` | this warden does not know who is asking — … (architecture §9.5 R5). This warden reads {path}; skein reads `$SKEIN_HOME/warden/secret`, or `$SKEIN_WARDEN_HOME/secret` where that is set. Where those are not one file, start the warden again with skein's `$SKEIN_HOME` (SKEIN-752, 2026-12) | **R** — point skein at a different volume from the one the warden started with | skein and the warden pointed at different volumes; every warden-backed button fails | y — the two paths, as `secret()` in `src/warden_client.rs` derives skein's, and the restart `warden/src/main.rs:126` names at boot | yes — the two volumes agreeing, and every request re-reads the secret; nothing re-reads the warden's copy after start, so the restart is the step · **seventh pass (SKEIN-1827):** C on the keystroke arm — skein re-reads its own copy on every request; the warden's is read at start, and the restart is the step the line names | C |
| `warden/src/serve.rs:287` | this warden was built without `{cap}`. Nothing can turn it on: the doer is not in the binary (architecture §8.3). A skein-warden built with its default features has it — `cargo build --release -p skein-warden` — and is the one to start instead. (SKEIN-752, 2026-12) | **R** — a warden built without the capability the button needs | pressing Launch or Destroy against a reduced-capability warden | y — every capability is a default feature (`warden/Cargo.toml`), so the default build is the step | no — a compile-time fact | U |
| `warden/src/serve.rs:676` | {name} is not a sandbox name — letters, digits, `.`, `_` and `-`, up to 128 of them, and not beginning with `-` | **R** — `POST /v1/create` with a sandbox name carrying an illegal character or a leading `-` | a malformed sandbox name | y — the grammar, which `src/bin/skein-server/boxes.rs:41` and its sixteen siblings omitted until SKEIN-752 | no — a keystroke | C |
| `warden/src/serve.rs:683` | the {cap} for {name} carries N arguments, and more than {MOST_ARGS} is more than an approval can put in front of a person | **R** — the same with `args` longer than `MOST_ARGS` | an over-long argv | partly | no | C |
| `warden/src/serve.rs:692`, `warden/src/serve.rs:724` | an argument of the {cap} for {name} cannot be shown as what it is, so it cannot be approved: {arg} · the value of `{key}` cannot be shown as what it is … | **R** — an `args` or `env` value over `LONGEST_VALUE`, or with unreadable bytes | an unrenderable argument | partly — names the offending argument | no | C |
| `warden/src/serve.rs:707` | `{key}` is given twice, and `sbx` would take the last one — so what ran would not be the first thing on the line that was approved | **R** — an `env` array repeating a key | a duplicated flag | y | no | C |
| `warden/src/serve.rs:713` | this warden does not pass `{key}` to a {cap}. The environment decides what a relative program name resolves to, so it is an allow-list and not a filter: this one takes {list} | **R** — an `env` key outside `env_a_doer_may_carry` | an unlisted environment key | y — prints the allow-list | no | C |
| `warden/src/serve.rs:749` | the approval for this {cap} would be N bytes of text, and more than {LONGEST_APPROVAL} is more than a person can be asked to read to the end — the operation id they have to type is at the bottom of it | **R** — `args`/`env` whose rendered approval exceeds `LONGEST_APPROVAL` | an over-long approval | y — names both sizes | no | C |
| `warden/src/serve.rs:303` | this warden has no `approved` field, and adding one to the request would not create it: approval is a fact the approving side writes, confirmed by a human at the host (architecture §8.1). {error} | **R** — a body carrying an extra `"approved": true` — `Asked` is `#[serde(deny_unknown_fields)]` | a malformed request | y | no | C |
| `warden/src/serve.rs:220` | this warden serves /v1/fleet, /v1/audit, /v1/create, /v1/destroy, /v1/publish and /v1/unpublish | **R** — request any path outside `/v1/{fleet,audit,create,destroy,publish,unpublish}` | a wrong path | y — lists the surface | no | C |
| `warden/src/serve.rs:251` | the sandboxes could not be listed: {why}. `sbx ls --json` on this host asks the same question by hand, and the warden asks again each time it is asked — `sightings::ASK_BY_HAND`, which `undone`'s "could not be listed, so whether {sandbox} is there is not known" ends with too (SKEIN-752, 2026-12) | **R** — the host's `sbx ls --json` wedged while the cockpit polls `/v1/fleet` | the cockpit polling the warden's fleet view with a wedged `sbx` | y — the same question by hand | yes — `sbx ls --json` answering, and it is already polled, so recovery happens in practice | C |
| `warden/src/flooding.rs:51` | another operation is already waiting for a person at the host: {operation}. One at a time, deliberately (architecture §8.5) — ask about that one, or wait for it. | **R** — press Launch again while the first approval prompt is still up | pressing Launch while an approval is on screen | y — and the doc at `warden/src/flooding.rs:47` states the rule: "'slow down' without an alternative is how a client ends up retrying in a loop" | yes — the outstanding turn releasing. The clearest wait-for-the-condition case in the warden · **seventh pass (SKEIN-1827):** C on the keystroke arm — the refusal answers a press, and the press again once the person has answered the prompt on screen is the recovery | C |
| `warden/src/flooding.rs:55` | more than N operations were proposed in a minute, which is more than a person can confirm one at a time (architecture §8.5). Nothing was run. Every request counts, refused ones too: ask nothing for a minute, and the next one is let through. (SKEIN-752, 2026-12) | **R** — POST create/destroy faster than the per-minute cap | a client in a loop | y — the window is the last sixty seconds of arrivals, refused ones included (`Doorway::enter_at`), so a minute's silence empties it | yes — the rate window rolling forward, which a `Retry-After` would make machine-actionable · **seventh pass (SKEIN-1827):** C on the keystroke arm — a minute's quiet empties the window by itself, and the next press goes through | C |
| `warden/src/approval.rs:150` | {what} was refused at the host: the operation id was not confirmed. Operation {id}. | **R** — type anything but the operation id at the approval prompt — a person's deliberate no | typing anything but the id at the warden's prompt | n at the point of refusal — the coaching is only in the prompt at `warden/src/approval.rs:104` | no, correctly — this is a person's deliberate "no", and retrying re-asks by design | U |
| `warden/src/approval.rs:143`, `warden/src/approval.rs:134`, `warden/src/approval.rs:137` | the answer could not be read, so nothing was approved: {e} · the approval could not be shown: {e} — each now ending: This warden's terminal is not answering, so nothing can be approved through it: start skein-warden again from a terminal a person can answer at (SKEIN-752, 2026-12) | **R** — close the host terminal while a prompt is displayed | a tty read or write failing while the prompt is up | y — the console is opened once, at start, so a restart is the only way to a working one | no — nothing in this warden reopens its terminal | U |
| `warden/src/outcome.rs:375` | {why} — and the warden could not release {path} ({e}), so asking again will be answered with this rather than put to a person. Nothing ran: deleting that file by hand lets the next request be put to a person (SKEIN-752, 2026-12) | **R** — make the claim file's directory unwritable between the claim and the cleanup | a refusal whose claim file could not be removed | y — this is the `Did::Never` arm, so the claim records nothing that happened | yes — the claim file disappearing; the next request re-claims · **seventh pass (SKEIN-1827):** C on the keystroke arm — the next request reads the claim afresh; the deletion is a host act | C |
| `warden/src/outcome.rs:392` | {id} ran, and recording that failed — treat it as undecided: {e} | **R** — the doer's command succeeds and the outcome write then fails — disk full, permission revoked | a filesystem failure after the command already ran | partly — a next step for a client, not for a person | no — it correctly refuses to guess | U |
| `warden/src/outcome.rs:512` | {path} is unreadable ({e}) — refusing to run, because an operation whose record cannot be read may already have happened. Check on the host whether it did — `sbx ls` lists the sandboxes there — then move that file aside, and the next request for it is put to a person, who decides (SKEIN-752, 2026-12) | **R** — hand-corrupt an outcome record, then ask about that operation id | a corrupt outcome record | y — with the record gone the id is claimed afresh and put to a person, so nothing runs on the warden's guess | yes — the record becoming parseable or going · **seventh pass (SKEIN-1827):** C on the keystroke arm — the next request reads the record afresh; the check is a host act | C |
| `warden/src/doer.rs:764`, `warden/src/doer.rs:771` | could not run `sbx`: {e}. The warden runs the `sbx` on its own PATH, so start it again from a shell where `sbx` runs (SKEIN-752, 2026-12) · `sbx {argv}` exited {code}: {stderr} | **R** — an approved operation where `sbx` is missing from PATH or exits non-zero | an approved operation that then fails in `sbx` | y — re-read for SKEIN-752's sixth pass (2026-12): neither reaches a person alone. A failed command is `happened() == Some(false)`, which `perform_through` turns into a prompt (`src/warden_client.rs:1248`): the command to run by hand, why, what declining costs, and "The warden was asked first:" with this line after it (`Prompt::render`, `src/warden_client.rs:1181`). What sbx refused is sbx's to say | no — a genuine failure of the thing asked for, on the host | U |
| `warden/src/doer.rs:333`, `warden/src/doer.rs:345`, `warden/src/doer.rs:350`, `warden/src/doer.rs:547`, `warden/src/doer.rs:563` | {argv} does not begin with the `create` verb · passes no `--name`, so sbx would name the sandbox after the agent and the working directory instead · would run as {names} — sbx takes the last `--name` … · the unpublish … is not exactly `ports <sandbox> --unpublish <mapping>` | **X** — settled for SKEIN-752's sixth pass (2026-12): skein's own builders always produce the shape. `create_argv` begins `create --name <sandbox>` (`src/fleet/create.rs:30`) and appends only flags, `shell` and mount paths, and its sandbox is the one the `Act::Create` is sent for; `Warden::unpublish` builds exactly `ports <sandbox> --unpublish <mapping>` (`src/warden_client.rs:547`). So only a hand-crafted request holding the warden's secret reaches these, and they are aimed at whoever wrote it. **Dequeued by SKEIN-752 — code KEPT** | **not established** — these are aimed at a skein developer and surface as 400 bodies in the cockpit | partly — they explain why, and the last names the required shape | no | N |
| `warden/src/main.rs:62` | skein-warden: could not listen on port {port} at {wanted}: {e}. If another skein-warden already holds it, that one is serving and this one is not needed; otherwise start this one with SKEIN_WARDEN_PORT set to a free port, and its start line says what skein needs to find it — `serve::could_not_listen`, then exits (SKEIN-752, 2026-12) | **R** — start a second warden on the same port | starting a warden on a taken port | y — both cases, and the start line at `warden/src/main.rs:150` gives the `SKEIN_WARDEN` export for a moved port | no — a warden that exited watches nothing | U |
| `warden/src/main.rs:126` | skein-warden: volume {v} (from $SKEIN_HOME) — skein must be pointed at the same one, or every request is refused for a mismatched secret; the record is at {r} | **R** — start the warden with `$SKEIN_HOME` set — unconditional on that, and informational rather than a fault | warden start | y | yes — the two volumes agreeing · **seventh pass (SKEIN-1827):** C — a startup line saying where the volume is; nothing has failed and nothing waits on it | C |
| `warden/src/main.rs:150` | skein-warden: this is not where skein looks by default — export SKEIN_WARDEN=127.0.0.1:{bound} for skein and skein-server, or they keep asking {where} | **R** — start it with `$SKEIN_WARDEN_PORT` set to anything but the default | warden start on a non-default port | y — the exact command | yes · **seventh pass (SKEIN-1827):** C on the keystroke arm — the export is the person's, and skein reads it at its next command | C |
| `warden/src/main.rs:162` | skein-warden: NO SECRET at {path} — it could not be read or minted, so every request is refused. Fix the path and restart. | **R** — row 215's precondition, at the startup banner | warden start with an unwritable secret path | y | yes — the path becoming writable · **seventh pass (SKEIN-1827):** C on the keystroke arm — as `warden/src/serve.rs:179` | C |
| `warden/src/main.rs:174` | skein-warden: no controlling terminal, so there is nobody to approve anything and every doer refuses. Run it where a person can answer it. | **R** — row 214's trigger, at the startup banner | warden start under a supervisor | y — the operator-facing half of `warden/src/doer.rs:78` | yes — a terminal appearing · **seventh pass (SKEIN-1827):** C on the keystroke arm — a running process does not gain a controlling terminal, so starting it where a person can answer is the recovery | C |
| `warden/src/audit.rs:99` | skein-warden: could not move {a} to {b} ({e}) — it is on the volume, which skein can write, so delete it once you have kept what you want from it | **R** — make the audit rotation target unwritable | an audit rotation failure | y | yes — the file disappearing · **seventh pass (SKEIN-1827):** C — nothing waits on the file: rotation carries on, and the line is tidying | C |
| `warden/src/secret.rs:150` | skein-warden: could not move the secret from {a} to {b} ({e}) — a fresh one will be minted there, and the file left behind should be deleted: it is outside the volume's cover | **R** — make the new secret path's directory unwritable during a volume-root migration | secret migration failure | y — re-read for SKEIN-752 (2026-12): the line already names the file to delete, and skein reads the new path, so the fresh secret pairs by itself | yes — the file left behind disappearing · **seventh pass (SKEIN-1827):** C — nothing waits on the file: the fresh secret pairs by itself, and the line is tidying | C |
| `warden/src/sightings.rs:148`, `warden/src/sightings.rs:70`, `warden/src/sightings.rs:84` | it did not answer within {n}s · `sbx ls --json` did not print JSON ({e}): {clip} · `sbx ls --json` printed {clip} — never shown alone: both callers of `look`, the fleet view and `undone`, end them with `ASK_BY_HAND` (SKEIN-752, 2026-12) | **R** — replace `sbx` with a stub that sleeps past the timeout, prints non-JSON, or prints JSON of the wrong shape | a hanging or foreign `sbx` | y — through the wrappers | yes — `sbx` answering | C |

---

## 12. Rows the survey lacked, as SKEIN-752's fixes found them (2026-12)

[§0](#0-how-this-was-enumerated)'s enumeration was re-run on 2026-12-12, and the counts it gave
are what `37cf40a3` (2026-12-12) prints: 36 `unsatisfied`, 34 `unknown`, 19 and 30 in
`src/bin/skein.rs`, 51 `eprintln!` and 36 `StatusCode` bodies in what is now the
`src/bin/skein-server/` directory, 49 in the warden, 24 in `src/board.rs`, 183 flat `src/*.rs`
returns and 43 in `src/fleet/`. They are not today's. On 2026-12-14 the same lines print 35, 16,
20 and 25, 59 and 15, 49, 36, 161 and 43. §0's globs do not reach `src/repos/`, `src/gitgate/`
or `src/volume/`, which is where adding, moving and giving a repo an identity now live, so the
fixes enumerated those families file by file instead:

```sh
awk '/^#\[cfg\(test\)\]/{exit} /Err\((format!\(|")|map_err|ok_or|eprintln!/{print FILENAME":"FNR}' \
  src/repos/*.rs src/gitgate/*.rs src/volume/*.rs src/fleet/start.rs
```

Rows whose code is gone are not dropped from the sections above: each is declared historical in
`docs/line-cites.toml` with its reason, because the row is the record of what was wrong.

The rows below are the refusals those families had that named no next step, each fixed by the
change that added the row. Every one was **N** before it.

Two of the add family's were left then, in `src/repos/mirror.rs`, whose fetch another change was
rewriting: "{id} has nothing to mirror from" and "… has no readable HEAD". A later pass of
SKEIN-752 gave each its step, and §10's rows for both say what they say now. The kinds
refusal, `src/repos/kinds.rs:104`, was read and left: it lists the kinds there are, and the repo
page offers only those, so the list is the step.

| where | what a person sees | reach | reachable how | to do? | watchable? | v |
|---|---|---|---|---|---|---|
| `src/repos/list.rs:24` | no repo with id {id}: `skein repos` lists the ones this machine holds — one sentence for every lookup of a repo by id, in the repo list, the move, the kinds, the pack and the identity page | **R** — any of them given an id this machine does not hold | `skein bring-back <typo>`, `skein send-repo <typo>`, a page read before the repo was removed | y | no — a keystroke | C |
| `src/repos/moved.rs:211` | {id} was not moved from here, so it runs here already and there is no copy of it to bring back or delete: `skein repos` lists it | **R** — `skein bring-back` or `skein delete-copy` of a repo never moved | the same | y | no — there is nothing to recover | C |
| `src/repos/list.rs:637` | {id} was already moved to {to}, so it is not moved again from here: move it from there, or run `skein bring-back {id}` to run it here again first | **R** — move a repo whose move has arrived | the repo page's Move, or `skein send-repo` | y | yes — the repo's move record clearing · **seventh pass (SKEIN-1827):** C on the keystroke arm — a press refused in the move dialog, which reads the plan afresh each time it opens | C |
| `src/repos/list.rs:644` | {id} is already moving to {to}. `skein unarchive {id}` calls that move off; then move it again | **R** — move a repo to a second place while the first move is pending | the same | y | yes — the same · **seventh pass (SKEIN-1827):** C on the keystroke arm — as the row above | C |
| `src/volume/repo.rs:250` | this installation was moved to {moved}, so what is here is the old copy. Set SKEIN_HOME to it and run this again | **R** — `skein send-repo` on the volume a whole-skein move left | the same | y — as the whole skein's send already said | no — the variable is the person's shell | U |
| `src/volume/repo.rs:256`, `src/volume/send.rs:899` | {home} holds a half-finished move … Delete it and move again, or remove {marker} if you know the copy completed | **R** — a pack or send on a volume an interrupted move wrote into | the same | y — as `src/volume.rs` already said | yes — the marker going · **seventh pass (SKEIN-1827):** C on the keystroke arm — a command that has exited | C |
| `src/volume/repo.rs:776`, `src/volume/repo.rs:788`, `src/volume/repo.rs:953` | names the repo … not a usable id · names the box … not a box of {id} · refused: {why} — each now: Pack it again on the machine it left, with `skein send-repo`, and import that file | **?** — a file damaged or edited between machines; settled by importing a hand-edited bundle | `skein receive-repo` | y | no — the act is on the other machine | U |
| `src/volume/repo.rs:878` | the free space at {dir} could not be read … Check that it exists and its disk is mounted, then import again | **?** — `df` failing on the target; settled by an import onto an unmounted path | `skein receive-repo` | y | yes — the reading succeeding · **seventh pass (SKEIN-1827):** C on the keystroke arm — `skein receive-repo` has exited | C |
| `src/util.rs:1822` | invalid box name {name}: a box name is at most 128 letters, digits, `.`, `_` and `-`, and may not begin with `-` or `.` or hold `..`. `skein ls` lists the boxes there are — the library's twenty-one sites, and the server's seventeen (§6) | **R** — `skein start`, `restart`, `stop` or a file or transcript read with a name that cannot be one | the CLI with a typo | y | no — a keystroke | C |
| `src/place/record.rs:480` | skein has not placed a box called {name} … `skein ls` lists the boxes there are | **R** — any box command on a name never started | the same | y | no — a keystroke | C |
| `src/fleet/start.rs:458`, `src/fleet/start.rs:1506` | box {name} was not placed, so this start stopped: run `skein start {name}` again | **?** — the placement record going between a start's two reads of it | a start | y | yes — the record reappearing · **seventh pass (SKEIN-1827):** C on the keystroke arm — a start refused; the line names it again | C |
| `src/sandbox.rs:305`, `src/sandbox.rs:1081`, `src/sandbox.rs:874` | no box named {name}: `skein ls` lists the boxes there are · box {name} is not running: start it with `skein start {name}`, then try again · the first task has a NUL character in it … Take it out and make the box again | **R** — a file write to a box never placed; a restart of a stopped box; a first task pasted with a NUL | the cockpit's file upload, restart and new-box dialog | y | the second: yes — the box running | C |
| `src/gitgate/identities.rs:197` | there is no identity {id} any more: Settings → GitHub identities lists the ones skein has — one sentence for the eight lookups of an identity by id, in identities, the listing and the App setup | **R** — act on an identity from a page read before it was removed | Settings → GitHub identities, left open in a second tab | y | no — reading the list again is the recovery | C |
| `src/gitgate/identities.rs:1014` | {id} is not one of your GitHub identities, so {repo} keeps the one it had. Choose one Settings → GitHub identities lists | **R** — the same, from a repo's identity choice | the repo page's GitHub identity | y | no — a choice | C |
| `src/gitgate/appsetup.rs:206` | This private key is App {n}'s, not App {id}'s. Nothing was kept. Give App {id}'s own key, which its settings page on GitHub makes under Private keys | **R** — paste a key of another App | Settings → GitHub identities → set up the App | y | no — a paste | C |
| `src/repos/add.rs:345` | skein names a repo after the last part of its address, and {source} has none to name it by, so nothing was added. Give the repository's own address … or name it yourself: `skein add {source} --id <name>` — it said "could not derive a repo id — pass one explicitly", which the add dialog cannot do: it sends no id | **R** — `skein add https://host/owner/.git`, or the same address pasted into the add dialog | `skein add`, the /next add dialog's address | y — both ways, the dialog's and the CLI's | no — a keystroke | C |
| `src/repos/add.rs:358` | {source} could not be set as where {id}'s mirror fetches from ({git}) … `git -C {mirror} remote set-url origin {source}` on the fleet is what failed; once it succeeds, add {id} again | **?** — `git remote set-url` failing on a kept mirror, a locked or unwritable config; settled by locking the mirror's config during a re-add | adding again a repo removed with its mirror kept | y — the command that failed, whose success is the condition | yes — the mirror's `origin` reading the address, which `origin_as_configured` already reads · **seventh pass (SKEIN-1827):** C on the keystroke arm — an add refused; the line names the add again | C |
| `src/repos/local.rs:122` | setting {key} in {config}: {git}. skein will not leave a master copy … — then the git command that failed, to run on the fleet; once it succeeds, do again what this refused | **R** — a master copy whose `config` git cannot parse, at an add or at a box start (`src/fleet/start.rs:1649`) | adding a machine-only repo, starting one of its boxes | y — the command that failed | yes — the two keys reading `true` · **seventh pass (SKEIN-1827):** C on the keystroke arm — the line names doing it again | C |
| `src/repos/local.rs:477` | {folder} is not a folder skein holds, so there is nothing to start {id} from. Nothing was added. Choose the folder again in the add dialog, which sends its files to skein, then add {id} | **?** — the upload swept or forgotten between the route's own check (`src/bin/skein-server/repos.rs:355`, which says "choose the folder again") and this one | the /next add dialog, From a folder | y | no — the dialog's own act | C |
| `src/repos/local.rs:515`, `src/repos/local.rs:543` | reading the folder's files: {git} · committing the folder's files: {git} — each now: Nothing was added, and choose the folder again without the file git names, or start {id} empty | **R** — the first with a file of the folder git cannot open (proved by the unit test with a mode-000 file); the second when git refuses the commit (proved by the same test, with a `git` ahead on `$PATH` that refuses `commit`) | the /next add dialog, From a folder | y | no — a different folder is a choice | U |
| `src/repos/staging.rs:83` | {rel} is not a path inside the folder: skein takes a file whose every part is a plain name, with no `\`, and at most 255 bytes, 4096 in all … Rename it, or move it out of the folder, then choose the folder again | **R** — a folder holding a file whose name has a `\`, which macOS and Linux allow | the /next add dialog's upload step | y | no — a rename on the person's computer | U |
| `src/repos/staging.rs:166` | could not be written on this machine: {e}. Nothing of this file was kept, and the files before it were … press Carry on in the add dialog: it sends this file again and goes on from there — five sites that said "could not be written: {e}" or "mkdir {path}: {e}" | **?** — the host's disk filling during an upload; settled by uploading onto a full filesystem | the /next add dialog's upload step | y — the dialog's Carry on, which resumes at this file (`L.sent` is not advanced past a failure) | yes — the free space the doctor's disk check reads · **seventh pass (SKEIN-1827):** C on the control arm — the dialog's Carry on sends the file again; resuming by itself once the doctor's disk reading shows room is a decision this pass did not make | C |

## What could not be classified, and why

- **`src/board.rs:499`** — the board's principal "why" field. Its text originates in the box's own
  probe and in `signals`, not in `board`, so whether it says what to do is a property of a surface
  this survey did not reach. It is the single largest unexamined text source in the product.
- **`src/bin/skein-server/settings.rs:344`** — a person presses Save, the ssh key does not load, and the
  message goes to the server's stderr while the request returns 200. Whether that counts as a
  person seeing it depends on where they are standing.
- **`src/bin/skein-server/boxes.rs:18`** and three siblings — a tokio `JoinError` rendered into a 500
  body. Whether the cockpit draws it as a sentence was not established.
- **`src/fleet.rs:2059`** and its five twins — `src/board.rs:43` records that `load_config` repairs
  a blank sandbox name, which would make some of the six unreachable. That cannot be settled by
  reading; it needs a run with a blanked config.
- **`warden/src/doer.rs:331`** and its siblings — refusals aimed at a skein developer that surface
  as 400 bodies. Whether a person ever reads one was not established.
- **`src/announce.rs:783`** — composed into a note whose audience is an agent rather than a person.

## Two things this survey changed about the premise

1. **SKEIN-679's citation is stale.** `src/fleet/resize.rs` does not carry the "safe to re-run"
   sentence; it was deleted, and the function it was in went with SKEIN-1811. Anything planning
   work from that citation should re-read it first.
2. **A path with no next step is not always a path with no next step *available*.** Two of the
   worst rows — `src/bin/skein-server/terminal.rs:717`, `src/fleet/start.rs:1770` —
   sit beside machinery that already performs the recovery. The defect in those is not that skein
   cannot recover; it is that it recovers silently and tells the person they are stuck.

# What skein actually does

Derived from the code, not from recollection. Written because two rounds of review showed the same
failure: the architecture's *diagnostic* claims held up and its *prescriptive* ones kept being
falsified by details of the current system. This document is the reality the architecture must be
derived from.

Every number here is reproducible by the command beside it.

---

## 1. Privilege — there are two domains, not one

The architecture counted six privileged operations, then two, and both times said "nothing in normal
operation is privileged". **That is false**, and the reason is that only one of two domains was
counted.

### 1.1 Host privilege — needs something outside the sandbox

| operation | tool |
|---|---|
| create the fleet | `sbx create` |
| destroy the fleet | `sbx rm -f` |
| publish a port | `sbx ports --publish`; withdraw it with `sbx ports --unpublish` (`sbx ports --help`). An earlier revision of this row said **no unpublish exists**, quoting a nine-verb list recalled from memory — it is false, and the port-burning dance it justified in `ensure_fleet_agent_port` was built on it |
| seed the fleet-wide credential | `sbx secret set -g`, token on the argv |

**And this table is host *privilege*, not host *dependency*.** `sbx exec` — the entire transport —
plus `sbx ls --json`, `sbx ports` (read), and the interactive attach paths are all host-only too. They
need no privilege, so they are not in this table, but omitting them is what makes "four" look tidy.
The rewrite deletes them (`docs/decisions/five-nouns-replace-the-primitives.md` §13a) rather than delegating them.

Four, and two of them dissolve: the credential seed becomes a file write once credentials live on the
volume, and port publishing folds into create **only if the cockpit is the sole port**. That is what
survives of the collapse to two — it was right *for this domain* and was wrongly stated as covering
everything.

### 1.2 Sandbox root — used constantly, in normal operation

Measured 2026-09-06. `grep -c "sudo " src/box-session.sh` → **27**; tree-wide (`grep -rn "sudo "
src/ | wc -l`) it is **85 lines across 11 files** (`grep -rc "sudo " src/ | grep -v ':0$'` names
them: `box-session.sh` 27, `fleet.rs` 40, `substrate.rs` 5, `kit/skein-startup.sh` 4, `sandbox.rs` 2,
`web/index.html` 2, and one each in `bin/skein.rs`, `fleet-agent.py`, `place.rs`, `takeover.rs`,
`util.rs`).

**That grep counts comments, and four of those files are comments only** — `place.rs`,
`util.rs`, `fleet-agent.py` and both hits in `web/index.html` are prose *about* the sudo path, not a
call. `grep -n "sudo " <file> | grep -vE ':\s*(#|//|\*)'` separates them: 16 of `box-session.sh`'s 27
and 28 of `fleet.rs`'s 40 are code. The table below is the call sites, which is the claim this
section actually makes; the totals are here so the section can be re-derived, and they have moved
every time anyone has checked. The distinct call sites:

**Cited by enclosing function, not by line.** Every line number this table gave had drifted — one
pointed at `lib.rs:1489` in a file that is now 78 lines long — and a citation nobody can follow
reads the same as a call site that quietly disappeared. `grep -n '<fn>' <file>` finds each one
wherever it moves next.

| when | what | where |
|---|---|---|
| **every box start** | create the box's cgroup, enable `+memory +pids +cpu` on the parent | `box-session.sh`, `ensure_container_cgroup` |
| **every box start** | enable `+memory +pids` on the box's own cgroup root, then write `memory.max`, `memory.high`, `pids.max` | `box-session.sh`, `merge_login` |
| **every box start** | make the box's leaf, `<box>/box`, hand `+cpu` and `+memory` on from the box's cgroup, write the leaf's `cpu.weight` and `memory.min`, and move the session into the leaf (`cgroup.procs`) | `box-session.sh`, `merge_login` |
| **every heavy-job grant** | make the job's cgroup, `<box>/job-<id>`, write its `cpu.weight` and `memory.min`, and move the wrapper into it; each tick, write every running job's `cpu.max` at its granted cores while another job runs or waits, and `max` while it is alone; at the job's end write its `cgroup.kill` if the wrapper is gone, read it and `rmdir` it | `jobs/cgroup.rs`, `place`, `cap`, `finish`, `sweep` |
| **every queue tick** | write each box cgroup's `cpu.weight` from its running jobs' granted cores, and its leaf's `cpu.weight` at `BOX_LEAF_WEIGHT`, each when it changed | `jobs/cgroup.rs`, `weigh_boxes` |
| **every server start** | write cgroup ceilings for every box — `heal_fleet` shells the launcher's `--ceilings` path, a *different* mechanism from the per-box writes above | `fleet/limits.rs`, `apply_box_limits` → `box-session.sh`, `apply_fleet_ceilings` |
| cockpit "apply now" | write one box's ceilings with `sudo tee` | `fleet/limits.rs`, `apply_box_limits` |
| **every box start** | replay the approved-package manifest as root (via `ensure_fleet`, not on server start) | `fleet/substrate.rs`, `ensure_substrate` → `substrate::approved_packages` |
| **every box start** | create and chown the fleet root (one caller: `ensure_fleet`) | `fleet/create.rs`, `ensure_fleet_root` |
| every box start **and** every server start | write `/etc/docker/daemon.json` (ensure *and* heal) | `fleet/containers.rs`, `install_docker_config` |
| **resize** | `tar` the whole box tree, and restore it | `fleet/resize.rs`, `archive_script` and `restore_script` |
| **on approval** | `apt-get install` **or `npm install -g`** the approved packages | `substrate.rs`, `install_script` |
| **every box destroy** | `rmdir` the box's leaf and job cgroups, then the box's cgroup | `sandbox.rs`, `stop_box_inner` |
| **every box startup** | apt in the startup kit | `kit/skein-startup.sh` |
| takeover setup | `apt-get install` the tools a source box needs | `takeover.rs`, takeover's source-tools installer (removed, SKEIN-1511) (it was cited as `lib.rs:1489`; that code moved out of the crate root in `a8edef1`) |

So the honest statement is: **normal operation is full of sandbox-root work.** Cgroups on every box
start *and* every box destroy; the package manifest replayed on every **box** start (through
`ensure_fleet`, not on server start); and ceiling healing on server start through a *different*
mechanism — the launcher's ceilings path, not the per-box writes above.

### 1.3 What this means for the design

**skein performs this domain with `sudo`, as it does today.** An earlier note here said skein would
run as *root* and so supply the domain directly; root turned out to destroy the box user namespace
entirely (`docs/decisions/skein-and-its-boxes-share-one-uid.md`), and the claim went with it. The asymmetry that matters is already
built: **skein can escalate, a box cannot** — inside its user namespace a box's `sudo` has nothing to
escalate to, which is why the in-box shim is a message rather than a boundary.

Four kinds of sandbox-root work, each wanting naming in the architecture rather than eliding:

- **resource ceilings** — cgroups, per box start and per server heal
- **package installation** — apt, on approval and on replay
- **filesystem ownership** — the fleet root, and box archive/restore
- **container runtime config** — `/etc/docker/daemon.json`, written in both the ensure and heal paths

Note the last one contains the resize mechanism, which is the next finding.

---

## 2. Resize does not do what the architecture says

The bundle-and-patches snapshot had **no production caller** — two test call sites
only — and is deleted (SKEIN-1289).

The architecture describes resize as carrying "the delta — unpushed commits, index and worktree
patches, untracked files" and claims "that is what today's snapshot already does". It is not.

Real resize is `sudo tar -cf` of the entire `/boxes/<name>` tree and `sudo tar -xf` to restore
(`grep -n 'fn archive_script\|fn restore_script' src/fleet/resize.rs` — cited by name because the line
numbers this entry used to give drifted by more than two thousand lines) — a root byte copy
including `.git`, `node_modules`, `target`, the private HOME and `/tmp`, which is why it demands
1.2× the box size free before starting.

`box_archive`'s doc comment records the move away from the bundle-and-patches approach deliberately:
*"the reconstruction is slower, less faithful, and it is where the fragility lives."* Note the scope
— the same comment calls that approach *"the right shape for a migration"*. It was abandoned **for
resize**, not abandoned.

**The architecture prescribes returning to an abandoned mechanism and describes it as the status
quo.** Whatever resize becomes, it starts from the byte copy, and the reasons for the byte copy are
written down.

---

## 3. State: twelve writers, not one

`grep -rn "write_atomic\|fs::write" src/*.rs` by module:

```
lib.rs 104 · fleet.rs 67 · place.rs 14 · gitgate.rs 12 · signals.rs 8
moduledocs.rs 6 · mailbox.rs 5 · diff.rs 5 · repos.rs 4 · util.rs 3 · tracking.rs 3
```

**Those counts include test fixtures and are inflated roughly fourfold.** `signals.rs` and `diff.rs`
have *zero* production writes — every hit is a test. Non-test, it is ~55 sites across 21 files, and
`gitgate.rs` outranks `fleet.rs`. The argument survives; the evidence did not, and counting test
fixtures as writers is the same class of error this document exists to stop.

"Declared state has one writer" is a goal, not a description. And the split into *declared* and
*recorded* is not exhaustive: the package queue and the git-write queue are **durable, written by an
untrusted party (a box), and read by the approving side.** That is a distinct kind — **requested** — and giving it no rules is what produced the defect in §4.

---

## 4. The approval path had a TOCTOU, masked by a second bug — both closed

**Closed, and kept here because the rule it produced is what §3 is arguing for.** This section
described two live findings when it was written; both were fixed in the order the rule demanded, and
what follows is what was wrong and what makes it stay fixed.

**The request never landed.** `substrate_dir()` is `/boxes/.skein/substrate`, and `/boxes/.skein` was
`--ro-bind` in every non-privileged box, with nothing bound back over it. So a box running
`sudo apt-get install` got a write failure — while the shim printed *"It files a request for this
fleet's owner to approve in the cockpit."* Nothing was filed. The git-write path had the same shape.
`tests/substrate_request.rs` drives the function directly, outside a box, so it could not catch this.

**And the install trusted the requester's payload.** `substrate::install` re-read the whole request at
install time and checked `state` and name *shape* — but `packages` came from that same re-read, over
a file "writable by every box in the fleet". Approve `jq`, rewrite the file, get arbitrary names
spliced into a root `apt-get`.

**The read-only bind was what masked the TOCTOU**, which is why they had to be fixed together and in
one order: unmasking the queue first would have made the TOCTOU live. The rule that fixed both:
**the approving side writes the approved artifact, and the installer reads only that** — never the
requester's file. `docs/decisions/the-approving-side-keeps-the-bytes.md` §8.4 has the derivation and the three steps.

Both halves are readable in the code now, and neither is a line number:

- `grep -n 'requests/{}' src/fleet/walls.rs` — the queue is
  unmasked **per box**, `requests/<box>/` bound writable into that box alone, so a request lands and
  no box can rewrite another's. A package request no longer uses one: it is an envelope in the
  box's own outbox (SKEIN-1517), bound writable into that box alone the same way.
- `grep -n 'fn install' src/substrate.rs` and `grep -n 'rendered' src/gitgate/decide.rs` — the decision is
  made on the bytes the cockpit rendered, and `install` reads the host-side artifact through
  `decision_or_why`. Neither consults the queue. `substrate::decided_over` makes the host's decision
  win over the box's copy, so a box that rewrites its request after approval changes neither what is
  shown nor what runs.

---

## 5. The fusion function contradicted the architecture's own law, and is gone

`fuse_status` combined a screen observation with the hook edge in four rules, three of which
displayed an edge with no level signal behind it, and that is what turned the architecture's "no
displayed state may rest on an edge alone" into the form `docs/architecture.md` §2.3 states now:

> **No displayed state may rest on an edge alone *without saying so*.**

SKEIN-1523 removed the fusion with the screen it fused: turn state is the launch record, then the
engine, then the plugin's hook edge as written (`turn_state`, `src/signals.rs`), and a row on the
edge says so (`status_from` `edge`, `engine_health` `absent`). §9.1 lists what was lost.

---

## 6. The module graph carried no information, and now carries most of one

`src/lib.rs:35-50` was `pub use <mod>::*` over sixteen modules, so almost every cross-module
reference went through the flat root namespace rather than a module path. `grep -rn "crate::signals::"`
from other modules returned **0** — not because nothing used it, but because everything used the
re-exports. Any module graph drawn against that code was aspiration.

Removed in `9d1ddf5`: `grep -cE '^ *pub use' src/lib.rs` → **0**, and every reference is now a
qualified `crate::<mod>::` path or an explicit `use crate::<mod>::…`. (The loose `grep -c 'pub use'`
this line used to run now returns **2**, both of them *comments* (`grep -n 'pub use' src/lib.rs`) that
explain the removal. A check that counts the prose about itself is the one that goes stale
silently.)

The crate root followed in `a8edef1`. `wc -l src/lib.rs` → **78** (2026-09-06), and
`grep -cE '^(pub )?(fn|struct|enum|impl) ' src/lib.rs` → **0**: what it held became `registry`,
`sbx`, `board`, `kit`, `probes`, `digest`, `handoff`, `takeover`, `sharedhome` and `cockpit`. The
length is the throwaway number here and the zero is the claim.

**The graph is now read exactly, and checked.** `python3 tools/module-check.py` → **308 edges over
58 units** on 2026-09-06 (it was 210 over 38 when this was written and 276 over 54 a fortnight
later; the crate has grown, and the count is a snapshot that moves with every module added), from
`use crate::<mod>::` and `crate::<mod>::` alone: no heuristic, comments
excluded because a doc link is not a call, and test code counted separately because a fixture
reaching across modules is not a dependency of the design. `docs/modules.toml` is the allow-list and
CI fails on an edge that is not in it.

### What the exact graph says, and it is not comfortable

`tools/module-check.py` reports **two strongly connected components**, and the larger one holds
**eighteen of the fifty-six** modules (`ls src/*.rs | wc -l` → 57, less `lib.rs`): `ai config diff
digest fleet gitgate kit mailbox place probes registry repos runtime sandbox sbx signals substrate
tracking`. The second is `prq review` — `moduledocs` left it when `review::context` went, and
`module-check` says so at the cycle check. The eighteen has not moved through any of this; the
denominator has, twice — it was twenty-six when this was written and fifty-two a fortnight later.
Both are recorded in `docs/modules.toml` as `[[cycle]]` entries, which is what stops a nineteenth
module joining quietly.

That is not eighteen mistakes. It is what one 7,400-line crate root looks like once it is split —
`kit` calls `probes::ensure_probe_in` while `probes` calls `kit::ensure_store`; `registry` reads
`repos` to find a box's store while `repos` reads the registry to find its boxes. Every one of those
was a call between two functions in one file, and invisible until there were two files.

The `place → fleet` edge that §14.2 named is **gone** (SKEIN-22, and `docs/modules.toml` records
it): `grep -rn 'crate::fleet' src/place/` finds only doc-comment links now, which
`tools/module-check.py` excludes because a doc link is not a call. The knot did not change size —
`place` is still inside it through `config → runtime → repos → place`, and `fleet` still imports
`place` (`cat src/fleet/*.rs | grep -c 'crate::place'` → 58). Worth knowing before anyone spends a day on a single edge: in a
component this dense, removing one is a local tidy, not a structural change.

---

## 7. What the code knows that the architecture was over-absolute about

A pattern worth naming, because it recurred:

| architecture said | code says |
|---|---|
| no displayed state from an edge alone | …without saying so (§5) |
| one writer per declared fact | twelve writers; the goal is a lock, not a count (§3) |
| nothing in normal operation is privileged | normal operation is full of sandbox-root work (§1) |
| resize carries a small delta | resize is a root byte copy, deliberately (§2) |
| boxes can run code in each other | files are covered; **control** is not |

In each case the code is right and the law needed a qualifier. The lesson for the next revision is to
derive laws **from** this document rather than asserting them and discovering the qualifier in
review.

---

## 8. The operations already exist

`grep -rhoE "pub(\(crate\))? fn ensure_[a-z_]+" src/*.rs | sort -u` → **twenty public**, plus one private (takeover's source-tools installer (removed, SKEIN-1511), itself a sandbox-root apt
install) for **twenty-one**, plus `heal_fleet`. (There was a second `heal_` beside it, the
transport watcher; it went with the in-sandbox agent — SKEIN-521.) skein is already written as
idempotent ensures; the Operation primitive names something the codebase does rather than importing
a pattern.

Sorted by which privilege domain they need (§1) — this is the table the architecture's §5 should have
been derived from:

| operation | domain |
|---|---|
| `ensure_fleet` | **sandbox root** (apt replay). It no longer creates anything (SKEIN-576): a fleet is created on the host, from the line `skein doctor` prints. The cockpit route that asked the warden for one had no caller and was deleted (SKEIN-1826) |
| `ensure_fleet_root` | **sandbox root** (`sudo mkdir`, `chown`) |
| `ensure_substrate` | **sandbox root** (`apt-get`) |
| `ensure_fleet_door` | in-sandbox, unprivileged — the doorway that holds the cockpit port across restarts, and the server behind it |
| `ensure_box_session` | box |
| `ensure_store`, `ensure_probe_all`, `ensure_probe_in`, `ensure_mirror`, `ensure_volume` | filesystem |
| `heal_fleet` | **sandbox root** (cgroup ceilings, by shelling the launcher's `--ceilings` path) |

Note `ensure_probe_all` deserves its own line in any design: it writes 19 scripts and rewrites
**every registered repo's `settings.json` on every server start** — no longer to add skein's hooks,
which moved out of the store (§8.1), but to take the ones a past skein wrote there back out while
keeping the person's own. It edits a file the person also edits, in every store, which makes it the
highest-blast-radius write in the system.

### 8.1 What a box runs for skein is skein's, and read-only to the box

**A repository implements nothing for skein's sake.** A box is a coding agent in a checkout, and
everything skein needs from it — turn state, the current task, the diff, the session — comes from
the host's own reads or from a probe skein ships. If a capability needed the repository to carry a
script or a hook, that would be a coupling bug, and the fix would be to pull it into skein. What
stays the project's is what is the project's: its own hooks, dependency install and environment,
none of which skein touches.

**Where the probe lives is a trust decision, not a packaging one.** It used to be installed into
the store, `<store>/skein/bin/` with its hooks merged into the store's `settings.json`, and the
store is written by every box of the repo (`STORE_PROBE`, `src/probes.rs`) — so one box could
choose what a sibling ran as it started. Now the hooks load from a plugin skein installs under the
fleet root's `.skein`, which the launcher binds read-only into every box (`turn_state_hooks`,
`plugin_install`, and `install_launcher` in `src/fleet/launcher.rs`), and each hook runs the
plugin's own copy of its script (`PLUGIN_PROBE`). What a box runs as it starts, and what the
status line runs, comes from the same read-only directory (`box_probe_dir`). The store
keeps copies under `skein/bin/` for an agent that runs one by hand; nothing skein starts runs them,
and `store_settings` writes no hook into the store's `settings.json`.

## 9. Turn state has one writer

**skein's plugin writes a box's turn state, and the host reads nothing else** (SKEIN-1523).
`turn_state` (`src/signals.rs`) reads, in order, and the first with a word decides. Each is in
the box's own reports, `<fleet root>/.skein/reports/<box>/`, which only that box can write (`src/reports.rs`, SKEIN-1896):

1. the launch record the shell that ran the agent writes, `agent.json`
   (`agent_launch`, `launch_decides`; below), which also decides a Claude agent that started and
   from which nothing has come since (the hook heartbeat, `hook-log.jsonl`, not touched, no
   engine beat, no edge): `agent-starting` for its first minute, `not-started` after it
   (`before_first_hook`, §9.1). Five agents started on 2026-12-21 ran their first hook 0 to 3 s
   after their launch record;
2. the engine signal the plugin's mod writes from inside the session,
   `mod.json` (`engine_signal`, `engine_decides`), whose `Blocked` kinds are
   `permission` and `question`;
3. the hook edge the plugin's command hooks write, `turn.json` (`status_edge`), as
   written: a busy claim past 45 minutes is dropped, and nothing else corrects it.

`StatusFrom` (`launcher`, `engine`, `edge`) is on the row as `status_from`. The unattended idle test
(`fleet::idle`, through `board::engine_state` and `board::engine_exact`) reads the engine alone, and a
box it does not have a word for is not known to be idle.

### 9.1 What the screen said that the plugin does not, since SKEIN-1523

Until SKEIN-1523 an observer beside every agent (`box-pane.sh`) wrote the bottom of the agent's
screen to `<store>/status/<box>.pane.json`, and the host classified it with a grammar
(`signals::classify_pane`) and fused the verdict with the hook edge. The engine already decided every
box it had a word for (SKEIN-1583); what the screen still decided, and what became of each:

| What the screen alone said | What says it now |
| --- | --- |
| A permission prompt showing (`Blocked::Permission`) | the engine's `permission` (`attention.ts`, on the `permission_prompt` notification). Nothing for a session with no mod: its edge reads `blocked`, with no kind, until the next hook |
| A question or plan approval showing (`Blocked::Question`) | the engine's `question`. The same for a session with no mod |
| The folder-trust dialog (`Blocked::Trust`) | the `agent_trust` health check, from the kit's boot record (SKEIN-1628). It comes before any mod and any hook (measured below), so no plugin signal can say it; the row says it as a prediction instead: a running agent the launch record says started, with no hook, no engine beat and no edge since, is `agent-starting` for a minute and `not-started` after it (`before_first_hook`, SKEIN-2005), and its headline says it waits for the folder to be trusted when the boot record or the agent's environment predicts the dialog (`board::not_started_line`, from the same `trust_prompt_of` the check reads) |
| The sign-in screen (`Blocked::Auth`) | the `agent_login` health check (SKEIN-1628), and on the row the same `not-started` state, whose headline says it waits for sign-in when the box's home holds no working login (`fleet::box_login`, which the check reads too). An agent held at any other screen before its session says only that it has not started, and to open its terminal |
| The quota screen (`usage limit reached`, also `Blocked::Auth`) | the engine: `error` with the row's headline saying when the limit resets (`engine_limit_line`, SKEIN-1703), and the hook edge's `error` with the StopFailure detail. A quota shown before the mod's `session.start` is lost; none was measured (below, the limit reached the mod in every case) |
| An agent exited to a shell (`Screen::Dead`) | the launch record, for every session made since SKEIN-1678. Lost for an older session, which reads its last hook edge until it is restarted |
| A box at work, waiting, or in error, for a session with no mod (a fleet whose plugin switch is off, which loads the plugin's narrow variant with no hooks module; the account's `tengu_plugin_hooks_modules` off. Not an older CLI: the depot binds none below the floor that passed `tools/plugin-check.sh`) | the hook edge as written. Lost: the correction the screen gave an edge no hook clears — a dialog dismissed with `Esc`, a turn interrupted — so such a row can hold `blocked` or `working` until the next hook (a busy one past 45 minutes is dropped) |
| The task line of a session on a mod from before the prompt line (the terminal title) | nothing: such a session shows no task line until it is restarted onto the current mod (`engine_task`) |
| A runtime other than Claude (a gone window only) | the hook edge and the launch record. Codex is on hold; no Codex-only screen reading was left, since SKEIN-1511 removed its grammar |

**What a mod can see and answer, measured on Claude Code 2.1.332** (SKEIN-1585, SKEIN-1701,
2026-12-11). Each line below was seen, not read: an interactive session in a private tmux, a
private `HOME`, `--plugin-dir` on a throwaway mod that logs every event, and a stand-in Messages API
on `127.0.0.1` (`ANTHROPIC_BASE_URL`) scripted to answer with one `Bash` call, a 429, or a 400. No
real login or key; the probe and its logs are in the shared notes,
`skein-notes/product-review/experiments/permask-probe/`.

* **A `classic.PermissionRequest` hook waits beside the open dialog, and whichever answers first
  wins.** `tool.check` (`approver: 'person'`, verdict `ask`), then the hook, then the dialog opens
  while the hook is still waiting. An `allow` from the hook 11 s later closed the open dialog and
  ran the call ("Allowed by PermissionRequest hook"); a `deny` closed it unrun. A person's `1` in the
  dialog ran the call while the hook went on waiting, and the hook's later `deny` was ignored. A hook
  that returns no decision leaves the dialog as it was. `Esc` aborts the hook's own
  `$.process.run` (the engine prints "its hook threw … aborted" for a hook that does not catch it).
  The shipped `src/plugin/hooks/permask.ts`, loaded alone against a scratch `SKEIN_FLEET_ROOT` and
  `SKEIN_STATE`, filed `asks/requests/<box>/permission/<id>.json`, applied an answer written to
  `$SKEIN_STATE/permission/<id>.json`, and removed its file when the person answered in the dialog
  and when they pressed `Esc`. So the Inbox answer SKEIN-1592 built needs no further engine change.
  That is the path before slice 5 of `docs/designs/one-outbox.md`, which files the prompt in the
  box's outbox and settles it with a `withdraw` envelope instead of removing a file.
* **A usage limit reaches the mod twice before the turn ends.** With a subscription's 429 and its
  `anthropic-ratelimit-unified-*` headers, the screen says "Usage limit reached"; the mod hears
  `session.measure` with `rateLimits` `[{kind: 'five_hour', percentUsed: 100, resetsAt}]` and
  `changed` naming `rateLimits`, then `classic.StopFailure` with `error: 'rate_limit'` and the
  screen's text as `last_assistant_message`, then `turn.complete` with `reason: 'error'`, all in one
  millisecond. A credit balance too low is `error: 'billing_error'`; a 429 without those headers is
  `rate_limit` with "not your usage limit". `attention.ts` already writes the first into the engine
  file as `limit` (mark 100, by `onMeasure`); `EngineSignal` (`src/signals.rs`) does not read
  `limit`, so `engine_decides` shows a quota-stopped box as `error`, not `Blocked::Auth`. The
  smallest change is host-side: read `limit`, and an `error` state whose `limit` is at 100 with
  `resetsAt` still ahead is the quota. The classic command hook's payload names the kind `error`,
  not `error_type`, which `src/probe/box-status.sh` reads, so its detail is always "API error".
* **The trust dialog comes before any mod, and its two overrides are the agent's environment.** In
  an untrusted folder, and in a trusted one under `CLAUDE_CODE_IGNORE_PERSISTED_TRUST=1`, the
  dialog opened (default "No, exit") and the mod heard nothing, not even `session.start`; under
  `CLAUDE_CODE_SANDBOXED=1` an untrusted folder opened no dialog and the mod's `session.start` read
  the variable with `$.env.get`. So no engine event can say a dialog is open. The shell that runs
  the agent (`guarded_agent_command`, `src/runtime.rs`) has the agent's environment one command
  before it, and `src/probe/box-launch.sh started` could record both variables in the launch
  record for the trust check to read; skein passes no `--ignore-persisted-trust` itself.

**An agent process that is gone is said by the shell that ran it, and then the engine is not
asked** (SKEIN-1678). The shell skein gives an agent session
(`guarded_agent_command`, `src/runtime.rs`) runs `src/probe/box-launch.sh` before the agent's
command and again when it returns, and that writes the box's `agent.json` report: the box, the
runtime, `started` or `exited`, and the exit status. A session closed under the agent (`tmux
kill-session`, SKEIN-1693) ends the shell before it can say `exited`, so the `started` names its
shell and leaves a watcher, outside the session's process group, that says `closed` once that
shell is gone, if the record is still that shell's `started`. The attach shell writes the same record when
the agent's CLI is still not on PATH after its wait (`agent_session_shell`, `src/sandbox.rs`,
SKEIN-1685): `missing`, with the command it looked for and how long, and the row says the agent
never started and what to do about it. `turn_state` reads it first (`agent_launch`,
`launch_decides`): an exit with nothing written by a session since, no hook edge and no engine
beat later than it, is `ended`, and the row says the status (`launch_line`). That covers the agent
that could not start, the one that crashed, and the one that was killed, whose engine file would
otherwise read `working` and then `not-reporting` about a process that is not there. Anything
written after the exit is a session the record knows nothing of, a person who typed the agent's
command into the shell the exit left, and then the record is history and the rest of this section
applies as before. A `started` record decides nothing. A start removes the record with the last
session's other words (`forget_turn_state`, `src/fleet/start.rs`). One record per box: a second
runtime's session in the same box writes over the first's, which the reader notices only as a
record that is not this row's runtime.

**The engine's heartbeat is kept by every event of the session, not only started with it**
(SKEIN-1677). The mod rewrites its file every 30s and the board believes it for 90s
(`ENGINE_FRESH_SECS`, `src/signals.rs`), so a session that writes each change and never beats reads
`not-reporting` from 90s into every turn. One live box did: its file had `seen` equal to `at`,
minutes old, turn after turn, while its screen moved every second. The state a session holds is the
engine's and outlives a reload; the timer is the module's and does not. So `keep`
(`src/plugin/hooks/attention.ts`) runs at every turn's start and end, every tool call's return, every
usage measure and every start, and starts the heartbeat again when the environment has none or
when it has not ticked for two beats. Three ways to a held state with no timer are each a test in
`src/plugin/tests/attention.test.ts`: an interval the engine ended, a later start that could not
find the box, and an end the process outlived (a resume, which like a `/clear` is followed by no
`session.start`). Which of them the live box met was not established: the file now carries `heart`
(when its heartbeat was started, by which event, and why), which nothing reads, so the next stale
file says. A session with no event for 90s and no timer is still stale until its next event.

## 10. What is actually in the state root

`skein_home().join(...)` across the codebase:

```
boxes  gh-secret-seeded  kit  places  private  repos  review  starts
```

where `private/` (`config::private_dir`, SKEIN-1152) holds every credential skein keeps for itself:
`api-token`, `github-pats/`, `github-read-token`, `github-app.pem`, `tokens/`, `fleet-home/` and
`machine/`. `secret::write` refuses to write a credential anywhere else.

plus `config.json`, `repos.json`, `connections.json`, `git-grants.json`, `substrate.json`,
`github-pats.json`, and the instance-scoped `fleet-agent.token` / `fleet-agent.port`. **This list is
what the codebase joins onto the root by name; treat it as a floor, not a census.**

Three of these must **not** move to a durable volume unchanged:

- **`places/`** holds the box anchors. These **are** volume state (architecture §2.1; `docs/decisions/skein-and-its-boxes-share-one-uid.md`) — but as
  *declared* state under the cover, stamped with the sandbox generation, so a fleet rebuild discards
  them wholesale rather than re-entering a recycled pid.
- **`fleet-agent.token` / `fleet-agent.port`** are instance-scoped. The migration must re-mint them,
  not copy them, or "no machine-global secret" is untrue on day one.
- **`repos/<id>/work`** is a working checkout, not a mirror. `diff.rs` and `moduledocs.rs` derive it
  and read it directly; `codeowners.rs` takes the path as a parameter and does not, so it is the
  cheapest of the three to repoint.

And `$SKEIN_HOME` is already a single relocatable root (`config::skein_home`), so "move state onto a
volume" is closer to a mount and an env var than to a rewrite — the work is in the three exceptions
above and in adding a writer discipline, not in the move.

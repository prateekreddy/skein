# skein — architecture

What skein is built from, as the code on `master` has it today. Nothing here describes a design that
is not yet code: a design waits in its tracker item, and this page changes in the commit that makes
it real. Why things are the way they are, and what they used to be, is in
[`docs/decisions/`](decisions/README.md). Each record there that keeps part of the previous version
of this page names the sections it keeps, under their old numbers and headings.

Two rules govern it. **Derive, do not assert** ([`CONTRIBUTING.md`](../CONTRIBUTING.md)): a claim
names the code that holds it. And the one this page states: **skein is built from five nouns —
state, request, signal, act and reconciler. A feature that cannot be written with them means the set
is wrong**, and the set is amended on purpose rather than a mechanism added beside it
([`five-nouns-replace-the-primitives.md`](decisions/five-nouns-replace-the-primitives.md)).

---

## 1. What skein is

> **A board of boxes. Each box is a coding agent working on a branch. The board's job is to tell you
> which one needs you.**

One person uses one cockpit. That is a decision, not an assumption: "needs you" has a single meaning,
credentials belong to one identity, and whoever approves a privileged act is that same person.

**Around the agents, skein keeps structure for four things only:** accidents, resources, credentials
and the person's attention. For everything else the agent has control, and skein gives it context and
tools rather than a pipeline that polices it
([`less-structure-around-the-agent.md`](decisions/less-structure-around-the-agent.md)).

---

## 2. The five nouns

| noun | what it is | where it lives |
|---|---|---|
| **state** | what is written down, on the volume | `src/state/`, `src/volume.rs`, the declared files |
| **request** | what a box asks of skein, and the answer | `src/outbox.rs`, `src/inbox.rs`, one module per kind |
| **signal** | what skein observes, what that costs, and how it was reached | `src/signals.rs`, `src/signal.rs`, `src/source.rs`, `src/resource_signal.rs`, `src/health/` |
| **act** | an interaction with a box that cannot be undone or safely repeated | `src/act.rs` |
| **reconciler** | a loop that moves what is towards what should be | the loops `skein-server` starts |

### 2.1 State

**The volume is the only thing that persists**; everything else can be rebuilt. It is `$SKEIN_HOME`,
and it carries a `VERSION`. A volume that a newer skein wrote is refused, and an older one is
adopted (`volume::schema_of`, `src/volume.rs:158`).

State comes in four kinds, and each has its own rule:

- **declared**: what the person told skein. `config.json` and `repos.json` are written under a lock
  (`config::update_config`, `repos::update_repos`, both through `state::locks::hold`). A box's placement
  record is declared state too (§4).
- **recorded**: what skein and the boxes write as they work: transcripts, status, the mailbox. Many
  writers, so one file per writer or a lock.
- **requested**: what a box files in its outbox. It is input, never authoritative (§2.2).
- **artifact**: what skein writes for a box to read and not change, such as its git tokens.

`src/state/` is where facts about a box are being gathered one noun at a time, with paths passed in
rather than read from the environment. Each noun keeps what was decided, what should hold and what
is observed, and derives the one status people see from the three. A box's git
write access (`src/state/access.rs`): "granted" is never stored, and `access::derive`
(`src/state/access.rs:214`) says it only for a token that is in the box and unexpired, and
`access::reconcile` says which tokens a box should hold, serving a grant only while its expiry has
not passed; the `tokens` reconciler carries that out. A box's disk
allowance (`src/state/disk.rs`): an ask reads "approved" only while the allowance in force covers
what was asked. A box's status (`src/state/box_status.rs`): the word a board row shows is
derived from the box's turn state, whether its process is up, its start records and its registry
entry's age, in one function, and stored nowhere. A record of a start or a session counts only while
it is about the box's present one: a start by the process running it
(`state::starts::Starting::runs`), and what a session last said until the next is launched
(`fleet::start`'s `forget_turn_state`). "Restart them all" (`src/state/notice.rs`): the boxes being
restarted onto this build, in one file, each with when it was given notice, when it is due, the more
time it asked for and when its restart began; `notice::step` says what to do about each from that
and what is seen of it, so a server restarted meanwhile neither forgets a wait nor restarts a box
twice.


### 2.2 Request

**A box asks through its outbox and hears back through its inbox.** One envelope per request, one
file, `<id>.json`, in `<fleet root>/.skein/outbox/<box>/`. The launcher binds that directory writable
into that box alone, so the directory is who asked. The kinds an envelope may name are
`outbox::KINDS` (`src/outbox.rs:38`): a question, a permission prompt, a rule, a package, a write
grant, disk, a restart, a measurement, more time before a restart, and a withdrawal.

- **skein copies each envelope once** into its own record on the host and acts only on that copy
  (`outbox::copy_box`). Rewriting or deleting the box's file afterwards changes nothing. This is the
  rule that the approving side keeps the bytes it showed
  ([`the-approving-side-keeps-the-bytes.md`](decisions/the-approving-side-keeps-the-bytes.md)).
- **Each kind has a judge**, called from `inbox::copy_box`: `asks` (questions), `permask`
  (permission prompts), `box_rules`, `substrate` (packages), `gitgate` (write grants), `diskask`,
  and `fleet::self_asks` (restart, measure and more time). A kind with no judge is refused with a reason.
- **A box takes a request back with another envelope**, a `withdraw` or a request that
  `supersedes` it, never by deleting its file. Seven days after the final answer the box's file is
  deleted and skein's copy kept (`outbox::delete_settled`).
- **The answer is skein's, kept on the host**, and delivered into the box's read-only inbox. A
  reconciler keeps every inbox equal to skein's records, so a lost answer is written again (§2.5).
- **Questions are capped**: a box has at most `asks::CAP` waiting, because the queue is a way to
  reach a person.

### 2.3 Signal

**Turn state** is what a box is doing and whether it waits on you (`src/signals.rs`). It has one
writer, skein's plugin, and skein never reads a box's screen. `turn_state` (`src/signals.rs:152`)
reads three things in order: the launch record, where the shell that ran the agent says its process
is gone; the engine file skein's mod writes, which hears the moments a hook misses (a prompt
answered, a dialog dismissed, a turn interrupted); and last the plugin's command-hook edge, exactly
as written. Every answer carries its provenance (`StatusFrom`), so a row that rests on the edge alone
says so. What only the screen used to tell, and where each now comes from, is `docs/inventory.md` §9.1.

**Every signal the board reads declares its cost** in `src/signal.rs`: forks, GitHub units or model
spend, each with the basis it was measured from. `tests/board_cost.rs` runs a board tick under
counting wrappers and holds the total, and no signal on the board both forks and has no gate.

**How a signal reaches its subject** is one of four sources (`src/source.rs`): `enter` (a box's
namespace), `socket` (its tmux server), `file` and `http` (GitHub and the warden).
`tools/source-check.py` holds every reach in the code to `docs/sources.toml`.

**Observation goes through a gate** (`util::Gate`): concurrent askers share one observation, the
last good value is served while a refresh runs, failures back off, and an act can `invalidate` it.

Other signals: each box's resources (`src/resource_signal.rs`), the health checks behind
`skein doctor` and the cockpit's health page (`src/health/`), and what needs you, ranked by what each
row waits for (`queue::Need`) and summed into one standing (`queue::Standing`, `src/queue.rs`). The
event stream has one producer, started by the first client and stopped with the last, and sends what
changed every `stream::TICK` (`src/stream.rs`). The history of these rules is
[`a-signal-says-where-it-came-from.md`](decisions/a-signal-says-where-it-came-from.md).

### 2.4 Act

An act has no desired state and no check: doing it twice is doing it twice. There are four,
`act::Act` (`src/act.rs:75`): **say** (send a message, or answer the question an agent stopped on),
**interrupt**, **upload** and **attach**. Every act reports its outcome.

`act::begin` keeps a bounded transcript of something running that any surface can watch, reload
into, or read after it ended. An id already running is refused and the caller handed the running one.
Today it is how a surface watches a box being started, which is not an act: a start adopts what it
finds, so starting twice is not doing it twice.

### 2.5 Reconciler

A reconciler compares what is with what should be, and closes the gap. `reconcile::Reconciler` is
one: a name, what it keeps, the wait between passes, and one pass, which returns what it closed or
why it could not. `reconcile::start` runs each on a task of its own and records every pass in the
server's `reconcile::Registry`: last start and end, `ok` or `failed`, the reason, what was closed,
and failures in a row. A pass that errs or panics is recorded and the next one runs; nothing a pass
does ends its loop. `GET /api/reconcilers` lists every registered reconciler with that status, so an
unattended job's last run and result are in one place rather than in the server's log
(`src/bin/skein-server/reconcilers.rs`). Every unattended loop is on it. Three run on clocks of
their own, which `src/bin/skein-server/main.rs` starts, each for a reason the trait cannot carry,
and record each pass on the registry with `reconcile::begin` and `reconcile::end`, listed by
`Registry::outside` with that reason: the `fence::beat` thread ends the process when the volume is
taken over; `dockerd::look_once` blocks for minutes on an OS thread of its own; and
`jobs::watch_jobs` times its look while it runs, so a sandbox that stops answering is said before
the pass ends.

| loop | keeps |
|---|---|
| `outboxes` (`inbox::read_outboxes`), every two seconds | every outbox copied, each new request answered `received` or `refused` |
| `inboxes` (`inbox::keep_every_box`), every ten seconds | every inbox holding every answer skein's records hold |
| `grants` (`substrate::install_granted`) | every granted package installed |
| `logins` (`fleet::heal_logins`, carrying out `state::login::reconcile`), each minute | a working agent login in every place that has none |
| `tokens` (`gitgate::refresh_tokens`, carrying out `state::access::reconcile`), every twenty minutes | each running box's GitHub write token ahead of its expiry, and each stored token's reach and expiry |
| `pairs` (`gitgate::answer_by_pairs`, `gitgate::close_unanswerable`), every thirty seconds | a write request a standing pair grant covers, granted, and one that could only be denied, closed with the reason |
| `browsers` (`fleet::browsers::serve`), every thirty seconds | a box's browser request fetched or refused |
| `disk-asks` (`diskask::settle_covered`, carrying out `state::disk::reconcile`), each minute | no disk ask left waiting once the allowance covers it |
| `revocations`, `moves`, `uploads`, every five minutes | a revocation retried, a finished move's sealed file and an abandoned upload removed |
| `heavy-jobs` (`jobs::watch_jobs`), its own clock | the fleet's heavy-work queue |
| `paired-machines` (`machine::look::look_once`) | the machine port as its switch says, each paired machine told this one's status, and its own heard |
| `fleet-disk` (`announce::watch_fleet_disk`), `box-resources` | the fleet's disk and each box's resource file |
| `unowned` (`fleet::reconcile_unowned`) | containers no box owns reported, empty cgroups removed |
| `tidy-facts`, `tool-caches` | what each box's git says about its clean items; tool caches pruned |
| `usage`, hourly | the fleet's usage and each box's own spend |
| `versions`, `rollout-restarts` (`state::versions::reconcile`), `memories` | new agent CLI and toolchain versions tested and rolled out to idle boxes; each repo's memory committed |
| `restarts` (`fleet::restarts::pass`, carrying out `state::notice::step`), every two seconds | each box of "Restart them all" told, and restarted once it is idle or due, three at a time |
| `fleet-owner` (`fence::beat`), its own thread, every five seconds | this server still the owner of the volume, or stopped |
| `docker` (`dockerd::look_once`), its own thread | the sandbox's Docker daemon alive |

Server start also runs one-shot repairs before the loops: `fleet::heal_fleet` and the sweeps beside
it.

`src/operation.rs` is the check a reconciler would ask. `Check` is three-valued, and
`Operation::may_drive` refuses on `unknown`, on a destructive operation, and when no doer is named.
One operation exists, `volume::move_to`, which is destructive and names no doer, so nothing drives
one by itself.

---

## 3. Topology

```
host
  ├── sbx          the sandbox backend
  └── warden       optional; audits, observes, keeps a tunnel open (§6)
        ▼
  fleet sandbox
    ├── volume     $SKEIN_HOME, mounted at create
    ├── doorway    holds the cockpit's listening socket, runs skein-server behind it
    ├── skein-server  cockpit, API, reconcilers
    └── boxes      one bwrap namespace each, anchored by its tmux server
```

The doorway is `src/server-doorway.py`. It opens the cockpit's port when the fleet is created, before
any box exists, and hands the same socket to every server it starts, so the port is never free for a
box to take ([`the-cockpit-port-is-never-free.md`](decisions/the-cockpit-port-is-never-free.md)).
Every host act, the warden or not, is an `sbx` command skein shows the person
([`warden-audits-and-observes.md`](decisions/warden-audits-and-observes.md)).

---

## 4. Boxes and repos

**A box is an identity** (name, repo, branch, conversation) that outlives every process. It runs as a
bwrap namespace made by the launcher, `src/box-session.sh`, inside the fleet sandbox, and it is alive
exactly while its tmux server is. That server's pid is the box's anchor. Every call into a box goes
through `place::Place` (`src/place/`), and `place_of` resolves a box to its one shape,
`Where::Shared`.

The anchor is recorded in the box's placement record (`PlaceRecord`, `src/place/record.rs`) with the
sandbox's boot id and the anchor's start time, and the crossing into a box checks both. It is never
read from a file the box can write
([`skein-and-its-boxes-share-one-uid.md`](decisions/skein-and-its-boxes-share-one-uid.md)). The record
also keeps `launcher`, the revision of the launcher the box was born under, so the fleet can say
which boxes run under an older cover.

**A repo is a remote.** `registrable_source` (`src/repos/source.rs`) takes an `https://` or
`http://` address and nothing else; skein speaks only HTTPS to git hosts
([`https-only.md`](decisions/https-only.md)). Adding a repo clones a bare mirror onto the volume, and
each box clones its checkout from it. A repo that lives only on this machine has a bare master copy
beside its mirror (`repos::master_path`), the one path its boxes push to, with its `config` bound
read-only so a forced push or branch deletion is refused (`repos::guard_master_copy`,
[`machine-only-history-is-recoverable.md`](decisions/machine-only-history-is-recoverable.md)).

Each repo has a store, `store/data`, that its boxes share (memory, mailbox, skills), and `~/shared`
for working files kept out of git
([`store-is-not-dot-claude.md`](decisions/store-is-not-dot-claude.md),
[`shared-home-outside-claude.md`](decisions/shared-home-outside-claude.md)).

---

## 5. Privilege

Two domains.

- **The host**: creating and destroying the fleet, publishing the cockpit's port, and tunnels to
  another machine. `sbx` is host-only, so in-fleet skein shows the person the command, and asks the
  warden only to keep a tunnel (`warden_client`). Nothing in skein falls back to running `sbx`
  itself.
- **Root in the sandbox**, which skein uses with `sudo` in normal operation: each box's cgroup and
  its ceilings, approved apt and npm packages, the fleet root's ownership, and the Docker daemon's
  configuration. A box cannot escalate: inside its user namespace `sudo` has nothing to escalate to.

---

## 6. The warden

The warden is a separate binary on the host (`warden/`) that shares no code with skein. It **audits
and observes** ([`warden-audits-and-observes.md`](decisions/warden-audits-and-observes.md),
SKEIN-1515): `POST /v1/audit` records what skein reports (`warden/src/audit.rs`), and `/v1/fleet`
lists the host's sandboxes (`warden/src/sightings.rs`). Besides that it does one thing: it keeps an
SSH tunnel to another of the person's machines open, and ends it when that machine is forgotten
(`/v1/tunnel`, `/v1/untunnel`, `warden/src/tunnel.rs`). It creates, destroys, resizes and publishes
nothing; each of those is one `sbx` command skein shows the person, and skein sees it done by
looking rather than by a reply.

- The tunnel runs only when the person at the warden's terminal approves it
  (`warden/src/approval.rs`, on `/dev/tty`).
- It listens only on its own interface (`warden/src/serve.rs`), and checks a shared secret before
  routing anything (`warden/src/secret.rs`).
- Which route a tunnel takes, the warden or a command for the person, is detected, not chosen
  (`warden_client::perform`).

Why the warden is a separate host service at all is
[`the-warden-is-a-separate-host-service.md`](decisions/the-warden-is-a-separate-host-service.md).

---

## 7. Trust

**A box is accident-prone, not hostile**
([`repos-are-the-trust-boundary.md`](decisions/repos-are-the-trust-boundary.md)). skein guards the
person's machine and credentials, keeps repos apart, and lets one repo's boxes share freely. Nothing
here is a wall against a box that means harm. [`docs/threat-model.md`](threat-model.md) is the table
of what a box can and cannot reach, and how each row is checked.

The mechanisms, each with its record:

- **The cover.** The launcher puts a tmpfs over whole directories and binds back only what the box is
  entitled to, derived from the mount set skein hands it (`fleet::fleet_mounts`)
  ([`a-box-is-covered-not-enumerated.md`](decisions/a-box-is-covered-not-enumerated.md)).
- **The cockpit's token.** Every box can reach the cockpit's port; none can read its bearer token,
  and the switch that turns it off is refused in the fleet (`apiauth::off_switch_refused`).
  Unauthenticated connections wait on a doorstep that drops the oldest when full (`src/knock.rs`).
- **Credentials.** A box's GitHub tokens are scoped to its repo and short-lived, and git and gh reach
  GitHub directly rather than through the sandbox's credential-injecting proxy. The agent's own
  login is fleet-shared and cannot be scoped, and it flows down from the fleet; a box's login only
  heals a fleet that has none working
  ([`a-credential-never-wins-on-its-own-word.md`](decisions/a-credential-never-wins-on-its-own-word.md)).
- **What crosses between repos on purpose**: Claude's own messaging between running boxes, and
  read-only content skein installs for the whole fleet.

---

## 8. Budgets

**skein must not be expensive enough to disturb the machine it runs on.**

- A board tick forks two processes on a cold tick, one `du` over the fleet root and one liveness
  sweep, at twelve boxes or fifty, and none on a warm one. `tests/board_cost.rs` holds that.
- The event stream sends a full snapshot on connect and then only what changed. Each client has a
  bounded channel with a lag counter, and the number of clients is capped.
- Heavy work in boxes goes through the fleet's job queue (`src/jobs.rs`), which runs it as capacity
  allows.

---

## 9. Surfaces

- **The cockpit** is served by `skein-server`. Its page functions are leaf modules under
  `cockpit/src`, concatenated into a committed bundle by `cockpit/build.mjs` and tested with
  `node --test`; `node cockpit/build.mjs --check` fails when the committed output is stale. The
  binary embeds the assets (`src/cockpit.rs`).
- **The board is a queue**, ranked by what a row waits for and then by how long, longest first
  (`queue::who_needs_you`). "Nothing needs you" is a state of its own.
- **The CLI**, `skein` (`src/bin/skein.rs`), is the first-run surface: `skein doctor` reports every
  check with the command that fixes it.

Two laws hold for both: never report a problem without the action that resolves it, and never show
an observation without its freshness. The design history is
[`surfaces-are-designed-from-five-jobs.md`](decisions/surfaces-are-designed-from-five-jobs.md).

---

## 10. Modules

`docs/modules.toml` lists every module in `src/` and what it may depend on, and
`tools/module-check.py` fails the build on an edge that is not there, on a module joining a
dependency cycle, and on the warden depending on skein. The cycles that exist today are recorded in
the same file, each with why. `python3 tools/module-check.py` prints the graph's size.

### 10.1 The CLI is a client of the server

The CLI and the server are two binaries over one library, `skein`. A CLI verb that changes state and
has a route asks the server to make the change, through `fleet::client` (`src/fleet/client.rs`):
HTTP over loopback with the fleet's API token. So in normal use the server is the one process
writing state. When nothing answers, the CLI starts the server the way the cockpit's supervisor does
(`fleet::ensure_fleet_door`) and waits a bounded time. When no server is installed, or the one that
answers is fenced, the verb runs in-process, as it did before (SKEIN-1519, checkpoint decision 6).

Four verbs are standalone and never ask the server: `doctor`, `migrate`, `repoint` and `attach`. The
server still runs `skein start` and the repo-move verbs as its own children (`skein_cli`,
`src/sandbox.rs:161`), and those run in-process. Declared files are still written under a lock
(§2.1), for the writes the server makes on behalf of several tabs at once.


# skein — architecture

What skein is built from, as the code on `master` has it today. Nothing here describes a design that
is not yet code: a design waits in its tracker item, and this page changes in the commit that makes
it real. Why things are the way they are, and what they used to be, is in
[`docs/decisions/`](decisions/README.md).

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
adopted (`volume::schema_of`, `src/volume.rs`).

State comes in four kinds, and each has its own rule:

- **declared**: what the person told skein. `config.json` and `repos.json` are written under a lock
  (`config::update_config`, `repos::update_repos`, both through `state::locks::hold`). A box's placement
  record is declared state too (§4), and so is what the person set for one box, each setting one
  record in `SETTINGS` (`src/bin/skein-server/boxsettings.rs`): its words, when a change takes
  effect, its reader and its writer, behind one route.
- **recorded**: what skein and the boxes write as they work: transcripts, status, the mailbox. Many
  writers, so one file per writer or a lock.
- **requested**: what a box files in its outbox. It is input, never authoritative (§2.2).
- **artifact**: what skein writes for a box to read and not change, such as its git tokens.

`src/state/` is where facts about a box are being gathered one noun at a time, with paths passed in
rather than read from the environment. Each noun keeps what was decided, what should hold and what
is observed, and derives the one status people see from the three. A box's git
write access (`src/state/access.rs`): "granted" is never stored, and `access::derive`
(`src/state/access.rs`) says it only for a token that is in the box and unexpired, and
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
into that box alone, so the directory is who asked. Each kind an envelope may
name is one record in `request::KINDS` (`src/request.rs`): a question, a package, a write grant,
disk, a permission prompt, a rule, a restart, a measurement and more time before a restart. The one
other envelope is a withdrawal, which its request's kind judges.

- **skein copies each envelope once** into its own record on the host and acts only on that copy
  (`outbox::copy_box`). Rewriting or deleting the box's file afterwards changes nothing. This is the
  rule that the approving side keeps the bytes it showed
  ([`the-approving-side-keeps-the-bytes.md`](decisions/the-approving-side-keeps-the-bytes.md)).
- **Each kind has a judge**, in its record and called from `inbox::copy_box`: `asks` (questions),
  `permask` (permission prompts), `box_rules`, `substrate` (packages), `gitgate` (write grants),
  `diskask`, and `fleet::self_asks` (restart, measure and more time). An envelope of any other kind
  is refused with a reason.
- **A box takes a request back with another envelope**, a `withdraw` or a request that
  `supersedes` it, never by deleting its file. Seven days after the final answer the box's file is
  deleted and skein's copy kept (`outbox::delete_settled`).
- **The answer is skein's, kept on the host**, and delivered into the box's read-only inbox. A
  reconciler keeps every inbox equal to skein's records, so a lost answer is written again (§2.5).
- **Questions are capped**: a box has at most `asks::CAP` waiting, because the queue is a way to
  reach a person.

### 2.3 Signal

**Turn state** is what a box is doing and whether it waits on you (`src/signals.rs`). It has one
writer, skein's plugin, and skein never reads a box's screen. `Reports::read`
(`src/signals/reported.rs`) reads everything a box reported once, into one value, and what the board
and the checks say of the box is worked out from it. `turn_state` (`src/signals.rs`)
asks three things in order: the launch record, where the shell that ran the agent says its process
is gone; the engine file skein's mod writes, which hears the moments a hook misses (a prompt
answered, a dialog dismissed, a turn interrupted); and last the plugin's command-hook edge, exactly
as written. Every answer carries its provenance (`StatusFrom`), so a row that rests on the edge alone
says so. What only the screen used to tell, and where each now comes from, is §11.1.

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
changed every `stream::TICK` (`src/stream.rs`). Why these rules are what they are is
[`a-signal-says-where-it-came-from.md`](decisions/a-signal-says-where-it-came-from.md).

### 2.4 Act

An act has no desired state and no check: doing it twice is doing it twice. There are four,
`act::Act` (`src/act.rs`): **say** (send a message, or answer the question an agent stopped on),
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
and failures in a row. A reconciler can name what it does not wait out its period for
(`Reconciler::on`): whatever did it says so with `reconcile::happened`, which knows no loop by name.
A pass that errs or panics is recorded and the next one runs; nothing a pass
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
| `pairs` (`gitgate::answer_by_pairs`, `gitgate::close_unanswerable`, `gitgate::finish_revokes`), every thirty seconds | a write request a standing pair grant covers, granted, one that could only be denied, closed with the reason, and a revoke that was cut short, finished |
| `browsers` (`fleet::browsers::serve`), every thirty seconds | a box's browser request fetched or refused |
| `disk-asks` (`diskask::settle_covered`, carrying out `state::disk::reconcile`), each minute | no disk ask left waiting once the allowance covers it |
| `moves` (`drive_moves` in `src/bin/skein-server/repomove.rs`), every thirty seconds | each repo's move going on from its record, or called off; the file of one that is over removed |
| `revocations`, `uploads`, every five minutes | a revocation retried, an abandoned upload removed |
| `heavy-jobs` (`jobs::watch_jobs`), its own clock | the fleet's heavy-work queue |
| `paired-machines` (`machine::look::look_once`) | the machine port as its switch says, each paired machine told this one's status, and its own heard |
| `visiting-boxes` (`remotejob::remove_unpaired`), each minute and when a pairing ends | no box here for the jobs of a machine that is no longer paired |
| `fleet-disk` (`announce::watch_fleet_disk`), `box-resources` | the fleet's disk and each box's resource file |
| `git-check` to `repairs-check` (`health::LOOKS`), each on its own period | the last result of each health check, which the report, `/api/health` and the Inbox read |
| `unowned` (`fleet::reconcile_unowned`) | what still runs and belongs to no box reported, the empty cgroups of deleted boxes removed |
| `tidy-facts`, `tool-caches` | what each box's git says about its clean items; tool caches pruned |
| `usage`, hourly | the fleet's usage |
| `releases` (`update::released::watch`), hourly, asking at most once a day | the latest release of skein, for the page's line |
| `versions`, `rollout-restarts` (`state::versions::reconcile`), `memories` | new agent CLI and toolchain versions tested and rolled out to idle boxes; each repo's memory committed |
| `restarts` (`fleet::restarts::pass`, carrying out `state::notice::step`), every two seconds | each box of "Restart them all" told, and restarted once it is idle or due, three at a time |
| `fleet-owner` (`fence::beat`), its own thread, every five seconds | this server still the owner of the volume, or stopped |
| `docker` (`dockerd::look_once`), its own thread | the sandbox's Docker daemon alive |

Server start also runs one-shot repairs before the loops: `fleet::heal_fleet` and the sweeps beside
it. The port answers meanwhile, with the page and a 503 that says which step it is on, and does
nothing it is asked until they are done (`src/bin/skein-server/starting.rs`, SKEIN-2120).

`src/operation.rs` holds a box's lifecycle operations and which remembered answers each one makes
wrong. No reconciler is handed an operation as a value.

---

## 3. Topology

```
host
  ├── the fleet's way   sbx, skein's own VM (`skein-fleet`) or an Incus container
  └── warden            optional, with sbx; audits, observes, keeps a tunnel open (§6)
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
Every host act, the warden or not, is one command skein shows the person: `sbx`'s, `skein-fleet`'s
or `incus`'s, by the way the fleet runs (`place::Way`,
[`a-fleet-runs-in-one-of-three-ways.md`](decisions/a-fleet-runs-in-one-of-three-ways.md),
[`warden-audits-and-observes.md`](decisions/warden-audits-and-observes.md)).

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

### 4.1 What a box runs for skein is skein's, and read-only to the box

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

### 4.2 "Restart to apply"

A start keeps in the box's `PlaceRecord` what it was started with (`BornAs`): the spec, the walls
rendered from it, and the environment skein sets in the box, name and value.
`fleet::why_cover_is_stale` is one comparison of that with now, in two halves:

* **What skein was told** (`respecified`): the stored spec against `BoxSpec::now`, field by field.
  The function takes the spec apart without `..`, so a field added to `BoxSpec` does not compile until
  somebody says which reason it is, or why a change to it is none.
* **What skein's code makes of it** (`remade`): the stored walls, environment and inherited names
  against the ones today's code makes *from the stored spec*. A difference there is the last update's
  and reads `launcher`. A session name that changes is noticed here.

| Reason | Fields |
|---|---|
| `workshop`, `exposure` | `privileged`, `mounts` (empty or not) |
| `mounts` | `mounts`: one added that is there to be covered, for a covered box |
| `store` | `store`, `master` |
| `scope` | `repo` |
| `moved` | `fleet_root`, `root`, `state` |
| `telemetry` | `telemetry` |
| `agent-cli`, `rust-toolchain` | `versions` |
| `cgroup` | `boxes_cgroup`, onto agent's user manager |
| `broker-address` | `gh_broker`, when both name a broker |
| `home` | `mounts` that left skein's home open (SKEIN-2012) |

**No reason**, each because a restart is not what a change to it needs: the memory limits and
guarantees, which are applied to running boxes; a mount taken away, which stays hidden; the paths of
the sandbox's own user, which are read from whoever asks; and the project's kinds (`kinds`), which
only say where its tools keep their caches. An agent adding a `package.json` is ordinary work, and a
badge that comes up for that teaches people to ignore the badge, so the new caches wait for the next
start, whenever it is. Two directories are the same when they
resolve to the same one.

**Three things stay beside the spec.** The launcher's text and the shims' bodies are a program and
not an input, so `launcher_revision` stays while there are any. The kit is run by a provision after
the start (`kit`). The route to GitHub is what the start left behind, not what it was told
(`gh-broker`). *Not covered*: the start's own Rust past the walls and the environment (the binds of
`fleet::binds`, the gitconfig, the signal wall), whose result depends on what it finds in the
sandbox, so a release that changes only those does not ask for a restart.

**A box started before the spec was kept** has none in its record. It is held to what its record
does say (`respecified_unrecorded`): the launcher revision, its walls and their inputs, its cover,
its telemetry and its versions. What skein sets in every box is compared with a hash of what it set
when the spec began to be kept, so such a box is left alone until that changes.

**No credential is in the record**: the spec holds the names a box inherits and never a value, and
the directory a broker's key is in and never the key. **A box cannot write its record**: `places/`
is under skein's home, which a covered box cannot open.

The words for each reason are `fleet::RESTART_REASONS`, for `skein doctor`, and
`BOX_RESTART_REASONS` in `cockpit/src/boxview.mjs`, for the page; a test holds them equal.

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

Three laws hold for both: never report a problem without the action that resolves it, never show an
observation without its freshness, and a destructive action says what is lost, including when that is
nothing.

**A person is never stranded.** A failure says what happened and what to do, and then skein notices
when it is done and carries on unasked. It either watches for something specific, and says what, or
offers a control; "try again" is the fallback, not the mechanism.

Why:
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
`src/sandbox.rs`), and those run in-process. Declared files are still written under a lock
(§2.1), for the writes the server makes on behalf of several tabs at once.

---

## 11. Turn state, in detail

**skein's plugin writes a box's turn state, and the host reads nothing else** (SKEIN-1523).
`turn_state` (`src/signals.rs`) asks, in order, and the first with a word decides. Each is in
the box's own reports, `<fleet root>/.skein/reports/<box>/`, which only that box can write (`src/reports.rs`, SKEIN-1896):

1. the launch record the shell that ran the agent writes, `agent.json`
   (`agent_launch`, `launch_decides`; below), which also decides a Claude agent that started and
   from which nothing has come since (the hook heartbeat, `hook-log.jsonl`, not touched, no
   engine beat, no edge): `agent-starting` for its first minute, `not-started` after it
   (`before_first_hook`, §11.1). Five agents started on 2026-12-21 ran their first hook 0 to 3 s
   after their launch record;
2. the engine signal the plugin's mod writes from inside the session,
   `mod.json` (`engine_signal`, `engine_decides`), whose `Blocked` kinds are
   `permission` and `question`;
3. the hook edge the plugin's command hooks write, `turn.json` (`status_edge`), as
   written: a busy claim past 45 minutes is dropped, and nothing else corrects it.

`StatusFrom` (`launcher`, `engine`, `edge`) is on the row as `status_from`. The unattended idle test
(`fleet::idle`, through `board::engine_state` and `board::engine_exact`) reads the engine alone, and a
box it does not have a word for is not known to be idle.

### 11.1 What the screen said that the plugin does not, since SKEIN-1523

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
  `rate_limit` with "not your usage limit". `attention.ts` writes the first into the engine
  file as `limit` (mark 100, by `onMeasure`), and the row's headline says when it resets
  (`engine_limit_line`). While the wake holds messages for that limit, the file's `mail` says how many,
  whose and until when, never their words (`tellHeld` in `wake.ts`, SKEIN-2191), and the row has it as
  `BoxView::held_mail` (`engine_held_mail`) while the box runs and its mod beats.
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

# One outbox, one inbox

SKEIN-1517, a Phase 2 foundation. Written against master `9d8b6f1b` on 2026-12-15. The owner
answered its five questions the same day (§5), so they read as decided. Slices 1 to 9 are built:
questions, permission prompts, rule asks, disk asks, packages, restart and measure asks and git
writes are in the outbox, withdraw and supersede cover every kind a box can take back, and skein
reads no old drop-box (§3 says what each built).

The item asks for four things. Each box gets an outbox that only it writes. Each box gets a
read-only inbox whose answers are typed and name the request they answer. Each box gets a signal
directory. The request queues and the sentence parsing go. A box can withdraw or replace a
request, and a lost answer cannot strand it. Questions, package, write and disk requests must use
the new path before the item is done. SKEIN-1489 is folded in: a box that files a write request by
mistake cannot take it back, so every accidental push costs the owner a card.

## 1. What there is today

### 1.1 The drop-boxes

The launcher makes six request directories for every box, at fleet scope and before `bwrap`
starts. Inside the box all of `.skein` is read-only, and each of these six is bound back
read-write for this box alone:

```
for asking in substrate gitgate asks jobs ports claims; do        # src/box-session.sh
  binds+=(--bind "$drop" "$drop")                                 # src/box-session.sh
```

So **the directory is the box's identity**, and every reader overwrites the file's `box` field with
the directory name. One property of today's layout matters for what follows. The queue root is
read-only, not hidden, so every box can read every other box's requests, across repos too. The
package shim depends on this to merge the same package asked for by two boxes.

| path | what the box writes | who reads it | how the answer comes back | if the answer is lost |
|---|---|---|---|---|
| **package**, `substrate/requests/<box>/<id>.json` | `{id, box, kind: apt\|npm\|playwright, packages, why, asked}`. Written by the sudo shim, or by `skein_request_package`, both through `skein box-request package`. The id is `<utc time>-<pid>` | `substrate::list` (3 production callers: `queue::waits_on_owner` and two in `fleet::browsers`) and `substrate::fleet_requests` (2: the cockpit route and the Inbox) | The decision is kept on the host at `substrate/<box>/<id>.json`. The inbox gets the sentence `package request <id>, granted`, and later `installed` or `not installed: <why>`. skein also writes `state` back into the box's own file "as a courtesy" | The box sees the request as waiting for ever. The shim merges against the courtesy `state` (the launcher's scan, then), so if that write-back also failed, every re-ask prints "already asked … pending" and files nothing. Install runs only right after the press (`src/bin/skein-server/fleet.rs`), so a server that stops between the two leaves a granted request that is never installed |
| **write**, `gitgate/requests/<box>/<id>.json` | `{id, box, repo, reason, asked}`. Written by the git shim on a refused push (`src/git-shim.sh`, reason `pushing <branch>`), or by `skein_request_write` | `gitgate::list` (1 production caller) and `gitgate::fleet_requests` (2) | The decision is on the host, the grant is in `git-grants.json`, and the token lands in the box's read-only token directory. The inbox gets `write request <id>, granted\|denied\|revoked`, and the courtesy `state` is written back | The token still arrives, so the push works. The dedupe has the same failure as the package shim |
| **disk**, `disk-allowance` in the package drop-box | One file with no extension, `{id: d-…, size, why, asked}`, written by `skein_request_disk` | `diskask::fleet_asks` (2) and `diskask::for_box` (1, the signal writer) | The decision is in the box's declared state, one per box. The inbox gets `disk request <id>, approved\|denied`, and the signal file carries the same thing as `disk_ask` | The signal file is rewritten every tick, so the answer survives a lost line, but `skein_requests` reads only the inbox |
| **question**, `asks/requests/<box>/<id>.json` | `{id: q-…, question, options, recommended, item, asked}`, written by `skein_ask_person` | `asks::fleet_asks` (2) and `asks::list` (1) | The decision is kept on the host at `asks/<box>/<id>.json`, written **before** the inbox line (`src/asks.rs`). The inbox gets `question <id> "<question>", answered "<answer>"` or `… was dismissed without an answer` | The box reads the question as waiting for ever, and the question keeps one of its five slots. Five lost lines leave the box unable to ask anything |
| **permission**, `asks/requests/<box>/permission/<id>.json` | `{shape: permask-1, id, session, tool, input, rules, …}`, written by the plugin on the engine's own `PermissionRequest` | `permask::fleet_prompts` (3) | `$SKEIN_STATE/permission/<id>.json`, typed, naming the id. The box polls for it | The engine's own dialog is still open, so nothing is stranded. When the call settles, the box deletes its file, which is today's only withdraw. This row is the path before slice 5 (§3), which moved the prompt into the outbox as a `permission` envelope settled by a `withdraw` |
| **rule**, `asks/requests/<box>/rule/<id>.json` | `rule-ask-1`, the box's proposal to change a rule the owner set | `box_rules::fleet_rule_asks` (1) | The owner's record `$SKEIN_STATE/rules.jsonl`, read-only in the box | The box folds the log again whenever it reads it. This row is the path before slice 5 (§3), which moved the ask into the outbox as a `rule` envelope |
| **restart**, `restart-when-idle`, and **measure**, `measure-disk`, both in the package drop-box | A file whose presence is the whole request | `fleet::versions::restart_requested` and the resource signal writer | For a restart, skein deletes the file and leaves a `restarted` note. For a measurement, the signal file updates | A request that is only a file's presence cannot be lost. `skein_resources restart: cancel` deletes the file, which is the other withdraw that exists |
| **job**, `jobs/requests/<box>/<id>.json` plus `.bump`, `.files`, `.out` and `.exit` side files | `{id: j-…, class, argv, cwd, pid, started, state, cores, …}`, written by `skein-job` | `jobs::read_requests` (1), on a two-second tick | `signals/jobs.json`, typed and keyed by id, which the wrapper polls each second. skein also makes an empty `<id>.out` **in the box's drop-box** for a remote job it gives up | After 30 s with no answer, the wrapper runs anyway under the box's own lock (`src/plugin/bin/skein-job:371`) and never asks again |
| **port**, `ports/requests/<box>/<port>` | The file's name and mtime, from `skein-port` | **nothing in skein** (`src/ports.rs`). Other boxes read it | Synchronous, on stdout | Not applicable: this is a lease between boxes, not a request to skein |
| **claim**, `claims/requests/<box>/<hash>` | The file's presence and mtime, from `skein-claim` | **nothing in skein** (`src/claims.rs`). Other boxes read it | Synchronous, through the exit code | Not applicable, for the same reason |

The owner's Inbox reads six of these lists at once: questions, packages, writes, disk, permission
prompts and rule asks (`src/queue.rs`). Four modules each carry their own copy of one rule,
"the host's decision wins over whatever the box's file says": `decided_over` in `asks`, `diskask`,
`substrate` and `gitgate::decide`.

### 1.2 The inbox, the mailbox and `signals/`

* **The owner inbox** is `$SKEIN_STATE/inbox/`, which lives in the box's state directory and is
  bound read-only into the box (`src/fleet/walls.rs`). That property is the whole mechanism:
  nothing in a box can have written what is in it. It is a log of messages, one file per event,
  named by the nanosecond it was sent: `{from: skein, kind, body, ts}`. It has no schema field and
  no typed reference to a request. It has one writer, `mailbox::send_message`. Five production
  callers send answers through `mailbox::send_answer`, one sends through
  `mailbox::send_question_answer`, and two send notes (`fleet-disk` and `restarted`). Nothing ever
  prunes it.
* **Seen** is tracked inside the box, in `~/.skein-mail-seen`, a list of file names. The host never
  learns whether an answer was read.
* **The shared mailbox** is in the repo's store, and every box of the repo can write it. It is
  box-to-box mail and carries no answers from skein. This design leaves it alone, and DECISIONS G1
  keeps it.
* **`signals/`** already exists. It is in the same read-only state directory, and skein writes
  `resources.json`, `repo.json`, `jobs.json`, `machines.json` and `remote/` into it.
  Every one of these is a level that skein rewrites on its tick. This is the item's per-box signal
  directory for skein-to-box signals, and it needs no new mechanism.
* **Box-to-skein signals** (`status/<box>.mod.json`, `sessions/<box>.json`,
  `tasks/<box>.json`) lived in the repo's shared store. Any box of the repo could write any of them,
  so a box's identity there was a field inside the file, checked by `signals::signal_is_ours`. They
  are in `<fleet root>/.skein/reports/<box>/` now, bound as the outbox is (SKEIN-1896, §5 answer 1).

### 1.3 Where skein reads sentences instead of fields

Each place below is a contract written as prose and read back with a regex:

1. `answer_for` in `src/plugin/bin/skein-mcp` matches each inbox `body` against
   `^<queue> request <id>, (granted|denied|installed|not installed: (?P<why>.+)|revoked|approved)$`
   (`OUTCOMES`, `src/plugin/bin/skein-mcp:1566`). It matches question answers against the quoted
   form and against two older forms.
2. `src/plugin/hooks/wake.ts` matches the same question shapes again, in TypeScript.
3. The request tools learn the id of the request they just filed by reading the launcher's own
   sentence: `re.search(r"[Rr]equest (\S+) is ", done.stdout)` (`src/plugin/bin/skein-mcp:1848`).
   If that sentence is ever reworded, every request reports "not recorded".
4. Both directions were written as sentences, now `format!("{} request {id}{asked}, {}", a.queue, late(outcome))`
   (`src/mailbox.rs`), so a reword of the owner's wording was a protocol change. Slice 1 made
   the fields the protocol and the sentence only what a person reads.

The last-message reading (`signals::classify_message`) also reads text, but it reads the agent's
narrative, not a request, and is out of scope here. The screen grammar that read the agent's screen
went in SKEIN-1523.

## 2. The target shape

### 2.1 Three places per box

| place | path | written by | read by | kind (architecture §2.1) |
|---|---|---|---|---|
| **outbox** | `<fleet root>/.skein/outbox/<box>/` | that box alone | skein | *requested*: an untrusted writer, never authoritative |
| **inbox** | `$SKEIN_STATE/inbox/` | skein alone | that box | *artifact*: written by the privileged side, read-only to the box |
| **signals** | `$SKEIN_STATE/signals/` | skein alone | that box | Signal, *level* |

The outbox and the inbox are in different directories under different mounts, which is the rule
§2.1 sets for *requested* state: "never in the same directory as the artifact it produces".

### 2.2 The envelope

One file per envelope, `<id>.json`, written to a temporary name and renamed into place:

```json
{ "schema": 1, "id": "p-3f9a2c1d", "kind": "package", "at": "2026-12-15T10:02:11Z",
  "supersedes": "p-81c0aa42",
  "body": { "manager": "apt", "packages": ["libnss3"], "why": "playwright needs it" } }

{ "schema": 1, "id": "x-0b7e5d19", "kind": "withdraw", "at": "2026-12-15T10:03:40Z",
  "withdraws": "w-77aa0e21" }
```

* **`id`**: the box chooses it, `[A-Za-z0-9._-]{1,64}`, and it must equal the file name. It is
  unique within this box. Ids from two boxes never meet, because the pair of box and id names a
  request, as ISO-7 already requires. The kind's letter at the front is only for people reading it.
* **`kind`**: one of `question`, `permission`, `rule`, `package`, `write`, `disk`, `restart`,
  `measure`, `more-time` or `withdraw`. The kind decides the shape of `body`, and an unknown kind is refused
  with a reason in the inbox.
* **`supersedes`**: on any kind except `withdraw`. It names a request of the **same kind** from this
  box, which this one replaces (§4).
* **`withdraws`**: only on `withdraw`, which has no `body`.
* **`at`**: the box's own clock, shown to people and trusted for nothing.
* **`session`**: optional, the agent session that filed it (SKEIN-1566). The box's word, and only
  that box's own answer turns on it: an answer that comes once another session is running in the
  box, or the box has started another turn since `at` that the harness did not begin, is marked
  `late` (`transcript::answered_late`).
  A value that is not a session id is refused. It is stamped from the session the box's engine
  signal names, `mod.json` in the box's own reports (SKEIN-1896; `live_session` in
  `src/fleet/boxrequest.rs`, which stamps the package and write requests and which skein-mcp asks
  through `skein box-request session`), because that signal is
  what the host judges against, and stamped from anything else the two can disagree (SKEIN-1951).
  `CLAUDE_CODE_SESSION_ID` was the source first, and it is fixed when a process starts: a `/clear`
  or a resume moves the conversation to a new session id in the same process with no
  `session.start` (the engine's `SessionEndInput`), and skein-mcp, started once with the CLI, is not
  started again, so its asks went on naming the ended session. The plugin's attention module moves
  the signal to the session bound at every event of the session (`keep`), and permask names
  the bound session in a permission ask, since the cockpit offers only the signal's session's asks.
  A box restarted keeps its session: it starts its agent with `claude --continue`, which goes on
  writing the conversation's transcript, and `$.session.id()` is that transcript's name (the
  engine's types), so the signal names the session it named before, and an ask made before the
  restart is not late once the box beats again (SKEIN-1956). Read off a box restarted with
  `--continue` across Claude Code 2.1.220 to 2.1.347: one transcript, one `sessionId` in every
  line, and the live process's `CLAUDE_CODE_SESSION_ID` and scratchpad named the same id.

skein reads each envelope **once**, through the drop-box reader
(`boxfile::drop_box_dir`: no link, no FIFO, a regular file, at most 64 KB). It then copies the
bytes it read into its own record on the host, `outbox/<box>/<id>.json` under the skein home. That
copy is what the cockpit renders and what a decision acts on, which is the rule of architecture
§2.2: "the approving side keeps the bytes it rendered and acts on those". After that, rewriting or
deleting the box's file changes nothing. Taking a request back is an envelope, not a deletion,
because a deletion looks exactly like a file lost by accident.

**A second file under an id skein has already copied is told in a note, not answered**
(SKEIN-1907). It cannot be answered: the inbox holds one answer per request (§2.4), so a refusal
filed under that id would replace the request's own `received` or the owner's words, and the box
would lose the answer it is owed. So the copy pass compares the box's file with its copy, and when
they differ it leaves the box one note, `{kind: "rewritten", …}`, named by time like any other
note, saying that the rewrite changes nothing and that the way to change a request is a new one
that supersedes it (§4). It is told once per id: a marker, `<id>.rewritten`, is written beside the
copy only after the note is, so a note that could not be written is tried again on the next pass,
and a told one is never told again. The request's answer is untouched.

**A file whose name cannot be an id is never read**, because an answer is named by its request's
id and there would be nothing to name it by. skein skips it, and the box sees it instead:
`skein_requests` lists every file in its outbox that is not `<id>.json` as `unreadable`, in the
`envelope` queue, with why (SKEIN-1907). It is never listed as a waiting question, and
`skein_withdraw` refuses an id taken from its text, naming the file, rather than file a withdrawal
skein would refuse (SKEIN-1908).

**skein deletes such a file seven days after the box last wrote it** (SKEIN-1908), as it deletes a
settled envelope (§5), and the listing says when, in `deleted_at`. The other way was to leave it
until the box removes it, which the box can do, since it writes its own outbox. Deleting it is
chosen because nothing waits on it: no answer will come, so it is final the moment it is written,
and a file left to an agent that has forgotten it would be listed to that box for as long as
the box lives. Its modification time is the only time there is, because skein holds
no record of a file it never read; a box that writes it again starts the seven days again, which is
its own affair. A name starting with a dot, where the tools write an envelope before naming it, and
a directory are left alone (`outbox::delete_settled`).

**An envelope skein refused before it read its kind**, such as one that is not JSON, is answered
`refused` in the `envelope` queue (§2.4). `skein_requests` lists it from that answer, with why, for
a day after the refusal, as it lists a withdrawn question (§4), and never as a request of the kind
its text claims, so it holds no question's slot (SKEIN-1908).

skein lists the whole outbox on every pass, the same two-second tick the job queue already runs.
Ingesting is therefore reading a level, and a missed filesystem event costs nothing.

**The module split.** `outbox` knows envelopes and no kind, and depends only on `boxfile` (to read
what a box wrote), `config` (skein's home, where the copies are) and `util` (the fleet root, a box's
name and the lock), as `docs/modules.toml` holds it. Each kind passes `outbox::copy_box` a judge, a
function that takes an envelope it reads or refuses it with a reason, and says whether it ends the
request it names. For questions that is `asks::copy_box`. So a kind depends on `outbox`, never the
other way, and a kind moving into the outbox adds a judge rather than an edge.

### 2.3 One bind, and what it still keeps apart

The six-entry loop becomes one directory per box, `<fleet root>/.skein/outbox/<box>/`, made at
fleet scope before `exec bwrap`, as the drop-boxes are now. Under the cover, the order is:

```
--ro-bind  <fleet root>/.skein                .skein           # as today
--tmpfs    <fleet root>/.skein/outbox                          # new: hide every outbox
--bind     <fleet root>/.skein/outbox/<box>   (same path)      # bring back this box's own, writable
--remount-ro <fleet root>/.skein/outbox                        # then make the cover read-only
```

The tmpfs alone is not enough: bwrap makes it writable, so a box could make a directory under
another box's name in it. That directory would exist in this box's namespace alone, and a tool that
wrote there would report a question filed that nobody can see. So the cover is remounted read-only
after the bind, which leaves the bind, a mount of its own, writable.

This is the threat model's "Where a box stands" with one change, and it is the inversion
`docs/decisions/a-box-is-covered-not-enumerated.md` R2 asks for: cover the parent, bind back what is the box's own, and list nothing
else.

* **A box writes only its own outbox.** No other box's outbox is mounted for it at all.
* **A box no longer reads another box's requests.** Today any box of any repo can read every
  other box's questions, which breaks "between repos" in `docs/decisions/repos-are-the-trust-boundary.md`.
  The one thing that used the read, merging the same package asked for by two boxes, moves to the
  host. There it is one card naming every box that asked, which is what "one decision for the
  whole fleet" meant in the first place.
* **The workshop box is unchanged.** It sees the fleet root read-write, so it can write any outbox.
  This is `docs/decisions/a-box-is-covered-not-enumerated.md`'s third path and its one deliberate escape, and nothing here narrows or
  widens it.
* **A Docker container reaches everything**, as the threat model's table already says. No row of
  it changes.

The inbox and `signals/` need no new mount, because both are already in the read-only state
directory.

### 2.4 The inbox holds answers, one per request

The inbox stops being a log of messages and becomes **one file per request, named by its id**,
holding skein's current word on that request:

```json
{ "schema": 1, "kind": "answer", "request": "p-3f9a2c1d", "request_kind": "package",
  "state": "installed", "at": "2026-12-15T10:09:02Z",
  "detail": null, "answer": null, "late": false, "superseded_by": null }
```

`state` is one closed set for every kind:

`received` → `granted` | `denied` | `answered` | `dismissed` | `approved` | `installed` |
`not-installed` | `revoked` | `withdrawn` | `superseded` | `refused`

* `received` means skein has read the request, and it is in front of the owner or with whatever
  handles it. This is new. Today a box cannot tell "skein never saw it" from "the owner has not
  answered yet".
* `refused` carries the reason in `detail`, which is how a malformed envelope, a box over its
  limit or a reused id is told.
* `answer` holds the owner's words for a question, `detail` holds why a package did not install, and
  `late` is the flag for an answer that came after the turn or the session that asked had ended
  (SKEIN-1566). As built, an answer also quotes what was asked, in `question`: a question's words,
  and for a decision on a package, write or disk request what it asked for, so a restarted session
  is never handed a bare answer.

Notes that answer no request, `restarted`, `fleet-disk` and `message` (the owner's words from the
Inbox, SKEIN-2085), stay in the inbox as
`{kind: "note", …}` files named by time, as today. They are events, not answers.

**The box reads fields and never a sentence.** `answer_for`, the `OUTCOMES` table and the regexes in
`wake.ts` are deleted. The wording the agent sees is written box-side from the fields, so a change
of wording is no longer a change of protocol.

### 2.5 A lost answer cannot strand a box

**The inbox is kept equal to skein's records, every pass.** Every inbox file is computed from
records that skein alone writes: the copied envelope plus that kind's decision record (the
existing `asks/<box>/`, `substrate/<box>/` and `gitgate/<box>/` files, the declared disk flag, and
the permission answer). This is an Operation in the sense of architecture §2.5:

* **desired**: for every request skein has copied, `inbox/<id>.json` holds what the records say;
* **check**: the bytes are equal, unequal, or `unknown` when the state directory cannot be read;
* **doer**: skein, idempotent, on every pass and at once after each decision;
* `unknown` drives nothing, as §2.4 requires.

A write that was lost, or a server that stopped between writing the record and writing the inbox
(`src/asks.rs` chose that order so a loss would read as the question still waiting), is
mended on the next pass. The four copies of `decided_over` become this one projection, one function per kind.

**The box's rule**, the one the plugin tools and the keeper follow:

1. The box's outbox and its inbox together are everything it needs to know, and it can read both
   again at any time.
2. A request with an inbox file is wherever that file says, and nothing is owed.
3. A request with **no** inbox file is ambiguous until skein has looked. `signals/resources.json`
   carries skein's own time on every tick. If that time is later than the request's file by more
   than one tick, skein has looked and has not received it, so the box files it again under a new
   id with `supersedes` naming the old one. Otherwise it waits.
4. Re-asking is always allowed. A `superseded`, `withdrawn` or `refused` request holds no slot, so
   the limit of five waiting cannot be eaten by answers that were lost.

The wake (`wake.ts`) and the turn-boundary hooks stay edges that only speed things up. Besides the
owner's answers to questions and disk asks, the wake tells an idle agent of skein's refusal of what
it filed, with skein's reason, and of the `rewritten` note (§2.2), since in both the agent may be
waiting on something that will not come (SKEIN-1907). §2.7 says which answers are mail and which
wake, kind by kind. They keep
their seen marks keyed by request id and state instead of by file name, so a request moving from
`granted` to `installed` is told once for each state. Missing one costs nothing, because
`skein_requests` and the compaction keeper read the level.

### 2.6 What it is composed of

Rule 2 of `CLAUDE.md` asks whether this is a composition of the five primitives. It is, with
nothing added:

| part | primitive |
|---|---|
| an envelope in the outbox | State, *requested* |
| skein's copy of the bytes, and every decision record | State, *recorded* or *declared*, with skein as the sole writer and under a lock |
| the inbox | State, *artifact*, kept by an **Operation** (§2.5) |
| `signals/` | Signal, *level* |
| the outbox listing, read each pass | Signal, *level*, Source `file` |
| a new file arriving, a wake, a turn-boundary delivery | Signal, *edge*, which only speeds the level up |
| the owner's answer | **Act**, guarded by id: an id that is already decided is refused (§2.4 of the architecture), and its outcome channel is the inbox |
| a box filing, withdrawing or superseding | an Act of the box's. To skein it is only *requested* state to read |
| installing a granted package | an **Operation**: desired "installed", checked against the decision record |

### 2.7 What the agent is told, kind by kind

An answer reaches the agent by three paths. **Mail** is what the turn-boundary hooks hand it:
`mailbox.sh inbox` as a prompt is submitted and `mailbox.sh stop-check` as a turn stops, which
holds the stop until the agent has read it. **The wake** (`wake.ts`) starts a turn in an idle
session. **The level** is what the agent reads when it looks: `skein_requests` for questions,
disk, package and write requests, the compaction keeper's lists (`keeper.ts`) for rule asks, and
`skein_resources`'s `disk.measured_at` for what became of a measure ask.
Every answer is in the level. Two rules choose the rest (SKEIN-1914, SKEIN-1918):

* **An answer is mail when it tells the agent something it cannot know until it is told**: the
  owner's answer, or skein's refusal. One that tells it only what it did is not: `received` says
  skein has what it filed, and `withdrawn` and `superseded` are what its own withdrawal or newer
  ask made. As mail, each held up the agent's next stop for words that ask nothing of it.
  `mailbox.sh` leaves those three states out of `owner_for_me`, which `inbox`, `stop-check` and
  `unread` all read, and a write's `revoked` that names the box's own withdrawal in `by`, and a
  measure ask's `granted` (below).
* **An answer wakes an idle agent only when the agent may be waiting on it with nothing else to
  do.** Mail that does not wake reaches the agent at its next prompt or stop. The wake marks what
  it tells delivered in the hooks' record, `~/.skein-mail-seen`, so the two never tell one answer
  twice.

| queue | mail | wakes | left to the level |
|---|---|---|---|
| `question` | `answered`, `dismissed`, `refused` | the same three | `received`, `withdrawn`, `superseded` |
| `disk` | `approved`, `denied`, `refused` | the same three | `received`, `withdrawn`, `superseded` |
| `rule` | `approved`, `denied`, `refused` | none | `received`, `withdrawn` |
| `permission` | none | none | every state, and only the plugin reads it |
| `package` | `granted`, `installed`, `not-installed`, `denied`, `refused` | `installed`, `not-installed`, `denied`, `refused` | `received`, `withdrawn`, `superseded` |
| `write` | `granted`, `denied`, `refused`, the owner's `revoked` | `granted`, `denied`, `refused` | `received`, `withdrawn`, `superseded`, a `revoked` the box's withdrawal made |
| `restart` | `granted`, `refused` | none | `received`, `withdrawn`, `superseded` |
| `measure` | `refused` | none | `received`, `granted` |
| `more-time` | none | none | every state: `skein-more-time` waits for its answer and prints it |
| `withdraw`, `envelope` | `refused` | `refused` | none |

Why each kind is where it is:

* **A disk ask is told as a question is.** An agent short of disk may stop and wait on the owner's
  answer as it waits on a question's, and `skein_request_disk` tells it the answer arrives in its
  inbox. So `wake.ts` wakes it for `approved`, `denied` and `refused` (`toldAnswer`), and before
  SKEIN-1914 it was told none of them until its next prompt. A refused disk ask is told with
  skein's reason and that the owner never saw it, as a refused question is. A refused withdrawal of
  a disk ask was already told in the `withdraw` queue, which wakes.
* **A disk answer is told as what the press did then, never as the allowance now** (SKEIN-1917).
  The wake reads an answer whenever it finds one unread, which may be long after the press: an
  approval that came while the agent was idle under a build that did not wake for disk was still
  unread after the update, and woke it once with "this box's disk allowance is now the size you
  asked for", though the allowance could have been changed since in the box's settings. So the
  line says the owner approved the ask at the answer's own `ts`, which raised the allowance to the
  size asked, or denied it, which left the allowance as it was. Both are true whenever they are
  read: `diskask::decide` raises the allowance before it writes the answer and refuses a size that
  would not raise it, and stamps the answer with the decision's time, as
  `diskask::recorded_answers` does when `crate::inbox` writes a lost one again. Two other fixes
  were weighed. Naming the size from the answer needs a field `Answers` does not have, which
  every constructor of it would grow (`inbox.rs` among them), and the answers already written, the
  very ones this is about, would not carry it. Skipping answers older than the session's start
  would leave unwoken the agent whose session was resumed or restarted while it waited, and that
  agent is the one the wake is for; an unread answer is unread whatever its age.
* **A rule ask is withdrawn in two places** (SKEIN-2184). The ask is a `propose` record in the
  box's own log as well as an envelope, and the keeper lists the box's asks from that log. So
  `skein_withdraw` appends `{"op": "withdraw", "proposal": <id>}` to the log and then files the
  `withdraw` envelope. `box_rules::fold` and the keeper's copy of it both read the record as ending
  a waiting ask, and replay the owner's records after it, so an answer stands over it. The envelope
  clears the Inbox's card and the Rules tab's. An ask the owner answered is not taken back:
  `box_rules::judge` refuses the withdrawal, naming the answer. The answer is written under the
  lock withdrawals are copied under, so of the two the first wins (§4). A plugin from before this
  refuses the withdrawal itself and writes no record, and skips one it finds in the log.
* **A rule ask's answers are mail and wake nothing.** The agent does not wait on one:
  `remember_rule` and `change_rule` return at once, saying the rule stands as it is until the owner
  accepts. Mail tells the agent of the owner's answer, and `skein_requests` lists the ask with it.
  `received` is not mail: the keeper lists an unanswered ask after every compaction.
* **A refused rule ask is told once, by mail or by the keeper, whichever is first.** The keeper reads
  skein's refusal back from the inbox (`withRefusals`, SKEIN-1913) and says it at a compaction.
  Since the hooks hand it over as mail too, the keeper says nothing of one already named in
  `~/.skein-mail-seen`, and appends the name of one it says, so the hooks find it delivered
  (`untoldRefusals`). The keeper refuses up front what skein would refuse, so this is rare.
* **A permission prompt's answers are not mail.** The box's `mailbox.sh` leaves every answer in the
  `permission` queue out of what its turn-boundary hooks hand the agent. Each prompt has at least
  two answers, `received` and then `granted`, `denied` or `withdrawn`, and `stop-check` blocks the
  stop while an unread one is left, so as mail every prompt would hold up the agent's next stop
  for words about a call that is already over. The plugin reads the owner's answer where it waits
  on it, `permission/<id>.json`.
* **A refused `permission` answer does not wake the agent.** A permission envelope is the plugin's,
  not the agent's, and while skein refuses it the engine's own dialog is still open in the
  terminal, so nothing waits on skein.
* **A withdrawal the owner's answer made moot is told in the `permission` queue.** The plugin
  withdraws a prompt when its call returns or its turn ends before it read the owner's answer. When
  the owner answered in the Inbox at the same moment, skein reads the withdrawal after the answer
  and refuses it (§4), and the answer stands. The call is already over, so the refusal asks
  nothing of the agent: `permask::judge` tells it in the prompt's own queue, where the two rules
  above keep it out of the wake and out of the mail. Told in the `withdraw` queue, as slice 5 first
  told it, it woke an idle agent with "skein refused your withdrawal".
* **A package request's outcome wakes the agent, and its grant does not** (SKEIN-1918). An agent
  that needs an apt package to go on may stop and wait for it as one short of disk does, and
  `skein_request_package` tells it nothing is installed until the owner approves and that the
  answer arrives in its inbox. What it can act on is the outcome: `installed`, `not-installed`
  with the install's last line, or `denied` with the owner's reason, and those wake it. `granted`
  is mail only. The owner's approval starts the install (`substrate::decide`), and an approval
  left with no outcome is installed by skein-server's pass over the records
  (`substrate::install_granted`, SKEIN-1894), so `installed` or `not-installed` always follows; a
  wake for `granted` would wake the agent twice for one ask, the first time to nothing it can use.
  Slice 7 added `received`, `withdrawn`, `superseded` and `refused` to the `package` queue
  (`substrate::QUEUE`, `substrate::judge`), and the two rules above place them as for a disk ask
  (SKEIN-1925). The first three tell the agent only what it did, so `owner_for_me`'s general state
  clause leaves them to the level, with no clause of the package queue's own. `refused` is mail
  that wakes (`toldRefusal`'s `package` arm): skein refuses one whose body it cannot read, whose
  `why` is more than one line, which names an unknown source or something that is not a package
  name (`Request::problem`), or whose `supersedes` names no package request of the box's, and draws
  no card for it, so the agent waiting for the package would otherwise wait on an answer the owner
  never sees. A refused withdrawal of a package request is told in the `withdraw` queue, which wakes.
* **A restart ask's answers are mail and wake nothing, and a measure ask's `granted` is left to
  the level** (slice 7, SKEIN-1925, SKEIN-1927). Neither is the owner's to answer: skein carries
  each out, and `skein_resources` returns at once, saying the restart comes once the turn ends and
  that `disk.measured_at` says when the disk was measured. `received`, and a restart's `withdrawn`
  and `superseded`, tell the agent only what it did, so they are left to the level by the general
  rule, as for every kind; a measure ask cannot be withdrawn, the tool files none while one waits,
  and skein refuses one whose `supersedes` names another (`self_asks::judge`, SKEIN-1927), so it
  never makes either. A restart's `granted` is mail: it tells the agent what skein did, which it
  cannot know until told, a restart reopening its conversation with nothing sent to it. A measure
  ask's `granted` is not (SKEIN-1927): `skein_clean` files a measure ask after every removal, so as
  mail each clean held up the agent's next stop once, for an answer nothing waits on. The agent
  reads when its disk was measured as `disk.measured_at` in `skein_resources`, so `owner_for_me`
  leaves this one answer out by a clause of its own. `refused` is mail for both, being skein's
  refusal. None wakes, because nothing waits on any. A
  restart ask is only a hurry: the restart rule moves a box behind on a version once it has sat
  idle for the grace whether or not it asked (`versions::restart_onto_rollouts`), so a refused ask
  costs the grace and nothing more, and a wake would start a turn in the very idle box that the
  rule waits to restart. A measure ask is only a hurry too: the resource tick measures every box's
  disk within five minutes regardless. A restart that stopped background work wakes the agent by
  its own note (`RESTARTED_KIND`), not by this answer. `toldRefusal` has no arm for either queue,
  and `wake.test.ts` holds that none of their answers wakes.
* **A write request's answer wakes the agent** (SKEIN-1918). The git shim files one when a push is
  refused, and `skein_request_write` says the answer arrives in the inbox, so the agent may be
  waiting to push. `granted` is written only after the grant is recorded, and only for a repository
  a token can be minted for (`gitgate::decide`, which refuses the press otherwise), so it is the
  agent's cue to push again; `denied` ends the wait. Both wake.
  Built in `wake.ts` (`toldWrite`). Slice 8 added `received`, `withdrawn`, `superseded` and
  `refused` to the `write` queue, and the two rules above place them as for a disk ask: the first
  three are left to the level, and `refused` is mail that wakes (`toldRefusal`'s `write` arm), since
  the agent waiting to push would otherwise wait on an answer the owner will never give.
* **A revoke is mail when the owner made it, and left to the level when the box did** (slice 8).
  `revoked` ends a grant, and nothing waits on that, so it wakes nothing either way. The owner's
  **Revoke** is news to the agent, so it is mail. Since slice 8 the box can end the grant itself,
  by withdrawing the request it was granted on (§4), and then `revoked` tells the agent only what
  it did, as `withdrawn` does. The two were one word in the inbox, so the box's answer now names its
  withdrawal in `by`, as a `withdrawn` answer does: `gitgate::revoke_as` passes it to
  `record_revoked`, which keeps it on skein's record as `revoked_by`, and `recorded_answers` reads
  it back, so an answer put back after it was lost still says who ended the grant. The owner's
  revoke carries no `by`. The answer's words say it too: "write request <id>, revoked by
  <withdrawal>: your withdrawal gave its grant back". A box's withdrawal ends every grant it holds
  for that repository, so a second granted request for the same one reads `revoked` by the same
  withdrawal.

## 3. Migration, in slices

Each slice can be merged on its own, and each carries its own one-time move of whatever already
sits in the old place, as `docs/decisions/move-forward-not-compatible.md` asks. After a slice
lands, nothing reads the old shape it moved.

**Slice 1. Typed answers** (required). `mailbox::send_answer` and `mailbox::send_question_answer`
write the fields of §2.4 beside `body`. `answer_for`, `OUTCOMES` and the `wake.ts` regexes read
fields only. The package and write requests say the id they filed or found on a descriptor the
caller names (`$SKEIN_REQUEST_ID_FD`, `src/fleet/boxrequest.rs`), so nothing reads it out of a
sentence. The
one-time move rewrites every existing prose answer in every inbox into fields, and drops any
answer it cannot read, saying so once.
*Test*: in `tests/plugin_tools.rs`, an inbox answer whose `body` is nonsense but whose fields name
the request is read as answered, and one whose body has the old shape but no fields is not.
*Sabotage*: put the body regex back in `answer_for`. Both assertions then fail.

**Slice 2. One answer per request, kept equal to the records** (required). Inbox answers are named
by request and state, `answer.<kind>.<id>.<state>.json`, so a box's hooks, which remember what they
told by file name, tell `granted` and then `installed` once each; a request has one file at a
time. The projection operation of §2.5 runs on its own ten-second tick (`inbox::keep_every_box`,
out of the job tick, which is outside this lane) and after every decision, which writes the same
file with the record's own time. Built: `inbox.rs`, and each kind's `recorded_answers`.
*Test*: answer a question, delete its inbox file, run one pass, and the file is back, the same.
With five answered questions whose lines were deleted, `skein_ask_person` still files a sixth.
*Sabotage*: return early from the pass. The file stays gone and the sixth is refused at the limit.

**Slice 3. The outbox, with questions** (required). The launcher makes `.skein/outbox/<box>/` and
adds the tmpfs and bind of §2.3. skein copies envelopes on the tick and answers `received`.
`skein_ask_person` writes a `question` envelope. Waiting questions in `asks/requests/<box>/` are
moved into envelopes once, and `asks` leaves the launcher's loop **after** `permission` and `rule`
have moved (slice 5). Until then the loop keeps that one entry.
*Tests*: a real-bwrap test, `a_box_writes_its_own_outbox_and_reads_no_others`, which files as itself
and as a neighbour and lists the neighbour's directory. A server test: a question filed by the tool
is in `queue::who_needs_you`, answering it writes `answered`, and the bytes the cockpit drew are
the bytes the copy holds after the box rewrites its file.
*Sabotage*: bind `.skein/outbox` read-write instead of `<box>`, and the write to the neighbour
succeeds. Drop the tmpfs, and the listing of the neighbour finds its file. Read the box's file at
the press instead of the copy, and the rewritten question is the one answered.

**Slice 4. Withdraw and supersede** (required). This is generic in the copying step, so it covers
every kind that has moved by then. It adds `skein_withdraw` (and `skein-mcp withdraw <id>`) and a
`supersedes` argument on every asking tool. The cockpit work is in §4.
*Tests*: a waiting question that is withdrawn leaves `queue::who_needs_you`, its inbox reads
`withdrawn`, and answering it afterwards is refused with the box's withdrawal named. A question
answered **before** the withdrawal is read keeps its answer, and the withdrawal is answered
`refused`. A superseding question takes the old one's card, and pressing on the old card is
refused.
*Sabotage*: ignore `withdraws` when copying. The card stays and the answer goes through.
Built for questions: the judge in `asks` (`judge_withdrawal`), the end kept beside the copy as
`<id>.ended` (`outbox::ended`), the tool `skein_withdraw` and `skein_ask_person`'s `supersedes`, and
the card's refusal (`inboxStale`). "The request's lock" is the box's copy lock
(`outbox::with_requests_lock`): one per box rather than one per request, since a box's requests
are few and nothing holds it for more than a few small writes. A withdrawal that worked has no
answer of its own; the request it took back reads `withdrawn`, naming it in `by`.

**Slice 5. Permission prompts and rule asks** (required for `asks` to leave the loop). `permask.ts`
files a `permission` envelope, and settling the call files a `withdraw` instead of deleting the
file. Rule asks become `rule` envelopes. Their answers keep their places (`permission/<id>.json` and
`rules.jsonl`) and are also projected into the inbox. `asks` leaves the loop.
*Test*: the existing `an_ask_is_the_boxs_whose_directory_it_is_in` and the plugin's `permask.test.ts`
cases, pointed at the outbox, and a settled prompt leaves the Inbox through a withdraw.
*Sabotage*: settle by deleting the file. The card stays.
Built: the judges `permask::judge` and `box_rules::judge`, and `inbox::copy_box`, the one pass
that judges every kind. It sits in `inbox`, a leaf above every kind, because `asks` dispatching to
`permask` would pull `permask` into the module knot; a withdrawal goes to the kind of the request
it names. A pass for one kind alone (`asks::list`'s, the Inbox's for prompts and rule asks) leaves
every other kind's envelope uncopied for the next full pass (`outbox::Take::NotMine`). The plugin
files through `hooks/outbox.ts`, which renames an envelope into place whole. A prompt the owner
answered here needs no withdrawal, so the plugin files one only when the call returns or the turn
ends first, and a session's start withdraws what an earlier session left unsettled. A withdrawal
of a rule ask was refused until SKEIN-2184 (§2.7). The inbox answers are
`permission` `received | granted | denied | withdrawn | refused` and `rule`
`received | approved | denied | withdrawn | refused`; the box's `mailbox.sh` does not hand a prompt's answer
to the agent, since the plugin reads it where it waits. A running box started before this slice
keeps its plugin and its binds: `permask::carry_old_prompts` files each prompt it finds in the old
drop-box into the outbox, leaves the old file for the old plugin to wait on, and files the
withdrawal when that file goes unanswered; `box_rules::carry_old_asks` moves rule asks as
questions are moved. The plugin itself files there when its outbox cannot be written.

**Slice 6. Disk** (required). `skein_request_disk` writes a `disk` envelope. Disk is a
one-at-a-time kind, so a new one supersedes the waiting one even without `supersedes`, which keeps
`a_new_ask_replaces_the_old_and_is_asked_afresh` true. The decision stays in declared state. The
duplicate `disk_ask` in the signal file stays (its contract only adds fields) until the band reads
the inbox.
*Test*: `a_disk_ask_approved_raises_the_allowance_and_the_box_is_told`, reading the typed inbox
answer. A new real-bwrap row for the disk ask, which has none today.
*Sabotage*: approve against the box's file instead of the copy. A size the box rewrote after the
render is the one granted.
Built: the judge `diskask::judge`, dispatched from `inbox::copy_box`, and a kind-scoped pass,
`diskask::copy_every_box`, for the Inbox and the press. One open ask is `outbox::Take::Supersedes`:
a judge that ends a request its envelope does not name, recorded as `superseded` like a named
supersede; the tool names the waiting ask too, so two asks in one second are copied in order. The
owner's answer is kept per ask (`disk-ask.<id>` in declared state, the old single `disk-ask` still
read for the ask it names), so every answer can be put back in the inbox. The inbox answers are
`disk` `received | approved | denied | withdrawn | superseded | refused`. A withdrawal of an
answered ask is refused: a raised allowance is not taken back that way. `diskask::for_box`, which
the signal file's `disk_ask` and the Inbox read, reads skein's copies. A running box started before
this slice keeps its tool and asks in `disk-allowance`; `diskask::carry_old_ask` files that ask into
its outbox once and leaves the file for the old tool to list. The sabotage as run: `decide` reading
the box's file is refused as a change, since the press still compares the size.

**Slice 7. Packages, restart and measure** (required). The sudo shim and `skein_request_package`
write `package` envelopes. The courtesy write-back into the box's file goes, and so does the
shim's merge over other boxes' files. The host merges the same package set into one card naming
every box that asked, and answers each box. Install becomes the operation of §2.6, so a granted
request with no install outcome is installed on the next pass. It needs a lease (`docs/decisions/five-nouns-replace-the-primitives.md`), which this slice adds, so that two passes cannot install it at the same time.
`restart-when-idle` and `measure-disk` become `restart` and `measure` envelopes, and
`restart: cancel` becomes a withdraw. `substrate` leaves the loop.
*Tests*: two boxes asking for one package make one card and two `installed` answers. A server that
stops between grant and install installs on its next pass. The existing
`a_box_cannot_make_the_package_queue_read_anything_but_its_own_files`, pointed at the outbox.
*Sabotage*: drop the pass's install step. The granted request stays uninstalled.
Built, for packages only: the judge `substrate::judge`, dispatched from `inbox::copy_box`, which
refuses with the reason a request `Request::problem` objects to, so a bad name never becomes a
card. A named supersede or a withdrawal ends a waiting request; a withdrawal of one the owner
answered is refused and the answer stands. The launcher files the envelope in the box's outbox
when it has one, and a repeat is collapsed against the box's own envelopes only, read open or
closed by skein's answer in the box's read-only inbox (`fleet::boxrequest`, `Asker::open`). The merge is
`substrate::merged_cards`: one card per ask, naming the other boxes in `also`, and
`substrate::decide` answers every box with that ask, each against skein's copy under that box's
copy lock. The inbox answers are `package` `received | granted | denied | installed |
not-installed | withdrawn | superseded | refused`. The lease and the pass were already there
(SKEIN-1894), so this slice added neither. A box started before it had an outbox is refused a
request, with a sentence saying so and that a restart gives it one (`Asker::outbox`,
test `a_box_with_no_outbox_is_refused_and_told_why`): skein reads the outbox alone, so a request
filed in the old drop-box would wait forever.
Built, for restart and measure: the judge `fleet::self_asks::judge`, dispatched from
`inbox::copy_box`. `skein_resources` files a `restart` envelope, `{"when": "idle"}`, and `cancel`
files a `withdraw` of the one waiting; it files a `measure` envelope, `{"what": "disk"}`, and so
does `skein_clean` after it removes something. Neither is filed while one waits. One restart ask
waits at a time (`outbox::Take::Supersedes`); a measure ask cannot be withdrawn, since it costs the
box nothing, nor supersede another, since the next walk answers every one waiting (SKEIN-1927). The restart rule reads skein's copies (`versions::restart_requested`), so an ask is
honoured only when the box is truly idle, as before, and a restart answers every waiting ask
(`self_asks::restarted`). The resource signal's tick walks the disk at once for a waiting measure
ask and answers it once a walk that began after skein copied it is in the file. What skein did is
kept per request in the box's declared state. The inbox answers are `restart` `received |
granted | withdrawn | superseded | refused` and `measure` `received | granted | refused`;
`skein_requests` does not list them, since no person answers them. A running box started before
this files its old files in its package drop-box: `self_asks::carry_old_asks` files each into its
outbox, removes the measure file as skein removed it once measured, and leaves the restart file,
whose removal, the old tool's `cancel`, withdraws the carried ask. `substrate` then left the
launcher's loop: what a box started before files there is carried by `substrate::carry_old_requests`,
`diskask::carry_old_ask` and `self_asks::carry_old_asks`, and the bwrap row
`a_box_writes_no_ask_package_or_write_queue_now_its_asks_go_to_its_outbox` holds it read-only.

**Slice 8. Writes** (required). The git shim and `skein_request_write` write `write` envelopes, and
the courtesy write-back goes. The shim's "already asked" check reads the inbox and the token file,
keeping SKEIN-1495's rule that an ended grant may be asked again. `gitgate` leaves the loop.
*Tests*: `a_box_cannot_answer_its_own_git_write_request` and SKEIN-1489's case: a box withdraws a
write it filed by mistake, and the card disappears.
*Sabotage*: let the shim trust `state` in its own envelope. An envelope saying `granted` stops a
real ask.
Built: the judge `gitgate::judge`, dispatched from `inbox::copy_box`, with the inbox answers
`received`, `granted`, `denied`, `revoked`, `withdrawn`, `superseded` and `refused`. The cockpit's
list and the owner's press read skein's copy, and `gitgate::decide` answers under the box's copy
lock, so of a press and a withdrawal the first written wins. A withdrawal of a granted request gives
the grant back, as Revoke does, and reads `revoked` (§4, the owner's answer 2); one of a denied or
revoked request is refused, saying why. The shim's "already asked" reads the one
`Asker::open` that the package ask does, and never a field of the request. A box started
before it had an outbox is refused a write request as it is a package one, and the git shim sends
its agent to `skein_ask_person` (test
`a_box_with_no_outbox_is_refused_a_write_request_and_told_why`). Tests `a_box_withdraws_a_write_it_filed_by_mistake_and_the_card_disappears`
and `a_box_gives_back_its_write_grant_by_withdrawing_it` (`src/gitgate/decide.rs`),
`an_envelope_saying_granted_does_not_stop_a_real_ask` (`tests/git_write_request.rs`), which the
sabotage fails, and the bwrap rows above. With writes read, every kind in `request::KINDS` has its
judge, so the copy's "not read yet" refusal is reached by no envelope.

**Slice 9. The old drop-boxes go.** Slices 5 to 8 each carried what a box started before them
filed in its old drop-box into its outbox (`carry_old_questions`, `carry_old_prompts`,
`carry_old_asks` in `box_rules` and in `self_asks`, `carry_old_ask`, and `carry_old_requests` in
`substrate` and in `gitgate`). They are deleted, and every copy pass lists the outbox alone
(`outbox::filing_boxes`). The plugin files and reads in the outbox alone too: `skein-mcp`'s tools,
`permask.ts` and `keeper.ts` no longer fall back to the asks or package drop-box, so a box with no
outbox it can write is told `not-recorded`, a permission prompt is left to the dialog, and a rule
ask waits in the box's log. A box still running from before slice 5 is moved by its next start,
which binds it an outbox; a request it left in a drop-box is not carried, and it asks again.
*Tests*: the tests that planted a request in a drop-box file it as an envelope, and
`a_lost_package_answer_comes_back_and_the_same_ask_files_again` (`tests/plugin_tools.rs`) is the
package half of §2.5 beside the question half, `five_lost_answers_come_back_and_a_sixth_question_goes_through`.
*Sabotage*: the inbox pass skipping package records. The lost denial stays lost, and the third ask
is swallowed as already asked.

**Not in this item, said so on purpose:**

* **Jobs** fit the envelope (`withdraw` is cancel, `supersedes` is the bump or the `box_lock`
  change) but gain little. Their answer is already typed and keyed by id, in `signals/jobs.json`,
  and their lease is the cgroup, not the file. They are also the one path where a second's delay
  is felt. I recommend leaving them for a later item that also stops skein writing `.out` into
  the box's drop-box, and that fixes the wrapper's fail-open: it never asks again, so a skein that
  returns could grant the old `waiting` file while the job already runs.
* **Ports and claims do not belong.** skein never reads them, and the boxes themselves read each
  other's. A private outbox is exactly the wrong home for that. They keep their directories, which
  then become the only `requests/` left in the loop.

## 4. Withdraw and supersede

**Withdraw** names one of the box's own requests.

* **If it is still waiting**, it becomes `withdrawn` in skein's record and in the inbox, and its card
  leaves the Inbox at once. It is listed under "Answered today" as *Withdrawn by `<box>`, 10:03*.
  A permission prompt the engine has settled leaves the same way, without that line.
* **If it was already decided**, the withdrawal is answered `refused`, with the decision named. For a
  permission prompt that answer is in the `permission` queue (§2.7). One exception: a **granted
  write** that is withdrawn ends the grant, the way the owner's **Revoke** does, and its answer is
  `revoked`. Giving a token back never needs the owner, and that is the SKEIN-1489 case after a
  grant. An installed package and a raised disk allowance cannot be taken back this way, and the
  answer says so.
* **The race** has one order, skein's. The decision and the copied withdrawal are both written under
  the request's lock, and whichever is written first wins. A press that loses is refused in the
  card: *`<box>` withdrew this at 10:03. Nothing was sent.* For a question the owner was typing an
  answer to, the typed words are dropped with the card (the owner's answer 4).

**Supersede** is a new request of the same kind whose `supersedes` names an older one.

* **If the old one is still waiting**, it becomes `superseded`, the new one takes its card in place,
  and the card says *Changed by the box at 10:05* and can show the old version. A press on the old
  version is refused. This is the render-to-press rule of architecture §2.2, now with a reason the
  owner can read.
* **If the old one was already decided**, the new one is an ordinary new request. Its card says
  *Asks again; the last request was denied at 09:40*, which is how a box re-asks after a lost or
  unwelcome answer without the owner seeing a stranger.
* **Flooding** (`docs/decisions/the-warden-is-a-separate-host-service.md`). A supersede holds the old one's slot, so it never adds to the
  limit of five. A card that changed in the last five seconds keeps its buttons disabled until it
  has stood still, so a box rewriting in a loop cannot have its newest version approved
  unseen.

**What the box sees.** `skein_requests` lists withdrawn and superseded requests for a day, then
drops them. It does the same for an envelope skein refused unread (§2.2). A request that was withdrawn too late says what it was decided as.

## 5. The owner's answers

The owner answered on 2026-12-15 (q-f39608e7): "1b 2sure 3a marked changed 4b 5sure".

1. **Per-box signal directory.** Both readings. For this item it is the `signals/` that skein
   already writes into each box. Moving what a box writes **for** skein (turn state, pane,
   session, task; then in the repo's shared store, where any box of the repo could write any other
   box's files) into a directory only that box writes was a later item. Built (SKEIN-1896):
   `<fleet root>/.skein/reports/<box>/` (`src/reports.rs`), made by the launcher and covered the
   way §2.3 covers the outbox, a tmpfs over `.skein/reports`, the box's own bound back and the
   cover made read-only. Its real-bwrap test is `a_box_cannot_write_another_boxs_turn_state`.
2. **A box may give back its own write grant by withdrawing it**, and the owner is shown no card.
3. **A changed card keeps its place** in the Inbox, marked changed.
4. **Typed text is dropped.** If the owner was typing an answer when the box withdrew the
   question, the text goes with the card.
5. **Jobs stay out of SKEIN-1517.**

What I decided myself, which the owner has not overturned:

* Other boxes can no longer read a box's requests. Merging one package across boxes moves to the
  host.
* Ports and claims stay as they are.
* A withdrawn question is never posted on its tracker item.
* skein deletes an outbox envelope seven days after its final answer, and keeps its own copy and
  the inbox answer as the record. Built (SKEIN-1907): `outbox::delete_settled` deletes the box's
  file on the copy pass, under the copy lock, when its kind says when the request was settled.
  For a question that is when it was answered, dismissed, withdrawn or superseded, and for a
  withdrawal when it was taken (`asks::settled`). A refused envelope is settled when it was
  refused, and a question that is only `received` is never settled. skein's copy, refusal and end
  stay. Every answer is made from them, so a lost one still comes back, and they keep the id taken,
  so a file written again under it gets the `rewritten` note rather than being read as a new
  question.

## 6. Found on the way, for the tracker

* A package granted while the server stopped before installing is never installed, and nothing
  retries it. The owner's press (`src/bin/skein-server/fleet.rs`) and the browser pass
  (`fleet::browsers::serve`) were its only callers. Fixed ahead of slice 7 (SKEIN-1894):
  `substrate::install_granted` installs every grant with no outcome on its own ten-second loop,
  under a per-request flock that a stopped server lets go of.
* With the courtesy write-back lost, the package and write shims say "already asked" for ever
  (the launcher's scan, then). Slices 7 and 8 fix it; slice 7 fixed it for packages.
* Five lost question answers leave a box unable to ask. Slice 2 fixes it.
* `skein-job` fails open, never asks again, and leaves a `waiting` file that a returning skein may
  grant a second time. This is not fixed here.
* The launcher comment above the bind loop said "the three drop-boxes" while the loop named six.
  It now names all six (SKEIN-1907).
* No real-bwrap test covered `disk-allowance`, `restart-when-idle` or `measure-disk`. Slice 6 added
  the disk ask's rows (ec4832b4): the outbox reader's and `skein_request_disk`'s, in
  `tests/isolation_bwrap/`. Slice 7 took the other two out of the drop-box, which a box started now
  cannot write (`a_box_writes_no_ask_package_or_write_queue_now_its_asks_go_to_its_outbox`), and
  the `restart` and `measure` envelopes that replace them have theirs:
  `a_box_files_its_restart_and_measure_asks_in_its_own_outbox_and_none_as_another`.

# Moving one repo to another machine

SKEIN-1626 (plan 7.5, screen 13). A design the owner agreed. Build items 1 to 7 are built, each "As built" note says how. Written
against master `ffaf5008`, 2026-12-11. A claim marked **[U]** is unverified and is checked by the
build item that rests on it.

## The owner's answers

On 2026-12-11 the owner took all five recommendations. The questions below now read as decided.

1. **The repo is already on the other machine** (two skeins can each have added the same GitHub
   repo). Recommended: refuse, and say to remove or archive it there first. Importing it under a
   second name would rename every box, since a box's key starts with its repo's id.
2. **A file carried by hand.** Recommended: always sealed with a passphrase you type on both
   cockpits. It holds conversations and `.env` files. The seal exists today.
3. **The primary button when agents are mid-turn.** The sketch makes "Move now" primary, which
   loses the turn in progress. Recommended: "Wait for the agents, then move" primary.
4. **Which boxes start on arrival.** Recommended: those that were running when the move began; the
   rest arrive stopped.
5. **The copy left behind.** The sketch keeps it, switched off, until you delete it. Recommended:
   no reminder. The repo page and disk usage show it.

## The problem, in the owner's words

Each machine keeps its own repos, and a repo is moved deliberately (DECISIONS.md, H,
2026-12-09). Moving one takes its boxes with their work, its shared folder, memories, rules and
settings, and never its tokens or logins. It is never running on both machines. This is a move,
not a backup: there is no designing for a lost machine (DECISIONS.md, "Already settled").

## What the person sees and does

**On the repo page, Move to another machine** opens the dialog drawn as screen 13:

- **To.** Each paired machine (`docs/designs/jobs-on-another-machine.md`), with cores, memory, free
  disk and "seen 5 s ago". A machine with **Holds repos and boxes** off is listed greyed: "Takes
  jobs only. Turn on Holds repos and boxes there to move a repo to it." Below: "A machine that is
  not listed, or not reachable from here?" with **Save to a file to carry over**.
- **What goes**, as ticks with sizes: the boxes with their work (checkouts, branches, unpushed
  commits, uncommitted files, conversations); the shared folder; memories and rules; the repo's
  settings. Download caches are unticked: "They rebuild by themselves; leaving them out is
  faster." Then the line "Never sent: tokens and logins. On mac-studio the repo uses the identity
  you choose there."
- **What is not moved**, said before you press: Docker containers and volumes of the repo's boxes,
  named, as `migrate send` names them today (`src/volume/send.rs`).
- **A warning when work is in flight**: "2 agents are mid-turn and 1 heavy job is running. They are
  stopped at step 1. Wait for them, or move now and lose the turn in progress."
- **What happens**, five steps on the right, each ticked as it is done: stop the boxes here; copy to
  mac-studio, with the size and a time; check the copy there; start the boxes there; keep the copy
  here, switched off.

**On the source, afterwards**, the repo stays in the rail, folded, as "synapse · moved to
mac-studio on 11 Dec". Its page has two buttons: **Delete the copy here**, which lists what goes
and its size, and **Bring it back here**.

**On the target**, the repo appears in the rail with its boxes, which start as their conversations
were. If no identity there reaches the repo, its page says so and offers to pick one or to say none
acts for it, and the boxes run without a GitHub token until then. A tracker connection with the same gateway is used;
otherwise the page offers to connect one.

As built (SKEIN-1751): the import asks as an add does (`gitgate::identity_on_arrival`): the one
identity here that reaches the repo is given to it, and with two, or none, its row keeps the
sentence the page and the Inbox ask with, the failure table's below for none. The repo page's
GitHub identity row then offers each identity, those that reach it first, and saves the pick as
Change does. A gateway no connection here is for is kept on the row (`Repo::tracker_gateway`); the
page's work tracking row says where it was tracked and offers a connection for that gateway added
since, or Settings → Work tracking, and choosing a connection clears it.

**By file.** The source writes a sealed file and says where. On the target: Settings, **Import a
repo from a file**, choose it, type the passphrase. The same steps follow.

**How long the sealed file is kept** (SKEIN-1806; the design was silent, so this is the simplest
rule that never strands the person). A file in skein's moves folder is kept exactly while the move
that names it is under way: neither arrived nor called off. Once the machine it left records the
arrival, the copy there is checked, and the file would only be a second copy of conversations and
`.env` files, so it is removed; once the move is called off (Unarchive, or Cancel), it is the file of
a move that did not happen, and it is removed. Nothing is removed by age: a file not yet imported is
the only way the repo reaches the other machine. A file written anywhere else, by `skein send-repo`
on the command line, is never touched. As built: `volume::sweep_moves`, run when an arrival is
recorded, when a repo is unarchived or its move called off, and every thirty seconds, which also catches a
move recorded by a command run beside the server.

## Mechanism

### 1. Check, before anything stops

The source asks the target for room, both switches and whether it already has a repo with this id
or a box with any of these keys. Each refusal is said in the dialog and nothing is touched. On the
source it lists the repo's boxes, which are running, which are mid-turn, the heavy jobs running
(`src/jobs.rs` is what stops one), and the containers.

### 2. Stop the repo here: archive it, and mark where it is going

Archiving exists and does what a move needs first (SKEIN-1657). It writes the flag before stopping
anything, so no box can start in between; every start refuses an archived repo's box
(`src/repos/list.rs`, called from the create route, the restart, `fleet::start_box` and
`fleet::ensure_box_session`); and every box of the repo gives back its GitHub tokens
(`src/repos/list.rs`).

A move adds one field beside the flag (`src/state/repos.rs`): where the repo went and when,
written in the same update. While it reads "moving", the page shows the move's progress. Once
the target confirms, it reads "moved to mac-studio", and **Unarchive** gives way to **Bring it back
here**. That replaces the per-repo "moved-out" mark the pool design proposed
(`~/shared/skein-notes/pool-design/DESIGN.md` §9): archive already is a per-repo mark that stops a
repo's boxes and keeps everything.

### 3. Pack the repo

`skein migrate send` packs the whole skein and has no repo filter (`src/volume/send.rs`). Its
units already fall along repo lines: one per repo directory (`src/volume/send.rs`), one per
box (`src/volume/send.rs`), and the transcripts of each box (`src/volume/send.rs`). A repo's
send takes:

- `repos/<id>`, the mirror, the store, the shared folder, and a machine-only repo's master copy,
  which is its only upstream (`src/repos/local.rs`);
- each box of the repo, the box's repo read as every start reads it (`src/repos/boxes.rs`),
  with its checkout and home, and download caches out unless ticked;
- of each box's reports, its history: its last words and its journal
  (`crate::reports::travels`, SKEIN-2047). What says how
  the box is now stays, and its first start there writes it;
- each box's branch and agent, its first task when its agent has not begun it, and its tracker, in
  the manifest: the tracker as the gateway it is at, since a connection's id is each machine's own,
  so the box is set there to the connection for that gateway, or to none, which the import says
  (SKEIN-2094). Which paths of a box and of a repo go, and why each other one stays, is one table,
  `crate::state::belongs`;
- each box's transcripts, its owner rules (`src/box_rules.rs`), the owner's answers to its
  permission prompts, and its declared files
  (`src/fleet/declared.rs`);
- not the conversations of its deleted boxes: they stay on this machine, also when the copy here is
  deleted, and the dialog and the send's report name those boxes (`volume::repo::stays_here`);
- the repo's own rules (`src/box_rules.rs`) and its memory history (`src/memories.rs`);
- the repo's one row of `repos.json`, and nothing else of the settings.

The last three bullets name things today's whole-skein send leaves behind: its allow-list has no
rules and no memory history (`src/volume/send.rs`), and only transcripts travel from a box's
state. That gap is its own item, SKEIN-1716.

What never travels is the list a bundle already keeps out (`src/volume/plan.rs`): tokens,
logins, `.credentials*`, SSH keys, the cockpit token. In a box's checkout a name is not enough: a
folder called `tokens` is the person's work and goes, and so does a `.pem` that holds no private key
(`stays_of_checkout`). What of the work does stay is named with the move's result and before Delete
the copy here (`src/volume/repo.rs`, `only_here`). A git config with a password in a remote URL
refuses the whole send, as today (`src/volume/send.rs`). Placement records are not carried
**[U]**: they describe this sandbox, and a box placed afresh on its first start there needs none.
The packing item checks that.

The format is the bundle's as it is: units, each with its SHA-256, a manifest with architecture and
the skein revision, and a file cut anywhere valid up to its last whole unit (`src/volume/bundle.rs`).

### 4. Carry it

To a paired machine it is streamed over the machine port, encrypted and authenticated as that
design says. The target writes it to its own disk as it arrives, and imports it only once it is
whole. Not built: resuming. A link that drops mid-stream leaves the target nothing, since it removes
what had arrived (`src/bin/skein-server/repomove.rs`); the repo stays archived here for
**Cancel** to bring back, and a second move sends it again from a new pack
(`src/bin/skein-server/repomove.rs`). To a file it is written and then sealed (`src/volume/seal.rs`).

### 5. Import into a running skein

`skein migrate receive` restores a whole skein into an **empty** directory, a unit at a time, each
staged, checked by hash and moved into place, with a receipt so a rerun continues
(`src/volume/receive.rs`). An import reuses that unit loop and its receipt, and differs in
where things land:

- each unit is staged on the disk it lands on, so placing it is a rename: a repo's directory on
  the volume, a box's checkout on the sandbox's own disk, which is a different filesystem
  (`docs/decisions/the-volume-is-the-only-thing-that-persists.md`);
- the repo's row is written **last**, and written archived, so nothing of it can start while it is
  half there;
- an import that fails once it has begun takes back the units it placed, its stages and its
  receipt (`src/volume/repo.rs`), so the next move of the repo is taken. Only a rerun of the
  same file keeps them: a file cut short, or the Holds switch turned off while it ran, by file. The
  link removes the file it was sent however the import ends, so its import keeps nothing
  (SKEIN-1833), and one cut off because skein stopped is taken back when skein starts, from the
  file it was sent (SKEIN-2081);
- the store's absolute path in that row is rewritten, since the Macs can have different home
  paths. The local volume move rewrites it this way (`src/volume.rs`); the whole-skein receive
  does not, which is one more reason an import is not a receive;
- the identity id and tracker connection id in the row are this machine's question: the identity is
  chosen as adding a repo chooses one (`src/gitgate/identities.rs`), asked only when two
  reach it, and the connection is matched by gateway.

Box checkouts land at the same path they had, because a box's root is the fleet root and its key
(`src/fleet/paths.rs`), and the fleet root is `/boxes` on every install **[U]**: it is read from
the environment (`src/util.rs`), so the import checks the two agree and refuses if not. That is what keeps a box's git worktrees working; a restore into
another directory cannot promise it (`src/volume/receive.rs`).

**Architecture.** When the target's architecture differs, build output and caches are left out at
the source, and the dialog says so before you press. By file the source cannot know the target, so
a file is made without build output unless you tick it.

### 6. Check the copy there

Every unit's hash is checked as it lands. Then every object of the mirror, read by git, and every box's branch head
against the head the manifest recorded. Then the target confirms to the source, and the source's
record reads "moved to mac-studio". Only after that does the target unarchive the repo and start
the boxes that were running.

As built (SKEIN-1748): the heads are read off each checkout's ref files at pack time, never by
running git in a checkout a box can write, and a copy that fails either check is not registered.
The row lands archived with an arrival waiting, which a plain unarchive refuses. The confirmation is
two short codes, so it works by file and before the link between machines exists: the import ends
with the start of the bundle's id, which only the machine that packed that bundle accepts
(`skein repo-arrived <id> <code>`); that machine records the move as arrived and answers a second
code derived from the bundle id, which only the target holding that bundle accepts
(`skein unarchive <id> --arrived <code>`). Between paired machines the link carries the same two
codes itself (SKEIN-1805): the target's import answers its code over the stream
(`src/bin/skein-server/repomove.rs`), the source records the arrival with it
(`src/bin/skein-server/repomove.rs`), and carries the answer back to the target, which starts
the repo (`src/bin/skein-server/repomove.rs`). Before the import, it rewrites the remotes that name the old home's mirror or master
copy, in each box's checkout and in the mirror, as text (SKEIN-1755).

### The record of a move, and a restart during one

As built (SKEIN-2115): all that is known of a move is on the repo's `moving` record
(`src/state/repos.rs`): the stage, the machine or the file, the bundle and so both codes, whether the
last of the bundle may have gone, whether it was cancelled, and what to say. `skein send-repo` writes
its own stages there, and which process it is. One function takes a move one step further from that
record, `advance` in `src/bin/skein-server/repomove.rs`. A press begins a move and drives it, and the
`moves` reconciler, every thirty seconds, drives each that nothing drives. So a skein that restarts
during a move takes it on:

| The restart came while | what happens |
|---|---|
| packing, for a machine | followed to its end if the command still runs, packed again if not |
| packing or sealing, by file | followed to its end if the command still runs; if not, called off, since the passphrase is kept nowhere |
| sending, or waiting for the import | the other machine is asked what it has: a checked copy is recorded and started, an import still running is asked after again, and with nothing there it is sent whole |
| recorded here, not started there | the other machine is asked, and told to start it if it has not |
| starting its boxes, on the machine it went to | the boxes not started yet are named on the repo's record there (`Repo::to_start`), and the `moves` reconciler there starts them |
| the file is written | nothing: it waits to be carried |

While the other machine cannot be asked, neither copy starts. The repo's page says so and what to do,
and it is asked again every thirty seconds. Cancel works until the arrival is recorded, and a copy
there then stays switched off: Cancel and the arrival are writes to one record under one lock, so
one of them is refused, a restart between them included. A repo list that cannot be read is not one
without moves: nothing is driven, called off or removed from the moves folder until it reads.

A machine told to start the repo while its own skein is still starting does nothing yet and says so. It is
asked again each second until it does, and the move says that it waits for that (SKEIN-2123).

A move an earlier skein recorded has no stage. One never packed is called off; a file is left to be
carried; a bundle packed for a machine may be there, so that machine is asked; and one that had
arrived has its machine told to start it if it still waits.

### Never running on both

There is no lock shared across two independent skeins, so this holds by order:

- the source stops the repo before the first byte leaves, and refuses every start from then on;
- the target holds the repo archived until the copy is checked, and starts nothing before that;
- the copy left behind cannot be unarchived. **Bring it back here** was to ask the target first
  and refuse while the repo runs there (not built: it never asks, see the As built note below): "synapse is running on mac-studio. Move it back from there."
  When the target cannot be reached, or the move went by file, it asks you to confirm in words:
  "skein cannot see mac-studio. If synapse runs there, both machines will work on it."

That last case is the one an order cannot close, and it is your decision, never skein's. Taking
over is never automatic (DECISIONS.md, H, 2026-11-23).

As built (SKEIN-1749): asking the target is not built, even for a move that went to a paired
machine over the link, so **Bring it back here** (`skein bring-back <id>`, `src/repos/moved.rs`)
is always the confirm-in-words case and takes the repo's name given
again. **Delete the copy here** (`skein delete-copy <id>`) lists each path with its size and takes
the name given again; its boxes go first as a box's Delete does, the row last. The repo page's two
buttons are built (SKEIN-1774): each opens a dialog on the page that says its cost (the warning
above, or each path with its size), keeps the copy as it is unless the name is typed, and shows the
command that does the same. `POST /api/repos/<id>/bring-back` and `…/delete-copy` call the same
functions as the commands. The page's Move rows carry the two codes too: on the machine a repo left,
a field for the import's code that answers the code to carry back (`…/record-arrival`); on the
machine it reached, the code to give and a field for the answer (`…/finish-arrival`). The rail's
line of archived repos says where each went, from the same reading of the record: "moved to
mac-studio on 11 Dec", "moving to mac-studio", "waiting to start" for one moved here, and "moving by
file" for a move by file, whose path is too long for it (SKEIN-1778).

**The boxes' tracker tokens** (SKEIN-2169, SKEIN-2188). A gateway names a token by its agent, and
minting a name again or revoking it takes whichever token has it. The agent skein names is the box's
name and eight random hex digits of this skein (`tracking::agent_of`, `$SKEIN_HOME/tracking-names`),
which go with a move of the whole skein and never with a repo, so a box wired up on the target has a
token of its own and nothing done here touches it. The source revokes its boxes' tokens as it records
the arrival and before it answers the code that lets the target start (`tracking::revoke_for_arrival`),
and tries again later what it could not revoke then.

A token given before names had the digits is named by the box alone, and stays what its box holds
until the box is wired up again: then the new one is put in the box first, and the old one revoked.
It is revoked by its own name too when the box is deleted, moved or set to another tracker. The box on
the target may be using that name, so once the arrival is recorded the source asks the gateway nothing
about it (`tracking::moved_away`): not when the copy is deleted, not on a retry, not on a tracking
change. One it could not revoke by then, or one of a move an earlier skein recorded, stays as it is
and is named with the arrival and again when the copy is deleted, to be revoked by hand if the box is
not wired up on the target.

A copy brought back holds no token skein knows of, and its boxes are wired up again; the target writes
the same of each box it imports, so deleting one there that was never wired up asks nothing either.

### Moving the current boxes and repos to this version

No old format is read (no backwards compatibility, as long as current boxes and repos can move to
the new version). Both machines run the same skein: they update themselves, and an import of a
bundle from another revision of the format is refused with "update the older machine first".
So is one whose manifest says something of the repo or its boxes that the importing skein does not
know, naming it, since it would otherwise be lost (SKEIN-2103). The first import of a repo made before this change needs nothing extra, because the packing reads the
files every current repo already has.

## Which primitives it composes

- **State.** Declared: the repo row with its archived flag and where it went. Recorded: the bundle,
  the receipt. Every file that travels keeps its kind on the target.
- **Operation.** Archive, idempotent and already built. "The repo is here and checked", whose check
  is the receipt plus the hashes, so a crashed import is resumed by running it again. Deleting the
  copy left behind is **destructive**: never driven by itself, only by your press.
- **Act.** Starting the move. Doing it twice is refused: a repo that reads moving or moved cannot be
  moved again from here.
- **Source.** `file` for the bundle and the volume, `http` stream to the paired machine.
- **Signal.** A level per repo: here, moving, or moved to a named machine, with when.

## Failure cases and what the person is told

| What happens | What is said | What stays |
|---|---|---|
| Target refuses (room, switch, same repo) | the reason, in the dialog | nothing has stopped |
| Link drops while copying | "Copying stopped: mac-studio stopped answering. Nothing was started on mac-studio, and it kept nothing of synapse. synapse stays archived for the move: Cancel brings it back here." (`src/bin/skein-server/repomove.rs`) | source stopped; **Cancel** brings it back here; moving again sends it from a new pack |
| A unit fails its hash | "refused: … synapse is not registered here. Pack it again on the machine it left … What of synapse had been placed here was removed, so synapse can be moved here again." (`src/volume/repo.rs`) | target removes the units before it and its receipt, so a new pack is taken; nothing is sent again by itself |
| Target disk fills while the stream arrives | "Copying stopped: mac-studio ran out of room or could not write …" (`src/bin/skein-server/repomove.rs`) | the target removes what arrived; moving again sends it from a new pack |
| You press Cancel before step 6 | "synapse runs here again. Nothing was started on mac-studio." | source unarchived; target removes its stage, or keeps an archived copy when it had the whole of it |
| You move it again while the copy a Cancel left there is still being taken in | "mac-studio is still taking in a copy of synapse that was sent to it before, so it was not moved. Wait until that has ended. If synapse is on mac-studio then, remove it there, then move it again." (`src/bin/skein-server/repomove.rs`) | nothing has stopped; the target finishes the import |
| A wrong passphrase on import | "That passphrase does not open this file." | nothing written |
| No identity on the target reaches the repo | on its page: "No identity here can reach synapse. Until you choose, its boxes get no GitHub token: no push, no gh and no private repos. Choose No identity if they need no GitHub access. Identities are added under Settings → GitHub identities." | boxes run |

## Out of scope

- Moving one box, or moving the whole skein (`skein migrate send` and `receive` already do the
  second).
- Merging into a machine that has the repo already.
- Backups, and anything for a machine that is lost after the move.
- Tokens, logins, Docker containers and volumes.
- skein moving a repo by itself, or a repo running on two machines at once.

## Build items, in order

1. Repo-scoped send: the units above, the "moving" record, and a test that a second repo's files
   never appear in the bundle.
2. Carry the owner's rules and memory history in every send (SKEIN-1716), which this needs too.
3. Import into a running skein: stage in the volume, row last and archived, paths rewritten, the
   receipt, refusals for a taken id or key.
4. Check on the target: hashes, the mirror's objects, branch heads; then the confirm back to the source.
   Built (SKEIN-1748), with the confirmation carried as two codes.
5. The source's after state: "moved to", **Bring it back here** with its two checks, **Delete the
   copy here**. Built on the command line (SKEIN-1749) and on the repo page (SKEIN-1774). Not
   built: asking the target first; it is never asked, even now the link exists.
6. The dialog (screen 13), the preflight, the progress, and the file route with its seal. Built
   by file (SKEIN-1750) and to a paired machine (SKEIN-1805). The repo page's **Move to
   another machine** opens it: the paired machines (`GET /api/machine/peers`), one with Holds repos
   and boxes off, unheard, or on another protocol greyed with why; What goes, sized by
   `volume::move_plan` (`GET /api/repos/<id>/move-plan`), the caches unticked; what never travels;
   Docker's volumes named as staying. With an agent of the repo mid-turn or a heavy job of it
   running, **Wait for the agents, then move** comes first and **Move now** second; the wait is the
   page's, asking the box list and jobs every two seconds, and closing the dialog calls it off with
   nothing stopped. By file is `skein send-repo <id> <file> --seal`, run by the server with the
   passphrase on its standard input (`POST …/move-to-file`), into `$SKEIN_HOME/moves/`; its
   progress ticks steps 1, 2 and 5 (`GET …/move-progress`), the file is downloaded from
   `GET …/move-file`, and **Cancel**, until the file is whole, stops the command, removes what it
   wrote and unarchives the repo (`POST …/move-cancel`). The other machine imports it from
   Settings, Import a repo (`POST /api/repo-imports`, then `POST /api/repo-imports/<ticket>` with
   the passphrase), which is `skein receive-repo <file>`; a wrong passphrase keeps the file for
   another try. To a paired machine it is built too (SKEIN-1805): **Move to mac-studio**
   (`POST …/move-to-machine`) first asks the target over the machine port whether it would take
   the repo (`/machine/repos/room`: its Holds switch, the repo or a box of it already there, and
   free room under its home and its fleet root, `volume::import_refusal`), and its refusal is said
   in the dialog with nothing stopped. Then `skein send-repo <id> <bundle> --for-machine
   mac-studio` stops and packs it into a hidden plain bundle in the moves folder, the server streams
   it through `machine::call` (`/machine/repos/send`), the target writes it to disk as it arrives
   and imports it once whole as `skein receive-repo` does, and answers the import's code; the source
   records the arrival with it and carries the answer back (`/machine/repos/start`), which starts
   the repo there. The bundle is removed however the stream ends. Its progress ticks step 2 while it
   packs and sends (bytes sent of the bundle's size), 3 while the target checks, 4 while it starts.
   **Cancel** works until the target's answer that the copy is checked is recorded (one record
   decides between the two). Before the last chunk has gone the stream is cut short, which the target
   discards; after, the wait ends, and a copy the target imports all the same stays archived there,
   since only the source's answer starts it. Either way the repo runs here again. While it waits the
   source asks the target every 30 seconds whether it is still importing
   (`/machine/repos/importing`), and five minutes without a yes end the move as failed, so a link
   that died without a word does not hold it for the three hours an import may take. A stream that fails before
   it is whole leaves Cancel to bring it back; a dropped link does not resume, it is sent again
   from a new pack. A repo with no boxes places nothing under the fleet root, so its import no longer
   asks the two machines to share one. Cancel during a pack signals the command's whole process
   group, kills it after three seconds, and ends the move when the command ends rather than when
   the last process holding its output lets go.
7. Identity and tracker on arrival, asked on the repo's page. Built (SKEIN-1751).

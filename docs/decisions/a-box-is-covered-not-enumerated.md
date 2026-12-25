# A box is covered, not enumerated

**Decision.** A box's launcher covers whole directories with a tmpfs and binds back only what that
box is entitled to. It never lists the things to hide. The cover is derived from the fleet's mount
set, which skein hands the launcher. No shared writable path holds anything another box runs.
Per-box state that decides security is never bound into the box. The launcher stamps its revision,
so the fleet can report which boxes were born under an older cover.

**Date.** August to November 2026: the cover inversion, the shared-path closures (SKEIN-963,
SKEIN-968 and SKEIN-1350), the `/run` cover, and the launcher revision stamp.

**Decided by.** The security review of the in-fleet rewrite's design, and the project owner.

**Why.** A list of what to hide was frozen at three names while the state root held fifteen things
that mattered. `~/.local/bin/claude` was shared read-write, so one box could plant the agent binary
every other box ran. The shared `~/.npm` and `~/.cargo` caches turned out to be executed after all.
And a box reported itself ordinary while it listed every other box and held a live
`$SSH_AUTH_SOCK`, because it had started the day before the launcher carrying the cover was
installed.

**Rules out.**

- A cover written as a list of paths to hide.
- A path bound read-write into more than one repo's boxes that any of them executes from.
- Binding a box's declared state into the box.

**Enforced at.** `src/box-session.sh`, the launcher; `fleet::fleet_mounts`, and `mount_manifest` in
`src/fleet/start.rs`; `fleet::launcher_revision`; and the real-bwrap tests named in the history
below. `docs/threat-model.md` is the current table of what a box can reach.

## History

Moved here from `docs/architecture.md` on 2026-12-15. It is the opening of §9, §9.1, §9.2, and
requirements 2, 4 and 8 to 11 of §9.5, as that document had them at `1de8092f`. Section numbers in it
are that document's numbers at that commit, which `git show 1de8092f:docs/architecture.md` reads in
full. Where the text and today's code disagree, the code, `docs/threat-model.md` and the current
`docs/architecture.md` are right.

### 9. The trust model

**A box is accident-prone, not hostile** (`docs/decisions/repos-are-the-trust-boundary.md`). The
mechanisms below stop one agent's mistake from reaching another's work. None is a wall against a box
that means harm: `/run/docker.sock` reaches past all of them (R11). Where this section says a box
"cannot" do something, read it as "not by accident"; `docs/threat-model.md` states the limits.

#### 9.1 What a box actually shares

A box is isolated by **two** namespaces — mount and user (`grep -n 'user namespace'
src/box-session.sh`, and the `exec bwrap` at the foot of the file). It **shares** with everything
else in the sandbox:

- **network** — no `--unshare-net`. Any port bound in the sandbox is reachable from every box.
- **PID** — no `--unshare-pid`, deliberately: *"the pid recorded below has to be the pid skein sees
  from outside, or nsenter has nothing to address."*
- **IPC, UTS, cgroup**, and **uid** — every box is uid 1000.

**Files, however, are covered** (`grep -n 'Mount::Tmpfs(fleet\|Mount::Tmpfs(state_parent'
src/fleet/walls.rs`, and asserted by `tests/git_write_request.rs`). A `--tmpfs` goes over the fleet root and over the box-state parent,
then only *this* box's root and state are bound back, with `.skein` read-only. So one box cannot read
another's checkout, conversation or tokens — and cannot reach another's tmux socket, which lives
under the covered root.

**And there was a third path, out of the sandbox entirely, that the file cover did not reach.** It is
the reason §9.5.2's cover is derived per box rather than listed, and both halves of it have since
moved — so what it says now is narrower than what it said, and the narrowing is the point.

What is mounted was the first half, and this document had it wrong. `fleet_mounts()` mounts
`~/.skein/repos`, the box-state parent, and **every repo's `store` and nothing else** — the loop is
literally `for path in [repo.store.clone()]` (`src/fleet/create.rs:457`). It used to mount the host's own
working checkout as well, for a repo adopted in place; there are no such repos (§6), and the code
says in as many words that the tree its user works in "is not in the sandbox at all", which is
stronger than the read-only bind it replaced.

The cover was the second half, and it is built. The launcher is *given* the mount set, tmpfses every
path in it (`src/fleet/walls.rs:542`) and binds back only the one store this box is entitled to
(`src/fleet/walls.rs:553`) — the inversion §9.5.2 asks for, not an enumeration. So:

- **across repos, the file boundary holds for a covered box.** Another repo's store, launch specs
  and status are under a tmpfs. It does not hold for an **uncovered** one: a box skein matched to
  no repository has no mount manifest, and that is deliberately read as "no cover" rather than
  "cover with nothing bound back", which would take the box's store away
  (`src/fleet/walls.rs:527`). A fleet that has not had its boxes restarted onto a current
  launcher is still in the old state.
- **the box → host code-execution path has lost both of its named instances, and its shape
  survives.** The two host-side git calls this section cited ran against a repo's *working checkout*
  — module notes and a repo pull. Neither exists: the diff reads the mirror through `repos::Tree`
  (`src/repos/mirror.rs:317`), as the module notes and CODEOWNERS did until they went, and the
  repo pull that once fetched the mirror is gone. What has not changed is that skein still runs git **on the
  host** against a tree inside `~/.skein/repos` — the mirror, via `fetch_mirror` — so a box that
  could write that mirror's `config` would still get execution as the host user at the next fetch.
  The cover above is what stops it, which means the cover is load-bearing for more than file
  confidentiality and must not be weakened on the grounds that only stores are mounted now.
- **a repo that lives only on this machine is bound one more path, and it is not its mirror.** Its
  boxes have nowhere else to push, so the launcher binds back the repo's master copy
  (`repos::master_path`, `SKEIN_BOX_MASTER`), a bare repository beside the mirror. Those boxes can
  write its `config`, so skein never runs git *in* it once it is made: the mirror is fetched from
  it over git's transport, as from any remote, and the mirror stays covered for every box. Making
  the mirror path itself the box-writable copy was the first design and is the one this rules out.
  A current launcher then binds its `config` alone read-only over that, holding
  `receive.denyNonFastForwards` and `receive.denyDeletes` (`repos::guard_master_copy`), so an
  ordinary forced push or branch deletion from a box is refused and the box cannot unset either.
  That is a guard against a mistake, not a boundary: the push is received by git run in the box,
  over files the box can write, so a box that means to rewrite a branch still can. Only a push
  received outside the box would stop that.

**That cover list is an enumeration, and it must grow with every new shared path.** It covers exactly
two parents today. It did not cover `/run` at all when this was written, and the launcher itself
recorded that `/run/user/1000/cc-socks/` was box-visible; R11 covers `/run` now and binds that one
directory back on purpose, which is a different thing from never having reached it.

#### 9.2 The three real box-to-box paths

Named because §9.1's cover makes the *file* axis safe and it is easy to stop there.

**1 — Shared writable toolchains.** `OVERLAY_PATHS` (`grep -n 'OVERLAY_PATHS' src/fleet/binds.rs`)
is laid from the sandbox's real `$HOME` over every box's own, so boxes read one toolchain. Until
SKEIN-1350 a second list, `share_paths`, bound `~/.cargo`, `~/.rustup` and `~/.npm` from there
read-write into every box as well.

> **No shared writable path may contain anything another box executes.**

**Closed for the two paths a box executes from — SKEIN-963 and SKEIN-968.** `~/.local` was on the
read-write list, and `~/.local/bin/claude` was therefore the agent binary every other box ran on
next start: persistent, surviving restarts, needing no live target and no exploit, only a file
copy. It is a copy-on-write overlay per box now — the sandbox's copy is the lower layer, a tmpfs
bwrap makes inside the box is the upper — so a box reads everything and decides nothing for anyone
else. The same rule then caught a second path a private `~/.local` could not: `box_path`'s second
entry, `/usr/local/share/npm-global/bin`, is not under `$HOME` at all, is owned by the uid every
box runs as, and is what `which -a claude` answers with first. Claude Code's own auto-updater had
already written it from inside a box. It is `--ro-bind` now, the in-box updater is stood down by
name, and updating the agent CLIs is skein's job for the whole fleet. All three properties are held
by tests that start real boxes (`tests/fleet_launch/homes.rs`):
`a_binary_one_box_plants_is_not_what_another_box_runs`,
`a_box_still_sees_the_shared_toolchain_under_its_private_overlay` and
`the_npm_prefix_a_box_runs_the_agent_from_is_read_only_inside_it`.

**Closed for the caches too — SKEIN-1350.** `~/.cargo`, `~/.rustup` and `~/.npm` were kept
read-write and shared on the grounds that no entry of `box_path` points into them. That was false:
`npx` installs a package under `~/.npm/_npx` and runs it from there on later calls, and cargo
compiles whatever is in `~/.cargo/registry/src` without checking it again, build scripts included.
Not being on `PATH` is not the same as not being executed. Nothing of the sandbox's home is bound
read-write into a box now. Download caches belong to a repo instead: one tools area per repo on the
fleet's disk, at `<fleet root>/.repo-tools/<repo id>` (SKEIN-1431; `store/cache` beside the store
before it), bound into that repo's boxes only at `~/.repo-tools`, which is the
owner's decision of 2026-10-29 that a repo is one trust domain and repos are kept apart from each other
(`docs/decisions/repos-are-the-trust-boundary.md`). Within a repo this path is still one a box can
put code in for its siblings, by that decision. A crossing into a box takes the session's cache
variables from the session itself, so it uses the same cache, or none when the box has none
(SKEIN-1354). Held by the tests that start real boxes
`the_sandboxs_cargo_and_npm_reach_no_box` and
`a_repos_boxes_share_its_tools_area_and_another_repos_box_sees_none_of_it`.
`fleet::skein_toolchain_path` keeps skein's own build off the sandbox's home for the reason it
always had: being merely unexecuted is not the same as being safe to build skein's own server with.

**The fleet's Rust toolchain and its Playwright browsers are not on this path.** Each is one copy
under the fleet root's `.skein`, bound read-only into every box, the workshop box included
(`grep -n 'the fleet.s Rust toolchain\|the fleet.s Playwright browsers' src/box-session.sh`). The
browsers (SKEIN-1341, `src/fleet/browsers.rs`) are also the one shared copy a box can ask to grow:
a request names a browser and a Playwright version, skein fetches it with no owner decision, in a
namespace that sees no box, no `/run` and no credential, refuses what it staged if it holds a link
or a special file, and renames it in read-only. Each box reaches them through links in its own
`~/.cache/ms-playwright`, made inside the box, as the box, by one script under `.skein` that the
kit runs at each start and skein runs in every running box right after a fill (SKEIN-1355), so a
link a box plants misleads that box alone.

**2 — Cross-box agent messaging, by design — and kept.** `~/.claude/sessions` is deliberately shared,
the inbox sockets in the sandbox-wide `/run/user/1000/cc-socks/` are deliberately bound back through
the `/run` cover (§9.5 R11), and every box's settings are seeded with `crossSessionInbound: "accept"`
so messages are delivered rather than held for approval. Every box is addressable by name. So any box
can drive any other box's agent with text of its choosing.

Decided: this **stays on**, because it is a real feature and boxes are already one trust domain — the
change is that the architecture states it rather than implying files are the only axis of separation.
**Control flows between boxes even though files do not.**

Both halves are bound together, for every box of every repo, with no switch (SKEIN-1618, owner
2026-12-09), and R11 carries the whole of it. This is the one thing that crosses the wall between
repos: a box of one repo finds and reaches a running box of another, and sees nothing else of it.
The two halves were briefly not one decision: the registry was shared here while the cover in R11
took the sockets away,
and for months this paragraph described a channel the fleet did not have — every box advertising an
inbox nothing could reach, and messages silently detouring through Anthropic's servers.

**3 — The workshop box.** `SKEIN_BOX_PRIVILEGED=1` skips the entire isolation block and leaves the
fleet-agent token readable — and that token runs a script as root at fleet scope. It is a per-box
cockpit toggle, so **one switch grants a box fleet root**, reaching every other box's tokens,
conversations and the credential helper.

**Kept, deliberately** — it is how skein is developed, in a box that can see the fleet it belongs to.
So it is the boundary's one intentional escape hatch, and §9.5.9 makes its terms explicit rather than
leaving them to be discovered.

> **The security boundary is the fleet sandbox. Inside it, boxes are separated by files but not by
> control.**

2. **The cover is an inversion, derived from the fleet's mount set.** Not from one root: a repo's
   `store` is an **arbitrary host path chosen at repo-add time** — the old `--store` took one, and
   a repo added with it keeps it (`Repo::store`; SKEIN-1607 took the flag) — so a rule written over the state root alone never reaches
   `/home/you/code/thing`. This used to name a second such path, `repo.work`, the host checkout of a
   repo adopted in place; there is no `work` field on `Repo` and no adopted repo to have one (§6),
   and the argument survives its loss intact, because one arbitrary path is enough to defeat a rule
   written over a root. **Built**: the cover is *given* the mount set rather than learning it, as
   the spec's manifest from `mount_manifest` (`src/fleet/start.rs:87`), and each box gets back only its
   own repo's store. `tmpfs` the whole of the state root and bind
   back the short list a box needs — which is what the walls' tmpfs over the fleet root
   already does (`grep -n 'Mount::Tmpfs(fleet' src/fleet/walls.rs`). Enumerating what to *hide* is the wrong direction and an earlier revision froze that
   list at three names while the root holds fifteen things that matter, among them `substrate.json`
   (replayed onto a **root** `apt-get`), `config.json`, `repos.json`, and `private/` with every
   credential skein keeps (`api-token`, `github-pats`, `tokens`, SKEIN-1152).

   **A mount cover, not a file mode**: `0700` means nothing under one fleet-wide uid.

   **And per-box state must split**, which is where the current design has a live exploit.
   `privileged` and `git-scope` are **declared** state — sole-writer, security-deciding — living at
   `boxes/<name>/`, a directory bound **read-write** into the box because the conversation and
   transcript live there. So today:

   ```sh
   echo 1 > ~/.skein/boxes/$SKEIN_BOX/privileged   # from inside any box
   ```

   and at its next start that box is the workshop box: every isolation bind skipped, the fleet-agent
   token readable, and that token runs scripts as root at fleet scope. `git-scope` was the same shape
   — write `fleet` and keep the account-wide token and the forwarded ssh-agent — until the fleet
   scope itself was removed (SKEIN-1643, §9.6).

   > **`boxes/<name>/` splits four ways** — `declared/` (never bound in), `recorded/` (bound
   > read-write), `artifacts/` (bound **read-only**) and `transitions` (recorded, **not bound in** — skein writes it, the box has no use for it). Only binding
   > `recorded/` would remove git push, since the box's credential helper reads its own token out of
   > `artifacts/git-tokens/`.

   **A cover applies at box start, so which boxes have it is a per-box fact the fleet must report.**
   The inversion is derived and cannot be forgotten *for a box being started* — and that is the only
   moment it reaches. `install_launcher` rewrites `box-session.sh` in the sandbox at every start and
   every heal (`src/fleet/launcher.rs`; `grep -n 'install_launcher(' src/fleet/launcher.rs` finds the definition, one
   test and its four callers — `ensure_fleet`, `heal_fleet`, `apply_box_limits` and
   `ensure_box_session`), so the
   copy on disk always describes the **next** box; a box already up keeps the mount namespace it was
   born with until somebody restarts it, and nothing on the host distinguishes the two.

   Found by looking rather than by reading: a box reporting `SKEIN_BOX_PRIVILEGED` unset — an
   ordinary box — with `/boxes/` listing every other box and `$SSH_AUTH_SOCK` a live socket. Neither
   is a code defect. It started the day before the launcher carrying those covers was installed.

   So the launcher stamps its own revision into the bytes `install_launcher` writes, reports it on
   the channel it already reports the anchor pid on (`SKEIN_LAUNCHER`, beside `SKEIN_ANCHOR`), and
   the placement record keeps it — the `launcher` field of `places/<name>.json`, declared state under the cover, beside
   the `(generation, pid, starttime)` of §9.5.1. The board compares it with the running binary's
   own, which is one file read it already makes and no subprocess (`tests/board_cost.rs` is what
   holds that). **Stamped, not passed at launch**: a revision skein hands the script says what skein
   is running, and the question is what the script does — they disagree in exactly the case that
   matters.

   The revision is derived from the launcher with its comments cut and nothing else cut. Narrower —
   hashing only the lines carrying a bwrap mount directive — is wrong in the direction that costs a
   cover: `/run/user` and `/run/secrets` are tmpfs'd for non-privileged boxes only (R11), so a change
   to *which* boxes are covered moves no `--tmpfs` line at all.

   **Reported, never acted on.** Restarting a box discards whatever its agent had half-finished, and
   §11 makes the board's job surfacing what needs a person. The line says what a restart buys and
   what it costs, and leaves the moment to whoever is running the fleet.

4. **No shared writable path contains an executable another box runs** (§9.2.1). **Done between
   repos**: §9.2 path 1 says how, and within one repo the tools area stays shared by the trust
   decision. The two qualifications below were written while it was open.

   Two honest qualifications. This hardens **durability and blast radius, not control**: §9.2.2 is a
   shipped feature that lets one box drive another's agent directly, so R4 does not close the cheapest
   path and must not be sold as doing so. And **skein's own approved-package installer may break it**: `sudo npm install -g` writes to
   whatever prefix npm resolves under root, and nothing in this tree sets one. If that prefix is the
   shared `~/.local`, the rule is violated by the honest path before any attacker arrives — and worse,
   it is root writing through a box-writable path (requirement 8). **Check `npm config get prefix`
   under `sudo` in the fleet image before designing around either answer.**

8. **No privileged actor reads, writes, chowns or follows a path a box can influence.**

   **Site by site, because "influence" means something different at each**, and a helper that
   pretended otherwise would hide the case it did not cover. `git-tokens/` is done and it was half
   closed already: the host mints a write credential and places it at
   `<box state>/git-tokens/<repo>`, and the *write* was never the hole — `secret::write` renames into
   place, and `rename` replaces a symbolic link at the destination rather than following one. The
   **directory** was: `create_dir_all` follows a link, so a `git-tokens` pointing elsewhere is a
   directory the host creates through and drops a live token into. It is refused now, and the
   refusal names the path rather than repairing it — an ordinary box cannot make that link (the
   cover binds its state read-only in its own namespace), so finding one means something is wrong.
   The guard sits **before** the unscoped-box path, because that path does not write, it *deletes*
   every file in the directory: the dangerous half of this site is the half that looks like cleanup.

   **`disk`, `identity`, `privileged`, `git-scope` — closed in the library and open in the panel,
   which is not what "closed" was supposed to mean.** SKEIN-7 moved the four security-deciding files
   to `declared/`, which is host-only and never in `fleet_mounts`, and `declared_read` refuses a
   value left at the old path rather than migrating it. Every *enforced* read goes through it. But
   the cockpit's per-box panel read `git-scope` and `disk` **straight out of `box_state`**, which a
   box writes: it could not promote itself, and it could tell you its own setting was something
   else — and the next thing anybody does with a settings panel is press Save. Both read through
   `declared_read` now, and the test that keeps them there is a **source** assertion, because the
   failure is a path rather than a value and a path is a string somebody types.

   **A container is bounded, and weighed against a box.** `skein/containers` had no ceiling of its
   own and weighed exactly what a box weighs, so one container's overshoot stalled every box —
   `high 5551` on the live fleet — and one container's `-j64` starved the daemon it depends on.
   It now carries a memory ceiling at the fraction a box gets (a **ceiling**, not the reservation
   `MemoryPlan` argues against: it withholds nothing while containers are idle) and a `cpu.weight`
   of half a box. A weight rather than a cap, for the reason the launcher gives about boxes: a cap
   idles cores while somebody waits, and a weight costs nothing until the machine is contended.
   Half a box is a judgement, not a derivation — a box is somebody at a terminal, a container is
   work that box started and can wait a little longer for.

   **The Docker daemon is guaranteed memory and shielded from the killer.** `/docker` is uncapped by
   decision — §9.5's memory plan says "what stays behind in `/docker` is the sandbox itself, which
   nothing caps and nothing should" — and was **unprotected by omission**, which is a different
   thing. It now carries a `memory.min` of half the plumbing share (never reclaimed, and not what
   the kernel reaches for first), and dockerd and containerd carry `oom_score_adj -500`, re-applied
   on every watchdog pass because a restarted daemon is a new pid. Not `-1000`: an OOM-immune daemon
   on a sandbox with nothing left to kill is a wedged machine rather than a survivable one.

   **The resize archive — the risk was on the create side, not the restore.** Both halves, quoted
   rather than described:

   ```
   create:  sudo rm -f <archive>; \
            sudo tar -C <box root> --exclude=./anchor.pid --warning=no-file-ignored -cf <archive> .
   restore: sudo mkdir -p <root>; sudo tar -C <root> -xf <archive>; rm -f <archive>
   ```

   The **restore** is safe, and measured rather than assumed: GNU tar 1.35, asked for nothing
   special, refuses a `..` member outright, strips a leading `/` so an absolute member lands *inside*
   the destination, and will not write through a symlink member — and it exits non-zero, so the
   `set -e` around it aborts the resize rather than half-restoring a box. That property belongs to
   tar and to the flags it is given, and `-P` anywhere in the pipeline would end it, so it is pinned
   by a test that builds an escaping archive by hand and extracts it.

   The **create** was the hole. `tar -cf` follows a symbolic link at its output path, and the output
   path is inside the box's own state directory — it has to be, since that is the one place mounted
   into the sandbox that outlives the sandbox. Anything able to plant a link there gets root to write
   a tar file wherever it points. The cover stops an ordinary box; the workshop box is exempt from
   the cover **by design**, which is precisely the actor the rule is about. `rm -f` before the create
   unlinks the link rather than following it.

   **The anchor — closed, and confirmed rather than assumed.** `box_pidfile` still exists and the
   launcher still writes it; nothing in skein reads it. The address comes from the placement record
   under the cover (SKEIN-4), and the launcher's own report is read by its marker rather than by
   position, so a box echoing a number on login cannot choose the namespace skein enters.

   **The file stays, and "skein must never read it" is now a test rather than a sentence.** It was
   worth asking whether to delete it — a file in a box-writable root whose only purpose was to tell
   a privileged process which namespace to enter is not obviously worth keeping — and the answer is
   that the launcher writes it *for the box*, deliberately, which is somebody else's affordance to
   remove. What decays is the prohibition: the next person who needs a pid sees an obvious file. So
   the source is asserted — no read of that path anywhere in `src/`, with the two non-reads named
   (the helper, and the launch command that hands the path to the launcher).

   **And the same rule, one layer up: `mailbox` (§9.5 R10).** A message's `from` is a field its
   writer fills in, and the shared store's `mailbox/` is writable from inside every box — so
   `{"from":"skein"}` there needs no script and no trickery, only a file. Provenance is therefore
   **which directory it was found in**: the owner's messages go to a box's own `inbox/` under its
   state directory, which the launcher binds read-only into the box, and nothing inside a box can
   put a message there. The delivery hook says so in the words the agent reads — `from you`, or the
   claimed name *with the fact that nobody checked it*. A box's message still arrives, because
   §9.2.2 is kept deliberately; it arrives saying what it is.

   §8.4 states
   this for approvals; that was too narrow, and the general form sweeps in three more:

   - **the resize archive** is parked in the box-writable state directory, created with root `tar`
     and `chown`, and restored with root `tar -x` **preserving owners and modes**. Its name is a
     second-resolution timestamp, so it is pre-plantable as a symlink. A root actor writing through a
     path a box controls is the same class as the approval TOCTOU.
   - **`git-tokens/`** is host-*written* and box-*read* — an **artifact** (§2.1's fourth kind), bound
     **read-only**. The requirement is that a box cannot *replace the path*, not merely cannot write
     through it: the privileged refresher does `create_dir_all`, an unlink loop and a secret write
     under that directory, so a box that swaps it for a symlink gets the privileged side to unlink
     host files and drop a **live installation token** somewhere of its choosing. Note the launcher
     also creates and chmods that directory *from inside the box* today, and will start failing
     silently against a read-only bind — a line that has to move with the requirement.
   - **`disk` and `identity`** join `privileged` and `git-scope` as declared per-box files in a
     box-writable directory: a box raises its own disk allowance on a shared disk, or forges its
     committer.

9. **The workshop toggle states what it grants.** It is fleet root, and it is the boundary's only
   deliberate in-fleet escape hatch.

   **Done, and the terms are three rather than two.** The switch and the launcher's per-start banner
   both name them: it sees every box's files, it acts at fleet scope, and **it sees nothing under
   `private/`**, like every box (SKEIN-2002; until then it held the fleet agent token). Beside them, the line a person cannot discover by using the box: **the mount cover is off
   for it**, which is not only its own business — the guards on the git-token directory (R8) and the
   resize archive both hold *because an ordinary box cannot plant a link where the host writes*, and
   this is the switch that turns that off.

   Short on purpose: a warning long enough to be skipped is a warning nobody reads. A test asserts
   the banner keeps naming all four, because wording drifts out of a shell script silently.
10. ~~**Cross-box messaging renders provenance**~~ **done** (§9.2.2, kept). Inbound-from-a-box is
   distinguishable from inbound-from-you, and by **which directory a message was found in** rather
   than by a field its writer fills: the shared store's `mailbox/` is writable from every box, a
   box's own `inbox/` under its state is bound read-only into it. The delivery says which — `from
   you`, or the claimed name with the fact that nobody checked it.
11. **`/run` is covered, or its exposure is stated.** ~~§9.1 notes the cover reaches neither `/run`
   nor the per-user socket directory, and no requirement followed.~~ **Both, and the split is the
   answer.** Read from inside a box (`ls -la /run`, `id`; no socket was connected to, and none needs
   to be for the modes to say this):

   | path | mode | reachable by an ordinary box | now |
   |---|---|---|---|
   | `/run/user/<uid>` | `drwx------ agent:agent` | yes — **one directory for every box**, since every box is the same uid | private tmpfs per box, with `cc-socks/` bound back (see below) |
   | `/run/secrets` | `drwxrwxrwt` | yes, world-writable | private tmpfs per box |
   | `/run/ssh-agent.sock` | `srw-rw-rw-` | **already covered** — the launcher binds a regular file over `$SSH_AUTH_SOCK`, so `connect()` fails on a thing that is not a socket | unchanged |
   | `/run/docker.sock` | `srw-rw----` `nobody:nogroup` | yes — a box's supplementary groups include `65534(nogroup)` | **left reachable, deliberately** |

   The second costs nothing to close: a world-writable directory nothing skein ships uses. The
   first was argued the same way — *"empty today, which is exactly when to close it"* — and that
   premise has since been retired by events, which is the subject of the next three paragraphs.

   **The cover over `/run/user/<uid>` is opened for exactly one directory, `cc-socks/`, and this is
   the decision rather than the mount somebody notices later** (SKEIN-572, owner 2026-09-07). The
   agent runtime puts every session's inbox socket there, so the tmpfs that was free when the
   directory was empty had, by the time anybody looked, severed the fleet's only inter-box channel
   that does not leave the sandbox. Measured from a live box on 2026-09-07: the shared session
   registry held six sessions, every one advertising a socket, and exactly one resolved — the box's
   own. R11's argument survives intact, because it was never *"never open this"* but *"do not let
   it become an undeclared channel"*; what changes is that the channel is declared, reasoned about
   here, and asserted by `tests/isolation_bwrap/`, where the cover previously had no test at all.
   Everything else under the runtime directory stays private per box, which is the second of those
   two tests.

   **Discovery and transport are never independently switchable.** Session messaging is two shared
   paths — `~/.claude/sessions/<pid>.json`, which `ListAgents` reads, and the socket under
   `cc-socks/`, which `SendMessage` connects to — and skein spent months sharing the first while
   covering the second. That half-open state is worse than either whole one, and the reason is not
   symmetry but who pays: *"the problem with only peer half closed is that everyone else thinks
   that it is live so they write to it but it never gets delivered and left wondering what
   happened"* (owner). The sender did nothing wrong and is told nothing; the message goes out
   through Anthropic's servers instead, which needs a claude.ai login this fleet should not need to
   talk to itself, is unavailable on Bedrock, Vertex and Foundry, and reads offline for any box
   whose connection has dropped. So both binds are made in one block of `box-session.sh` under
   one condition, and the invariant — **a box is never discoverable on a socket it cannot reach** —
   is what the test asserts.

   **What that costs, said once here rather than found.** Every box in a fleet is the same uid, so
   the socket's own protection separates nothing: the mount was the only boundary and it is now
   deliberately open. With `crossSessionInbound: "accept"` seeded into each box (§9.2.2) **there is
   no approval gate left between boxes** — any box can put text of its choosing in front of any
   other box's agent, and that agent may hold credentials the sender does not, a token for another
   repo among them. The receiving side's
   mitigations are real and partial: the runtime says the message came from another session rather
   than from you, grants it no approval and no configuration change, and never runs commands out of
   its text. That is why a relayed human review travels as a NOTICE whose authoritative copy stays
   in the read-only owner inbox no box can write (§9.5 R10), and any future feature delivering over
   this socket owes the same split.

   **Every box, of every repo, and no switch** (SKEIN-1618, owner 2026-12-09). Neither path has a
   repo in it: the registry is the sandbox's and so is the socket directory, so the block binds the
   same two directories into every box and a box of one repo reaches a running box of another as it
   does one of its own. That is level 2 of `docs/decisions/repos-are-the-trust-boundary.md` as it
   was decided, "messaging between boxes stays open", and the bwrap test
   `a_box_reaches_another_repos_running_box_by_message_and_nothing_else_of_that_repo` asks one
   namespace both questions: the other repo's box is found and reached, and its checkout, store,
   memory, `~/shared`, state and token are not. There was a per-repo switch, set only by editing
   `repos.json` by hand; it is gone, with the variable that carried it and the record of which side
   a box was born on. What a box can still address by mail is one box of its own repo, by name:
   the `broadcast`, `all-projects` and `project:<id>` addresses and the host's relay between
   repos' mailboxes went with the switch, since a running box is reached live and the mailbox is
   for the one that is not.

   **The last one is a product decision, not an oversight, and it is stated here because it bounds
   everything above it.** `fleet::install_docker_config` points the sandbox's dockerd at the workload
   cgroup *so that containers a box starts are accounted for* — running containers from a box is a
   supported thing. What that grants is a container in this sandbox, **as root, with any bind mount
   it asks for**: out of the box's bwrap namespace and into the sandbox, which is every other box's
   files, the fleet root and the volume. So the mount cover (§9.5 R2) is careful, derived per box,
   and **bounded by a socket in a directory it never touches** — and the R8 guards that rest on "an
   ordinary box cannot plant a link where the host writes" are bounded by it too.
   
   Covering it would be one line beside the two above. It is not taken here because it removes a
   capability the design supports, and that is the owner's call rather than this document's. Until
   it is made, this paragraph is the honest version of the boundary.

   **In the fleet image the daemon is no longer root** (SKEIN-2016, the owner's choice of
   2026-12-21). The socket is still reachable, for the same reason, but what is behind it is a
   rootless dockerd run by `agent`'s own user manager, so a container gets `agent`'s rights mapped
   into a user namespace: `docker run --privileged -v /:/host` cannot write the VM's `/etc` or read
   its `/etc/shadow` (`image/docker-check.sh` proves it, and fails with a root daemon). The reach
   past the box's bwrap namespace is unchanged. What is gone is the step from there to root on the
   VM. In an sbx sandbox the daemon is still root and this paragraph stands as written.
   `image/README.md`, "Docker", says where the socket went and how a box still reaches it.

   **What the supported capability had no answer for: whose container is it.** Docker records
   nothing about which box asked. Every box reaches the same daemon over the same socket at the same
   uid, and `CONTAINER_CGROUP` is one parent shared by all of them — deliberate, since it is what
   makes a box's containers count against the fleet's ceilings. Shared *accounting* and per-box
   *ownership* are different questions, and the second had no answer at all, which is why stopping a
   box left its containers running with nothing able to say which they were.

   `box-session.sh` now shims `docker` the way it already shims `git`, stamping `run` and `create`
   with `--label skein.box=<box>` and `--cgroup-parent /skein/containers/<box>`. Each reaches a case
   the other cannot: the label is how the stop and the destroy find them, and each asks the daemon
   rather than signalling, because killing a container's processes behind the daemon's back is a
   crash. A stop or restart `docker stop`s them and keeps them, so the next start or `compose up`
   runs the same containers again; destroying the box `docker rm -f`s them, and named volumes stay
   (the owner, 2026-12-15). The per-box cgroup —
   still inside the shared parent, so the fleet ceiling above is untouched — is what the stop can
   reach when dockerd is the thing that has stopped answering, which a runaway container is one way
   to cause.

   **Under the image's rootless daemon the parent is `agent`'s user manager's `skein.slice`.** The
   systemd cgroup driver, which a rootless daemon needs, puts containers under that manager, so the
   shim's stamp there is the box's slice, `skein-containers-<box>.slice` under
   `skein-containers.slice` (`fleet::container_cgroup_parent`). Each box's containers are still in
   one cgroup of their own, and the stop's `cgroup.kill` still reaches them, now without sudo. The
   boxes are in the same `skein.slice`, under `skein-boxes.service` (SKEIN-2020), so the fleet's one
   ceiling is that slice's and covers both again; on a cgroup2 mount without `nsdelegate` skein
   keeps the boxes in root's `/skein` instead, with a ceiling each (`fleet::boxes_tree`,
   `image/README.md`, "Docker").

   **That made the cgroups agent's, and every box is agent, so the cgroup tree is read-only in
   every box but the workshop one** (SKEIN-2026, `fleet::walls`'s `cgroup_cover`). systemd delegates
   agent's user manager's subtree to agent, so without the cover a box's shell could lift the
   containers' ceiling, end another box's containers through their slice's `cgroup.kill` (the
   kernel's kill, which the Landlock signal scope does not see), or move a process between cgroups.
   Nothing in a box writes a cgroup: the launcher places it before `exec bwrap` and skein-server
   does the rest from outside. The other ways in are closed by something other than the cover, and
   `tests/isolation_bwrap/cgroupwall.rs` measures each against a cgroup tree its own uid owns:
   `/proc/<pid>/root` and `cwd` of an agent process outside the box by the kernel, since every box
   is in a user namespace of its own and a ptrace-class access across user namespaces needs
   CAP_SYS_PTRACE in the target's (a scoped box's Landlock domain refuses it a second time, and
   an unscoped box is refused it all the same); a user namespace of the box's own by the read-only flag it
   inherits locked; and a cgroup2 mounted fresh in a nested cgroup namespace by the kernel's
   `nsdelegate`, which leaves that mount's root, the box's own cgroup, with no limit or kill a box
   may write, and shows it no other box's. agent's user manager, which would answer
   `systemctl --user set-property` over all of it, is reached only through sockets under
   `/run/user/1000`, which the `/run` cover hides; `image/docker-check.sh` checks it has no abstract
   one. Through the Docker socket all of this is still in reach, as everything else is (above), and
   with the boxes' own cgroups now `agent`'s that includes a box's own ceiling and every other
   box's `cgroup.kill`.

   `docker compose` makes its containers through the API rather than through the binary the shim
   stands in for, so for compose's `up`, `create`, `run`, `scale` and `watch` the shim adds one more
   compose file that names every service with the same two stamps (SKEIN-1520). Before it did, none
   of the 16 containers on the fleet's daemon carried a label (2026-11-22), and every one was
   compose's.

   The same ownership keeps a box's Docker commands off other boxes' containers (SKEIN-1520). `rm`,
   `stop`, `kill`, `restart`, `pause`, `rename`, `update`, and compose's commands that change a
   project, are refused when they reach a container that is not the box's own, and a prune, which
   reaches every box, is refused unless filtered to the box's label. Whose a container is: its
   label, or for a stack started before compose was labelled, the box directory compose recorded
   it was started from. The refusal prints the command to run once the person agrees.

   **A box started inside a box makes the outer box's containers.** The daemon is the outer fleet's,
   and so are the names on it: the outer box's stop is the one that has to find them, and the inner
   box's name may be another box's there. So the inner box's shim carries the outer box's name and
   fleet root, stamps with them and refuses by them, and runs the real `docker`, not the outer shim
   (`binds::containers_of`). Stopping the inner box alone leaves its containers running; stopping
   the outer box ends them.

   **A convention, not a boundary**, in exactly the sense the git shim is: *"the shim is the message,
   not the boundary."* A box holds the daemon. It can curl the socket directly or run the real
   binary, and neither carries what this stamps nor meets what this refuses. So the stop **names
   every running container it cannot attribute** rather than reporting success over the ones it
   missed — which is the same discipline as the rest of this section, an exposure stated where
   closing it is not on offer.

**A box's ceiling is reported, because nothing on the host could read it.** The launcher records
what it managed to apply in `limits.state` under the box's own root — which is *inside the sandbox* —
so "an uncapped box says so" was true only of a file no surface could open, and a box with no
ceiling looked exactly like a box with one from the board, `skein doctor` and the API alike. It was
moved onto the launcher's stdout, into the placement record, where a board tick reads it for nothing;
since box-spec slice 5 it is a file again, `limits.state` in the box's host state directory, which a
covered box has read-only, so no box can write itself `capped` (SKEIN-1942,
`a_box_that_writes_capped_where_its_ceiling_is_read_is_still_read_as_uncapped`). The workshop box
skips the cover and could; it is the one box trusted with the fleet anyway.

And the cgroup is made **whether or not there is a ceiling to write into it**. It does two jobs and
only one of them is optional: it is also the box's identity as a set of processes, which is what
`cgroup.kill` needs at stop and what the fleet's accounting rests on. Gating the whole block on
"skein computed a limit" gave a box with none *neither* — so the box that most needed containing was
the one that had nothing containing it, and `2>/dev/null || true` on the kill kept that quiet.

Four states, and they are not one problem. *capped* is the intended one. *uncapped
no-limit-computed* means the box is contained but unbounded — skein's own memory plan produced
nothing for it, and a restart puts it under the current one. *uncapped limit-not-written* means its
memory ceiling did not read back from its cgroup, and a restart tries again. *uncapped no-cgroup-delegation* and
*could-not-join-cgroup* are the sandbox's answer, and no setting here changes them.

**The forwarded ssh-agent does not change when skein moves in, and that is the answer rather than a
gap.** §2 listed it as one of six things the move invalidates. It is not one: the forward is `sbx
create`'s doing, from the host into the **sandbox**, so `$SSH_AUTH_SOCK` inside is the host's agent
whether skein is beside it or outside it. The launcher's cover above is unaffected — it acts on the
socket, which is in the same place — and every box gets it (§9.6).

And skein does not use it. It took no key path since SKEIN-947, a box's own agent socket is covered
and a box pushes over HTTPS since SKEIN-1643, and since SKEIN-1671 skein's own git does not use the
agent either: skein speaks only HTTPS to git
hosts (`docs/decisions/https-only.md`), so the forward is something the launcher covers, not
something skein reads.

Corrected from an earlier draft: the cgroup control plane is **not** box-writable. Every cgroup write
in the launcher goes through `sudo` before `bwrap`, and the source is explicit that a write from
inside a box "is not an option at all" — the userns maps only uid 1000 and cgroupfs is root-owned.

**And in-fleet, a box's credential is one of two paths, both skein's own.** A GitHub App and
per-repo stored tokens are minted here, written into each box's `artifacts/git-tokens/`, flowing
down only (R7). The account token was a third: `gh auth token` read the host's login and `sbx secret
set` wrote the host's keyring, neither reachable from inside the sandbox, and only an unscoped box
ever held it. With the fleet scope removed (SKEIN-1643) no box holds it, so it is no longer a path
at all; `gh-secret-seeded` still travels with the volume (`docs/delivery.md` §4.1a), and nothing
reads it to say what a box holds.

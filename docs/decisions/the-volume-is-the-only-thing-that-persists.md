# The volume is the only thing that persists

**Decision.** Everything skein must keep is on one volume, `$SKEIN_HOME`, and everything else can be
built again. The volume carries a schema version, and skein refuses a volume that a newer skein
wrote. Declared files such as `config.json` and `repos.json` are written under a lock. A repo is a
remote: adding one clones a bare mirror onto the volume, and a path on a disk is refused.

**Date.** Designed in August 2026 with the in-fleet rewrite. The lock on declared files and the
refusal of a newer volume followed in September 2026. Recorded here on 2026-12-15.

**Decided by.** The design of the in-fleet rewrite, and the project owner.

**Why.** The volume is all that survives a rebuild of the fleet, so a volume written by one version
of skein will routinely be opened by a later one. Half-reading a volume is how a fleet loses the
fields it does not understand at its next write. Two cockpit tabs saving settings without a lock
was a silent last write wins. In-fleet skein cannot reach a path on the host, so a repo registered
by a path would have had nothing to fetch from.

**Rules out.**

- A durable declared file written without its lock.
- Opening a volume whose `VERSION` is newer than this skein understands.
- Registering a repo by a local path.

**Enforced at.** `volume::schema_of` and the refusal beside it in `src/volume.rs`;
`config::update_config` and `repos::update_repos`, which take the lock; `registrable_source` in
`src/repos/source.rs`.

## History

Moved here from `docs/architecture.md` on 2026-12-15. It is §5, §6 and §14.1 as that document had
them at `1de8092f`. Section numbers in it are that document's numbers at that commit, which
`git show 1de8092f:docs/architecture.md` reads in full. §14.1 argued that the CLI should stay
standalone. The checkpoint's decision 6 reversed that: the CLI became a client of the server that
starts it if needed (SKEIN-1519), and `docs/architecture.md` §10.1 says how. Where the text and
today's code disagree, the code and the current `docs/architecture.md` are right.

### 5. The durable volume

**The volume is the only thing that persists; everything else is reconstructible.**

| on the volume | kind |
|---|---|
| `VERSION`, `config.json`, `repos.json` | declared |
| `credentials/` | declared — protected by the **mount cover**, not by a file mode (§9.5.2) |
| `boxes/<name>/recorded/` — launch spec, conversation, transcript, notes | recorded |
| `boxes/<name>/declared/` — `privileged`, `disk`, `identity` | declared — **never bound into the box** (§9.5.2) |
| `places/<name>` — the box's placement, incl. `(generation, pid, starttime)` (§9.5.1) | declared |
| `uids` — the box-uid allocation, if per-box uids are in use (§9.5.1) | declared |
| `boxes/<name>/artifacts/` — `git-tokens/` | approved artifact — bound **read-only** |
| `boxes/<name>/transitions` — retained signal values and watermarks | recorded |
| `repos/<id>/mirror` — a bare git mirror | recorded |
| `repos/<id>/store/data` — the store every box for that repo reads: memory, mailbox, skills, skein's runtime; `store/.claude` until SKEIN-1330, renamed at server start (`docs/decisions/store-is-not-dot-claude.md`) | recorded, many writers |
| `repos/<id>/store/shared-home` — the repo's shared working files, `$HOME/shared` in every box; beside the store, not in it (`docs/decisions/shared-home-outside-claude.md`) | recorded, many writers |
| `<queue>/requests/<box>/` — git-write and package requests | **requested** — writable by that box alone, and the only box-writable thing under `.skein`; the `<queue>/requests/` root is readable, not writable, in every box, so a box reads other boxes' asks but cannot file, rewrite or delete one (`src/box-session.sh`, the drop-box loop) |
| `<queue>/approved` — the artifacts, and the replayed manifest | declared — written by the approving side, owned by it, under the cover |
| *(no `audit/` — see below)* | |

The queues are on the volume because they exist *precisely* to outlive the sandbox:
lose them and every box re-asks for push access and for packages already approved. The request is **requested** state and the approval is **declared** — written elsewhere, by the
approving side (§8.4).

**The audit log is not on the volume, and it must not record only the warden.** The warden has two
capabilities, so a log scoped to it covers fleet lifecycle and **none of the approvals that actually
grant privilege** — package approval (root apt, fleet-wide, permanent), git-write grants, workshop
promotion, credential rotation. Those are decided by skein, and §5 has just argued skein cannot audit
itself. So **skein's approval decisions are appended to the warden's log through a third, non-privileged
warden capability — a sink, not a doer — and that sink is never compilable-out.** It records warden
approvals, and the volume is inside the fleet, writable by skein, which shares a sandbox with coding agents. A record of an approval must not
live where the thing being audited can reach it — so it lives **on the host, written by the warden**.
"Append-only" on a volume path would be unenforceable anyway: there is no `chattr +a` without
`CAP_LINUX_IMMUTABLE`. (For reference, there is no audit log today at all.)

**Not** on the volume: box checkouts (VM-local; measurably faster for build work and reclonable from
the mirror), caches and build output. **Not** the anchor: an earlier draft excluded "namespace
anchors" here and that was wrong, by conflating two restarts — a **sandbox** cycle invalidates an
anchor, a **skein** restart does not, and skein must still reach a running box afterwards. The anchor
record is declared state under the cover, stamped with the sandbox generation (§9.5.1).

The test for anything new: *if the fleet were destroyed right now, would losing this hurt?*

**Reclamation.** `boxes/<name>/` is garbage-collected when a box is destroyed, along with its
tombstone (§2.6); transcripts rotate;
`repos/<id>/mirror` is repacked and pruned on a schedule; a
resize archive left by a failed restore is retained deliberately and reported, never silently deleted.
An earlier draft's whole policy was "transcripts and the audit log rotate" — and the audit log is not
even on the volume.

**The volume can fill.** Every operation that writes has a free-space precondition; `boxes/<name>/` is
garbage-collected when a box is destroyed; transcripts and the audit log rotate. Today per-box disk
limits are *displayed and never enforced*, and no code *handles* `ENOSPC` — it appears twice, in comments — the first symptom
is another box's build failing. A check for "the volume is mounted" without one for "the volume has
room" repeats that.

---

### 6. Boxes and repos

A box is an **identity** — name, repo, branch, conversation — that outlives every process. It **runs**
as a bwrap namespace anchored by its tmux server, because the launcher double-forks away and its pid
names a corpse while the box runs happily.

> **box alive ⇔ tmux server alive ⇔ namespace joinable**

**A repo is a remote, and a path is not one.** Adding one clones a bare mirror onto the volume; a box
clones its checkout from the mirror onto VM-local disk. An earlier revision of this section said the
opposite of that first sentence — *"a local filesystem path is a valid remote, so a repo with no
server anywhere still works: skein fetches from your path"* — which is a fact about git and not one
about skein. `registrable_source` (`src/repos/source.rs`) requires a scheme and accepts `https://`
and `http://` only, an SSH address included since skein speaks only HTTPS to git hosts
(`docs/decisions/https-only.md`); `add_repo` refuses everything else before it clones anything.

What is lost, precisely: **a repo with no server anywhere cannot be registered at all**, and with it
goes the visibility of uncommitted work that adopting a checkout in place used to give. You commit
and push, and skein fetches from the remote.

Two consequences to state rather than discover:

- **In-fleet skein cannot reach host paths, which is why the refusal is right and not merely
  convenient.** skein runs inside the fleet sandbox; a path-registered repo would have nothing to
  fetch from there and would differ from a URL repo in nothing a box could observe. A local-path
  remote would therefore have been host-driven only — a real asymmetry between the two deployments —
  and refusing the path removes the asymmetry instead of documenting it.
- **Three host-side features read the working checkout directly** — `diff`, `moduledocs`,
  `codeowners`. They repoint at the mirror. That is a refactor, not a deletion, and it is budgeted
  in `docs/delivery.md`. Done, through `repos::Tree` (`src/repos/mirror.rs:317`), and one thing had to be
  separated to do it: the files a repo keeps **out of git** are not in any mirror. A list in the
  store, `shared-paths.txt`, once named them and each box's start put them in its checkout; that is
  gone (SKEIN-1619, `docs/decisions/project-files-go-in-shared.md`). Such a file goes in the repo's
  `~/shared`, and the agent copies it into its checkout.

#### 14.1 The CLI stays standalone, and declared state gets a lock

An earlier draft made the CLI a client of the server. That was wrong twice.

**Inverted against the code**: today the *server spawns the CLI* — the cockpit creates a box by running
`skein start … --attach` as a subprocess, resolving the sibling binary. There is no HTTP client in the
crate at all.

**Circular against §11.6**: first run is `skein doctor` in a terminal *because the cockpit needs a
fleet that does not exist yet*. A CLI that is a client cannot run before the server, and the server
cannot run before the fleet.

So the CLI keeps driving the library directly, and the problem the client idea was solving — two
processes doing unsynchronised read-modify-write on declared state — is solved where it belongs:

> **Declared state is written under a lock, by whoever holds it.** Not "one writer" as a count. Today
> `config.json` and `repos.json` are atomic-write but unlocked, so two cockpit tabs saving settings is
> silent last-write-wins; the mailbox and the sandbox registry already lock, and are the model.

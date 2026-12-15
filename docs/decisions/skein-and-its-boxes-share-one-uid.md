# skein and its boxes share one uid

**Decision.** skein and every box run as the same uid. A design that gave skein a uid of its own,
and crossed into a box by becoming that box's uid, was worked out in full and declined. One part of
it was built and stays: skein never reads a box's address from a file the box can write. It keeps
each box's anchor in a placement record, stamped with the sandbox's boot id and the anchor's start
time, and the crossing checks both in the process that enters the box.

**Date.** The split was declined on 2026-11-22. The anchor fix landed in August 2026 (`6a4371b` and
`94c3426`).

**Decided by.** The project owner, in the November 2026 checkpoint (decision 1: a box is
accident-prone, not hostile), on SKEIN-1490.

**Why.** The split only closes threats from a box that means harm: a box signalling skein, or a box
that escapes its mount namespace becoming skein's peer. The owner does not defend against a hostile
box ([`repos-are-the-trust-boundary.md`](repos-are-the-trust-boundary.md)). The anchor fix is
different. Before it, a box could write a sibling's pid into its own anchor file, and skein's next
crossing would enter the sibling. That can happen by accident.

**Rules out.**

- Reading a box's anchor from its own tree.
- Entering a box whose placement record has no generation stamp or start time.

**Enforced at.** `adopt_anchor` in `src/fleet/stop.rs`; the `generation` and `ns_start` fields of
`PlaceRecord` in `src/place/record.rs`.

## History

Moved here from `docs/architecture.md` on 2026-12-15. It is requirement 1 of §9.5 as that document
had it at `1de8092f`, the design that was declined, kept as the record of what was weighed. Section
numbers in it are that document's numbers at that commit, which
`git show 1de8092f:docs/architecture.md` reads in full.

#### 9.5 Requirements

Independent unless stated. **Requirement 2 (the cover) is done, and requirement 1 (the split) was
declined** on 2026-11-22 (SKEIN-1490, [`docs/decisions/repos-are-the-trust-boundary.md`](repos-are-the-trust-boundary.md)): a box is
accident-prone, not hostile, and what the split alone closes — a box signalling skein, or one that
defeats its mount namespace becoming skein's peer — is a defence against a box that means harm. R1's
design stays below as the record of what was weighed; nothing builds it. `docs/delivery.md` §3 step
4 says the same.

1. **skein runs as its own uid; boxes run as theirs; skein becomes a box to reach it. Declined**
   (see above).

   ### Why this is hard — two constraints that must hold at once

   **(a) The box's user namespace exists only because `bwrap` is invoked unprivileged.**
   `grep -c 'unshare-user' src/box-session.sh` → **0**. It is never requested; bwrap creates one
   because it must, to obtain mount capability without privilege. The launcher says so: *"only this
   box's uid is mapped into its user namespace… setuid cannot grant uid 0 inside a namespace you
   created yourself."*

   **(b) `setns` into a user namespace needs CAP_SYS_ADMIN *in that namespace*.** An unprivileged
   caller has it only when its **euid equals the namespace owner's** — the euid of whoever created
   it.

   Together these rule out both obvious answers:

   | attempt | fails because |
   |---|---|
   | **skein runs as root** | the whole launch chain is root, so (a) gives no user namespace at all: every box is uid 0 under `--dev-bind / /`, with CAP_SYS_ADMIN over the sandbox and a walk out of its own mount namespace. It destroys the one boundary §9.1 confirms holds. It also silently breaks every bind derived from `$HOME`, which as root is `/root`. |
   | **skein simply runs as a different uid** | (b) makes every `setns` **EPERM** — terminal, takeover, provisioning, diff, upload. The design would specify something that cannot run. |

   ### Where each side sits

   Three facts the mechanism depends on, none of them optional:

   - **skein stays in the sandbox's initial user namespace.** The box's namespace must be a *direct
     child* for the euid-equals-owner rule to apply, so skein must never be wrapped in a `bwrap` of
     its own.
   - **The cover is applied by the launcher, inside the box** — which is what the launcher already
     does. It is not something skein wraps around itself, and §9.5.5's secret is protected because
     the *box* cannot see it, not because the launcher cannot.
   - **The `exec` is mandatory, not a cost.** Joining a user namespace is refused for a multithreaded
     caller, so an in-process `setns` from the threaded server is impossible regardless of
     credentials.

   ### The objection this overturns

   The launcher already argued against uid separation, and measured it: *"Separate uids were the
   obvious answer and are the wrong one here, measured rather than assumed… a box running as its own
   uid would leave the cockpit unable to attach to any box in the fleet."* That objection is correct
   about a skein that stays itself. It is answered — not waved away — by skein *becoming* the box for
   the crossing, which is what the next section is.

   ### The mechanism

   **Every crossing goes through `sudo -u <box uid>`.** skein does not enter a box *as skein*; it
   becomes that box's uid for the duration.

   - **launch**: `sudo -u <box uid> <launcher>` → bwrap runs unprivileged as that uid → constraint
     (a) satisfied, and the namespace owner is the box's uid.
   - **entry**: `sudo -u <box uid> nsenter …` → the caller's euid now equals the owner → constraint
     (b) satisfied.
   - **sandbox-root work** (cgroups, apt, fleet root, archive) — plain `sudo`, exactly as today.

   Three things fall out that are worth stating, because an earlier draft got each of them wrong:

   - **No shared group, and no group at all.** The tmux socket is `0700` owned by the box's uid, and
     skein arrives *as* that uid, so it opens normally. An earlier draft proposed per-box groups with
     `0770` sockets; that scheme also had a lifecycle bug (supplementary groups are fixed at process
     start, so skein could not join the group of a box created after it started) and a shared group
     would have let box A reach box B's socket — restoring the cross-box control path the split
     exists to remove. All of it goes away.
   - **No `newuidmap` on the critical path.** It is needed only to map *several* uids inside one
     namespace, which this does not do. Its absence is not a blocker.
   - **The launcher does not need "splitting".** It is already split — its privileged prologue is the
     `sudo` prefix on the cgroup work, and `bwrap` already runs unprivileged. What changes is *which
     uid invokes it*, and the `$HOME` it carries.

   ### What it costs

   One extra `exec` per box operation. Box operations are not on the hot path — the per-tick signal
   is a file read, not a crossing — so this is launch, attach, upload, diff and takeover, not the
   board.

   And a **sudoers rule — a tripwire, not a boundary, and it must be labelled as one.** §7.2 keeps
   broad `sudo` for skein's sandbox-root work, and a process with broad `sudo` can already become any
   uid, so the narrow rule below constrains nobody who has defeated skein. It is worth writing anyway
   — it documents intent and catches mistakes — but calling it the boundary would be an obstacle sold
   as one. Narrowing it into a real boundary means enumerating §7.2's sudo (cgroup writes, apt, npm,
   `tar`, `chown`, the docker config), which is a separate decision this document does not take.

   The rule: skein's uid may run *the launcher*, *`nsenter`*
   and *`tmux`* as the box uids, and nothing else. Written wider than that, it is an escalation. A box
   never reaches this policy: inside its user namespace `sudo` has nothing to escalate to, which is
   why the in-box shim is a message rather than a boundary.

   ### The address must not come from the box — **done**, `6a4371b` and `94c3426`

   R1 crosses into `/proc/<anchor>/ns/user`, and the anchor was read out of a file the box can
   write: `read_anchor` `cat`ed the pidfile under the box's own root, which is bound read-write. A
   box writes a *sibling's* tmux server pid into its own anchor, and skein's next provisioning, diff,
   upload or takeover for that box executes **in the sibling's namespace**. A confused deputy walking
   straight through §9.1's file cover — and §9.5.8's rule names it, while §9.5.8's enumerated list
   missed it.

   All five parts below are in. What follows is why each is required, kept because the reasoning is
   what stops any one of them being dropped later as belt-and-braces: the vulnerability survives any
   four of the five.

   > **The anchor is reported to skein over the channel skein opened, never read from a path the box
   > can write.** skein spawns the launcher; the launcher asks its own tmux server for the server pid
   > and writes it to **stdout**; skein records it. The pidfile in the box's tree may remain for the
   > box's own use, and skein must never read it.

   Three consequences, each of which the channel alone does not give:

   **(a) Adoption must not read it either.** `start_box_inner` read the anchor *unconditionally* —
   including on the branch that keeps an already-live session, where **no launcher is spawned at
   all**. "The launcher reports it" never reached that path, so the confused deputy survived there.
   Adopting a session and trusting the box's file for its address is the one thing that must not
   happen.

   Resolved by the second of the two options: skein re-derives the anchor from something it owns —
   the placement record — and *checks* it. `adopt_anchor` refuses with a sentence naming the fix
   when it cannot, rather than falling back to the file.

   **(b) It must survive a skein restart — and `places/` is where it already lives.** Boxes outlive
   skein, so on reconnect the launcher is gone; the existing placement record exists for exactly this
   reason. §5's "namespace anchors are not on the volume" was **wrong**, and it was wrong by
   conflating two different restarts: a **sandbox** cycle invalidates an anchor, a **skein** restart
   does not. So `places/` is **declared state under the cover** (§9.5.2), and it carries a
   **sandbox-generation stamp** — a boot id — so that everything recorded before a sandbox cycle is
   discarded rather than re-entered.

   **(c) A bare pid is not an identity.** Pids recycle within a generation, so the record is
   **`(pid, starttime)`** and every use re-reads the start time and compares. A mismatch means *the
   box is gone* — never "enter this instead". Generation guards the sandbox cycle; start time guards
   recycling inside one.

   **(d) The check runs in the process that crosses.** A check anywhere earlier is a check with a
   gap after it, and a box that exits in the gap is entered as whatever took its number. So the
   crossing is a shell: read, compare, then `exec nsenter` — the caller's argv rides in as `"$@"`,
   so nothing between the two re-quotes anything. An address that cannot be proved builds no
   `nsenter` at all, rather than one behind a check.

   **And the report must come from a binary the box cannot shadow.** It was produced by an
   unqualified `tmux` inside a **login shell**, whose PATH includes `~/.local/bin` — which is shared
   read-write with every box (§9.2.1), so the anchor's integrity silently depended on R4. Resolved
   in the launcher's outer shell against a PATH of root-owned directories only, before any box
   namespace exists.

   **The fleet agent is handed the crossing, not the address.** It used to be sent `ns_pid` and build
   the hop itself, so that a host newer than the agent could not hand it a command *shape* it did not
   understand. Sound for shapes and wrong for checks: an agent predating (c) would ignore the fields
   carrying the proof and cross anyway. It now receives one script with its check in front, which an
   agent of any age runs correctly or not at all.

   **The upgrade path is a restart.** A record written before the stamp existed cannot be checked, so
   it is refused rather than trusted — a fleet where the guard is present and silently does nothing
   for every box nobody restarted is worse than one that says so.

   This had to be settled before R1 is built, because every other part of R1 is downstream of an
   address it trusts.

   **`tmux` is in that list because the `socket` Source is a crossing too**, and an earlier draft
   missed it: a box's tmux socket is `0700` owned by the box, and §2.3 is explicit that the cheapest
   signal reaches it *without* `nsenter`. So `has-session`, `attach`, `new-session` and `kill-server`
   all become `sudo -u`.

   **One more per-tick reader is uid-dependent, and it is not a crossing.** The disk sweep walks
   every box tree every 30s, and each box's private HOME is `0700`. Under the split that walk runs as
   skein over box-owned directories with errors suppressed, so it would **silently under-report**
   rather than fail — and the code's own comment records that this silence "was invisible for a long
   time because the row chip stays silent below 80%". Either the sweep runs per box as that box, or
   boxes report their own usage. It must not stay a suppressed-error walk.

   **And liveness moves off the socket.** Today the board's liveness sweep opens every box's
   `session.sock` each tick — which under the split would put the board on the crossing path. It does
   not need to: §6 defines liveness as *the tmux server is alive*, and the anchor **is** that server,
   so the level signal is a `/proc` read. Cheaper than the probe it replaces, and uid-independent.

   **The cgroup prologue moves to skein whole — and the launcher does not join at all.** Under
   `sudo -u` the launcher runs as the box's uid, so its `sudo` cgroup writes would need every box uid
   to hold root, which is the opposite of the point.

   An earlier draft proposed chowning `cgroup.procs` to the box uid so the launcher could still join
   itself. **That does not work**: cgroup-v2 delegation containment requires the writer to have write
   access to the *common ancestor's* `cgroup.procs` as well as the destination's, and the ancestor is
   root-owned. The observable result would be the launcher's existing `could-not-join-cgroup` path —
   every box silently unbounded. Chowning the ancestor instead would let any box move processes
   between box cgroups, which is worse than the problem.

   **Membership is inherited across `fork`, `exec` and setuid**, so skein writes the pid of the shell
   that is about to `exec sudo -u <box uid> <launcher>`, and the launcher, bwrap, tmux and the agent
   all inherit it. No chown, no delegation, no second policy.

   And the prologue moves **whole**: the fleet-scope work in it — the container cgroup and the fleet
   ceilings — loses root under `sudo -u` too, and the launcher's own comment says what that costs,
   naming the container cgroup as *"the one thing in the fleet nothing bounds"*. And `nsenter` keeps `--preserve-credentials` (§2.3) — without it `setgroups` fails.

   **Per-box uids are the stronger form and are *not* free.** They
   collide with two things this design keeps: the per-user socket directory that carries cross-box
   messaging (§9.2.2) is `0700` per uid, and the shared toolchains (§9.2.1) are owned by the single
   uid today. They also need a uid allocation record — **declared state on the volume, and §5 must
   list it** — a chown of every existing box tree at migration, and a decision about the uid a box
   sees *inside* its own namespace, which is 1000 today.

   **And they are gated on the credential path**, which is what makes them a redesign rather than an
   argument to `sudo -u`: the agent login is seeded by copying uid 1000's `0600` credentials into the
   box and flows *back* into that same canonical copy on refresh; the shared toolchains are
   uid-1000-owned and boxes install into them; and the cross-box session directory (§9.2.2, kept)
   lives in uid 1000's home. **Per-box logins (§9.6's second unbuilt defence) are a prerequisite of
   per-box uids**, not an independent improvement.

   ### What the split actually buys — and what it does not

   Honest accounting, because an earlier draft credited the uid split with things the **mount cover**
   (requirement 2) provides on its own:

   | threat | closed by |
   |---|---|
   | a box reads skein's credentials, token or state | **the cover** |
   | a box impersonates skein to the warden | **the cover** (a secret it cannot read) |
   | a box writes skein's declared state | **the cover** |
   | a box signals or kills skein | **the uid split** — declined, so open |
   | a box that defeats its mount namespace is skein's peer | **the uid split** — declined, so open |
   | a box reaches a GitHub repository it was not granted | **the direct route + the token** (SKEIN-548, closed for the git/gh path); §9.6 |

   The last row is in the table because leaving it out is what made the earlier drafts read as a
   claim, and it is now a real one for the tools a box uses. The sandbox routes HTTP through a
   credential-injecting proxy, so a request left on the proxy is answered as the account and `git`
   inherits it — so the launcher puts the GitHub hosts in `NO_PROXY` for every box (§9.6), moving
   git and gh onto a direct path where they present the box's own token and GitHub enforces it. What
   the cover and the split still do not contain is a process that deliberately routes back through
   the proxy or out to the host ssh-agent gateway; that is the substrate's egress policy (SKEIN-926),
   not this table. `docs/parity.md` reproduces both the proxy hole and the direct boundary.

   So the cover carries most of the value and is cheap; the split is defence in depth and costs a
   `sudo` hop per crossing plus a sudoers policy. **The cover is done and the split was declined**
   (above), so what remains exposed is a denial of service against the control plane — which a
   supervisor restarts — rather than a disclosure.

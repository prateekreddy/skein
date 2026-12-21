# The cockpit port is never free

**Decision.** The cockpit keeps its TCP port, which every box can reach, because a browser cannot
open a filesystem socket. Connecting is not authenticating: every request needs the bearer token,
which is a file no box can read. The port is never free for a box to take. A doorway process opens
the listening socket when the fleet is created, before any box exists, and hands the same socket to
every server it starts. Before a connection authenticates it waits on a doorstep, and when the
doorstep is full the oldest unauthenticated connection is dropped. The switch that turns the token
off is refused inside the fleet.

**Date.** August to October 2026 (SKEIN-77, SKEIN-105 and SKEIN-962). The owner decided against a
filesystem socket for the control API.

**Decided by.** The project owner, and the security review of the in-fleet rewrite's design.

**Why.** A box once reached the host cockpit at `host.docker.internal:7878` and got a 200 from a
route that granted git access. Every box shares the fleet's network namespace, so a box that binds
the cockpit port before skein does becomes the cockpit, and the browser hands it the token on the
first request.

**Rules out.**

- Re-binding the cockpit port in-fleet after the doorway has it.
- Publishing the host mapping to anything but the doorway, judged by the pid it stamps.
- A connection limit that refuses new arrivals when it is full.

**Enforced at.** `src/server-doorway.py`; `src/doorway.rs`; `src/knock.rs`;
`apiauth::off_switch_refused`; `fleet::door_holds_port`.

## History

Moved here from `docs/architecture.md` on 2026-12-15. It is §9.4 and requirement 3 of §9.5 as that
document had them at `1de8092f`. Section numbers in it are that document's numbers at that commit,
which `git show 1de8092f:docs/architecture.md` reads in full. Where the text and today's code
disagree, the code and the current `docs/architecture.md` are right.

#### 9.4 What moving skein inside costs — and the cockpit port, answered here

The single most important consequence of co-residence, stated where it arises rather than deferred:
**the cockpit's HTTP port is reachable from every box, and there is nothing to be done about that** —
one network namespace. This is not hypothetical. `apiauth.rs` documents the attack already happening
against *host-side* skein: a box reached `host.docker.internal:7878/api/fleet/git-grants` and got a
200, followed by a three-step defeat of the git gate. In-fleet, that host becomes `localhost`.

The answer is not to hide the port. It is that **connecting is not authenticating**: the bearer token
is a file under the volume's mount cover (§9.5.2, §9.5.3), owned by skein's uid (§9.5.1), so a box can
open the socket and get nothing. The mechanism already exists — it was built *because* of that
incident, and it fails closed when the token cannot be read.

That answers the box→skein direction and **only** that direction. Five things it does not cover, each of
which needs a requirement rather than an inference:

- **the auth-off switch.** `SKEIN_NO_API_AUTH` voids all of this, and the server already prints that
  anything reaching the port drives the fleet, boxes included. It exists for a fleet whose owner has
  some other boundary; **in-fleet there is no such boundary, so the switch is refused.**

  **Closed** (SKEIN-962). `apiauth::off_switch_refused` is what the cockpit branches on: set and
  refused, it serves nothing but the reason, on every path, rather than starting normally. "In-fleet"
  is read off one signal, `SKEIN_LISTEN_INHERITED_ONLY=1` (`src/doorway.rs:104`) — not
  `SKEIN_IN_FLEET`, dead since SKEIN-643 and present in this tree only as comments. `spawn` in
  `src/server-doorway.py:304` sets it on the server's environment at the `exec` that hands the
  listening descriptor down, and nothing else in the tree writes it. A box cannot forge it either
  way: an environment is written only by whoever execs the process, the cockpit is exec'd by the
  doorway inside the sandbox, and no box execs the cockpit — so there is nothing a box can set to
  make an honest cockpit refuse to start, and nothing it can unset to make a refusing one serve.
  Test: `the_auth_off_switch_is_refused_under_the_fleets_doorway_and_honoured_outside_it`
  (`tests/server/door.rs`).
- **the token has a second copy.** It is printed as `?t=…` on stdout at every start, and in-fleet
  stdout lands in a log, a tmux scrollback or a supervisor capture inside the sandbox. Covering the
  file does nothing for that.
- **port squatting, the reverse direction.** **Shared netns is the whole of it, and it is enough.**
  This used to be argued as "shared netns plus no-unpublish"; `sbx ports --help` takes `--unpublish`
  (§7.4), and the argument does not need it. Unpublish acts on the *host* end — it can withdraw a
  mapping aimed at the wrong thing. The squat happens at the *sandbox* end, inside the shared
  namespace, where a box binds the cockpit port before skein does and the mapping then points at the
  box. Nothing on the host side can un-bind that. So **a box that binds the cockpit port before
  skein starts becomes the cockpit**, and the browser hands it the token on the first request. A distinct uid stops SO_REUSEPORT theft
  from a live listener; it does not stop an empty port at sandbox start.

  **The sharpest of the five**, because §9.5 R3 decided to keep the TCP port: the filesystem socket
  would have closed it as a side effect, and nothing else here does. The answer is that the port is
  never free — opened once before any box exists and inherited across restarts, rather than re-bound
  by whoever gets there first.

  **Closed, in-fleet** (SKEIN-77 and SKEIN-105). skein-server takes a listening socket it was handed
  over the `LISTEN_FDS`/`LISTEN_PID` convention and serves on it, and refuses a descriptor that
  cannot be a door — not a socket, or the wrong end of a connection — rather than entering an accept
  loop that fails forever and cannot tell that from `EMFILE` (`src/doorway.rs`).
  `SKEIN_LISTEN_INHERITED_ONLY=1` makes a *missing* descriptor a startup failure instead of a bind,
  because the two deployments want opposite answers there and the difference has to be said:
  host-driven, nobody upstream can open a socket and binding is the only way to start; in-fleet, a
  missing one means the start sequence did not do its job, and binding anyway runs this race from
  the one process that was meant to close it.

  The other end is `src/server-doorway.py`, and **where it runs is the whole point**: `ensure_fleet`
  opens it at fleet *create*, before the launcher every box needs is installed, so there is no
  interval in which a box and a free cockpit port coexist. It then holds the listener for as long as
  it lives — with no server behind it until one is installed — and hands the same descriptor to
  every skein-server it starts.

  Four things keep the port from ever being free again, and each was a way it became free:

  * a **server** restart is a fork behind a socket the doorway never let go of;
  * a **doorway** restart is an `exec` (`SIGUSR1`) that carries descriptor 3 across, so
    an upgrade replaces the server on a live fleet with the listener never closed — it used to stop and
    start, which is this race run by the process that exists to close it;
  * a doorway that is **killed** takes its server with it (`PR_SET_PDEATHSIG`) — otherwise the
    orphan holds the inherited listener and nothing can ever re-bind — and its supervisor re-runs it
    at once rather than after a fixed delay, measured at ~20ms against the 2s that was there;
  * and the host mapping is **published only to the doorway**, judged by the pid it stamps rather
    than by a TCP connect, because a squatter accepts a connect exactly as the doorway does. (That
    the mapping could be withdrawn afterwards with `sbx ports --unpublish` is no help: by then the
    browser has already been handed the token.)

  What is left is stated rather than claimed away: a *first* start into a sandbox that already has
  something on the port refuses and names the squat instead of publishing to it, which is a fleet
  that will not serve rather than a fleet served by a box. Host-driven skein still binds on the
  host, where there is no shared namespace and no mapping to inherit.
- **pre-auth connection exhaustion.** ~~The gate runs after accept, and §10.1's cap is post-auth~~ —
  **closed at the accept loop, where it is the only place it could be closed**: `src/knock.rs`, the
  doorstep, is what a connection is between `accept` and saying who it is. A limit that *refused*
  when full would have converted exhaustion into denial and called it a fix — the flooder still
  decides who gets in, because the honest client arrives to a full room — so an arrival is always
  admitted and the **oldest connection that still has not authenticated** leaves instead. The
  asymmetry is the mechanism: proving takes one request and removes you from the doorstep, so a
  flood displaces itself and never the client that is about to authenticate. A grace deadline is the
  other half, and the cheaper one: a socket that has not presented a credential in ten seconds is
  not a cockpit, so a held slot costs a reconnection rather than nothing.

  **What is not closed, and why it cannot be here.** The usual answer is a per-source allowance, and
  skein has none to give: in-fleet every box shares skein's network namespace, so a box's peer
  address *is* skein's own and there is nothing to key on. That is answerable only after requirement
  1 below — a connection attributable to a uid — and until then a flooder and the cockpit are
  indistinguishable at the moment a connection arrives. Two consequences follow and are written down
  rather than left to be discovered: a fast enough flood can make an honest client's *handshake*
  race for a place (bounded, because the honest one wins it in the time of one request and the
  flooder never leaves the doorstep by proving); and the deadline is a wall clock, not a price, so
  it bounds how long a slot is held and not how many are attempted.
- **box-authored content rendered inside the authenticated cockpit.** The file viewer parses markdown
  from a box's tree into the page. Raw HTML is escaped, but the link renderer is not overridden, so a
  `javascript:` href survives — and one click in a rendered README is same-origin script with the
  cookie attached. The code still justifies its choice by "the unauthenticated cockpit API", an
  assumption the bearer token retired. **Sanitising box-authored content is part of the boundary**,
  not a rendering detail.

Relative to host-side skein, co-residence gives a box: the ability to signal or kill skein on a
kernel without Landlock signal scoping (shared PID namespace, same uid; the per-box user namespace
does not stop it, SKEIN-964; a Landlock domain per session and per crossing does, where the kernel
has one, SKEIN-1898; the threat model's row on signals); network reach to skein's own API; reach to the warden over the gateway,
indistinguishable from skein by address or uid; and credentials inside the blast radius.

3. ~~**skein's control API is a filesystem socket under that cover, owned by skein's uid, never a TCP
   port**~~ — **decided against, by the owner, and it is a product decision rather than a security
   one being lost.** The cockpit is a browser page and a browser cannot open a filesystem socket, so
   this requirement was never a transport swap: it decided how a person reaches their own board.
   Every way of keeping a URL that works costs something the owner was not willing to spend — a
   proxy in front of it (the warden growing a second job, and the browser then depending on the
   warden being up), or a tunnel before the first page load (`ssh -L`, `tailscale serve`), which
   makes the first thing a new user does a configuration exercise on the one surface §11.6 says must
   not be one.

   **So the port stays, and what that leaves open is written here rather than left looking closed.**
   The cockpit's auth token remains a file under the cover, owned by skein's uid — skein mints it,
   so it cannot be root-owned. (An earlier draft said *root-owned*; skein is not root — R1.) Boxes
   may still *connect* — shared netns makes that unavoidable — and cannot authenticate.

   Three residual exposures, and the third is the one the socket would have closed outright:

   - **Reachability of the whole HTTP surface.** Every box can open the port and speak HTTP to it. A
     future bug anywhere in that stack — the router, the parser, a handler reached before the gate —
     is reachable from every box, where a covered socket would have made it unreachable. This is
     defence in depth, and the decision spends it deliberately.
   - **The cost of connecting.** Bounded, not zero: `src/knock.rs` evicts the oldest connection that
     has not authenticated and closes it after ten seconds, so a flood displaces itself rather than
     the cockpit. `/api/machine/doorstep` is where a person sees it happening.
   - **Port squatting, which the token does not answer.** Shared netns alone (§7.4, §9.4) means a
     box that binds the cockpit port *before* skein does becomes the cockpit, and the browser hands
     it the token on the first request. `sbx ports --unpublish` does not reach it: it withdraws the
     host end of a mapping, and the bind that was stolen is at the sandbox end. **A covered socket would have closed this**,
     because a box cannot create a socket at a path it cannot see. Keeping the port keeps it, and
     the answer has to be that the port is never free for a box to take — the listening socket is
     opened once, before any box exists, and inherited across restarts rather than re-bound. That
     is 4c's work, where there is a fleet start to hang it on, and it is not a reason to hold 4c up.

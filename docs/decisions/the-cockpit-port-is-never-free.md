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

**The design text behind this record** is in `git show 1de8092f:docs/architecture.md`.

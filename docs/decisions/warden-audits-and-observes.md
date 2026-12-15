# The warden audits and observes, and keeps a tunnel open

**Decision.** The host warden (`warden/`) audits and observes. It records what skein reports and
lists the host's sandboxes. It does one thing besides that, and only while the owner's answer on
SKEIN-1515 is pending: it keeps an SSH tunnel to another of the person's machines open, after a
person approves it at the warden's terminal, and ends it when that machine is forgotten.

`sbx` is the one sandbox backend. Every other host act is one command that skein shows the person:
creating the fleet, destroying it, resizing it, and publishing the cockpit's port, which the create
line already does with `-p 7878:7878`. skein does not take anybody's word that the act happened. It
detects that it happened by looking: the fleet answering, the sizes it measures, the tunnel
answering through its pinned certificate.

**Date.** 2026-12-15. This supersedes [warden-or-prompt.md](warden-or-prompt.md).

**Decided by.** The project owner. At checkpoint 6.10 ("Warden: audit and observe only, unless you
want a second backend") the answer was "`sbx` is the sandbox backend". Keeping the tunnel was the
coordinator's call, pending the owner's answer: a hand-run tunnel is not reopened when it drops.

**Why.** The warden's doers had no caller left that needed them. Create, destroy and resize had
already become lines for the person (SKEIN-1811, SKEIN-1826). Publishing was asked at each server
start of a warden that might be there, and covered a mapping the create line already makes. Keeping
them cost about 5,000 lines: an outcome store for at-most-once, compiled-out capabilities, a
flooding doorway, and their tests (SKEIN-1497). That is a second way to do each act, and it is
tested less than the line the person runs.

**Rules out.**

- A warden endpoint that creates, destroys, resizes or publishes. `/v1/create`, `/v1/destroy`,
  `/v1/publish` and `/v1/unpublish` answer 404 (`warden/src/serve.rs:157`).
- Taking a reply as proof that something happened. An act is done when skein sees it done. A
  tunnel the warden says it ended is ended only when nothing answers through it
  (`src/machine/tunnel.rs:363`).
- A setting or a first-run question that picks the warden or the prompt. Which route a tunnel takes
  is detected (`src/warden_client.rs:838`).
- A prompt that only says what to type. Every prompt carries the command, why skein wants it, and
  what happens if the person declines (`src/warden_client.rs:808`).

**Enforced at.**

- `src/warden_client.rs:1145`: the fleet's create and destroy are shown to the person, and are never
  sent to the warden.
- `src/warden_client.rs:1333`: every prompt carries all three parts.
- `src/machine/tunnel.rs:608`: a forgotten machine's tunnel counts as ended only once nothing
  answers through it, and the person's line carries the near end the page watches.
- `tests/warden_roundtrip.rs`: the real warden binary records, lists, and answers 404 for the
  removed endpoints.
- `src/fleet/create.rs:127`: `fleet_lifecycle_refusal`, the host lines a resize hands over.

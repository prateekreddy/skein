# The warden is a separate host service

**Decision.** Creating and destroying the fleet cannot be done from inside it, because both end the
skein that would do them. So those acts, and the few other acts that need the host, belong to the
warden: a separate binary on the host, sharing no code with skein. It asks the person at its own
terminal, and they approve by typing the operation id. It answers a repeated operation id from its
record while the host is still as that run left it. Each doer is a Cargo feature that a build can
leave out, and the audit sink and fleet observation are always built. It listens on loopback and on
the host's own address on each Docker bridge, never on `0.0.0.0`, and checks a shared secret before
it routes anything. Whether a warden runs at all is optional.

**Date.** Designed in August 2026. The listening address was decided by the owner when skein moved
into the fleet, and the record check before a replay came with SKEIN-1493 in November 2026.

**Decided by.** The design of the in-fleet rewrite, and the project owner.

**Superseded in part** by [warden-audits-and-observes.md](warden-audits-and-observes.md)
(SKEIN-1515): the warden no longer creates or destroys the fleet, and every such act is a command
the person runs. That it is a separate program, its own approval, its listening address and its
secret stand. `docs/architecture.md` says what the code does at any moment.

**Why.** An approval rendered by the cockpit is an approval a compromised skein can forge, so the
warden renders its own. A timeout on a destroy means "did it happen or not?", so the warden keeps a
durable outcome per operation id. A second resize of a fleet was once told "destroyed" from a stale
record with nothing run, which is why a record is checked against the host before it answers. The
first reasoning about the listening address was wrong on Docker Desktop, and was corrected by
measurement.

**Rules out.**

- An `approved` field on the wire. The request struct refuses unknown fields.
- skein falling back to `sbx` itself when the warden refuses or is absent.
- A warden that depends on the `skein` crate.

**Enforced at.** `warden/src/approval.rs`, `warden/src/serve.rs` (`bind`), `warden/src/secret.rs`,
`warden_client::operation_id`, and the separate-crate check in `tools/module-check.py`. The outcome record, the compiled-out
capabilities and the flooding doorway were enforced in their own warden modules until SKEIN-1515
cut the doers they served ([warden-audits-and-observes.md](warden-audits-and-observes.md)).

**The design text behind this record** is in `git show 1de8092f:docs/architecture.md`.

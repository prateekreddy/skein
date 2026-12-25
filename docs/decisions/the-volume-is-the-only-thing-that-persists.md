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

**The design text behind this record** is in `git show 1de8092f:docs/architecture.md`.

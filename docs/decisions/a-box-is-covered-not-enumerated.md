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
- Showing a box a socket it cannot reach, or the reverse: the session registry and the `cc-socks`
  directory are bound together or not at all, so a box is never discoverable where it cannot be
  messaged.

**Enforced at.** `src/box-session.sh`, the launcher; `fleet::fleet_mounts`, and `mount_manifest` in
`src/fleet/start.rs`; `fleet::launcher_revision`; and the real-bwrap tests in
`tests/isolation_bwrap/`. `docs/threat-model.md` is the current table of what a box can reach.

**The design text behind this record** is in `git show 1de8092f:docs/architecture.md`.

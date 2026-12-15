# An agent's build directory lives inside its own worktree

**Decision.** An agent that builds sets `CARGO_TARGET_DIR` inside its own worktree, and never to a
shared path such as the fleet root's `.skein` directory.

**Date.** 2026-09-09, when the build directories were found.

**Decided by.** Settled by the incident below.

**Why.** The fleet reached 88% of its disk, and 19.2 GB of it was build directories under the fleet
root's `.skein`, four days old, from agent lanes whose briefs put their build output there. Nothing
in skein makes those directories and nothing removes them: it was a convention with no owner
(`src/fleet/disk.rs:272-285`). A worktree already has the lifetime a build directory needs — it goes
when the worktree goes — and the leak happened because the convention put the cache outside the one
directory that had it. Only the privileged workshop box can write there at all, so this is an
orchestration problem, not a skein defect, and it is invisible from the boxes that might notice.

The first report of it was also wrong, in a way worth keeping: it inferred "the box is gone" from a
directory's name and printed the inference under a heading that read as a measurement, and three
tracker items were built on it before it was disproved.

**Amended 2026-12-10, by the owner.** Lanes working under one coordinator share that coordinator's
own build directory, the `.target` of its checkout, instead of one each. Six lanes each compiling
the same dependencies held about 15 GB of a 25 GB allowance, and lanes kept stopping for disk. The
reason above still holds and is why the shared directory is this one: it is inside a checkout, so it
has an owner and a lifetime, and the coordinator prunes it after every task. What stays ruled out is
a build directory nothing owns. Lanes share its debug setting too,
`CARGO_PROFILE_DEV_DEBUG=line-tables-only`, because a lane that leaves it out builds a second copy
of everything in the same folder.

**Rules out.**

- A build directory under a shared path that no checkout owns.
- Reporting an inference from a naming convention as a measurement.

**Enforced at.** skein reports what it did not make: `src/fleet/disk.rs:270-293` names every entry
under the fleet root's `.skein` that is neither skein's own nor any box's, and deletes nothing. What
puts a build directory in the right place is the lane brief, which `skein_lane` writes with the
`.target` of the checkout the lane was made from (`tests/plugin_lanes.rs`).

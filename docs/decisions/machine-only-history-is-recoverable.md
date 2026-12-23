# A machine-only repo's history is recoverable, not protected

**Decision.** A repo that lives only on this machine keeps its history recoverable. skein does not
try to stop a box from rewriting or deleting a branch in its master copy. Its mirror is fetched from
the master copy without `--prune` and without a forced refspec, so when the master copy moves a
branch backwards the mirror keeps the old tip. A branch moves backwards when it is rewritten, so its
new tip does not contain the mirror's, or when it is deleted. skein records each such branch and says
so on the repo's page. The page gives the command that puts the old tip back in the master copy,
and a control that accepts the new history instead. A branch that only moves forward is fetched as
before.

**Date.** 2026-12-13.

**Decided by.** The project owner, on SKEIN-1695 (option 2).

**Why.** The master copy is bound read-write into the repo's boxes, because it is where they push.
`receive.denyNonFastForwards` and `receive.denyDeletes` in its `config` refuse a forced push made by
mistake (SKEIN-1674), and a box cannot change that file. But the rest of the master copy is still the
box's to write. A box that sets out to can name its own `--receive-pack`, or write `refs/` and
`packed-refs` by hand, and rewrite or delete a branch anyway (`src/repos/local.rs:86`). Before this,
the mirror then followed: it was fetched with `--prune` and `+refs/heads/*:refs/heads/*`, so the old
tip left the mirror too, and `gc --auto` after the fetch counted down on its objects. The only copy
of a branch could be lost with nothing said.

Two options were put to the owner:

1. **Prevent it.** Mount the master copy read-only in the box, and receive its pushes outside the
   box, in a `receive-pack` skein runs. This is the only real wall. It was **declined for now**: it
   needs a new path for every push, out of the box and into skein, and that path does not exist
   today. It is also more structure around a box than
   [repos-are-the-trust-boundary.md](repos-are-the-trust-boundary.md) asks for. That record treats a
   box as accident-prone, not hostile, and a box that writes `refs/` by hand is not having an
   accident.
2. **Make it recoverable.** Keep the old tip in the mirror, which no box can write, and tell the
   person. This costs one fetch's refspecs and a notice. The owner chose it.

**How it works.**

- `fetch_mirror` hands a machine-only repo to `fetch_machine_only` (`src/repos/mirror.rs:276`). That
  fetches with `refs/heads/*:refs/heads/*` and `refs/tags/*:refs/tags/*`, no `+`, and `--no-prune`
  (`src/repos/backwards.rs:155`). git refuses each ref that would not fast-forward, and the mirror
  keeps its old tip.
- After the fetch, every branch the mirror has is compared with the master copy's. A branch the
  master copy no longer has, or whose tip there does not contain the mirror's, is written to
  `~/.skein/repos/<id>/moved-back.json`. That file sits beside the mirror, not in the master copy.
  The record is rebuilt from the refs on every fetch. So a branch put back in the master copy
  leaves it at the next fetch, with no step to clear it.
- The command to put a tip back (`src/repos/backwards.rs:59`) pushes it from the mirror into the
  master copy. It runs on the fleet. It lifts `receive.denyNonFastForwards` for that one push, since
  putting back a rewritten branch is itself a rewrite. A push to a
  path runs `receive-pack` in the master copy, which is the boxes' to write, so that half runs with
  no hook and with nothing but the master copy in reach (`src/repos/backwards.rs:65`,
  `boxgit::far_side`).
- Accepting the new history (`src/repos/backwards.rs:233`) moves the mirror's branch to the master
  copy's tip, or drops it for a deleted branch, and fetches again. It accepts only the tip the page
  showed. If the master copy has moved on since, nothing is changed and the page reads the record
  again.
- A tag the master copy moves or deletes is kept in the mirror the same way, but is not reported.

**Rules out.**

- Fetching a machine-only repo's mirror with `--prune`, or with a `+` refspec.
- Clearing the notice by any route but the two the page offers: the old tip put back, which the next
  fetch sees, or the new history accepted.
- Running git in the master copy with its own hooks, including in a command skein shows the person.

**Enforced at.** `src/repos/backwards.rs:362`: a rewritten branch and a deleted one are kept and
recorded, and a fast-forward still moves. `src/repos/backwards.rs:502`: the command shown puts the
old tip back without running a hook the box planted, and accepting moves the mirror and clears the
record. `tests/ui/next-repo.mjs` drives the notice, Check again and Accept against a real server.

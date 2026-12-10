# A file a project keeps out of git goes in `~/shared`

**Decision.** skein puts no gitignored file into a box's checkout. A file a project keeps out of
git (a `.env`, local config, a `CLAUDE.md` it does not track) goes in the repo's `~/shared`, where
every box of the repo sees it, and the agent copies or links it into its own checkout. The store's
`shared-paths.txt` and `shared-rw/` are not read and a new store is not given them.

The guide's line on what must not go in `~/shared` means the agent's own logins and skein's tokens.
It does not mean a project's own files, secrets included: those are the repo's, and `~/shared` is
seen only by the repo's boxes.

**Date.** 2026-12-09, removed in code on 2026-12-10.

**Decided by.** The project owner, in the product review (area I, item I4), on SKEIN-1619.

**Why.** `shared-paths.txt` was a hand-edited file in the store with no place in the cockpit, from
the time a box was a clone of a checkout on the person's machine. No code wrote it. Each line named
a gitignored file, the box's bootstrap linked it into the checkout out of the store's `shared-rw/`,
and since SKEIN-1330 the launcher bound it there instead so Claude Code could edit it. Every box of
a repo can write the store, so a line was one box's say over where a file landed in another's
checkout, and that took a shape rule in two scripts (SKEIN-1256), a containment check, a rule for
tracked links, and four tests to hold. `~/shared` already carries files between a repo's boxes with
none of that, and an agent can copy a file.

On the day it was removed one repo on the owner's fleet had a list with entries, six files, all
with copies in its `shared-rw/`. They are listed for the owner in a comment on SKEIN-1619; those
files stop appearing in that repo's checkouts at each box's next start, and the copies stay in the
store.

**Rules out.**

- Reading a list from the store, or anywhere a box can write, that decides what is put into a
  checkout.
- Binding or linking a file into a checkout at a box's start.
- Deleting `shared-paths.txt` or `shared-rw/` from a store that has them: they are the person's
  files.

**Enforced at.**

- The launcher: test `a_shared_paths_list_left_in_a_store_binds_nothing_into_the_checkout`
  (`tests/fleet_launch/swapped.rs`), which runs the whole launcher against a store that holds a
  list and a copy.
- The bootstrap and `kit::ensure_store`: test
  `a_shared_paths_list_left_in_a_store_puts_nothing_in_the_checkout` (`src/kit.rs`).
- The guide's wording: `src/plugin/guide/box-guide.md`, "Shared folders".

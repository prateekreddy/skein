# No backwards compatibility, as long as what exists can be moved forward

**Decision.** skein keeps no old formats, fallbacks or legacy paths for their own sake. A change may
drop an old record shape, an old field name, an old route or an older engine's payload outright,
provided the boxes and repos that exist today are carried over to the new version: by a one-time
migration skein runs itself, or, where that cannot be done automatically, by one plain line telling
the owner what to do for that repo or box.

**Date.** 2026-12-11.

**Decided by.** The project owner.

**Why.** Compatibility code is read by every contributor and run on every start, and protects only
the moment of an upgrade. The owner runs every skein there is, so the set of things an upgrade must
carry is known and small: the current boxes and repos. Carrying those once is cheaper than keeping
a second path alive for each. The first applications were the same day: SSH dropped entirely, with
GitHub SSH sources rewritten to https at start (SKEIN-1671), and the status probe reading only the
engine's `error` field rather than also an older `error_type`.

**Rules out.**

- Keeping a fallback for an older format "in case": a reader of an old shape stays only as long as
  the migration that rewrites it needs it.
- Dropping a format without a way across: a change that would strand an existing box or repo needs
  its migration, or its one line to the owner, in the same change.

**Enforced at.** Nothing mechanical; each change that drops a format carries its migration and a
test from a record in the old shape.

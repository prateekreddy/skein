# A fleet runs in one of three ways, and sbx stays one of them

**Decision.** A fleet runs in an sbx sandbox, in skein's own VM, or in an Incus container, and all
three are supported. sbx is not retired now that skein has a VM of its own, and the warden stays with
it. What differs between them is one record each, `place::Way` in `src/place/way.rs`, and no other
code asks which one it is in.

**Date.** 2026-12-25 (SKEIN-2089).

**Decided by.** The project owner.

**What each is for.**

- *skein's own VM* (`place::OWN_VM`, run by `skein-fleet`): a computer with a hypervisor, and
  nothing of Docker's needed on it. Its size changes in place, and it starts with the computer on
  Linux and at login on a Mac.
- *An sbx sandbox* (`place::SBX`, the README's "Getting started"): a computer that already has
  Docker Sandboxes, with no program of skein's on the host. Its size is fixed when it is made.
- *An Incus container* (`place::INCUS`, the README's "Linux without virtualisation"): a Linux
  server with no hypervisor, such as a rented VM. It shares the host's kernel, which is a weaker
  wall than a VM's, and `skein doctor` says so.

**Why.**

- skein asked "is this Incus?" and took everything else for sbx, so its own VM was told to destroy
  itself with `sbx rm` for a size `skein-fleet resize` changes in place (SKEIN-2079). A question with
  two answers was asked about three things, wherever a command was given.
- Each way suits a computer the others do not, and a fleet can move from sbx to the VM and back with
  `skein-fleet migrate`, so keeping sbx closes nothing off.

**A fourth way** is one more record in `place::WAYS`. The compiler asks for each of its facts, and
these are what it does not ask for:

- a mark in the machine that tells it from the others, and the same mark in `testutil::mark_way`;
- the same way in `bootstrap.sh` ("how this fleet runs": the size it refuses, and the steps an
  install ends with) and in `src/server-doorway.py` (the address it listens on, and the command on
  the page of a stopped cockpit, with what it ends). They run before skein is built or while it is down, so they
  cannot read the record, and tests that go through `place::WAYS` fail until they know it;
- something on the host that makes the machine, mounts `~/.skein` in it and publishes
  127.0.0.1:7878, with its install in the README. When it is made again by one command, that command:
  `fleet::create_line` writes sbx's;
- a CI job that starts one, and a move to and from it if it should have one: `skein-fleet migrate`
  moves only between sbx and the VM.

**Rules out.**

- Code outside `src/place/way.rs` that compares `Way::key`, or reads a machine's marks.
- A sentence that names one way's command where another can be running.
- Removing sbx, or the warden's part in it, as a clean-up.

**Enforced at.**

- `src/place/way.rs`: `each_way_is_known_by_its_own_marks` and
  `every_command_of_a_way_runs_that_ways_own_program`, which run each fact of all three.
- `an_update_after_a_resize_in_place_goes_on_and_records_the_new_size` (`src/fleet/install.rs`) for
  `bootstrap.sh`, and `a_stopped_cockpits_page_gives_the_command_of_the_way_the_fleet_runs`
  (`src/fleet/server.rs`) for the doorway.
- Nothing fails on new code that compares `Way::key`; that is left to review.

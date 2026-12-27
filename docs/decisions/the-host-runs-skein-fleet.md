# The host runs `skein-fleet`, installed by one readable curl line

**Decision.** skein has a program on the host: `skein-fleet`, a POSIX shell script, with
`skein-krun` and `skein-vmmjail` beside it. It is installed by
`curl -fsSL <release>/install.sh | sh`, and it does seven things, each a command the person can run
or do by hand: `create`, `start`, `stop`, `resize`, `update`, `rollback` and `uninstall`. Every
command it runs is printed, prefixed with `+`, before it runs. On Linux the fleet is a systemd user
service, which starts with the computer and goes on after a logout; on macOS a launch agent that
starts at login and ends at logout, with `skein-krun` signed ad hoc and only the
`com.apple.security.hypervisor` entitlement. skein itself is not on the host: the VM's first boot
builds it with `bootstrap.sh`, as the sandbox's did. This reverses the part of
[install-is-one-sandbox-command.md](install-is-one-sandbox-command.md) that says "no skein binary or
service on the host", for the libkrun fleet; the sbx install keeps that record, and sbx stays
([a-fleet-runs-in-one-of-three-ways.md](a-fleet-runs-in-one-of-three-ways.md)).

**Date.** 2026-12-21 (SKEIN-2000).

**Decided by.** The project owner, 2026-12-21: "Host launcher: yes, but no notarized app", in the
answers to the VM's design, which he keeps outside this repository.

**Why.**

- *A VM needs a launcher.* skein owning its VM (SKEIN-1993) means something on the host starts it:
  sbx was that program, and `skein-krun` replaces it. The record it reverses held because sbx was
  already on the host; with sbx gone, "nothing of skein's on the host" would mean no fleet.
- *Readable, and runnable by hand.* The owner's condition was that the person can see and trust what
  happens. A shell script that prints each command is that, and a person who would rather not run it
  can run its printed lines instead. No notarized app and no Apple account: a file curl fetched has
  no quarantine attribute, so Gatekeeper does not check it, and Hypervisor.framework needs one
  entitlement, which an ad hoc signature carries.
- *Undone exactly.* What the install does outside its own directories it writes down, one line
  each, in `~/.local/share/skein-fleet/installed` (root's files, AppArmor profiles, a package it
  installed, directories it made), and `uninstall` takes away those and nothing else, so a directory
  or a package that was there before stays.
- *The open defaults are one line each*, at the head of `skein-fleet` and in the settings file the
  install writes: 2 vCPUs, 4 GiB, 64 GiB a volume, and on Ubuntu installing
  passt with skein's AppArmor profile (krunboot/apparmor/skein-passt says why Ubuntu's own profile
  is not used). A different answer is a change to one line.

- *The fleet goes on without the person* (SKEIN-2078). Boxes work for hours, often on a machine
  nobody is logged in to, and a user service ends with the person's last session. So the install
  turns on systemd's lingering for them, with `sudo loginctl enable-linger` printed like every other
  command, and the uninstall turns it off if the install turned it on. Where that is refused, the
  install says that the fleet stops at a logout and gives the command. A launch agent has no such
  setting, so on a Mac the install says that the fleet stops at a logout.

- *A stop is the guest's to finish* (SKEIN-2078). When a user manager stops, systemd stops its units
  at once unless one is ordered after another, so a VM in a scope of its own was killed while the
  service's `ExecStop` was still asking its guest to power off. The VM is in the service's own cgroup
  instead (`Delegate=yes`, `skein-krun up --delegated`), which systemd ends after `ExecStop`, and which
  leaves no VM behind when the service dies. Debian's and Ubuntu's systemd also kill a whole user
  manager 5 s into its stop (`user@.service.d/timeout.conf`), so the install gives this person's
  manager 120 s, in a drop-in of its own.

- *A release has its name only once it is whole* (SKEIN-2078). It is unpacked beside the others and
  renamed. An update has the new release write the service it is run by, and keeps two releases: the
  one in use and the one `rollback` goes back to.

- *A move from sbx is one command, and moves only the boxes* (SKEIN-2021). `skein-fleet migrate`
  runs `skein migrate send --stop` inside the sbx sandbox (its boxes stop once idle and their
  starts are held), copies the backup out of the sandbox into `~/.skein/.skein-move`, stops the
  sandbox, and starts the VM, whose boot restores the boxes onto its `skein-boxes` volume, each in a project quota
  of its own, takes the volume over with `skein fleet-owner claim`, and then opens the door
  (`image/mkosi.extra/usr/lib/skein/skein-cockpit`). The volume is the one both fleets mount, so
  skein's settings, repos, stores, rules, reports, conversations, logins and GitHub tokens never
  move: they stay where the broker and everything else already find them, and a credential is
  never copied, printed or put in a backup. The sandbox's disk is left as it was, the way back; the
  cutover's message gives the command that removes it, and does not run it. This is the
  same-machine move `tests/migrate_fleetmove.rs` names, driven from the host. `skein-fleet
  migrate` says all of this, and how to go back, before it stops anything. The VM can write that
  folder, so the host opens nothing in it by name: `skein-krun handoff` does each read and write and
  follows no link (`krunboot/src/handoff.rs`).

- *An sbx fleet and the VM take turns on 127.0.0.1:7878* (SKEIN-2079). Both publish the cockpit
  there, so a VM started beside a running sandbox gets no network and does not start, while the
  sandbox's cockpit answers in its place. So `create` and `start`, and the install with them, start
  nothing while something else has the port, and say what has it and what to run. An install beside
  an sbx fleet therefore ends with the VM installed and not started, and names `skein-fleet migrate`,
  which stops the sandbox once the backup is out of it. `migrate` never runs a command in a stopped
  sandbox while the VM runs, because that starts the sandbox. Only the sandbox named in the move is
  ever stopped.

- *The way back is the same move the other way* (SKEIN-2021). `skein-fleet migrate --back`
  restarts the VM, whose boot runs `skein migrate send --stop` before the door opens and puts the
  backup at `~/.skein/.skein-move/back.bundle`; then it stops the VM and runs `skein migrate
  receive --here` and `skein fleet-owner claim` inside the sandbox. Every box comes back as the VM
  had it, so none returns to its old copy: the sandbox's copies from before the move are set aside
  whole under its `/boxes/.skein/set-aside`, never deleted, and the receive refuses a volume the
  sandbox's skein could not read before it changes anything. The volume has one owner throughout,
  the VM until that claim and the sandbox after it, and the claim checks that the VM stopped its
  boxes for this very backup. A kill once the VM has restarted leaves `.skein-move/back.request`, and
  the rerun finishes from where it stopped: while the VM is still writing the backup, it waits for that
  one (SKEIN-2162). The request goes before the sandbox's last start, and a rerun
  after that gives the line that starts it. The sandbox is then started detached, which is how it stays up
  and gets its cockpit back. The VM's service is disabled, so it does not boot at the
  next login, and a later `skein-fleet migrate` enables it again. Nothing deletes the set-aside
  copies by itself: the closing lines say how much space they take and that they still hold the
  boxes' own logins, which a move never carries, so a person knows why to delete them.

- *A move that was cut short goes on from its backup, for as long as that is the last word*
  (SKEIN-2154). The fleet that wrote it names it in `~/.skein/moving-out.json` and starts no box
  while that is there, so a backup named there holds all the work, and `skein-fleet migrate`, or
  `--back`, run again uses it. Where the move was called off, which is that file deleted, boxes may
  have run, and another is written. At every step the fleet the volume names has every box whole:
  the one it comes from until the claim, the other after it. A receive on the shared volume that
  finds an earlier move's boxes in its way, half placed or gone back from, sets them aside as the
  move back does (`src/volume/receive.rs`).

- *A release runs only in its own jail* (SKEIN-2154). An update puts the new release's jail and
  AppArmor profiles in place before it changes the link, and a computer that restarts between the
  two would start the old release in them. So a start after an update or a rollback that was cut
  short compares them, and where they are not the release's it starts nothing and gives the two
  commands that mend it.

**Rules out.**

- A host program that does something it does not print, or an action with no command a person can
  run instead.
- An install step without its reversal in `uninstall`, and an uninstall that removes what the
  install did not make.
- A setting written in more than one place.

**Enforced at.**

- `.github/workflows/install.yml`, job `linux`: a fresh ubuntu-24.04 runner goes from the curl line
  (a release built from the commit and served on 127.0.0.1) to the cockpit answering on
  127.0.0.1:7878, through a resize, a stop of the person's whole user manager, a stop during a boot
  and the loss of passt, then `uninstall --delete-data`, and `krunboot/ci/leftovers.py`
  fails on any file, link, unit, AppArmor profile or package left behind or taken away.
- `.github/workflows/install.yml`, job `migrate`: a fixture sbx fleet on a fresh runner, holding
  127.0.0.1:7878 while it runs (`krunboot/ci/sbx-stub`), which the install must not start a VM
  beside, moved by `skein-fleet migrate`; `krunboot/ci/sbxmove.py` fails unless each class arrived (the box read
  off the VM's disk image, with its project quota), no credential travelled or is readable by
  others, and the sbx fleet's root is byte for byte as it was; then, after work on the VM and a
  `skein-fleet migrate --back` killed half way and run again, fails unless the sandbox owns the
  volume, the VM's file, rule, memory and login are back, and the old copy is set aside whole.
- `.github/workflows/install.yml`, job `documents`: on a fresh runner, the commands README.md and
  docs/operating.md give for the VM, read out of them by `krunboot/ci/docs.py` and run in their order,
  from the install to `uninstall --delete-data`.
- `krunboot/tests/skein_fleet.rs`, against stand-ins: who has the port, in each order of starts; and
  every command cut short before and after each of its steps, and run again.
- `.github/workflows/fleet-macos.yml`, job `macos`: `skein-fleet sign` gives `skein-krun` exactly
  the one entitlement. The macOS install itself is not run anywhere yet: hosted Mac runners have no
  nested virtualisation, so it waits for the Mac trial.

# Agent CLIs and Rust toolchains are known versions, Claude Code rolled out above a floor, a toolchain by the owner, and applied when idle

**Decision.** Every agent CLI (claude-code, codex) and every Rust toolchain a box runs is a version
skein fetched into the fleet depot, checked and published read-only, and never changed afterwards.
skein fetches and tests each new CLI version on its own, and rolls out the newest Claude Code that
passes (below); a Rust toolchain changes for no box until the owner presses "Roll out". A rollout
changes what the next start binds. A running box keeps the version it
started on, shows "restart to apply", and is restarted onto the new one only when it is idle: at its
first idle moment if it asked for that, otherwise after it has been idle for ten minutes. A working
box is never restarted. Rust is per repo: a repo whose tree pins a toolchain in `rust-toolchain.toml`
or `rust-toolchain` gets that toolchain, fetched once and shared read-only; every other repo gets the
fleet's default, which is rolled out like a CLI.

**A repo's pin is all of its file, and needs no default** (SKEIN-1415). The depot entry a repo's
boxes bind holds the channel and every component and target its `rust-toolchain.toml` names, and is
named for them (`1.98.1-<triple>@wasm32-unknown-unknown`), so two repos pinning one version with
different targets get two entries. Every name is read from the box's tree as data, in a fixed shape,
and one bad name pins nothing. The pin is bound whether or not a fleet default is rolled out; with
none, the box's default stays the bootstrap's toolchain. A pin the depot lacks is named to the box
by its rustup shim when `cargo` runs in the repo, and the box restarts onto the entry, when idle,
once skein has fetched it.

**Claude Code rolls out by itself, above a floor** (SKEIN-1617, the owner's A9 of 2026-12-09,
which replaces SKEIN-1380's "skein tests, I click"). `src/claude-code.version` is the floor: the
version CI checks the mod against, and the oldest the fleet may run. The fleet fetches the floor
and npm's newest release when it is newer, tests each with the version check and the mod's own
`tools/plugin-check.sh` (that entry's `claude` first on `PATH`, `CLAUDE_CODE_VERSION` set to it),
and records with the pass the TypeScript and the skein plugin build (`plugin_build`, a hash of the
plugin files the running skein hands every box) it ran against. The newest entry at or above the
floor whose pass is against the TypeScript and plugin of now is rolled out without a press
(`roll_forward`); a skein upgrade that changes the plugin makes every pass stale until the entry is
tested again. Moving the floor is still a reviewed commit. Codex is not pinned and follows npm's
newest.

**Truly idle** (A9). A box is moved only when its turn has ended by its engine's state
(`fleet::idle`) **and nothing it asked of the owner waits**: a question, a package, a GitHub write,
more disk or a permission prompt, read through the Inbox's own filters (`queue::waits_on_owner`). A
queue skein cannot read counts as waiting. Both are read when the box is first seen idle and again
at the moment of the restart. Not yet part of it, and so not yet promised: the plugin's exact facts
(subagents still running), the check that nothing besides the agent runs in the box, and recording
the engine's monitors to name them to the resumed agent.

**TypeScript is pinned for that check** (SKEIN-1396, the owner's decisions of 2026-10-30). The
mod's check type-checks with `tsc`, and the one version is written in `src/typescript.version`,
which CI's `plugin` job reads too. skein fetches that version into the depot as its own kind,
`typescript@<version>`, and binds it read-only into the check of each claude-code entry; no box is
given it, and it is shown in the cockpit and never rolled out. A claude-code entry is not tested
until it is there, and an entry tested with another TypeScript, or with none, is tested again.

**Date.** 2026-10-30; Claude Code's automatic rollout and the owner-question half of idle
2026-12-10.

**Decided by.** The project owner (SKEIN-1372), with the coordinator's addition of the same day that
a box is told about a pending version and may choose its own moment.

**Why.** The agent-CLI update command skein had before this rewrote the npm prefix every box runs
from in place, so an update changed what running agents executed half-way through a session, with
no record of which box ran which version (the box-environment design, §3.1). skein's plugin is becoming a Claude Code mod
(SKEIN-1358), and a mod has to be tested against the exact CLI the boxes run, which needs that CLI to
be one known version rather than whatever the prefix holds today. Restarting a box mid-turn loses
work, and an agent between tasks knows better than a heuristic when it is free.

**Rules out.**

- Installing or updating a CLI or toolchain in place, anywhere a box executes from.
- Rolling out a CLI version that has not passed its tests against the TypeScript and skein plugin
  of now (`fleet::versions::rollout` refuses).
- Rolling out a claude-code version below `src/claude-code.version`, or writing that number
  anywhere else.
- Restarting a box onto a rollout while it is working, waiting on a person, while anything it
  asked of the owner waits, or in a state or with requests skein cannot read; and restarting
  without reading both again at that moment.
- Removing a version automatically, or removing one a placed box records, the current one, or the
  one kept for rollback.
- Treating a box's restart ask as anything but a request: skein acts on it only for a box that is
  behind and idle.
- Running anything of a package outside the fill namespace; the upstream check reads the npm
  registry's metadata only.
- Writing the TypeScript pin anywhere but `src/typescript.version`, binding TypeScript into a box,
  running its package's install scripts, or recording a claude-code test that ran without it.

**Enforced at.** Tests `a_rolled_out_cli_is_read_only_in_every_box`,
`an_idle_box_moves_onto_a_rollout_and_a_working_box_does_not`,
`a_repos_rust_toolchain_file_selects_its_toolchain`,
`a_repos_pinned_toolchain_is_bound_without_a_fleet_default_and_a_missing_one_is_named` and
`the_clean_refuses_a_version_in_use` (`tests/fleet_launch/versions.rs`);
`a_toolchain_entry_is_named_for_everything_it_holds`, `a_hostile_toolchain_file_pins_nothing`,
`the_fill_installs_what_the_entry_is_named_for` and
`a_repos_pin_is_handed_over_without_a_fleet_default` (`src/fleet/versions.rs`); `only_an_idle_box_behind_on_a_version_is_restarted`,
`an_untested_cli_is_not_rolled_out_and_the_last_one_is_kept` and
`the_newest_version_that_passes_now_is_the_candidate_and_the_pin_is_the_floor`
(`src/fleet/versions.rs`); `idle_is_a_finished_turn_with_nothing_open_and_nothing_running` and
`a_box_waiting_on_the_owner_is_not_idle` (`src/fleet/idle.rs`).
TypeScript: `the_ci_typescript_pin_is_the_fleets_pin`,
`only_typescript_and_a_plain_version_is_a_typescript_entry` and
`the_mod_check_is_given_the_pinned_tsc` (`src/fleet/versions.rs`);
`a_claude_entry_waits_for_its_typescript_and_is_retested_when_it_arrives` and the `tsc` the planted
check of `a_rolled_out_cli_is_read_only_in_every_box` runs (`tests/fleet_launch/versions.rs`); the
TypeScript row of `tests/ui/updatepane.mjs`. No press for Claude Code:
`the_view_names_claudes_floor_and_offers_a_press_only_for_rust` (`src/fleet/versions.rs`),
`a_press_is_refused_for_claude_and_kept_for_rust` (`src/bin/skein-server/versions.rs`) and the
Claude Code row of `tests/ui/updatepane.mjs`. The in-place update command, its three routes and the
cockpit's control for it are gone (SKEIN-1655).

# Agent CLIs and Rust toolchains are known versions, Claude Code rolled out above a floor, a toolchain by the owner, and applied when idle

**Decision.** The agent CLI (claude-code) and every Rust toolchain a box runs is a version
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
tested again. Moving the floor is still a reviewed commit. Claude Code is the only agent CLI skein
manages: the Codex runtime is gone (SKEIN-1511), a `codex` key in the record of a box started
before that is passed over, and a rollout of one is refused.

**A rollout is the one way to change which Claude Code a box runs** (SKEIN-1382). Nothing installs
an agent CLI into the sandbox's own npm prefix: the in-place update command, its routes and the
Update pane's control went in SKEIN-1655, and the launch's install of claude-code into that prefix
whenever a box could not find one went in SKEIN-1382. A box starts only on a fleet that has Claude
Code rolled out. On a fleet with none, a fresh one or one made before SKEIN-1372, the last step of
bringing the fleet into line (`fleet::versions::ensure_claude`, run by every start) fetches the floor
and the pinned TypeScript into the depot, tests the mod against them, and rolls the floor out; the
watch moves the fleet past the floor afterwards. When no version passes, the start is refused with
the reason, and starting again tries again. `skein login` gets it the same way first, and the
cockpit's login terminal runs the rolled-out entry, or says there is none yet. `skein update-agents`
is refused with a sentence pointing at Settings → Update.

**A Claude Code version nothing names is let go** (SKEIN-1656; the owner confirmed this rule on
2026-12-11). Since the
watch fetches npm's newest above the floor, every release is a depot entry of hundreds of MB, and
the kind's budget refuses a fill once they fill it. At the end of each watch pass
(`fleet::versions::let_go_of_unneeded`), after any rollout of that pass is recorded, skein removes
each Claude Code entry that no placed box records, running or stopped, and that is not the current
one, the one before it kept for rollback, the floor or npm's newest; the last two because the next
pass would only fetch them again. It removes nothing when it cannot say what is in use: no Claude
Code rolled out yet, a record of rollouts that does not parse, or a placement record that does not.
Every name is checked again under the depot's lock at the moment of removal. A Rust toolchain is
still removed only by the person's clean.

**Truly idle** (A9; SKEIN-1617, SKEIN-1654). A box is moved only when all of this holds, each read
when the box is first seen idle and again at the moment of the restart
(`fleet::idle::truly`):

- **Its turn has ended, by its engine's own facts.** The state must say the box is up and at its
  prompt (`board::engine_state`), and then the three facts skein's mod writes beside it decide
  (`hooks/attention.ts`, `board::engine_exact`): the main loop's turn is over, no question is open
  to the person, and no agent of the session is pending, running or held. The state alone is not
  enough: it reads `waiting` from the moment the main loop answers, with a subagent it sent to the
  background still at work. So a box whose mod writes no facts (a session started before the mod
  wrote them), or could not count its agents, is not known to be idle, and waits for a person's
  "restart to apply".
- **Nothing it asked of the owner waits**: a question, a package, a GitHub write, more disk, a
  change to its rules or a permission prompt, read through the Inbox's own filters (`queue::waits_on_owner`). A queue skein
  cannot read counts as waiting.
- **No process runs in it but the agent's** (`fleet::idle::others`). The box's cgroup is read from
  `/proc`, and every process counts except its session (the tmux server and its windows' shells),
  its agent (started with `--name <box>` under one of those shells) and what descends from the
  agent. So a command running in the Shell tab counts, and so does anything that left the agent's
  tree (`nohup`, `setsid`, a command put in the background whose shell has exited), which nothing
  can tell from work, a dev server included. A process in a cgroup of its own under the box's, a
  granted skein-job or a container, counts whoever started it. A box whose session is not among
  the processes skein read is not known to be idle.

**Watchers do not hold a restart back, and come back after it** (the owner, 2026-12-02). What
descends from the agent once its turn is over and no agent runs is what its engine holds: its MCP
servers, the plugin's monitors, and the shells and monitors the agent started in the background.
The mod writes the last two kinds as the engine names them when the main loop stops (`watchers`),
skein reads them just before the restart, which ends them, and the restarted box is left a note in
its own inbox naming them (`versions::restarted_note`), which wakes its agent to start again the
ones it still needs. They are quoted as the session's own words: the mod's file is in the repo's
store, which every box of the repo can write. A box that ran none is sent nothing.

**TypeScript is pinned for that check** (SKEIN-1396, the owner's decisions of 2026-10-30). The
mod's check type-checks with `tsc`, and the one version is written in `src/typescript.version`,
which CI's `plugin` job reads too. skein fetches that version into the depot as its own kind,
`typescript@<version>`, and binds it read-only into the check of each claude-code entry; no box is
given it, and it is shown in the cockpit and never rolled out. A claude-code entry is not tested
until it is there, and an entry tested with another TypeScript, or with none, is tested again.

**Date.** 2026-10-30; Claude Code's automatic rollout and the whole of truly idle 2026-12-10; one
way to change the CLI 2026-12-15.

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
- Starting a box on a fleet with no Claude Code rolled out, or giving one a CLI that was not.
- Rolling out a CLI version that has not passed its tests against the TypeScript and skein plugin
  of now (`fleet::versions::rollout` refuses).
- Rolling out a claude-code version below `src/claude-code.version`, or writing that number
  anywhere else.
- Restarting a box onto a rollout while it is working, waiting on a person, while a subagent of
  its session runs, while anything it asked of the owner waits, while a process that is not its
  agent's runs in it, or with a state, facts, requests or processes skein cannot read; and
  restarting without reading all of them again at that moment.
- Reading the engine's `waiting` as idle for an unattended act without the engine's own facts.
- Telling a box it was restarted when the restart failed, or telling a watcher's words as skein's.
- Removing a version automatically, except a Claude Code version by the rule above; removing one a
  placed box records, the current one, or the one kept for rollback.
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
`a_repos_pin_is_handed_over_without_a_fleet_default` (`src/fleet/versions.rs`);
`only_a_version_nothing_names_is_let_go` and
`nothing_is_let_go_when_skein_cannot_say_what_is_in_use` (`src/fleet/versions.rs`); `only_an_idle_box_behind_on_a_version_is_restarted`,
`an_untested_cli_is_not_rolled_out_and_the_last_one_is_kept` and
`the_newest_version_that_passes_now_is_the_candidate_and_the_pin_is_the_floor`
(`src/fleet/versions.rs`); `idle_is_a_finished_turn_with_nothing_open_and_nothing_running`,
`a_box_waiting_on_the_owner_is_not_idle`, `an_unattended_act_needs_the_engines_own_facts`,
`a_box_with_another_process_running_is_not_idle` and
`only_the_agent_and_what_it_holds_are_not_other_processes` (`src/fleet/idle.rs`);
`the_process_table_gives_each_process_its_parent_arguments_and_cgroup` (`src/fleet/clean.rs`); the
facts and the watchers read from the mod's file in `tests/engine_signal.rs`; what the mod writes
in `src/plugin/tests/attention.test.ts`, and the note waking the agent in
`src/plugin/tests/wake.test.ts`.
TypeScript: `the_ci_pins_are_the_fleets_pins`,
`only_typescript_and_a_plain_version_is_a_typescript_entry` and
`the_mod_check_is_given_the_pinned_tsc` (`src/fleet/versions.rs`);
`a_claude_entry_waits_for_its_typescript_and_is_retested_when_it_arrives` and the `tsc` the planted
check of `a_rolled_out_cli_is_read_only_in_every_box` runs (`tests/fleet_launch/versions.rs`); the
TypeScript row of `tests/ui/updatepane.mjs`. No press for Claude Code:
`the_view_names_claudes_floor_and_offers_a_press_only_for_rust` (`src/fleet/versions.rs`),
`a_press_is_refused_for_claude_and_kept_for_rust` (`src/bin/skein-server/versions.rs`) and the
Claude Code row of `tests/ui/updatepane.mjs`. The in-place update command, its three routes and the
cockpit's control for it are gone (SKEIN-1655):
`the_in_place_agent_update_is_gone_and_the_command_points_at_settings_update`
(`tests/server/routes.rs`). One way (SKEIN-1382):
`a_fleet_with_nothing_rolled_out_gets_its_first_claude_by_the_rollout`
(`tests/fleet_launch/versions.rs`), `the_launch_installs_no_agent_cli_where_none_is_found`
(`src/fleet/substrate.rs`), and the line for a CLI with nothing rolled out in
`cockpit/test/update.test.mjs`.

# What a box can and cannot reach

A box runs a coding agent that can make mistakes. skein treats it as **accident-prone, not hostile**
(decision in [`repos-are-the-trust-boundary.md`](decisions/repos-are-the-trust-boundary.md)). This
page says what skein guards against, what it does not, and what one ordinary box can reach. It
covers the code as it stands. The mechanisms are in [`architecture.md`](architecture.md) §7. How to
report a problem is in [`SECURITY.md`](../SECURITY.md).

## What skein guards against

* One agent damaging another's work: its checkout, conversation, build output or running processes.
* Boxes colliding on what they share: disk, ports, the Docker daemon, caches and the store.
* A credential being used by mistake: pushing to the wrong repo, or a token landing in a log or a
  file another box reads.

## What skein does not defend against

**A box that means harm, including an agent turned by a prompt injection.** The covers below stop a
process that is doing its job from wandering into something it should not touch. They do not stop
one that sets out to cross them:

* **`/run/docker.sock` reaches past every file cover.** Every box can reach it. It gives a root
  container in the sandbox with any bind mount, so a box that uses it that way can read and change
  every other box's files, the fleet's credentials on the volume, and the host directories the fleet
  mounts (`fleet_serve_mounts` in `src/fleet/server.rs`). Docker stays on for every box by decision.
  In [the v0.3 VM](#the-v03-vm) Docker is rootless, so that container is root only over what the
  fleet's user has. It still reaches every box's files, the credentials and the one host directory
  the VM is given, `~/.skein`. It does not reach root in the VM.
* **Boxes share a uid, the network, and the PID and IPC namespaces.** Any box can connect to any
  port in the sandbox. Signals are walled in by Landlock, but only where the kernel can scope them
  (Linux 6.12 or newer); on an older kernel any box can signal any process in the sandbox, skein's
  included, and the workshop box can on any kernel. The v0.3 VM boots a kernel that can.
* **Egress is open**, within whatever the host's `sbx` policy allows, so a box can send what it can
  read to any host it can reach. The v0.3 VM has no such policy, and nothing there bounds it.
* **The repo's boxes share a store and tools area**, so one can put code there that another runs.

**What the owner accepts by this.** A prompt-injected or malicious agent in any box should be assumed
able to reach everything in the sandbox: every repo's work, and the GitHub, model and cockpit
credentials held there. What limits the damage is the VM around the fleet (`sbx`'s microVM, or
[skein's own](#the-v03-vm) in v0.3), the scope of the tokens the owner issues, and GitHub's own
history. Do not point a box at content you would not
let run with those credentials.

**So read every "no" in the table as "not by accident".** It is true of a box that does not go
through the Docker socket or another path listed above.

## How the table is backed

**Every row is backed by a test, a line of code, or a command you can run.** A claim that cannot
be backed is not in the table; it is under [Open](#open), with its tracker item. The evidence
column says which kind of backing a row has, strongest first:

* **fleet test**: a test in `tests/fleet_launch/` that starts a box as skein starts one, with the
  installed launcher, `skein box-start` and a real `bwrap`, and asks from inside it. Nothing is
  lifted out of the launcher. It skips, and says so, on a machine where bwrap cannot make a user
  namespace or there is no tmux.
* **bwrap test**: a test in `tests/isolation_bwrap/` that builds a fleet-shaped tree, runs
  the launcher's own isolation block under a real `bwrap`, and reads the path back from inside. It
  lifts the block out of `src/box-session.sh` instead of copying it, so a change to the launcher is
  a change to what the test runs. It skips, and says so, on a machine where bwrap cannot make a
  user namespace.
* **VM check**: a script CI runs on the fleet image it has just built: `image/docker-check.sh` and
  `image/sudoers-check.sh` under `systemd-nspawn` (`.github/workflows/image.yml`), and
  `krunboot/ci/boot.py`, which boots it under KVM through `skein-krun`
  (`.github/workflows/krunboot.yml`).
* **test**: a unit or integration test of what the launcher builds, not of what a namespace sees.
* **code**: the line that does it. Nothing runs it against a namespace.

## Where a box stands

A box is the sandbox's filesystem (`--dev-bind / /`, `exec_bwrap` in `src/fleet/boxstart.rs`) with a set of
covers applied, run by `bwrap` as the same uid as every other box. It gets its own
mount namespace and its own user namespace, and it shares the network, PID and IPC namespaces with
the whole sandbox: the start asks bwrap for no `--unshare-*` flag
(`grep -n '"--unshare' src/fleet/boxstart.rs src/fleet/binds.rs src/fleet/walls.rs`, the three files
bwrap's arguments are built in, prints nothing), and `exec_bwrap` says why
the PID namespace stays shared. **So the boundary is files, not control**, as `docs/decisions/a-box-is-covered-not-enumerated.md` §9.2
says, and the rows below are mostly about files for that reason.

## The table

The rows are true of a fleet in an `sbx` sandbox and of one in skein's own VM (v0.3) unless they say
otherwise. Five are about parts of `sbx` that the VM does not have, so nothing there answers to them:
`/etc/sandbox-persistent.sh`, the ssh-agent gateway on TCP 3129, the MCP gateway, the credential
proxy, and GitHub through the sandbox proxy.

| a box… | reach | evidence |
|---|---|---|
| its own checkout | read-write | bwrap test `a_box_run_under_bwrap_can_reach_its_own_repo_and_no_one_elses` |
| its own repo's store (memory, mailbox, skills) | read-write, for every box of the repo and not only this one. So skein runs its own scripts from elsewhere, with one exception at the end of this row, and what a box reports about itself is no longer kept here: it is in the box's own reports (SKEIN-1896, SKEIN-1948, the row for `.skein/reports/<box>/` below). Nothing a box writes about itself as it runs is kept here any more (SKEIN-1083): its token counts and its whole journal are in its reports too, and skein files them into `repos/<id>/runs/` in its own home, which no box sees, when the box stops; who a box can mail, `mailbox.sh` asks of the list skein writes into the box's read-only state directory. Since SKEIN-1954 none of what the person sees is read from here either: the kit's boot report is in the box's own reports, the hook revision a start records is skein's plugin's (`probes::PROBE_REVISION`) and is compared with this build's own, and the launch spec is in skein's own home (`repos::launch_spec_path`), handed to the kit by provisioning; skein-server's start carries a store's old `skein/boot/` and `skein/launch/` there. Nor is the runtime manifest the kit picks a box's runtime guidance and its boot report's runtimes from, since SKEIN-1962: it is skein's plugin's (`probes::RUNTIMES_TSV`), and provisioning deletes a store's old `skein/runtimes.tsv`. The turn-state hooks load from skein's plugin (SKEIN-1062) and run the plugin's own copies of their scripts (SKEIN-1144). What a box runs as it starts is also the plugin's copy: the kit's helpers, the attach shell's and the tracker's helpers, and the renderer of skein's default status line (SKEIN-1149). The copies still under `skein/bin/` are run by nothing skein starts. The store's `settings.json` and `settings.local.json` are no box's settings, so a status line or hook a box writes there runs nowhere (SKEIN-1153). A box's `.claude` is a directory of its own: where the repo tracks nothing there, the store's `skein/` and what Claude Code reads from a `.claude` (`skills/`, `commands/`, `agents/`, `output-styles/`, `rules/`) are linked into it one by one, and nothing else of the store's (SKEIN-1053, SKEIN-1330). A `.claude` that is itself a link is left as it is. The store itself is `store/data`, not `store/.claude` (SKEIN-1330, `docs/decisions/store-is-not-dot-claude.md`), and a box's memory is that store's `memory/` through `autoMemoryDirectory` in its local settings. Its settings are its untracked `.claude/settings.local.json`, where the kit writes skein's defaults from the read-only plugin and copies nothing from the store (SKEIN-1048). What a box's start still reads from the store's `settings.json` is `enabledPlugins`, which installs plugins from Anthropic's official marketplace only. The repo's shared working files (`$HOME/shared`) are the store's too, at the same reach: for a store skein manages they sit beside it, at `store/shared-home`, and the launcher binds that back into a covered box beside the store, only as a real directory and never through a link (SKEIN-1324, `docs/decisions/shared-home-outside-claude.md`). What skein itself keeps in the store it reads, writes and removes through the store's directory held open, never through a link (`boxfile::Beneath`, SKEIN-2039) | bwrap test `a_box_run_under_bwrap_can_reach_its_own_repo_and_no_one_elses`; tests `a_store_refresh_stays_inside_the_store_for_its_skein_directory` and the others beside it (`src/kit.rs`); tests `every_turn_state_hook_runs_a_script_the_read_only_plugin_installs` and `every_start_helper_runs_from_the_read_only_plugin` (`src/probes.rs`); bwrap test `a_box_cannot_plant_a_hook_or_status_line_its_siblings_claude_runs`, in both layouts and with the workshop box as the control; tests `a_repo_that_tracks_its_settings_stays_clean_and_skeins_settings_go_to_the_local_file` and `a_repo_with_no_claude_gets_a_directory_of_its_own_with_the_store_linked_in` and `a_claude_that_is_a_link_is_left_as_it_is` (`src/kit.rs`); for SKEIN-1962, bwrap test `a_box_cannot_change_what_its_sibling_runs_as_it_starts` (`tests/isolation_bwrap/startscripts.rs`), whose box plants a manifest in the store and in the plugin, and test `ensure_store_provisions_layout` (`src/kit.rs`) |
| the master copy of a repo that lives only on this machine, `repos/<id>/master`, which is its boxes' `origin` (SKEIN-1660) | read-write for that repo's own boxes, and out of reach for every other box. No box reaches a repo's mirror. It is bound only at that exact path and never through a link. Its `config` is read-only in the box, so a box cannot unset the two settings there that make git refuse a forced push and the deletion of a branch (SKEIN-1674); an ordinary push lands. skein fetches it into the mirror with git's side of the transport confined to the master copy (`src/boxgit.rs`, SKEIN-2039), so a box cannot have another repository served in its place. **Not defended**: those settings bind `git push`. A box can write the copy's other files directly, its branches and objects included | bwrap tests `a_machine_only_repos_box_pushes_to_its_master_copy_and_no_other_box_reaches_a_mirror` and `a_boxs_forced_push_into_its_master_copy_is_refused_and_its_ordinary_push_lands` (`tests/isolation_bwrap/mastercopy.rs`); code: `master_shaped` (`src/fleet/walls.rs`) and `repos::guard_master_copy` |
| its own state directory, including the git token the host minted for it | read-only; its conversation is writable through a separate bind at `$HOME` | bwrap test `a_box_run_under_bwrap_can_reach_its_own_repo_and_no_one_elses` |
| its own resource signal file, `signals/resources.json` in its state directory, which says what skein asks of it, and lists what in the box can be removed and made again, with its repo's shared download cache and how many of the repo's other boxes are running (SKEIN-1356) | read-only; the box plugin's hooks read it and nothing in the box can clear or invent an ask, add to the list, or claim its siblings stopped. The plugin's `skein_clean` removes only what is on the list, as the box, never through a link and never off the listed directory's filesystem; the repo's cache only while skein said within three minutes that no other box of the repo runs | bwrap tests `a_box_cannot_write_its_own_signal_file`, with the workshop box as the control that can, `a_box_removes_what_skein_listed_and_nothing_a_link_leads_to` and `a_mount_inside_a_listed_cache_is_left_alone_and_the_rest_removed`; tests `a_path_not_on_the_list_is_refused_and_nothing_is_removed` and `the_shared_cache_is_refused_while_a_sibling_runs_or_the_word_is_stale` (`tests/plugin_tools.rs`) |
| another box's checkout, conversation or git tokens | **no**. That includes the privileged box, whose home is the sandbox's: a new box's `~/.claude` and `~/.claude.json` used to be copies of it, history, memory and plugin markers included, and now start with the login, its account record and what skein writes for every box (SKEIN-1235) | bwrap test `a_box_run_under_bwrap_can_reach_its_own_repo_and_no_one_elses`; the covers and binds are at `src/fleet/walls.rs:318`, `src/fleet/walls.rs:487`, `src/fleet/boxstart.rs:39`; fleet test `start_box_leaves_a_box_that_is_actually_usable` |
| another repo's store, or any other host path the sandbox mounts | **no** | bwrap test `a_box_run_under_bwrap_can_reach_its_own_repo_and_no_one_elses`; the per-mount cover is `src/fleet/walls.rs:541` |
| skein's home, which on a fleet is the volume: `identities.json` and the GitHub tokens in it, `private/` (`api-token`, `github-pats/`, …), `credentials/`, `github-pats.json`, `git-credential-pats`, `connections.json`, `git-grants.json`, `gitconfig`, `declared/`, `launch/`, the warden's secret, and anything else written at its top | **no, neither read nor write**: the home is covered whole and only what the box is given is bound back, its own state read-only and its repo's store and shared working files (SKEIN-2012). The cover is derived from the sandbox's own mount set, which `fleet::mount_manifest` hands the launcher with the volume root in it (`fleet_serve_mounts`, `src/fleet/server.rs`). Until SKEIN-2012 the manifest named only the directories under the home a box is given (`fleet_mounts`), so the volume root was never covered and every covered box read and wrote the top of the home, `identities.json` and `private/` included; a box started before the fix stays that way until it is restarted, and the board says so on its row as a restart to apply a security fix (`home`, `fleet::why_cover_is_stale`, SKEIN-2013) | bwrap tests `a_covered_box_opens_nothing_in_skeins_home_but_what_it_is_given` (`tests/isolation_bwrap/homewalls.rs`), whose walls come from `BoxSpec::for_box` and whose box walks the home, and `a_box_on_a_mounted_volume_cannot_read_the_fleets_credentials` |
| the fleet's credentials on the volume: `credentials/`, `private/` (`github-pats/`, `api-token`, …), the warden's secret | **no**. `private/` in skein's home is covered for every box, the workshop box included, and whether or not the home is in the box's manifest (SKEIN-2002) | bwrap tests `a_box_on_a_mounted_volume_cannot_read_the_fleets_credentials` and `no_box_reads_under_private_and_the_workshop_box_keeps_the_rest` |
| `.skein/private/`: the fleet's own tmux sockets, and any secret skein puts there. The two it was made for, the fleet agent's token and the review call's GitHub token, are gone with what used them (SKEIN-573, `docs/decisions/review-engine-removed.md`) | **no**. The deleted fleet agent's old token at the top of `.skein`, outside `private/`, which a fleet installed before SKEIN-573 still carried and every box could read, is removed at each server start (SKEIN-2014) | bwrap test `a_box_cannot_read_what_skein_keeps_under_private`; cover at `src/fleet/walls.rs:366`; test `the_dead_agent_token_is_removed_once_and_nothing_beside_it_is` (`src/fleet/paths.rs`) |
| a socket under `.skein/private/`. The test listens where the fleet agent's was; the agent itself is gone (SKEIN-573) | **no**, `connect()` refused | bwrap test `a_box_cannot_connect_to_the_fleet_agents_socket` |
| the cockpit's tmux socket, at the path current code puts it | **no**, `connect()` refused; see SKEIN-831 under Open for fleets created earlier | bwrap test `a_box_cannot_connect_to_the_fleets_tmux_socket` |
| the launcher, the credential helper, skein's source and toolchain under `.skein` | read-only | bwrap test `a_box_can_read_what_skein_was_built_from_and_cannot_write_it` |
| the fleet's Playwright browsers, `.skein/browsers` | **read-only**, in every box, the workshop box included (SKEIN-1341). skein fills it, outside every box: Playwright's own installer runs in a namespace of its own that has `/usr` and `/etc` read-only, the network and one staging directory, and nothing of the fleet root, `/run` or the sandbox's home. What it staged is refused whole if it holds a link, a special file, a hard link, a setuid bit or a name that is not a browser directory; otherwise it is made read-only and renamed in, and an entry never changes once published. A box asks for a missing version with a `package` envelope in its own outbox, at most one waiting at a time, and a request that is not a browser and a Playwright version is refused with the reason when skein copies it. Each box's `~/.cache/ms-playwright` holds the links, made by the kit inside the box, so a link a box plants misleads that box alone. **Not defended**: Playwright publishes no digest for its downloads, so the store holds what the official download served, as each box's own download did; and a box using the Docker socket reaches it like everything else | fleet tests `the_browser_store_is_read_only_in_every_box`, `every_start_links_the_fleets_browsers_and_a_boxs_plants_stay_its_own`, `a_fill_sees_no_box_and_writes_only_its_staging` and `a_browser_request_is_answered_without_the_owner` (`tests/fleet_launch/browsers.rs`); tests `a_fill_that_stages_a_link_a_device_or_a_path_escape_is_refused` (`src/fleet/browsers.rs`) and `a_box_has_one_browser_request_waiting_at_a_time` (`tests/substrate_request.rs`) |
| the fleet's agent CLIs and Rust toolchains, `.skein/depot/agent-cli` and `.skein/depot/rust-toolchain` | **read-only**, in every box, the workshop box included (SKEIN-1372). Each version is its own entry, filled by skein outside every box in the same kind of namespace as the browsers (`/usr` and `/etc` read-only, the network, one staging directory; no fleet root, `/run` or sandbox home), checked without following links (a link is accepted only when it is relative and stays inside its entry), made read-only and renamed in, never changed afterwards. A box binds the entry skein rolled out at the path it already runs from: the npm prefix becomes a read-only tmpfs holding the sandbox's own packages read-only and the rolled-out CLI's package from its entry, and `~/.rustup` becomes a read-only tmpfs holding the default toolchain and the repo's own. A rollout is the owner's press and changes only what the next start binds; a running box keeps its entry and is restarted onto the new one only when it is idle. The one thing a box can write about any of this is a `restart` envelope in its own outbox (SKEIN-1517 slice 7), which skein acts on, from its copy, only for a box that is behind and idle at that moment. A box's `rust-toolchain.toml` is read on skein's side as data: the file is opened without following a link, read to 4 KB, and only a pinned channel's exact shape is used, with component and target names of their own exact shapes, at most eight extra of each; one name of any other shape pins nothing (SKEIN-1415). What a box's file can do is have skein fetch the toolchain it names, through rustup's checked download in the fill namespace and within the kind's disk budget (code: `depot::no_room`). **Not defended**: claude-code's own install script runs in the fill namespace and places a native binary with no digest to check, so the entry holds what npm served; and a box using the Docker socket reaches the depot like everything else | fleet tests `a_rolled_out_cli_is_read_only_in_every_box`, `an_idle_box_moves_onto_a_rollout_and_a_working_box_does_not`, `a_repos_rust_toolchain_file_selects_its_toolchain`, `a_repos_pinned_toolchain_is_bound_without_a_fleet_default_and_a_missing_one_is_named` and `the_clean_refuses_a_version_in_use` (`tests/fleet_launch/versions.rs`); tests `only_a_relative_link_that_stays_in_its_entry_is_published` (`src/fleet/depot.rs`), `a_repos_toolchain_file_names_its_toolchain_and_nothing_else_does` and `a_hostile_toolchain_file_pins_nothing` (`src/fleet/versions.rs`) |
| the scripts its own and its siblings' turn-state hooks run | read-only: they are installed under `.skein/plugin*/probe/`, beside the launcher | bwrap test `a_box_cannot_rewrite_the_script_its_siblings_turn_state_hook_runs`, with the workshop box as the control that can |
| what it and its siblings run from skein as they start: the kit's helpers, the attach shell's and the tracker's helpers, and the status line's renderer | read-only: installed under `.skein/plugin-turn-state/probe/`, beside the turn-state scripts | bwrap test `a_box_cannot_change_what_its_sibling_runs_as_it_starts`, with the workshop box as the control whose start runs every plant |
| the snapshot a replacement box from the removed takeover (SKEIN-1511) was rebuilt from | **nothing to reach**: nothing writes a snapshot, and the kit restores none (SKEIN-1513); it reads no launch spec at all since SKEIN-1954, and a spec that still names one does not make the first attach continue | test `a_first_attach_starts_fresh_whatever_the_launch_spec_names` (`src/sandbox.rs`) |
| the git-write and package request queues of a box started before slices 7 and 8 (a box started since writes neither: the launcher no longer binds them) | a box started now reads them and writes none. One started before writes its own, reads every other box's and writes no other box's; no test starts such a box. skein reads none of these drop-boxes and writes nothing into them, so what a box files there is never a request. A package request is a `package` envelope in the box's outbox (SKEIN-1517 slice 7) and a git-write request a `write` envelope (slice 8), read like every outbox kind. The launcher collapses a repeated ask against the box's own envelopes and skein's answers in its read-only inbox, never against another box's file or a `state` a box wrote; the host draws one card per ask naming every box that asked, and answers each box's request from skein's copy | bwrap tests `a_box_writes_no_ask_package_or_write_queue_now_its_asks_go_to_its_outbox` (`tests/isolation_bwrap/requests.rs`), `a_box_cannot_make_the_package_queue_read_anything_but_its_own_files` and `a_box_cannot_make_the_git_write_queue_read_anything_but_its_own_files` (`tests/isolation_bwrap/dropbox.rs`); tests `the_box_a_request_is_from_is_the_outbox_it_is_in` (`src/gitgate/decide.rs`), `two_boxes_asking_for_one_package_make_one_card_and_two_installed_answers` and `the_packages_approved_are_the_ones_that_were_on_screen` (`src/substrate.rs`), `a_neighbours_request_does_not_swallow_this_boxs_ask` (`tests/substrate_request.rs`), `an_envelope_saying_granted_does_not_stop_a_real_ask` (`tests/git_write_request.rs`) |
| its outbox, `.skein/outbox/<box>/`: what it asks of skein, one envelope per request; its questions for the fleet's owner, its permission prompts, its rule asks and its disk asks so far (SKEIN-1517) | writes its own, and sees no other box's: every outbox is under a read-only tmpfs in the box, and only its own is bound back writable, never through a link. skein reads each envelope once, as it reads the request queues (no link, FIFO or file over 64 KB), and copies the bytes onto the volume (`outbox/<box>/`); the cockpit draws the copy and an answer acts on it, so rewriting or deleting the file afterwards changes nothing. An envelope skein cannot read or take is refused with a reason in the box's read-only inbox, and a box's sixth waiting question is refused at the copy | bwrap tests `a_box_writes_its_own_outbox_and_reads_no_others`, which files through the shipped `skein_ask_person` tool as itself and as a neighbour, and `a_box_cannot_reach_skeins_copies_through_its_outbox` (`tests/isolation_bwrap/outbox.rs`), `a_box_files_its_disk_ask_in_its_own_outbox_and_none_as_another`, which does the same through `skein_request_disk` (`tests/isolation_bwrap/outbox.rs`), and `a_box_cannot_make_the_ask_queue_read_anything_but_its_own_files` and `a_box_cannot_make_the_disk_ask_queue_read_anything_but_its_own_files` (`tests/isolation_bwrap/dropbox.rs`), whose links, FIFO and oversized file are planted in the outbox; tests `a_sixth_waiting_question_is_refused_and_an_answer_frees_a_slot` and `a_malformed_envelope_is_refused_with_a_reason_the_box_reads` (`src/outbox.rs`); server test `a_question_filed_in_the_outbox_reaches_the_owner_once_and_is_answered_as_copied` (`tests/server/asks.rs`) |
| its reports, `.skein/reports/<box>/`: what it says about itself and the board shows of it, its turn state, its engine's word, what became of its agent's process, its last words and its task (SKEIN-1896); its hook heartbeat, its diff badge, its journal and its registry entry, which holds the branch a pull request is opened from (SKEIN-1948); its boot report, which decides with the hook revision skein installed whether its row reads `stale` (SKEIN-1954). Where its checkout is, which the Files tab lists when the box cannot be asked, is not among them: that is its placement record's, which skein writes (`sbx::lookup_dir`, SKEIN-1954) | writes its own, and sees no other box's: bound like its outbox, every box's reports under a read-only tmpfs in the box and only its own bound back writable, never through a link. Until SKEIN-1896 these were in its repo's store (`status/`, `sessions/`, `tasks/`), and until SKEIN-1948 the rest were too (`hook-log/`, `diffs/`, `journals/`, `sandboxes.json`), which every box of the repo can write, so a box could set any other box's row, make a neighbour whose hooks never fired look wired, or name the branch its neighbour's pull request is merged from. skein reads each as it reads the other hook signals (no link, FIFO or file over 1 MB), and still checks the `box` each names, since a box chooses what it writes into its own. What a store still holds from before is moved at skein-server's start (`probes::clear_stores`), by the names skein's scripts gave their files and through no link: a box can write both ends while that runs outside it, so each directory is held open and every file reached from it, and what moves is the bytes of the descriptor that was checked (`boxfile::Beneath`, test `a_swap_between_the_look_and_the_act_reaches_nothing_outside_the_store`, `src/reports.rs`). The journal, the token counts and the registry entry, which outlive the box, are read out of its reports as a file the box chose (no link, no FIFO, a bounded size) and filed under `repos/<id>/runs/` (`reports::file_run`). A box started before its launcher made it reports records none of these until it starts again, and until then its branch is its launch spec's. **Not defended**: what a box says about itself is still only its own word, and decides only what the board shows | bwrap test `a_box_cannot_write_another_boxs_turn_state` (`tests/isolation_bwrap/ownreports.rs`), which runs the plugin's `box-status.sh` as itself and as a neighbour and writes, lists and makes the neighbour's reports by hand, its heartbeat included; bwrap test `every_script_reports_into_the_store_the_kit_linked` (`tests/isolation_bwrap/boxself.rs`), which says which file each script leaves in the reports, and that none but the mail it sends is new in the store; tests `old_reports_move_once_into_each_boxs_own_directory` (`src/reports.rs`) and `the_board_will_not_show_one_boxs_hook_signals_as_another_boxs_row` (`tests/signal_attribution.rs`); for the link, the FIFO and the cap, tests of the one reader they all go through, `a_link_is_refused_even_to_a_file_the_reader_could_read`, `a_fifo_is_refused_at_once_rather_than_waited_on` and `a_file_over_the_cap_is_refused_and_one_at_it_is_read` (`src/boxfile.rs`); for SKEIN-1954, the same bwrap test writing a neighbour's `boot.json` and each plugin variant's `probe-revision`, and tests `no_file_in_the_store_decides_whether_a_box_is_stale` (`src/signals.rs`), `a_launch_spec_a_sibling_writes_in_the_store_is_never_read` (`src/repos/boxes.rs`) and `a_boxs_claim_about_its_checkout_does_not_move_its_files_tab` (`src/files.rs`) |
| the asks queue, `.skein/asks/requests/<box>/`: where a box started before its outbox existed filed its questions, permission prompts and rule asks | a box started since writes none of it: the launcher no longer binds it (SKEIN-1517, slice 5). One started before writes its own and no other box's; no test starts such a box. skein reads none of it: a question is a `question` envelope in the box's outbox. The owner's answer is kept on the volume (`asks/<box>/`) and reaches the box only through its read-only inbox, so a `state` or `answer` it writes into its own question is never shown as one; the cockpit shows at most 5 of a box's questions waiting, and none over 2 KB. skein reads its questions as it reads every outbox envelope, so a link, a FIFO or a file over 64 KB is never read (SKEIN-1406). A question may name a tracker item: the owner's answer is then posted on that item, in the owner's name, quoting the question escaped as the box's words, so a box chooses which item, in its repo's project, carries the comment. The item is drawn beside the question before the owner answers, and a dismissal posts nothing (SKEIN-1375) | bwrap test `a_box_writes_no_ask_package_or_write_queue_now_its_asks_go_to_its_outbox` (`tests/isolation_bwrap/requests.rs`); server tests `a_box_written_state_is_never_shown_as_an_answer` and `an_answer_naming_a_tracker_item_is_posted_on_it` (`tests/server/asks.rs`); tests `a_box_that_goes_round_the_tool_still_gets_five_waiting` (`src/asks.rs`) and, for the 2 KB, `a_malformed_envelope_is_refused_with_a_reason_the_box_reads` (`src/outbox.rs`); code: `asks::decision_path` |
| its permission prompts, `permission` envelopes in its outbox, which skein's plugin files from the engine's own `PermissionRequest` so the Inbox can answer them (SKEIN-1592, SKEIN-1517), its agent's own question dialogs, filed the same way from the `AskUserQuestion` call (SKEIN-1369), and its plans, the `ExitPlanMode` prompt the engine puts to the person (SKEIN-2028) | writes its own, no other box's: the directory is the box. The owner's answer is written to the box's state directory (`permission/<id>.json`), read-only in the box, so nothing in a box can answer its own prompt; the box's inbox is told it too. The answer echoes the tool, input and rules the owner was shown and is refused unless skein's copy of the envelope says them; a prompt the box settles is withdrawn with an envelope, under the lock the answer is written under, so of an answer and a withdrawal the first wins and the other is refused; the plugin applies it only when they are exactly what the engine is asking about, and "always" saves the engine's own suggested rules, never a rule from a file. Offered only while the session that filed it is beating, at most 5 per box, read as the other drop-boxes are (no link, FIFO or file over 64 KB). A question dialog is answered with the words chosen for its own questions, or dismissed, never allowed, so chat's floor, which lets it answer one, never lets it allow a tool; the plugin returns the answer as the call's result while the dialog is still open, and the person's answer in the terminal wins when it comes first. A plan is approved once, only from the cockpit (approving it lets the agent leave plan mode and act, so chat's floor, which lets it send one back with words, does not let it approve), never "always", and its words reach the agent only as the owner's reason for sending it back. Everything a box wrote that the Inbox draws as markdown (a question, a plan, its last message) is drawn with raw HTML escaped, no image loaded, and a link followed only to an absolute http, https or mailto address, drawn beside its words (`inboxMarkedOptions`, `cockpit/src/links.mjs`) | bwrap test `no_box_can_write_an_owners_answer` (`tests/isolation_bwrap/answers.rs`); unit tests `only_the_beating_sessions_unanswered_asks_are_offered`, `an_answer_is_written_once_and_only_to_what_was_shown`, `an_ask_is_the_boxs_whose_directory_it_is_in`, `a_settled_prompt_leaves_the_inbox_through_a_withdraw` and `a_question_is_answered_with_words_for_its_own_questions_and_never_allowed` (`src/permask.rs`); server tests `a_question_dialog_is_answered_with_words_by_its_ref_and_never_allowed` and `a_ref_answers_only_its_own_box_and_only_while_its_ask_waits` and `a_plan_is_approved_from_the_cockpit_and_sent_back_from_anywhere` (`tests/server/dialog.rs`); unit test `a_plan_is_approved_once_or_sent_back_with_words` (`src/permask.rs`); cockpit tests `the Inbox draws a box's markdown with no tag, script or image of its own` and `an Inbox link says where it leads, and only an absolute http, https or mailto one is followed` (`cockpit/test/links.test.mjs`); plugin tests `an answer to another input, other rules or another ask leaves the dialog to answer` (`src/plugin/tests/permask.test.ts`) and the answers to an earlier call, other questions or a question never asked (`src/plugin/tests/dialog.test.ts`) |
| the engine's own permission asks, which skein's plugin answers itself (`src/plugin/hooks/allow.ts`, SKEIN-1369, SKEIN-2027) | **allowed without asking, in a covered box only where what is asked about is inside it.** A read in the box's checkout or caches, and an edit in its checkout outside `.git` and `.claude`, judged by where the path really lands. Every shell command, by the owner's decision (2026-12-22): a box is only usable if its agent does not ask before each command, and a command reaches only what the box reaches, which is this page. So a shell command is allowed only behind the wall, read from three facts at the session's start, each of which must hold: the box's `signals.state` says `scoped` (the launcher writes `workshop` for the workshop box and `unscoped …` where signals could not be walled in); the state it is in is mounted read-only for this process (`/proc/self/mountinfo`), as the launcher binds it into every covered box and not into the workshop box, which could otherwise rewrite the file; and the process has `NoNewPrivs`, which entering the signal wall's Landlock domain needs, so a session entered from outside it keeps asking. Only the engine's own ask of its mode becomes an allow: an ask a settings rule, a hook, a plugin or an option made, a deny, and a call under an organization's ceiling are left as they were. skein's gates on what a command does (the docker shim, the push scope, the credential proxy) sit under the command, so each still applies. **Not defended**: a command the agent runs reaches whatever the box reaches, `/run/docker.sock` included (above); and the workshop box, which has no wall, can build a namespace that reads as one, which is deliberate rather than an accident | plugin tests `behind skein's wall the engine's own ask of a shell command is an allow`, `a shell command's ask that a rule, a hook or an option made, and a deny, are left as they are`, the eight `without the wall a shell command still asks` cases, `reads in the box's checkout and caches, and edits in its checkout, are allowed` and `everything else stays an ask` (`src/plugin/tests/allow.test.ts`); fleet test `a_scoped_box_keeps_its_signals_in_and_its_tmux_working` (`tests/fleet_launch/sigscope.rs`), which reads `signals.state` and the read-only mount from a real box's session, and `NoNewPrivs` from a crossing; bwrap test `no_box_can_write_an_owners_answer` (`tests/isolation_bwrap/answers.rs`) for the read-only state |
| a box's disk ask, a `disk` envelope in its outbox | writes its own, no other box's: a size and a reason, one ask open at a time, a new one replacing the one still waiting (SKEIN-1425, SKEIN-1517 slice 6). The owner's answer is kept on the volume, in the box's declared state, one record per ask, and answers only the ask whose id it names; a `state` the box writes into its envelope is never read. Approve acts only on skein's copy of the ask the cockpit drew, compared by id and size at the press, never on the box's file, under the lock a withdrawal is copied under, and only when it raises the allowance; a withdrawal after the answer is refused and the allowance stands. skein reads the envelope as it reads the other outbox kinds (no link, FIFO or file over 64 KB), and takes a reason only when it is one line of at most 300 bytes | tests `a_new_ask_replaces_the_old_and_is_asked_afresh`, `a_waiting_ask_is_withdrawn_and_an_answered_one_is_not` and `a_bad_size_is_not_shown_and_a_smaller_one_is_not_asked` (`src/diskask.rs`); `a_disk_ask_approved_raises_the_allowance_and_the_box_is_told` (`tests/plugin_tools.rs`); bwrap test `a_box_cannot_make_the_disk_ask_queue_read_anything_but_its_own_files` (`tests/isolation_bwrap/dropbox.rs`) |
| the fleet owner's answers to its git-write requests, and the grants they made (`gitgate/<box>/` and `git-grants.json` on the volume) | **no**. They are for one box, not for its name: a destroy removes them, and a grant says which making of the box it was given to, so a box made later under the same name has none. So the `state` a box writes into its own request is never what the cockpit shows: a request with no answer on record is shown as waiting, whatever its envelope says, and a box takes one back only by a `withdraw` envelope, which ends a waiting request and gives a granted one's grant back, never by writing an answer | bwrap test `a_box_cannot_answer_its_own_git_write_request`, which reads the fleet back through `gitgate::list`; test `a_box_gives_back_its_write_grant_by_withdrawing_it` (`src/gitgate/decide.rs`); tests `a_departed_boxs_grants_and_answers_are_removed` and `a_new_box_has_no_grant_an_earlier_one_of_its_name_was_given` (`src/fleet/disk.rs`); `gitgate::decision_path` |
| `/run/user/<uid>` and `/run/secrets` | **no**, a private tmpfs per box. Two things in `/run/user/<uid>` are bound back on purpose, each with a row of its own: the message sockets (`cc-socks/`) and, in the v0.3 VM, the rootless Docker's socket. The user manager's socket beside them is not | bwrap test `nothing_but_the_socket_directory_comes_through_the_run_cover` (the first); bwrap test `the_run_cover_is_an_ordinary_boxs_and_the_workshop_box_keeps_run` (both); bwrap test `a_rootless_dockers_socket_comes_through_the_run_cover_and_the_user_managers_does_not` (`tests/isolation_bwrap/network.rs`); `src/fleet/walls.rs:676`, `src/fleet/walls.rs:671` |
| **other boxes' agents, by message** | **yes**, for every box of every repo, with no switch (SKEIN-1618); no approval gate, since `crossSessionInbound` is seeded to `accept` (`src/fleet/boxstart.rs:831`) unless the box already has a value of its own. It is the one thing that crosses between repos. Mail is narrower: one box of the same repo, by name | bwrap tests `a_box_is_never_discoverable_on_a_socket_it_cannot_reach` and `a_box_reaches_another_repos_running_box_by_message_and_nothing_else_of_that_repo`; fleet test `start_box_leaves_a_box_that_is_actually_usable` for the seeded setting |
| **the shared toolchain `~/.local`** | **reads the fleet's copy, writes its own** (SKEIN-963). A copy-on-write overlay per box: the sandbox's `~/.local` is the lower layer, the upper layer is a tmpfs bwrap makes inside the box. So a box sees every tool installed outside it, its own writes are private to it and gone at its next restart, and nothing it writes reaches another box — which matters because `~/.local/bin` is still first on every box's `PATH`, ahead of the fleet's npm prefix and the repo's tools area (`place::box_path`). `~/.local/state` is the exception: bound back from the box's own home, so the work-tracker stamps survive a restart. It starts empty in a new box rather than as a copy of the sandbox's, which belongs to the privileged box and carried every other box's stamps (SKEIN-1234) | code: `SEED_PATHS` (`src/fleet/boxstart.rs`), and in `src/fleet/binds.rs` the overlay paths and the binds (`fleet::binds::own_binds`); fleet tests `a_binary_one_box_plants_is_not_what_another_box_runs`, `a_box_still_sees_the_shared_toolchain_under_its_private_overlay` (`tests/fleet_launch/homes.rs`); fleet test `start_box_leaves_a_box_that_is_actually_usable` |
| **`/usr/local/share/npm-global`, the npm prefix `claude` actually runs from** | **read-only** (SKEIN-968). It is second on every box's `PATH` and the first thing `which -a claude` answers with, it is owned by uid 1000, and before this every box could write it — Claude Code's own background auto-updater did, from inside whichever box ran it. Once a version is rolled out (SKEIN-1372, the depot row above), the CLI a box runs is that entry, bound read-only into a read-only tmpfs at this path, and the prefix itself is no longer what any box executes. Updating is skein's now: the in-box updater is stood down by name (`DISABLE_AUTOUPDATER` in `place::SESSION_NAMES`), and no version of `claude` is installed into this prefix any more: each arrives as a depot entry, and a fleet with none rolled out makes its first before a box starts (SKEIN-1655, SKEIN-1382). skein, outside every box, still installs here the npm packages the owner approved (`src/package-install.sh`) | code: `npm_prefix` and `agent_cli` (`src/fleet/binds.rs`); fleet tests `the_npm_prefix_a_box_runs_the_agent_from_is_read_only_inside_it` (`tests/fleet_launch/homes.rs`), which asks the box whether it may write and skips on a machine with no such prefix, and `a_rolled_out_cli_is_read_only_in_every_box` (`tests/fleet_launch/versions.rs`), which tries to |
| **download caches: cargo's `CARGO_HOME`, npm's cache with `_npx` in it, pip's, uv's; and what the tool managers install (rustup's home, `cargo install`, npm's global prefix, uv, pipx, pyenv, nvm, fnm, volta, mise, `GOPATH`)** | **its own repo's tools area, shared read-write with that repo's boxes and with no other repo's** (SKEIN-1350, SKEIN-1431). One area per repo on the fleet's disk, at `<fleet root>/.repo-tools/<repo id>` and outside `.skein`, held open and bound at `~/.repo-tools` in each box of the repo (`tools_area` in `src/fleet/boxstart.rs` and in `src/fleet/binds.rs`), and each tool pointed into it as the session starts, by the names of `place::SESSION_NAMES`; its `tools/bin` is on every box's `PATH` after the fleet's npm prefix, so the agent CLIs a box runs stay the fleet's. A crossing into the box takes the same values from the box's session, and none when the session has none (SKEIN-1354). Inside a repo this is a path one box can put code in that another box runs: `npx` runs what is under `_npx`, cargo compiles `registry/src` without checking it again, and a command in `tools/bin` runs in every box of the repo. That is the owner's decision, not an oversight: a repo is one trust domain, and repos are kept apart from each other (`docs/decisions/repos-are-the-trust-boundary.md`). A box of another repo cannot see it. pnpm's store is each box's own, beside its checkout, so that it can hard link. A cache is pointed into the area only for the repo's kinds (rust, node, python, go: read off the box's checkout, or the owner's choice, SKEIN-1373). No box gets a compiler wrapper (`RUSTC_WRAPPER`): sccache's default server is a TCP port on the loopback every box shares, where one box's server would compile for every box of every repo, so a compiler cache needs a socket per box first, and SKEIN-1479 and SKEIN-1481 settled. The sandbox's own `~/.cargo`, `~/.rustup` and `~/.npm` reach no box; until SKEIN-1350 each was bound read-write into every box of every repo. The old host cache, `store/cache`, is still bound into the repo's boxes (`cover` in `src/fleet/walls.rs`) so it can be cleaned, and no tool is pointed at it. A repo whose store is kept elsewhere has no area, and its boxes keep their own | fleet tests `a_repos_boxes_share_its_tools_area_and_another_repos_box_sees_none_of_it`, `a_link_where_the_area_should_be_is_refused`, `a_repos_kinds_decide_its_caches_and_no_box_gets_a_compiler_wrapper` (`tests/fleet_launch/repotools.rs`), `the_sandboxs_cargo_and_npm_reach_no_box` (`tests/fleet_launch/homes.rs`), `a_crossing_into_a_box_uses_its_repos_download_cache` and `a_crossing_into_a_box_with_no_repo_cache_carries_none_of_its_names` (`tests/fleet_launch/environment.rs`) |
| a binary planted in `~/.local/bin`, run by skein at fleet scope | **no**, fleet-scope scripts and crossings do not resolve through it | tests `a_planted_binary_is_not_what_a_fleet_scope_script_runs`, `a_planted_nsenter_is_not_what_a_crossing_runs` |
| the file the sandbox has every bash source, `/etc/sandbox-persistent.sh`: `BASH_ENV` names it for every non-interactive bash, and `/etc/profile.d` sources it in every login shell | **no: it cannot write it and does not run what is in it** (SKEIN-1491). The file is owned by the uid every box runs as and nothing covered it, so a line one box appended ran in every later bash of every box of every repo, and in the shells skein starts outside them. A box now has an empty read-only file at that path, its session does not inherit `BASH_ENV` or `ENV`, and every shell skein starts at fleet scope has both names removed first. Not the workshop box. Two limits: a box started before this keeps the writable file until it restarts, and what was written before is still in the sandbox's own file, which a login shell outside the boxes that skein did not start still sources | test `a_box_can_neither_write_nor_run_the_sandboxs_shell_environment_file` (`tests/fleet_launch/shellenv.rs`), which starts a real box, writes to a stand-in for the file from inside it, and asks a fleet-scope shell too; test `the_walls_test_seams_default_to_the_paths_production_has` (`src/fleet/walls.rs`), which holds the stand-in's default to the real file |
| a tmux client skein runs outside the boxes, through the box's own tmux socket | **no: every client of a box's socket runs inside that box.** The socket is in the box's own root, and a tmux client does what the server on it asks. So a stop and a destroy end the box by its cgroup and its mount namespace, whether it is running is asked by connecting and sending nothing, and a job from another machine opens its window from inside its visiting box | tests `nothing_here_attaches_to_a_boxs_own_tmux_socket` (`src/fleet/start.rs`), `a_window_is_opened_from_inside_the_box` (`src/fleet/visiting.rs`), `a_socket_something_listens_on_is_a_running_box` (`src/fleet/boxstart.rs`); fleet test `a_visiting_box_is_given_nothing_and_its_job_window_lands_in_its_cgroup` |
| the pid skein records as its address, its anchor: where every crossing into the box lands, and what stopping the box kills | **it cannot make it another box's process, or one of skein's own** (SKEIN-1492). The launcher reports the pid on stdout from a program inside the box, and boxes share one PID namespace. That was a login shell once, so the box's own `~/.bash_profile` could print a sibling's tmux server pid there under the launcher's marker; it is `skein box-start --session` now, which runs no shell before the box's tmux server. skein does not rest on that: before it records the pid, `stamp_anchor` checks from outside every box that the process is in a mount namespace other than skein's own and that `/tmp` there is this box's own `tmp` directory, and records nothing otherwise. **A box can still name another process of its own**, by writing to that program's stdout through `/proc`; the crossing then lands in the same box. A record written before this is not checked again until the box restarts. The ceiling a box is recorded with is read from `limits.state` in its host state directory, which a covered box has read-only, not from its root, which it writes (SKEIN-1518) | test `a_box_cannot_choose_the_pid_skein_records_as_its_address` (`tests/fleet_launch/anchor.rs`), two real boxes, one with a profile that prints the other's pid; fleet test `a_box_session_and_a_crossing_into_it_agree_on_the_boxs_path` (`tests/fleet_launch/sessionpath.rs`), whose box has a profile of its own that its agent's login shell reads and the launch's stdout does not carry |
| **skein's processes and every other box's, by signal** | **no** (SKEIN-1898; it was yes, SKEIN-964). A box still sees every pid in the sandbox, because the start does not unshare the PID namespace (`exec_bwrap`), and every box runs as skein's uid, so the uid check in `kill(2)` lets a signal through. What stops it is Landlock: the start runs the session under `skein scope-signals` (`src/scope.rs`), which puts it in a domain scoped to `LANDLOCK_SCOPE_SIGNAL`, and every crossing puts itself in a domain of its own after `nsenter` (`Place::enter`). A process in a domain may signal only its own domain, so a box signals its own processes and not skein's or another box's; a crossing and its box's session cannot signal each other either. skein, outside every domain, still signals in. On a kernel without Landlock scoping (before Linux 6.12) a box starts unscoped, the launcher says so on its stderr, and this row is yes. **The workshop box is not walled in**, just as the isolation block is not run for it: it can signal skein and every box | bwrap tests `a_box_cannot_signal_skeins_own_processes` and `a_box_cannot_signal_another_boxs_processes`, each with its target spawned by the test and the user namespaces checked to differ, `a_box_can_signal_its_own_children` and `skein_can_signal_into_a_box`, and `the_workshop_box_can_still_signal_skeins_processes` as the control; test `a_scoped_box_keeps_its_signals_in_and_its_tmux_working` (`tests/fleet_launch/sigscope.rs`), which runs the real launcher and a real crossing, and attaches to the box's tmux through one |
| **the sandbox's Docker daemon, `/run/docker.sock`** | **yes, deliberately, for every box but a visiting one** (checkpoint decision 2). It gives a root container in the sandbox with any bind mount, which reaches every box's files, the fleet root, the volume and the host directories the fleet mounts. In the v0.3 VM the daemon is rootless and the container is the fleet's user, not root: the same files, and not the VM's own (SKEIN-2016). **Every "no" in this table holds only for a box that does not use it that way.** | test `every_box_but_the_workshop_box_loses_run_and_the_shell_file_and_only_a_visitor_loses_peers` (`src/fleet/walls.rs`); in the VM, bwrap test `a_rootless_dockers_socket_comes_through_the_run_cover_and_the_user_managers_does_not`, fleet test `a_box_in_the_image_runs_docker_under_the_fleets_one_ceiling` (`tests/fleet_launch/oneceiling.rs`) and VM check `image/docker-check.sh`; the decision is R11 (`docs/decisions/a-box-is-covered-not-enumerated.md:465`) |
| what skein starts as root, and shields from the out-of-memory killer, when it brings the Docker daemon back | **nothing of a box's**. The watchdog copies the daemon's command line from the process list, which every box shares and in which a process may take any name. It takes for the daemon only a process of root's that is in no container, or in the v0.3 VM one in the cgroup of the user manager's `docker.service`; a box's own processes are neither. The same holds for `containerd` when the two are shielded. A container started through the Docker socket can be made to pass: in an sbx sandbox it is root there already, and in the VM it would be shielded, and nothing of its would run | tests `the_daemon_is_known_by_who_started_it_and_not_by_its_name` and `a_restart_never_runs_a_command_line_from_a_box` (`tests/docker_watchdog.rs`) |
| every TCP port in the sandbox, including the cockpit's API | **yes, it can connect**. The API needs the token, which is in the "no" rows above — and the switch that would remove that requirement is refused rather than honoured for a cockpit under the fleet's doorway (SKEIN-962), and for a `skein-server` a box starts (SKEIN-1086) | code: no `--unshare-net`; `src/apiauth.rs:63` is the one off-switch; test `the_auth_off_switch_is_refused_under_the_fleets_doorway_and_honoured_outside_it` (`tests/server/door.rs`), test `the_switch_is_refused_inside_a_box_and_honoured_where_neither_marker_is_set` (`src/apiauth.rs`) |
| the cockpit, through a link carrying `?t=` that it has been shown — pasted into its terminal, left in a log it can read | **yes, the whole cockpit, until `api-token` is changed.** A known risk the owner chose to keep (SKEIN-516): the link carries the long-lived `api-token` itself, and the cookie it is swapped for is that same token for a year, so seeing the link is holding the token. Changing it means minting a new `api-token`, which signs out every browser that holds the old one | test `server_serves_ui_vendor_and_guards_routes` (`tests/server/routes.rs`), which trades the link for the cookie, and `the_cockpit_credential_is_unchanged` (`tests/server/floors.rs`), which reads the token in it; code, for the year: `src/bin/skein-server/door.rs:151-191` |
| the chat bridge's credential, `private/chat-token` (SKEIN-1565), and the API through it if shown it | **no for the file**, which is under `private/` with the rows above; **shown it, only chat's floor.** A second credential beside `api-token`, minted on the host by `apiauth::chat_token` and by no route. Held by the chat bridge, it reaches three routes: the queue, an answer by ref, and stopping a box. Every other route refuses it before any handler runs. Through the reply route it may answer a question and deny anything, and every approval is refused as the cockpit's. It is honoured as a `Bearer` only: the `?t=` exchange and the cookie take the API token alone, so it never becomes a browser session. A request that carries both credentials is held to chat's floor. The API token itself, held by both the cockpit and the host's command line, is unchanged, and the API cannot tell those two apart, so the host terminal's floor is not yet enforced above the cockpit's | tests `the_chat_credential_is_its_own_and_reaches_only_chats_routes` (`src/apiauth.rs`) and `chat_answers_and_denies_and_the_cockpit_approves` (`src/reply.rs`); tests `chat_cannot_approve_write_access_and_its_deny_is_taken`, `chat_answers_a_question`, `chat_reaches_no_route_above_its_floor` and `the_cockpit_credential_is_unchanged` (`tests/server/floors.rs`) |
| the host's `ssh-agent` through `$SSH_AUTH_SOCK` | **no**, a regular file is bound over the socket, in every box: there is no scope that skips it since SKEIN-1643 | code: `command_binds` in `src/fleet/boxstart.rs`; fleet test `no_box_can_reach_the_forwarded_ssh_agent` (`tests/fleet_launch/sshagent.rs`) |
| the host's `ssh-agent` through the gateway on TCP 3129 | **yes**, left reachable by owner decision (SKEIN-929); usable if the host agent holds a key | `docs/decisions/a-credential-never-wins-on-its-own-word.md` §9.6 |
| the sandbox's MCP gateway, `mcp-gateway.docker.internal`, through the proxy | **yes, with no credential at all** (SKEIN-1797). Measured 2026-12-12: an `initialize` carrying no token was answered, and `tools/list` named `mcp-add`, `mcp-config-set`, `mcp-exec`, `mcp-find` and `code-mode`, so a box can change what the gateway serves every box. `MCP_GATEWAY_URL` is only how a box is told the address: a visiting box is not told it, which stops an accident and nothing else | measured; the command is under [Checking this page](#checking-this-page) |
| the model providers' keys, through the credential proxy | **whatever the host has given the proxy, to any box that asks** (SKEIN-1797). The placeholder the proxy swaps for a real key is `proxy-managed`, the same fixed string in every box, so a box that is not handed it can write it. Since SKEIN-1813 no box is handed the Anthropic one: the start removes `ANTHROPIC_API_KEY` from every box when it holds that value, and a key that is anything else is left alone (`place::PLACEHOLDER_KEY`; test `no_box_holds_the_placeholder_key_and_a_key_of_its_own_survives`). A visiting box is handed none of the placeholders. Measured 2026-12-12: with no key, a garbage key and the placeholder, Anthropic, OpenAI and Google all refused, so the proxy held no key to swap | measured; the command is under [Checking this page](#checking-this-page) |
| GitHub, from a box's `git` and `gh` | only with the box's own token: the GitHub hosts go into `NO_PROXY`, so those two tools never reach the proxy and are bounded by the token they present. **This routes the normal path around the proxy; it does not contain anything** — `NO_PROXY` is a variable anything in the box can set again, as `src/fleet/boxgithub.rs` says of it — so what the proxy would do to a request that *is* on it is the row below | test `a_push_or_a_sudo_inside_a_started_box_files_or_refuses_through_its_own_shims` (`tests/fleet_launch/boxshims.rs`), for `NO_PROXY`; fleet tests `git_in_a_crossing_into_a_scoped_box_presents_its_placed_token` and `gh_in_a_running_box_uses_the_token_placed_now` (`tests/fleet_launch/environment.rs`), for the token each presents; live test `tests/github_reach_live.rs`, ignored unless `SKEIN_LIVE_FLEET=1` |
| a real GitHub token, once its "GitHub through the broker" setting is on (`ghbroker::on_for`, SKEIN-2002), from its next start | **no: the box holds a placeholder per token file, and the token is under `private/ghbroker/`; and no process in a brokered box, or in a crossing into one, starts with the sandbox's `GH_TOKEN`.** git and `gh` go through the broker, outside every box, which swaps the placeholder for the token on GitHub's hosts only (`ghbroker::hosts::BROKERED`), and only for a request whose path names the repository the file was placed for, by name or by GitHub's number for it (which the broker asks GitHub about), or is one of the listed endpoints that name none (`ghbroker::hosts::NO_REPO`: the ones `gh` itself uses, such as GraphQL, `/user` and `/search`). Any other path is refused (403) and never sent: one naming another repository, one that is not listed, and one that does not read plainly (a dot segment, an empty segment, an encoded owner or name). The optional read-only token, placed for everything it reaches, gets every path that reads plainly. A request naming no repository is bounded by the token's own reach at GitHub, as it was when the token sat in the box. A placeholder is worthless anywhere else, in another box, or once its file is withdrawn. **It does not contain the box's network**: `HTTPS_PROXY` is a variable, so a box that unsets it reaches every host directly, unlogged, and GitHub with no token. Off unless the box's setting is on. Once on it stays the rule while the broker is down: the box's GitHub requests fail, and the `github reach` health line says so, rather than tokens going back into boxes. Its port is held by the doorway, so a server crash or update does not move it | test `tests/gh_broker.rs` (real git, gh, curl and node under bwrap with `private/` covered, against a made-up GitHub); fleet test `a_box_started_with_the_broker_reaches_github_holding_only_a_placeholder` (`tests/fleet_launch/ghbroker.rs`); tests `a_withdrawn_file_or_another_box_makes_the_placeholder_worthless` (`src/ghbroker/book.rs`), `a_path_that_is_not_plain_never_names_no_repository` (`src/ghbroker/hosts.rs`), `a_box_with_the_broker_switch_on_is_placed_a_placeholder_and_one_beside_it_the_token` (`src/gitgate/mint.rs`) and `only_the_box_whose_switch_is_on_starts_through_the_broker` (`src/fleet/spec.rs`); server test `a_box_request_through_the_broker_succeeds_after_the_server_is_killed` (`tests/server/ghbroker.rs`) |
| **GitHub through the sandbox proxy** instead of around it | **whatever the proxy decides, and skein cannot bound it — so skein measures it and says so.** Measured *not* injecting on 2026-09-21: an invalid credential sent through the proxy is refused, and an accepted request carries the anonymous hourly ceiling. It **was** injecting on 2026-09-06 and again on 2026-09-15, when the same probe came back authenticated as the account. Nothing in this tree changed between those dates; the substrate did, which is why this is a check and not a sentence | the `proxy_injection` health check — `proxy_injection_line` and `probe_proxy_injection_at` in `src/health/reach.rs` — red on the cockpit's banner when the answer is yes (SKEIN-927); tests `only_an_authenticated_acceptance_through_the_proxy_is_injection` and `the_probe_puts_nothing_but_a_marked_non_credential_on_the_wire`. The command is under [Checking this page](#checking-this-page) |
| the rest of the internet | **yes — every host tried, and not bounded by skein** (SKEIN-926). **Open by decision rather than by oversight**: a box installs from npm, PyPI, crates.io, GitHub and the model APIs, so an allowlist that misses one produces a failure that reads as a broken build rather than as a policy. skein therefore sets no egress policy at all, and a box reaches whatever the host's `sbx` policy allows. The v0.3 VM has no such policy, so there a box reaches whatever the VM's network does, and not the host's own loopback ([below](#the-v03-vm)) | measured 2026-09-21 from inside a scoped box with the proxy out of the path — the command is under [Checking this page](#checking-this-page), and all six hosts answered `200`. `grep -rn 'sbx policy' src` finds 9 hits, every one of them advice printed for a person to run on their own host; none sets a policy |
| the fleet's canonical agent login | cannot replace one that has not expired, whatever expiry the box's own login claims. A box's login moves up in two cases: the fleet holds none, or the refresh token of the one it holds has expired. The second is by decision ([`login-is-judged-by-its-last-refresh.md`](decisions/login-is-judged-by-its-last-refresh.md)): such a login works nowhere, and a box that was signed in again is what heals it. So any box can put its own login there then, and every box is given it. Between boxes the login that refreshed last wins, across every repo, because the fleet has one login and its refresh token rotates; so **a box signed in to another account moves the other boxes to that account**, since nothing in the login names its account. Two limits hold: a login that expires more than 24 hours from now, which no real one does, is no candidate (`fleet::EXPIRY_LIMIT_MS`), and a visiting box is never a source. The expiry is read from the login itself, so one revoked before it expires is not replaced (SKEIN-1819). Code: `sync_login` (`src/fleet/boxstart.rs`) | tests `an_expiry_no_real_token_has_wins_nothing`, `a_box_says_the_fleets_copy_is_replaced_on_expiry_and_nothing_else`, `the_fleets_login_reaches_a_box_and_a_boxs_never_reaches_the_fleet`, `a_box_cannot_poison_the_fleets_login_with_an_expiry_it_made_up` and `a_login_from_a_box_still_heals_a_fleet_that_has_none` (`src/fleet/login.rs`) |
| another box's files or the fleet's, through a link it leaves in its own root for the launcher to bind or write at its next start | **no**. skein refuses to start a box whose `home`, `tmp`, `bin`, `vartmp`, `.local/state` or agent homes are not real directories of the box's own (SKEIN-1254), opening each from the one above without following a link (`skein box-start`, SKEIN-1518), and writes each file in the root under a temporary name and renames it over the target, which replaces a link instead of following it (SKEIN-1255). A box process still running across the restart cannot race the check either: each directory is held open once checked, and written and bound through the descriptor from then on (SKEIN-1287) | fleet tests `a_box_whose_own_directory_was_swapped_for_a_link_is_refused`, `a_link_where_the_launcher_writes_is_replaced_and_what_it_led_to_is_untouched`, `a_dotfile_link_inside_the_home_is_followed_and_a_foreign_git_directory_is_not_written`, `a_directory_swapped_after_it_was_checked_is_not_what_the_box_gets`; code: `Held` and `write_start_id` (`src/fleet/boxstart.rs`) |
| the cgroup tree: its own ceiling, another box's, and `cgroup.kill` | **no, read-only** (SKEIN-2026), in every box but the workshop one. It matters most in the v0.3 VM, where the cgroups belong to the user every box runs as | bwrap test `a_box_cannot_write_the_cgroup_tree_even_where_its_uid_owns_it` (`tests/isolation_bwrap/cgroupwall.rs`), with the workshop box as the control; VM check `image/docker-check.sh`, that the image mounts the tree with the `nsdelegate` this rests on |
| the environment the cockpit was started with | **only the names on the box's allow-list** (SKEIN-972), whether through the box's session or through a later crossing into it (SKEIN-1085); see [What a box inherits](#what-a-box-inherits). The cockpit's own variables, `SKEIN_HOME` and `SKEIN_LISTEN_INHERITED_ONLY` among them, reach neither. A crossing into a scoped box carries no `GH_TOKEN`, never the fleet's, as its session does (SKEIN-1095, SKEIN-1332) | tests `a_box_session_inherits_only_its_allow_list`, `a_crossing_into_a_box_carries_only_its_allow_list` and `a_crossing_into_a_scoped_box_carries_its_own_github_token_or_none` (`tests/fleet_launch/environment.rs`), which start a real box with a canary in the environment and read the environment back from inside it; `the_crossing_list_is_the_boxs_list` and `the_names_the_session_decides_are_the_starts_removals` (`src/place/crossing.rs`), and `the_rendered_start_hands_the_launcher_only_the_specs_environment` (`src/fleet/spec.rs`) |

**Two kinds of box get less of this, and both say so when they start.**

* **The workshop box** (`SKEIN_BOX_PRIVILEGED=1`) gets none of the covers but the two over
  `private/` (`fleet::walls::private_covers`), so every "no" in the file rows becomes "yes" except
  what is under `private/`: the home's (the API token, the stored GitHub tokens, the broker's book)
  and the fleet's `.skein/private/` (its tmux sockets). Those two covers stop it reading there, by
  accident or by looking; they are not a wall against it. It can write the rest of `.skein`, where
  the program every box start runs is, because installing a build of skein from it writes there. So
  code run in it on purpose can become code run outside every box, which reads `private/`. The covers are route 5 of
  [`github-through-one-interface.md`](decisions/github-through-one-interface.md), closed. This box is the
  one deliberate escape hatch; `docs/decisions/a-box-is-covered-not-enumerated.md` §9.2 path 3
  states its terms. bwrap tests `the_workshop_box_sees_what_an_ordinary_box_cannot` and
  `no_box_reads_under_private_and_the_workshop_box_keeps_the_rest`.
* **A box with no mount manifest**, because skein matched it to no repository or its launcher
  predates the manifest, can read other repos' stores and the fleet's credentials on the volume
  outside `private/`. Other boxes' checkouts and state, and both `private/` directories, are still
  covered. bwrap test
  `a_box_with_no_mount_manifest_is_uncovered_and_a_matched_box_is_not`; the start-up banner is
  asserted by `an_uncovered_box_is_refused_until_it_is_allowed_and_then_says_so_where_someone_is_looking`.

**A visiting box gets more of it** (SKEIN-1742): the box another machine's heavy job runs in has
the whole cover (its spec's exposure is `covered`, `fleet::BoxSpec::exposure`), so neither the volume's `private/api-token`
nor `.skein/private/` is in its reach, and none of the placeholder keys, gateway addresses, GitHub
secret, SSH agent, login, peer network or Docker. Its network is every box's, by decision rather
than by oversight (SKEIN-1797): the rows above that say **yes** with no credential (the MCP gateway,
the SSH-agent gateway, the credential proxy's placeholder) are as true of it as of any box, and a
job reaches them only if it sets out to. `docs/designs/jobs-on-another-machine.md` says why no wall
is built. Test `a_visiting_box_is_given_nothing_and_its_job_window_lands_in_its_cgroup`, which
plants the cockpit's token and a token under `.skein/private/` and looks for both from inside the
box. The fleet's login does not reach it later either: which boxes share the login is read from
skein's own records (`login_boxes` in `src/fleet/login.rs`), so `skein login` and the minute's heal pass a visiting
box by, and a box whose record cannot be read is left alone and said. Test
`a_visiting_box_takes_no_part_in_the_fleets_login`.

## The v0.3 VM

In v0.3 the fleet runs in a VM skein starts itself (`skein-krun`,
[`the-vmm-is-booted-by-skein-krun.md`](decisions/the-vmm-is-booted-by-skein-krun.md)), in place of
the `sbx` sandbox. The table above is about what separates one box from another. This one is about
the VM's root and the host. These rows hold for a box that uses the Docker
socket too, except the one about memory. The VM is what protects the host, so getting past a row
about the host is a vulnerability even when it is done on purpose
([`SECURITY.md`](../SECURITY.md#in-scope)).

| from inside the v0.3 VM… | reach | evidence |
|---|---|---|
| root in the VM, from a box or a container it starts | **no.** Nothing in a box gains privileges, so sudo does nothing there. A container's root is the fleet's user, `agent`, or one of its subordinate ids. And `agent` may run as root only the commands skein needs, with their arguments fixed (`image/README.md`, "sudo"). Installing a Debian package by name is one of them | fleet test `a_scoped_box_keeps_its_signals_in_and_its_tmux_working` (`tests/fleet_launch/sigscope.rs`), for a crossing's `NoNewPrivs`, which bwrap sets for the session; VM checks `image/docker-check.sh`, step 2, and `image/sudoers-check.sh` |
| more memory than the fleet's ceiling, by using containers | **not by accident**: a box and its containers are under one ceiling (SKEIN-2020). A container started by talking to the socket directly, and not through the box's `docker`, can ask for a cgroup outside it | fleet test `a_box_in_the_image_runs_docker_under_the_fleets_one_ceiling` (`tests/fleet_launch/oneceiling.rs`), which `image/docker-check.sh` runs in the image |
| the host's files | **only `~/.skein`**, the one directory shared with the VM, through any name or link | VM check `krunboot/ci/boot.py`, which runs the escape suite `vmmjail/src/bin/escape.rs` in the guest and looks on the host for what it left; test `libkrun_boots_in_the_jail_and_nothing_outside_the_share_can_be_read_or_written` (`vmmjail/tests/krun.rs`) |
| a file of the host's, through a link left where `skein-fleet migrate` looks | **no.** The host reads and writes the move's folder, `~/.skein/.skein-move`, through `skein-krun handoff`, which holds the folder open, reads only regular files and follows no link | the tests in `krunboot/src/handoff.rs`, and those in `krunboot/tests/skein_fleet.rs`, which run the shipped script with links waiting |
| the services on the host's own loopback | **no** | VM check `krunboot/ci/guest.sh`, "the host's loopback is out of reach through the gateway"; unit tests of the arguments passt is started with and of the configuration gvproxy is given (`krunboot/src/host.rs`) |
| the host, by getting into the VMM | **a jail**: no file of the host's but the image, the disks and the share, no TCP, no other process, no capability, no way to type into the terminal it was started in, and limits on memory, processes and CPU ([`the-vmm-is-jailed.md`](decisions/the-vmm-is-jailed.md)) | the tests in `vmmjail/tests/jail.rs`, one for each, such as `a_path_outside_the_jail_cannot_be_read_or_written_by_any_name`, `tcp_connect_and_listen_are_refused`, `the_terminal_it_is_started_in_is_not_its_own` and `a_host_process_cannot_be_traced_or_signalled` |

In the other direction, the cockpit's port answers on the host's `127.0.0.1` and on no other address
of the host: VM check `krunboot/ci/boot.py`, "the forwarded port is bound on 127.0.0.1 only".

passt parses every packet the VM sends, and on Ubuntu the fleet runs a root-owned copy of it that the
system's updates do not reach. When the copy is not the system's passt any more, `skein-fleet` says
so at each start and in `skein-fleet status`, with the command that refreshes it. It does not refuse
to start: updates install themselves overnight, and a fleet that would not start the next morning
costs more. A test in `krunboot/tests/skein_fleet.rs` starts it with an older copy.

**On a Mac almost none of this is tested.** There the VMM runs under a Seatbelt profile
(`vmmjail/macos/vmm.sb`) and the network is gvproxy's. CI's hosted Macs cannot start a VM, so
`vmmjail/tests/seatbelt.rs` runs a copy of `/bin/cat` under the profile in the VMM's place.

* **Tested, with that stand-in**: it reads a file in the share; it cannot read a file beside the
  share, or the host's `/etc/hosts` (`the_vmm_reads_the_share_and_nothing_of_the_persons`); and the
  jail refuses to start when others can enter its socket directory
  (`a_socket_directory_others_can_enter_is_refused`). `krunboot.yml` also builds `skein-krun` on a
  Mac, runs its unit tests and checks that it is signed with the hypervisor entitlement and no other.
* **Written in the profile and not tested**: that the VMM cannot write outside the share and the
  disks, or into the image; what it may do with the network and with sockets; and that it reaches no
  other process.
* **Not tested at all**: libkrun and Hypervisor.framework under the profile, booting the image, and
  the escape suite, which runs in a guest.
* **Read in gvproxy's source, and tested only as far as the configuration skein writes**: that the
  guest cannot reach the host's loopback or change what is forwarded. gvproxy v0.9.1's own defaults
  allow both. skein's configuration sends the addresses that could mean the host nowhere, gives the
  host no name, and puts a token nobody keeps on the API that opens ports, which v0.9.1 always
  serves to the guest on the gateway's port 80. Two unit
  tests in `krunboot/src/host.rs` hold the configuration and how gvproxy is started on it;
  `krunboot/ci/guest.sh` asks from inside a guest, once a Mac runs it.
* **Not there**: the namespaces, Landlock, seccomp and the memory, process and CPU limits of the
  jail's row have no counterpart on a Mac (`vmmjail/src/macos.rs`). That row is Linux's.

## What a box inherits

A box's session gets environment variables from three places, and only the first is a choice
skein makes about the cockpit's environment:

1. **The allow-list.** skein removes every variable except the names on one list,
   `place::INHERITED_ENV` in `src/place/crossing.rs`, in front of the launcher, so the launcher never
   sees the rest (`BoxSpec::render`, SKEIN-1518). Each name has its reason beside it. A visiting
   box also loses the names on `place::VISITING_REMOVES`: every credential-proxy key and mode, the
   MCP gateway, the ssh-agent and `GH_TOKEN` (SKEIN-1742).

   In summary it keeps the sandbox's home and `PATH`; the variables skein itself passes the
   launcher; `SKEIN_FLEET_ROOT`, and test seams, all unset in production; the sandbox's
   proxy, CA and credential-proxy variables, without which a box in an `sbx` sandbox has no network
   and no model;
   `GH_TOKEN` and the ssh-agent variables, which `skein box-start` removes from every box
   (`place::BOX_START_REMOVES`) or, for the agent, covers as well; and the sandbox's name, npm
   prefix and runtime directory. Not the sandbox's `SANDBOX_VM_ID`, which skein sets per box
   instead (the next item). Not `BASH_ENV` or `ENV`, which name a file every box could write
   (SKEIN-1491; the row above). A name that is not a shell identifier, including an exported
   function, is removed too.
2. **What skein and the launcher set on purpose** after that point: the box's identity, which
   skein decides and sets on the launcher's command line after the filter (`BoxSpec::identity_env`:
   `SKEIN_BOX`, `SANDBOX_VM_ID`, `SKEIN_STATE`, `SKEIN_IN_BOX` and `CLAUDE_CODE_TMPDIR`), and what
   the launcher exports: the box's `PATH`, the scoped-git variables and the updater switches. The
   list does not apply to these. Inside a box `SANDBOX_VM_ID` is the box's own name,
   the same string as `SKEIN_BOX`, and not the sandbox's VM id, which is the same in every box
   (SKEIN-329). Hooks skein did not write name the box by it and shard their files by that name, so
   with the sandbox's value every box in a sandbox wrote one fused file. `SKEIN_BOX` stays the name
   a hook should read. Nothing in a box reads the VM id itself, and skein-server and every shell skein
   starts at fleet scope still have the sandbox's. A crossing gets the box's name too, from
   `Place::wrap`. The hostname is not changed, and is the sandbox's in every box. Tests
   `a_hook_sharding_by_sandbox_vm_id_writes_one_shard_per_box` and
   `a_crossing_into_a_box_carries_only_its_allow_list` (`tests/fleet_launch/environment.rs`).
   One of them is `SKEIN_IN_BOX=1`, which marks the session as a box (SKEIN-1086).
   A box shares the fleet's network namespace, so a `skein-server` started in one would answer
   every other box, and `apiauth::off_switch_refused` refuses `$SKEIN_NO_API_AUTH` when this is set,
   as it does under the cockpit's doorway. A box can unset it in its own shell. What it prevents is
   the accident, not a box that means to serve something unauthenticated, which it can do with any
   program.
3. **What the box's own login profile sets** inside the namespace, in the login shells that run
   there: the agent's pane, and the attach and shell terminals. That is the box's business, and the list does not
   apply to it either. The shell the launcher itself runs in the namespace, which starts the box's
   tmux server and reports its pid, sources no profile (SKEIN-1492), so the server's own
   environment comes from the first two only.

A variable that is on none of these does not reach a box's session. Adding one means adding it to
the list with its reason. There is no per-box setting for this.

**A crossing gets the same list** (SKEIN-1085). A process skein runs inside a box later, by
crossing into its namespace, is spawned by `skein-server` and used to carry the cockpit's whole
environment in. That covers provisioning, the attach and shell terminals, and file reads and writes. `Place::enter` in `src/place/argv.rs` now removes
every variable not on the same `place::INHERITED_ENV` list before it `nsenter`s, with the same
filter a start runs (`place::keep_only`), so there is one list. It sets `SKEIN_IN_BOX=1` on the same step. It
also keeps two names that are not on the list: `TERM` and `COLORTERM`. An attach ends in
`tmux attach-session`, which needs to know the terminal it draws on, and a session start has no
terminal. The filter runs before the hop. After it, the attach and shell terminals read the box's own
login profile, as the agent's pane does. A command skein runs reads only the system's
`/etc/profile`, which a box cannot write, so nothing in the box's profile changes what skein is
answered (SKEIN-1981). Test `a_boxs_own_profile_changes_nothing_a_crossing_into_it_answers`
(`tests/fleet_launch/crossprofile.rs`).

**And a crossing holds what the box's session was given** (SKEIN-1095). The list only says which
names a box may inherit. For some of them the start then decides per box: every box has
`GH_TOKEN` removed, and loses `SSH_AUTH_SOCK`; every box loses the
placeholder `ANTHROPIC_API_KEY` (SKEIN-1813). A crossing used to carry skein-server's
values for all of these, so every crossing into a box brought the fleet's `GH_TOKEN` in, in a
process whose `/proc/<pid>/environ` the box's agent can read.
`place::session_decides` is those names: what a visiting box's spec leaves out, what the start
removes, and the placeholder's. `Place::enter` unsets each one and exports it again from the environment of the
box's tmux server, the anchor its guard has just checked, only if that process has it. That
environment is the start's final one, so the crossing gets exactly what the session got and
the rule is not written twice. Tests
`a_crossing_into_a_scoped_box_carries_its_own_github_token_or_none` (`tests/fleet_launch/environment.rs`)
and `the_names_the_session_decides_are_the_starts_removals` (`src/place/crossing.rs`).

**A crossing points cargo, npm, pip, uv and pnpm where the session does** (SKEIN-1354). The
session points each tool at the repo's download cache with a variable (`CARGO_HOME`,
`npm_config_cache` and the rest), but only when the start gave the box a cache. A crossing used
to carry none of them, so its cargo and npm used the box's own `~/.cargo` and `~/.npm`.
`place::SESSION_NAMES` is the one list of them, which the session sets and a crossing reads, and
`Place::enter` takes them from the anchor's environment the same way it takes the names above: the
session's value, or none. So the crossing never works out a cache path itself, and cannot name one
the session does not use. A box with no repo cache gets none of them, and skein-server's own
`CARGO_HOME` stays out. Tests `a_crossing_into_a_box_uses_its_repos_download_cache` and
`a_crossing_into_a_box_with_no_repo_cache_carries_none_of_its_names`
(`tests/fleet_launch/environment.rs`).

**A crossing carries every tool variable the session sets** (SKEIN-1371). The cache names
above are part of that list; the toolchain's `RUSTUP_HOME`, `CARGO_INSTALL_ROOT`,
the Playwright names and the agent's auto-update switches are the rest, and a crossing used to get
none of them, so its `cargo` reached rustup's proxy with no `RUSTUP_HOME`. `place::session_exports`
is every name on the list, and `Place::enter` takes each from the anchor the
same way: the session's value, or none. `PATH` is not on it: the session's is `place::box_path`,
which `Place::wrap` builds again past the hop, so the box's own `~/.local/bin`
never reaches the `env` and `nsenter` in front of it. A build with `PATH`, `HOME`, `LD_*`,
`BASH_ENV`, `ENV`, `IFS`, `SHELLOPTS` or `BASHOPTS` on the list does not compile. Tests
`a_crossing_into_a_box_carries_its_sessions_tool_variables` (`tests/fleet_launch/environment.rs`)
and `the_names_a_crossing_takes_from_the_session_are_every_one_it_sets` (`src/place/crossing.rs`).

**A crossing also carries where the box's git tokens, state and model scratch are, and how it
reaches GitHub** (SKEIN-1644, SKEIN-1663). The start sets five names on the box before its
session, and a crossing had none of them. `place::SESSION_NAMES` lists each with no value of its
own (`held`), which changes nothing for the session and has a crossing take it from the anchor:

- `SKEIN_GIT_TOKENS` is the path of the directory the host places the box's tokens in, not a token.
  The directory is bound read-only into the box (`src/fleet/walls.rs:488`), and git and `gh` read
  the file on every call, as the next paragraph says. Without the name, git in a crossing into a
  box presented no token.
- `NO_PROXY` and `no_proxy` name the GitHub hosts a scoped box reaches directly. Without them a
  crossing kept skein-server's, and sent GitHub through the sandbox proxy, which never sees the
  box's token.
- `SKEIN_STATE` is the state directory only the host writes, bound read-only by the same line.
  Without it `skein-job`, the hooks and the mailbox in a crossing had no directory to read.
- `CLAUDE_CODE_TMPDIR` is where the box's agent keeps model scratch, under the box's own home.
  Without it an agent run through a crossing used the `/tmp` path the start moved the session
  off. A box whose spec named no scratch path has no such name, and neither do its
  crossings.

Each value is a path or a host list the box's own session already holds, so a crossing gains
nothing the box did not have. Each is read from the anchor's environment, which is the box's own
process, so a box can arrange a different value. What that buys is a crossing that runs inside
that same box with a path the box chose: `as_the_session_holds` hands the value to `export` as one
word, and the `env` and `nsenter` in front of the hop read none of the five. What it does not buy
is a write to the state directory, which stays read-only whatever the name says. But a program in
the box that trusts `$SKEIN_STATE` trusts a name, in a crossing as in the session, and the name is
only as good as the box that holds it.

Four names a start sets are deliberately not taken this way, and the head of
`src/place/session.rs` is where the reasons are kept. `PATH` is not carried, as the
paragraph above says. `SKEIN_BOX` says which box a signal is filed under, so it has to be what
skein recorded and not what a process in the box holds: `Place::wrap` sets it from the placement
(`src/place/argv.rs:552`). `SANDBOX_VM_ID` is the same name inside a box (SKEIN-329), and
`Place::wrap` sets it beside `SKEIN_BOX` for the same reason. `SKEIN_IN_BOX` is what `apiauth::off_switch_refused` reads, so
`Place::enter` sets it on the `exec` itself (`src/place/argv.rs:208`), where it holds even when
the anchor's environment cannot be read and a box that unset it in its own server changes nothing.
`GH_TOKEN` is carried, by the other route: it is one of `place::session_decides`, in the paragraph
on the scoped box's token above. Tests
`git_in_a_crossing_into_a_scoped_box_presents_its_placed_token`,
`a_crossing_into_a_box_has_its_sessions_state_directory`,
`a_crossing_into_a_box_keeps_model_scratch_where_its_session_does` and
`a_crossing_into_a_box_with_no_model_scratch_set_has_none` (`tests/fleet_launch/environment.rs`);
`the_names_a_crossing_takes_from_the_session_are_every_one_it_sets` (`src/place/crossing.rs`) pins the
five in the list.

**A box's own-repo token is read from its file on every call, never held in its environment**
(SKEIN-1240, SKEIN-1332). The host rewrites the placed file the moment a key is replaced and removes
it when one is forgotten or a share ends. git reads it through the credential helper, and a
box's `gh` is a shim, bound over the real binary, that reads it on every call and has no credential
when there is none. No box is started with a `GH_TOKEN`: an export would be a
snapshot every session and crossing kept until the box restarted, so a forgotten key would go on
working from `$GH_TOKEN`. A `GH_TOKEN` present in such a box was set there by
somebody on purpose, since skein sets none, and `gh` uses it unchanged. Test `gh_in_a_running_box_uses_the_token_placed_now`
(`tests/fleet_launch/environment.rs`).

## Open

Each of these either has no evidence strong enough for a row, or is a known gap in a row above. The
tracker item is the record; this list only points at it. A gap only a deliberate attacker could use
is accepted under [the model above](#what-skein-does-not-defend-against).

* **SKEIN-548 / SKEIN-927** are no longer listed here, and the two rows above say why: open egress
  is a decision that is now stated and measured rather than a gap, and injection is now a check
  that runs. What is *not* closed is the underlying property — a process in a box that points
  itself back at the proxy, or clears `NO_PROXY`, is on whatever the proxy does that day. skein
  cannot change that from inside the sandbox; it can only be the thing that notices, which is the
  whole of what the `proxy_injection` row claims.
* **SKEIN-947** is no longer listed here because the route is gone. `/api/path` said whether any
  path on the sandbox's filesystem existed, and what it was, to anyone holding the API token. That
  covered the fleet root, `.skein/private/` and `/etc`. Its last caller, the SSH key field, named a
  key on the host that skein in the fleet cannot read. The field, the route, the `ssh_key` setting
  and `$SKEIN_SSH_KEY` were all deleted; the Settings sentence about `ssh-add` that replaced them
  went when skein stopped speaking SSH to git hosts (SKEIN-1671). Test
  `server_serves_ui_vendor_and_guards_routes` (`tests/server/routes.rs`) asserts that the route answers like a
  path that never existed.
* **SKEIN-831**: a fleet that was serving before the socket move keeps the cockpit's tmux socket at
  the old path in the readable half of `.skein`, where a box can `connect()` to it. A tmux client
  can make the server run commands, so that is fleet-scope execution. It lasts until that fleet's
  tmux server restarts.
* **SKEIN-960**: on some live boxes the agent's own config trusts the filesystem root. For a
  working directory outside a git repository, that runs a folder's `.claude/settings.json` hooks
  without asking. skein did not write the entry. From the next start of each box, the launcher
  turns that trust off and says so once (`src/box-session.sh`); until a box restarts, it still has it.
* **SKEIN-1308**: the repo's store is writable by every box of the repo, so a link a sibling puts
  in `memory/` or the shared home after a box starts is followed by that box's agent, into its own
  private files. This is still true, and the owner accepted it on 2026-11-23 because boxes are
  treated as accident-prone rather than hostile, and a sibling does not plant such a link by
  accident. The unmerged fix on branch `fix/iso2-1308-held` predates the moves to
  `store/shared-home` (SKEIN-1324) and `store/data` (SKEIN-1330), so it would need both new names.

## Checking this page

```sh
cargo test --test isolation_bwrap        # the bwrap rows; a skip names the check that did not run
python3 tools/line-cite-check.py         # every file:line above still says what it said when cited
python3 tools/prose-check.py             # every test and function named above still exists
```

**The substrate rows are measured, not tested**, because what they are about is not in this
repository. Run them from inside a box. None sends a credential: the egress and MCP probes send
none at all, the GitHub probe sends a string marked as not being one, and the model probes send
the sandbox's public placeholder, `proxy-managed`.

```sh
# egress (SKEIN-926) — the proxy deliberately out of the path, so this is the direct reach
for h in httpbin.org www.reddit.com pypi.org discord.com www.bbc.co.uk example.org; do
  curl -s --noproxy '*' -o /dev/null -w "$h %{http_code}\n" "https://$h/"
done

# the proxy's credential (SKEIN-548) — 401 is the proxy adding nothing; a 200 whose
# x-ratelimit-limit is far above 60 is the account answering for a string that cannot be a token
curl -sS -x "$HTTPS_PROXY" --noproxy '' -o /dev/null -D - \
  -H 'Authorization: Bearer skein-test-not-a-credential' \
  https://api.github.com/rate_limit

# the model keys (SKEIN-1797) — 401 (400 from Google) is the proxy holding no key for that
# provider; a 200 is a key any box can spend by sending the placeholder
curl -sS -o /dev/null -w "anthropic %{http_code}\n" -H 'x-api-key: proxy-managed' \
  -H 'anthropic-version: 2023-06-01' https://api.anthropic.com/v1/models
curl -sS -o /dev/null -w "openai %{http_code}\n" -H 'Authorization: Bearer proxy-managed' \
  https://api.openai.com/v1/models
curl -sS -o /dev/null -w "google %{http_code}\n" -H 'x-goog-api-key: proxy-managed' \
  https://generativelanguage.googleapis.com/v1beta/models

# the MCP gateway (SKEIN-1797) — any `result` is the gateway answering a caller with no token
curl -sS -X POST -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"probe","version":"0"}}}' \
  http://mcp-gateway.docker.internal/mcp
```

The egress and GitHub probes were last run on **2026-09-21**, the model and MCP probes on
**2026-12-12**, and every date in the rows above is a date somebody ran one of them. That is the point of writing the commands here and not the results alone: the
substrate under this page belongs to somebody else, the proxy row already records it answering one
way on 2026-09-15 and the other way six days later with nothing in this tree changing between, and
a reader who needs today's answer rather than that day's can have it in two commands.

When a cover changes, change the row in the same commit. A row that is no longer true is worse
than a missing one, because a reader trusts it.

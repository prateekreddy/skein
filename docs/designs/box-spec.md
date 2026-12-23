# A box is built from a spec in Rust (SKEIN-1518)

Checkpoint 6.3: a `BoxSpec` (mounts, environment, limits, versions, reach) is built in Rust and
rendered to the sandbox command, removing the launcher's bash, the printed-line protocol and its
parsers. This is the slice plan. Walls stay within decision 1: nothing here widens what a box
reaches, and each slice is proved by the walls' own tests in `tests/isolation_bwrap/`, run against
real bwrap.

## The launcher, part by part

`src/box-session.sh` as it stands after slice 1 (4,789 lines). Line ranges are approximate and
drift with every edit; the landmark in the third column is what to search for.

| # | Lines | Landmark | What it decides | Inputs |
|---|---|---|---|---|
| A | 55–180 | `export PATH=`, `place::box_path` | the launcher's own PATH; the box's is `skein box-start --session`'s (slice 10) | fixed paths, `$HOME` |
| B | 180–390 | `box_cgroup_env=` | nothing in the launcher now but what skein named, kept out of the box's environment: where the cgroup tree is and the fleet's shared ceilings are `fleet::boxcgroup` (`skein box-cgroup`) | `SKEIN_CGROUP_ROOT`, `SKEIN_BOXES_CGROUP`, `SKEIN_FLEET_LIMITS`, `SKEIN_FLEET_GUARANTEES` |
| C | 387–898 | `fleet::boxrequest` | the request helpers are `skein box-request`; the launcher only passes on the words a box started before that still uses. `--ceilings` is `skein box-cgroup --ceilings` | the request queues |
| D | 899–912 | `What a box inherits` | nothing now: the spec's filter runs in front of the launcher (slice 3) | none |
| E | 913–960 | `box="${1:?`, `fleet::boxstart::run` | positionals; what a visiting box is not is the spec's (slice 3) and `skein box-start --launch`'s (slice 10) | argv, `SKEIN_BOX_VISITING` |
| F | 1098–1306 | `SKEIN_BOX_HELD` | the box's own directories: made, checked and held by `skein box-start`, which runs the start and execs the launcher with the descriptors (slice 9) | box root |
| G | 1306–2005 | `fleet::boxstart` | nothing in the launcher now: seeded dotfiles, login merge, `.claude.json` and settings writes are `skein box-start`'s (slice 9) | sandbox home, `SKEIN_BOX_TELEMETRY` |
| H | 2005–2165 | `binds=(--bind-fd`, `overlay_paths` | the private home, overlays, read-only paths | box root, `$HOME` |
| I | 2165–2318 | `boxstart::sudo_binds`, `boxstart::write_start_id` | nothing in the launcher now: the sudo shim is `skein box-start --bwrap`'s (slice 9); a running box refused, one start at a time and the start id are `--launch`'s (slice 10) | none |
| J | 2318–2421 | `box-cgroup "$box"` | the box's cgroup, ceiling and leaf are `skein box-cgroup`'s (`fleet::boxcgroup`), which moves the launcher into the leaf; the launcher writes the state it prints to `limits.state` in `$state` (slice 5) | `<limits>` positional |
| K | 2421–2458 | `proxy-managed`, drop-boxes, outbox | placeholder key dropped; the box's request drop-boxes | none |
| L | 2458–3057 | `The walls: the spec's mount cover, applied` | **the walls**: the mount cover is `fleet::walls::cover`, applied from `SKEIN_BOX_WALLS` (slice 8a); the repo cache, `/run`, the visiting box's Docker, the peer network and the shell env file too (8b); which repo tools area, the spec's, and the area and `~/.skein-bin` held by `skein box-start` and bound by descriptor (slice 9) | `SKEIN_BOX_WALLS`, `SKEIN_BOX_PRIVILEGED` |
| M | 3057–3061 | `fleet::boxstart::pane_words` | nothing now: the spec's notice (slice 1) is said by `skein box-start --bwrap` | `SKEIN_BOX_NOTICE` |
| N | 2948–3348 | `fleet::boxstart::fleet_binds` | nothing in the launcher now: the agent CLI, Rust toolchain and browser binds of the entries the spec names (slice 4) are `skein box-start --bwrap`'s, with the box's values in front of `src/rustup-shim.sh` (slice 9) | `SKEIN_BOX_VERSIONS`, the depot |
| O | 3405–3656 | `fleet::boxgithub`, `fleet::boxstart::command_binds` | nothing in the launcher now: the route to GitHub, the gitconfig, the ssh-agent cover and the `gh` and `git` shims are `skein box-start --bwrap`'s (slice 9) | `SKEIN_BOX_REPO`, `SKEIN_FLEET_NAME` |
| P | 3935–3953 | `fleet::boxstart::command_binds` | nothing in the launcher now: the Docker shim, bound and written with the others (slice 9) | none |
| Q | 4274–4278 | `Who this box is` | nothing now: the spec sets the identity on the launcher (slice 2) | none |
| R | 4477–4789 | `boxstart::signal_wall`, `fleet::boxsession` | prints `SKEIN_LAUNCHER` and execs `skein box-start --bwrap`, which decides the signal wall, writes `signals.state` in `$state` and has bwrap run `--session`: the tools' names, tmux and the anchor, printed as `SKEIN_ANCHOR` (slice 10) | `SKEIN_BOX_PRIVILEGED`, the fleet's `skein` |

## Order, safest first, and how each is proved

1. **What the box is born as** (done, slice 1). Exposure, GitHub scope, telemetry and the notice
   were echoes of skein's own inputs. `BoxSpec::born` and `BoxSpec::notice` decide them; the four
   printed lines, their parsers and the `uncovered` flag are gone, and with them SKEIN-1498's
   channel. Proof: `the_cover_a_spec_names_is_the_cover_bwrap_builds` builds all four births under
   real bwrap from the spec's own inputs and checks the word against what the box reaches.
2. **Identity environment (Q)** (done, slice 2). Five exports, all known to skein:
   `BoxSpec::identity_env` decides them and `render` sets them on the launcher's command line;
   the scratch path skein used to pass for the launcher to join to `HOME` went with them, since the
   spec joins the two itself.
   Proof: `tests/fleet_launch/environment.rs` reads the environment back from inside a real box;
   `a_spec_decides_the_identity_a_box_is_started_with` at the spec.
3. **Inherited environment (D, E's removals)** (done, slice 3). The allow-list is
   `place::INHERITED_ENV` and a visiting box's removals `place::VISITING_REMOVES`; the spec's
   `inherits` field is rendered as the filter in front of the launcher, the one a crossing runs
   (`place::keep_only`), and skein's own values are set on the `env` that runs it, after the
   filter. That is `env -i` with the list kept, but not spelled `env -i NAME=value`: that would put
   every kept value, the sandbox's `GH_TOKEN` among them, on a command line every box can read.
   `place::inherited_env` reads the constant instead of parsing the script. Proof: the canary test
   `a_box_session_inherits_only_its_allow_list`, `tests/fleet_launch/visiting.rs`, and
   `the_rendered_start_hands_the_launcher_only_the_specs_environment` at the spec.
4. **Versions (N)** (done, slice 4). `BoxSpec::versions` is the map `versions::wanted_versions`
   decides, and `BoxSpec::born` carries it into the placement record; the launcher's `versions_bound`,
   its `SKEIN_VERSIONS` line and `versions_from_launch` are gone. So are the launcher's own checks
   on an entry: its shape and that it is a real directory were `depot::is_published` already, and
   that a CLI's command is npm's link into its own package is `versions::cli_is_bindable`, so the
   spec never names an entry the launcher would leave out. The launcher still binds what it is
   named; where it cannot (no npm prefix, no fleet toolchain), the record now says the entry
   anyway, which costs a missing tool, never a wider reach. Proof: `tests/fleet_launch/versions.rs`
   under real bwrap, its in-box reads unchanged and its record checks reading the spec;
   `a_spec_names_the_depot_entries_its_box_is_given` at the spec, which publishes entries into a
   pinned depot and builds the spec with `for_box`.
5. **Limits (B, J)** (done, slice 5). The spec carries the ceilings (`BoxSpec::limits`,
   `fleet_limits`, `guarantees`, `cgroup_root`) and the launcher writes the cgroup, because only a
   shell that is about to become the box can put itself in it. The one fact skein cannot know in
   advance, whether the write took, is a result in `limits.state` rather than a printed line: the
   `SKEIN_LIMITS` line and `limits_from_launch` are gone, and `fleet::ceiling_said` reads the file.
   It moved from the box's root to its host state directory, `$state`, for the reason the line
   was read first-wins: every box writes its root, so a file there is one a box could rewrite to
   read as capped, while a covered box has `$state` read-only. `$state` is the same path on the
   host, so the read is not a crossing. Proof: `src/fleet/limits.rs`'s launcher tests, which run
   the block up to that write; `the_ceiling_a_start_records_is_the_one_the_launcher_left_in_host_state`
   at the read; `tests/fleet_launch/start.rs`, under real bwrap, which requires the record's
   ceiling to be the file's; and `tests/fleet_launch/anchor.rs`'s
   `a_box_that_writes_capped_where_its_ceiling_is_read_is_still_read_as_uncapped`, where an
   uncapped box writes `capped` into `$state` in place, by rename, and into its root, and is still
   read as uncapped (SKEIN-1942). A configured per-box size that does not parse is never handed to
   the launcher: the settings refuse to save one, `box_limits` gives that half skein's own share
   and the start says so, and "apply now" applies nothing, each with the sentence from
   `box_memory_problem`. Passed through, its `memory.max` write failed quietly and the box was
   recorded `capped` with that text.

   The signal wall's answer (R) went the same way, since it is the same kind of fact: a result
   only the sandbox has at the start (`skein scope-signals --check` asks its kernel). The launcher
   leaves `scoped`, `unscoped <why>` or `workshop` in `signals.state` beside `limits.state`;
   `fleet::signals_said` reads it, and the `SKEIN_SIGNALS` line, `signals_from_launch` and the
   constant in `src/scope.rs` that named the line are gone. Proof: `tests/fleet_launch/sigscope.rs` and `unscoped.rs` under real
   bwrap, and `whether_a_box_is_behind_the_signal_wall_is_what_the_launcher_left_in_host_state` at
   the read.
6. **Home and login (F, G, H)** (not moved, slice 6: read and declined). File writes into
   descriptors pinned against links (SKEIN-1254); moved only with the pinning, never as path
   writes. Asked of each part, what the spec could own:
   * *Which files a home gets.* The seed list (now `fleet::boxstart::SEED_PATHS`), `overlay_paths`,
     the login's file and the record directory are constants, not decisions about one box. The one per-box input, whether the box
     is visiting (no login, no account), is already the spec's: `BoxSpec::visiting`, rendered as
     `SKEIN_BOX_VISITING`. Handing the lists over would make the launcher pin whatever it is told:
     everything it writes or binds from the box's root goes through one of five directories held
     by descriptor
     (`home_at`, `tmp_at`, `state_at`, `claude_at`, `vartmp_at`), named beside the check that opened them.
     An entry a spec named under any other directory (`.config/x`) would be written through one
     nobody checked, which is the link-following write SKEIN-1254 closed. The launcher would need a
     check on every entry, so this would add launcher code rather than remove it.
   * *What the login copy is.* Which block moves (`claudeAiOauth`) and which copy wins are already
     one decision in two languages: `src/fleet/login.rs` runs the launcher's
     `login_life`/`better_login` against its own heal and requires the same winner, and the file is
     `fleet::login::LOGIN_FILES`. What the copy holds is read from two files at the moment of the
     start: the sandbox's and the box's. The direction rule turns on that same read. skein builds
     the spec where it runs and execs the start into the sandbox (`fleet.exec`), so it could read
     neither without a second crossing, and the box's file can change between that read and the
     write. The copy stays a runtime act of the launcher's.
   * *Static kit file or value rendered in.* The python programs (the `oauthAccount` copy, the
     merge, the onboarding flag, the workspace trust, `crossSessionInbound` and the telemetry
     setting) are static. Every value rendered into them is the spec's already: the root and the
     tree under it, `visiting`, the telemetry setting (slice 1) and the name (slice 2). Moving the
     programs into a kit file beside the launcher would change no owner. It would only add a
     second file that every sandbox must keep in step with its launcher copy, and that is the
     reason `render` passes everything in the environment.

   So slice 6 deletes and adds no launcher lines. What a home gets stays decided where it is
   pinned, until slice 9 runs bwrap from skein and the pinning can move with the writes, as
   `openat` calls against the held descriptors. Proof that nothing moved:
   `tests/isolation_bwrap/homes.rs` and `startscripts.rs` unchanged, and `src/box-session.sh`
   unchanged by this slice.
7. **Shims (I, O, P)**. Generated scripts become static kit files with spec values rendered in. The
   GitHub block is the reach half of the spec. Proof: `tests/fleet_launch/sshagent.rs`,
   `tests/git_write_request.rs`.

   *Done.* The five shims' bodies are files of their own, `src/docker-shim.sh`, `src/gh-shim.sh`,
   `src/git-shim.sh`, `src/sudo-shim.sh` and `src/rustup-shim.sh`, embedded in the binary
   (`fleet::kit`), and `skein box-start` writes each into the box's `bin` after the values that are
   the box's own (slice 9). `skein_gh` is still the second line of the `gh` shim, which a box
   started from a box reads (SKEIN-1342), as it reads `skein_git`, the fourth line of the `git` shim
   (SKEIN-965), and the first three values of the `docker` shim. `launcher_revision` hashes `launcher_parts()`, the
   launcher and all five bodies, because what a shim stamps and refuses is part of what a box was
   started with, and `a_change_to_a_shim_body_moves_the_launcher_revision` holds each body to it.
   Every body has a test that runs what a start writes and fails without the body:
   `a_push_or_a_sudo_inside_a_started_box_files_or_refuses_through_its_own_shims`
   (`tests/fleet_launch/boxshims.rs`) for sudo and git, the toolchain boxes of
   `tests/fleet_launch/versions.rs` for rustup, `gh_in_a_running_box_uses_the_token_placed_now`
   (`tests/fleet_launch/environment.rs`) for gh, and
   `the_docker_a_box_runs_is_the_shim_built_from_its_static_body`
   (`tests/fleet_launch/dockershim.rs`) for docker.
8. **The walls (L)**. Last and largest: the spec's mounts become a typed list of bind operations,
   rendered to bwrap arguments in the order the cover needs (ancestors before entitlements).
   Proof: the whole `tests/isolation_bwrap/` suite, unchanged, against the rendered argv.

   *The mount cover is done (8a).* `fleet::walls::cover` decides it: a `Vec<Wall>`, each a typed
   bwrap mount (`Mount::Tmpfs`, `Bind`, `RoBind`, `RemountRo`) with the checks only the sandbox
   can answer at the start (`Check::Dir`, `RealDir`, `RealFile`, and `Made` for `private/`). The
   ancestor mounts, the fleet root and its `.skein`, `private/`, the drop-boxes, the outbox, the
   box's root and state, every other mount, then the store, its shared home and the master copy,
   in that order; the reasons moved with them. `BoxSpec::walls` builds it and `render` hands it
   over as `SKEIN_BOX_WALLS`, which replaces `SKEIN_FLEET_MOUNTS`. The launcher checks each wall
   and appends it to `binds`, and fails closed: no walls for a box that is not the workshop box, a
   line it cannot read, or `refuse` (a cover skein could not write as a line) stops the start.
   Rendered as checked lines rather than bwrap words because the checks are the sandbox's: skein
   builds the spec where it runs and execs the start into the sandbox, and until slice 9 runs
   bwrap from skein nothing on its side can ask whether a source is a real directory there.
   Proof: `tests/isolation_bwrap/`, its assertions unchanged, its harness handing the launcher the
   walls rendered from the fixture's spec; `tests/fleet_launch/` under real bwrap through
   `render`; and at the spec, `nothing_under_the_fleets_skein_is_writable_but_this_boxs_own_asks`
   and `every_cover_comes_before_what_is_bound_back_beneath_it`.

   *The path-level rest of L is done (8b)*, the same way and in the same list: the old repo cache
   bound back, the `/run` covers, a visiting box's Docker socket covered, the peer network's two
   halves bound on the same two checks, and the sandbox's shell-environment file covered. Two
   mount kinds and two checks came with them: `Mount::EmptyFile` (a `--ro-bind-data` of a
   `/dev/null` descriptor the launcher opens), `Check::Ensured` and `Check::Socket`. The two test
   seams the launcher read for these, `$SKEIN_RUNTIME_DIR` and `$SKEIN_SHELL_ENV_FILE`, are
   skein's now (`fleet::runtime_dir`, `fleet::shell_env_file`), so a box no longer inherits them.
   Applied with the cover, these walls now come before the repo tools area and `~/.skein-bin` in
   bwrap's argument list rather than after; none of them lands under either. Proof:
   `tests/isolation_bwrap/network.rs` and `repocache.rs` with their assertions unchanged, the
   runners handing the launcher's applier these walls; `tests/fleet_launch/shellenv.rs` and
   `visiting.rs` through `render`; and at the spec,
   `every_box_but_the_workshop_box_loses_run_and_the_shell_file_and_only_a_visitor_loses_peers`.

   *What stayed in the launcher of L*, the pinned half of the repo tools area and `~/.skein-bin`,
   went in slice 9 step 2 (below): `skein box-start` holds both and the launcher binds the
   descriptors.

   **Restart to apply, after slice 8, is done.** `launcher_revision` hashes the launcher and its
   shim bodies, and the walls are in neither, so a change to `fleet::walls` went unannounced. A
   start keeps the spec and the walls it gave the box in its placement record (`BornAs`; the
   inputs alone, as `place::WallsBorn`, until the spec was kept). `why_cover_is_stale` renders
   today's cover from those same inputs and reads `launcher` when the lines differ, which is what
   a launcher change read before the walls moved. Pure computation over the record the board
   already opens: no read and no crossing per tick. A change in the inputs is the other reasons'. Proof: `a_box_started_behind_other_walls_reads_as_needing_a_restart`,
   which a sabotage dropping the comparison fails.
9. **The session (R)**. With everything else rendered, skein runs bwrap itself and reads the pid,
   so `SKEIN_LAUNCHER` and `SKEIN_ANCHOR` go and the script is gone. C becomes `skein` verbs.

   *Done: which repo tools area a box gets.* `fleet::tools_area_id` decides it from the store, the
   launcher's old `case` row for row (the `<id>` of `repos/<id>/store/data` or `store/.claude`,
   nothing for a store kept elsewhere or a path with an empty, `.` or `..` component), and
   `BoxSpec::tools` carries it for every box, a visiting box's repo as before. The launcher takes
   `SKEIN_BOX_TOOLS` as given and still checks the name before it becomes a path. Proof:
   `a_box_gets_its_repos_tools_area_only_from_a_managed_store` at the spec, which a sabotage
   loosening the shape fails; `tests/isolation_bwrap/repocache.rs` and the two
   `tests/fleet_launch/` cases that hand the launcher a store of their own, assertions unchanged.

   *Done: step 1 below, the box's own directories and its home's files.* `skein box-start`
   (`fleet::boxstart`) runs in the sandbox at fleet scope, before the launcher builds bwrap's
   argument list. It opens the box's root and then each of `home`, `tmp`, `home/.local`,
   `home/.local/state`, `bin`, `home/.claude` and `vartmp` from the one above it with `openat` and
   `O_NOFOLLOW`, making an absent one with `mkdirat`, and asks the descriptor whether it is a
   directory this uid owns. A link at any of the names is refused at the open, with the sentence
   the launcher's own check printed. Then it writes F's mode, G and H through those descriptors: the seed
   (`SEED_PATHS`), the `oauthAccount` copy, the login's election and merge (`login_life`,
   `better_login`, `merge_login`, `sync_login`), the onboarding flag, the tree's trust,
   `crossSessionInbound` and the telemetry setting. Each file is a new one made with `O_EXCL` in the
   held directory and renamed over the name. The launcher's directory check and every python program
   of G and H are deleted. (Step 1 then had the launcher run the verb and hold the directories
   again; step 2 below replaced that.)
   Two differences in the files written, neither read by anything: keys are written sorted, and
   the JSON without python's spaces after separators. Proof:
   `a_link_at_any_of_a_boxs_own_directories_is_refused_and_nothing_is_written_through_it` at the
   verb, which a sabotage dropping `O_NOFOLLOW` from `home`'s open fails; under real bwrap,
   `tests/fleet_launch/swapped.rs`'s `a_box_whose_own_directory_was_swapped_for_a_link_is_refused`
   with its assertions unchanged; the onboarding, trust, telemetry and login tables of
   `tests/fleet_launch/` and `fleet::login` with their cases unchanged, now calling the Rust.

   *Done: step 2 below, the descriptors handed to bwrap.* The verb now runs the start:
   `render` runs `skein box-start --launch <launcher> <the launcher's arguments>`, naming the
   binary from `box_start_bin` (the fleet's own `.skein/skein`, or a test's
   `$SKEIN_BOX_START_BIN`) and refusing the start with a sentence when there is none. The verb
   refuses a box name or path the launcher would (`refuse_launch`), makes the root, and runs
   step 1. It also holds the repo tools area, `<fleet root>/.repo-tools/<id>`, both directories
   opened from the one above without following a link, with `~/.repo-tools` made in the held home
   (`tools_area`, saying the launcher's sentence and binding nothing when any is not a directory of
   skein's), and skein's `~/.skein-bin`, the turn-state plugin's `bin` (`skein_bin`). Then it execs
   the launcher in the same process with every one of those descriptors open, their numbers in
   `SKEIN_BOX_HELD` (`hand_over`). The launcher reads them as `/proc/$$/fd/<n>` and binds them
   with `--bind-fd` and `--ro-bind-fd`; it opens none of them by name, so a link swapped in after
   the verb's check is never asked. It holds no directory itself: the last one, the checkout's git
   directory, is `record_store`'s below. A start that did not
   come through the verb has no descriptors and is refused. Proof: under real bwrap,
   `tests/fleet_launch/swapped.rs`'s `a_directory_swapped_after_it_was_checked_is_not_what_the_box_gets`,
   which now also swaps the repo's tools area after the check, and which a sabotage binding `home`
   by name fails; `tests/isolation_bwrap/repocache.rs` with its assertions unchanged, its harness
   holding the area with the verb's own `tools_area` and `skein_bin` and running the launcher's
   binding lines.

   *Not done, and why it is more than one lane.* Everything left in the launcher is a write or a
   bind through a directory held open against links (SKEIN-1254, SKEIN-1287): the box's home,
   `tmp`, state, `.claude` and `vartmp` descriptors (F, G, H), the repo tools area's descriptor and
   `~/.skein-bin` (L), and the session start that reads the anchor pid (R). They move together or
   not at all, because each is safe only while the descriptor that checked it is the one bwrap is
   handed. The order that keeps each step whole:
   1. (done, above) a `skein box-start` verb that runs in the sandbox (skein builds the spec where it runs and
      execs the start into the sandbox today, so the verb is what runs there instead of the
      script), opening and checking the five box directories with `openat` and `O_NOFOLLOW`, and
      writing the home files (G) and the login copy (H) through them;
   2. (done, above) the repo tools area and `~/.skein-bin` the same way, with the descriptors
      passed to bwrap as `--bind-fd`;
   3. the walls applied in the verb, with the checks run there. *Switched with step 4's rows 7
      and 8, below.* `fleet::walls::apply` asks each wall's checks, every one of them even after
      one has failed, as the launcher's loop did (making what `made:` and `mkdir:` make), and
      returns the mounts that hold, in `cover`'s order. The walls still reach the start as
      `SKEIN_BOX_WALLS` lines, read back by `fleet::walls::read_walls`: skein builds the spec where
      it runs and the start runs in the sandbox, so the line format is the hand-over between the
      two processes, and it retires only when the spec itself is handed over;
   4. bwrap exec'd by the verb with the rendered argv, the anchor pid read from its own child, so
      `SKEIN_LAUNCHER`, `SKEIN_ANCHOR` and `box-session.sh` go. *Every section built and proved,
      not switched*; the assembly is the plan below. Each section is a pure function in
      `fleet::binds` (the walls are `fleet::walls::apply`), taking what the sandbox answered as
      input — a probe's answer, a directory listing in the launcher's glob order, where a command
      resolves — and each has a test that lifts the launcher's block, runs it with stand-in
      writes and commands, and requires the same words; a shim's text is compared by what the
      shell reads back from it, because bash's `%q` quotes differently from `shell_word`, and its
      static script byte for byte. `PlaceRecord` stores the spec, and "restart to apply"
      is the one comparison described at the end.

      *Switched: the verb execs bwrap, and builds the whole mount list, rows 1–18.* The launcher's last act is
      `skein box-start --bwrap` (`exec_bwrap`) in place of `exec bwrap`, handing it the box, its
      root and state, the held descriptors, its own path, and the session; the verb puts
      `/`, the box's `/tmp`, `own_binds` (rows 1–6, with the probe, the warning, the
      `~/.local/state` mkdir and the `/var/tmp` refusal), the sudo shim (row 7, `sudo_binds`:
      written into the box's `bin` through the held descriptor, which the launcher no longer
      closes, and bound from the file's own) and the walls (row 8, `binds::wall_binds`: the
      drop-boxes, outbox and reports made, then `SKEIN_BOX_WALLS` read and applied, and a covered
      box with none refused) in front of it, and execs bwrap in the same process, without
      `SKEIN_BOX_WALLS` in the box's environment. The project history's directory is made by
      `skein box-start --launch` before the launcher runs, because making it also made the state
      directory, which the launcher writes `limits.state` into and the walls check before they
      cover it — moved to the exec, it left a fresh box's state uncovered (`fleet_launch`'s
      `anchor` and `lifecycle` caught it). The acts of rows 7 and 8 now come after the
      launcher's, at the exec; none of the launcher's later acts reads what they make.

      The isolation suite applies the walls through the same code: each runner has the real
      binary print them (`skein box-start --walls`, the walls half of `--bwrap`) where the runner
      runs, so a runner inside a namespace of its own has the checks asked there, and nothing in
      the suite lifts the launcher's walls any more.

      Rows 9–14 are `boxstart::fleet_binds`: the repo's tools area and `~/.skein-bin` from the
      descriptors `--launch` held, the depot, the agent CLIs, the Rust toolchain and the browsers,
      with the `rustup` shim and `~/.rustup`'s settings written into the box's `bin` through the
      held descriptor. `SKEIN_BOX_VERSIONS` and the tests' `SKEIN_NPM_PREFIX` are read there, and the
      tests' `SKEIN_BOX_DOCKER` in `command_binds`' caller; all three are
      removed from the box's environment (`place::BOX_START_REMOVES`). The CLIs are
      `versions::CLIS` itself, so there is no second table to hold to it. One answer goes the other
      way: the rustup home the box was given is known only once the toolchain section is built, and
      the verb hands it to the session as one of its words, with the area's path. Proof: `a_box_is_given_its_repos_and_the_fleets_directories_word_for_word` at the
      verb, and `tests/fleet_launch/versions.rs`, `repotools.rs` and `browsers.rs` under real bwrap
      with their assertions unchanged.

      Rows 15–18 are `boxstart::command_binds`: `gh`, the ssh-agent's cover, `git` and `docker`,
      each shim written from the binary's own copy of its body, so nothing reads a shim off the
      fleet's disk and `install_launcher` does not put them there. What the launcher did around
      them is `fleet::boxgithub`. `route` makes `git-tokens`, decides between the broker and the
      direct route from what the spec named (`BoxSpec::gh_broker`), writes the box's two CA files,
      records the word in `ghbroker.route`, and answers the names the verb sets on bwrap.
      `gitconfig` edits the box's `~/.gitconfig`, a dotfile link followed one held directory at a
      time. `GH_TOKEN` and `SSH_AUTH_SOCK` are on `place::BOX_START_REMOVES`, which keeps them
      among the names a crossing takes from the box's session. A cover or a shim that cannot be
      written stops the start, where the launcher went on without the cover. Proof:
      `a_box_runs_its_own_gh_git_and_docker_and_reaches_no_agent` and
      `the_helper_is_wired_into_the_boxs_gitconfig_and_never_through_a_link_out` at the verb;
      `a_box_holds_a_placeholder_only_on_a_route_through_the_broker`, which runs every combination
      of the switch, the broker and an agent-only restart in skein's own start order; and
      `tests/fleet_launch/ghbroker.rs`, `boxshims.rs`, `sshagent.rs`, `dockershim.rs` and
      `swapped.rs` under real bwrap.

10. **The session, and what is decided before the launcher** (done, slice 10). `--launch` refuses a
    name or path no box may have, a sandbox with no bwrap or tmux, and a box that is running, and
    holds a lock on the box's root from there until its server is up, so two starts at once end
    with one box (`boxstart::one_start_at_a_time`). `--bwrap` decides the signal wall. `--session`,
    inside the namespace, sets `place::SESSION_NAMES`, starts tmux and says the anchor; a crossing
    reads the same list, so nothing parses the launcher's text for names. What was left of the
    launcher was cgroups, and those are `skein box-cgroup`'s now (below). Proof:
    `tests/fleet_launch/beforelaunch.rs` and `insession.rs` at the verbs, and `carried.rs`, where a
    box the old launcher started is entered, has its agent restarted, and is restarted whole.

**The cgroups (B, C's `--ceilings`, J) are `skein box-cgroup`** (`fleet::boxcgroup`). The
launcher keeps what skein named out of the box's environment, runs the verb with its own pid, and
writes the state the verb prints to `limits.state`; `fleet::ceilings_command` runs
`box-cgroup --ceilings` in the sandbox. Each write is tried directly and then through `sudo -n` in
the launcher's words, which are the ones the image's sudoers admits. Proof:
`the_module_does_to_cgroups_what_the_launcher_did` runs the launcher's blocks as they stood at
5853aac1 (`tests/data/launcher-cgroup-5853aac1.sh`) and the module side by side on made-up trees,
over both Docker modes, both boxes' trees, three starting trees, three kinds of access, starts and
`--ceilings`, and the faults (no tree named, no delegation, a parent that will not take the
controllers, a limit that cannot be written, a leaf that cannot be joined, the manager absent, a
tree name that climbs), and compares the trees, every direct attempt, the `sudo` and `systemctl`
calls, the words and the state. What differs on purpose is `boxcgroup::DIFFERENCES`: a slice's
ceiling is written without root's cgroup of that name, which no rootless fleet has, so the
launcher never wrote the containers' slice ceiling there, nor skein.slice's under the user manager;
`tests/fleet_launch/oneceiling.rs` reads both back in the image.

### Step 4's assembly, in the launcher's order

bwrap's argument list is `--dev-bind / /`, `--bind-fd <tmp> /tmp`, then these, then `--` and the
start. The order matters to bwrap — a later mount covers an earlier one — so it is the launcher's,
and so are the acts between the sections, which the verb has to do at the same points.

| # | Section | Builder | Acts at that point in the launcher |
|---|---|---|---|
| 1 | home, `--bind-fd` | `binds::home_binds` | the overlay probe: `bwrap --dev-bind / / --overlay-src … --tmp-overlay … -- /bin/true` per path that is there |
| 2 | `~/.local` overlay, or read-only | `binds::home_binds` (`Overlay`) | a warning per read-only path (`binds::read_only`); with `.local` read-only, `mkdir -p ~/.local/state` in the sandbox, or refuse |
| 3 | state at `~/.local/state` | `binds::state` | |
| 4 | npm prefix, read-only | `binds::npm_prefix` | |
| 5 | project history | `binds::project_history` | `mkdir -p $state/claude-projects`, or refuse; `chmod 700` it — done first, by `--launch` (`binds::make_project_history`) |
| 6 | `/var/tmp` | `binds::var_tmp` | refuse when it was not held (`NoVarTmp`) |
| 7 | sudo shim | `binds::sudo`, `binds::sudo_shim` — switched, `boxstart::sudo_binds` | resolve `sudo` (`binds::on_path`); write the shim into the box's `bin` by descriptor, mode 755 |
| — | | | between 7 and 8: make the cgroup and record the limits — the launcher's, before the exec; then, at the exec, make the box's drop, outbox and reports directories (`binds::make_drop_boxes`) |
| 8 | walls | `walls::read_walls`, `walls::apply` — switched, `binds::wall_binds` | the checks and `made:`/`mkdir:` acts, inside `apply`; refuse a covered box with no walls, or a line that is not a wall |
| 9 | tools area | `binds::tools_area` — rows 9–14 switched, `boxstart::fleet_binds` | none: `SKEIN_BOX_KINDS` is read before row 1 (`boxstart::repo_kinds`) |
| 10 | `~/.skein-bin` | `binds::skein_bin` | none: the notice is said before row 1 |
| 11 | depot, read-only | `binds::shared_dir` | `mkdir -p` the depot, or leave it out |
| 12 | agent CLI over the npm prefix | `binds::cli_rows`, `binds::agent_cli` | read each CLI entry's command link in the depot; list the prefix |
| 13 | Rust toolchain, and the rustup home the session is pointed at | `binds::rust` (`RustIn`) | `mkdir -p ~/.cargo/bin` in the held home, or leave the section out; write the `rustup` shim (755) and, for a `.rustup` of the box's own, make it and write `settings.toml` (644), both by descriptor |
| 14 | browsers, read-only | `binds::shared_dir` | `mkdir -p` it, or leave it out |
| 15 | `gh` shim | `binds::behind_shim`, `binds::wrapped`, `binds::gh_shim` | before it: the route to GitHub (`boxgithub::route`) and the gitconfig (`boxgithub::gitconfig`); write the shim (755) and an empty `gh.real` |
| 16 | ssh-agent cover | `binds::ssh_agent` | write an empty `no-ssh-agent` in the root, kept open; `SSH_AUTH_SOCK` removed at the exec |
| 17 | `git` shim | `binds::behind_shim`, `binds::wrapped`, `binds::git_shim` | write the shim (755) and an empty `git.real` |
| 18 | `docker` shim | `binds::behind_shim`, `binds::containers_of`, `binds::wrapped`, `binds::docker_shim` | write the shim (755) and an empty `docker.real` |
| — | | | the verb's, before row 1: say the notice, record the store in the tree's `.git/skein-store` (`boxstart::record_store`), read the repo's kinds, and put the notice in front of the pane's command (`boxstart::pane_words`). After row 18: find tmux, or refuse, and exec bwrap over the signal wall (`boxstart::signal_wall`) and the session (`fleet::boxsession`) |

Two things the builders take as given: a listing is in name order, dotted names last
(`binds::names_in`; the order of symlinks into an empty prefix does not change what a box sees); and
every path is a `String`, as the walls' are, so a path that is not UTF-8 is the verb's to refuse.

## "Restart to apply"

A start keeps in the box's `PlaceRecord` what it was started with (`BornAs`): the spec, the walls
rendered from it, and the environment skein sets in the box, name and value.
`fleet::why_cover_is_stale` is one comparison of that with now, in two halves:

* **What skein was told** (`respecified`): the stored spec against `BoxSpec::now`, field by field.
  The function takes the spec apart without `..`, so a field added to `BoxSpec` does not compile until
  somebody says which reason it is, or why a change to it is none.
* **What skein's code makes of it** (`remade`): the stored walls, environment and inherited names
  against the ones today's code makes *from the stored spec*. A difference there is the last update's
  and reads `launcher`. A session name that changes is noticed here.

| Reason | Fields |
|---|---|
| `workshop`, `exposure` | `privileged`, `mounts` (empty or not) |
| `mounts` | `mounts`: one added that is there to be covered, for a covered box |
| `store` | `store`, `master` |
| `scope` | `repo` |
| `moved` | `fleet_root`, `root`, `state` |
| `telemetry` | `telemetry` |
| `agent-cli`, `rust-toolchain` | `versions` |
| `cgroup` | `boxes_cgroup`, onto agent's user manager |
| `broker-address` | `gh_broker`, when both name a broker |
| `home` | `mounts` that left skein's home open (SKEIN-2012) |

**No reason**, each because a restart is not what a change to it needs: the memory limits and
guarantees, which are applied to running boxes; a mount taken away, which stays hidden; the paths of
the sandbox's own user, which are read from whoever asks; and the project's kinds (`kinds`), which
only say where its tools keep their caches. An agent adding a `package.json` is ordinary work, and a
badge that comes up for that teaches people to ignore the badge, so the new caches wait for the next
start, whenever it is. Two directories are the same when they
resolve to the same one.

**Three things stay beside the spec.** The launcher's text and the shims' bodies are a program and
not an input, so `launcher_revision` stays while there are any. The kit is run by a provision after
the start (`kit`). The route to GitHub is what the start left behind, not what it was told
(`gh-broker`). *Not covered*: the start's own Rust past the walls and the environment (the binds of
`fleet::binds`, the gitconfig, the signal wall), whose result depends on what it finds in the
sandbox, so a release that changes only those does not ask for a restart.

**A box started before the spec was kept** has none in its record. It is held to what its record
does say (`respecified_unrecorded`): the launcher revision, its walls and their inputs, its cover,
its telemetry and its versions. What skein sets in every box is compared with a hash of what it set
when the spec began to be kept, so such a box is left alone until that changes.

**No credential is in the record**: the spec holds the names a box inherits and never a value, and
the directory a broker's key is in and never the key. **A box cannot write its record**: `places/`
is under skein's home, which a covered box cannot open.

The words for each reason are `fleet::RESTART_REASONS`, for `skein doctor`, and
`BOX_RESTART_REASONS` in `cockpit/src/boxview.mjs`, for the page; a test holds them equal.

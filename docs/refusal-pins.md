# Refusal pins: which tests must say what else could have answered

A triage, and the decision it led to (SKEIN-946, the follow-up to SKEIN-433).

A test that pins a refusal by its words, `assert!(why.contains("…"), "{why}")`, says one thing about
every answer it did not expect: *the refusal is malformed*. That is harmless where the action under
test has no other refusal that this machine could cause. It is expensive where it has one: the
launch suite once failed with "the refusal must say the sandbox was left alone: copying the boxes
out needs about 706 MiB and the host has 352 MiB free". Skein was right, the test was right, and the
report sent the reader to the wording when the truth was the disk.

`testutil::pinned_refusal` (`src/testutil/refusal.rs`, shared with `tests/common/mod.rs`) is the
shape for the second kind: the test names the refusal it pins and the machine refusals it
recognises, skips naming the one that answered, and still fails on anything else. This document
records, for every site of the first shape, which kind it is.

## 0. How the sites were enumerated

```sh
python3 tools/refusal-pins.py            # counts, per kind and per file
python3 tools/refusal-pins.py --list     # one row per site
```

The script's docstring states the shape it reads. In short: an `assert!` whose condition holds a
positive `<name>….contains(`, where `<name>` is bound in the same function from an `Err` value
(kind `err`) or a process's stderr (kind `stderr`). **Counted at `b3a5f9d3`**, the commit this
triage read: 1,441 asserts of that shape, **294** of kind `err` (246) or `stderr` (48), in 77
files. Those 294 are the population below. The script run on the tree after this change says 280,
because 14 of the converted pins are now `pinned_refusal` calls rather than asserts.

**The September count does not reproduce.** SKEIN-946 says 51 sites in 19 files at `362c5e7`, and
records no command. The nearest reading, a one-line `assert!(<x>.contains(…), "{<x>}")`, gives 102
there, matching the item's figure for `src/doorway.rs` (8) and missing it for `src/tracking.rs` (13
against 5). Whatever it counted, it was a narrower reading of the same class, not a different class.

**What the population leaves out.** 1,147 asserts are kind `other`: the binding does not name an
`Err` or a stderr in words the script can see. 253 of those have a receiver named `err`, `e`, `why`,
`refusal`, `refused`, `error`, `said`, `msg` or `message`: `Option<String>` refusals from `refuse_*`
functions, `match` arms, closures, helpers returning what they read. They were not triaged. Section
4 explains why that matters for the gate question more than for the triage.

## 1. The verdicts

Each site was read for: the action whose refusal the asserted string is; that action's refusal
sites, followed one or two callees deep, counted; and which of them can fire because of the machine
rather than the test's inputs (a program absent or elsewhere on PATH, free space, a kernel or mode
behaviour, a port, a deadline, an unpinned variable).

| verdict | sites | meaning | change |
|---|---:|---|---|
| **a** | 20 | the action has one refusal reachable: the pin is the only refusal | none |
| **a-fixed** | 240 | several refusals, and every other one is decided by the test's own inputs or fixture, or **shielded**: an earlier `unwrap`/`expect` in the same test needs the same machine condition and fails first, naming it | none |
| **a-timing** | 10 | the only other machine-dependent refusal is a deadline | none, on purpose: see below |
| **b** | 19 | another real refusal can fire on some machines, before or instead of the pinned one | converted to `pinned_refusal` (the 19th by SKEIN-1903, section 7) |
| **b-covered** | 5 | as **b**, and an earlier converted pin in the same test returns (or gates the check) first | covered by that pin |
| **b-open** | 0 | as **b**, and the other refusal carries no trace of its cause, so no marker can recognise it | none possible here; the one there was is section 7's first |

**A deadline is never recognised as another legitimate refusal.** "Did not answer within 2s" is
also exactly what a hang regression produces. A pin that skipped on it would turn the regression
into a skip. These sites keep their plain assertion, and the deadline's own message says what it is.

**Base POSIX tools (`sh`, `sleep`, `cat`) were not counted as machine-dependent.** `git`, `curl`,
`openssl`, `jq`, `bwrap`, `tmux` and `python3` were, unless the test's binary declares them in
`common::REQUIREMENTS` and the test guards on them.

**Where the triage was delegated.** Four read-only agents read the 294 sites against one rubric. Every
**b** was then read again in the source and proved by the sabotage in section 3. The agents marked 28
sites **b**; four of those verdicts were changed and six relabelled:
- `fleet/install.rs` ×3 **b → a-fixed**: the script's PATH is the compile-time `env!("PATH")`, where
  the `cc` that linked the test was found;
- `repos/local.rs` **b → a-timing**: its only other refusal fuses "git absent" with "git hung";
- six became **b-covered** or **b-open** once the conversions were written (marked in the table).

The agents flagged 11 more sites whose only machine refusal was a deadline, or a listener on
`127.0.0.1:1`. The rules above settle those as **a-timing** and **a-fixed**.

The **a-fixed** verdicts outside those were spot-read, not each re-derived.

## 2. Totals

294 sites: 260 **a**/**a-fixed**, 10 **a-timing**, 24 **b**. Of the 24: 18 converted pins, 5 covered
by them, and 1 open, which SKEIN-1903 converted (section 7). Every change is in a test body, apart from the helper itself and the two `mod`
lines that share it.

## 3. What was converted, and how each was proved

Each converted pin was run twice from the same build (`own-test.sh --from`): once on this machine,
where the pinned refusal fires, and once with the other refusal made real rather than simulated.
In the second run each one skipped and quoted the refusal skein actually gave.

| refusal recognised | pins | made real by |
|---|---|---|
| no `curl` (`github::call_as`: "curl is not installed") | `github.rs` 5, `gitgate/appsetup.rs` 1, `gitgate/mint.rs` 3, `gitgate/credentials.rs` 2, `repos/add.rs` 1 | PATH set to a directory linking every `/usr/bin` program except `curl` |
| no `openssl` (`gitgate::mint::sign_jwt`) | `gitgate/mint.rs` 1 | the same, without `openssl` |
| no `jq` for `mailbox.sh`, which exits 0 | `mailbox.rs` 1, moved before the exit-code assert that said "was accepted" | the same, without `jq` |
| `jq` off the PATH the launcher fixes for itself (`src/box-session.sh` exports one) | `tests/substrate_request.rs` 1 | a bwrap with `/usr/bin` replaced by links to every program except `jq`, and a copy of `jq` on the test's own PATH |
| `bwrap` or `tmux` off that PATH | `tests/fleet_launch/swapped.rs` 1 | the same, with `tmux` |
| a PATH directory this user cannot search (glibc then reports EACCES, not not-found) | `util.rs` 1 | a mode-000 directory first on PATH |
| a `$TMPDIR` that hands setgid down (`depot::verify`: "is setuid or setgid") | `fleet/depot.rs` 1 | `$TMPDIR` set to a mode-2775 directory |

Under `$SKEIN_TESTS_NO_SKIP=1` the same skip fails the test with the same sentence (run for the
`curl` case). The fail branch was exercised by accident too: masking `jq` with `/dev/null` left it
findable but not runnable. The launcher then refused with nothing said (section 5), and the pin
failed with "neither the one this test pins nor any this test recognises".

The other App pins do not list `openssl`: their fixtures generate the key with it and fail at that
`unwrap` first, which already names the program. Run without `openssl`, that is what happened.

## 4. Can a gate find this shape and ask the right question? No.

A gate here would have to do two things: find the sites, and ask each one whether its action has
another refusal this machine can cause. It cannot do either well enough to be worth its noise.

1. **The shape has no syntactic boundary.** The script reads 294 sites and misses at least 253 that
   pin a refusal through a binding it cannot see (section 0). Reading types instead would still miss
   `Option<String>` refusals, which are not errors to the type system. A gate on the visible shape
   would be partial without saying so: the SKEIN-647 shape of a check that reports clean for the
   wrong reason.

2. **The right question is about the action, not the test line.** Every verdict above came from
   reading the action's refusals through its callees, judging which depend on the machine, and then
   checking whether the test's own fixture shields them. That judgement moved four of the 28
   sites the first reading marked **b** (section 1), and the rules for timing and base tools are
   judgements too. None of it is
   in the text a gate reads.

3. **A ledger-backed gate goes stale in the direction that matters.** The workable-looking variant
   would enumerate the sites and require a recorded verdict for any site not in the ledger. It would
   fire on every new pin, and 92% of today's are **a**/**a-fixed** (270 of 294), so most of what it
   asked would be ceremony: noise, and noise is how a check gets read past (SKEIN-913). Worse, a
   verdict turns from **a** to **b** when the **action** gains a refusal or the **machine** changes:
   a free-space check added in front, a tool moved off a fixed PATH. Neither touches the test line,
   so a gate keyed on test sites never asks again.

**What does find this class is what proved the conversions in section 3: running the tests on a
machine that differs.** A test tier that runs the suite under such conditions (no `curl`, `jq` or
`openssl`, a setgid `$TMPDIR`, an unsearchable PATH directory, tools off the launcher's PATH) asks
the right question of every site, new ones included, by behaviour rather than by text. It reports
only sites that misreport. That is a proposal, not built here.

## 5. Findings outside this item

Found during the triage and left for their own items. SKEIN-1903 took up all of them; section 7 says
what each turned out to be.

- **`common::REQUIREMENTS` does not list `curl` or `openssl` for the library's tests**, and the
  library's tests use both. Under `$SKEIN_TESTS_NO_SKIP` the new skips on a machine without them are
  therefore counted as failures by `tools/noskip-check.py`, which is honest, but the list is
  incomplete.
- **The `github.rs` stale-hold pin is b-open.** When `/rate_limit` cannot be read, the refusal
  repeats the old hold's minutes and says nothing about the failed re-check.
- **The sudo shim's launcher refuses silently when `jq` is found but will not run.** `command -v jq`
  succeeds, `jq -n` fails, and the launcher returns 4 having printed nothing. The shim then says
  "could NOT file the request" with no cause.
- **`util::run_bounded`'s "failed to start or exceeded the Ns timeout"** fuses two opposite causes,
  which `spawn_failure` already tells apart for `output_with_timeout_why`.
- From the triage, read by the agents and not re-checked here:
  - `migrate receive` and `receive-repo` honour the stand-in disk reading only in debug builds, so a
    `--release` test run reads the real `df`: the incident's own shape.
  - the bootstrap size tests in `fleet/install.rs` can run a real `sudo -n apt-get install` when the
    compile-time PATH lacks `tmux`, `curl`, `python3` or `jq`.
  - `fleet/disk.rs`'s "`.skein` could not be listed" pin passes on a different refusal, whose text
    happens to name the same path.
  - three `gitgate/credentials.rs` tests (`store_repo_token_checked`, `replace_token_checked`,
    `check_new_ticks`) save a token "unchecked" when `curl` is absent. Their `expect_err` then blames
    the code: a missing refusal rather than a different one, which `pinned_refusal` cannot help with.

## 6. The table

One row per test, action and verdict. `×N` is the number of sites that row stands for. Rows are
keyed by test name, not line, so they survive edits above them. `python3 tools/refusal-pins.py --list`
gives today's lines. "Refusals" is the count on the action's path.

| file | test | action | refusals | machine-dependent others | verdict |
|---|---|---|---|---|---|
| `src/fleet/clean.rs` | `a_name_that_cannot_be_a_box_is_told_what_a_box_name_is` ×2 | `box_cleanables` | 3 | none | **a-fixed** |
| `src/fleet/disk.rs` | `the_sweep_refuses_rather_than_saying_nothing_is_stranded` ×2 | `substrate_strays` | 6 | none; the second pin passed on the no-boxes refusal until SKEIN-1903 gave its fixture a real box | **a-fixed** |
| `src/fleet/disk.rs` | `what_skein_decided_about_a_box_survives_exactly_as_long_as_the_box_does` | `forget_departed_box` | 6 | none | **a-fixed** |
| `src/fleet/disk.rs` | `a_fleet_with_no_boxes_refuses_rather_than_reporting_nothing_stranded` | `orphaned_builds` | 4 | none | **a-fixed** |
| `src/fleet/disk.rs` | `no_boxes_and_a_zero_threshold_are_both_refusals` ×2 | `stale_builds` | 5 | none | **a-fixed** |
| `src/fleet/install.rs` | `an_install_whose_size_was_never_stated_refuses_before_it_builds` ×3 | `bootstrap.sh` | 5 | none: every program the apt step looks for is stood in, and `sudo` refuses (SKEIN-1903) | **a-fixed** |
| `src/fleet/install.rs` | `the_image_is_given_everything_the_install_runs_before_it_runs_it` | `bootstrap.sh` | 10 | none (hermetic PATH) | **a-fixed** |
| `src/fleet/install.rs` | `the_servers_home_is_the_mounted_volume_and_not_the_sandboxs_own` | `bootstrap.sh` | 5 | none (hermetic PATH) | **a-fixed** |
| `src/fleet/resize.rs` | `a_placement_record_that_will_not_parse_fails_the_census_rather_than_shrinking_it` | `census_placed_boxes` | 6 | none | **a-fixed** |
| `src/fleet/resize.rs` | `a_checkout_with_no_placement_record_stops_the_census` | `census_placed_boxes` | 6 | none | **a-fixed** |
| `src/fleet/versions.rs` | `nothing_is_let_go_when_skein_cannot_say_what_is_in_use` | `unneeded_claude` | 2 | none | **a-fixed** |
| `src/fleet/versions.rs` | `an_untested_cli_is_not_rolled_out_and_the_last_one_is_kept` ×3 | `rollout` | 12 | none | **a-fixed** |
| `src/gitgate/decide.rs` | `a_box_of_no_repository_is_not_given_a_pair` | `decide_for_pair` | 10 | none | **a-fixed** |
| `src/gitgate/mint.rs` | `inside_an_identity_the_app_goes_before_its_token_and_the_token_is_the_fallback` | `mint_token_from` | 19 | curl past its deadline (`github::call_as`); a missing curl fails an earlier `expect` in the test | **a-timing** |
| `src/gitgate/mint.rs` | `a_repository_the_app_is_not_on_gets_the_install_sentence` | `mint_token_from` | 19 | curl absent github.rs → mint.rs | **b** |
| `src/gitgate/mint.rs` | `a_refused_app_key_gets_the_credentials_sentence` | `mint_token_from` | 19 | curl absent | **b** |
| `src/gitgate/mint.rs` | `another_refused_lookup_says_github_would_not_say` | `mint_token_from` | 19 | curl absent | **b** |
| `src/gitgate/mint.rs` | `a_repo_is_served_only_by_its_own_identitys_credentials` ×2 | `mint_token_from` | 19 | none (no network) | **a-fixed** |
| `src/gitgate/mint.rs` | `a_write_grant_is_refused_when_the_boxs_identity_cannot_reach_the_repo` | `gitgate::decide` | 7 | none | **a-fixed** |
| `src/gitgate/mint.rs` | `an_app_id_that_is_not_a_number_is_refused_before_it_reaches_the_claim` | `app_credentials` | 3 | none | **a-fixed** |
| `src/gitgate/mint.rs` | `an_unusable_app_key_or_a_stuck_token_names_the_next_step` | `app_credentials` | 3 | none | **a-fixed** |
| `src/gitgate/mint.rs` | `an_unusable_app_key_or_a_stuck_token_names_the_next_step` | `sign_jwt` | 4 | openssl absent mint.rs | **b** |
| `src/gitgate/mint.rs` | `an_unusable_app_key_or_a_stuck_token_names_the_next_step` | `discard_tokens` | 2 | none | **a-fixed** |
| `src/gitgate/mint.rs` | `openssl_exiting_before_it_reads_the_claim_still_names_the_next_step` | `sign_jwt_with(stub)` | 4 | none | **a-fixed** |
| `src/gitgate/mint.rs` | `a_renamed_identity_keeps_its_repos_its_tokens_and_a_boxs_placed_token` | `edit_identity` | 12 | none | **a-fixed** |
| `src/gitgate/mint.rs` | `a_repo_moved_to_another_identity_is_served_by_it_and_its_question_is_answered` | `set_repo_identity` | 4 | none | **a-fixed** |
| `src/gitgate/mint.rs` | `the_app_goes_to_the_identity_chosen_and_only_when_one_is_set_up` | `set_app_identity` | 4 | none | **a-fixed** |
| `src/gitgate/mint.rs` | `an_identity_is_made_with_an_id_no_other_has` | `create_identity` | 9 | none | **a-fixed** |
| `src/kit.rs` | `two_shared_homes_with_files_are_refused_and_nothing_moves` | `ensure_store` | 20 | none | **a-fixed** |
| `src/kit.rs` | `a_link_at_either_shared_home_is_refused_and_not_followed` ×2 | `ensure_store` | 20 | none | **a-fixed** |
| `src/kit.rs` | `a_managed_store_gets_a_repo_cache_and_a_link_there_is_refused` | `ensure_store` | 20 | none | **a-fixed** |
| `src/registry.rs` | `a_store_is_named_or_it_does_not_exist` | `locate_registry` | 1 | none | **a** |
| `src/repos/moved.rs` | `the_source_records_the_arrival_only_with_its_code` ×2 | `confirm_arrival` | 6 | none | **a-fixed** |
| `src/repos/moved.rs` | `the_source_records_the_arrival_only_with_its_code` | `set_archived` | 4 | none | **a-fixed** |
| `src/repos/moved.rs` | `a_repo_moved_here_starts_only_with_the_answer_and_only_its_running_boxes` | `set_archived` | 4 | none | **a-fixed** |
| `src/repos/moved.rs` | `the_copy_left_behind_comes_back_only_by_its_name` | `bring_back` | 6 | none | **a-fixed** |
| `src/repos/moved.rs` | `a_repo_not_moved_or_not_here_is_refused_with_where_to_look` ×2 | `bring_back` | 6 | none | **a-fixed** |
| `src/repos/moved.rs` | `deleting_the_copy_lists_it_and_takes_the_name` ×2 | `delete_copy` | 8 | none | **a-fixed** |
| `src/volume/repo.rs` | `a_unit_may_write_only_its_own_paths` | `volume::confined` | 3 | none | **a-fixed** |
| `src/volume/repo.rs` | `a_pack_refused_for_the_installation_names_the_next_step` ×2 | `send_repo` | 10 | none | **a-fixed** |
| `src/volume/rollback.rs` | `a_box_that_does_not_stop_is_refused` | `rollback::quiesce` | 3 | none: the fleet is a fake | **a-fixed** |
| `src/volume/send.rs` | `a_bundle_that_does_not_fit_is_refused_and_says_both_numbers` | `send::room` | 2 | none | **a-fixed** |
| `tests/fleet_launch/lifecycle.rs` | `a_box_lives_and_dies_inside_the_fleet_sandbox` | `box-session.sh second launch` | 19 | 60s timeout only | **a-timing** |
| `tests/fleet_launch/lifecycle.rs` | `a_box_lives_and_dies_inside_the_fleet_sandbox` | `Place::exec anchor guard` | 5 | 30s timeout only | **a-timing** |
| `tests/git_write_request.rs` | `a_box_never_told_its_sandbox_name_says_so_instead_of_writing_half_a_command` | `git shim ls-remote` | 2 | none | **a-fixed** |
| `tests/git_write_request.rs` | `a_push_to_a_repo_this_box_cannot_write_files_the_ask_and_still_runs` ×3 | `git shim push` | 13 | none | **a-fixed** |
| `tests/git_write_request.rs` | `a_push_whose_ask_could_not_be_filed_says_to_ask_the_owner_with_the_tool_that_still_works` ×2 | `git shim push` | 13 | none | **a-fixed** |
| `tests/save_boxes.rs` | `a_fleet_root_that_cannot_be_listed_refuses_rather_than_saving_nothing` ×2 | `save_boxes` | 6 | none | **a-fixed** |
| `tests/save_boxes.rs` | `a_box_that_is_not_there_is_refused_rather_than_archived_empty` | `save_boxes` | 6 | none | **a-fixed** |
| `tests/save_boxes.rs` | `saving_one_box_that_fits_is_not_refused_for_the_size_of_the_whole_fleet` | `save_boxes → room_to_copy_out` | 6 | 300s timeout only | **a-timing** |
| `tests/server/door.rs` | `told_the_socket_comes_from_outside_and_given_none_the_server_refuses_to_bind` ×2 | `skein-server startup` | 9 | none | **a-fixed** |
| `tests/server/movestream.rs` | `a_target_that_holds_no_repos_refuses` | `send_bundle` | 16 | none | **a-fixed** |
| `warden/src/outcome.rs` | `a_record_it_cannot_read_refuses_rather_than_running` | `Store::once` | 12 | none | **a-fixed** |
| `warden/src/outcome.rs` | `an_id_that_is_not_one_is_refused_before_anything_else` | `Store::once` | 12 | none | **a-fixed** |
| `warden/src/outcome.rs` | `a_host_nobody_could_read_neither_replays_the_record_nor_runs_the_work` | `Store::once` | 12 | none | **a-fixed** |
| `warden/src/tunnel.rs` | `a_dropped_tunnel_is_reopened_and_one_that_never_opened_is_not_kept` | `tunnel::keep` | 3 | none | **a-fixed** |
| `warden/src/tunnel.rs` | `closing_a_kept_tunnel_ends_its_ssh_and_nothing_reopens_it` | `tunnel::close` | 1 | none | **a** |
| `src/act.rs` | `a_second_ask_is_refused_while_the_first_is_running` ×2 | `act::begin` | 3 | none | **a-fixed** |
| `src/act.rs` | `an_id_that_is_not_one_starts_nothing` | `act::begin` | 3 | none | **a-fixed** |
| `src/config.rs` | `saving_never_overwrites_settings_skein_could_not_read` | `save_config` | 6 | none | **a-fixed** |
| `src/fleet/browsers.rs` | `the_browser_limits_take_whole_sizes_and_keep_the_cap_under_the_budget` | `limits_from` | 7 | none | **a-fixed** |
| `src/fleet/browsers.rs` | `a_fill_that_stages_a_link_a_device_or_a_path_escape_is_refused` ×3 | `browsers::verify` | 14 | setgid shielded by expect at :1233 | **a-fixed** |
| `src/fleet/declared.rs` | `the_refusal_names_the_switch_the_settings_pane_draws` | `refuse_if_uncovered` | 1 | none | **a** |
| `src/fleet/start.rs` | `a_box_is_restarted_but_never_repurposed` ×2 | `refuse_a_repurpose` | 1 | none | **a** |
| `src/gitgate/appsetup.rs` | `a_wrong_pair_is_refused_and_the_right_one_is_kept_with_its_install_link` ×2 | `set_up_app` | ~20 | none reachable (id check first) | **a-fixed** |
| `src/gitgate/appsetup.rs` | `a_wrong_pair_is_refused_and_the_right_one_is_kept_with_its_install_link` | `set_up_app` | ~20 | no curl, `github::call_as` "curl is not installed" | **b** |
| `src/gitgate/appsetup.rs` | `a_wrong_pair_is_refused_and_the_right_one_is_kept_with_its_install_link` | `set_up_app` | ~20 | no curl; returns at the pin on App 123 above | **b-covered** |
| `src/gitgate/grants.rs` | `a_grant_list_skein_cannot_read_is_never_written_over_by_an_approval` | `grants::record` | ~10 | flock shielded by earlier record() | **a-fixed** |
| `src/place/run.rs` | `a_crossing_that_misses_its_deadline_takes_its_grandchildren_with_it` | `Place::write` | 8 | none | **a-fixed** |
| `src/place/run.rs` | `a_write_to_a_box_that_never_reads_it_gives_up_instead_of_hanging` ×2 | `Place::write` | 8 | none | **a-fixed** |
| `src/place/run.rs` | `a_failed_write_reports_what_the_sandbox_said` | `Place::write` | 8 | none | **a-fixed** |
| `src/repos/backwards.rs` | `the_old_tip_comes_back_by_the_command_shown_or_the_new_history_is_accepted` | `accept_new_history` | ~14 | git shielded by earlier fetch_mirror unwrap | **a-fixed** |
| `src/repos/local.rs` | `a_master_copy_refused_says_what_to_do_next` | `add_machine_only_repo` | ~30 | git absent (declared for the library) or `git init` past 20s; one message for both until SKEIN-1903, two now, and the deadline is still never an other | **a-timing** |
| `src/repos/local.rs` | `main` | `add_machine_only_repo` | ~30 | none | **a-fixed** |
| `src/repos/local.rs` | `a_one_time_copy_keeps_branches_and_tags_and_no_way_back_to_the_remote` ×2 | `add_machine_only_repo` | ~30 | none | **a-fixed** |
| `src/repos/local.rs` | `a_name_is_never_taken_and_a_kept_master_copy_is_used_again_only_as_it_is` ×3 | `add_machine_only_repo` | ~30 | none | **a-fixed** |
| `src/repos/local.rs` | `a_name_is_never_taken_and_a_kept_master_copy_is_used_again_only_as_it_is` | `add_repo` | ~12 | none | **a-fixed** |
| `src/repos/local.rs` | `a_name_is_never_taken_and_a_kept_master_copy_is_used_again_only_as_it_is` | `ensure_mirror / fetch_mirror` | 5 | none | **a-fixed** |
| `src/sandbox.rs` | `restarting_a_box_of_an_archived_repo_is_refused_before_anything_is_stopped` | `restart_box` | 4 before stop | none | **a-fixed** |
| `src/sandbox.rs` | `starting_a_box_of_an_archived_repo_is_refused_before_the_fleet_is_touched` | `start_box` | ~4 before pin | none | **a-fixed** |
| `src/sandbox.rs` | `destroying_a_box_whose_create_failed_forgets_its_start_and_touches_nothing_in_the_fleet` | `destroy_box` | ~6 | none | **a-fixed** |
| `src/sandbox.rs` | `destroying_takes_the_box_s_own_name_typed` | `destroy_typed_name` | 2 | none | **a-fixed** |
| `src/sandbox.rs` | `a_refused_box_name_or_runtime_names_the_next_step` | `Name::checked` | 1 | none | **a** |
| `src/sandbox.rs` | `a_refused_box_name_or_runtime_names_the_next_step` | `restart_agent_session` | 5 | none | **a-fixed** |
| `src/volume.rs` | `a_move_refuses_rather_than_half_doing_it` ×3 | `volume::migrate` | 8 before carry | none | **a-fixed** |
| `src/volume.rs` | `a_volume_from_a_newer_skein_is_refused` ×2 | `ensure_volume` | ~11 | none | **a-fixed** |
| `src/volume.rs` | `the_volume_you_moved_away_from_does_not_quietly_get_used_again` ×2 | `ensure_volume` | ~11 | none | **a-fixed** |
| `src/volume.rs` | `a_volume_reached_through_a_symlink_is_still_told_apart_from_its_copy` | `ensure_volume` | ~11 | none | **a-fixed** |
| `src/volume.rs` | `a_half_copied_volume_is_refused_rather_than_read` | `ensure_volume` | ~11 | none | **a-fixed** |
| `src/volume.rs` | `a_volume_opened_where_it_was_not_written_refuses_and_says_which_thing_you_meant` ×3 | `ensure_volume` | ~11 | none | **a-fixed** |
| `tests/fleet_launch/swapped.rs` | `a_box_whose_own_directory_was_swapped_for_a_link_is_refused` | `box-session.sh launcher` | 14 | bwrap/tmux off launcher's fixed PATH box-session.sh | **b** |
| `tests/fleet_launch/swapped.rs` | `a_dotfile_link_inside_the_home_is_followed_and_a_foreign_git_directory_is_not_written` | `launcher store warning` | 1 | shielded by success assert | **a-fixed** |
| `tests/fleet_launch/telemetry.rs` | `a_box_runs_without_the_telemetry_plugin_unless_the_fleet_allows_it` | `launcher telemetry` | 2 | none | **a-fixed** |
| `tests/migrate_backup.rs` | `a_cut_file_keeps_its_complete_units_and_a_rerun_resumes` | `skein migrate receive` | ~30 | df pinned by roomy_disk in debug | **a-fixed** |
| `tests/migrate_backup.rs` | `a_flipped_byte_in_a_unit_is_refused` | `skein migrate receive` | ~30 | same | **a-fixed** |
| `tests/migrate_backup.rs` | `a_hostile_bundle_writes_nothing_outside_the_target` | `skein migrate receive` | ~30 | same | **a-fixed** |
| `tests/migrate_backup.rs` | `a_link_from_one_unit_cannot_carry_the_next_unit_outside` | `skein migrate receive` | ~30 | same | **a-fixed** |
| `tests/migrate_backup.rs` | `a_newer_format_is_refused` | `skein migrate receive` | ~30 | none before pin | **a-fixed** |
| `tests/migrate_backup.rs` | `receive_refuses_a_sealed_file_and_names_unseal` | `skein migrate receive` | ~30 | none | **a-fixed** |
| `tests/migrate_fence.rs` | `only_the_owner_can_start_a_box` ×2 | `start_box fenced` | ~20 | none | **a-fixed** |
| `tests/migrate_fence.rs` | `a_named_machine_is_the_name_another_fleet_is_shown` | `name_machine` | 5 | none | **a-fixed** |
| `tests/migrate_fence.rs` | `a_fleet_giving_its_volume_back_starts_no_box` | `start_box held` | ~20 | none before pin: the owner check passes on the fixture's own fleet | **a-fixed** |
| `tests/migrate_rehearsal.rs` | `a_rollback_stops_the_new_fleet_and_a_write_before_the_flip_is_not_lost` | `skein migrate rollback` | ~20 | `write_bundle`'s room for the bundle on the volume (df), pinned by roomy_disk in debug | **a-fixed** |
| `tests/move_repo.rs` | `a_taken_repo_id_or_box_key_is_refused_before_anything_lands` ×2 | `skein receive-repo` | ~30 | none before pin | **a-fixed** |
| `tests/move_repo.rs` | `an_import_onto_a_machine_set_to_hold_no_repos_is_refused` | `skein receive-repo` | ~30 | none | **a-fixed** |
| `tests/move_repo.rs` | `a_different_fleet_root_is_refused` | `skein receive-repo` | ~30 | none | **a-fixed** |
| `tests/move_repo.rs` | `another_format_and_the_other_kind_of_bundle_are_refused` ×2 | `skein receive-repo` | ~30 | none | **a-fixed** |
| `tests/move_repo.rs` | `another_format_and_the_other_kind_of_bundle_are_refused` | `skein migrate receive` | ~30 | none | **a-fixed** |
| `tests/move_repo.rs` | `a_cut_file_registers_nothing_and_the_whole_file_finishes_it` | `skein receive-repo` | ~30 | df pinned in debug | **a-fixed** |
| `tests/server/pair.rs` | `paired_machines_pin_each_others_certificate` ×2 | `pair::hello` | 14 | loopback timing only | **a-fixed** |
| `tests/warden_roundtrip.rs` | `skein_asks_the_warden_a_person_approves_and_sbx_runs_once` | `Warden::look` | 9 | none | **a-fixed** |
| `warden/src/sightings.rs` | `an_empty_fleet_is_not_an_unreadable_one` | `sightings::parse` | 2 | none | **a-fixed** |
| `warden/src/sightings.rs` | `a_daemon_that_does_not_answer_is_an_error_rather_than_a_hang` | `sightings::bounded` | 5 | base tools only | **a-fixed** |
| `warden/src/sightings.rs` | `a_deadline_ends_what_the_command_started_and_not_only_the_command` | `sightings::bounded` | 5 | none | **a-fixed** |
| `src/bin/skein-server/upload.rs` | `an_upload_whose_write_never_confirms_takes_its_grandchildren_with_it` | `Sink::finish_within` | 3 refusals | none | **a-fixed** |
| `src/bin/skein-server/upload.rs` | `an_upload_whose_wait_fails_takes_its_grandchildren_with_it` | `Sink::finish_within` | 3 | none | **a-fixed** |
| `src/doorway.rs` | `descriptors_passed_to_another_process_are_not_taken` ×2 | `descriptor` | 4 refusals | none | **a-fixed** |
| `src/doorway.rs` | `a_start_that_meant_to_pass_a_socket_and_got_it_wrong_is_not_read_as_passing_none` | `descriptor` | 4 | none | **a-fixed** |
| `src/doorway.rs` | `a_descriptor_that_cannot_be_a_door_is_refused_at_the_door` | `adopt` | 5 refusals | none | **a-fixed** |
| `src/doorway.rs` | `the_servers_own_standard_streams_are_never_adopted` | `adopt` | 5 | none | **a-fixed** |
| `src/fleet/create.rs` | `a_fleet_skein_cannot_see_is_not_a_fleet_it_creates` ×2 | `ensure_fleet` | 5 refusals | none | **a-fixed** |
| `src/fleet/depot.rs` | `only_a_relative_link_that_stays_in_its_entry_is_published` | `depot::verify` | 17 | shielded by verify(&good).unwrap() | **a-fixed** |
| `src/fleet/depot.rs` | `a_file_with_a_name_outside_its_entry_is_refused` | `depot::verify` | 17 | setgid dir inherited from $TMPDIR, depot.rs "is setuid or setgid" | **b** |
| `src/fleet/depot.rs` | `a_file_with_a_name_outside_its_entry_is_refused` | `depot::verify` | 17 | setgid `$TMPDIR`; returns at the pin above | **b-covered** |
| `src/fleet/fleetlogin.rs` | `the_share_outcome_has_a_sentence_for_each_arm` | `share_outcome` | 1 | none | **a** |
| `src/fleet/stop.rs` | `the_launcher_report_is_read_by_its_marker_and_not_by_position` | `anchor_from_launch` | 1 | none | **a** |
| `src/fleet/stop.rs` | `an_anchor_that_does_not_match_is_a_dead_box_not_a_different_one` ×4 | `anchor_matches` | 3 | none | **a-fixed** |
| `src/gitgate/identities.rs` | `a_machine_only_repos_identity_gives_its_box_all_of_it_reading_only_or_nothing` ×3 | `set_local_identity` | 9 | none | **a-fixed** |
| `src/gitgate/identities.rs` | `a_machine_only_repos_identity_gives_its_box_all_of_it_reading_only_or_nothing` | `edit_identity` | 12 | none | **a-fixed** |
| `src/gitgate/listing.rs` | `a_new_repository_is_made_under_the_named_org_by_the_token_that_may` ×2 | `create_repo` | 6 | none | **a-fixed** |
| `src/github.rs` | `a_request_that_misses_its_deadline_takes_its_grandchildren_with_it` | `get_json_within` | 11 | none (stand-in curl) | **a-fixed** |
| `src/github.rs` | `an_answer_still_arriving_when_time_runs_out_says_so` | `get_json_within` | 11 | curl absent github.rs; timing github.rs | **b** |
| `src/github.rs` | `a_rate_limit_is_named_rather_than_left_as_a_status_code` | `get_json` | 11 | curl absent github.rs | **b** |
| `src/github.rs` | `a_spent_quota_stops_the_next_call_before_it_leaves_the_process` | `get_json` | 11 | curl absent github.rs | **b** |
| `src/github.rs` | `a_spent_quota_stops_the_next_call_before_it_leaves_the_process` | `get_json` | 11 | no curl; returns at the pin on the first call above | **b-covered** |
| `src/github.rs` | `the_rate_limit_endpoint_passes_through_an_active_hold` | `get_json under hold` | 11 | none | **a-fixed** |
| `src/github.rs` | `a_refusal_that_spent_no_quota_pauses_briefly_instead_of_blacking_out` | `get_json` | 11 | curl absent github.rs | **b** |
| `src/github.rs` | `a_refusal_that_spent_no_quota_pauses_briefly_instead_of_blacking_out` | `get_json` | 11 | no curl; returns at the pin on the first call above | **b-covered** |
| `src/github.rs` | `a_re_measured_hold_that_is_still_spent_refuses_at_githubs_current_reset` | `get_json stale hold` | 11 | no curl, or `/rate_limit` past 10s: `quota()` answers Unknown, and since SKEIN-1903 the refusal says the re-check failed and why | **b** (was **b-open**) |
| `src/github.rs` | `a_connection_that_keeps_dying_is_reported_as_the_connection_and_not_as_github` | `get_json` | 11 | curl absent github.rs | **b** |
| `src/github.rs` | `a_204_with_no_body_is_the_call_having_worked_and_an_empty_200_is_not` | `get_json` | 11 | shielded by earlier send_json panic | **a-fixed** |
| `src/mailbox.rs` | `mail_goes_to_one_box_by_name_and_no_wider_address_is_sent_or_delivered` | `mailbox.sh send` | 11 exits | jq absent mailbox.sh | **b** |
| `src/repos/add.rs` | `a_second_repo_with_the_same_last_segment_is_refused_and_the_first_kept` | `add_repo` | ≥18 | none | **a-fixed** |
| `src/repos/add.rs` | `a_repo_id_with_the_visiting_prefix_is_refused` | `add_repo` | ≥18 | none | **a-fixed** |
| `src/repos/add.rs` | `a_repo_registered_from_a_path_is_refused_and_told_what_to_pass_instead` ×2 | `add_repo` | ≥18 | none | **a-fixed** |
| `src/repos/add.rs` | `a_private_repo_is_added_with_the_token_pasted_for_it_and_no_other_is_saved` ×2 | `add_repo_with_token_with` | ≥18 | none | **a-fixed** |
| `src/repos/add.rs` | `a_token_pasted_over_a_mirror_already_on_disk_is_still_shown_to_the_remote` | `add_repo_with_token_with` | ≥18 | none | **a-fixed** |
| `src/repos/add.rs` | `a_token_for_a_remote_not_on_github_is_refused_before_anything_is_written` | `add_repo_with_token` | ≥18 | none | **a-fixed** |
| `src/repos/add.rs` | `a_repo_added_with_another_repos_token_shares_it_and_leaves_it_safely` | `add_repo_with_token_with → shareable_token` | ≥18 + 5 | curl absent → credentials.rs | **b** |
| `src/repos/fleetgit.rs` | `fleet_side_git_refuses_rather_than_asking_a_terminal_for_a_username` | `ensure_mirror` | 9 | none | **a-fixed** |
| `src/repos/list.rs` | `an_archived_repo_stops_its_boxes_and_starts_none_until_unarchived` | `refuse_if_archived` | 1 | none | **a** |
| `src/repos/list.rs` | `a_move_archives_the_repo_and_records_its_destination_in_one_write` ×2 | `archive_for_move` | 7 | none | **a-fixed** |
| `src/repos/list.rs` | `a_repo_list_skein_cannot_read_is_never_written_over_by_an_add` | `update_repos` | 5 | none | **a-fixed** |
| `src/substrate.rs` | `the_packages_approved_are_the_ones_that_were_on_screen` | `decide` | 6 | none | **a-fixed** |
| `src/substrate.rs` | `a_decision_file_skein_cannot_read_does_not_let_a_request_be_approved_a_second_time` ×2 | `decide` | 6 | none | **a-fixed** |
| `src/substrate.rs` | `a_decision_file_skein_cannot_read_does_not_let_a_request_be_approved_a_second_time` | `install` | 4 | none | **a-fixed** |
| `src/substrate.rs` | `an_install_with_no_recorded_decision_has_nothing_to_install` | `install` | 4 | none | **a-fixed** |
| `src/substrate.rs` | `a_package_manifest_skein_cannot_read_is_never_written_over` | `record → update_json` | 9 | none | **a-fixed** |
| `src/util.rs` | `a_command_that_could_not_run_says_which_way_it_failed` | `run_bounded (no such program)` | 9 | EACCES on unsearchable PATH dir util.rs | **b** |
| `src/util.rs` | `a_command_that_could_not_run_says_which_way_it_failed` | `run_bounded` | 9 | EACCES on PATH; asked only when the pin above matched | **b-covered** |
| `src/util.rs` | `a_command_that_could_not_run_says_which_way_it_failed` | `run_bounded` | 9 | none | **a-fixed** |
| `src/util.rs` | `no_thread_to_read_a_command_is_said_and_the_command_is_stopped` ×3 | `run_bounded` | 9 | none | **a-fixed** |
| `src/util.rs` | `a_deadline_ends_what_the_command_started_and_not_only_the_command` | `run_bounded` | 9 | none | **a-fixed** |
| `src/util.rs` | `a_json_file_that_is_missing_is_not_one_that_is_unreadable` | `read_json_or_why` | 2 | none | **a-fixed** |
| `src/util.rs` | `a_json_file_skein_cannot_read_is_refused_by_update_json_and_taken_only_by_the_lossy_form` | `update_json` | 9 | none | **a-fixed** |
| `tests/fleet_launch/trust.rs` | `the_tree_skein_cloned_is_trusted_and_no_other_path_is` | `box-session.sh trust block` | 2 messages | none | **a-fixed** |
| `tests/fleet_launch/trust.rs` | `a_trusted_root_is_turned_off_at_the_start_and_said_once` | `box-session.sh trust block` | 2 messages | none | **a-fixed** |
| `tests/harness.rs` | `an_unpinned_home_is_refused_rather_than_answered` | `config::skein_home` | 1 | none | **a** |
| `tests/server/requests.rs` | `a_store_is_refused_over_http_and_from_the_cli_and_nothing_is_written` | `skein add --store` | 13 | none | **a-fixed** |
| `tests/server/requests.rs` | `a_server_that_accepts_and_never_answers_fails_the_request_instead_of_hanging_it` | `send_within` | 1 | none | **a** |
| `tests/substrate_request.rs` | `the_shim_a_box_gets_can_actually_reach_the_queue` | `sudo shim → request_package` | 15 exits | jq absent from launcher's forced PATH box-session.sh | **b** |
| `tests/substrate_request.rs` | `the_shim_a_box_gets_can_actually_reach_the_queue` ×2 | `sudo shim` | 15 | none | **a-fixed** |
| `src/bin/skein.rs` | `drop` | `cmd_add` | 3 | none | **a-fixed** |
| `src/bin/skein.rs` | `drop` | `settle_start` | 2 | none | **a-fixed** |
| `src/fleet/containers.rs` | `a_box_cannot_stop_or_remove_another_boxs_containers` ×3 | `docker shim` | 3 | none | **a-fixed** |
| `src/fleet/containers.rs` | `a_prune_reaches_every_box_so_it_asks_first` | `docker shim` | 3 | none | **a-fixed** |
| `src/fleet/containers.rs` | `a_test_that_has_not_named_a_docker_is_refused_the_real_one` | `docker_program` | 1 | none | **a** |
| `src/fleet/limits.rs` | `applying_the_limits_with_places_unlistable_says_so_and_writes_nothing` | `apply_box_limits` | 2 | none | **a-fixed** |
| `src/fleet/limits.rs` | `with_no_cgroup_root_the_launcher_writes_no_cgroup_and_says_so` | `launcher apply_fleet_ceilings` | 4 | none before pin | **a-fixed** |
| `src/fleet/transcript.rs` | `a_conversation_is_never_written_through_a_linked_destination` | `realign_transcript` | 4 | none | **a-fixed** |
| `src/gitgate/credentials.rs` | `a_repo_in_no_identity_is_given_the_token_stored_for_it` ×2 | `mint_token` | 7 | none | **a-fixed** |
| `src/gitgate/credentials.rs` | `a_token_is_shared_only_when_github_says_it_can_push_to_the_new_repo` | `shareable_token` | 5 | curl absent github.rs → credentials.rs | **b** |
| `src/gitgate/credentials.rs` | `a_credential_list_skein_cannot_read_is_never_written_over` | `set_write_credential` | 11 | none | **a-fixed** |
| `src/gitgate/credentials.rs` | `a_refusal_github_puts_a_status_on_is_not_read_as_a_token_without_push` | `check_token` | 1 passthrough of get_json | curl absent github.rs | **b** |
| `src/gitgate/credentials.rs` | `a_token_github_turns_down_is_never_saved_and_the_one_before_keeps_working` | `store_repo_token_checked` | 3 | none (curl absent → Ok, not another refusal; it skips naming that since SKEIN-1903) | **a-fixed** |
| `src/gitgate/credentials.rs` | `a_shared_token_is_replaced_only_by_one_that_pushes_to_every_repo_on_it` | `replace_token_checked` | 5 | none (same, and the same skip) | **a-fixed** |
| `src/gitgate/credentials.rs` | `a_new_token_is_filed_under_the_identity_the_owner_names` ×2 | `set_write_credential_under` | 5+ | none | **a-fixed** |
| `src/gitgate/credentials.rs` | `a_tick_github_turns_down_is_refused_and_the_ticks_before_it_stay` | `check_new_ticks` | 1 | none (curl absent → Ok unchecked, which it skips naming since SKEIN-1903) | **a** |
| `src/jobs/cgroup.rs` | `a_box_that_cannot_have_job_cgroups_says_why_and_makes_none` | `place_with (fake fs)` | 5 | none | **a-fixed** |
| `src/jobs/cgroup.rs` | `a_box_that_cannot_have_job_cgroups_says_why_and_makes_none` ×3 | `place_with` | 5 | none | **a-fixed** |
| `src/place/record.rs` | `a_box_with_no_place_is_refused_by_what_is_wrong` ×2 | `located` | 1 | none | **a** |
| `src/place/record.rs` | `a_box_with_no_place_is_refused_by_what_is_wrong` | `Name::checked` | 1 | none | **a** |
| `src/probes.rs` | `a_settings_file_skein_cannot_parse_is_never_written_over` | `ensure_probe_in` | 8+ | none | **a-fixed** |
| `src/repos/staging.rs` | `an_uploaded_file_lands_inside_its_upload_or_is_refused` | `folder upload` | 17 | none | **a-fixed** |
| `src/repos/staging.rs` | `a_ticket_takes_so_many_bytes_and_files_and_no_more` ×2 | `folder upload` | 17 | none | **a-fixed** |
| `src/repos/staging.rs` | `a_ticket_given_up_is_removed_at_once_unless_it_is_in_hand` ×2 | `forget_folder_upload` | 2 | none | **a-fixed** |
| `src/secret.rs` | `a_credential_outside_private_is_refused_and_nothing_is_written` | `secret::write` | 2+ | none | **a-fixed** |
| `src/source.rs` | `a_source_refuses_a_mode_it_does_not_carry` ×2 | `Reach::new` | 1 | none | **a** |
| `src/tracking.rs` | `a_box_can_claim_somewhere_other_than_its_repo_or_nowhere_at_all` | `set_box_tracking` | 8 | none | **a-fixed** |
| `src/tracking.rs` | `a_connection_in_use_is_not_removed_out_from_under_its_repos` | `remove_connection` | 5 | none | **a-fixed** |
| `src/tracking.rs` | `wiring_a_box_up_refuses_before_it_spends_anything` ×2 | `sync_provision_box` | 12+ | none | **a-fixed** |
| `src/tracking.rs` | `a_failed_registration_installs_no_rules_for_tools_that_are_not_there` | `sync-install.sh` | 5 exits | none (all end at pinned exit) | **a-fixed** |
| `src/tracking.rs` | `a_connection_whose_tokens_are_held_is_not_forgotten` | `remove_connection / forget_connection_token` | 5/3 | none | **a-fixed** |
| `src/tracking.rs` | `only_the_gateway_saying_revoked_counts_as_revoked` | `revocation_outcome` | 1 | none | **a** |
| `src/tracking.rs` | `connections_skein_cannot_read_are_not_overwritten` | `upsert_connection` | 7+ | none | **a-fixed** |
| `src/tracking.rs` | `an_old_token_that_cannot_be_revoked_is_queued_unless_the_gateway_is_the_same` ×2 | `sync_provision_box` | 12+ | none (curl failures carry the pinned wrapper) | **a-fixed** |
| `src/warden_client.rs` | `an_unreachable_warden_names_itself_and_the_fix` | `Warden::look on 127.0.0.1:1` | 8 | only a listener on 127.0.0.1:1, which nothing here runs | **a-fixed** |
| `src/warden_client.rs` | `an_unreachable_warden_names_itself_and_the_fix` | `Warden::look` | 8 | only a listener on 127.0.0.1:1, which nothing here runs | **a-fixed** |
| `src/warden_client.rs` | `a_warden_that_is_not_running_is_told_apart_from_a_stranger_on_its_port` ×4 | `Warden::glance` | 8 | 2s read timeout | **a-timing** |
| `tests/fleet_launch/onboarding.rs` | `an_uncovered_box_is_refused_until_it_is_allowed_and_then_says_so_where_someone_is_looking` ×2 | `start_box` | 10+ | none before pin | **a-fixed** |
| `tests/fleet_launch/onboarding.rs` | `an_uncovered_box_is_refused_until_it_is_allowed_and_then_says_so_where_someone_is_looking` | `skein attach` | 7+ | 120s relaunch timeout | **a-timing** |
| `tests/fleet_launch/onboarding.rs` | `a_box_that_has_a_login_is_never_asked_to_onboard` | `launcher onboarding block` | 1 | none | **a** |
| `tests/fleet_launch/versions.rs` | `a_claude_entry_waits_for_its_typescript_and_is_retested_when_it_arrives` | `test_cli` | 3 | none | **a-fixed** |
| `tests/fleet_launch/versions.rs` | `the_clean_refuses_a_version_in_use` | `versions::clean` | 6+ | none | **a-fixed** |
| `tests/server/fleet.rs` | `a_server_heals_the_fleet_root_it_was_given_and_refuses_when_given_none` | `skein-server startup` | 5 | none | **a-fixed** |
| `tests/skein_job.rs` | `a_bumped_job_says_its_new_place_and_runs_before_the_boxs_earlier_one` ×2 | `skein-job bump` | 8 | 30s exit 75 shielded by code assert | **a-fixed** |
| `warden/src/approval.rs` | `approving_means_typing_the_operation_id` ×2 | `Console::approve` | 4 | none | **a-fixed** |
| `warden/src/approval.rs` | `read` | `Console::approve` | 4 | none | **a-fixed** |
| `warden/src/doer.rs` | `a_withdrawal_that_is_anything_but_a_withdrawal_of_this_sandbox_is_refused` ×2 | `argv_unpublish` | 4 | none | **a-fixed** |
| `warden/src/doer.rs` | `a_publish_that_is_anything_but_one_port_into_this_sandbox_is_refused` | `argv_publish` | 5 | none | **a-fixed** |
| `warden/src/doer.rs` | `a_create_naming_a_sandbox_other_than_the_approved_one_is_refused` ×4 | `argv_create` | 3 | none | **a-fixed** |
| `warden/src/doer.rs` | `a_port_act_on_record_is_borne_out_by_the_listing_or_it_is_not` | `undone (fake sbx)` | 4 | none | **a-fixed** |
| `warden/src/doer.rs` | `a_tunnel_that_is_anything_but_loopback_to_loopback_is_refused` | `argv_tunnel` | 6 | none | **a-fixed** |

## 7. What SKEIN-1903 found in section 5

Each finding was made real and read, rather than taken from section 5.

- **`common::REQUIREMENTS` for the library: a defect, fixed.** `curl` and `openssl` are declared for
  it, `openssl` as a new `common::OPENSSL`. `tests/platform_gates.rs`'s
  `every_binary_that_recognises_a_missing_tool_declares_it` derives the rule from the `NO_<TOOL>`
  constants in `src/testutil/refusal.rs`, so a binary that recognises one must declare its tool.
- **The stale hold: a defect, fixed, and no longer b-open.** `Quota::Unknown` carries why
  `/rate_limit` could not be read, and the refusal says the re-check was tried and why it failed.
  `a_re_check_that_cannot_read_the_quota_says_so_and_why` makes `/rate_limit` answer 502. Without
  `curl` the cause is `NO_CURL`'s words, so the stale-hold pin is now a `pinned_refusal`.
- **The sudo shim's silent 4: a defect, fixed.** The launcher's `jq_will_run` runs `jq` once and
  prints what it said when it will not run. The two request writes and their `mv` no longer send
  their stderr to /dev/null. `tests/substrate_request.rs`'s
  `a_jq_that_is_found_and_will_not_run_is_named_as_the_cause` hands the launcher a `jq` that runs a
  file with no execute bit, through `$BASH_ENV`.
- **`run_bounded`'s fused sentence: a defect, fixed.** It was `util::bounded_output`'s and
  `Place::exec_steps`'s, which both threw away the why that `run_bounded` already gave. Both now
  pass it on behind their label.
- **The debug-only disk reading: not a defect.** `util::test_disk` needs `debug_assertions` on
  purpose: it is what stops a shipped skein being told a false disk. The suite cannot be built
  `--release` at all: the library's tests and `tests/fleet_move.rs` use `place::seam`, which only
  exists under `debug_assertions`. Nothing (CI, `tools/gates.sh`, CONTRIBUTING) runs a release test.
  A hand-run release build of `migrate_backup` alone would read the real `df`. Even then,
  `migrate receive` and `receive-repo` need only the fixture's bundle size, a few KB, and their
  refusals name the free space and the path, so the cause is not hidden.
- **The bootstrap tests' real `sudo -n apt-get`: a defect, fixed.** Three tests ran `bootstrap.sh`
  on a PATH ending in the compile-time one, so a machine without `tmux`, `curl`, `python3`, `jq`
  or `cc` reached apt as root wherever sudo needs no password. They now stand in for all five, and
  the two with no `sudo` of their own get one that refuses and is asserted never asked.
- **`fleet/disk.rs`'s ".skein could not be listed" pin: a defect in the test, fixed.** Its fixture's
  box was an empty directory, and an empty directory is not a box (SKEIN-1242). So the refusal that
  answered was "can see no boxes at all", whose text names `.skein` too. The box has a `tree` now,
  and the pin asks for "`<root>/.skein` could not be listed".
- **The three `credentials.rs` tests: a defect in the tests, fixed.** Without `curl` the save
  succeeds unchecked, and the unchecked mark carries `NO_CURL`'s words. Each test reads it there and
  skips naming it, instead of failing with "a token GitHub turned down was saved".

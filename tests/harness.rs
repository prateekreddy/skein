//! The shared test harness, tested — because everything else in this directory now trusts it.
//!
//! `tests/common/mod.rs` carries two behaviours that a reader has to be able to rely on without
//! reading its source, and both are the kind that fail silently:
//!
//! * a scratch directory removes itself, **except after a failure**, where it is the only evidence
//!   left. Getting the first half wrong fills a contributor's `/var/tmp` — 1,082 directories and
//!   1.6 GB on the box this was found on. Getting the second half wrong is worse: it makes every
//!   failure in this suite undebuggable, and nothing would say so.
//! * a skip announces, and turns into a failure under `$SKEIN_TESTS_NO_SKIP`. That variable is the
//!   whole answer to "was anything skipped in that green run" — `cargo test` captures a passing
//!   test's output, and a skipped test passes, so reading the log cannot be the check. A variable
//!   that quietly stopped being consulted would take the answer with it.

mod common;

use common::Scratch;
use std::path::PathBuf;

/// The ordinary path: the directory goes when the test that made it is done with it.
///
/// **What makes it fail:** a `Drop` for `Scratch` that returns without removing.
#[test]
fn a_scratch_directory_is_removed_when_the_test_that_made_it_passes() {
    let path: PathBuf = {
        let scratch = Scratch::temp("skein-harness-passing");
        std::fs::write(scratch.join("something"), "x").unwrap();
        assert!(
            scratch.join("something").exists(),
            "the fixture never wrote anything, so what this asserts afterwards is about nothing"
        );
        scratch.to_path_buf()
    };
    assert!(
        !path.exists(),
        "{} outlived the test that made it — this is the leak that put 1.6 GB in one box's \
         /var/tmp",
        path.display()
    );
}

/// And the exception, which is the half that matters more.
///
/// A failing test's scratch directory is the box's tree, its logs, and what the fake `sbx`
/// recorded. Tidying it away leaves a failure nobody can look into, so `Drop` keeps it while the
/// thread is panicking.
///
/// **What makes it fail:** a `Drop` that removes unconditionally — which is what
/// `tests/turn_state_probe.rs` and `tests/isolation_bwrap.rs` used to do.
#[test]
fn a_scratch_directory_survives_the_test_that_failed_because_that_is_the_evidence() {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let path = std::panic::catch_unwind(|| {
        let scratch = Scratch::temp("skein-harness-failing");
        std::fs::write(scratch.join("evidence"), "what went wrong").unwrap();
        let path = scratch.to_path_buf();
        // Deliberate: this is the whole point of the test, and it unwinds through `Drop`.
        std::panic::panic_any(path);
    })
    .expect_err("the fixture did not panic, so nothing was proved");
    std::panic::set_hook(hook);
    let path = path
        .downcast::<PathBuf>()
        .expect("the path it panicked with");

    assert_eq!(
        std::fs::read_to_string(path.join("evidence")).unwrap_or_default(),
        "what went wrong",
        "a failing test's scratch directory was swept, so its failure cannot be looked into: {}",
        path.display()
    );
    // This test's own leftovers, once they have been read.
    let _ = std::fs::remove_dir_all(&*path);
}

/// What had to be stopped is stopped either way — only the directory's removal is conditional.
///
/// `tests/fleet_move.rs` is why: its supervisor loops on a file inside the scratch directory, so
/// keeping the directory after a failure and stopping nothing would keep the supervisor restarting
/// the server for ever. Four such processes were found by the leaked-process gate on 2026-08-31.
///
/// **What makes it fail:** a `Drop` that runs the quiesce only on the non-panicking path.
#[test]
fn whatever_a_scratch_had_to_stop_is_stopped_even_when_the_test_failed() {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let path = std::panic::catch_unwind(|| {
        let scratch = Scratch::temp("skein-harness-quiesce").quiesce_with(|root| {
            // Stands in for "remove the loop's exit condition, then kill the tmux server".
            let _ = std::fs::remove_file(root.join("keeps-the-loop-going"));
        });
        std::fs::write(scratch.join("keeps-the-loop-going"), "").unwrap();
        let path = scratch.to_path_buf();
        std::panic::panic_any(path);
    })
    .expect_err("the fixture did not panic, so nothing was proved");
    std::panic::set_hook(hook);
    let path = path
        .downcast::<PathBuf>()
        .expect("the path it panicked with");

    assert!(
        path.exists(),
        "the directory was removed, so this test cannot tell a quiesce that ran from one that did \
         not: {}",
        path.display()
    );
    assert!(
        !path.join("keeps-the-loop-going").exists(),
        "the quiesce did not run on the failing path, so what the fixture started is still running"
    );
    let _ = std::fs::remove_dir_all(&*path);
}

/// A skip is invisible in a green run by construction, and this is what makes it visible.
///
/// `cargo test` captures a passing test's output and a skipped test passes, so grepping a run's log
/// for skip notices cannot work — that is precisely why eighteen of forty skip sites in this suite
/// were silent and nobody noticed. `$SKEIN_TESTS_NO_SKIP` inverts it: every skip becomes a panic,
/// cargo cannot hide a failing test, and a green run under that variable is a proof that nothing was
/// skipped which needs nobody to read anything.
///
/// **What makes it fail:** `common::skip` no longer consulting the variable — or the variable being
/// renamed on one side only.
#[test]
fn a_skip_becomes_a_failure_when_the_run_asked_for_a_run_with_no_skips() {
    let was = std::env::var_os(common::NO_SKIP);
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));

    // The control first: without the variable a skip is an ordinary early return, or every suite on
    // a machine missing one tool would go red.
    std::env::remove_var(common::NO_SKIP);
    let quiet = std::panic::catch_unwind(|| common::skip("a tool this machine does not have"));
    assert!(
        quiet.is_ok(),
        "an ordinary skip panicked, which would make every machine without jq fail this suite"
    );

    std::env::set_var(common::NO_SKIP, "1");
    let loud = std::panic::catch_unwind(|| common::skip("a tool this machine does not have"));
    std::panic::set_hook(hook);
    match was {
        Some(v) => std::env::set_var(common::NO_SKIP, v),
        None => std::env::remove_var(common::NO_SKIP),
    }

    let said = loud
        .expect_err("a skip stayed silent under the variable that exists to forbid silent skips");
    let said = said
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_else(|| "<not a string>".into());
    assert!(
        said.contains("a tool this machine does not have") && said.contains("tests/harness.rs"),
        "the failure has to name the reason and the guard that took it, or it says no more than \
         `ignored` would: {said}"
    );
}

/// **Tests that share a process run one at a time.** They write the process's environment and nothing
/// holds the others off while one does, so under plain `cargo test` this setting is what keeps them
/// apart; `cargo nextest` gives each a process of its own.
///
/// What would make it fail: removing `RUST_TEST_THREADS` from `.cargo/config.toml`, or, in a job
/// `skein-job` runs, taking its `force` away, since the wrapper sets it to the cores it granted.
#[test]
fn tests_that_share_a_process_run_one_at_a_time() {
    assert_eq!(
        std::env::var("RUST_TEST_THREADS").ok().as_deref(),
        Some("1"),
        "`.cargo/config.toml` no longer holds plain `cargo test` to one test at a time"
    );
}

/// The test marker reaches an integration binary — which is the half `cfg!(test)` cannot do.
///
/// The library is compiled once, without `--cfg test`, and every `tests/*.rs` binary links that
/// build: inside `skein::…` here, `cfg!(test)` is false. So the guard in `config::skein_home` rests
/// on `$SKEIN_TEST`, and `$SKEIN_TEST` rests on `.cargo/config.toml`'s `[env]` table. Nothing else
/// in the suite would notice that table being deleted — every test would simply stop being guarded
/// and go on passing, which is the failure this file exists to make impossible for the two
/// behaviours above it.
///
/// **What makes it fail:** removing `SKEIN_TEST` from `.cargo/config.toml`, or renaming it on one
/// side only. (Running the binary by hand rather than through cargo fails it too, and correctly:
/// the marker really is absent there.)
#[test]
fn the_test_marker_arrives_in_a_binary_where_cfg_test_is_false() {
    assert_eq!(
        std::env::var(skein::util::TEST_MARKER).ok().as_deref(),
        Some("1"),
        "${} is not set in this binary — `.cargo/config.toml`'s [env] table is the only thing that \
         sets it, and without it `config::skein_home` answers a test with the real ~/.skein",
        skein::util::TEST_MARKER
    );
    assert!(
        skein::util::in_test(),
        "the marker is set and the library still does not believe it is under test"
    );

    // And the asymmetry itself, measured rather than asserted from memory: with the marker taken
    // away the library stops believing it is under test, which it could not do if its `cfg!(test)`
    // were true in this binary. (`cfg!(test)` written HERE is true — the integration crate is
    // built with it. That is the trap this whole marker exists to step around.)
    std::env::remove_var(skein::util::TEST_MARKER);
    let without = skein::util::in_test();
    std::env::set_var(skein::util::TEST_MARKER, "1");
    assert!(
        !without,
        "the library's own cfg!(test) is true in an integration binary after all — then this \
         marker is unnecessary, and `util::TEST_MARKER`'s reasoning needs rewriting, not deleting"
    );
}

/// **An ambient `$SKEIN_HOME` or `$SKEIN_FLEET_ROOT` never reaches a test.** The refusals below fire
/// only on an unset variable, and inside a skein box `$SKEIN_HOME` is exported and names the
/// owner's live store — so an unpinned test there was answered with it rather than refused, and
/// wrote into it (SKEIN-1213). `.cargo/config.toml` forces both to empty, which both readers treat
/// as unset.
///
/// **What makes it fail:** removing either line from `.cargo/config.toml` — on any machine, since
/// the variable then arrives absent (or ambient), not empty.
#[test]
fn an_inherited_home_or_fleet_root_never_reaches_a_test() {
    for var in ["SKEIN_HOME", "SKEIN_FLEET_ROOT"] {
        assert_eq!(
            std::env::var(var).ok().as_deref(),
            Some(""),
            "${var} did not arrive forced empty — `.cargo/config.toml`'s [env] table is what \
             forces it, and without that a box's own ${var} answers an unpinned test with the \
             live fleet instead of the refusal"
        );
    }
}

/// **No test process is left to find the machine's Docker daemon**, which on a fleet is the live one
/// and which `docker` finds with nothing set: what a test runs, and what a box it starts runs behind
/// its shim, name a place where nothing can be. `tests/fleet_launch/dockershim.rs` starts a box with
/// the second.
///
/// **What makes it fail:** removing either line from `.cargo/config.toml`, or its `force` where the
/// variable is already set.
#[test]
fn the_machines_docker_daemon_never_reaches_a_test() {
    let of = |var: &str| std::env::var(var).unwrap_or_default();
    assert_eq!(of("DOCKER_HOST"), "unix:///dev/null/docker.sock");
    assert_eq!(of("SKEIN_BOX_DOCKER"), common::NO_DOCKER);
}

/// And what the marker buys: an unpinned `$SKEIN_HOME` is refused, not answered.
///
/// On a developer box the fallback resolves through `/boxes/.skein/skein-home` to the fleet's real
/// home, so this is the difference between a fixture writing into a temp directory and writing into
/// live box state (SKEIN-626). Asserted from an integration binary on purpose — the unit-test side
/// of the guard could hold while this side was dead and nothing would say so.
///
/// **What makes it fail:** deleting the `assert!` from `config::skein_home`.
#[test]
fn an_unpinned_home_is_refused_rather_than_answered() {
    let was = std::env::var_os("SKEIN_HOME");
    std::env::remove_var("SKEIN_HOME");
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let answered = std::panic::catch_unwind(skein::config::skein_home);
    std::panic::set_hook(hook);
    if let Some(v) = was {
        std::env::set_var("SKEIN_HOME", v);
    }

    let said = answered.map_err(|e| {
        e.downcast_ref::<String>()
            .cloned()
            .unwrap_or_else(|| "<not a string>".into())
    });
    let said = match said {
        Ok(path) => panic!(
            "an unpinned test was answered with {} instead of being refused",
            path.display()
        ),
        Err(said) => said,
    };
    assert!(
        said.contains("SKEIN_HOME"),
        "the refusal has to name the variable to set, or it tells a contributor nothing: {said}"
    );
}

/// And the same for the fleet root, which is the other half of the same fixture.
///
/// `util::fleet_root` falls back to `/boxes`, which on any machine running skein is the owner's
/// LIVE fleet — so an unpinned test read real boxes' state and disks, and in two measured cases
/// wrote to them: `tests/server.rs` spawned a `skein-server` whose `heal_fleet` rewrote
/// `/boxes/.skein/box-session.sh` (SKEIN-685), and five earlier tests installed uncommitted code
/// onto it (SKEIN-530). `health::tests::a_missing_tool_is_one_fault_and_not_five` merely READ, and
/// passed or failed on how full the real machine's disk was while its message accused the code
/// (SKEIN-690).
///
/// **Both directions, in one test.** The pinned call has to be answered and the unpinned one
/// refused: a check that only ever exercises the pinned path would still pass with the `assert!`
/// deleted, which is the whole failure mode. From an integration binary for the reason the sibling
/// above gives — the unit-test side could hold while this side was dead.
///
/// **What makes it fail:** deleting the `assert!` from `util::fleet_root`.
#[test]
fn an_unpinned_fleet_root_is_refused_rather_than_answered() {
    let was = std::env::var_os("SKEIN_FLEET_ROOT");

    // Pinned: answered, and answered with what it was given.
    std::env::set_var("SKEIN_FLEET_ROOT", "/tmp/a-fixture-fleet");
    assert_eq!(
        skein::util::fleet_root(),
        "/tmp/a-fixture-fleet",
        "a pinned root was not the one handed back, so the refusal below would be the only \
         behaviour this function had left"
    );

    // Unpinned: refused.
    std::env::remove_var("SKEIN_FLEET_ROOT");
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let answered = std::panic::catch_unwind(skein::util::fleet_root);
    std::panic::set_hook(hook);
    if let Some(v) = was {
        std::env::set_var("SKEIN_FLEET_ROOT", v);
    }

    let said = match answered {
        Ok(root) => panic!("an unpinned test was answered with {root} instead of being refused"),
        Err(e) => e
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_else(|| "<not a string>".into()),
    };
    assert!(
        said.contains("SKEIN_FLEET_ROOT"),
        "the refusal has to name the variable to set, or it tells a contributor nothing: {said}"
    );
}

/// And the third guarantee this directory now rests on: a variable a test pins goes back, **even
/// when the test fails.**
///
/// `Scratch` and `skip` above are the two behaviours a reader has to be able to trust without
/// reading the source; `common::env_pins` is the third, and it fails silently in the same way. A
/// test that pins `$SKEIN_HOME` and never puts it back does not fail — it answers the *next* test in
/// the binary that pinned none of its own, and both go green (SKEIN-696). Nothing at the site of
/// either says so.
///
/// **The panicking path is the whole point**, and the happy path proves nothing about it. Every
/// repair of this class in this tree before `Drop` was a `remove_var` on a test's last line, which a
/// failing assertion unwinds straight past — so those tests restored when they passed and leaked
/// when they failed, which is the case where the next test's result is least likely to be believed.
/// The panic here is deliberate and caught; the hook is silenced so it does not read as a failure in
/// the output, and both are put back before any assertion below runs.
///
/// The fixture's own
/// before/after state is pinned through `EnvPins` too, for the same reason the rest of the suite
/// is (SKEIN-723): a bare trailing `remove_var` here would be unwound past by a failing assertion
/// below it, leaking these two names into whatever test runs next in this binary — which would be
/// more than a little ironic in the test that proves that exact remedy.
///
/// **What makes it fail:** emptying `EnvPins`'s `Drop`, or giving it the
/// `if std::thread::panicking() { return }` that `Scratch` above correctly has — for `Scratch` the
/// kept directory is the evidence, and there is no evidence in a leaked variable. Restoring an
/// absent variable as `""` fails the second assertion; dropping the `.rev()` fails the third.
#[test]
fn a_pin_taken_in_an_integration_test_goes_back_when_that_test_panics() {
    let mut outer = common::env_pins();
    outer
        .set("SKEIN_HARNESS_PIN_HELD", "before")
        .set("SKEIN_HARNESS_PIN_TWICE", "before")
        .unset("SKEIN_HARNESS_PIN_ABSENT");

    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let outcome = std::panic::catch_unwind(|| {
        let mut env = common::env_pins();
        env.set("SKEIN_HARNESS_PIN_HELD", "during")
            .set("SKEIN_HARNESS_PIN_ABSENT", "during");
        env.set("SKEIN_HARNESS_PIN_TWICE", "once")
            .set("SKEIN_HARNESS_PIN_TWICE", "twice");
        assert_eq!(
            std::env::var("SKEIN_HARNESS_PIN_HELD").unwrap(),
            "during",
            "the pin did not take, so what this test asserts afterwards is about nothing"
        );
        panic!("as a failing assertion would");
    });
    std::panic::set_hook(hook);
    assert!(outcome.is_err(), "the closure was supposed to unwind");

    assert_eq!(
        std::env::var("SKEIN_HARNESS_PIN_HELD").unwrap(),
        "before",
        "a panicking test leaked its pin — which is the whole class: the next test in this binary \
         is then answered out of a fixture it never asked for"
    );
    assert!(
        std::env::var_os("SKEIN_HARNESS_PIN_ABSENT").is_none(),
        "a variable that was ABSENT came back set — empty is not absent, and every skein reader \
         tests presence"
    );
    assert_eq!(
        std::env::var("SKEIN_HARNESS_PIN_TWICE").unwrap(),
        "before",
        "a variable pinned twice was restored to the intermediate value, not the original"
    );
}

/// Run `git` in `dir` with an identity and the file transport allowed, and hand back its stdout —
/// or fail naming the command, since a fixture that could not be built is not a finding.
fn git_in(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=example",
            "-c",
            "user.email=example@example.invalid",
            "-c",
            "protocol.file.allow=always",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} in {} failed: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// **A fresh worktree is provisioned before the gates judge it, and nothing else is touched**
/// (SKEIN-885).
///
/// The gate runner, not a test harness — but the same kind of thing: everything a lane concludes
/// from a green run trusts it. `git worktree add` leaves every submodule uninitialised, so every
/// lane's first full run failed `submodule-check` about how the tree was made rather than about
/// the change. `tools/gates.sh` now initialises exactly those, and this holds both halves in a
/// throwaway repository: a worktree's never-initialised submodule is checked out, and a submodule
/// deliberately AHEAD of its pin — the documented upgrade window — is left where it is.
///
/// **What makes it fail:** a `provision` that does nothing fails the first assertion; one that runs
/// `git submodule update --init` over every submodule, initialised or not, moves the ahead-of-pin
/// checkout back and fails the second.
#[test]
fn the_gate_runner_checks_out_a_worktrees_uninitialised_submodule_and_moves_no_other() {
    let scratch = Scratch::temp("skein-gates-provision");
    let root = scratch.to_path_buf();
    let upstream = root.join("upstream");
    let main = root.join("main");
    let lane = root.join("lane");
    for d in [&upstream, &main] {
        std::fs::create_dir_all(d).unwrap();
        git_in(d, &["init", "-q"]);
    }
    std::fs::write(upstream.join("a"), "one").unwrap();
    git_in(&upstream, &["add", "a"]);
    git_in(&upstream, &["commit", "-qm", "one"]);
    git_in(
        &main,
        &[
            "submodule",
            "add",
            "-q",
            upstream.to_str().unwrap(),
            "vendored",
        ],
    );
    git_in(&main, &["commit", "-qm", "vendor it"]);
    git_in(&main, &["worktree", "add", "-q", lane.to_str().unwrap()]);
    assert!(
        git_in(&lane, &["submodule", "status"]).starts_with('-'),
        "the fixture's worktree came with its submodule already checked out, so this proves nothing"
    );

    // The file transport is refused by default for submodules; the runner inherits git's config
    // from the environment, so this is how the fixture's own `-c` reaches the git it runs.
    let gates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/gates.sh");
    let provision = |at: &std::path::Path| {
        let out = std::process::Command::new("bash")
            .arg(&gates)
            .arg("--provision")
            .arg(at)
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "protocol.file.allow")
            .env("GIT_CONFIG_VALUE_0", "always")
            .output()
            .expect("bash runs the gate runner");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    let said = provision(&lane);
    let status = git_in(&lane, &["submodule", "status"]);
    assert!(
        status.starts_with(' ') && said.contains("vendored"),
        "a fresh worktree's submodule is still not checked out after the runner provisioned it, \
         so its first gate run fails submodule-check about how it was made: status {status:?}, \
         the runner said {said:?}"
    );

    // Ahead of the pin on purpose, as `git submodule update --remote` leaves it mid-upgrade.
    let checkout = main.join("vendored");
    std::fs::write(checkout.join("a"), "two").unwrap();
    git_in(&checkout, &["commit", "-qam", "two"]);
    let ahead = git_in(&checkout, &["rev-parse", "HEAD"]);
    let said = provision(&main);
    assert_eq!(
        git_in(&checkout, &["rev-parse", "HEAD"]),
        ahead,
        "the runner moved a submodule that was already checked out back to its pin — which undoes \
         the upgrade `src/store/sync/UPSTREAM.md` walks through (it said {said:?})"
    );
}

/// A fresh worktree gets the main checkout's browser packages, so a full run cannot go green with
/// the browser suites skipped while the machine could have run them (SKEIN-1549).
///
/// **What makes it fail:** `provision` not linking fails the first assertion; linking with no
/// package in the main checkout fails the second; dropping the check for something already there
/// puts a link inside a worktree's own `node_modules` and fails the third.
#[test]
fn the_gate_runner_links_browser_packages_only_into_a_worktree_with_none() {
    let scratch = Scratch::temp("skein-gates-browser");
    let root = scratch.to_path_buf();
    let main = root.join("main");
    std::fs::create_dir_all(&main).unwrap();
    git_in(&main, &["init", "-q"]);
    std::fs::write(main.join("a"), "one").unwrap();
    git_in(&main, &["add", "a"]);
    git_in(&main, &["commit", "-qm", "one"]);
    let worktree = |name: &str| {
        let at = root.join(name);
        git_in(&main, &["worktree", "add", "-q", at.to_str().unwrap()]);
        std::fs::create_dir_all(at.join("tests/ui")).unwrap();
        at
    };
    let gates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/gates.sh");
    let provision = |at: &std::path::Path| {
        let out = std::process::Command::new("bash")
            .arg(&gates)
            .arg("--provision")
            .arg(at)
            .output()
            .expect("bash runs the gate runner");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };

    let before_any_package = worktree("none");
    provision(&before_any_package);
    let none = before_any_package.join("tests/ui/node_modules");
    let linked_to_nothing = std::fs::symlink_metadata(&none).is_ok();

    let packages = main.join("tests/ui/node_modules");
    std::fs::create_dir_all(packages.join("playwright")).unwrap();
    std::fs::write(packages.join("playwright/package.json"), "{}").unwrap();

    let fresh = worktree("fresh");
    provision(&fresh);
    assert_eq!(
        std::fs::read_link(fresh.join("tests/ui/node_modules")).ok(),
        std::fs::canonicalize(&main)
            .ok()
            .map(|m| m.join("tests/ui/node_modules")),
        "a fresh worktree was not linked to the main checkout's browser packages"
    );
    assert!(
        !linked_to_nothing,
        "a worktree was linked to a main checkout with no browser packages"
    );

    let own = worktree("own");
    std::fs::create_dir_all(own.join("tests/ui/node_modules")).unwrap();
    provision(&own);
    assert_eq!(
        std::fs::read_dir(own.join("tests/ui/node_modules"))
            .unwrap()
            .count(),
        0,
        "the runner wrote into a worktree's own node_modules"
    );
}

/// A main checkout with one commit and a linked worktree of it, the shape a lane runs in, with
/// both paths canonical — git answers with real paths, and `/var/tmp` may not be one.
fn checkout_and_lane(scratch: &Scratch) -> (std::path::PathBuf, std::path::PathBuf) {
    let root = std::fs::canonicalize(scratch).unwrap();
    let main = root.join("main");
    let lane = root.join("lane");
    std::fs::create_dir_all(&main).unwrap();
    git_in(&main, &["init", "-q"]);
    std::fs::write(main.join("a"), "one").unwrap();
    git_in(&main, &["add", "a"]);
    git_in(&main, &["commit", "-qm", "one"]);
    git_in(&main, &["worktree", "add", "-q", lane.to_str().unwrap()]);
    (main, lane)
}

/// The cargo settings a build in `at` gets, asked the way each caller asks: `gates.sh` by its
/// own `--build-env`, and the python tools through `tools/buildenv.py`. Nothing is inherited
/// from this process — a `cargo test` here carries the caller's `$CARGO_TARGET_DIR`, which
/// would answer for the default this is about — except `explicit`, when given.
fn build_env_of(
    via: &str,
    at: &std::path::Path,
    explicit: Option<&str>,
) -> std::collections::BTreeMap<String, String> {
    let tools = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tools");
    let mut cmd = match via {
        "gates.sh" => {
            let mut c = std::process::Command::new("bash");
            c.arg(tools.join("gates.sh")).arg("--build-env");
            c
        }
        _ => {
            let mut c = std::process::Command::new("python3");
            c.arg(tools.join("buildenv.py"));
            c
        }
    };
    cmd.arg(at)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_PROFILE_DEV_DEBUG");
    if let Some(dir) = explicit {
        cmd.env("CARGO_TARGET_DIR", dir);
    }
    let out = cmd.output().expect("the tool runs");
    assert!(
        out.status.success(),
        "{via} could not say where {} builds: {}",
        at.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// **A lane's gate run builds in the main checkout's `.target`, with the shared debug setting**
/// (SKEIN-1808). Defaulting to the worktree's own `.target` put a second ~7 GB build in three lanes
/// in two days; docs/decisions/build-output-stays-in-the-worktree.md's amendment says where it goes.
///
/// **What makes it fail:** `build_env` falling back to `$root/.target` in every case fails the
/// first assertion; dropping its `CARGO_PROFILE_DEV_DEBUG` line fails the second.
#[test]
fn the_gate_runner_builds_a_linked_worktree_in_the_main_checkouts_target() {
    let scratch = Scratch::temp("skein-gates-target-lane");
    let (main, lane) = checkout_and_lane(&scratch);
    let got = build_env_of("gates.sh", &lane, None);
    assert_eq!(
        got.get("CARGO_TARGET_DIR").map(String::as_str),
        main.join(".target").to_str(),
        "a gate run in a linked worktree builds somewhere other than the main checkout's .target"
    );
    assert_eq!(
        got.get("CARGO_PROFILE_DEV_DEBUG").map(String::as_str),
        Some("line-tables-only"),
        "a lane builds into the shared folder with another debug setting: a second copy there"
    );
}

/// The same default, as the python tool that runs cargo gets it: `coverage-check.py`, run from a
/// lane's own `tools/` with a stub `cargo` that says where it was told to build and fails.
///
/// **What makes it fail:** `buildenv.cargo_env` dropping what `gates.sh` printed, or the tool
/// running cargo without it.
#[test]
fn the_python_tools_build_a_linked_worktree_in_the_main_checkouts_target() {
    let scratch = Scratch::temp("skein-buildenv-lane");
    let (main, lane) = checkout_and_lane(&scratch);
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for dir in ["tools", "docs"] {
        std::fs::create_dir_all(lane.join(dir)).unwrap();
    }
    for file in [
        "tools/gates.sh",
        "tools/buildenv.py",
        "tools/coverage-check.py",
        "docs/coverage-floor.toml",
    ] {
        std::fs::write(lane.join(file), std::fs::read(repo.join(file)).unwrap()).unwrap();
    }
    let bin = scratch.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    common::write_executable(
        bin.join("cargo"),
        "#!/bin/sh\necho \"$CARGO_TARGET_DIR $CARGO_PROFILE_DEV_DEBUG\" >\"$BUILT\"\nexit 1\n",
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let built = scratch.join("built");
    let out = std::process::Command::new("python3")
        .arg(lane.join("tools/coverage-check.py"))
        .arg("rust")
        .env("PATH", &path)
        .env("BUILT", &built)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_PROFILE_DEV_DEBUG")
        .output()
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&built).unwrap_or_default().trim(),
        format!("{} line-tables-only", main.join(".target").display()),
        "coverage-check.py in a linked worktree builds outside the main checkout's .target, or with \
         another debug setting: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The main checkout — and a CI clone, which is one — keeps its own `.target`, and its debug
/// setting is left to the caller.
///
/// **What makes it fail:** `build_env` answering `.target` somewhere else here fails the first
/// assertion; treating every checkout as a linked worktree (its `$own != $common` test dropped)
/// names the same folder, since the parent of a main checkout's `.git` is the checkout, but sets
/// the debug profile, and fails the second.
#[test]
fn a_checkout_that_is_not_a_linked_worktree_keeps_its_own_target() {
    let scratch = Scratch::temp("skein-gates-target-main");
    let (main, _lane) = checkout_and_lane(&scratch);
    for via in ["gates.sh", "buildenv.py"] {
        let got = build_env_of(via, &main, None);
        assert_eq!(
            got.get("CARGO_TARGET_DIR").map(String::as_str),
            main.join(".target").to_str(),
            "{via}: the main checkout no longer builds in its own .target"
        );
        assert_eq!(
            got.get("CARGO_PROFILE_DEV_DEBUG"),
            None,
            "{via}: the main checkout's debug setting was chosen for it"
        );
    }
}

/// An explicit `$CARGO_TARGET_DIR` wins everywhere, unchanged, for both callers.
///
/// **What makes it fail:** `build_env` deriving before it checks the caller's value.
#[test]
fn an_explicit_cargo_target_dir_always_wins() {
    let scratch = Scratch::temp("skein-gates-target-explicit");
    let (main, lane) = checkout_and_lane(&scratch);
    let explicit = scratch.join("elsewhere");
    let explicit = explicit.to_str().unwrap();
    for via in ["gates.sh", "buildenv.py"] {
        for at in [&main, &lane] {
            let got = build_env_of(via, at, Some(explicit));
            assert_eq!(
                got.get("CARGO_TARGET_DIR").map(String::as_str),
                Some(explicit),
                "{via} in {}: an explicit CARGO_TARGET_DIR was overridden",
                at.display()
            );
        }
    }
}

/// Every `skein-server` a test starts is told the warden is somewhere nothing listens, and both ways
/// to start one keep it from the same things of this machine's and of the person's.
///
/// A server asks the warden at every start (SKEIN-1130), and one with no `$SKEIN_WARDEN` asks the
/// default address: the owner's warden on any machine running one. So the pins are read off the two
/// commands `tests/common` hands out, which are the only way a test starts the binary. The browser
/// suites' harness pins its own.
///
/// **What makes this fail**: the warden's pin gone, or either helper losing one the other has, as
/// the git ones were missing behind a doorway.
#[test]
fn every_skein_server_a_test_starts_is_pinned_away_from_this_machine() {
    let pins = |started: std::process::Command| -> std::collections::BTreeMap<_, _> {
        started
            .get_envs()
            .map(|(name, value)| (name.to_owned(), value.map(|v| v.to_owned())))
            .collect()
    };
    let direct = pins(common::skein_server());
    assert_eq!(
        direct.get(std::ffi::OsStr::new("SKEIN_WARDEN")),
        Some(&Some(common::NO_WARDEN.into())),
        "a test's skein-server is not kept from the real warden"
    );
    assert_eq!(
        pins(common::skein_server_behind("python3", ["-c", "pass"])),
        direct,
        "a server behind a doorway is not kept from what one started directly is"
    );
}

/// What a failing test keeps is there for a day, and what a killed one left is not.
///
/// **What makes this fail**: the sweep not asking for the mark, which is how each test's evidence
/// went with the next test, or the mark counting for ever.
#[test]
fn a_directory_a_failing_test_kept_outlives_the_next_tests_sweep() {
    let scratch = Scratch::temp("skein-harness-kept");
    let made = scratch.join("made");
    std::fs::create_dir_all(&made).unwrap();
    let kept = {
        let made = made.clone();
        std::thread::spawn(move || {
            let _evidence = Scratch::at(&made, "skein-evidence");
            panic!("a test that fails, on purpose");
        })
    };
    assert!(kept.join().is_err());
    let evidence = made.join(format!("skein-evidence-{}", std::process::id()));
    assert!(evidence.is_dir(), "a failing test kept nothing");

    // A run that is over: a process that has been waited for.
    let mut over = std::process::Command::new("true").spawn().unwrap();
    let pid = over.id();
    over.wait().unwrap();
    // A root is swept once a process, so each question has one of its own.
    let swept = |root: &str, age: std::time::Duration| {
        let root = scratch.join(root);
        let (kept, left) = (
            root.join(format!("skein-evidence-{pid}")),
            root.join(format!("skein-killed-{pid}")),
        );
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::create_dir_all(&left).unwrap();
        for file in std::fs::read_dir(&evidence).unwrap().flatten() {
            let to = kept.join(file.file_name());
            std::fs::copy(file.path(), &to).unwrap();
            let when = std::time::SystemTime::now() - age;
            std::fs::File::options()
                .write(true)
                .open(&to)
                .unwrap()
                .set_modified(when)
                .unwrap();
        }
        common::sweep_abandoned(&root);
        assert!(!left.exists(), "what a killed run left was not removed");
        kept.exists()
    };
    let day = std::time::Duration::from_secs(24 * 3600);
    assert!(
        swept("today", std::time::Duration::ZERO),
        "the next test's sweep removed what a failing test had just kept"
    );
    assert!(!swept("old", 2 * day), "kept for ever");
}

/// Any program run through a counting `PATH` is counted, once, and still runs.
///
/// **What makes this fail**: wrapping a list of programs instead of what is there: `timeout` and
/// `sudo` were on none, so a tick could have forked either unseen.
#[test]
fn a_counting_path_counts_a_program_nobody_listed() {
    let scratch = Scratch::exec("skein-harness-counting");
    let real = std::env::var("PATH").unwrap();
    common::counting_path(&scratch.join("bin"), &real);
    let log = scratch.join("log");
    let run = |program: &str, args: &[&str]| {
        std::process::Command::new(scratch.join("bin").join(program))
            .args(args)
            .env("PATH", scratch.join("bin"))
            .env("SKEIN_REAL_PATH", &real)
            .env("SKEIN_SPAWN_LOG", &log)
            .output()
            .unwrap()
    };
    let out = run("timeout", &["5", "echo", "ran"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "ran\n");
    assert!(run("sbx", &["ls"]).status.success(), "sbx is a stand-in");
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "timeout\nsbx\n");
}

/// Copy `from` into `to`, skipping symlinks and any directory named in `leave_out` at the top.
fn copy_tree(from: &std::path::Path, to: &std::path::Path, leave_out: &[&str]) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let kind = entry.file_type().unwrap();
        if kind.is_symlink() || leave_out.iter().any(|l| name == *l) {
            continue;
        }
        if kind.is_dir() {
            copy_tree(&entry.path(), &to.join(&name), &[]);
        } else {
            std::fs::copy(entry.path(), to.join(&name)).unwrap();
        }
    }
}

/// A repository holding this tree's `src/`, `tests/` and `tools/` — everything `noskip-check`
/// derives its scope from (the manifest went when its `members` line stopped being read,
/// SKEIN-1935) — with no `tests/ui` at all, so Playwright's chromium is absent here
/// whatever this machine has: the browser tier is FORCED to be one this machine cannot host. Its
/// `tools/gates.sh` is this one with the gate list cut down to `noskip-check`, the one gate that
/// judges a skip, so a FULL run — header, receipt, verdict — takes seconds rather than hours.
/// Returns the repository and a no-skip log in which `browser_suites` skipped once.
fn one_gate_repo(scratch: &Scratch) -> (std::path::PathBuf, std::path::PathBuf) {
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo = scratch.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q"]);
    std::fs::write(repo.join("README"), "a stub\n").unwrap();
    git_in(&repo, &["add", "README"]);
    git_in(&repo, &["commit", "-qm", "stub"]);
    copy_tree(&here.join("src"), &repo.join("src"), &[]);
    copy_tree(&here.join("tests"), &repo.join("tests"), &["ui"]);
    copy_tree(&here.join("tools"), &repo.join("tools"), &["__pycache__"]);

    let gates = std::fs::read_to_string(here.join("tools/gates.sh")).unwrap();
    let start = gates
        .find("\ngates() {\n")
        .expect("tools/gates.sh has a gates() list")
        + 1;
    let end = start + gates[start..].find("\n}\n").expect("the list closes") + 3;
    let stubbed = format!(
        "{}gates() {{\n  printf '%s\\n' \"noskip-check|yes|python3 tools/noskip-check.py\"\n}}\n{}",
        &gates[..start],
        &gates[end..]
    );
    assert!(
        !stubbed.contains("\"fmt|yes|") && stubbed.contains("\"noskip-check|yes|"),
        "the gate list was not cut down, so this would run every gate"
    );
    let at = repo.join("tools/gates.sh");
    crate::common::write_executable(&at, stubbed);

    let log = scratch.join("noskip.log");
    std::fs::write(
        &log,
        "SKEIN_TESTS_NO_SKIP=1 — a run made for tests/harness.rs\n\
         \x20   Starting 1 test across 1 binary\n\
         \x20       FAIL [   0.010s] (1/1) skein::browser_suites a_browser_suite\n\
         \x20 stderr ───\n\
         \x20   thread 'a_browser_suite' panicked at tests/browser_suites.rs:10:5:\n\
         \x20   SKIPPED at tests/browser_suites.rs:10: Playwright's chromium is not installed\n\
         \n\
         \x20    Summary [   0.010s] 1 test run: 0 passed, 1 failed, 0 skipped\n",
    )
    .unwrap();
    (repo, log)
}

/// One run of the stub's `tools/gates.sh` with `args`, its own log directory, the no-skip log
/// handed over, and `allow` as `$SKEIN_GATES_ALLOW_SKIP`. `(exit code, stdout+stderr, receipt)`.
fn gate_run(
    scratch: &Scratch,
    repo: &std::path::Path,
    log: &std::path::Path,
    name: &str,
    args: &[&str],
    allow: Option<&str>,
) -> (Option<i32>, String, String) {
    gate_run_loaded(scratch, repo, log, name, args, allow, None)
}

/// [`gate_run`] with `$SKEIN_LOADAVG_FILE` pointed at `loadavg`, a file of `/proc/loadavg`'s shape,
/// or removed — so an inherited one never decides what another test's run reads.
fn gate_run_loaded(
    scratch: &Scratch,
    repo: &std::path::Path,
    log: &std::path::Path,
    name: &str,
    args: &[&str],
    allow: Option<&str>,
    loadavg: Option<&std::path::Path>,
) -> (Option<i32>, String, String) {
    let logs = scratch.join(format!("logs-{name}"));
    let mut cmd = std::process::Command::new("bash");
    cmd.arg(repo.join("tools/gates.sh"))
        .args(args)
        .current_dir(repo)
        .env("GATE_LOGS", &logs)
        .env("SKEIN_NOSKIP_FROM", log)
        .env("CARGO_TARGET_DIR", scratch.join("target"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("RUNNER_TEMP", scratch.path())
        .env_remove("GITHUB_STEP_SUMMARY")
        .env_remove("SKEIN_GATES_ALLOW_SKIP")
        // What a run inherits is what this is about: a stray receipt must not reach `run`.
        .env("SKEIN_GATES_RECEIPT", scratch.join("stray-receipt"));
    if let Some(allow) = allow {
        cmd.env("SKEIN_GATES_ALLOW_SKIP", allow);
    }
    match loadavg {
        Some(at) => cmd.env(common::LOADAVG_FILE, at),
        None => cmd.env_remove(common::LOADAVG_FILE),
    };
    let out = cmd.output().expect("bash runs the gate runner");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let receipt = std::fs::read_to_string(logs.join("receipt")).unwrap_or_default();
    (out.status.code(), said, receipt)
}

/// **A full gate run fails when a tier skips, unless the skip was allowed out loud** (SKEIN-1555).
///
/// cb262d49 reached master red because a full run went green with `browser_suites` skipped: it
/// was a tier the machine could not host, and such a skip was report-only. Here the browser tier is
/// forced to be one (the stub has no `tests/ui`) and its skip is in the run.
///
/// **What makes it fail:** `judge_tiers` returning nothing fails the first assertion; dropping the
/// `allow-skip` line from the receipt fails the second, and an unquoted reason, which `--verify`
/// then counts as a gate line because it ends in `ok`, fails the third; reporting an unused allow
/// silently fails the fourth.
#[test]
fn a_full_gate_run_fails_on_a_skipped_tier_unless_an_allow_names_it_with_a_reason() {
    let scratch = Scratch::temp("skein-gates-noskip");
    let (repo, log) = one_gate_repo(&scratch);

    let (code, said, receipt) = gate_run(&scratch, &repo, &log, "bare", &[], None);
    assert!(
        code == Some(1)
            && said.contains("the `browser_suites` tier skipped")
            && receipt.contains("skip browser_suites REFUSED"),
        "a full run with the browser tier skipped and no allow did not fail naming the tier \
         (exit {code:?}): {said}\nreceipt:\n{receipt}"
    );

    let reason = "no chromium in this stub, and that is ok";
    let (code, said, receipt) = gate_run(
        &scratch,
        &repo,
        &log,
        "allowed",
        &[],
        Some(&format!("browser_suites:{reason}; harness: it never skips")),
    );
    assert!(
        code == Some(0)
            && receipt.contains(&format!("allow-skip browser_suites \"{reason}\""))
            && receipt.contains(&format!(
                "skip browser_suites allowed, 1 test(s) skipped: \"{reason}\""
            ))
            && said.contains(&format!(
                "skip browser_suites allowed, 1 test(s) skipped: \"{reason}\""
            )),
        "a full run whose skipped tier was allowed did not pass with the tier and the reason in \
         its receipt and its output (exit {code:?}): {said}\nreceipt:\n{receipt}"
    );

    let stream = scratch.join("allowed.out");
    std::fs::write(&stream, &said).unwrap();
    let verified = std::process::Command::new("bash")
        .arg(repo.join("tools/gates.sh"))
        .arg("--verify")
        .arg(&stream)
        .output()
        .unwrap();
    assert!(
        verified.status.success(),
        "the allowed run's own output does not verify as one whole run: {}",
        String::from_utf8_lossy(&verified.stdout)
    );

    assert!(
        receipt.contains("skip harness allow unused, the tier did not skip: \"it never skips\""),
        "an allow for a tier that did not skip was accepted without a word: {receipt}"
    );
}

/// **A full run is refused where cargo has not the subcommand a gate begins with** (SKEIN-2121): the
/// suite runs under `cargo nextest`, which a machine with cargo need not have, and a gate that never
/// started reads as a red.
///
/// **What makes it fail:** the check of cargo's subcommands dropped from `tools/gates.sh`: the run
/// goes on, prints the gate as FAILED and exits 1. Reading `cargo --list` in colour, as it
/// prints where `CARGO_TERM_COLOR=always` (CI's), finds none of its names, and the second half fails.
#[test]
fn a_full_gate_run_is_refused_where_cargo_lacks_a_gates_subcommand() {
    let scratch = Scratch::temp("skein-gates-subcommand");
    let (repo, log) = one_gate_repo(&scratch);
    let at = repo.join("tools/gates.sh");
    let whole = std::fs::read_to_string(&at).unwrap();
    let with = |name: &str, command: &str| {
        let gates = whole.replace(
            "\"noskip-check|yes|python3 tools/noskip-check.py\"",
            &format!("\"asks|yes|{command}\""),
        );
        assert_ne!(gates, whole, "the stub's gate was not replaced");
        let coloured = gates.replacen('\n', "\nexport CARGO_TERM_COLOR=always\n", 1);
        crate::common::write_executable(&at, coloured);
        gate_run(&scratch, &repo, &log, name, &[], None)
    };

    let (code, said, _) = with("absent", "cargo no-such-subcommand run");
    assert!(
        code == Some(5)
            && said.contains("cargo has no `no-such-subcommand`")
            && !said.contains("FAILED\n"),
        "a gate whose cargo subcommand is not installed was run (exit {code:?}): {said}"
    );
    let (code, said, _) = with("present", "cargo fmt --version");
    assert_eq!(code, Some(0), "a subcommand cargo has was refused: {said}");
}

/// **A red on a starved machine says so, and stays a red** (SKEIN-942).
///
/// The stub's one gate fails — the browser tier skipped with no allow, as in the test above — once
/// with the load a fixture file far above any machine's line and once far below every machine's.
/// The machine is never made busy: `$SKEIN_LOADAVG_FILE` is the seam.
///
/// # What makes it fail
///
/// - `step` no longer calling `starved_note`, or `load_now` reading `/proc/loadavg` whatever
///   `$SKEIN_LOADAVG_FILE` says: the starved run has no `STARVED:` line, and the first assertion
///   fires.
/// - the starved branch taken whatever the peak: the quiet run says `STARVED:`, the second.
/// - a starved red turned into a pass (exit 0, or the gate's line read `ok`): the first assertion,
///   which asks for exit 1 and the FAILED line beside the sentence.
/// - the peak left out of the receipt: the receipt half of either assertion.
#[test]
fn a_red_on_a_starved_machine_says_so_and_is_still_a_red() {
    let scratch = Scratch::temp("skein-gates-starved");
    let (repo, log) = one_gate_repo(&scratch);
    let starved = scratch.join("loadavg-starved");
    let quiet = scratch.join("loadavg-quiet");
    std::fs::write(&starved, "100000.00 100000.00 100000.00 9/999 1\n").unwrap();
    std::fs::write(&quiet, "0.00 0.00 0.00 1/999 1\n").unwrap();

    let (code, said, receipt) =
        gate_run_loaded(&scratch, &repo, &log, "starved", &[], None, Some(&starved));
    assert!(
        code == Some(1)
            && said.contains("noskip-check")
            && said.contains("FAILED")
            && said.contains("STARVED: the load peaked at 100000.00 on ")
            && receipt.contains("gate noskip-check FAILED")
            && receipt.contains("load noskip-check peak 100000.00 on "),
        "a red on a starved machine did not stay a red with the starved sentence beside it \
         (exit {code:?}): {said}\nreceipt:\n{receipt}"
    );

    let (code, said, receipt) =
        gate_run_loaded(&scratch, &repo, &log, "quiet", &[], None, Some(&quiet));
    assert!(
        code == Some(1)
            && !said.contains("STARVED")
            && said.contains("load: peaked at 0.00 on ")
            && receipt.contains("load noskip-check peak 0.00 on "),
        "a red on a quiet machine was excused as starved, or did not say the machine kept up \
         (exit {code:?}): {said}\nreceipt:\n{receipt}"
    );
}

/// **A gate run by name, as CI runs every gate, says what the machine's load was under its red,
/// and nothing else about it changes** (SKEIN-1911).
///
/// `tools/gates.sh run <name>` used to `exec` the gate, so the sentence `step` prints under a red
/// never reached CI. Here the stub's `noskip-check` is run by name on a no-skip log holding a test
/// that failed by an ordinary assertion, which it fails on, once with a fixture load far above any
/// machine's line and once far below; and on a log in which every test passed once more, which must
/// print nothing new. The machine is never made busy: `$SKEIN_LOADAVG_FILE` is the seam.
///
/// # What makes it fail
///
/// - `run` going back to `exec`, or not calling `starved_note` under a red: the starved run has no
///   `STARVED:` line, and the first assertion fires.
/// - the starved branch taken whatever the peak: the quiet run says `STARVED:`, the second.
/// - the gate's own exit status replaced (exit 0, or `run`'s own 2), or its output swallowed: the
///   exit code or the gate's `not by skipping` line in the first two.
/// - the line printed under a green too: the third.
/// - `starved_note` writing to a receipt `run` does not have — the stray one `gate_run_loaded`
///   hands it: the last.
#[test]
fn a_gate_run_by_name_says_whether_the_machine_was_starved_under_its_red() {
    let scratch = Scratch::temp("skein-gates-starved-byname");
    let (repo, _) = one_gate_repo(&scratch);
    // Not the skipped log `one_gate_repo` writes: a skip in a run handed over by name fails it
    // (SKEIN-2009), so the green below needs a run in which nothing skipped.
    let passed = scratch.join("noskip-passed.log");
    std::fs::write(
        &passed,
        "SKEIN_TESTS_NO_SKIP=1 — a run made for tests/harness.rs\n\
         \x20   Starting 1 test across 1 binary\n\
         \x20       PASS [   0.010s] (1/1) skein::harness a_passing_test\n\
         \x20    Summary [   0.010s] 1 test run: 1 passed, 0 skipped\n",
    )
    .unwrap();
    let broken = scratch.join("noskip-broken.log");
    std::fs::write(
        &broken,
        "SKEIN_TESTS_NO_SKIP=1 — a run made for tests/harness.rs\n\
         \x20   Starting 1 test across 1 binary\n\
         \x20       FAIL [   0.010s] (1/1) skein::harness a_broken_test\n\
         \x20 stderr ───\n\
         \x20   thread 'a_broken_test' panicked at tests/harness.rs:10:5:\n\
         \x20   assertion failed: broken\n\
         \n\
         \x20    Summary [   0.010s] 1 test run: 0 passed, 1 failed, 0 skipped\n",
    )
    .unwrap();
    let starved = scratch.join("loadavg-starved");
    let quiet = scratch.join("loadavg-quiet");
    std::fs::write(&starved, "100000.00 100000.00 100000.00 9/999 1\n").unwrap();
    std::fs::write(&quiet, "0.00 0.00 0.00 1/999 1\n").unwrap();
    let by_name = &["run", "noskip-check"];

    let (code, said, _) = gate_run_loaded(
        &scratch,
        &repo,
        &broken,
        "byname-starved",
        by_name,
        None,
        Some(&starved),
    );
    assert!(
        code == Some(1)
            && said.contains("a_broken_test failed, and not by skipping")
            && said.contains("STARVED: the load peaked at 100000.00 on "),
        "a red from a gate run by name did not stay that gate's red with the starved sentence \
         under it (exit {code:?}): {said}"
    );

    let (code, said, _) = gate_run_loaded(
        &scratch,
        &repo,
        &broken,
        "byname-quiet",
        by_name,
        None,
        Some(&quiet),
    );
    assert!(
        code == Some(1)
            && said.contains("a_broken_test failed, and not by skipping")
            && !said.contains("STARVED")
            && said.contains("load: peaked at 0.00 on "),
        "a red from a gate run by name on a quiet machine was excused as starved, or did not say \
         the machine kept up (exit {code:?}): {said}"
    );

    let (code, said, _) = gate_run_loaded(
        &scratch,
        &repo,
        &passed,
        "byname-green",
        by_name,
        None,
        Some(&starved),
    );
    assert!(
        code == Some(0) && !said.contains("while this gate ran"),
        "a green from a gate run by name printed a load reading, which only a red carries \
         (exit {code:?}): {said}"
    );

    assert!(
        !scratch.join("stray-receipt").exists(),
        "a gate run by name wrote its load into an inherited receipt, which `run` has none of"
    );
}

/// An allow that does not say why is refused before any gate runs — and `run noskip-check`, the
/// form CI calls, fails on the skipped tier with no allow to consult: a run handed over by name
/// fails on every skip (SKEIN-2009), where it used to report this one and pass.
///
/// **What makes it fail:** accepting an entry with no reason (or no `:`) fails the first assertion;
/// handed-over skips returned to report-only fails the second, which asks for exit 1 and the
/// gate's own line naming the skip as one in a handed-over run.
#[test]
fn an_allow_without_a_reason_is_refused_and_a_gate_run_by_name_fails_on_a_skip() {
    let scratch = Scratch::temp("skein-gates-noskip-refused");
    let (repo, log) = one_gate_repo(&scratch);

    for allow in [
        "browser_suites",
        "browser_suites:",
        "browser_suites:   ",
        ":a reason",
    ] {
        let (code, said, receipt) = gate_run(&scratch, &repo, &log, "noreason", &[], Some(allow));
        assert!(
            code == Some(2) && receipt.is_empty() && said.contains("<tier>:<reason>"),
            "SKEIN_GATES_ALLOW_SKIP={allow:?} was not refused before the run (exit {code:?}): \
             {said}"
        );
    }

    let (code, said, _) = gate_run(
        &scratch,
        &repo,
        &log,
        "byname",
        &["run", "noskip-check"],
        None,
    );
    assert!(
        code == Some(1)
            && said.contains("tests/browser_suites.rs:10 skipped in a handed-over run")
            && !said.contains("reported, not counted"),
        "`tools/gates.sh run noskip-check`, which CI calls, did not fail on a skip in a tier this \
         machine cannot host (exit {code:?}): {said}"
    );
}

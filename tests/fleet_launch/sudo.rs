//! Every `sudo` the launcher runs is non-interactive and never waits for a password, and a
//! child that was killed is reported as killed.

use super::*;

// -------------------------------------------------------------------------------------------------
// The launcher's `sudo` calls refuse rather than wait (SKEIN-555)
// -------------------------------------------------------------------------------------------------
//
// A `sudo` with no `-n`, on a machine whose sudo wants a password, blocks on a prompt nobody is
// watching: nobody is at a terminal when the launcher runs, so the box never starts.

/// Drive the real cgroup work with a `sudo` that wants a password, and watch it not wait.
///
/// The launcher's cgroup work is `skein box-cgroup` (`fleet::boxcgroup`, SKEIN-1518), so this runs
/// the binary itself, `--ceilings`, with `PATH` holding only a stub `sudo` that blocks on a read
/// exactly where the real one blocks on a password. The tree it is named is under a plain file,
/// so every direct write fails, for root as for anyone, and each reaches `sudo`.
///
/// **The named change that makes it fail is the `-n` dropped from `fleet::boxcgroup`'s `sudo`**:
/// the stub then blocks and the binary never finishes. The control runs the stub without `-n` and
/// asserts it does NOT finish, so a run where the stub could not have blocked — an stdin already at
/// EOF, a stub that never got on PATH — fails on the control rather than passing on both halves,
/// which is the only way a timing assertion like this can be trusted.
#[test]
fn the_launchers_sudo_never_waits_for_a_password() {
    let scratch = Scratch::temp("skein-sudo-it");
    let stub_dir = scratch.path().join("bin");
    fs::create_dir_all(&stub_dir).unwrap();
    let stub = stub_dir.join("sudo");
    crate::common::write_executable(
        &stub,
        // `printf` and not `echo`, because `echo -n` is the shell eating the very flag under test.
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$STUB_LOG"
if [ "$1" = -n ]; then
  # The real one refuses here, with status 1 and "sudo: a password is required". 0, so that the
  # caller carries on to its remaining calls instead of stopping at the first refusal — the point
  # is what it does NOT do, which is wait.
  exit 0
fi
: > "$STUB_BLOCKED"
read -r _password
exit 0
"#,
    );
    let not_a_dir = scratch.path().join("cgroup");
    fs::write(&not_a_dir, "").unwrap();

    // ---- skein as it stands: every call refuses at once ----
    let log = scratch.path().join("calls.log");
    let blocked = scratch.path().join("blocked");
    let mut child = Command::new(env!("CARGO_BIN_EXE_skein"))
        .args(["box-cgroup", "--ceilings"])
        // The stub directory ALONE: there is no path by which the machine's real sudo can be
        // reached from here, which is what makes this safe to run anywhere.
        .env("PATH", &stub_dir)
        .env("SKEIN_CGROUP_ROOT", &not_a_dir)
        .env("SKEIN_BOXES_CGROUP", "")
        .env("SKEIN_FLEET_LIMITS", "skein=1000M/900M")
        .env("SKEIN_FLEET_GUARANTEES", "")
        .env("STUB_LOG", &log)
        .env("STUB_BLOCKED", &blocked)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("skein box-cgroup");
    let finished = wait_for(&mut child, Duration::from_secs(20));
    let calls = fs::read_to_string(&log).unwrap_or_default();
    assert!(
        finished.on_its_own(),
        "skein box-cgroup {finished}. What this test is about is that it does not WAIT for a \
         password, which in a real launch is a box start that never finishes. Calls so \
         far: {calls:?}"
    );
    assert!(
        !blocked.exists(),
        "a call reached the stub without -n, so the stub blocked: {calls:?}"
    );
    // The boxes' parent and the containers' cgroup, each made and handed its controllers — so the
    // work really ran rather than falling out early. A Docker unit on this machine would make it
    // the rootless tree's two calls instead.
    let seen: Vec<&str> = calls.lines().collect();
    assert!(
        seen.len() == 4 || seen.len() == 2,
        "expected two sudo calls for each cgroup made: {seen:?}"
    );
    assert!(
        seen.iter().all(|c| c.starts_with("-n ")),
        "a call reached sudo with -n somewhere other than first among sudo's own options: {seen:?}"
    );

    // ---- the control: the same stub, asked without the flag, must hang ----
    let log = scratch.path().join("sabotage.log");
    let blocked = scratch.path().join("sabotage-blocked");
    let mut child = Command::new(&stub)
        .args(["mkdir", "-p"])
        .arg(scratch.path().join("x"))
        .env("PATH", &stub_dir)
        .env("STUB_LOG", &log)
        .env("STUB_BLOCKED", &blocked)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the stub");
    // Wait for the stub to say it is blocking, so that a slow box cannot pass this by being slow.
    let reached = poll_for(|| blocked.exists(), Duration::from_secs(20));
    assert!(
        reached,
        "the stub sudo was never reached without -n, so the control proves nothing about the half \
         above: {:?}",
        fs::read_to_string(&log).unwrap_or_default()
    );
    // **The assertion that used to accuse the wrong thing** (SKEIN-901). Written as
    // `assert!(!wait_for(..))` it says "a sudo with no -n returned anyway" about a child that was
    // SIGKILLed by a sibling test's teardown just as readily as about one that really did return,
    // and those are opposite diagnoses. Naming which ending happened costs nothing.
    let blocking = wait_for(&mut child, Duration::from_secs(2));
    assert!(
        matches!(blocking, Ended::No),
        "the control child {blocking}. If it exited, a sudo with no -n returned anyway, this stub \
         cannot block, and the first half of this test passes for a reason that has nothing to do \
         with -n"
    );
    // Closing its stdin is the EOF the stub's `read` is waiting for, so nothing is left running.
    drop(child.stdin.take());
    let unwound = wait_for(&mut child, Duration::from_secs(20));
    assert!(
        unwound.on_its_own(),
        "the control {unwound} after its stdin closed, rather than unwinding"
    );
}

/// How a child ended within `budget`, or that it did not — because "still running" and "killed" and
/// "returned" are three different findings and a `bool` reports two of them as one (SKEIN-901).
///
/// A child that EXITED because the thing under test let it, and a child that was KILLED by something
/// else on this box, are indistinguishable to "is it still running" — and the assertion below names
/// only the first. When the second happened here, the message sent the reader to look at `sudo -n`
/// and at box load; the cause was a SIGKILL from a sibling test's teardown four directories away,
/// and it cost about an hour of looking for a load flake that does not exist.
///
/// **The distinction is free**, which is the whole argument for making it: the `ExitStatus` is
/// already in hand, and `ExitStatusExt::signal()` is `Some(9)` for a killed child and `None` for one
/// that exited on its own. Nothing is waited for that was not already waited for.
#[derive(Debug)]
enum Ended {
    /// Still running when the budget ran out.
    No,
    /// Ran to completion on its own, with this status code.
    Exited(i32),
    /// Ended by a signal. **Something outside this test killed it**, so whatever the test was about
    /// to conclude from the ending is about that killer and not about the code under test.
    Killed(i32),
}

impl Ended {
    /// Did it end *of its own accord* — which is what every caller that wants "it returned" means,
    /// and what a bare "is it still running" quietly answers `true` to for a corpse.
    fn on_its_own(&self) -> bool {
        matches!(self, Ended::Exited(_))
    }
}

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ended::No => write!(f, "was still running when the budget ran out"),
            Ended::Exited(code) => write!(f, "exited on its own with status {code}"),
            Ended::Killed(signal) => write!(
                f,
                "was KILLED by signal {signal} — something outside this test ended it, and nothing \
                 here is evidence about the behaviour under test. On this box that has meant a \
                 sibling test's teardown: see `fixture_processes`, which exempts a live descendant \
                 of this process for exactly that reason"
            ),
        }
    }
}

fn wait_for(child: &mut std::process::Child, budget: Duration) -> Ended {
    use std::os::unix::process::ExitStatusExt;
    let mut status = None;
    poll_for(
        || match child.try_wait() {
            Ok(Some(s)) => {
                status = Some(s);
                true
            }
            _ => false,
        },
        budget,
    );
    match status {
        None => Ended::No,
        // `signal()` first and not `code()` first: a killed child's `code()` is `None`, so a match
        // written the other way round reports every kill as an unknown exit status.
        Some(s) => match s.signal() {
            Some(signal) => Ended::Killed(signal),
            None => Ended::Exited(s.code().unwrap_or(-1)),
        },
    }
}

/// **A child that was killed does not read as one that returned** (SKEIN-901).
///
/// Both endings, because one alone proves nothing. Reporting every ended child as `Killed` would
/// satisfy the first half and fail the second; reporting every one as `Exited` — which is what the
/// `bool` this replaced effectively did, since it said only "not running any more" — fails the
/// first. And each child is asserted to be RUNNING before it is ended, so the ending being reported
/// on is the one this test caused rather than a spawn that never happened (SKEIN-833).
///
/// `sleep` with a bounded argument rather than an unbounded blocker, so a failure between the spawn
/// and the kill cannot leave this test's own orphan behind.
#[test]
fn a_killed_child_is_reported_as_killed_and_not_as_having_returned() {
    let mut killed = Command::new("sleep")
        .arg("400")
        .spawn()
        .expect("a child to kill");
    let running = wait_for(&mut killed, Duration::from_millis(200));
    let killed_pid = killed.id();
    killed.kill().expect("SIGKILL it by pid — never a pattern");
    let after_kill = wait_for(&mut killed, Duration::from_secs(20));

    let mut returns = Command::new("/bin/true")
        .spawn()
        .expect("a child that ends");
    let after_exit = wait_for(&mut returns, Duration::from_secs(20));

    assert!(
        matches!(running, Ended::No),
        "pid {killed_pid} {running} before anything killed it, so what is asserted below is not \
         about a kill at all"
    );
    assert!(
        matches!(after_kill, Ended::Killed(9)),
        "a child this test SIGKILLed itself came back as `{after_kill:?}`. A reader of that is \
         sent to look at the code under test for an ending that something outside it caused"
    );
    assert!(
        !after_kill.on_its_own(),
        "a killed child answers `on_its_own`, so every caller that asks whether the thing under \
         test returned is answered `yes` by a corpse: {after_kill:?}"
    );
    assert!(
        matches!(after_exit, Ended::Exited(0)) && after_exit.on_its_own(),
        "a child that ran to completion came back as `{after_exit:?}`, so the kill above is \
         reported as a kill only because nothing is ever reported as an exit"
    );
    assert!(
        after_kill.to_string().contains("KILLED by signal 9")
            && !after_kill.to_string().contains("exited"),
        "the message a failing assertion would print does not say which ending it saw: {after_kill}"
    );
}

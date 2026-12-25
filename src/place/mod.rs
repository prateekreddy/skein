//! Where a box's work actually happens, and the one way to reach it.
//!
//! A box is an identity: a name, a branch, a repo, a conversation. *Where it runs* is a separate
//! thing. skein's original model fused them — one sbx sandbox per box, named after the box — so
//! "the box" and "the sandbox" were the same string in six different helpers, and every feature
//! that touched a box hardcoded that assumption.
//!
//! [`Place`] separates them. `place_of(box)` is a lookup, not an identity, and every call into a
//! box goes through [`Place::exec`] / [`Place::write`] / [`Place::bytes`]. That is the whole point:
//! changing what backs a box — several boxes sharing one sandbox, each with its own HOME, tree and
//! cgroup — became a change to `place_of` rather than a sweep through every feature.
//!
//! There are two shapes, and the address says which one it is rather than skein guessing:
//!
//! - [`Where::Shared`] — a box inside the fleet's sandbox, in its own bwrap namespace. **This is
//!   the only shape a box has**: `place_of` resolves a box name to this or to nothing at all.
//!   Memory is a pool the boxes share instead of N reservations that sum, and `/tmp` and `$HOME`
//!   have to be made private deliberately, because a shared VM does not hand them over.
//! - [`Where::SandboxItself`] — a whole sandbox, addressed as itself: no box inside it to enter,
//!   because the address IS the sandbox. In practice that is the fleet's own sandbox, which is how
//!   [`crate::fleet`] provisions the thing the boxes then live in. It is also the shape skein's
//!   original per-box microVMs had, and the reason [`Place::unreachable_from_fleet`] exists: an
//!   address of this shape naming a sandbox *other than* the one this process stands in is one
//!   that in-fleet skein has no way to reach.
//!
//! ## Layout
//!
//! One file per question, and this one is wiring and the test seam: every name that resolved as
//! `crate::place::X` before the split still does, through the `pub use` of each file below, at the
//! visibility it had. `seam` stays here, where `place::seam` has always been. Tests sit in a
//! `mod tests` beside the code they test.

use crate::config::skein_home;
use crate::config::*;
use crate::util::valid_name;
use crate::util::*;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

/// **The test seam for fleet-scope execution** — and the shape of it is the whole point (SKEIN-592).
///
/// # Why this exists
///
/// A fixture that wants to stand in for what a fleet-scope script runs used to do it by putting a
/// fake `sbx` on `$PATH`. There is no `sbx` hop — the script runs on this machine — so the fake is
/// bypassed and the *real* command runs. `tests/resize_rules.rs` read this box's live Docker
/// volumes that way and named three belonging to other people's work. That path only read;
/// resize's other arm destroys a sandbox and copies a volume, and the distance between the two is
/// one branch.
///
/// **The reach of that has grown since, which is an argument for this seam rather than against
/// it.** The test above got to the hopless path by declaring the in-fleet deployment; a run that
/// declared nothing took the `sbx` hop and the fake caught it. SKEIN-521 deleted the host-driven
/// alternative, so there is nothing left to declare and no run that hops — every fleet-scope
/// script now runs straight at this machine, and a fixture that forgets this seam reaches the real
/// one by default.
///
/// The `$PATH` route cannot be reopened to fix it. Fleet-scope scripts run under [`Place::shell`]'s
/// **fixed** PATH, which is ISO-1: `~/.local/bin` is bound read-write into every box on a shared
/// uid, so a box that drops a `sudo` there would otherwise have it run at fleet scope. That is a
/// property to keep, not to trade for testability.
///
/// # What makes this safe, stated as a property rather than a hope
///
/// **Nothing a running box can set selects it.** Not an environment variable, not a `$PATH` entry,
/// not a file, not a config key. The substitution is installed by *calling a Rust function in this
/// process*, which is something only this program's own test code can do — and a box is on the
/// other side of a process boundary from all of it. An env-var-driven hook would be ISO-1 deleted
/// and re-spelled under a new name: the property ISO-1 buys is that a box cannot change what a
/// fleet-scope script resolves to, and a hook a box could set is exactly that property gone.
///
/// **And a shipped skein has no seam at all.** The module is behind `debug_assertions`, which
/// `bootstrap.sh` turns off — it builds `--release` (`bootstrap.sh`, `cargo build --release`). In
/// that binary [`taken`] is a function returning `None` with nothing behind it: no static, no lock,
/// no branch on anything.
///
/// Both halves are about what this module may *contain*, which no test can run: keep it free of
/// anything a box can set.
#[cfg(debug_assertions)]
pub mod seam {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    /// Given the argv a fleet-scope command would have run, the argv to run instead. `None` is **"this
    /// test was not told about that command"**: nothing runs, the command is answered as a failure,
    /// and the test fails with the command printed when its [`Installed`] is dropped (SKEIN-2081).
    /// A stand-in that answered yes to whatever it did not know let a restart break unseen.
    ///
    /// So a test names what it expects: a command that does nothing with [`nothing`], one that is to
    /// run for real with [`as_asked`]. A rewrite rather than a replacement of the whole execution, so
    /// the timeout, the output capture and the exit-code handling stay exactly the ones production uses.
    pub type Substitute = Box<dyn Fn(&[String]) -> Option<Vec<String>> + Send + Sync>;

    struct Stand {
        answer: Substitute,
        unexpected: Arc<Mutex<Vec<String>>>,
    }

    static INSTALLED: Mutex<Option<Stand>> = Mutex::new(None);

    /// Whatever a stand-in that panicked left: a test may plant one, and the next still installs its
    /// own.
    fn standing() -> std::sync::MutexGuard<'static, Option<Stand>> {
        INSTALLED.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Put a substitution in place until the returned guard is dropped.
    ///
    /// A guard rather than a bare `install`/`clear` pair: a test that panics between them would
    /// leave the substitution in place for whatever ran next in the same process, which is the same
    /// shape of cross-test leak as an environment variable nobody put back.
    pub fn install(answer: Substitute) -> Installed {
        let unexpected = Arc::new(Mutex::new(Vec::new()));
        *standing() = Some(Stand {
            answer,
            unexpected: unexpected.clone(),
        });
        Installed { unexpected }
    }

    /// The substitution for a test that reaches a crossing only on the way to something else: each
    /// command one of `acts` names succeeds, silently, having done nothing. With no acts, the test
    /// says that nothing crosses.
    ///
    /// An act is a few words that only that command holds, not its text, with ` … ` between words
    /// that stand apart in it. The ones many tests share are named once, in
    /// `src/testutil/crossings.rs`.
    pub fn expecting(acts: &'static [&'static [&'static str]]) -> Installed {
        install(Box::new(move |argv| nothing(argv, acts)))
    }

    /// Whether one of `acts` names this command, as [`expecting`] says.
    pub fn asks(argv: &[String], acts: &[&[&str]]) -> bool {
        let holds = |script: &String, act: &str| {
            let mut rest = Some(script.as_str());
            for words in act.split(" … ") {
                rest = rest
                    .and_then(|r| r.split_once(words))
                    .map(|(_, after)| after);
            }
            rest.is_some()
        };
        acts.iter()
            .copied()
            .flatten()
            .any(|act| argv.iter().any(|script| holds(script, act)))
    }

    /// The answer of a [`Substitute`] to a command that is to succeed having done nothing, if one of
    /// `acts` names it.
    pub fn nothing(argv: &[String], acts: &[&[&str]]) -> Option<Vec<String>> {
        asks(argv, acts).then(|| vec![NOTHING.to_string()])
    }

    /// The answer of a [`Substitute`] to a command that is to run as it is.
    pub fn as_asked(argv: &[String]) -> Option<Vec<String>> {
        Some(argv.to_vec())
    }

    /// What [`nothing`] answers with, for [`taken_as`] to turn into a script that does nothing. **A
    /// write is read to the end and thrown away, not met with `:`** (SKEIN-1168):
    /// [`super::Place::write`] sends its body from a thread of its own, and a `:` that has already
    /// exited leaves that thread writing into a pipe nobody holds, so the write fails. Only the write
    /// is drained: a `cat` stood in for a command that is handed no body would wait on whatever stdin
    /// its caller gave it.
    const NOTHING: &str = "skein-seam-does-nothing";

    /// Removes the substitution on drop, and fails the test if a command it did not name was asked
    /// for. At the drop and not at the command, because the code that asked may be on another thread,
    /// or may take a failure in its stride.
    pub struct Installed {
        unexpected: Arc<Mutex<Vec<String>>>,
    }

    impl Drop for Installed {
        fn drop(&mut self) {
            *standing() = None;
            let asked = std::mem::take(&mut *self.unexpected.lock().unwrap());
            // A test that is failing already has said so, and each command is in its output.
            if !asked.is_empty() && !std::thread::panicking() {
                panic!(
                    "{} the test's stand-in was not told of. If it is meant, name it there:\n{}",
                    match asked.len() {
                        1 => "a command crossed that".to_string(),
                        n => format!("{n} commands crossed that"),
                    },
                    asked.join("\n\n")
                );
            }
        }
    }

    /// What production asks: is this argv being stood in for?
    pub fn taken(argv: &[String]) -> Option<Vec<String>> {
        taken_as(argv, ":")
    }

    /// [`taken`], for a command that is sent a body on its stdin — [`super::Place::write`]'s.
    pub fn taken_writing(argv: &[String]) -> Option<Vec<String>> {
        taken_as(argv, "cat >/dev/null")
    }

    /// `idle` is the script that does nothing in this command's place.
    fn taken_as(argv: &[String], idle: &str) -> Option<Vec<String>> {
        let held = standing();
        let stand = held.as_ref()?;
        let script = |s: &str| Some(vec!["sh".to_string(), "-c".into(), s.into()]);
        match (stand.answer)(argv) {
            Some(answer) if answer == [NOTHING] => script(idle),
            Some(answer) => Some(answer),
            None => {
                let command = argv.join(" ");
                eprintln!("skein: a command this test's stand-in was not told of: {command}");
                stand.unexpected.lock().unwrap().push(command);
                script("echo 'the stand-in of this test was not told of this command' >&2; exit 97")
            }
        }
    }

    /// Is there a stand-in at all — which is **not** the question [`taken`] answers.
    ///
    /// `taken` answers for one command, and [`super::may_change_this_machine`] has none to ask about.
    pub fn installed() -> bool {
        standing().is_some()
    }

    static REAL: AtomicUsize = AtomicUsize::new(0);

    /// **This process means its fleet-scope commands to run**, so [`super::Place::spawning`] does
    /// not refuse them, until the returned guard is dropped.
    ///
    /// The declared exemption from that guard, and it exists because two shapes carry
    /// `$SKEIN_TEST` and cannot install a substitution:
    ///
    /// * **A skein spawned by a test harness.** `src/bin/skein.rs` and
    ///   `src/bin/skein-server/main.rs` both say this in `main`. A `skein-server` started by
    ///   `tests/server/` or by `tests/ui/harness/server.mjs` inherits the marker from cargo's
    ///   `[env]` table — correctly, because [`crate::config::skein_home`] and
    ///   [`crate::util::fleet_root`] must still refuse it an unpinned path (SKEIN-685) — but a
    ///   [`Substitute`] is a Rust closure and the test that would write one is on the other side
    ///   of a process boundary. What keeps that server inside its fixture is the root it was
    ///   handed, which is what those two guards are for.
    /// * **A suite whose subject IS the real command.** `tests/fleet_launch/` starts a box in a
    ///   fixture fleet and asserts it is usable; standing in for the crossing would delete what it
    ///   proves.
    ///
    /// Said by CALLING SOMETHING rather than by setting a variable, for [`install`]'s reason: a
    /// variable is settable by the very test the guard exists for, and by a box besides.
    pub fn real_crossings() -> Real {
        REAL.fetch_add(1, Ordering::SeqCst);
        Real
    }

    /// Takes the exemption away again on drop.
    pub struct Real;

    impl Drop for Real {
        fn drop(&mut self) {
            REAL.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Has this process declared its crossings real? See [`real_crossings`].
    pub fn meant() -> bool {
        REAL.load(Ordering::SeqCst) > 0
    }
}

/// **May this process change the machine it runs on, past the paths its caller named?** Its `/etc`,
/// its packages, its Docker daemon, its filesystem's quotas, its cockpit's port, its person's home:
/// what no `$SKEIN_HOME` or `$SKEIN_FLEET_ROOT` moves, so a test that has pinned both still reaches
/// it (`docs/decisions/tests-never-reach-a-live-fleet.md`).
///
/// Yes in a skein that is not a test's. **A test's skein may not**: a test process, or a server or
/// command one started, which [`seam::real_crossings`] says is real in every other way. A test that
/// has installed a stand-in ([`seam::install`]) may, since what runs is then the test's own.
///
/// The one question for all of them, so a place that changes the machine asks it rather than
/// deciding again what a test is.
pub fn may_change_this_machine() -> bool {
    !crate::util::in_test() || seam::installed()
}

/// The seam's absence, in a build that ships. Every call is compiled away.
#[cfg(not(debug_assertions))]
pub mod seam {
    #[inline(always)]
    pub fn taken(_argv: &[String]) -> Option<Vec<String>> {
        None
    }

    #[inline(always)]
    pub fn taken_writing(_argv: &[String]) -> Option<Vec<String>> {
        None
    }

    #[inline(always)]
    pub fn installed() -> bool {
        false
    }

    /// A shipped skein is never a test harness, so its crossings are real by construction and the
    /// declaration is a value rather than a state. `main` still calls [`real_crossings`], because
    /// one `main` for both builds is the point of compiling this module away rather than the calls.
    #[inline(always)]
    pub fn meant() -> bool {
        true
    }

    #[inline(always)]
    pub fn real_crossings() -> Real {
        Real
    }

    pub struct Real;
}

mod address;
mod argv;
mod crossing;
mod record;
mod run;
mod session;
mod way;

pub use address::*;
pub use crossing::*;
pub use record::*;
pub use run::*;
pub use session::*;
pub use way::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// **A test's skein may not change the machine, even one that has said its crossings are real**,
    /// as every server and command a test starts does; one whose crossings are stood in for may.
    ///
    /// What makes it fail: the question answered from [`seam::meant`], or not from
    /// [`crate::util::in_test`].
    #[test]
    fn a_tests_skein_may_not_change_the_machine() {
        let _g = crate::testutil::env_lock();
        assert!(!may_change_this_machine());
        {
            let _real = seam::real_crossings();
            assert!(!may_change_this_machine());
        }
        let _stood_in = seam::expecting(&[]);
        assert!(may_change_this_machine());
    }

    /// The seam actually stands in — otherwise keeping it closed guards nothing.
    ///
    /// "Nothing can reach it" is cheap to satisfy by having it not work at all, so this drives a
    /// real fleet-scope `exec` through the substitution and reads back what the substitute printed.
    #[test]
    fn the_seam_stands_in_for_what_a_fleet_scope_command_would_have_run() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        std::env::set_var("SKEIN_FLEET_ROOT", dir.join("fleet"));
        std::env::set_var("SKEIN_HOME", dir.join("home"));

        let here = sandbox_itself("skein-fleet");
        let installed = seam::install(Box::new(|_argv: &[String]| {
            Some(vec![
                "sh".to_string(),
                "-c".into(),
                "printf %s the-substitute".into(),
            ])
        }));
        let stood_in = here
            .exec("echo the-real-thing", std::time::Duration::from_secs(20))
            .expect("the substitute did not run");
        assert_eq!(stood_in, "the-substitute", "the seam did not stand in");
        drop(installed);

        // And it is gone again once the guard is dropped, which is what stops one test's
        // substitution from being the next test's world.
        //
        // **Asked of the seam rather than by running the command again**, which is what this used
        // to do: it ran `echo the-real-thing` with nothing installed, before and after, and
        // compared the two. Both of those are now refused — `Place::spawning` will not run a
        // fleet-scope command for real in a test process (SKEIN-530) — and refusing them is
        // correct, because "it runs for real when nothing stands in" is a property of PRODUCTION
        // and the two spawns only ever demonstrated it here by being harmless. What the drop has
        // to leave behind is an empty seam, and that is asked directly, in one assertion that
        // cannot pass for having run something innocuous.
        assert!(
            !seam::installed() && seam::taken(&["sh".to_string()]).is_none(),
            "dropping the guard left the substitution in place"
        );

        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// **A command that does nothing lets a write succeed, whatever the timing** (SKEIN-1168).
    ///
    /// [`Place::write`] sends its body from a thread of its own, and a stand-in that exits without
    /// reading it closes the pipe under that thread. A body larger than any pipe buffer can never all
    /// be accepted unread, so this fails every time against a stand-in that does not drain.
    ///
    /// What would make it fail: a write answered with `:`, as a command is.
    #[test]
    fn a_write_that_does_nothing_reads_its_body_rather_than_breaking_the_pipe() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let _crossing = seam::expecting(&[&["cat > /dev/null"]]);

        let here = sandbox_itself("skein-fleet");
        let body = vec![b'x'; 4 << 20];
        here.write("cat > /dev/null", &body, Duration::from_secs(20))
            .expect("a write that does nothing failed");
    }

    /// **A command the test did not name fails the test and is printed** (SKEIN-2081), a command and
    /// a write alike, though the code that asked went on without it; and it is not run. One it did
    /// name is answered and fails nothing.
    ///
    /// What would make it fail: an unnamed command answered with success, or let run; or the guard
    /// dropped without a word about it.
    #[test]
    fn a_command_the_test_did_not_name_fails_it_and_is_printed() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let here = sandbox_itself("skein-fleet");
        let wait = Duration::from_secs(20);
        let mark = dir.join("ran");

        let named = seam::expecting(&[&["the-named-one"]]);
        assert_eq!(here.exec("the-named-one", wait), Ok(String::new()));
        drop(named);

        let guard = seam::expecting(&[&["the-named-one"]]);
        let touch = format!("touch {}", sh_quote(&mark.to_string_lossy()));
        assert!(here.exec(&touch, wait).is_err());
        assert!(here.write("the-new-write", b"body", wait).is_err());
        assert!(!mark.exists(), "a command the test did not name was run");
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(guard)));
        std::panic::set_hook(hook);
        let said = failed.expect_err("the test was not failed");
        let said = said.downcast_ref::<String>().expect("words");
        assert!(
            said.contains(&touch) && said.contains("the-new-write"),
            "{said}"
        );
        assert!(!seam::installed());
    }
}

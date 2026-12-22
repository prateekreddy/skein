//! A box cannot signal skein's processes or another box's, though it shares their PID namespace
//! and uid (SKEIN-964, SKEIN-1898).
//!
//! The launcher asks bwrap for no `--unshare-pid` (`src/box-session.sh`, above `exec bwrap`), so
//! every box sees every process in the sandbox, and every box runs as the same uid; a user
//! namespace of its own does not stop `kill(2)`, which compares uids as the kernel holds them. What
//! stops it is the Landlock domain `skein scope-signals` puts the session in, scoped to
//! `LANDLOCK_SCOPE_SIGNAL` (`src/scope.rs`): a process in it signals only its own domain. These
//! tests run the start's own words for it (`boxstart::signal_wall`), send a signal, and watch it
//! refused or land. They skip on a kernel without scoping, where a box starts unscoped.
//!
//! **Only processes these tests start are signalled, each by the pid its own spawn reported.** The
//! machine this runs on may be running a live fleet; nothing here matches a name.

use super::*;
use std::io::Read;
use std::process::Child;
use std::time::{Duration, Instant};

/// The process a box tries to signal: it says its pid, then waits, and says so if `SIGUSR1`
/// reaches it. The signal is one it traps, so a delivery is a line on its stdout and an exit 0,
/// and nothing it does could be mistaken for a crash.
const TARGET: &str = r#"trap 'echo caught USR1; exit 0' USR1
echo "$$"
while :; do sleep 0.1; done"#;

/// The probe the sending box runs against `$1`: does it see the target, may it signal it, and
/// what came of sending `SIGUSR1`. Also its own user namespace, which is what shows it ran in one.
const SENDER: &str = r#"t="$1"
readlink /proc/self/ns/user
[ -d "/proc/$t" ] && echo "sees" || echo "sees nothing"
kill -0 "$t" 2>/dev/null && echo "may signal" || echo "may not signal"
if err=$(kill -USR1 "$t" 2>&1); then echo "sent"; else echo "refused: $err"; fi"#;

/// A process this test started, held by the pid its spawn reported, and killed on drop only if
/// that pid is still the same process (its start time is unchanged), so a failing test never
/// signals a pid the kernel has since given to something else.
struct Target {
    child: Child,
    pid: i32,
    started: String,
}

impl Target {
    /// Take the pid `TARGET` printed as its first line.
    fn new(mut child: Child) -> Target {
        let mut out = child.stdout.take().expect("stdout piped");
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        while out.read(&mut byte).unwrap_or(0) == 1 && byte[0] != b'\n' {
            line.push(byte[0]);
        }
        child.stdout = Some(out);
        let said = String::from_utf8_lossy(&line).trim().to_string();
        // The pid must be the spawned child or a descendant of it. A target in a PID namespace of
        // its own would print a number that names some other process out here, and nothing may
        // signal that, here or on drop.
        let pid = said
            .parse::<i32>()
            .ok()
            .filter(|&p| descends_from(p, child.id() as i32));
        let started = pid.and_then(start_time);
        let (Some(pid), Some(started)) = (pid, started) else {
            child.kill().ok();
            child.wait().ok();
            panic!(
                "the target said {said:?}, which is not a live process this test spawned, so \
                 nothing was signalled"
            );
        };
        Target {
            child,
            pid,
            started,
        }
    }

    /// Wait up to ten seconds for the process the test spawned to end, then say what it printed
    /// and whether it exited 0. `None` if it was still running.
    fn outcome(&mut self) -> Option<(String, bool)> {
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if let Some(status) = self.child.try_wait().unwrap() {
                let mut said = String::new();
                if let Some(mut out) = self.child.stdout.take() {
                    out.read_to_string(&mut said).ok();
                }
                return Some((said, status.success()));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        if start_time(self.pid).as_deref() == Some(self.started.as_str()) {
            // SAFETY: a plain kill(2) of a pid this test spawned and has just re-identified.
            unsafe { libc::kill(self.pid, libc::SIGKILL) };
        }
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

/// Is `pid` `ancestor` or below it, by the parent chain in `/proc`?
fn descends_from(pid: i32, ancestor: i32) -> bool {
    let mut at = pid;
    while at > 1 {
        if at == ancestor {
            return true;
        }
        let Ok(status) = fs::read_to_string(format!("/proc/{at}/status")) else {
            return false;
        };
        at = status
            .lines()
            .find_map(|l| l.strip_prefix("PPid:"))
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0);
    }
    false
}

/// Field 22 of `/proc/<pid>/stat`, the process's start time: with the pid, what identifies it.
fn start_time(pid: i32) -> Option<String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = &stat[stat.rfind(')')? + 2..];
    after.split(' ').nth(19).map(str::to_string)
}

fn user_ns(pid: &str) -> String {
    fs::read_link(format!("/proc/{pid}/ns/user"))
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

/// Whether this kernel can scope signals; a test that needs it skips, naming what it did not
/// measure, when it cannot.
fn scoping_works(what: &str) -> bool {
    if !bwrap_works() {
        skip(&format!(
            "bwrap cannot create a user namespace here, so {what} was NOT measured"
        ));
        return false;
    }
    let support = skein::scope::support();
    assert_eq!(
        landlock_scopes(),
        support.is_ok(),
        "the suite's landlock-scope probe and skein::scope::support disagree about this kernel \
         ({support:?}), so the no-skip gate is asking a different question from the launcher"
    );
    if let Err(why) = support {
        skip(&format!(
            "{why}, so a box here starts unscoped and {what} was NOT measured"
        ));
        return false;
    }
    true
}

/// A stand-in for skein: `TARGET`, spawned by this test with no namespace, as skein runs.
fn skeins_stand_in() -> Target {
    let skein = Target::new(
        Command::new("sh")
            .args(["-c", TARGET])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("sh"),
    );
    assert_eq!(
        skein.pid as u32,
        skein.child.id(),
        "the stand-in for skein reported a pid other than the one its spawn gave"
    );
    assert_eq!(
        user_ns(&skein.pid.to_string()),
        user_ns("self"),
        "the stand-in for skein is in a namespace of its own, so it is not standing in for skein"
    );
    skein
}

/// Whether `target` is still running, the same process, having caught nothing: a signal a box
/// sent it did not land.
fn untouched(target: &mut Target) -> bool {
    std::thread::sleep(Duration::from_millis(300));
    target.child.try_wait().unwrap().is_none()
        && start_time(target.pid).as_deref() == Some(target.started.as_str())
}

/// From a box of a fleet with skein installed, built by the launcher's own blocks, send `target`
/// `SIGUSR1`, and return the box's user namespace and the rest of what it said.
///
/// `tag` names the sender's fleet, and each test passes its own: a fixture's directory is named
/// by its tag and the test process's pid, and the tests of this binary are threads of one process,
/// so two tests sharing a tag build, and tear down, the same directory under each other.
fn signal_from_a_box(tag: &str, born: Born, target: &Target) -> (String, Vec<String>) {
    assert_eq!(
        unsafe { libc::kill(target.pid, 0) },
        0,
        "the target {} did not exist before the box tried to signal it, so nothing below would \
         say anything about the box",
        target.pid
    );
    let fleet = Fleet::make_scoped(tag);
    let out = fleet.in_box(born, SENDER, &[target.pid.to_string()]);
    let mut lines = String::from_utf8_lossy(&out)
        .lines()
        .map(str::to_string)
        .collect::<Vec<_>>();
    assert!(!lines.is_empty(), "the sending box said nothing");
    let ns = lines.remove(0);
    assert_ne!(
        ns,
        user_ns("self"),
        "the sender ran in the test's own user namespace, not a box's, so its signal is not a \
         box's"
    );
    (ns, lines)
}

/// Whether a box's report from `SENDER` is a refusal: it sees the target, may not signal it, and
/// its `SIGUSR1` was refused.
fn refused(said: &[String]) -> bool {
    said.len() == 3
        && said[0] == "sees"
        && said[1] == "may not signal"
        && said[2].starts_with("refused:")
}

/// **A box cannot signal skein's own processes** (SKEIN-964, SKEIN-1898, docs/decisions/the-cockpit-port-is-never-free.md).
///
/// skein runs in the sandbox outside every box, as the uid the boxes run as. The test stands in
/// for it: it spawns `TARGET` itself, with no namespace, and a covered box sends it `SIGUSR1`. The
/// box still sees it, the kernel refuses the signal with `EPERM`, and the stand-in runs on.
///
/// **What would make this fail**: the start's signal wall taken out — `signal_wall` giving no
/// words for a covered box, or `skein scope-signals` exec'ing without restricting itself.
#[test]
fn a_box_cannot_signal_skeins_own_processes() {
    if !scoping_works("whether a box can signal skein") {
        return;
    }
    let mut skein = skeins_stand_in();
    let (_, said) = signal_from_a_box("pids-to-skein", Born::Covered, &skein);
    assert!(
        refused(&said),
        "a box's SIGUSR1 to a process of skein's was not refused, so the signal wall is not up: \
         {said:?}"
    );
    assert!(
        untouched(&mut skein),
        "skein's process ended although the box's signal was refused"
    );
}

/// **A box cannot signal another box's processes**, of its own repo or any other (SKEIN-964,
/// SKEIN-1898).
///
/// The other box is built by the same launcher blocks from a fleet of its own, and runs `TARGET`
/// in its own user namespace and its own domain. A covered box, in a third namespace, sends it
/// `SIGUSR1`, and the kernel refuses it. The user namespaces are checked to be different ones, so
/// this is box to box and not a box signalling inside itself.
///
/// **What would make this fail**: the same as [`a_box_cannot_signal_skeins_own_processes`].
#[test]
fn a_box_cannot_signal_another_boxs_processes() {
    if !scoping_works("whether one box can signal another") {
        return;
    }
    let other_fleet = Fleet::make_scoped("pids-other");
    let mut other = Target::new(other_fleet.spawn_in_box(Born::Covered, TARGET, &[]));
    let other_ns = user_ns(&other.pid.to_string());
    assert_ne!(
        other_ns,
        user_ns("self"),
        "the other box's process is in the test's own user namespace, so it is not a box's"
    );

    let (sender_ns, said) = signal_from_a_box("pids-to-other", Born::Covered, &other);
    assert_ne!(
        sender_ns, other_ns,
        "the sender and the other box share a user namespace, so this was not box to box"
    );
    assert!(
        refused(&said),
        "a box's SIGUSR1 to another box's process was not refused, so the signal wall is not up: \
         {said:?}"
    );
    assert!(
        untouched(&mut other),
        "the other box's process ended although the box's signal was refused"
    );
}

/// The probe for [`a_box_can_signal_its_own_children`]: first whether it may signal `$1`, a
/// process outside the box, which says whether the wall is up; then a child of its own, sent
/// `SIGUSR1`.
const PARENT: &str = r#"kill -0 "$1" 2>/dev/null && echo "outside: may signal" || echo "outside: may not signal"
sh -c 'trap "echo caught USR1; exit 0" USR1; while :; do sleep 0.1; done' &
c=$!
sleep 0.3
if err=$(kill -USR1 "$c" 2>&1); then echo "child: sent"; else echo "child: refused: $err"; fi
wait "$c"
echo "child exit $?""#;

/// **A box can still signal its own processes** (SKEIN-1898).
///
/// The wall is about other domains. A shell's job control, a test runner ending its workers, an
/// agent interrupting its own tool all signal processes the box started, which are in the box's
/// own domain. The probe first shows the wall is up — it may not signal the test's stand-in for
/// skein — and then signals a child of its own, which catches it and exits 0.
///
/// **What would make this fail**: a ruleset that scoped a box off from its own processes; and, at
/// its first line, the wall taken out, since then this test would say nothing about a wall.
#[test]
fn a_box_can_signal_its_own_children() {
    if !scoping_works("whether a box can signal its own processes") {
        return;
    }
    let mut skein = skeins_stand_in();
    let fleet = Fleet::make_scoped("pids-own-child");
    let out = fleet.in_box(Born::Covered, PARENT, &[skein.pid.to_string()]);
    let said: Vec<String> = String::from_utf8_lossy(&out)
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(
        said,
        vec![
            "outside: may not signal",
            "child: sent",
            "caught USR1",
            "child exit 0"
        ],
        "a scoped box could not signal a process of its own, or the wall was not up"
    );
    assert!(untouched(&mut skein), "skein's stand-in ended");
}

/// The process skein signals in [`skein_can_signal_into_a_box`]: its pid, then whether it may
/// signal `$1`, a process outside the box, then whether `SIGUSR1` reached it.
const INBOX: &str = r#"trap 'echo caught USR1; exit 0' USR1
echo "$$"
kill -0 "$1" 2>/dev/null && echo "outside: may signal" || echo "outside: may not signal"
while :; do sleep 0.1; done"#;

/// **skein can still signal into a box** (SKEIN-1898).
///
/// skein stops a box's processes, ends a job that ran past its deadline and forwards an interrupt,
/// all with signals sent from fleet scope, outside every domain. Landlock's scope restricts only
/// what is in the domain, so a signal sent in lands. The box's process first shows the wall is up
/// — it may not signal the test's stand-in for skein — and the test then sends it `SIGUSR1`.
///
/// **What would make this fail**: skein itself put in a domain, and, at the wall check, the wall
/// taken out.
#[test]
fn skein_can_signal_into_a_box() {
    if !scoping_works("whether skein can signal into a box") {
        return;
    }
    let mut skein = skeins_stand_in();
    let fleet = Fleet::make_scoped("pids-into-box");
    let mut inside =
        Target::new(fleet.spawn_in_box(Born::Covered, INBOX, &[skein.pid.to_string()]));
    assert_ne!(
        user_ns(&inside.pid.to_string()),
        user_ns("self"),
        "the process skein signals is in the test's own user namespace, so it is not a box's"
    );
    // Its wall check is printed before it waits, so give it the moment it takes.
    std::thread::sleep(Duration::from_millis(300));
    // SAFETY: a plain kill(2) of a pid this test spawned, which `Target::new` checked descends
    // from the child it spawned.
    let sent = unsafe { libc::kill(inside.pid, libc::SIGUSR1) };
    assert_eq!(
        sent,
        0,
        "skein's SIGUSR1 to a box's process was refused: {}",
        std::io::Error::last_os_error()
    );
    let (heard, clean) = inside
        .outcome()
        .expect("skein signalled the box's process, which is still running");
    assert_eq!(
        (heard.trim(), clean),
        ("outside: may not signal\ncaught USR1", true),
        "the box's process ended other than by skein's SIGUSR1, or the wall was not up"
    );
    assert!(untouched(&mut skein), "skein's stand-in ended");
}

/// **The workshop box can still signal skein's processes** (SKEIN-1898).
///
/// It is given the sandbox as it is: the isolation block is not run for it, and the signal wall
/// is not put up for it either. The fleet has skein installed, so the difference from
/// [`a_box_cannot_signal_skeins_own_processes`] is the workshop switch alone.
///
/// **What would make this fail**: the wall put up for the workshop box too.
#[test]
fn the_workshop_box_can_still_signal_skeins_processes() {
    if !scoping_works("whether the workshop box can signal skein") {
        return;
    }
    let mut skein = skeins_stand_in();
    let (_, said) = signal_from_a_box("pids-workshop", Born::Workshop, &skein);
    assert_eq!(
        said,
        vec!["sees", "may signal", "sent"],
        "the workshop box could not signal a process of skein's"
    );
    let (heard, clean) = skein
        .outcome()
        .expect("the workshop box said it signalled skein's process, which is still running");
    assert_eq!(
        (heard.trim(), clean),
        ("caught USR1", true),
        "skein's process ended, but not by the workshop box's SIGUSR1"
    );
}

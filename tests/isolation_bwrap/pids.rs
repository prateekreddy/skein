//! A box can signal skein's processes and every other box's, through the PID namespace they share
//! (SKEIN-964).
//!
//! The launcher asks bwrap for no `--unshare-pid` (`src/box-session.sh`, above `exec bwrap`), so
//! every box sees every process in the sandbox, and every box runs as the same uid. Each box does
//! get a user namespace of its own, and the question this file answers is whether that stops a
//! signal. It does not: `kill(2)` compares the sender's uid with the target's as the kernel holds
//! them, and a box's uid 1000 is the sandbox's uid 1000. These tests send one and watch it land.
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

/// From a covered box, built by the launcher's own block, send `target` `SIGUSR1`, and return the
/// box's user namespace and the rest of what it said.
///
/// `tag` names the sender's fleet, and each test passes its own: a fixture's directory is named
/// by its tag and the test process's pid, and the tests of this binary are threads of one process,
/// so two tests sharing a tag build, and tear down, the same directory under each other.
fn signal_from_a_box(tag: &str, target: &Target) -> (String, Vec<String>) {
    assert_eq!(
        unsafe { libc::kill(target.pid, 0) },
        0,
        "the target {} did not exist before the box tried to signal it, so nothing below would \
         say anything about the box",
        target.pid
    );
    let fleet = Fleet::make(tag);
    let out = fleet.in_box(Born::Covered, SENDER, &[target.pid.to_string()]);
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

/// **A box can signal skein's own processes** (SKEIN-964, architecture §9.4).
///
/// skein runs in the sandbox outside every box, as the uid the boxes run as. The test stands in
/// for it: it spawns `TARGET` itself, with no namespace, and a covered box sends it `SIGUSR1`. The
/// box sees it, may signal it, and the signal arrives. `SIGKILL` would arrive the same way, so a
/// box can stop skein.
///
/// **What would make this fail**: `--unshare-pid` on the launcher's `exec bwrap` (the box would
/// see no such pid), or boxes run as a uid of their own (the kernel would refuse with `EPERM`).
/// Either is the fix, and either would turn this test red, which is when the threat model's row
/// changes.
#[test]
fn a_box_can_signal_skeins_own_processes() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so whether a box can signal skein was \
             NOT measured",
        );
    }
    let mut skein = Target::new(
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

    let (_, said) = signal_from_a_box("pids-to-skein", &skein);
    assert_eq!(
        said,
        vec!["sees", "may signal", "sent"],
        "a box could not signal a process of skein's, so architecture §9.4 and the threat model \
         overstate what a box can do"
    );
    let (heard, clean) = skein
        .outcome()
        .expect("the box said it signalled skein's process, which is still running");
    assert_eq!(
        (heard.trim(), clean),
        ("caught USR1", true),
        "skein's process ended, but not by the box's SIGUSR1"
    );
}

/// **A box can signal another box's processes**, of its own repo or any other (SKEIN-964).
///
/// The other box is built by the same launcher block from a fleet of its own, and runs `TARGET`
/// in its own user namespace. A covered box, in a third namespace, sends it `SIGUSR1`, and it
/// arrives. The user namespaces are checked to be three different ones, so this is box to box and
/// not a box signalling inside itself.
///
/// **What would make this fail**: the same two changes as
/// [`a_box_can_signal_skeins_own_processes`]; a uid per box would close this half too.
#[test]
fn a_box_can_signal_another_boxs_processes() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so whether one box can signal another was \
             NOT measured",
        );
    }
    let other_fleet = Fleet::make("pids-other");
    let mut other = Target::new(other_fleet.spawn_in_box(Born::Covered, TARGET, &[]));
    let other_ns = user_ns(&other.pid.to_string());
    assert_ne!(
        other_ns,
        user_ns("self"),
        "the other box's process is in the test's own user namespace, so it is not a box's"
    );

    let (sender_ns, said) = signal_from_a_box("pids-to-other", &other);
    assert_ne!(
        sender_ns, other_ns,
        "the sender and the other box share a user namespace, so this was not box to box"
    );
    assert_eq!(
        said,
        vec!["sees", "may signal", "sent"],
        "a box could not signal another box's process, so architecture §9.4 and the threat model \
         overstate what a box can do"
    );
    let (heard, clean) = other
        .outcome()
        .expect("the box said it signalled the other box's process, which is still running");
    assert_eq!(
        (heard.trim(), clean),
        ("caught USR1", true),
        "the other box's process ended, but not by the box's SIGUSR1"
    );
}

//! SSH tunnels this warden keeps open to the person's other machines (SKEIN-1752,
//! `docs/designs/jobs-on-another-machine.md`, "SSH as a second way to reach a machine").
//!
//! **The one doer that keeps something running.** Every other doer runs `sbx` once and reports
//! what it said. A tunnel is wanted for as long as two machines work together, so after the person
//! approves it once the warden starts `ssh`, and when that `ssh` ends (the other Mac slept, the
//! network moved, the link dropped) it starts it again, waiting a little longer each time up to
//! [`LONGEST_WAIT`]. Nothing else about it is kept: the table below is this process's memory, so a
//! warden that restarts keeps no tunnel until skein asks again, and then the person is asked again
//! (`doer::undone` reads [`kept`], and a record of an approval this process no longer acts on is
//! retired rather than replayed).
//!
//! **What it runs is what the person approved.** `doer::argv_tunnel` checks the shape and adds
//! `-o BatchMode=yes` in front, and the approval shows that whole line. BatchMode because this
//! process owns the terminal the person approves at (`crate::approval`): an `ssh` that asked for a
//! passphrase or a new host key there would be answering questions meant for someone else. So an
//! `ssh` that would have to ask fails instead, and [`keep`] says how to let it through: run the
//! same line once by hand, where `ssh` can ask.
//!
//! **The host's own keys and `known_hosts`.** `ssh` runs as the warden's user with the warden's
//! environment, so it reads `~/.ssh` on the host. Nothing of that crosses into the sandbox, and
//! the forward listens on the host's loopback only (`doer::argv_tunnel` refuses any other bind).

use std::collections::HashMap;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long a new `ssh` is watched before the tunnel is called open. `ExitOnForwardFailure=yes`
/// makes an `ssh` that cannot log in or cannot bind its port exit, and both happen within this
/// on any link a person would use; one still running after it is holding the forward.
pub const SETTLE: Duration = Duration::from_secs(5);

/// The first wait before a dropped tunnel is reopened, and the longest.
pub const FIRST_WAIT: Duration = Duration::from_secs(1);
pub const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// An `ssh` that ran this long before it ended was a working tunnel, so the wait starts again
/// from [`FIRST_WAIT`].
const WORKED_FOR: Duration = Duration::from_secs(60);

/// How much of what `ssh` printed is kept to explain a failure.
const SAID_BYTES: usize = 2048;

/// One tunnel, as this process keeps it.
struct Kept {
    argv: Vec<String>,
    stop: AtomicBool,
    /// The running `ssh`, 0 between runs.
    pid: AtomicU32,
    /// Times it has been started, the first included.
    starts: AtomicU32,
}

/// The tunnels this process keeps, by the host port each forward listens on: one `ssh` per port.
fn table() -> &'static Mutex<HashMap<u16, Arc<Kept>>> {
    static TABLE: OnceLock<Mutex<HashMap<u16, Arc<Kept>>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Is this process keeping the tunnel `argv` describes on `port`? What `doer::undone` asks: a
/// record of an approved tunnel answers a retry only while the tunnel it approved is still kept.
pub fn kept(port: u16, argv: &[String]) -> bool {
    table()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&port)
        .is_some_and(|k| k.argv == argv && !k.stop.load(Ordering::SeqCst))
}

/// Start `ssh <argv>` and keep it running, reopening it whenever it ends.
///
/// `Err` when the first `ssh` ends within [`SETTLE`]: it could not log in or could not hold the
/// port, and a tunnel that never came up is not kept, because reopening it would only fail again
/// in a loop the person cannot see. The error carries what `ssh` said, and the way through.
pub fn keep(port: u16, argv: Vec<String>) -> Result<String, String> {
    {
        let table = table().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(k) = table.get(&port).filter(|k| !k.stop.load(Ordering::SeqCst)) {
            return match k.argv == argv {
                true => Ok(format!(
                    "127.0.0.1:{port} is already kept open by this warden"
                )),
                false => Err(format!(
                    "127.0.0.1:{port} is already the near end of another tunnel this warden keeps \
                     (`ssh {}`), so a second one would only fail to bind it",
                    k.argv.join(" ")
                )),
            };
        }
    }
    let (mut child, said) = start(&argv)?;
    let deadline = Instant::now() + SETTLE;
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            let said = said.join().unwrap_or_default();
            return Err(format!(
                "`ssh {}` ended ({status}) before the tunnel was open: {}. If ssh wants to ask \
                 something first (a host key it has not seen, or a passphrase), run the same line \
                 once by hand in a terminal on this Mac, without `-o BatchMode=yes`, and ask again.",
                argv.join(" "),
                match said.trim() {
                    "" => "it said nothing",
                    s => s,
                }
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let kept = Arc::new(Kept {
        argv,
        stop: AtomicBool::new(false),
        pid: AtomicU32::new(child.id()),
        starts: AtomicU32::new(1),
    });
    table()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(port, kept.clone());
    std::thread::spawn(move || watch(kept, child));
    Ok(format!(
        "ssh is holding 127.0.0.1:{port}, and this warden reopens it whenever it drops"
    ))
}

/// Wait on each `ssh` in turn, and start the next when one ends.
fn watch(kept: Arc<Kept>, first: Child) {
    let mut child = Some(first);
    let mut wait = FIRST_WAIT;
    loop {
        let began = Instant::now();
        if let Some(mut c) = child.take() {
            let _ = c.wait();
        }
        kept.pid.store(0, Ordering::SeqCst);
        if kept.stop.load(Ordering::SeqCst) {
            return;
        }
        if began.elapsed() >= WORKED_FOR {
            wait = FIRST_WAIT;
        }
        std::thread::sleep(wait);
        wait = (wait * 2).min(LONGEST_WAIT);
        if kept.stop.load(Ordering::SeqCst) {
            return;
        }
        if let Ok((c, _said)) = start(&kept.argv) {
            kept.pid.store(c.id(), Ordering::SeqCst);
            kept.starts.fetch_add(1, Ordering::SeqCst);
            child = Some(c);
        }
    }
}

/// One `ssh`, with no stdin and what it prints on stderr collected, up to [`SAID_BYTES`], by a
/// thread that also keeps the pipe drained for as long as it runs.
///
/// The program is the literal `"ssh"`, for `doer::run`'s reason: `tools/source-check.py` finds the
/// reach by its spelling.
fn start(argv: &[String]) -> Result<(Child, std::thread::JoinHandle<String>), String> {
    let mut child = Command::new("ssh")
        .args(argv)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run `ssh`: {e}"))?;
    let mut err = child.stderr.take();
    let said = std::thread::spawn(move || {
        let mut kept = Vec::new();
        let mut buf = [0u8; 512];
        while let Some(Ok(n)) = err.as_mut().map(|e| e.read(&mut buf)) {
            if n == 0 {
                break;
            }
            if kept.len() < SAID_BYTES {
                kept.extend_from_slice(&buf[..n.min(SAID_BYTES - kept.len())]);
            }
        }
        String::from_utf8_lossy(&kept).into_owned()
    });
    Ok((child, said))
}

/// Stop keeping the tunnel on `port`, and end its `ssh`. Test-only today: forgetting a peer does
/// not yet reach the warden (captured as its own item), and a warden that ends takes its table
/// with it.
#[cfg(test)]
pub fn stop(port: u16) -> bool {
    let Some(k) = table()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&port)
    else {
        return false;
    };
    k.stop.store(true, Ordering::SeqCst);
    let pid = k.pid.load(Ordering::SeqCst);
    if pid != 0 {
        // SAFETY: kill(2) on a pid this process started; a pid that has already been waited on
        // and reused is the one hazard, and the watcher clears it to 0 before it waits again.
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// An `ssh` on `PATH` that writes its argv to `dir/ssh-ran`, one line a start, and then does
    /// what `body` says: sleep to stand for a held tunnel, or print and exit to stand for one that
    /// could not log in. It is never the real `ssh`, and nothing reaches another machine.
    fn fake_ssh(dir: &std::path::Path, body: &str) {
        let script = format!(
            "#!/bin/sh\necho \"$@\" >> '{}/ssh-ran'\n{body}\n",
            dir.display()
        );
        let fake = dir.join("ssh");
        std::fs::write(&fake, script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn starts(dir: &std::path::Path) -> usize {
        std::fs::read_to_string(dir.join("ssh-ran"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    fn argv(port: u16) -> Vec<String> {
        [
            "-o",
            "BatchMode=yes",
            "-N",
            "-L",
            &format!("127.0.0.1:{port}:127.0.0.1:7879"),
            "--",
            "agent@mini-01.example.net",
        ]
        .iter()
        .map(|a| a.to_string())
        .collect()
    }

    /// **A tunnel that drops is reopened, with the same line, and one that never came up is not
    /// kept.** What would make it fail: [`watch`] returning when its `ssh` ends instead of starting
    /// another (the count stays at 1), [`keep`] calling a tunnel open without watching it settle
    /// (the failing `ssh` is reported as kept), or what `ssh` said left out of the refusal.
    #[test]
    fn a_dropped_tunnel_is_reopened_and_one_that_never_opened_is_not_kept() {
        let _g = crate::env_lock();
        let dir = crate::Scratch::new("skein-warden-tunnel");
        let real = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{real}", dir.display()));

        fake_ssh(
            &dir,
            "echo 'agent@mini-01.example.net: Permission denied (publickey).' >&2\nexit 255",
        );
        let refused = keep(41901, argv(41901)).unwrap_err();
        assert!(
            refused.contains("Permission denied")
                && refused.contains("run the same line once by hand"),
            "{refused}"
        );
        assert!(
            !kept(41901, &argv(41901)),
            "a tunnel that never opened is kept"
        );

        let _ = std::fs::remove_file(dir.join("ssh-ran"));
        fake_ssh(&dir, "exec sleep 7");
        let said = keep(41902, argv(41902)).expect("a held tunnel was refused");
        assert!(said.contains("127.0.0.1:41902"), "{said}");
        assert!(kept(41902, &argv(41902)));
        assert!(
            !kept(41902, &argv(41903)),
            "another line is the same tunnel"
        );
        // The first `ssh` ends seven seconds in, after SETTLE has called it open; the watcher waits FIRST_WAIT and starts another.
        let deadline = Instant::now() + Duration::from_secs(20);
        while starts(&dir) < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        let lines = std::fs::read_to_string(dir.join("ssh-ran")).unwrap_or_default();
        assert!(
            starts(&dir) >= 2,
            "the dropped tunnel was not reopened: {lines}"
        );
        assert!(
            lines.lines().all(|l| l == argv(41902).join(" ")),
            "a reopened tunnel ran another line: {lines}"
        );
        let again = keep(41902, argv(41902)).expect("asking again for a kept tunnel failed");
        assert!(again.contains("already kept"), "{again}");

        assert!(stop(41902));
        assert!(!kept(41902, &argv(41902)));
        std::env::set_var("PATH", real);
    }
}

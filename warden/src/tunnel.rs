//! SSH tunnels this warden keeps open to the person's other machines (SKEIN-1752,
//! `docs/designs/jobs-on-another-machine.md`, "SSH as a second way to reach a machine").
//!
//! **The warden's one doer, and it keeps something running** (SKEIN-1515 took the `sbx` doers
//! away; the tunnel stays pending the owner's answer there). A tunnel is wanted for as long as two machines work together, so after the person
//! approves it once the warden starts `ssh`, and when that `ssh` ends (the other Mac slept, the
//! network moved, the link dropped) it starts it again, waiting a little longer each time up to
//! [`LONGEST_WAIT`]. The table below is this process's memory, so a warden that restarts keeps no
//! tunnel until skein asks again, and then the person is asked again.
//!
//! **And it is ended as its own act** (SKEIN-1794). Forgetting a machine reached through SSH asks
//! the `untunnel` doer for the same line, and [`close`] stops keeping it and ends its `ssh`. A
//! separate doer because closing and opening are not the same act. [`close`] never starts anything.
//!
//! **What a warden that is killed leaves behind.** A warden that exits at its terminal takes its
//! `ssh` with it: they share its process group, so the Ctrl-C or the hang-up reaches them too. A
//! warden that is killed outright does not, and its `ssh` goes on holding the port; the next
//! warden's `ssh` for the same tunnel then fails to bind it (`ExitOnForwardFailure`) while the
//! orphan serves it, kept by nobody. So each `ssh` this process starts is written down, its pid
//! and its line, in [`records`], and a new warden ends every one still running as that line
//! before it serves anything ([`reap_left_behind`]). The record is in the warden's audit home,
//! outside the volume the fleet mounts (`crate::audit_home`), because what it names is a process
//! the warden will kill; and a pid is ended only while `ps` shows it running exactly that line,
//! `-o BatchMode=yes` and all, so a pid reused by anything else is left alone.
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
use std::path::PathBuf;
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

/// How long an `ssh` that was sent SIGTERM has to end before it is sent SIGKILL.
const ENDING: Duration = Duration::from_secs(5);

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

/// Is this process keeping the tunnel `argv` describes on `port`?
#[cfg(test)]
pub fn kept(port: u16, argv: &[String]) -> bool {
    table()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&port)
        .is_some_and(|k| k.argv == argv && !k.stop.load(Ordering::SeqCst))
}

/// The line this process keeps on `port`, when it keeps one.
pub fn kept_line(port: u16) -> Option<Vec<String>> {
    table()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&port)
        .filter(|k| !k.stop.load(Ordering::SeqCst))
        .map(|k| k.argv.clone())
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
    let (mut child, said) = start(port, &argv)?;
    let deadline = Instant::now() + SETTLE;
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            forget_record(port, child.id());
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
    std::thread::spawn(move || watch(port, kept, child));
    Ok(format!(
        "ssh is holding 127.0.0.1:{port}, and this warden reopens it whenever it drops"
    ))
}

/// Wait on each `ssh` in turn, and start the next when one ends.
fn watch(port: u16, kept: Arc<Kept>, first: Child) {
    let mut child = Some(first);
    let mut wait = FIRST_WAIT;
    loop {
        let began = Instant::now();
        if let Some(mut c) = child.take() {
            let pid = c.id();
            let _ = c.wait();
            forget_record(port, pid);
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
        if let Ok((mut c, _said)) = start(port, &kept.argv) {
            kept.pid.store(c.id(), Ordering::SeqCst);
            kept.starts.fetch_add(1, Ordering::SeqCst);
            // [`stop`] sets the flag and then reads the pid, so a stop that came between the check
            // above and the store just now saw no `ssh` to end. Looking again after the store
            // closes that: whichever of the two reads second ends this one.
            if kept.stop.load(Ordering::SeqCst) {
                let _ = c.kill();
                let _ = c.wait();
                forget_record(port, c.id());
                kept.pid.store(0, Ordering::SeqCst);
                return;
            }
            child = Some(c);
        }
    }
}

/// One `ssh`, with no stdin and what it prints on stderr collected, up to [`SAID_BYTES`], by a
/// thread that also keeps the pipe drained for as long as it runs. Written down in [`records`]
/// before it is handed back, so a warden killed from here on leaves a line the next one reads.
///
/// The program is the literal `"ssh"`, because `tools/source-check.py` finds a reach by its
/// spelling, and a program name passed in as an argument is a crossing it cannot see.
fn start(port: u16, argv: &[String]) -> Result<(Child, std::thread::JoinHandle<String>), String> {
    let mut child = Command::new("ssh")
        .args(argv)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run `ssh`: {e}"))?;
    record(port, child.id(), argv);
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

/// Stop keeping the tunnel on `port`, and end its `ssh`. `false` when this process keeps none
/// there. Returns once the `ssh` has ended, or after [`ENDING`] and a SIGKILL.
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
        // SAFETY: kill(2) on a pid this process started and has not waited on: the watcher clears
        // it to 0 after its wait returns, and until then the pid cannot be reused.
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
        let deadline = Instant::now() + ENDING;
        while k.pid.load(Ordering::SeqCst) == pid && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        if k.pid.load(Ordering::SeqCst) == pid {
            // SAFETY: as above; the watcher has still not waited on it.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
    true
}

/// End the tunnel `argv` describes on `port`: the `untunnel` doer's act (SKEIN-1794).
///
/// Kept by this process: stop keeping it and end its `ssh`. Not kept, but written down by a warden
/// before this one and still running as that line: end it. Neither: nothing of this warden's
/// holds the port, which is the state asked for, and the answer says so. `Err` only when the port
/// is the near end of a different line this process keeps, which this request does not name.
pub fn close(port: u16, argv: &[String]) -> Result<String, String> {
    let line = format!("ssh {}", argv.join(" "));
    match kept_line(port) {
        Some(other) if other != argv => {
            return Err(format!(
                "127.0.0.1:{port} is the near end of another tunnel this warden keeps (`ssh {}`), \
                 not `{line}`, so nothing was ended",
                other.join(" ")
            ))
        }
        Some(_) => {
            stop(port);
            return Ok(format!(
                "ended `{line}`; this warden no longer keeps 127.0.0.1:{port} open"
            ));
        }
        None => {}
    }
    match reap(port, Some(argv)) {
        Some(pid) => Ok(format!(
            "ended `{line}` (pid {pid}), which a warden before this one left running"
        )),
        None => Ok(format!(
            "this warden was not keeping `{line}` open and no `ssh` a warden left behind holds \
             127.0.0.1:{port}, so there was nothing to end"
        )),
    }
}

// ------------------------------------------------------------------------------------------------
// The record of each `ssh`, for the warden after this one.
// ------------------------------------------------------------------------------------------------

/// Where each running `ssh` is written down: one file per port, in the audit home.
#[cfg(not(test))]
pub fn records() -> PathBuf {
    crate::audit_home().join("tunnels")
}

/// A test never writes into the real audit home: its own directory when it named one
/// (`tests::RecordsIn`), else one under the temp dir for this process.
#[cfg(test)]
pub fn records() -> PathBuf {
    RECORDS_AT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("skein-warden-tunnels-{}", std::process::id()))
        })
}

#[cfg(test)]
static RECORDS_AT: Mutex<Option<PathBuf>> = Mutex::new(None);

#[derive(serde::Serialize, serde::Deserialize)]
struct Record {
    pid: u32,
    argv: Vec<String>,
}

/// Write down that `pid` is `ssh <argv>` holding `port`. Best-effort: a warden that cannot write
/// it still keeps the tunnel, and only loses the clean-up after a kill.
fn record(port: u16, pid: u32, argv: &[String]) {
    let dir = records();
    let _ = std::fs::create_dir_all(&dir);
    let body = serde_json::to_string(&Record {
        pid,
        argv: argv.to_vec(),
    })
    .unwrap_or_default();
    let _ = std::fs::write(dir.join(port.to_string()), body);
}

/// Remove the record for `port`, if it is still about `pid`: a new `ssh` on the same port may have
/// been written down since.
fn forget_record(port: u16, pid: u32) {
    let path = records().join(port.to_string());
    if read_record(&path).is_some_and(|r| r.pid == pid) {
        let _ = std::fs::remove_file(path);
    }
}

fn read_record(path: &std::path::Path) -> Option<Record> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Is `pid` running as `ssh <argv>`, by what `ps` shows of it? The program may be named by a
/// path (`/usr/bin/ssh`), and a script standing in for it is run by its interpreter
/// (`/bin/sh /path/ssh`); either way the line after it is exactly `argv`.
fn running_as(pid: u32, argv: &[String]) -> bool {
    let Ok(out) = std::process::Command::new("ps")
        .args(["-ww", "-o", "command=", "-p", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return false;
    };
    let shown = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let line = argv.join(" ");
    shown == format!("ssh {line}") || shown.ends_with(&format!("/ssh {line}"))
}

/// End the `ssh` a record names, if it is still running as that line, and remove the record.
/// `Some(pid)` when one was ended. With `want`, only a record of that line is acted on.
fn reap(port: u16, want: Option<&[String]>) -> Option<u32> {
    let path = records().join(port.to_string());
    let rec = read_record(&path)?;
    if want.is_some_and(|w| w != rec.argv.as_slice()) {
        return None;
    }
    let _ = std::fs::remove_file(&path);
    if rec.pid == 0 || !running_as(rec.pid, &rec.argv) {
        return None;
    }
    // SAFETY: kill(2) on a pid `ps` has just shown running as the exact line this warden recorded,
    // `-o BatchMode=yes` included, which no line a person is given carries.
    unsafe {
        libc::kill(rec.pid as libc::pid_t, libc::SIGTERM);
    }
    let deadline = Instant::now() + ENDING;
    while running_as(rec.pid, &rec.argv) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if running_as(rec.pid, &rec.argv) {
        // SAFETY: as above, and looked at again just now.
        unsafe {
            libc::kill(rec.pid as libc::pid_t, libc::SIGKILL);
        }
    }
    Some(rec.pid)
}

/// Whether this warden has anything of `argv`'s on `port` to end: a tunnel it keeps as that line,
/// or an `ssh` a warden before it left running as that line.
pub fn holds(port: u16, argv: &[String]) -> bool {
    if kept_line(port).is_some_and(|kept| kept == argv) {
        return true;
    }
    read_record(&records().join(port.to_string()))
        .is_some_and(|r| r.argv == argv && r.pid != 0 && running_as(r.pid, argv))
}

/// End every `ssh` a warden before this one left running, and say which: what `main` calls once
/// it holds its port and before it serves anything. A port this process keeps is never touched,
/// though at start it keeps none.
pub fn reap_left_behind() -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(records()) else {
        return Vec::new();
    };
    let mut ended = Vec::new();
    for entry in entries.flatten() {
        let Some(port) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u16>().ok())
        else {
            continue;
        };
        if kept_line(port).is_some() {
            continue;
        }
        let line = read_record(&entry.path()).map(|r| r.argv.join(" "));
        if let (Some(pid), Some(line)) = (reap(port, None), line) {
            ended.push(format!("`ssh {line}` (pid {pid}) on 127.0.0.1:{port}"));
        }
    }
    ended
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Point [`records`] into a test's own directory, until the guard drops: a process-wide
    /// setting rather than `$SKEIN_WARDEN_AUDIT`, so no test writes the environment for it. The
    /// tests that keep tunnels hold `crate::env_lock` already, which serialises this too.
    pub(crate) struct RecordsIn;

    impl RecordsIn {
        pub(crate) fn at(dir: &std::path::Path) -> RecordsIn {
            *RECORDS_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir.to_path_buf());
            RecordsIn
        }
    }

    impl Drop for RecordsIn {
        fn drop(&mut self) {
            *RECORDS_AT.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }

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
        let _records = RecordsIn::at(&dir.join("record"));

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

    /// Is `pid` a process at all? A child the watcher has waited on is gone, not a zombie.
    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 checks for the process and delivers nothing.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// **Closing a kept tunnel ends its `ssh`, removes its record, and nothing reopens it; a close
    /// that names another line ends nothing** (SKEIN-1794). What would make it fail: [`close`] not
    /// calling [`stop`] (the pid is still alive after it answers), [`watch`] restarting an `ssh` it
    /// was told to stop (a second line in `ssh-ran`), the record left on disk for the next warden
    /// to act on, or `close` ending whatever holds the port without comparing the line (the pid is
    /// dead after the mismatched close).
    #[test]
    fn closing_a_kept_tunnel_ends_its_ssh_and_nothing_reopens_it() {
        let _g = crate::env_lock();
        let dir = crate::Scratch::new("skein-warden-untunnel");
        let real = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{real}", dir.display()));
        let _records = RecordsIn::at(&dir.join("record"));
        fake_ssh(
            &dir,
            &format!("echo $$ > '{}/ssh-pid'\nexec sleep 30", dir.display()),
        );

        keep(41911, argv(41911)).expect("a held tunnel was refused");
        let pid: i32 = std::fs::read_to_string(dir.join("ssh-pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(alive(pid), "the kept ssh was not running before the close");
        assert!(
            records().join("41911").exists(),
            "the running ssh was not written down for the next warden"
        );

        let other = close(41911, &argv(41912)).unwrap_err();
        assert!(other.contains("another tunnel"), "{other}");
        assert!(alive(pid), "a close naming another line ended the kept ssh");

        let said = close(41911, &argv(41911)).expect("closing a kept tunnel failed");
        assert!(said.contains("ended"), "{said}");
        assert!(!alive(pid), "the ssh of a closed tunnel is still running");
        assert!(!kept(41911, &argv(41911)));
        assert!(
            !records().join("41911").exists(),
            "a closed tunnel's record was left for the next warden"
        );
        std::thread::sleep(FIRST_WAIT * 2 + Duration::from_millis(500));
        assert_eq!(starts(&dir), 1, "a closed tunnel was reopened");

        let again = close(41911, &argv(41911)).expect("closing it twice failed");
        assert!(again.contains("nothing to end"), "{again}");
        std::env::set_var("PATH", real);
    }

    /// **An `ssh` a killed warden left running is ended by the next one, and a recorded pid now
    /// running anything else is left alone** (SKEIN-1794). The orphan is stood in for by the fake
    /// `ssh` started directly, as a warden that has since died would have started it; `ps` then
    /// shows it as `/bin/sh <dir>/ssh <line>`, as a script `ssh` is shown. What would make it fail:
    /// [`reap_left_behind`] not killing (the orphan never exits), [`running_as`] not consulted or
    /// matching any process (the `sleep` whose pid the second record names is killed), or a record
    /// kept after it was acted on.
    #[test]
    fn an_ssh_a_killed_warden_left_running_is_ended_and_nothing_else_is() {
        let _g = crate::env_lock();
        let dir = crate::Scratch::new("skein-warden-reap");
        let _records = RecordsIn::at(&dir.join("record"));
        fake_ssh(&dir, "read -r never");
        let line = argv(41921);
        let mut orphan = std::process::Command::new(dir.join("ssh"))
            .args(&line)
            // What it waits on, so it starts no program that would outlive it.
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut stranger = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        std::fs::create_dir_all(records()).unwrap();
        for (port, pid, argv) in [
            (41921u16, orphan.id(), line.clone()),
            (41922, stranger.id(), argv(41922)),
        ] {
            std::fs::write(
                records().join(port.to_string()),
                serde_json::to_string(&Record { pid, argv }).unwrap(),
            )
            .unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while !running_as(orphan.id(), &line) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            running_as(orphan.id(), &line),
            "the stand-in orphan was never seen running as its line"
        );
        let started = std::process::Command::new("pgrep")
            .args(["-P", &orphan.id().to_string()])
            .output()
            .unwrap();
        assert!(
            started.stdout.is_empty(),
            "the stand-in runs a program that ending it leaves behind"
        );

        let ended = reap_left_behind();
        assert_eq!(ended.len(), 1, "{ended:?}");
        assert!(ended[0].contains("127.0.0.1:41921"), "{ended:?}");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut gone = None;
        while gone.is_none() && Instant::now() < deadline {
            gone = orphan.try_wait().unwrap();
            std::thread::sleep(Duration::from_millis(50));
        }
        // Waited on either way, so a failure here leaves no process behind it.
        let _ = orphan.kill();
        let _ = orphan.wait();
        assert!(gone.is_some(), "the orphaned ssh is still running");
        assert!(
            stranger.try_wait().unwrap().is_none(),
            "a process the record's pid now names, running another line, was killed"
        );
        assert!(
            std::fs::read_dir(records()).unwrap().next().is_none(),
            "a record outlived the reap"
        );
        let _ = stranger.kill();
        let _ = stranger.wait();
    }
}

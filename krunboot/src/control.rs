//! The VM's control surface: two unix sockets in the jail's socket directory, and nothing on TCP.
//!
//! - `control.sock` is the person's: one request line in, one reply line out.
//!   - `status` answers `ok state=booting|ready boot_ms=N uptime_ms=N`;
//!   - `stop` asks the guest to power off, and answers once it has been asked;
//!   - `kill` ends the VMM at once, as pulling the plug would.
//! - `ready.sock` is the guest's. libkrun connects it to vsock port [`READY_PORT`] in the guest,
//!   where the image's `skein-ready.service` connects once the guest is up and writes `ready`. It
//!   keeps the connection open, and `stop` writes `poweroff` down it. It also asks `time` on it
//!   every few seconds and is answered `time NANOSECONDS`, the host's clock since the epoch: a
//!   guest's own clock stands still while the host sleeps.
//!
//! [`finish`] is a whole stop, over `control.sock`: it returns once the VM has gone.
//!
//! The socket directory is the jail's `--sockets`, which the jail refuses unless it is the
//! person's own and mode 0700, so the directory's permissions are the whole access check: anyone
//! who can enter it can already stop the VM.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The vsock port the guest says it is ready on. The image's `skein-ready` connects to it.
pub const READY_PORT: u32 = 1025;
pub const CONTROL: &str = "control.sock";
pub const READY: &str = "ready.sock";
/// How long a stop gives the VM: to finish booting, when it is asked during a boot, and to power off.
pub const POWER_OFF: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Status,
    Stop,
    Kill,
}

impl Request {
    fn word(self) -> &'static str {
        match self {
            Request::Status => "status",
            Request::Stop => "stop",
            Request::Kill => "kill",
        }
    }

    fn parse(s: &str) -> Option<Request> {
        [Request::Status, Request::Stop, Request::Kill]
            .into_iter()
            .find(|r| r.word() == s.trim())
    }
}

/// What the VMM knows about its guest, shared by the two sockets' threads.
pub struct State {
    start: Instant,
    ready_ms: Mutex<Option<u128>>,
    /// Every open connection that said `ready`: a stop asks each to power the guest off.
    guests: Mutex<Vec<Arc<UnixStream>>>,
}

/// What the control thread does after it has replied.
#[derive(Debug, PartialEq, Eq)]
pub enum After {
    Nothing,
    Exit,
}

impl State {
    pub fn new(start: Instant) -> State {
        State {
            start,
            ready_ms: Mutex::new(None),
            guests: Mutex::new(Vec::new()),
        }
    }

    /// The guest said it is ready on `stream`; keep the stream, to ask it to power off later, until
    /// [`State::guest_gone`].
    fn guest_ready(&self, stream: &Arc<UnixStream>) {
        let mut ready = self.ready_ms.lock().unwrap();
        if ready.is_none() {
            *ready = Some(self.start.elapsed().as_millis());
        }
        let mut guests = self.guests.lock().unwrap();
        if !guests.iter().any(|g| Arc::ptr_eq(g, stream)) {
            guests.push(stream.clone());
        }
    }

    fn guest_gone(&self, stream: &Arc<UnixStream>) {
        (self.guests.lock().unwrap()).retain(|g| !Arc::ptr_eq(g, stream));
    }

    /// Answer one request.
    pub fn answer(&self, req: Request) -> (String, After) {
        match req {
            Request::Status => {
                let ready = *self.ready_ms.lock().unwrap();
                let up = self.start.elapsed().as_millis();
                let s = match ready {
                    Some(ms) => format!("ok state=ready boot_ms={ms} uptime_ms={up}"),
                    None => format!("ok state=booting uptime_ms={up}"),
                };
                (s, After::Nothing)
            }
            Request::Stop => {
                let guests = self.guests.lock().unwrap().clone();
                let mut asked = false;
                for guest in &guests {
                    asked |= (&**guest).write_all(b"poweroff\n").is_ok();
                }
                let said = match (asked, *self.ready_ms.lock().unwrap()) {
                    (true, _) => "ok the guest was asked to power off",
                    (false, Some(_)) => {
                        "error the guest's ready connection is gone; \
                         `skein-krun stop --force` ends the VM now"
                    }
                    (false, None) => {
                        "error the guest has not said it is ready, so it cannot be asked to \
                         power off; `skein-krun stop --force` ends the VM now"
                    }
                };
                (said.into(), After::Nothing)
            }
            Request::Kill => ("ok ending the VM now".into(), After::Exit),
        }
    }
}

/// Bind `dir/name`, replacing a socket a previous VMM left behind (and nothing else).
pub fn bind(dir: &Path, name: &str) -> Result<UnixListener, String> {
    use std::os::unix::fs::FileTypeExt;
    let p = dir.join(name);
    if let Ok(m) = std::fs::symlink_metadata(&p) {
        if !m.file_type().is_socket() {
            return Err(format!("{} exists and is not a socket", p.display()));
        }
        std::fs::remove_file(&p).map_err(|e| format!("remove {}: {e}", p.display()))?;
    }
    UnixListener::bind(&p).map_err(|e| format!("bind {}: {e}", p.display()))
}

/// Serve `control.sock` until the process ends. `exit` is called after a `kill` reply is sent.
pub fn serve_control(l: UnixListener, state: &State, exit: impl Fn()) {
    for conn in l.incoming() {
        let Ok(mut conn) = conn else { continue };
        let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        if BufReader::new(&conn).read_line(&mut line).is_err() {
            continue;
        }
        let (reply, after) = match Request::parse(&line) {
            Some(req) => state.answer(req),
            None => (
                format!("error unknown request {:?}", line.trim()),
                After::Nothing,
            ),
        };
        let _ = conn.write_all(format!("{reply}\n").as_bytes());
        drop(conn);
        if after == After::Exit {
            exit();
        }
    }
}

/// Serve `ready.sock`, each connection the guest makes on a thread of its own, so none waits for
/// another to end. The vsock device's cap on proxies bounds how many there are.
pub fn serve_guest(l: UnixListener, state: &State) {
    std::thread::scope(|s| {
        for conn in l.incoming() {
            let Ok(conn) = conn else { continue };
            let _ = std::thread::Builder::new()
                .name("guest".into())
                .spawn_scoped(s, move || serve_one_guest(conn, state));
        }
    })
}

/// Answer the lines of one connection until it closes, or sends what is no line of ours.
fn serve_one_guest(conn: UnixStream, state: &State) {
    // One that reads nothing keeps no stop waiting.
    let _ = conn.set_write_timeout(Some(Duration::from_millis(100)));
    let conn = Arc::new(conn);
    answer_guest(&conn, state);
    state.guest_gone(&conn);
}

fn answer_guest(conn: &Arc<UnixStream>, state: &State) {
    let mut reader = BufReader::new(&**conn);
    loop {
        let mut line = String::new();
        // No line of the protocol is longer, and a guest may send anything.
        let _ = (&mut reader).take(64).read_line(&mut line);
        match line.as_str() {
            "ready\n" => state.guest_ready(conn),
            "time\n" => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                if (&**conn)
                    .write_all(format!("time {now}\n").as_bytes())
                    .is_err()
                {
                    return;
                }
            }
            _ => return,
        }
    }
}

/// End the VM whose control socket is in `sockets`, and return once it has gone. The guest is asked
/// to power off as soon as it can be, which is once it has said it is ready, so a stop during a
/// boot waits for the boot; a VM still there after `limit` is ended as it is. With no VM there,
/// nothing happens.
pub fn finish(sockets: &Path, limit: Duration) -> Result<(), String> {
    let path = sockets.join(CONTROL);
    let deadline = Instant::now() + limit;
    let (mut asked, mut said) = (false, false);
    while !gone(&path) {
        if !asked {
            match ask(&path, Request::Stop) {
                Ok(r) if r.starts_with("ok") => {
                    eprintln!("skein-krun: the guest was asked to power off");
                    asked = true;
                }
                // Not ready yet, or its connection is being made again.
                Ok(_) if !said => {
                    eprintln!(
                        "skein-krun: the guest cannot be asked to power off yet; asking until it can"
                    );
                    said = true;
                }
                _ => {}
            }
        }
        if Instant::now() >= deadline {
            eprintln!(
                "skein-krun: the VM has not powered off in {} s; ending it",
                limit.as_secs()
            );
            let _ = ask(&path, Request::Kill);
            let end = Instant::now() + Duration::from_secs(10);
            while !gone(&path) {
                if Instant::now() >= end {
                    return Err("the VM did not end when it was told to".into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

/// Whether nothing listens on the socket at `path`: its VMM has ended, or never started.
fn gone(path: &Path) -> bool {
    use std::io::ErrorKind::{ConnectionRefused, NotFound};
    match UnixStream::connect(path) {
        Ok(_) => false,
        Err(e) => matches!(e.kind(), ConnectionRefused | NotFound),
    }
}

/// `skein-krun status|stop --sockets DIR`: send one request and print the reply; with
/// `stop --wait SECONDS`, [`finish`].
pub fn client(args: Vec<String>, req: Request) -> Result<u8, String> {
    let mut sockets: Option<PathBuf> = None;
    let mut wait: Option<Duration> = None;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sockets" => sockets = Some(it.next().ok_or("--sockets needs a value")?.into()),
            "--wait" if req == Request::Stop => {
                let s = it.next().ok_or("--wait needs a value")?;
                let s = s.parse().map_err(|_| format!("--wait {s:?}"))?;
                wait = Some(Duration::from_secs(s));
            }
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    let sockets = sockets.ok_or("--sockets is required")?;
    if let Some(limit) = wait {
        return finish(&sockets, limit).map(|()| 0);
    }
    let path = sockets.join(CONTROL);
    let reply = ask(&path, req)?;
    println!("{reply}");
    Ok(if reply.starts_with("ok") { 0 } else { 1 })
}

/// Send `req` to the control socket at `path` and return the reply line.
pub fn ask(path: &Path, req: Request) -> Result<String, String> {
    let mut s = UnixStream::connect(path).map_err(|e| format!("{}: {e}", path.display()))?;
    s.set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    s.write_all(format!("{}\n", req.word()).as_bytes())
        .map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(s)
        .read_line(&mut line)
        .map_err(|e| format!("no reply from {}: {e}", path.display()))?;
    Ok(line.trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("skein-krun-ctl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The two sockets served on threads, as the VMM serves them, and a flag for `kill`.
    fn serve(d: &Path) -> Arc<AtomicBool> {
        let state = Arc::new(State::new(Instant::now()));
        let killed = Arc::new(AtomicBool::new(false));
        let (c, g) = (bind(d, CONTROL).unwrap(), bind(d, READY).unwrap());
        let (s1, s2, k) = (state.clone(), state, killed.clone());
        std::thread::spawn(move || serve_control(c, &s1, || k.store(true, Ordering::SeqCst)));
        std::thread::spawn(move || serve_guest(g, &s2));
        killed
    }

    #[test]
    fn status_says_booting_until_the_guest_says_ready_then_how_long_it_took() {
        let d = dir("status");
        serve(&d);
        let r = ask(&d.join(CONTROL), Request::Status).unwrap();
        assert!(r.starts_with("ok state=booting"), "{r}");

        let mut guest = UnixStream::connect(d.join(READY)).unwrap();
        guest.write_all(b"ready\n").unwrap();
        let mut r = String::new();
        for _ in 0..100 {
            r = ask(&d.join(CONTROL), Request::Status).unwrap();
            if r.contains("state=ready") {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(r.starts_with("ok state=ready boot_ms="), "{r}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn stop_reaches_the_guest_over_its_ready_connection() {
        let d = dir("stop");
        serve(&d);
        let r = ask(&d.join(CONTROL), Request::Stop).unwrap();
        assert!(
            r.starts_with("error the guest has not said it is ready"),
            "{r}"
        );

        let mut guest = UnixStream::connect(d.join(READY)).unwrap();
        guest.write_all(b"ready\n").unwrap();
        let mut r = String::new();
        for _ in 0..100 {
            r = ask(&d.join(CONTROL), Request::Stop).unwrap();
            if r.starts_with("ok") {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(r, "ok the guest was asked to power off");
        guest
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut got = [0u8; 9];
        guest.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"poweroff\n");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// **A stop during a boot powers the guest off once it can be asked, and a guest that never can
    /// be is ended.**
    ///
    /// What would make it fail: a stop that ends at the first refusal; one that returns while the
    /// VM is there; one that ends a guest which was about to be ready.
    #[test]
    fn a_stop_ends_the_vm_whether_or_not_the_guest_is_ready() {
        let d = dir("finish");
        let killed = serve(&d);
        let at = d.clone();
        let guest = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            let mut guest = UnixStream::connect(at.join(READY)).unwrap();
            guest.write_all(b"ready\n").unwrap();
            let mut got = String::new();
            BufReader::new(guest).read_line(&mut got).unwrap();
            // The VM has gone: nothing answers any more.
            std::fs::remove_file(at.join(CONTROL)).unwrap();
            got
        });
        finish(&d, Duration::from_secs(20)).unwrap();
        assert_eq!(guest.join().unwrap(), "poweroff\n");
        assert!(!killed.load(Ordering::SeqCst), "the guest was ended");
        std::fs::remove_dir_all(&d).unwrap();

        let d = dir("finish-never");
        let state: &'static State = Box::leak(Box::new(State::new(Instant::now())));
        let c = bind(&d, CONTROL).unwrap();
        let at = d.clone();
        std::thread::spawn(move || {
            serve_control(c, state, || {
                std::fs::remove_file(at.join(CONTROL)).unwrap();
            })
        });
        let t = Instant::now();
        finish(&d, Duration::from_secs(1)).unwrap();
        assert!(gone(&d.join(CONTROL)));
        assert!(t.elapsed() < Duration::from_secs(9), "{:?}", t.elapsed());
        // And with nothing there at all.
        finish(&d, Duration::from_secs(1)).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// **A guest that asks is told the host's time, on the connection it is asked to power off
    /// on.**
    ///
    /// What would make it fail: `time` not answered, or answered with something but the clock's
    /// nanoseconds; a guest that asked it no longer reached by a stop.
    #[test]
    fn a_guest_that_asks_is_told_the_hosts_time() {
        let d = dir("time");
        serve(&d);
        let now = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        };
        let mut guest = UnixStream::connect(d.join(READY)).unwrap();
        guest
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let before = now();
        guest.write_all(b"ready\ntime\n").unwrap();
        let mut lines = BufReader::new(guest.try_clone().unwrap());
        let mut line = String::new();
        lines.read_line(&mut line).unwrap();
        let said: u128 = line.strip_prefix("time ").unwrap().trim().parse().unwrap();
        assert!((before..=now()).contains(&said), "{line}");
        assert!(ask(&d.join(CONTROL), Request::Stop)
            .unwrap()
            .starts_with("ok"));
        line.clear();
        lines.read_line(&mut line).unwrap();
        assert_eq!(line, "poweroff\n");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// **A stop reaches each connection that said it is ready, whichever said so last**, and one that
    /// reads nothing keeps it from none.
    ///
    /// What would make it fail: only the last to say `ready` kept; a write that waits for ever for a
    /// connection that does not read.
    #[test]
    fn a_stop_asks_every_connection_that_said_it_is_ready() {
        let d = dir("each");
        serve(&d);
        let ready = || {
            let mut guest = UnixStream::connect(d.join(READY)).unwrap();
            guest
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            guest.write_all(b"ready\ntime\n").unwrap();
            // Its answer to `time` says that its `ready` was read.
            let mut lines = BufReader::new(guest.try_clone().unwrap());
            lines.read_line(&mut String::new()).unwrap();
            (guest, lines)
        };
        let (_first, mut heard) = ready();
        let (mut deaf, _unread) = ready();
        // Until what it is answered fills the way to it, and the host gives up on it.
        deaf.set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        while deaf.write_all(&b"time\n".repeat(1000)).is_ok() {}
        let (_last, mut last) = ready();
        let r = ask(&d.join(CONTROL), Request::Stop).unwrap();
        assert!(r.starts_with("ok"), "{r}");
        for lines in [&mut heard, &mut last] {
            let mut line = String::new();
            lines.read_line(&mut line).unwrap();
            assert_eq!(line, "poweroff\n");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_line_that_is_not_ready_does_not_make_the_guest_ready() {
        let d = dir("notready");
        serve(&d);
        let mut guest = UnixStream::connect(d.join(READY)).unwrap();
        guest.write_all(b"hello\n").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let r = ask(&d.join(CONTROL), Request::Status).unwrap();
        assert!(r.contains("state=booting"), "{r}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn kill_replies_before_it_ends_the_vmm_and_nonsense_is_an_error() {
        let d = dir("kill");
        let killed = serve(&d);
        let r = ask(&d.join(CONTROL), Request::Kill).unwrap();
        assert_eq!(r, "ok ending the VM now");
        for _ in 0..100 {
            if killed.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(killed.load(Ordering::SeqCst));

        let mut s = UnixStream::connect(d.join(CONTROL)).unwrap();
        s.write_all(b"reboot\n").unwrap();
        let mut r = String::new();
        BufReader::new(s).read_line(&mut r).unwrap();
        assert!(r.starts_with("error unknown request"), "{r}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn bind_replaces_a_stale_socket_but_never_a_file() {
        let d = dir("bind");
        drop(bind(&d, CONTROL).unwrap());
        assert!(bind(&d, CONTROL).is_ok(), "a stale socket is replaced");
        std::fs::write(d.join("other"), b"x").unwrap();
        assert!(bind(&d, "other").unwrap_err().contains("not a socket"));
        assert_eq!(std::fs::read(d.join("other")).unwrap(), b"x");
        std::fs::remove_dir_all(&d).unwrap();
    }
}

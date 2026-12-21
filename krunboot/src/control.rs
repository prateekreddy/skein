//! The VM's control surface: two unix sockets in the jail's socket directory, and nothing on TCP.
//!
//! - `control.sock` is the person's: one request line in, one reply line out.
//!   - `status` answers `ok state=booting|ready boot_ms=N uptime_ms=N`;
//!   - `stop` asks the guest to power off, and answers once it has been asked;
//!   - `kill` ends the VMM at once, as pulling the plug would.
//! - `ready.sock` is the guest's. libkrun connects it to vsock port [`READY_PORT`] in the guest,
//!   where the image's `skein-ready.service` connects once the guest is up and writes `ready`. It
//!   keeps the connection open, and `stop` writes `poweroff` down it.
//!
//! The socket directory is the jail's `--sockets`, which the jail refuses unless it is the
//! person's own and mode 0700, so the directory's permissions are the whole access check: anyone
//! who can enter it can already stop the VM.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The vsock port the guest says it is ready on. The image's `skein-ready` connects to it.
pub const READY_PORT: u32 = 1025;
pub const CONTROL: &str = "control.sock";
pub const READY: &str = "ready.sock";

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
    guest: Mutex<Option<UnixStream>>,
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
            guest: Mutex::new(None),
        }
    }

    /// The guest said it is ready on `stream`; keep the stream, to ask it to power off later.
    pub fn guest_ready(&self, stream: UnixStream) {
        let mut ready = self.ready_ms.lock().unwrap();
        if ready.is_none() {
            *ready = Some(self.start.elapsed().as_millis());
        }
        *self.guest.lock().unwrap() = Some(stream);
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
                let mut guest = self.guest.lock().unwrap();
                match guest.as_mut().map(|g| g.write_all(b"poweroff\n")) {
                    Some(Ok(())) => ("ok the guest was asked to power off".into(), After::Nothing),
                    Some(Err(e)) => {
                        *guest = None;
                        (
                            format!(
                                "error the guest's ready connection is gone ({e}); \
                                 `skein-krun stop --force` ends the VM now"
                            ),
                            After::Nothing,
                        )
                    }
                    None => (
                        "error the guest has not said it is ready, so it cannot be asked to \
                         power off; `skein-krun stop --force` ends the VM now"
                            .into(),
                        After::Nothing,
                    ),
                }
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

/// Serve `ready.sock`: each connection the guest makes is read for its `ready` line.
pub fn serve_guest(l: UnixListener, state: &State) {
    for conn in l.incoming() {
        let Ok(conn) = conn else { continue };
        let Ok(reader) = conn.try_clone() else {
            continue;
        };
        let mut line = String::new();
        if BufReader::new(reader).read_line(&mut line).is_ok() && line.trim() == "ready" {
            state.guest_ready(conn);
        }
    }
}

/// `skein-krun status|stop --sockets DIR`: send one request and print the reply.
pub fn client(args: Vec<String>, req: Request) -> Result<u8, String> {
    let mut sockets: Option<PathBuf> = None;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sockets" => sockets = Some(it.next().ok_or("--sockets needs a value")?.into()),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    let path = sockets.ok_or("--sockets is required")?.join(CONTROL);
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
    use std::io::Read;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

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

//! What `skein-server` has done to its own environment before it starts anything (SKEIN-1089).
//!
//! Its own binary, and not a test in `tests/server.rs`, because it needs nothing that file's
//! fixtures give: no token, no request beyond "are you up", no tmux. The children it looks at are
//! the ones every fleet-scope command starts first: `env`, which puts the rest of the command on a
//! fixed PATH and is itself found on the inherited one (`Place::path_pin`, `src/place/argv.rs`). A
//! stand-in `env` on `$PATH` writes down the environment it was started with and fails, so no
//! fleet-scope command runs — no tmux, no doorway behind it, nothing for a teardown to chase.

mod common;

use common::{free_port, skein_server, Scratch};
use skein::doorway::{FIRST, INHERITED_ONLY, KNOWS_STARTING};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

// Declared rather than added to the manifest, as `tests/server.rs` does and for its reason: three
// lines of the libc every Rust binary already links, all async-signal-safe, which is what
// `pre_exec` requires of what runs inside it.
extern "C" {
    fn dup(oldfd: RawFd) -> RawFd;
    fn dup2(oldfd: RawFd, newfd: RawFd) -> RawFd;
    fn close(fd: RawFd) -> i32;
}

/// Put `fd` on descriptor [`FIRST`] in the child, inheritable — the doorway's hand-over. `dup` first
/// because `dup2(3, 3)` is defined to do nothing, the `CLOEXEC` flag included (`tests/server.rs`
/// says how that was found).
fn on_the_first_descriptor(fd: RawFd) -> std::io::Result<()> {
    // SAFETY: between fork and exec, in a child with one thread; only `dup`, `dup2` and `close`,
    // and `close` only on the copy made here.
    unsafe {
        let copy = dup(fd);
        if copy < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if copy != FIRST {
            if dup2(copy, FIRST) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            close(copy);
        }
    }
    Ok(())
}

struct Kid(Child);
impl Drop for Kid {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Block until something that is not still starting answers an HTTP request on `addr`, failing at
/// once if the child exits.
fn until_it_answers(child: &mut Child, addr: &str) {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            panic!("the server exited ({status}) without serving the socket it was handed");
        }
        let answered = TcpStream::connect(addr).ok().and_then(|mut s| {
            s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
            s.write_all(b"GET /api/health HTTP/1.0\r\n\r\n").ok()?;
            let mut said = String::new();
            s.read_to_string(&mut said).ok()?;
            (!said.is_empty() && !said.contains("x-skein-starting")).then_some(())
        });
        if answered.is_some() {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "the server did not answer on {addr} within 30s"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A home with a fleet under it, and a directory of its own to go first on the server's PATH.
///
/// A test's stand-in `env` keeps every fleet-scope command from running, so nothing should be left
/// to stop. Stopped anyway on every way out: were `env` ever pinned to an absolute path, the
/// stand-in would be skipped and `heal_fleet` would start a real supervisor under this fixture.
fn fixture(name: &str) -> (Scratch, PathBuf) {
    let home = Scratch::temp(name).quiesce_with(|home| {
        let _ = std::fs::remove_file(home.join("hold"));
        let root = home.join("fleet");
        let _ = std::fs::remove_file(root.join(".skein").join("server-doorway.py"));
        let _ = Command::new("tmux")
            .args([
                "-S",
                &skein::fleet::server_tmux_sock_in(root.to_string_lossy().as_ref()),
                "kill-server",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
    let shims = home.join("bin");
    std::fs::create_dir_all(&shims).unwrap();
    (home, shims)
}

/// The server, started as the fleet's doorway starts it, and the address of the socket it was
/// handed.
fn behind_a_doorway(home: &Path, shims: &Path, with: impl FnOnce(&mut Command)) -> (Kid, String) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let addr = listener.local_addr().unwrap().to_string();
    let fd = listener.as_raw_fd();
    let mut cmd = skein_server();
    // SAFETY: the closure runs between fork and exec and calls only `dup`, `dup2` and `close`; `fd`
    // is valid for the whole of `spawn`, and the parent's copy is dropped after it returns.
    unsafe {
        cmd.pre_exec(move || on_the_first_descriptor(fd));
    }
    let path = std::env::var("PATH").unwrap_or_default();
    cmd.env("PATH", format!("{}:{path}", shims.to_string_lossy()))
        .env("SKEIN_HOME", home)
        .env("SKEIN_FLEET_ROOT", home.join("fleet"))
        // Never 7878: the port `heal_fleet` would open a door on, were the stand-in to let it run.
        .env("SKEIN_SERVER_PORT", free_port().to_string())
        .env("SKEIN_WARDEN", "127.0.0.1:1")
        .env_remove(skein::apiauth::IN_BOX)
        .env("LISTEN_FDS", "1")
        .env_remove("LISTEN_PID")
        .env(INHERITED_ONLY, "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    with(&mut cmd);
    (Kid(cmd.spawn().expect("the server binary spawned")), addr)
}

/// What `addr` answers to `ask`, a request's first line, or `None` when it says nothing in `wait`.
fn answer(addr: &str, ask: &str, more: &str, wait: Duration) -> Option<String> {
    let mut s = TcpStream::connect(addr).ok()?;
    s.set_read_timeout(Some(wait)).ok()?;
    write!(s, "{ask} HTTP/1.1\r\nHost: {addr}\r\n{more}\r\n").ok()?;
    let mut said = Vec::new();
    // A timeout partway keeps what came: a WebSocket stays open after its close is said.
    let _ = s.read_to_end(&mut said);
    (!said.is_empty()).then(|| String::from_utf8_lossy(&said).into_owned())
}

const CLOSE: &str = "Connection: close\r\n";

/// A stand-in `env` that holds the first repair that asks for one until `<home>/hold` is gone, and
/// says it is there by `<home>/held`.
///
/// The fleet has its token, as one has that started before.
fn hold_the_repairs(home: &Path, shims: &Path) {
    std::fs::create_dir_all(home.join("private")).unwrap();
    std::fs::write(home.join("private/api-token"), "a-token").unwrap();
    std::fs::write(home.join("hold"), "").unwrap();
    let h = home.display();
    common::write_executable(
        shims.join("env"),
        format!("#!/bin/sh\n: > '{h}/held'\nwhile [ -e '{h}/hold' ]; do sleep 0.1; done\nexit 1\n"),
    );
}

fn until(what: &str, mut is: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "not within 30 s: {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// **A server whose repairs are not done answers, says so, and does nothing else; then it is the
/// ordinary server** (SKEIN-2120), on a connection opened before as well.
///
/// A real server, whose repair of the fleet is held for as long as the test wants. What would make
/// it fail: the port served only after the repairs (nothing answers while they are held); a request
/// let through to a route or to the token's check meanwhile (it answers other than 503); an answer
/// with no `x-skein-starting`, which the doorway would take for a build that works; or the starting
/// answers kept after the start is over.
#[test]
fn a_server_says_it_is_starting_until_its_repairs_are_done() {
    let (home, shims) = fixture("skein-says-starting-it");
    hold_the_repairs(&home, &shims);
    let began = Instant::now();
    let (mut server, addr) = behind_a_doorway(&home, &shims, |cmd| {
        cmd.env(KNOWS_STARTING, "1");
    });
    let ask = |ask: &str| answer(&addr, ask, CLOSE, Duration::from_secs(5));
    let mut first = None;
    until("an answer from a server that is still starting", || {
        first = first.take().or_else(|| ask("GET /api/health"));
        first.is_some()
    });
    let took = began.elapsed();
    println!("the first answer came {took:?} after the server was started");
    assert!(
        took < Duration::from_secs(5),
        "the first answer took {took:?}"
    );
    until("the held repair", || home.join("held").exists());

    let mut kept = TcpStream::connect(&addr).unwrap();
    kept.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut over_kept = || {
        write!(kept, "GET /api/boxes HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
        let mut some = [0u8; 16384];
        let n = kept.read(&mut some).unwrap();
        String::from_utf8_lossy(&some[..n]).into_owned()
    };
    for said in [
        ask("GET /api/health").unwrap(),
        ask("GET /api/boxes").unwrap(),
        ask("POST /api/boxes").unwrap(),
        ask("DELETE /api/boxes/some-box").unwrap(),
        ask("GET /no/such/page").unwrap(),
        over_kept(),
    ] {
        assert!(said.starts_with("HTTP/1.1 503"), "{said}");
        assert!(said.contains("x-skein-starting: 1"), "{said}");
        assert!(
            said.contains("skein is starting. It is getting the fleet ready to run boxes."),
            "{said}"
        );
    }
    let page = ask("GET /?t=anything").unwrap();
    assert!(page.starts_with("HTTP/1.1 200"), "{}", &page[..200]);
    assert!(page.contains("x-skein-starting: 1") && page.contains("/vendor/fence.js"));
    assert!(
        !page.to_lowercase().contains("set-cookie"),
        "a session was given out"
    );
    let upgrade = "Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
                   Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
    let terminal = answer(
        &addr,
        "GET /api/boxes/some-box/terminal",
        upgrade,
        Duration::from_secs(2),
    )
    .unwrap();
    assert!(terminal.starts_with("HTTP/1.1 101"), "{terminal}");
    assert!(terminal.contains("skein is starting."), "{terminal}");
    assert!(
        terminal.contains("retry"),
        "the close does not say to try again: {terminal}"
    );

    std::fs::remove_file(home.join("hold")).unwrap();
    until_it_answers(&mut server.0, &addr);
    for said in [ask("GET /api/boxes").unwrap(), over_kept()] {
        assert!(said.starts_with("HTTP/1.1 401"), "{said}");
        assert!(!said.contains("x-skein-starting"), "{said}");
    }
}

/// **What starts skein again is told to the owner alone while it starts**, as a server that runs would
/// tell nobody else a command or where its files are. A stranger on the cockpit's port, a chat bridge
/// and another machine on the machine port hear the step and no more.
///
/// What would make it fail: the command on every answer, on the machine port's too; an owner who is
/// not told it by the token or by a cookie that holds it; or the token written over by the look at
/// it.
#[test]
fn only_the_owner_is_told_what_starts_skein_again() {
    let (home, shims) = fixture("skein-starting-owner-it");
    hold_the_repairs(&home, &shims);
    std::fs::write(home.join("private/chat-token"), "chat-token").unwrap();
    std::fs::create_dir_all(home.join("private/machine")).unwrap();
    std::fs::write(home.join("private/machine/let-in"), "").unwrap();
    let (_server, addr) = behind_a_doorway(&home, &shims, |cmd| {
        cmd.env(KNOWS_STARTING, "1")
            .env("SKEIN_MACHINE_ADDR", "127.0.0.1:0");
    });
    until("the held repair", || home.join("held").exists());
    let ask = |header: &str| {
        let more = format!("{header}{CLOSE}");
        let wait = Duration::from_secs(5);
        let said = answer(&addr, "GET /api/fleet/owner", &more, wait).unwrap();
        assert!(said.contains("skein is starting."), "{said}");
        said.contains("start-door.sh")
    };
    assert!(ask("Authorization: Bearer a-token\r\n"));
    assert!(ask(&format!(
        "Cookie: {}=a-token\r\n",
        skein::apiauth::COOKIE
    )));
    for stranger in [
        "",
        "Authorization: Bearer another\r\n",
        "Authorization: Bearer chat-token\r\n",
    ] {
        assert!(!ask(stranger), "told to {stranger:?}");
    }
    let token = std::fs::read_to_string(home.join("private/api-token")).unwrap();
    assert_eq!(token, "a-token");

    let port = home.join("private/machine/port");
    until("the machine port", || port.exists());
    let port = std::fs::read_to_string(port).unwrap();
    let other = home.join("private/other-machine");
    std::fs::create_dir_all(&other).unwrap();
    let id = skein::machine::tls::identity_in(&other).unwrap();
    let (conn, _) = skein::machine::tls::client(&id, skein::machine::tls::Pin::Learn).unwrap();
    let sock = TcpStream::connect(format!("127.0.0.1:{}", port.trim())).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut tls = rustls::StreamOwned::new(conn, sock);
    let ask = "GET / HTTP/1.1\r\nHost: skein\r\nAuthorization: Bearer a-token\r\n";
    write!(tls, "{ask}{CLOSE}\r\n").unwrap();
    let mut said = Vec::new();
    let _ = tls.read_to_end(&mut said);
    let said = String::from_utf8_lossy(&said);
    assert!(said.contains("skein is starting."), "{said}");
    assert!(!said.contains("start-door.sh"), "{said}");
}

/// **Under a doorway that cannot tell a server that is starting from one that works, nothing is
/// answered until the repairs are done** (SKEIN-2120). The doorway running during the first update
/// to this build is one, and it would keep a build that never gets past them.
///
/// What would make it fail: the port served early whatever the doorway said it knows.
#[test]
fn an_older_doorway_hears_nothing_until_the_repairs_are_done() {
    let (home, shims) = fixture("skein-older-doorway-it");
    hold_the_repairs(&home, &shims);
    nothing_is_heard_until_the_repairs_are_done(&home, &shims, |cmd| {
        cmd.env_remove(KNOWS_STARTING);
    });
}

/// **Nor on a fleet's first start, which has no token yet** (SKEIN-2120): a released `skein-fleet`
/// takes any answer for the end of an install, and then gives the link with the token in it.
///
/// What would make it fail: the port served early on a fleet with no token.
#[test]
fn a_first_start_is_heard_when_its_token_is_there() {
    let (home, shims) = fixture("skein-first-start-it");
    hold_the_repairs(&home, &shims);
    let token = home.join("private/api-token");
    std::fs::remove_file(&token).unwrap();
    nothing_is_heard_until_the_repairs_are_done(&home, &shims, |cmd| {
        cmd.env(KNOWS_STARTING, "1");
    });
    assert!(token.is_file(), "it is ready and has no token");
}

fn nothing_is_heard_until_the_repairs_are_done(
    home: &Path,
    shims: &Path,
    with: impl FnOnce(&mut Command),
) {
    let (mut server, addr) = behind_a_doorway(home, shims, with);
    until("the held repair", || home.join("held").exists());
    let early = answer(&addr, "GET /api/health", CLOSE, Duration::from_secs(2));
    assert_eq!(early, None);
    std::fs::remove_file(home.join("hold")).unwrap();
    until_it_answers(&mut server.0, &addr);
}

/// **No process the server starts on its way up inherits `LISTEN_FDS` or `LISTEN_PID`**
/// (SKEIN-1089).
///
/// The server is started the way the fleet's doorway starts it — the listener on descriptor 3,
/// `LISTEN_FDS=1`, `SKEIN_LISTEN_INHERITED_ONLY=1` — with `LISTEN_PID` left out, which is the
/// older half of the convention and the dangerous one: a child that inherits `LISTEN_FDS=1` with no
/// pid beside it is told, in the convention's own words, that its descriptor 3 is a socket meant
/// for it. The children looked at are the ones every start makes: `heal_fleet` runs its repairs as
/// fleet-scope commands before the server is ready — the door, the launcher, the ceilings — so once
/// the server answers, each of them has already started its `env`.
///
/// **Presence before absence.** At least one `env` must have been started, and what each wrote down
/// must carry this fixture's `SKEIN_FLEET_ROOT` — so "LISTEN_FDS is not there" is about an
/// environment this server handed on, and not about a stand-in nobody ran.
///
/// **What makes it fail**: moving `doorway::from_environment()` out of `main` and down to where the
/// port is served — which is where the variables used to be cleared, after `heal_fleet` — so the
/// stand-in `env` records `LISTEN_FDS=1` and the absence assertion names it.
#[test]
fn nothing_the_server_starts_inherits_the_socket_activation_variables() {
    let (home, shims) = fixture("skein-start-order-it");
    let root = home.join("fleet");
    let seen = home.join("seen");
    std::fs::create_dir_all(&seen).unwrap();
    // The real `env`, found before the stand-in is put in front of it, so the stand-in can print
    // with it without finding itself.
    let real_env = Command::new("sh")
        .args(["-c", "command -v env"])
        .output()
        .expect("sh ran");
    let real_env = String::from_utf8_lossy(&real_env.stdout).trim().to_string();
    assert!(
        real_env.starts_with('/'),
        "no `env` on PATH to stand in front of: {real_env:?}"
    );
    // Written aside and renamed into place: the server goes on starting fleet-scope commands after
    // it is ready (its ticks), and a record read while its `env` was still writing it would be empty.
    let shim = shims.join("env");
    crate::common::write_executable(&shim, format!(
            "#!/bin/sh\n'{real_env}' > '{seen}'/.env.$$ && mv '{seen}'/.env.$$ '{seen}'/env.$$\nexit 1\n",
            seen = seen.to_string_lossy()
        ));

    let (mut server, addr) = behind_a_doorway(&home, &shims, |_| {});
    until_it_answers(&mut server.0, &addr);

    let records: Vec<(String, String)> = std::fs::read_dir(&seen)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read_to_string(e.path()).unwrap_or_default(),
            )
        })
        .collect();
    assert!(
        !records.is_empty(),
        "the server answered and started no `env` on the way up, so there is no child here whose \
         environment says anything — `heal_fleet` ran no fleet-scope command, or `Place::path_pin` \
         no longer finds `env` on the inherited PATH"
    );
    let ours = format!("SKEIN_FLEET_ROOT={}", root.to_string_lossy());
    for (name, env) in &records {
        assert!(
            env.lines().any(|l| l == ours),
            "{name} does not carry {ours}, so it is not an environment this server handed on:\n{env}"
        );
        let inherited: Vec<&str> = env
            .lines()
            .filter(|l| l.starts_with("LISTEN_FDS=") || l.starts_with("LISTEN_PID="))
            .collect();
        assert!(
            inherited.is_empty(),
            "an `env` the server started on its way up ({name}) inherited {inherited:?} — the \
             socket-activation variables were cleared after the server had started children \
             (SKEIN-1089), and a child that trusts `LISTEN_FDS` with no `LISTEN_PID` takes its \
             own descriptor 3 for the cockpit's socket"
        );
    }
}

/// **Nor does a THREAD exist when they are cleared** (SKEIN-1089) — which the test above cannot
/// see, because a thread started before `from_environment` starts no child and writes no record.
/// `remove_var` beside another thread that may read the environment is the unsoundness the item
/// names, and the tokio runtime is where those threads come from.
///
/// Read off `main`'s own source, in order: inside `fn main`, `keep_from_children()` and then
/// `from_environment()` come before the runtime `Builder` and before anything that starts a thread
/// or a process. **What makes it fail**: building the runtime first and calling
/// `from_environment()` after it.
#[test]
fn main_clears_the_socket_variables_before_it_builds_a_runtime_or_starts_anything() {
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/bin/skein-server/main.rs"
    ));
    let start = source
        .find("\nfn main() {\n")
        .expect("skein-server has no plain `fn main() {` — is it `#[tokio::main]` again?");
    let body = &source[start..];
    let body = &body[..body.find("\n}\n").expect("fn main has no closing brace")];
    let at = |needle: &str| {
        body.find(needle)
            .unwrap_or_else(|| panic!("`fn main` no longer calls `{needle}`:\n{body}"))
    };
    let keep = at("skein::doorway::keep_from_children()");
    let clear = at("skein::doorway::from_environment()");
    let runtime = at("tokio::runtime::Builder");
    assert!(
        keep < clear,
        "`fn main` clears the socket variables before withholding the socket, and \
         `keep_from_children` reads the variables `from_environment` clears:\n{body}"
    );
    assert!(
        clear < runtime,
        "`fn main` builds the tokio runtime before `from_environment()` clears LISTEN_FDS and \
         LISTEN_PID, so `remove_var` runs beside the runtime's worker threads (SKEIN-1089):\n{body}"
    );
    for starts in [
        "std::thread::spawn",
        "thread::Builder",
        "Command::new",
        "tokio::spawn",
    ] {
        assert!(
            body.find(starts).is_none_or(|i| i > clear),
            "`fn main` reaches `{starts}` before `from_environment()` clears the socket variables \
             (SKEIN-1089):\n{body}"
        );
    }
}

/// **A start makes a box's own disk share of 0 `none`** (SKEIN-2131), before any box can be looked at
/// against it.
///
/// What would make it fail: `serve` not calling `fleet::zero_disk_shares_are_none`.
#[test]
fn a_start_makes_a_disk_share_of_0_none() {
    let (home, shims) = fixture("skein-start-zeroshare-it");
    hold_the_repairs(&home, &shims);
    let share = home.join("declared/web-main/disk");
    std::fs::create_dir_all(share.parent().unwrap()).unwrap();
    std::fs::write(&share, "0").unwrap();
    let _server = behind_a_doorway(&home, &shims, |_| {});
    until("the held repair", || home.join("held").exists());
    assert_eq!(std::fs::read_to_string(&share).unwrap(), "");
}

/// **What the doorway asks to see whether a server still answers, the real one answers at once and with
/// no look at a file** (SKEIN-2151): its first question with whether it is still starting, and the one
/// after it with a refusal that no route and no token came into.
///
/// The questions are the doorway's own (`src/server-doorway.py`). What would make it fail: a question
/// the server waits for more of, so that a healthy one is silent; or one that reads the token.
#[test]
fn the_doorways_questions_are_answered() {
    let (home, shims) = fixture("skein-doorways-question-it");
    let (mut server, addr) = behind_a_doorway(&home, &shims, |_| {});
    until_it_answers(&mut server.0, &addr);
    let asked = |name: &str| {
        let doorway = concat!(env!("CARGO_MANIFEST_DIR"), "/src/server-doorway.py");
        let script =
            "import runpy, sys; sys.stdout.buffer.write(runpy.run_path(sys.argv[1])[sys.argv[2]])";
        let out = Command::new("python3")
            .args(["-c", script, doorway, name])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let mut s = TcpStream::connect(&addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(&out.stdout).unwrap();
        let mut said = String::new();
        s.read_to_string(&mut said).unwrap();
        said
    };
    let first = asked("FIRST_QUESTION");
    assert!(first.starts_with("HTTP/1.1 200"), "{first}");
    assert!(!first.contains("x-skein-starting"), "{first}");
    // Read by a request's token check, and by nothing else asked here: a reader waits in it for ever.
    let token = home.join("private/api-token");
    std::fs::remove_file(&token).unwrap();
    let made = Command::new("mkfifo").arg(&token).status().unwrap();
    assert!(made.success());
    assert!(asked("QUESTION").starts_with("HTTP/1.1 400"));
}

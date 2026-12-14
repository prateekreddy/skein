//! What `skein resize` does from inside the fleet: refuses, with the lines to run on the host, and
//! asks the warden nothing.
//!
//! A resize is destroy + create, because sbx fixes memory, CPUs and disk at creation, and the thing
//! the destroy takes is every box's uncommitted work and the machine this process runs on. So the
//! create half is a person's act at the host (SKEIN-679), and `skein resize` prints the lines rather
//! than running them.
//!
//! **This file used to drive the resize itself** — `fleet::resize_fleet`, which copied every box
//! out, refused on a Docker it could not ask, captured the login and then asked the warden for the
//! destroy. Both of its callers refused before they reached it, so none of that ran outside these
//! tests, and it was deleted with its tests (SKEIN-1811). What is left is the refusal, and it is
//! safe to run for real now: there is nothing behind it to reach.
//!
//! Its own binary because it drives the real `skein` binary with a configured fleet and a warden
//! that records what it is asked.

mod common;

use common::{env_lock, env_pins, Scratch};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;

const FLEET: &str = "resize-fleet";

/// A warden that writes one line per request it is sent and agrees to all of them, so a request it
/// was sent is an act that happened, and an empty log is a positive statement that nothing was
/// asked.
fn logging_warden(log: PathBuf) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut raw = [0u8; 8192];
            let read = stream.read(&mut raw).unwrap_or(0);
            let request = String::from_utf8_lossy(&raw[..read]).to_string();
            let first = request.lines().next().unwrap_or_default().to_string();
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log)
                .map(|mut f| writeln!(f, "{first}"));
            let body = r#"{"state":"ran","ok":true,"said":"done"}"#;
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    port
}

/// **`skein resize` refuses in-fleet, says what it would cost and what to run, and asks the warden
/// nothing** (SKEIN-679, SKEIN-1811).
///
/// Run as the real binary. This used to be read out of `src/bin/skein.rs` instead, because running
/// it was dangerous: on the day the guard broke, `cmd_resize` would have reached `resize_fleet` and
/// asked for `sbx rm -f` against the sandbox the test was running in. That function is gone, so
/// running the command is now the test.
///
/// **What would make this fail**: `skein resize` exiting 0 (a person reads that as a resize under
/// way); a refusal without the destroy line and the create line, which leaves a person nothing to
/// run; the size they typed not being said back, which leaves them thinking the line already
/// carries it; or the command asking the warden for anything at all.
#[test]
fn the_cli_resize_refuses_with_the_host_lines_and_asks_the_warden_nothing() {
    let _env = env_lock();
    let root = Scratch::boxes("skein-resize-cli");
    let log = root.join("warden.log");
    let warden = format!("127.0.0.1:{}", logging_warden(log.clone()));
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_WARDEN", &warden);
    let mut config = skein::config::load_config();
    config.fleet_sandbox = FLEET.into();
    skein::config::save_config(&config).expect("configure the fleet");

    let out = Command::new(env!("CARGO_BIN_EXE_skein"))
        .args(["resize", "8g", "4"])
        .env("SKEIN_HOME", root.join("skein"))
        .env("SKEIN_FLEET_ROOT", root.join("boxes"))
        .env("SKEIN_WARDEN", &warden)
        .env_remove("SKEIN_BOX")
        .output()
        .expect("run skein resize");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    assert!(
        !out.status.success(),
        "`skein resize` succeeded, and from inside the fleet there is nothing it can resize:\n{said}"
    );
    assert!(
        said.contains("cannot resize it from here"),
        "the refusal does not say what was refused:\n{said}"
    );
    assert!(
        said.contains(&format!("sbx 'rm' '-f' '{FLEET}'")) && said.contains("create it on the host"),
        "the refusal does not carry the destroy and create lines a person runs on the host:\n{said}"
    );
    assert!(
        said.contains("memory 8g, cpus 4"),
        "the size that was asked for is not said back:\n{said}"
    );
    let asked = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        asked.trim().is_empty(),
        "`skein resize` asked the warden for something, and the only act a resize has ever asked \
         it for is the destroy:\n{asked}"
    );
}

//! An act settles every remembered answer it makes wrong — the other three gates.
//!
//! `tests/fleet_launch/` covers the liveness gate for the three box acts. This covers the wrapper
//! itself, `fleet::disturbing`, against the sandbox listing. The two *sandbox* acts it was written
//! for are gone from skein: the resize with SKEIN-1811, and the create with the route that was its
//! only caller (SKEIN-1826), so what is left here is the wrapper on its unhappy paths.
//!
//! **Through `tests/` for the same reason as the others.** `cfg!(test)` is false for the library
//! these tests link, so the gates are live here and disabled in unit tests — a missing settle is
//! invisible inside the crate.
//!
//! **Read exactly once after the act.** A `Gate` serves its last good answer while refreshing behind
//! the caller, so a second read can be answered by the refresh the first one started — which hides
//! precisely the staleness under test. Every assertion here is one read.

mod common;

use common::{env_lock, env_pins, EnvPins, Scratch};
use skein::config::{load_config, save_config};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const FLEET: &str = "gate-fleet";

/// A warden that creates by touching the marker, and counts what it was asked.
fn fake_warden(marker: PathBuf) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let marker = marker.clone();
            let counted = Arc::clone(&counted);
            std::thread::spawn(move || {
                let mut raw = [0u8; 8192];
                let read = stream.read(&mut raw).unwrap_or(0);
                let request = String::from_utf8_lossy(&raw[..read]).to_string();
                if request.contains("/v1/create") {
                    counted.fetch_add(1, Ordering::SeqCst);
                    let _ = std::fs::write(&marker, "made");
                } else if request.contains("/v1/destroy") {
                    counted.fetch_add(1, Ordering::SeqCst);
                    let _ = std::fs::remove_file(&marker);
                }
                // The sighting answers from the marker the create and destroy move: in-fleet it is
                // the ONLY way to ask which sandboxes exist, and the warden is what runs `sbx ls`.
                let body = match request.starts_with("GET /v1/fleet") {
                    true => match marker.exists() {
                        true => format!("{{\"sandboxes\":[\"{FLEET}\"],\"capabilities\":[]}}"),
                        false => "{\"sandboxes\":[],\"capabilities\":[]}".to_string(),
                    },
                    false => r#"{"state":"ran","ok":true,"said":"done"}"#.to_string(),
                };
                let body = body.as_str();
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            });
        }
    });
    (port, asked)
}

/// **Which sandboxes exist, from the one source that can answer here.**
///
/// The warden's sighting. `sbx ls` was the other reader and it asks about a machine this process is
/// not standing on — skein runs inside the sandbox (SKEIN-576) — so `sbx::fleet_boxes` honestly
/// returns nothing here and the branch that read it went with the deployment that made it an
/// answer. One fact (`Remembered::SandboxListing`), and these tests are about the fact rather than
/// about a reader, which is why they ask through this rather than inline.
fn sandboxes_now() -> Vec<String> {
    skein::warden_client::sighting()
        .map(|s| s.sandboxes)
        .unwrap_or_default()
}

/// Set up a scratch fleet whose warden answers from a marker it controls.
///
/// No `sbx` on `$PATH`: this used to install one whose `ls` read the same marker, and nothing has
/// run it since the listing lost its `sbx` arm (d7b2d9f8). `$SKEIN_LS_CMD` is unset, so the
/// listing is the in-fleet one, which cannot ask.
///
/// The pins come back **last** in the tuple so they drop **first**: bindings from one `let` are
/// dropped in reverse, so the variables stop naming the scratch root before the scratch root is
/// removed. `$SKEIN_WARDEN` is pinned here as well as put back by hand in the tests —
/// each test restores them at the point it wants them restored, mid-body, and these pins are what
/// covers the path where an assertion before that line unwinds past it.
fn stage(what: &str) -> (Scratch, PathBuf, Arc<AtomicUsize>, EnvPins) {
    let root = Scratch::boxes(&format!("skein-gate-{what}"));
    let marker = root.join("sandbox-exists");
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .unset("SKEIN_LS_CMD");
    let (port, asked) = fake_warden(marker.clone());
    pins.set("SKEIN_WARDEN", format!("127.0.0.1:{port}"));
    let mut config = load_config();
    config.fleet_sandbox = FLEET.into();
    save_config(&config).expect("configure the fleet");
    // The gate is process-global and these tests run in one process, so the previous test's answer
    // is exactly the kind of remembered value they are about. Each starts from nothing remembered —
    // which is the one thing a test may do that production must not: the world it is about to warm
    // the gate with is the world it just built.
    skein::sbx::forget_fleet_boxes();
    // The sighting too, and for exactly the same reason: it is process-global, each test points
    // `$SKEIN_WARDEN` at a fresh fake, and a gate holding the previous test's answer would serve
    // one test's warden to the next. It is the second reader of the same fact (SKEIN-576) and it
    // has to be warmed the same way.
    skein::warden_client::forget_sighting();
    (root, marker, asked, pins)
}

/// An act that **fails** settles what it disturbed, which is the path a call at the end would miss.
///
/// This is the wrapper itself, against a real gate and a real change in the world — not a
/// particular act, because the acts are the thing that keeps changing: the fleet create and
/// `resize_fleet` were both wrapped, and both are deleted (SKEIN-1826, SKEIN-1811). What the
/// wrapper buys is every path out that is not the happy one — and a test that passes either way is
/// not a test.
#[test]
fn an_act_that_fails_still_settles_what_it_disturbed() {
    let _env = env_lock();
    let (_root, marker, _asked, _pins) = stage("failing");
    std::fs::write(&marker, "made").unwrap();

    let seen = sandboxes_now();
    assert!(
        seen.contains(&FLEET.to_string()),
        "the gate must start warm and right: the sandbox is there"
    );

    // The world changes and the act then fails — a destroy that got as far as the wire and lost the
    // reply, a create that made the sandbox and could not install the substrate. The remembered
    // listing is wrong from this moment and nothing else is going to notice.
    let failed: Result<(), String> =
        skein::fleet::disturbing(&[skein::fleet::Remembered::SandboxListing], || {
            std::fs::remove_file(&marker).unwrap();
            Err("it fell over after doing the thing".into())
        });
    assert!(failed.is_err());

    // One read, and no forget in between.
    let after = sandboxes_now();
    std::env::remove_var("SKEIN_WARDEN");
    assert!(
        after.is_empty(),
        "an act that failed left the listing remembering a sandbox that is gone: {after:?}"
    );
}

/// A panic settles it too. A `?` is the common path and a panic is the one a pair of calls loses.
#[test]
fn a_panic_inside_an_act_still_settles_what_it_disturbed() {
    let _env = env_lock();
    let (_root, marker, _asked, _pins) = stage("panicking");
    std::fs::write(&marker, "made").unwrap();
    assert!(!sandboxes_now().is_empty());

    let fell_over = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        skein::fleet::disturbing(&[skein::fleet::Remembered::SandboxListing], || {
            std::fs::remove_file(&marker).unwrap();
            panic!("the doer fell over mid-act");
        })
    }));
    assert!(fell_over.is_err());

    let after = sandboxes_now();
    std::env::remove_var("SKEIN_WARDEN");
    assert!(
        after.is_empty(),
        "a panic left the listing remembering a sandbox that is gone: {after:?}"
    );
}

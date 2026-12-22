//! **The GitHub broker** (SKEIN-2002): GitHub tokens never enter a box.
//!
//! The owner's decision of 2026-12-21: a box holds only a placeholder, and a small skein proxy
//! outside the box swaps in the real token on requests to GitHub's hosts, and nowhere else. The
//! Claude login is not brokered.
//!
//! What it changes, against what `gitgate` says a box holds: the files `gitgate::refresh_tokens`
//! places in a box's `git-tokens/` keep their names and their meaning, and hold a placeholder in
//! place of the token ([`book`]). The credential helper and the `gh` shim read them exactly as
//! before and hand git and gh the placeholder. The box reaches GitHub through the broker
//! ([`proxy`]), which knows the box by the key in its `HTTPS_PROXY`, terminates TLS for GitHub's
//! hosts with a certificate from the fleet's own CA ([`ca`]), which only boxes are told to trust,
//! and swaps the placeholder for the token it stands for, when the request is about a repository
//! that token was placed for. Every connection a box makes through it is a line in that box's
//! egress log ([`log`]).
//!
//! **Where it runs: in skein-server, outside every box, as the fleet's user.** skein-server is
//! already the process that holds every token and the App's key and mints what boxes are given, so
//! a broker inside it holds nothing that was not already there. A box cannot reach into it: the
//! box's session is in a Landlock domain (`skein scope-signals`), which also denies ptrace of
//! anything outside it, and `private/`, where the real tokens are, is under the cover.
//!
//! **Per box, and off unless the box's own setting says so** ([`on_for`]): skein-server always runs
//! the broker, idle while no box uses it, and a box goes through it once its switch is on, from its
//! next start ("GitHub through the broker" on the box's settings). For a box with it on,
//! `refresh_tokens` places placeholders and the launcher removes the sandbox's `GH_TOKEN`, whether
//! or not the broker answers at that moment: a broker that is down fails that box's GitHub
//! requests, and is a doctor line ([`answers`]), rather than being the moment real tokens go back
//! into the box. A box with it off holds its tokens as it did before the broker.
//!
//! **Its port outlives the server** (SKEIN-2002's second slice). In the fleet, the doorway
//! (`src/server-doorway.py`) opens the broker's listener beside the cockpit's, before any box
//! exists, and hands both to every skein-server it starts (`doorway::gh_broker_listener`). A server
//! that crashes or is updated leaves the listener open: a box's connection waits in its queue
//! until the next server accepts it, and the port every box was started with stays the broker's.

pub mod book;
pub mod ca;
pub mod hosts;
pub mod log;
pub mod proxy;

use std::path::{Path, PathBuf};
use std::sync::Arc;

/// rustls's ring backend, as `machine::tls` uses it and for the reason it gives there.
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The box's switch: a flag in what skein decided about the box (`state::declared`), where the box
/// cannot write it, as `uncovered` and `privileged` are.
pub const SWITCH: &str = "gh-broker";

/// Whether `box_name` goes to GitHub through the broker: its [`SWITCH`] is on. Read at each start
/// and each token refresh, so turning it on applies from the box's next start.
pub fn on_for(home: &Path, box_name: &str) -> bool {
    crate::state::declared::read(home, box_name, SWITCH).is_some_and(|v| v.trim() == "1")
}

/// Turn `name`'s [`SWITCH`] on or off.
pub fn set_for(home: &Path, name: &crate::util::Name, on: bool) -> Result<(), String> {
    match on {
        true => crate::state::declared::write(home, name.as_str(), SWITCH, b"1"),
        false => crate::state::declared::clear(home, name.as_str(), SWITCH),
    }
}

/// **Whether `box_name`'s namespace reaches GitHub through the broker** (SKEIN-2024): what its
/// launcher left in `boxes/<name>/ghbroker.route` at its last start, `broker` or `direct`, or what
/// [`expect_route`] wrote for a start that has not reached the launcher yet. No word is the direct
/// route: a launcher too old to leave one, which a release with this check makes stale anyway
/// (`launcher`), is placed tokens, which the broker passes on unchanged if it is behind it.
///
/// The switch ([`on_for`]) is what the person decided; this is what the box is running. The two
/// differ from the moment the switch is turned, on or off, until the box's next whole start, and in
/// between a placeholder in the box is worthless: its requests go straight to GitHub, which refuses
/// it. That is how a box lost `gh` and `git push` on 2026-12-22, its switch turned on after
/// its launcher ran and its agent alone restarted.
pub fn routed(home: &Path, box_name: &str) -> bool {
    let said = std::fs::read_to_string(crate::state::boxes::gh_broker_route(home, box_name))
        .unwrap_or_default();
    matches!(said.trim(), "broker" | "expect-broker")
}

/// **Whether `box_name` is placed placeholders rather than its tokens**: its switch is on and its
/// namespace goes through the broker ([`routed`]). Both, so a box never holds a placeholder on a
/// route where nothing swaps it back (SKEIN-2024); a box whose switch is on and whose launcher did
/// not route it is placed its tokens, as before the broker, until it is restarted whole, and its
/// row says it needs that restart (`fleet::why_cover_is_stale`).
pub fn places_placeholders(home: &Path, box_name: &str) -> bool {
    on_for(home, box_name) && routed(home, box_name)
}

/// Whether `box_name` runs on a route its switch no longer chooses ([`on_for`] against [`routed`]):
/// the switch was turned after its launcher ran, and only a whole start applies it. The board's
/// `gh-broker` reason for "restart to apply" (`fleet::why_cover_is_stale`), so the cockpit's
/// Restart restarts the whole box rather than its agent alone, which leaves the route as it was.
/// Not while the broker is not running: a whole start would take the direct route again.
pub fn awaits_restart(home: &Path, box_name: &str) -> bool {
    on_for(home, box_name) != routed(home, box_name) && !switched_on_without_broker(home, box_name)
}

/// Before a start's credentials are placed: the route the launcher is about to be given, so the
/// tokens placed before it runs match the namespace it makes. `broker` when `spec` (the start's
/// `BoxSpec::gh_broker`) names one and the CA the launcher copies exists; the launcher overwrites
/// it with what it did ([`settle_route`]).
pub fn expect_route(home: &Path, box_name: &str, spec: &str) -> Result<(), String> {
    let broker = !spec.is_empty()
        && std::fs::metadata(ca::cert_path(&book::dir(home))).is_ok_and(|m| m.len() > 0);
    let path = crate::state::boxes::gh_broker_route(home, box_name);
    let dir = path.parent().unwrap_or(home).to_path_buf();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let word = if broker {
        "expect-broker\n"
    } else {
        "expect-direct\n"
    };
    crate::util::write_atomic(&path, &dir, word.as_bytes())
}

/// After the launcher has run: whether the route it took is the one [`expect_route`] expected.
/// A launcher that left no answer (one from before the file) has its expectation removed, so
/// [`routed`] goes by what that launcher did write. `false` means the tokens placed before it ran
/// are the wrong kind, and the caller places them again.
pub fn settle_route(home: &Path, box_name: &str, expected: bool) -> bool {
    let path = crate::state::boxes::gh_broker_route(home, box_name);
    let said = std::fs::read_to_string(&path).unwrap_or_default();
    if said.trim().starts_with("expect-") {
        let _ = std::fs::remove_file(&path);
    }
    routed(home, box_name) == expected
}

/// Where a running broker says it listens: `private/ghbroker/listen`, holding its port and pid.
pub fn listen_path(home: &Path) -> PathBuf {
    book::dir(home).join("listen")
}

/// A running broker, as its listen file says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listening {
    pub port: u16,
    pub pid: u32,
}

/// The broker a server started for `home`, as its listen file says, whether or not it answers
/// now: the port a box with [`on_for`] is sent to (`fleet::BoxSpec::gh_broker`).
pub fn configured(home: &Path) -> Option<Listening> {
    let text = std::fs::read_to_string(listen_path(home)).ok()?;
    let mut words = text.split_whitespace();
    let port: u16 = words.next()?.parse().ok()?;
    let pid: u32 = words.next()?.parse().ok()?;
    Some(Listening { port, pid })
}

/// **Whether the fleet's broker is running**: the server its listen file names is alive. Not
/// whether it answers this second ([`answers`], a network round trip the board cannot make for
/// every box on every tick): a server that has died leaves its listen file behind with the pid of a
/// process that is gone, and that is the broker that is not running (SKEIN-2024).
pub fn running(home: &Path) -> bool {
    configured(home).is_some_and(|at| Path::new(&format!("/proc/{}", at.pid)).exists())
}

/// **Whether `box_name`'s switch is on, the fleet's broker is not running, and the box is on the
/// direct route** (SKEIN-2024): it then holds its own token ([`places_placeholders`]), and
/// a restart does not change that, so it is said as itself (the board's `gh_broker`, the `github
/// reach` line) and never as "restart to apply". It goes once the broker runs: the box then
/// needs a whole start to go behind it, which is [`awaits_restart`]'s. A box already behind a
/// broker that has stopped holds placeholders and is the `github reach` line's "not answering".
pub fn switched_on_without_broker(home: &Path, box_name: &str) -> bool {
    on_for(home, box_name) && !routed(home, box_name) && !running(home)
}

/// What the box and the health line say of a box [`switched_on_without_broker`].
pub fn not_running_sentence(box_name: &str) -> String {
    format!("skein's GitHub broker is not running, so {box_name} is using its own token")
}

/// Whether the broker at `at` answers: a request sent to it gets an HTTP status line back within
/// `patience`. Not a connection alone, since the doorway holds the listener while no server is
/// accepting on it, and a connect then succeeds with nobody behind it.
pub fn answers(at: Listening, patience: std::time::Duration) -> bool {
    use std::io::{Read, Write};
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], at.port));
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, patience) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(patience));
    let _ = stream.set_write_timeout(Some(patience));
    if stream
        .write_all(b"OPTIONS * HTTP/1.1\r\nHost: skein-health\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut head = [0u8; 12];
    let mut got = 0;
    while got < head.len() {
        match stream.read(&mut head[got..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
    }
    got >= 9 && head.starts_with(b"HTTP/1.")
}

/// Start a broker for `config`, record it in the listen file, and serve on the current runtime.
/// On `listener` when the doorway handed one in, so the port is the one every box already holds;
/// else on a loopback port of its own (a server not started by the doorway). Answers the address.
pub async fn start(
    config: proxy::Config,
    listener: Option<std::net::TcpListener>,
) -> Result<std::net::SocketAddr, String> {
    let home = config.home.clone();
    let broker = Arc::new(proxy::Broker::new(config)?);
    let listener = match listener {
        Some(handed) => {
            handed
                .set_nonblocking(true)
                .map_err(|e| format!("the GitHub broker's listener: {e}"))?;
            tokio::net::TcpListener::from_std(handed)
                .map_err(|e| format!("the GitHub broker's listener: {e}"))?
        }
        None => tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| format!("the GitHub broker could not listen: {e}"))?,
    };
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let dir = book::dir(&home);
    crate::secret::make_dir(&dir)?;
    crate::util::write_atomic(
        &listen_path(&home),
        &dir,
        format!("{} {}\n", addr.port(), std::process::id()).as_bytes(),
    )?;
    tokio::spawn(proxy::serve(listener, broker));
    Ok(addr)
}

/// The last `limit` connections `box_name` made through the broker, for the cockpit.
pub fn egress(home: &Path, box_name: &str, limit: usize) -> Result<Vec<log::Entry>, String> {
    let name = crate::util::Name::checked(box_name)?;
    Ok(log::recent(home, &name, limit))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The switch and the route are two facts, and a placeholder needs both** (SKEIN-2024).
    /// The case of SKEIN-2024 first: the switch on, its launcher having taken the direct route. What
    /// would make each line fail: `places_placeholders` going by the switch alone (the first),
    /// `routed` reading a missing word as the broker (the second), `settle_route` keeping skein's
    /// own expectation as the launcher's answer (the last), `awaits_restart` comparing anything but
    /// the two (the restart lines).
    #[test]
    fn a_box_is_placed_placeholders_only_on_the_route_through_the_broker() {
        let home = crate::testutil::tempdir();
        let name = crate::util::Name::new("web-main").unwrap();
        let route = crate::state::boxes::gh_broker_route(&home, "web-main");
        std::fs::create_dir_all(route.parent().unwrap()).unwrap();
        set_for(&home, &name, true).unwrap();

        std::fs::write(&route, "direct\n").unwrap();
        assert!(!places_placeholders(&home, "web-main"));
        // No broker running (SKEIN-2024): the box is on its own token, said as that, and not as
        // a restart, which would take the direct route again. Fails if `awaits_restart` ignores
        // whether the broker runs, or `running` reads a listen file whose server is gone as one.
        assert!(switched_on_without_broker(&home, "web-main"));
        assert!(
            !awaits_restart(&home, "web-main"),
            "a restart asked for with no broker"
        );
        let listen = listen_path(&home);
        std::fs::create_dir_all(listen.parent().unwrap()).unwrap();
        std::fs::write(&listen, "4321 2147483647\n").unwrap();
        assert!(
            !running(&home),
            "a gone server's listen file read as a running broker"
        );
        assert!(switched_on_without_broker(&home, "web-main"));
        // The broker running: now a restart puts the box behind it.
        std::fs::write(&listen, format!("4321 {}\n", std::process::id())).unwrap();
        assert!(running(&home));
        assert!(!switched_on_without_broker(&home, "web-main"));
        assert!(awaits_restart(&home, "web-main"), "no restart asked for");
        std::fs::remove_file(&route).unwrap();
        assert!(!routed(&home, "web-main"), "no word read as the broker");

        std::fs::write(&route, "broker\n").unwrap();
        assert!(places_placeholders(&home, "web-main"));
        assert!(!awaits_restart(&home, "web-main"));
        // The switch off on a box still behind the broker: tokens, and a restart to apply it.
        set_for(&home, &name, false).unwrap();
        assert!(!places_placeholders(&home, "web-main"));
        assert!(awaits_restart(&home, "web-main"));
        set_for(&home, &name, true).unwrap();

        // A start that expects the broker: no CA yet means direct, then with it, the broker.
        expect_route(&home, "web-main", "4321 /dir").unwrap();
        assert!(
            !routed(&home, "web-main"),
            "expected the broker with no CA to give"
        );
        let ca = ca::cert_path(&book::dir(&home));
        std::fs::create_dir_all(ca.parent().unwrap()).unwrap();
        std::fs::write(&ca, "pem").unwrap();
        expect_route(&home, "web-main", "").unwrap();
        assert!(
            !routed(&home, "web-main"),
            "expected the broker with no broker"
        );
        expect_route(&home, "web-main", "4321 /dir").unwrap();
        assert!(places_placeholders(&home, "web-main"));
        // The launcher answered direct: the expectation was wrong, and the route is direct.
        std::fs::write(&route, "direct\n").unwrap();
        assert!(!settle_route(&home, "web-main", true));
        assert!(!places_placeholders(&home, "web-main"));
        // A launcher that left no word: skein's own expectation is not taken for one.
        expect_route(&home, "web-main", "4321 /dir").unwrap();
        assert!(!settle_route(&home, "web-main", true));
        assert!(!route.exists());
        assert!(!places_placeholders(&home, "web-main"));
    }
}

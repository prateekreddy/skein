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

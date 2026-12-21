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
//! **Off unless the fleet asks for it**: skein-server starts the broker only when
//! `SKEIN_GH_BROKER=1` ([`wanted`]), and both `refresh_tokens` and the launcher place
//! placeholders only while a broker answers ([`live`]). Without one, a box gets its tokens as it
//! did before, so an sbx fleet on v0.2.0 is untouched.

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

/// Whether this fleet asked for the broker: `SKEIN_GH_BROKER=1` in skein-server's environment.
pub fn wanted() -> bool {
    std::env::var("SKEIN_GH_BROKER").is_ok_and(|v| v.trim() == "1")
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

/// The broker that answers for `home` now, if one does: its listen file names a port, and a
/// connection to that port on loopback is accepted.
pub fn live(home: &Path) -> Option<Listening> {
    let text = std::fs::read_to_string(listen_path(home)).ok()?;
    let mut words = text.split_whitespace();
    let port: u16 = words.next()?.parse().ok()?;
    let pid: u32 = words.next()?.parse().ok()?;
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500)).ok()?;
    Some(Listening { port, pid })
}

/// Start a broker for `config` on a loopback port of its own, record it in the listen file, and
/// serve on the current runtime. Answers the address it listens on.
pub async fn start(config: proxy::Config) -> Result<std::net::SocketAddr, String> {
    let home = config.home.clone();
    let broker = Arc::new(proxy::Broker::new(config)?);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("the GitHub broker could not listen: {e}"))?;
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

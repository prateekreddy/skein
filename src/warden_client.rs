//! The host warden, as skein reaches it (docs/decisions/five-nouns-replace-the-primitives.md §14's `warden-client`), and the host acts skein shows the
//! person instead of doing.
//!
//! **The warden audits and observes** (SKEIN-1515, checkpoint 6.10, with `sbx` as the one
//! backend). skein reports what it did into a log it cannot rewrite ([`reported`]), and asks what
//! sandboxes the host has ([`sighting`]). Fleet create and destroy are not the warden's: each is one
//! `sbx` command, rendered by [`Act`], that skein shows the person, and skein sees the result for
//! itself (it is running in the new sandbox, and measures its size).
//!
//! **The one act it still does is a tunnel**, pending the owner's answer on SKEIN-1515: a warden that
//! keeps an SSH tunnel open reopens it when it drops, and a person's own `ssh` does not. [`perform`]
//! asks the warden for a tunnel and, when it will not or is not there, hands back the same line for
//! the person (`docs/decisions/warden-audits-and-observes.md`). Which happens is detected, never
//! configured, and in both cases the page sees the tunnel by looking through it
//! (`machine::tunnel::up`), never by the warden's word.
//!
//! **The operation id is derived, not minted**, so asking twice for the same tunnel names one
//! operation, and the id a person types at the warden's terminal is short and stable.

use crate::util::{sh_quote, Gate};
use serde::Deserialize;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// Where the warden listens. Loopback, and docs/decisions/the-warden-is-a-separate-host-service.md §8.6 says why.
pub const DEFAULT_PORT: u16 = 7879;

/// The header the shared secret travels in. Spelled here rather than imported: this crate does not
/// depend on the warden's, deliberately (`tools/module-check.py` asserts it), so the two ends agree
/// by a constant each and by the roundtrip test that would fail if they stopped.
pub const SECRET_HEADER: &str = "x-skein-warden";

/// How long to wait for a reply. Long, because the person at the host has to read the prompt and
/// type an id before the tunnel is even started.
const REPLY: Duration = Duration::from_secs(1800);

/// The same, for an audit entry — which nobody types anything for.
///
/// **Its own number, and the difference is the point.** An entry reported on the tunnel's timeout
/// would let an unresponsive warden hold a box destroy open for half an hour, and the log exists to
/// record what skein did, not to become a way of stopping it.
const AUDIT_REPLY: Duration = Duration::from_secs(5);

/// How long to wait for the connection itself.
///
/// `TcpStream::connect` has no timeout of its own: an address that accepts nothing and refuses
/// nothing — a firewall that drops — hangs until the kernel gives up, minutes later. Every call here
/// is to a process on the same machine, so seconds is generous.
const CONNECT: Duration = Duration::from_secs(5);

/// How long [`Warden::glance`] waits for a reply — a probe's budget, not a doer's.
const GLANCE: Duration = Duration::from_secs(2);

/// How long the health panel's answer about the warden is reused before asking again.
///
/// The panel refreshes every fifteen seconds and there are as many panels as open tabs, so this is
/// a permanent load rather than an occasional call — the same reasoning that put a [`Gate`] in
/// front of `sbx ls`. A refused connection on loopback returns instantly and none of this matters;
/// a `$SKEIN_WARDEN` pointing at a host that drops packets is where it does.
const SIGHTING_FRESH: Duration = Duration::from_secs(10);

static SIGHTING_GATE: Gate<Sighting> = Gate::new();

/// Why a [`sighting`] failed, in the terms the ADVICE differs on.
///
/// Not a nicety. "It is not there" and "it answered and would not tell me" send a reader to opposite
/// places — one builds and starts a binary, the other looks at a secret, a version, or at what is
/// actually squatting that port — and a check that gives the first answer to the second question is
/// worse than one that says nothing. It shipped that way this morning and told somebody to build a
/// warden they were plainly running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unseen {
    /// Nothing accepted the connection.
    Unreachable,
    /// Something answered, and it was not the answer this asks for.
    Answered,
}

/// What the last [`sighting`] failure was, when there was one.
pub fn sighting_trouble() -> Option<Unseen> {
    SIGHTING_KIND.lock().ok().and_then(|k| *k)
}

static SIGHTING_KIND: std::sync::Mutex<Option<Unseen>> = std::sync::Mutex::new(None);

/// The last [`sighting`] failure in words. Remembered beside the gate rather than re-derived,
/// because asking again is a different question — a warden that has just come back would answer
/// while the panel is still explaining the failure.
static SIGHTING_WHY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// What the configured warden can see, remembered for [`SIGHTING_FRESH`].
///
/// `None` means it could not be asked, and [`sighting_failure`] says why in the words the panel
/// prints. Separated because "nothing there" and "could not ask" are different things to say, and a
/// check that says the first when it means the second sends somebody to look at the wrong machine.
pub fn sighting() -> Option<Sighting> {
    // Zero in tests: they point `$SKEIN_WARDEN` at a different fake per case and run in parallel, so
    // a process-wide gate would serve one test's warden to another.
    let fresh = if cfg!(test) {
        Duration::ZERO
    } else {
        SIGHTING_FRESH
    };
    SIGHTING_GATE.get(fresh, || match Warden::configured().glance() {
        Ok(seen) => {
            if let Ok(mut slot) = SIGHTING_KIND.lock() {
                *slot = None;
            }
            remember_sighting_failure(None);
            Some(seen)
        }
        Err(why) => {
            // The connect error is the one the client itself writes, and it is the only failure
            // where nothing was on the other end. Everything else — a refusal, a body that would
            // not parse — means something answered.
            let kind = match why.contains("is not answering on") {
                true => Unseen::Unreachable,
                false => Unseen::Answered,
            };
            if let Ok(mut slot) = SIGHTING_KIND.lock() {
                *slot = Some(kind);
            }
            remember_sighting_failure(Some(why));
            None
        }
    })
}

fn remember_sighting_failure(why: Option<String>) {
    if let Ok(mut slot) = SIGHTING_WHY.lock() {
        *slot = why;
    }
}

/// Somebody has set the WARDEN's variable on a process that is a CLIENT.
///
/// `$SKEIN_WARDEN_PORT` is read by `skein-warden` and by nothing here. Setting it on `skein` or
/// `skein-server` looks like it should move where they ask and does not — they go on asking
/// [`DEFAULT_PORT`], which is now whatever else is listening there. The failure that follows is a
/// refusal from a stranger rather than a connection error, so it reads as the warden being broken.
///
/// **Two variables because they are two questions, not one setting spelled twice.** `serve::bind`
/// takes a port and no host at all: the warden works out its own addresses — loopback, and each
/// Docker bridge — from the machine it is standing on, and a `host:port` variable on that side
/// would be a way to widen the bind by configuration, which is the one thing docs/decisions/the-warden-is-a-separate-host-service.md §8.6 rules out. The
/// client needs a full address for the opposite reason: it reaches the host from inside the
/// sandbox, where the host is not `127.0.0.1`. They share a number and nothing else.
///
/// None of which helps somebody who set the wrong one, so this says so where they are looking.
pub fn misdirected() -> Option<String> {
    let port = std::env::var("SKEIN_WARDEN_PORT").ok()?;
    let port = port.trim();
    if port.is_empty() {
        return None;
    }
    // Both set is somebody who knows what they are doing, whether or not the two agree — and if they
    // disagree, `where_it_asks` already prints the one that counts.
    if std::env::var("SKEIN_WARDEN").is_ok_and(|v| !v.trim().is_empty()) {
        return None;
    }
    Some(format!(
        "`$SKEIN_WARDEN_PORT={port}` is set here, and it is the WARDEN's variable \u{2014} this \
         process reads `$SKEIN_WARDEN`, so it is still asking {asking}. Set \
         `SKEIN_WARDEN={host}:{port}` as well. They are two variables because the warden takes a \
         port and works its own addresses out from the machine it is on (architecture \u{a7}8.6), \
         while a client has to name one \u{2014} and the one a client needs is the HOST, which \
         from inside the sandbox is not loopback.",
        asking = where_it_asks(),
        host = default_host()
    ))
}

/// The address this process asks, as a person would type it.
///
/// Printed rather than assumed: `$SKEIN_WARDEN` moves it, and a diagnostic that says a warden is not
/// answering without saying *where it looked* is unfalsifiable by the person reading it.
pub fn where_it_asks() -> String {
    let warden = Warden::configured();
    format!("{}:{}", warden.host, warden.port)
}

/// Why the warden could not be asked, for the health banner and `skein doctor`.
pub fn sighting_failure() -> Option<String> {
    SIGHTING_WHY.lock().ok().and_then(|why| why.clone())
}

/// A 5xx that is a proxy saying nothing is listening, rather than the warden saying something: its
/// body is not the JSON every warden reply is, and it names a refused connection. What the proxy
/// said, in its own words, for the sentence; `None` for anything else (SKEIN-1279).
fn refused_on_the_way(raw: &str) -> Option<String> {
    let code: u16 = raw.split(' ').nth(1)?.parse().ok()?;
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_, b)| b)
        .unwrap_or("")
        .trim();
    let from_a_warden =
        serde_json::from_str::<serde_json::Value>(body).is_ok_and(|v| v.is_object());
    let refused = body.to_ascii_lowercase().contains("connection refused");
    ((500..600).contains(&code) && !from_a_warden && refused)
        .then(|| format!("{code}: {}", body.chars().take(160).collect::<String>()))
}

/// A non-200 in the warden's own words, or the first of the body when it did not send any.
fn refusal(code: u16, said: &str) -> String {
    let why = serde_json::from_str::<serde_json::Value>(said)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_string))
        .unwrap_or_else(|| said.chars().take(200).collect());
    format!("the warden refused to say what it can see ({code}): {why}")
}

/// The warden, as skein addresses it.
pub struct Warden {
    host: String,
    port: u16,
    /// Nobody said where the warden is, so [`default_host`] and [`DEFAULT_PORT`] were used.
    ///
    /// Carried rather than re-derived at the send, because the two things this separates are done
    /// in different places and only one of them is a hazard: [`Warden::configured`] computes an
    /// *address* — a string [`where_it_asks`] prints into a diagnostic — while
    /// [`Warden::send_within`] opens a *connection* to one. The test guard is on the second, so a
    /// test may still assert what the default address is (`the_warden_is_looked_for_on_the_host…`
    /// does, and that is the whole content of SKEIN-475) without being refused for it.
    defaulted: bool,
}

/// Where the shared secret is (docs/decisions/the-warden-is-a-separate-host-service.md, R5), derived the same way on both sides.
///
/// **From the volume root, because that is what the cover is derived over.** R5 puts the secret
/// "under the cover of requirement 2", and the cover follows `$SKEIN_HOME`; a secret at a fixed
/// `~/.skein/warden` held R5 only while the volume sat at its default — repoint the volume (the
/// documented backup flow does: `SKEIN_HOME=~/.skein-backup-<date> skein repoint`) and the cover
/// moved while the secret stayed behind, uncovered. So the home is `{$SKEIN_HOME | ~/.skein}/warden`
/// — under the cover for every volume location, by construction. `$SKEIN_WARDEN_HOME` stays as the
/// explicit override at both ends, for tests and development, and setting it is the operator
/// deliberately stepping outside the covered world: nothing re-derives a cover over it.
///
/// **Not read from `config`.** The rule this module keeps — and `docs/modules.toml` states — is that
/// a client which had to ask `config` or `fleet` anything is a client the thing it is talking about
/// could shape. So the chain above is resolved from the environment directly, reproducing
/// `config::skein_home` (`src/config.rs`) rather than calling it — the same reading, including
/// "empty is unset" — and `warden/src/lib.rs`'s `home()` spells the identical chain on the other
/// end, with the roundtrip test to fail if they drift.
///
/// **And it does not ask where skein is running.** There is one deployment (SKEIN-576), and there
/// was nothing to ask even before that: in the fleet the volume is mounted at its host path, so the same chain
/// resolves to the same file from both sides of the move; nothing about reading the secret differs
/// by where skein is standing. The warden's own home is the half that changes at 4c — its record
/// moves off the volume (`warden/src/lib.rs` `audit_home()`, SKEIN-218) — and that is the warden's
/// decision on the host, never this reader's.
///
/// **skein only reads.** One minter — the warden, which owns the directory — because two would each
/// write a different value and the mismatch would look exactly like an intruder, which is the
/// loudest possible failure for the most boring possible cause. The old fixed default is kept only
/// as a read-side courtesy for upgrade skew: a warden started before the home followed the volume
/// still holds the bytes at `~/.skein/warden/secret`, and moving that file is the warden's job
/// (`warden/src/secret.rs`, `adopt_left_behind`), never this reader's.
fn secret() -> String {
    secret_under(std::env::var_os("HOME"))
}

/// [`secret`] with the host's home handed in rather than read from `$HOME`, so a test can name one
/// without moving `$HOME` under every other test in the process (SKEIN-1868).
fn secret_under(host_home: Option<std::ffi::OsString>) -> String {
    let read = |home: &std::path::Path| {
        std::fs::read_to_string(home.join("secret"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    if let Some(overridden) = std::env::var_os("SKEIN_WARDEN_HOME").filter(|s| !s.is_empty()) {
        return read(std::path::Path::new(&overridden)).unwrap_or_default();
    }
    let host_home = host_home.unwrap_or_else(|| ".".into());
    let volume = std::env::var_os("SKEIN_HOME")
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(&host_home).join(".skein"));
    read(&crate::state::home::warden(&volume)).unwrap_or_else(|| {
        // The skew courtesy: nothing at the derived home yet, so answer a warden that read the
        // old default at ITS start. On a default install the two paths are the same file.
        read(&std::path::PathBuf::from(&host_home).join(".skein/warden")).unwrap_or_default()
    })
}

/// What the observation endpoint reports.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Sighting {
    #[serde(default)]
    pub sandboxes: Vec<String>,
}

/// The address the warden is at when nobody has said.
///
/// **The warden is on the host and skein is not.** `127.0.0.1` from in here is the SANDBOX, so a
/// loopback default was not merely unhelpful, it named the wrong computer — and the failure it
/// produced was "the warden is not running", which sends a reader to start one that was already
/// running. It took a deployment argument while a host-driven skein existed, where the two shared
/// a machine; there is one deployment now (SKEIN-576) and one answer.
///
/// `host.docker.internal` is the alias every sandbox has for its host, and it is the same name the
/// rest of skein already uses to cross that boundary. Measured rather than assumed: from inside the
/// fleet it resolves to `169.254.1.1` and the warden answers there.
const fn default_host() -> &'static str {
    "host.docker.internal"
}

impl Warden {
    /// The warden this skein is configured to ask. `$SKEIN_WARDEN` overrides `host:port`.
    pub fn configured() -> Warden {
        let raw = std::env::var("SKEIN_WARDEN").unwrap_or_default();
        match raw.trim().rsplit_once(':') {
            Some((h, p)) if !h.is_empty() => Warden {
                host: h.to_string(),
                port: p.parse().unwrap_or(DEFAULT_PORT),
                defaulted: false,
            },
            // Unset, empty, or without a `host:port` to read — nobody said, so the default answers
            // and the address is marked as nobody's choice. See [`Warden::defaulted`].
            _ => Warden {
                host: default_host().to_string(),
                port: DEFAULT_PORT,
                defaulted: true,
            },
        }
    }

    pub fn at(host: &str, port: u16) -> Warden {
        Warden {
            host: host.to_string(),
            port,
            defaulted: false,
        }
    }

    /// The host this warden is on, as the sandbox reaches it: also where an SSH tunnel the warden
    /// keeps (or the person opens) listens, since both are on the same Mac (SKEIN-1752).
    pub fn host(&self) -> &str {
        &self.host
    }

    /// What the warden can see.
    ///
    /// **The status code is read.** Every field of [`Sighting`] has a serde default, so a refusal —
    /// `{"error": "…"}` — parses perfectly into a listing of no sandboxes. A
    /// caller would then be told the host is running nothing, which is the same shape as a working
    /// answer and the opposite of the truth. Found by pointing this at a warden that did not
    /// recognise the caller.
    pub fn look(&self) -> Result<Sighting, String> {
        let (code, said) = self.send("GET", "/v1/fleet", "")?;
        if code != 200 {
            return Err(refusal(code, &said));
        }
        serde_json::from_str(&said).map_err(|e| format!("the warden's listing was unreadable: {e}"))
    }

    /// The same question, on a probe's budget rather than a doer's.
    ///
    /// [`REPLY`] is half an hour, because a tunnel waits on a person. Nothing waits on a person
    /// here: this is asked to fill in a line on the health panel, every fifteen seconds, and a
    /// warden that needs longer than a couple of seconds to say what it can see is one the panel
    /// should describe as not answering.
    pub(crate) fn glance(&self) -> Result<Sighting, String> {
        let (code, said) = self.send_within("GET", "/v1/fleet", "", GLANCE)?;
        if code != 200 {
            return Err(refusal(code, &said));
        }
        serde_json::from_str(&said).map_err(|e| format!("the warden's listing was unreadable: {e}"))
    }

    /// Keep an SSH tunnel open to another machine (SKEIN-1752). `argv` is the `ssh` line without
    /// the program, exactly as [`Act::Tunnel`] renders it for a person; the warden checks its
    /// shape and adds `-o BatchMode=yes` (`warden/src/doer.rs::argv_tunnel`).
    pub fn tunnel(&self, sandbox: &str, argv: &[String]) -> Result<String, String> {
        self.doer("tunnel", sandbox, argv)
    }

    /// End the SSH tunnel `argv` describes (SKEIN-1794): the same line [`Warden::tunnel`] sent, so
    /// the warden ends the one `ssh` running it and nothing else (`warden/src/doer.rs::untunnel`).
    pub fn untunnel(&self, sandbox: &str, argv: &[String]) -> Result<String, String> {
        self.doer("untunnel", sandbox, argv)
    }

    /// Tell the warden something worth recording. Best-effort by design: an audit sink that could
    /// fail what it records would be a reason to stop auditing.
    pub fn record(&self, operation: &str, what: &str, detail: &str) -> Result<(), String> {
        let body = serde_json::json!({
            "operation": operation,
            "what": what,
            "detail": detail,
            "reported_by": "skein",
        })
        .to_string();
        let (code, said) = self.send_within("POST", "/v1/audit", &body, AUDIT_REPLY)?;
        match code {
            200 => Ok(()),
            // The code is read here for the same reason `look` reads it: `{"error": …}` is a
            // perfectly well-formed reply, and a caller that ignored the number would report a
            // refusal as a recorded entry.
            other => Err(format!(
                "the warden did not record it ({other}): {said:.200}"
            )),
        }
    }

    /// Ask a tunnel doer. `Ok` with what the warden did when it says it did it, and `Err` with why
    /// not otherwise: a person refused, the warden would not, or nothing answered. The caller does
    /// not tell those apart, because in each the line goes to the person.
    fn doer(&self, verb: &str, sandbox: &str, argv: &[String]) -> Result<String, String> {
        let operation = operation_id(verb, sandbox, argv);
        let body = serde_json::json!({
            "operation": operation,
            "sandbox": sandbox,
            "args": argv,
        })
        .to_string();
        let (code, said) = self.send("POST", &format!("/v1/{verb}"), &body)?;
        let v: serde_json::Value = serde_json::from_str(&said).unwrap_or_default();
        let text = |key: &str| v[key].as_str().unwrap_or_default().to_string();
        match (code, v["ok"].as_bool()) {
            (200, Some(true)) => Ok(text("said")),
            _ => Err(match text("error") {
                e if !e.trim().is_empty() => e,
                _ => format!(
                    "the warden answered {code}: {}",
                    said.chars().take(200).collect::<String>()
                ),
            }),
        }
    }

    /// One request, one reply, connection closed — the only shape the warden speaks (docs/decisions/the-warden-is-a-separate-host-service.md §8.6).
    fn send(&self, method: &str, path: &str, body: &str) -> Result<(u16, String), String> {
        self.send_within(method, path, body, REPLY)
    }

    /// The sentence for a warden that is not there, whatever said so. [`sighting`] reads "is not
    /// answering on" as nobody being on the other end, so every way of learning that ends here.
    fn not_answering(&self, why: impl std::fmt::Display) -> String {
        format!(
            "the host warden is not answering on {}:{} ({why}). It keeps the SSH tunnels to your \
             other machines and records what skein reports — start it with `skein-warden`, \
             somewhere a person can approve what it asks (architecture §6).",
            self.host, self.port
        )
    }

    /// Connect, with a timeout — see [`CONNECT`].
    fn connect(&self) -> std::io::Result<TcpStream> {
        use std::net::ToSocketAddrs;
        let mut last = std::io::Error::other("no address to try");
        for addr in (self.host.as_str(), self.port).to_socket_addrs()? {
            match TcpStream::connect_timeout(&addr, CONNECT) {
                Ok(stream) => return Ok(stream),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// One request, one reply, on this process's own deadline — and **a test process that has not
    /// said which warden to ask is refused rather than sent to whatever is on the host**, the same
    /// rule [`crate::util::fleet_root`] and [`crate::config::skein_home`] already hold for the two
    /// paths (SKEIN-762).
    ///
    /// The guard is here, at the connection, rather than in [`Warden::configured`], because
    /// computing the default address is harmless and printing it is a feature —
    /// [`where_it_asks`] puts it in the message a person reads when the warden is not answering,
    /// and a guard on the address would refuse that as well as this.
    ///
    /// It keys on [`Warden::defaulted`] rather than on `$SKEIN_WARDEN` being set, which is not the
    /// same question: eleven call sites reach a fixture warden through [`Warden::at`] with a port
    /// their own `TcpListener` chose, and asking about the variable would refuse every one of them
    /// for having done the right thing by a different route.
    ///
    /// **What this was costing.** Four lib tests destroy a fixture box, `sandbox::destroy_box`
    /// calls [`reported`], and each of them opened a real TCP connection to whatever warden this
    /// machine can reach — refused 401, so nothing landed, but a round trip per test and an
    /// unbounded wait against a warden that accepted and stalled. It was found by reading a test's
    /// output, which is the part SKEIN-530 is about: the reach was real and no gate could see it.
    fn send_within(
        &self,
        method: &str,
        path: &str,
        body: &str,
        reply: Duration,
    ) -> Result<(u16, String), String> {
        assert!(
            !(self.defaulted && crate::util::in_test()),
            "$SKEIN_WARDEN is unset in a test process (${marker}). Refusing to open a connection \
             to {host}:{port}: that is whatever warden this machine can reach — the owner's, on \
             any machine running one — and a test that asks it something reaches a real service \
             outside its fixture (SKEIN-762). Set $SKEIN_WARDEN to this test's own fake, or to \
             `127.0.0.1:1` where nothing listens if the call is not what is being asserted.",
            marker = crate::util::TEST_MARKER,
            host = self.host,
            port = self.port,
        );
        let mut stream = self.connect().map_err(|e| self.not_answering(e))?;
        stream.set_read_timeout(Some(reply)).ok();
        stream.set_write_timeout(Some(Duration::from_secs(30))).ok();
        // Presented on every request, including the two that only report: after 4c the bind is not
        // the boundary any more, and "it only tells you things" is how an endpoint ends up outside
        // a check. Sent even when it is empty — the warden's refusal then names the file, which is
        // the thing an operator can act on, and a client that stayed silent instead would report
        // the warden as unreachable.
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\n\
             {}: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.host,
            SECRET_HEADER,
            secret(),
            body.len()
        );
        stream
            .write_all(request.as_bytes())
            .map_err(|e| format!("the warden closed the connection: {e}"))?;
        let mut raw = String::new();
        if let Err(e) = stream.read_to_string(&mut raw) {
            // Reset before a single byte: closed on, not answered — see below.
            if raw.is_empty() && e.kind() == std::io::ErrorKind::ConnectionReset {
                return Err(self.not_answering(e));
            }
            return Err(format!("the warden's reply could not be read: {e}"));
        }
        // **Nobody there, said by something in between** (SKEIN-1279). From inside the sandbox the
        // host is reached through the sandbox's own network, and with no warden running that
        // answers in one of two ways rather than refusing the connection: it accepts and closes
        // with nothing said, or its proxy answers a 5xx whose body is its own "connection refused".
        // Both read as "something that is not a warden is on this port", which sent the owner
        // hunting a port conflict when the fix was to start the warden.
        if raw.trim().is_empty() {
            return Err(self.not_answering("the connection closed with no reply"));
        }
        if let Some(said) = refused_on_the_way(&raw) {
            return Err(self.not_answering(said));
        }
        let code: u16 = raw
            .split(' ')
            .nth(1)
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| format!("the warden answered something that is not HTTP: {raw:.120}"))?;
        let said = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        Ok((code, said.to_string()))
    }
}

/// Report something skein did, into a log skein does not own (docs/decisions/the-warden-is-a-separate-host-service.md, R6).
///
/// **After the fact, carrying the outcome.** An entry written before and an entry written after are
/// different claims, and only one of them can be checked: "skein destroyed this box" is settled by
/// the box being gone, while "skein is about to" is settled by nothing. The cost is stated rather
/// than hidden — a crash between the act and this call leaves no line, and the acts reported here
/// are ones whose result is visible elsewhere.
///
/// **It cannot fail what it records.** Nothing is returned, a failure goes to stderr, and the
/// timeouts are the short ones: an audit sink that could stop a box being destroyed would be a
/// reason to stop auditing (`record`'s own note). The line names the warden, because a fleet whose
/// acts are going unrecorded is something an operator wants to find out from the operation rather
/// than from an empty log later.
///
/// Not spawned. A thread per entry would report acts in whatever order the scheduler ran them, and
/// the warden stamps its own arrival time — so the log's order would stop being the order things
/// happened, which is most of what makes it able to settle an argument.
pub fn reported(operation: &str, what: &str, detail: &str) {
    if let Err(e) = Warden::configured().record(operation, what, detail) {
        eprintln!("skein: {what} was not recorded in the host audit log ({e}) — it still happened");
    }
}

/// The operation id for a piece of work — the same every time it is asked for.
///
/// **Derived, not minted**, from the verb, the sandbox and the arguments, so asking twice for the
/// same tunnel names one operation, and the id a person types back at the warden's terminal is the
/// same on every attempt. It is short enough to type, and uses only what the warden's id guard
/// accepts.
pub fn operation_id(verb: &str, sandbox: &str, argv: &[String]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in std::iter::once(verb)
        .chain(std::iter::once(sandbox))
        .chain(argv.iter().map(String::as_str))
        .flat_map(|part| part.bytes().chain(std::iter::once(0x1f)))
    {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{verb}-{}-{hash:016x}", slug(sandbox))
}

fn slug(raw: &str) -> String {
    raw.chars()
        .map(|c| match c.is_ascii_alphanumeric() {
            true => c,
            false => '-',
        })
        .collect()
}

/// An `sbx` line as a person types it, every argument quoted.
pub fn by_hand(argv: &[String]) -> String {
    format!(
        "sbx {}",
        argv.iter()
            .map(|a| sh_quote(a))
            .collect::<Vec<_>>()
            .join(" ")
    )
}

/// A host act: one of the things skein must not — and in the fleet cannot — do itself.
///
/// **Enumerated, not open.** Each is a line a person runs on the host, built once here so that what
/// they are shown and what anything else would run cannot come apart: `sbx create` and `sbx rm -f`
/// for the fleet (a resize is the two together, since `sbx` fixes a sandbox's size at create), and
/// the `ssh` that carries a tunnel to another machine and the `pkill` that ends it. Only the tunnel
/// pair is ever asked of the warden ([`perform`]); the fleet's two are always the person's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Make the fleet sandbox. `argv` and `env` are exactly what `sbx` is given.
    Create {
        sandbox: String,
        argv: Vec<String>,
        env: Vec<(String, String)>,
    },
    /// Destroy it. Also the first half of a resize.
    Destroy { sandbox: String },
    /// Keep an SSH tunnel open from this Mac's loopback to another machine's machine port
    /// (SKEIN-1752, `machine::tunnel`). `argv` is the `ssh` line without the program; `peer` is
    /// what the person calls the other machine, `local_port` where the tunnel listens here.
    Tunnel {
        sandbox: String,
        argv: Vec<String>,
        peer: String,
        local_port: u16,
    },
    /// End that tunnel, once `peer` is forgotten (SKEIN-1794). The mirror of [`Act::Tunnel`] and a
    /// separate doer from it, with the same line. Prompted, it
    /// is a `pkill` of an `ssh` forwarding `local_port` to `machine_port`, because the person's
    /// own `ssh`, run from the tunnel's prompt, is not the warden's to end.
    Untunnel {
        sandbox: String,
        argv: Vec<String>,
        peer: String,
        local_port: u16,
        machine_port: u16,
    },
}

impl Act {
    /// The command, exactly as it must be typed.
    ///
    /// Every argument quoted, for [`by_hand`]'s reason — a line a person pastes has to be right for
    /// the argument that needs quoting, and quoting uniformly is how that stays true when somebody
    /// adds one. The environment is quoted too: this line is run, not only read.
    pub fn command(&self) -> String {
        match self {
            Act::Create { sandbox, argv, env } => {
                let described: String = env
                    .iter()
                    .map(|(k, v)| format!("{k}={} ", sh_quote(v)))
                    .collect();
                // `argv` in full and nothing prepended, which this got wrong: `fleet::create_argv`
                // ALREADY begins `["create", "--name", <sandbox>]`, so adding a verb and a name in
                // front rendered `sbx create skein-fleet create --name skein-fleet …` — a line that
                // fails if typed, in the one place whose entire job is a line a person can type.
                //
                // It survived its own tests because they pass a synthetic argv (`["-m", "26g"]`)
                // with no verb in it. Wiring this to the real caller is what showed it, which is
                // the argument for `Act` carrying what `Warden::create` actually sends rather than
                // a description of it — as this type's own doc says it does.
                let _ = sandbox;
                format!("{described}{}", by_hand(argv))
            }
            Act::Destroy { sandbox } => by_hand(&["rm".to_string(), "-f".into(), sandbox.clone()]),
            Act::Tunnel { argv, .. } => format!(
                "ssh {}",
                argv.iter()
                    .map(|a| sh_quote(a))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            // Every `ssh` whose forward is this one: the person's, run from the tunnel's prompt,
            // and the warden's, `-o BatchMode=yes` in front, alike. A pattern because the person's
            // `ssh` has no pid skein could know. Anchored at the command's first word, so a shell,
            // an editor or a `grep` whose command line merely mentions the forward is not ended
            // with it (SKEIN-1202). The space after the far port keeps :7879 from matching :78790.
            Act::Untunnel {
                local_port,
                machine_port,
                ..
            } => format!(
                "pkill -f {}",
                sh_quote(&format!(
                    "^([^ ]*/)?ssh .*-L 127\\.0\\.0\\.1:{local_port}:127\\.0\\.0\\.1:{machine_port} "
                ))
            ),
        }
    }

    /// What skein wants it for, in terms of what the person is trying to do.
    ///
    /// Not what the command does — they can read that off the line above it. What is stuck without
    /// it, which is the only thing that makes running somebody else's privileged command reasonable.
    pub fn why(&self) -> String {
        match self {
            Act::Create { sandbox, .. } => format!(
                "skein cannot make the sandbox it runs inside: create terminates skein, because \
                 there is no skein until the fleet exists (architecture §5). {sandbox} is where \
                 every box, the cockpit and skein itself live, so this is the first command and \
                 nothing else can happen before it."
            ),
            Act::Destroy { sandbox } => format!(
                "sbx fixes a sandbox's memory, CPUs and disk at create, so a new size for \
                 {sandbox} is a destroy and a recreate, and both are run on the host: the \
                 cockpit's Rebuild refuses from inside the fleet and hands you this line instead. \
                 Every box's checkout lives inside {sandbox} and nowhere else, and nothing has \
                 copied it out — so push or copy out first any box's uncommitted or unpushed work \
                 that matters, because this takes it with the sandbox."
            ),
            Act::Tunnel {
                peer, local_port, ..
            } => format!(
                "{peer} is reached through SSH, and skein in its sandbox has no SSH keys and \
                 should not have any. This line, run in a terminal on this Mac, uses this Mac's \
                 own keys to carry :{local_port} here to {peer}'s machine port on its own \
                 loopback. skein's pinned certificate and pair secret still run inside it, so SSH \
                 is only the road. Leave it running; the page notices when it is up."
            ),
            Act::Untunnel {
                peer, local_port, ..
            } => format!(
                "{peer} is forgotten here, and the ssh that carried :{local_port} on this Mac to \
                 {peer} is still running: skein in its sandbox cannot end a process on this Mac. \
                 This line ends it. If you ran it in a terminal that is still open, Ctrl-C there \
                 does the same."
            ),
        }
    }

    /// What happens if they decline — plainly, because a person who cannot see the cost of "no"
    /// has not been given a choice.
    ///
    /// The one that gets skipped, and the reason `docs/delivery.md` §7 writes "what a failure means"
    /// under every command on the page. Declining is a supported outcome and each of these says
    /// what skein does next, not what breaks.
    pub fn if_declined(&self) -> String {
        match self {
            Act::Create { sandbox, .. } => format!(
                "there is no {sandbox}, so no box starts and the cockpit has nowhere to serve \
                 from — and nothing else is lost, because skein has not done anything yet. \
                 Creating the sandbox is idempotent, so running the line later is the same \
                 operation rather than a second one."
            ),
            Act::Destroy { sandbox } => format!(
                "{sandbox} stays exactly as it is, at the size it already has, with every box and \
                 its checkout still in it, so nothing is lost by saying no — only the resize or \
                 rebuild that asked for it does not happen."
            ),
            Act::Tunnel { peer, .. } => format!(
                "this machine cannot reach {peer}, so it neither pairs with it nor hears from it, \
                 and nothing is sent there. Nothing else changes, and nothing is lost: run the \
                 line whenever you want the two machines to work together."
            ),
            Act::Untunnel {
                peer, local_port, ..
            } => format!(
                "the ssh goes on holding :{local_port} here and an SSH login to {peer} stays open, \
                 until this Mac restarts or the link drops. Nothing crosses it: {peer} is \
                 forgotten, so skein sends it nothing, and the pairing is gone whether or not the \
                 ssh runs. Pairing with {peer} again over the same road uses the same port."
            ),
        }
    }

    /// Ask the warden for this act, when it is one the warden does: `None` for the fleet's two,
    /// which are always the person's.
    fn asked_of(&self, warden: &Warden) -> Option<Result<String, String>> {
        match self {
            Act::Create { .. } | Act::Destroy { .. } => None,
            Act::Tunnel { sandbox, argv, .. } => Some(warden.tunnel(sandbox, argv)),
            Act::Untunnel { sandbox, argv, .. } => Some(warden.untunnel(sandbox, argv)),
        }
    }

    /// The prompt for this act, carrying what the warden said when it was asked and would not.
    pub fn prompt(&self, warden_said: Option<String>) -> Prompt {
        Prompt {
            command: self.command(),
            why: self.why(),
            if_declined: self.if_declined(),
            warden_said,
        }
    }
}

/// A privileged command put to the person, in the voice of `docs/delivery.md` §7.
///
/// **Three parts, and it is not shippable without the third.** The command, why skein wants it, and
/// what happens if they decline. The third is the one that gets skipped: a person who cannot see
/// the cost of "no" has not been given a choice, they have been given an instruction with a
/// decoration. `docs/delivery.md` §7 already writes every entry this way — the command, what a pass
/// looks like, and what a failure *means*, "because half of these fail in a way that looks like
/// something else" — and this reuses that voice rather than inventing a second one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    /// Exactly as it must be typed.
    pub command: String,
    /// What skein wants it for, in terms of what the person is trying to do.
    pub why: String,
    /// What happens if they say no. Declining is a supported outcome, not an error state.
    pub if_declined: String,
    /// What the warden said when it was asked first, where there was a warden to ask. `None` for
    /// an act the warden does not do, or a prompt built directly with [`Act::prompt`].
    pub warden_said: Option<String>,
}

/// What became of a host act: the warden did it, or the person is shown the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Performed {
    /// The warden did it, after a person approved it at the host; this is what it said.
    Warden(String),
    /// Nobody did it, and this is what the person is shown. **Not an error**: the caller carries on
    /// from here, and a declined prompt is an outcome rather than a failure.
    Prompt(Prompt),
}

/// **The rule**: a warden that does this act and says it did does it; otherwise the person is
/// shown the line.
///
/// Only a tunnel and its ending are asked of the warden. Every way of the warden not doing it lands
/// on the prompt alike: no warden, a refusal for a secret it cannot match, a person at its terminal
/// who said no, an `ssh` that could not hold the port. **Selection is detection, not
/// configuration**, and the caller checks the result by looking (`machine::tunnel::up`), never by
/// trusting this answer alone.
pub fn perform(act: &Act) -> Performed {
    perform_through(&Warden::configured(), act)
}

/// The rule, against a named warden. [`perform`] is this against the configured one.
pub fn perform_through(warden: &Warden, act: &Act) -> Performed {
    match act.asked_of(warden) {
        None => Performed::Prompt(act.prompt(None)),
        Some(Ok(said)) => Performed::Warden(said),
        Some(Err(why)) => Performed::Prompt(act.prompt(Some(why))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same work asks under the same id, and different work does not: the id is what a person
    /// types back at the warden's terminal, so it must not change between attempts.
    #[test]
    fn the_same_work_keeps_the_same_operation_id_across_attempts() {
        let argv = vec!["create".to_string(), "--name".into(), "skein-fleet".into()];
        let first = operation_id("create", "skein-fleet", &argv);
        assert_eq!(first, operation_id("create", "skein-fleet", &argv));

        // Different arguments are a different operation — a create at 26g is not the one at 8g.
        let bigger = vec![
            "create".to_string(),
            "--name".into(),
            "skein-fleet".into(),
            "-m".into(),
            "26g".into(),
        ];
        assert_ne!(first, operation_id("create", "skein-fleet", &bigger));
        assert_ne!(first, operation_id("destroy", "skein-fleet", &argv));
        assert_ne!(first, operation_id("create", "other-fleet", &argv));

        // And it survives the warden's id guard: letters, digits, `-` and `_`, at most 128.
        assert!(first.len() <= 128);
        assert!(
            first
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "{first}"
        );
        assert!(
            operation_id("create", "a/b c", &[])
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "a sandbox name the warden would refuse must not produce an id it refuses"
        );
    }

    /// Both crates agree on the port a client asks by default.
    ///
    /// They do not depend on each other, on purpose, so this is the only thing keeping the two
    /// constants in step — and if they drifted the symptom would be a warden that starts on the
    /// port skein is not asking, saying nothing about it.
    #[test]
    fn the_default_port_is_the_one_the_warden_says_skein_looks_at() {
        assert_eq!(DEFAULT_PORT, 7879);
    }

    /// The default address names the machine the warden is on, which is not the one skein is on.
    ///
    /// **What would make this fail**: spelling `default_host` as `127.0.0.1`. From inside the
    /// sandbox that is the SANDBOX, so skein would report "the warden is not running" about a
    /// warden that was running the whole time, and send somebody to start a second one. That was
    /// the live bug (SKEIN-475), and it is what the first assertion holds shut.
    ///
    /// It used to check both deployments, because host-driven skein shared a machine with the
    /// warden and loopback was right there. There is one deployment now (SKEIN-576) — skein is in
    /// the sandbox, the warden is on the host — so there is one crossing and one default, and the
    /// loopback half went with the deployment that made it true.
    #[test]
    fn the_warden_is_looked_for_on_the_host_because_skein_is_not_on_it() {
        let _g = crate::testutil::env_lock();
        std::env::remove_var("SKEIN_WARDEN");

        assert_eq!(
            Warden::configured().host,
            "host.docker.internal",
            "127.0.0.1 from in here is the sandbox, and the warden is not in it"
        );

        // And the override still wins, which is the escape for a fleet whose host is not reachable
        // under that alias — the default names a machine, and naming machines is what breaks.
        std::env::set_var("SKEIN_WARDEN", "10.1.2.3:9999");
        let named = Warden::configured();
        assert_eq!((named.host.as_str(), named.port), ("10.1.2.3", 9999));

        std::env::remove_var("SKEIN_WARDEN");
    }

    /// The secret is read from under the volume, wherever the volume is (docs/decisions/the-warden-is-a-separate-host-service.md, R5).
    ///
    /// The middle rung is the one that was broken: `$SKEIN_HOME` set, `$SKEIN_WARDEN_HOME` not —
    /// the repointed-volume case, where a fixed `~/.skein/warden` sat outside the cover.
    #[test]
    fn the_secret_is_read_from_under_the_volume() {
        let _g = crate::testutil::env_lock();
        let volume = crate::testutil::tempdir();
        // Bound after `volume`, so the pins go back before the directory they name is removed.
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*volume).unset("SKEIN_WARDEN_HOME");
        std::fs::create_dir_all(crate::state::home::warden(&volume)).unwrap();
        std::fs::write(
            crate::state::home::warden_secret(&volume),
            "under-the-cover\n",
        )
        .unwrap();
        assert_eq!(secret(), "under-the-cover");

        // The explicit override wins over the volume — the operator leaving the covered world.
        let outside = crate::testutil::tempdir();
        std::fs::write(outside.join("secret"), "deliberately-elsewhere\n").unwrap();
        env.set("SKEIN_WARDEN_HOME", &*outside);
        assert_eq!(secret(), "deliberately-elsewhere");
        // And empty is unset, the same reading `skein_home()` gives `$SKEIN_HOME`.
        env.set("SKEIN_WARDEN_HOME", "");
        assert_eq!(secret(), "under-the-cover");
    }

    /// While the derived home is empty, a warden still holding the old default's bytes is answered.
    ///
    /// Read-only, deliberately: the warden owns the move (`warden/src/secret.rs`,
    /// `adopt_left_behind`), and this courtesy exists for the window between upgrading skein and
    /// restarting a long-running warden. The moment the derived home has a secret, it wins.
    #[test]
    fn a_warden_still_on_the_old_default_is_answered_until_the_derived_home_fills() {
        let _g = crate::testutil::env_lock();
        let host_home = crate::testutil::tempdir();
        let volume = crate::testutil::tempdir();
        // Bound after both directories, so the pins go back before either is removed. The host's
        // home is handed to `secret_under` rather than pinned in `$HOME`, which would move every
        // `~` of the tests running beside this one that do not take the lock (SKEIN-1868).
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*volume).unset("SKEIN_WARDEN_HOME");
        let secret = || secret_under(Some(host_home.as_os_str().to_owned()));

        std::fs::create_dir_all(host_home.join(".skein/warden")).unwrap();
        std::fs::write(host_home.join(".skein/warden/secret"), "old-pairing\n").unwrap();
        assert_eq!(secret(), "old-pairing", "the skew window was not answered");
        assert!(
            host_home.join(".skein/warden/secret").exists(),
            "the reader moved the file — writing is the warden's alone"
        );

        std::fs::create_dir_all(crate::state::home::warden(&volume)).unwrap();
        std::fs::write(crate::state::home::warden_secret(&volume), "moved-in\n").unwrap();
        assert_eq!(
            secret(),
            "moved-in",
            "the derived home did not win once it had a secret"
        );
    }

    /// A warden that is not there says what to do about it.
    #[test]
    fn an_unreachable_warden_names_itself_and_the_fix() {
        // Port 1 on loopback: nothing listens there, and connecting fails immediately.
        let why = Warden::at("127.0.0.1", 1).look().unwrap_err();
        assert!(why.contains("not answering on 127.0.0.1:1"), "{why}");
        assert!(
            why.contains("skein-warden"),
            "the error has to say how to fix it: {why}"
        );
    }

    /// **A warden that is not running is not "something else on its port"** (SKEIN-1279).
    ///
    /// Live, from inside the sandbox: with no warden on the host the connection is not refused —
    /// it is accepted and closed with nothing said, or the sandbox proxy answers `500` with its own
    /// "connection refused". Both used to reach the health line as [`Unseen::Answered`] and its
    /// port-conflict fix. Each is asserted to come back as the not-answering sentence, which is
    /// what [`sighting`] reads as [`Unseen::Unreachable`] and whose fix is to start the warden.
    ///
    /// What makes this fail: dropping the empty-reply arm in `send_within` (the first assertion
    /// gets "not HTTP"), or dropping `refused_on_the_way` (the second gets the warden's refusal).
    /// The third holds the other side: a warden's own JSON 500 that happens to mention a refused
    /// connection is still the warden answering.
    #[test]
    fn a_warden_that_is_not_running_is_told_apart_from_a_stranger_on_its_port() {
        let silent = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    // Read the request, then close with nothing said — what the sandbox's network
                    // did with no warden behind it.
                    let mut raw = [0u8; 4096];
                    let _ = stream.read(&mut raw);
                    drop(stream);
                }
            });
            port
        };
        let why = Warden::at("127.0.0.1", silent).glance().unwrap_err();
        assert!(why.contains("is not answering on"), "empty reply: {why}");
        assert!(why.contains("skein-warden"), "and says to start it: {why}");

        let proxied = fake_warden(|_| {
            (
                500,
                "proxy: dial tcp 192.168.65.254:7879: connect: connection refused".into(),
            )
        });
        let why = Warden::at("127.0.0.1", proxied).glance().unwrap_err();
        assert!(why.contains("is not answering on"), "proxy refusal: {why}");

        let warden_said = fake_warden(|_| {
            (
                500,
                r#"{"error":"sbx: connection refused by the docker daemon"}"#.into(),
            )
        });
        let why = Warden::at("127.0.0.1", warden_said).glance().unwrap_err();
        assert!(
            !why.contains("is not answering on") && why.contains("refused to say"),
            "a warden's own refusal is the warden answering: {why}"
        );
    }

    /// The hand-run line is the same argv, so a blocked fleet is never a dead end.
    #[test]
    fn the_by_hand_line_is_the_argv_that_would_have_run() {
        let line = by_hand(&["create".into(), "--name".into(), "skein fleet".into()]);
        // Every argument quoted, including the ones that do not need it: a line a person pastes has
        // to be right for the argument that *does*, and quoting uniformly is how that stays true
        // when somebody adds one.
        assert_eq!(line, "sbx 'create' '--name' 'skein fleet'");
    }

    /// A far end whose answers a test chooses, keyed on the path.
    ///
    /// `tests/warden_roundtrip.rs` spins a real warden and is the right tool for the wire. This is
    /// for the states a working warden cannot be configured into: refusing everything because it
    /// cannot read its own secret, or answering yes to a request it should never have been sent.
    fn fake_warden(reply: impl Fn(&str) -> (u16, String) + Send + Sync + 'static) -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut raw = [0u8; 4096];
                let read = stream.read(&mut raw).unwrap_or(0);
                let asked = String::from_utf8_lossy(&raw[..read]).to_string();
                let path = asked.split_whitespace().nth(1).unwrap_or("").to_string();
                let (code, body) = reply(&path);
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {code} Status\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        port
    }

    /// **Shaped like what `fleet::create_argv` actually returns**, verb and all.
    ///
    /// It used to be `["-m", "26g"]` — the tail after `create <sandbox>` — and that fixture is why
    /// `Act::command` shipped prepending a verb of its own: against a synthetic argv with no verb
    /// in it, doubling one looked right. Wired to the real caller it rendered
    /// `sbx create skein-fleet create --name skein-fleet …`, which fails if typed. A fixture that
    /// does not have the shape of the real value tests the fixture.
    fn creating() -> Act {
        Act::Create {
            sandbox: "skein-fleet".into(),
            argv: vec![
                "create".into(),
                "--name".into(),
                "skein-fleet".into(),
                "-m".into(),
                "26g".into(),
            ],
            env: vec![("DOCKER_SANDBOXES_ROOT_SIZE".into(), "200g".into())],
        }
    }

    fn destroying() -> Act {
        Act::Destroy {
            sandbox: "skein-fleet".into(),
        }
    }

    fn tunneling() -> Act {
        Act::Tunnel {
            sandbox: "skein-fleet".into(),
            argv: vec![
                "-N".into(),
                "-L".into(),
                "127.0.0.1:41900:127.0.0.1:7879".into(),
                "--".into(),
                "agent@studio".into(),
            ],
            peer: "studio".into(),
            local_port: 41900,
        }
    }

    /// **The fleet's create and destroy are never asked of the warden; they are the person's line**
    /// (SKEIN-1515). The far end here would answer yes to anything, and records every path it is
    /// sent, so a create or destroy that reached it shows. A tunnel still is asked, and a yes is
    /// taken as the warden's.
    ///
    /// What makes this fail: `Act::asked_of` sending either fleet act anywhere (a path recorded, or
    /// a `Performed::Warden`), the prompt for them claiming a warden was asked, or the tunnel no
    /// longer asked of `/v1/tunnel`.
    #[test]
    fn the_fleets_create_and_destroy_are_shown_to_the_person_and_never_sent_to_the_warden() {
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let port = {
            let asked = std::sync::Arc::clone(&asked);
            fake_warden(move |path| {
                asked.lock().unwrap().push(path.to_string());
                (200, r#"{"ok":true,"said":"done"}"#.to_string())
            })
        };
        let warden = Warden::at("127.0.0.1", port);
        for (act, line) in [
            (creating(), "sbx 'create'"),
            (destroying(), "sbx 'rm' '-f' 'skein-fleet'"),
        ] {
            match perform_through(&warden, &act) {
                Performed::Prompt(prompt) => {
                    assert!(prompt.command.contains(line), "{prompt:?}");
                    assert_eq!(prompt.warden_said, None, "{act:?} says a warden was asked");
                }
                other => panic!("{act:?} was done by the warden: {other:?}"),
            }
        }
        assert!(
            asked.lock().unwrap().is_empty(),
            "a fleet act reached the warden: {:?}",
            asked.lock().unwrap()
        );
        assert_eq!(
            perform_through(&warden, &tunneling()),
            Performed::Warden("done".into())
        );
        assert_eq!(*asked.lock().unwrap(), ["/v1/tunnel"]);
    }

    /// A warden that will not keep the tunnel hands the person the line, with its own words beside
    /// it: a person refused at its terminal, or the `ssh` could not hold the port. What makes this
    /// fail: a refusal read as done, or the warden's sentence dropped from the prompt.
    #[test]
    fn a_warden_that_will_not_keep_the_tunnel_hands_the_person_the_line() {
        let port = fake_warden(|_| {
            (
                409,
                r#"{"ok":false,"error":"nobody approved it at the host"}"#.to_string(),
            )
        });
        match perform_through(&Warden::at("127.0.0.1", port), &tunneling()) {
            Performed::Prompt(prompt) => {
                assert!(prompt.command.starts_with("ssh '-N'"), "{prompt:?}");
                assert!(
                    prompt
                        .warden_said
                        .as_deref()
                        .unwrap_or_default()
                        .contains("nobody approved it"),
                    "the prompt drops what the warden actually said: {:?}",
                    prompt.warden_said
                );
            }
            other => panic!("a refused tunnel was read as kept: {other:?}"),
        }
    }

    /// An unpaired warden prompts, rather than reading as a fleet that can do nothing.
    ///
    /// A warden that cannot read its own secret fails closed and refuses **everything** with a 503
    /// (`warden/src/serve.rs`, `secret.missing()`), including the endpoints that only report —
    /// and skein presents the secret on every request, so a mispaired `$SKEIN_HOME` produces exactly
    /// this. `docs/delivery.md` §7 warns that it "reads as a broken warden rather than as a
    /// disagreement"; here it reads as lines you type yourself, which a person can act on.
    #[test]
    fn an_unpaired_warden_prompts_for_every_act_rather_than_reading_as_a_fleet_that_can_do_nothing()
    {
        let port = fake_warden(|_| {
            (
                503,
                r#"{"error":"this warden has no secret to check against (/home/x/.skein/warden/secret), so it refuses everything"}"#
                    .to_string(),
            )
        });
        let warden = Warden::at("127.0.0.1", port);

        // The state itself: even the read-only endpoint is refused, which is what makes this look
        // like a warden that can do nothing rather than one that will not do something.
        assert!(
            warden.look().is_err(),
            "the fake is not refusing the reporting endpoint, so it is not the unpaired case"
        );

        for act in [creating(), destroying(), tunneling()] {
            match perform_through(&warden, &act) {
                Performed::Prompt(prompt) => assert!(
                    !prompt.command.trim().is_empty(),
                    "{act:?} was prompted without a command to run: {prompt:?}"
                ),
                other => panic!("{act:?} dead-ended against an unpaired warden: {other:?}"),
            }
        }
    }

    /// **The destroy's prompt never says the boxes are already safe** (SKEIN-679, SKEIN-680).
    ///
    /// It used to say `skein resize` "has already copied every box" out before the line was
    /// offered. Resize refuses from inside the fleet now and copies nothing, so a person reading
    /// that would destroy every checkout believing it was on disk elsewhere. What is true is that
    /// nothing has copied them, and copying them out is the person's step. It named `skein save`,
    /// which nothing the person reaches can run (SKEIN-1939), so the step is said in words.
    ///
    /// **What would make this fail:** the prompt claiming a copy again, or dropping the step.
    #[test]
    fn the_destroy_prompt_says_nothing_is_saved_and_names_the_save() {
        let prompt = destroying().prompt(None);
        assert!(
            prompt.why.contains("push or copy out first") && prompt.why.contains("nothing has copied it"),
            "the destroy's prompt does not say the boxes are unsaved, or names no way to save them: \
             {:?}",
            prompt.why
        );
        for said in [&prompt.why, &prompt.if_declined] {
            assert!(
                !said.contains("already copied") && !said.contains("copy stays on disk"),
                "the destroy's prompt says the boxes are already copied out: {said:?}"
            );
        }
    }

    /// One act of every kind there is, and a new kind cannot compile until it is listed here.
    ///
    /// The prompt test below used to walk a list written by hand, and three acts arrived after it
    /// without any of them joining it (SKEIN-452). A list that a new variant does not have to join
    /// says nothing when one is added. So `slot` matches with no wildcard, which stops the build
    /// when a variant is added, and its numbering is checked against what the list holds,
    /// which fails the test when a variant is numbered but never built.
    fn one_act_of_every_kind() -> Vec<Act> {
        let every = vec![
            creating(),
            destroying(),
            Act::Tunnel {
                sandbox: "skein-fleet".into(),
                argv: vec![
                    "-N".into(),
                    "-L".into(),
                    "127.0.0.1:7879:127.0.0.1:7879".into(),
                    "studio".into(),
                ],
                peer: "studio".into(),
                local_port: 7879,
            },
            Act::Untunnel {
                sandbox: "skein-fleet".into(),
                argv: vec![
                    "-N".into(),
                    "-L".into(),
                    "127.0.0.1:7879:127.0.0.1:7879".into(),
                    "studio".into(),
                ],
                peer: "studio".into(),
                local_port: 7879,
                machine_port: 7879,
            },
        ];
        const KINDS: usize = 4;
        let slot = |act: &Act| match act {
            Act::Create { .. } => 0,
            Act::Destroy { .. } => 1,
            Act::Tunnel { .. } => 2,
            Act::Untunnel { .. } => 3,
        };
        let mut built = [false; KINDS];
        for act in &every {
            built[slot(act)] = true;
        }
        assert!(
            built.iter().all(|b| *b),
            "a kind of act is never built here, so its prompt is never read by the test below: \
             {built:?}"
        );
        every
    }

    /// Every prompt carries three things, and the third is the one that gets skipped.
    ///
    /// The command, why skein wants it, and what happens if the person declines. A prompt without
    /// the third is an instruction with a decoration: somebody who cannot see the cost of "no" has
    /// not been given a choice. Asserted over every kind of act there is ([`one_act_of_every_kind`]),
    /// because the way this rots is one act growing a prompt that only says what to type.
    ///
    /// **What would make this fail:** any act's `why` or `if_declined` arm cut to a few words or
    /// to the command itself, or a new kind of act that is never built in [`one_act_of_every_kind`].
    #[test]
    fn every_prompt_says_the_command_why_it_is_wanted_and_what_declining_costs() {
        for act in one_act_of_every_kind() {
            let prompt = act.prompt(None);
            assert!(
                !prompt.command.trim().is_empty(),
                "{act:?} has no command to type: {prompt:?}"
            );
            for (what, said) in [("why", &prompt.why), ("cost of no", &prompt.if_declined)] {
                assert!(
                    said.len() > 40 && said != &prompt.command,
                    "{act:?} says nothing under {what}: {said:?}"
                );
            }
        }

        // The environment is part of the command, not a footnote: a create at 200 GB and the same
        // create at sbx's default 20 GB are different operations, and the line has to be the one
        // that produces the fleet skein was configured for.
        assert_eq!(
            creating().command(),
            "DOCKER_SANDBOXES_ROOT_SIZE='200g' sbx 'create' '--name' 'skein-fleet' '-m' '26g'",
            "the line offered is not `sbx` plus the create argv, with nothing added in front"
        );
    }
}

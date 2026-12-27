//! The endpoints — the two reporters and the tunnel doer — and where the warden listens.
//!
//! # Where it listens, and why that is the answer
//!
//! **Loopback, and the host's own address on each sandbox bridge (Docker's or Incus's). Never
//! `0.0.0.0`** — the owner
//! decided that, and R5 of docs/decisions/the-warden-is-a-separate-host-service.md records it. docs/decisions/the-warden-is-a-separate-host-service.md left the address open and docs/decisions/five-nouns-replace-the-primitives.md says only that `http`
//! reaches "GitHub, and the warden", so the reason lives here with the code.
//!
//! ## What was measured, and what it corrects
//!
//! The note this replaces asserted that a loopback listener "answers host processes and nothing
//! inside the sandbox", because a box reaches the host through the gateway address rather than
//! through `127.0.0.1`. **That is true on a Linux host and false on Docker Desktop**, and the
//! whole of docs/decisions/the-warden-is-a-separate-host-service.md was built on it. From inside the fleet sandbox, against a warden bound to
//! `Ipv4Addr::LOCALHOST` on a macOS host, `host.docker.internal` resolves to `169.254.1.1` and
//! port 7879 answers — with this crate's own 401, so it is this process and not something else
//! on the port. Docker Desktop proxies the gateway address from the host side, so the connection
//! arrives at the host's loopback and the barrier the sentence described was never there.
//!
//! The rule that catches this is the repo's: derive, do not assert. A sentence about what a
//! kernel does reproduces or it drifts, and this one had drifted across two documents and a
//! health check before anybody opened a socket.
//!
//! ## So why widen at all
//!
//! Because the claim is right where it was always right. On a **Linux** host the gateway is a real
//! bridge address and a loopback listener genuinely does answer nothing inside the sandbox — so
//! skein would have no path to the warden at all there. Binding the bridge is what
//! gives that host what Docker Desktop hands this one for free, and [`bridge_addresses`] finds
//! nothing on a host that has no bridge, which is why the same code is right on both.
//!
//! ## Why not `0.0.0.0`
//!
//! It is one line and it works everywhere, and it puts port 7879 on whatever network the laptop is
//! attached to, with the shared secret as the only thing between a café and the tunnel doer. The
//! bridge is reachable from the sandbox and from nowhere else. docs/decisions/the-cockpit-port-is-never-free.md's exposure — "reach to the
//! warden over the gateway, indistinguishable from skein by address or uid" — is the one this
//! deliberately accepts, and step 4a's shared secret is what pays for it: [`crate::secret`] is
//! checked before anything is routed, so reaching the port and being skein are different things.
//!
//! # What is here
//!
//! **Two reporters and one doer** (docs/decisions/the-warden-is-a-separate-host-service.md, SKEIN-1515). `GET /v1/fleet` lists the host's sandboxes,
//! `POST /v1/audit` records what skein reports, and `POST /v1/tunnel` and `POST /v1/untunnel` keep
//! and end an SSH tunnel to another of the person's machines, each only after a person at the
//! host approves it (docs/decisions/the-warden-is-a-separate-host-service.md). The `sbx` doers (create, destroy, publish, unpublish) are gone, and so
//! are the outcome store and the doorway in front of them: each of those acts is one command skein
//! shows the person.
//!
//! **Who is asking is answered twice, and the two answers are different questions.** A tunnel is
//! kept because a human at the host confirmed it (docs/decisions/the-warden-is-a-separate-host-service.md), and that is not a header. What a header
//! answers is whether the caller is skein at all: [`crate::secret`] is checked before anything is
//! routed, so the reporting endpoints are not readable by whoever can open the port.

use crate::audit::Log;
use crate::doer::{self, Approver, Verb};
use crate::wire::{read_request, Request, Response};
use serde::Deserialize;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

pub struct Warden {
    pub log: Log,
    pub approver: Box<dyn Approver>,
    /// What tells skein from anybody else who can open the port (docs/decisions/the-warden-is-a-separate-host-service.md, R5).
    pub secret: crate::secret::Secret,
}

/// What a tunnel doer is asked for, on the wire.
///
/// **`deny_unknown_fields` is the load-bearing attribute.** docs/decisions/the-warden-is-a-separate-host-service.md's rule is that approval is a fact
/// the approving side writes, never a field the requester supplies — and serde's default is to
/// *ignore* what it does not recognise, which would make `{"approved": true}` a field that is
/// silently dropped rather than one that does not exist. There is no field for display text
/// either, so the warden cannot be handed a description that disagrees with what it will run.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    operation: String,
    sandbox: String,
    #[serde(default)]
    args: Vec<String>,
}

/// What the audit sink is told, on the wire.
#[derive(Debug, Deserialize)]
struct Told {
    #[serde(default)]
    operation: String,
    what: String,
    #[serde(default)]
    detail: String,
    /// Who is claiming this. Recorded as a claim — this endpoint cannot check one. Since R5 of docs/decisions/the-warden-is-a-separate-host-service.md the
    /// caller held the shared secret, so it says "whoever holds skein's secret says this is skein".
    reported_by: String,
}

impl Warden {
    /// Serve until the listeners are dropped. One thread per listener, one thread per connection,
    /// one request per connection: a handful of requests a day needs no async runtime.
    pub fn serve(self: Arc<Self>, mut listeners: Vec<TcpListener>) {
        // The last one is served on this thread so `serve` still blocks for as long as the warden
        // is up.
        let Some(here) = listeners.pop() else { return };
        for listener in listeners {
            let warden = Arc::clone(&self);
            std::thread::spawn(move || warden.accept_on(listener));
        }
        self.accept_on(here);
    }

    fn accept_on(self: Arc<Self>, listener: TcpListener) {
        for stream in listener.incoming().flatten() {
            let warden = Arc::clone(&self);
            std::thread::spawn(move || warden.answer_one(stream));
        }
    }

    fn answer_one(&self, mut stream: TcpStream) {
        let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
        let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
        let reply = match read_request(&mut stream) {
            Ok(request) => self.route(&request),
            Err(refusal) => refusal,
        };
        let _ = reply.write_to(&mut stream);
    }

    /// Every endpoint.
    pub fn route(&self, request: &Request) -> Response {
        // **Before the path is even looked at**, so an endpoint added later is guarded on the day
        // it is added.
        if self.secret.missing() {
            return Response::fault(
                503,
                &format!(
                    "this warden has no secret to check against ({}), so it refuses everything — \
                     it mints one at start when that path is writable",
                    self.secret.where_().display()
                ),
            );
        }
        if !self.secret.matches(&request.secret) {
            return Response::fault(
                401,
                &format!(
                    "this warden does not know who is asking — skein presents the secret from \
                     under the mount cover, and nothing else can read it (architecture §6). \
                     This warden reads {}; skein reads `$SKEIN_HOME/warden/secret`, or \
                     `$SKEIN_WARDEN_HOME/secret` where that is set. Where those are not one file, \
                     start the warden again with skein's `$SKEIN_HOME`",
                    self.secret.where_().display()
                ),
            );
        }
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/v1/fleet") => self.fleet(),
            ("POST", "/v1/audit") => self.audit(request),
            ("POST", "/v1/tunnel") => self.doer(request, Verb::Tunnel),
            ("POST", "/v1/untunnel") => self.doer(request, Verb::Untunnel),
            (_, "/v1/fleet") | (_, "/v1/audit") | (_, "/v1/tunnel") | (_, "/v1/untunnel") => {
                Response::fault(405, "that endpoint does not take this method")
            }
            _ => Response::fault(
                404,
                "this warden serves /v1/fleet, /v1/audit, /v1/tunnel and /v1/untunnel. It does not \
                 create, destroy or publish anything: skein shows you the `sbx` line for those",
            ),
        }
    }

    /// Fleet observation: the sandboxes the host's sandbox CLI lists (`sbx ls` or `incus list`).
    fn fleet(&self) -> Response {
        match crate::sightings::look() {
            Ok(seen) => Response::json(
                200,
                serde_json::json!({ "sandboxes": seen.sandboxes }).to_string(),
            ),
            Err(why) => Response::json(
                500,
                serde_json::json!({
                    "error": format!(
                        "the sandboxes could not be listed: {why}. {}",
                        crate::sightings::ask_by_hand()
                    ),
                })
                .to_string(),
            ),
        }
    }

    fn audit(&self, request: &Request) -> Response {
        let told: Told = match serde_json::from_slice(&request.body) {
            Ok(told) => told,
            Err(e) => return Response::fault(400, &format!("that is not an audit entry: {e}")),
        };
        let entry = crate::audit::Entry {
            // Stamped here. A reporter that supplies its own time supplies the order of the log.
            at: chrono::Utc::now().to_rfc3339(),
            operation: told.operation,
            what: told.what,
            detail: told.detail,
            reported_by: claimed_by(&told.reported_by),
        };
        match self.log.append(&entry) {
            Ok(()) => Response::json(200, r#"{"recorded":true}"#),
            Err(why) => Response::fault(500, &format!("it could not be recorded: {why}")),
        }
    }

    /// A tunnel, kept or ended, once a person at the host approves it.
    ///
    /// The answer is `ok: true` with what was done, or `ok: false` with why not, whether a person
    /// refused, the line was malformed, or `ssh` could not hold the port. skein does not tell those
    /// apart: in each the tunnel is not kept by the warden, and the person is shown the line.
    fn doer(&self, request: &Request, which: Verb) -> Response {
        let asked: Asked = match serde_json::from_slice(&request.body) {
            Ok(asked) => asked,
            Err(e) => {
                // Named, because the field somebody is most likely to send is the one whose absence
                // is the whole design.
                let said = e.to_string();
                let why = match said.contains("approved") || said.contains("approve") {
                    true => format!(
                        "this warden has no `approved` field, and adding one to the request would \
                         not create it: approval is a fact the approving side writes, confirmed \
                         by a human at the host (architecture §6). {said}"
                    ),
                    false => format!("that is not an operation: {said}"),
                };
                return Response::fault(400, &why);
            }
        };
        // Before the audit entry, because that entry names the operation id: a log line written
        // from an unvetted request is a log line the requester composed.
        let op = match vetted(asked, which) {
            Ok(op) => op,
            Err(why) => return Response::fault(400, &why),
        };
        // **Every audit line is kept, and none of them decides whether the work goes on**
        // (SKEIN-554): a line that cannot be written leaves in the reply as `unrecorded`.
        let mut unrecorded = Unrecorded::default();
        unrecorded.note(self.log.record(&op.operation, "asked", which.name()));
        let done = match which {
            Verb::Tunnel => doer::tunnel(self.approver.as_ref(), &op),
            Verb::Untunnel => doer::untunnel(self.approver.as_ref(), &op),
        };
        match done {
            Ok(said) => {
                unrecorded.note(self.log.record(&op.operation, "settled", &said));
                unrecorded.onto(Response::json(
                    200,
                    serde_json::json!({ "ok": true, "said": said }).to_string(),
                ))
            }
            Err(why) => {
                unrecorded.note(self.log.record(&op.operation, "refused", &why));
                unrecorded.onto(Response::json(
                    409,
                    serde_json::json!({ "ok": false, "error": why }).to_string(),
                ))
            }
        }
    }
}

/// The audit lines one operation could not write, carried out in its reply.
///
/// **A reply rather than stderr, because the warden's stderr is not where anybody is looking** when
/// it matters. A person who approved a destroy is reading skein, and the one log that exists
/// because skein cannot audit itself (docs/decisions/the-volume-is-the-only-thing-that-persists.md) going quietly missing is the failure the audit sink is
/// meant to make impossible. `Log::append` already writes the path into every error it returns
/// (`open <path>: <why>`), so each entry here says where the record should have been and why it
/// is not.
///
/// It is added to whichever body the operation answers with, because a missing `asked` line is as
/// missing on a refusal as a missing `settled` line is on a run.
/// When nothing failed the field is absent, so its presence is the signal.
#[derive(Default)]
struct Unrecorded(Vec<String>);

impl Unrecorded {
    fn note(&mut self, written: Result<(), String>) {
        if let Err(why) = written {
            self.0.push(why);
        }
    }

    fn onto(self, mut reply: Response) -> Response {
        if self.0.is_empty() {
            return reply;
        }
        let mut body = match serde_json::from_str::<serde_json::Value>(&reply.body) {
            Ok(serde_json::Value::Object(body)) => body,
            // Every body this module builds is an object, so this is not reached today. It is
            // written so that a body which ever stops being one still carries the failure rather
            // than dropping it — which is the whole point of the type.
            _ => {
                let mut wrapped = serde_json::Map::new();
                wrapped.insert(
                    "error".into(),
                    serde_json::Value::String(reply.body.clone()),
                );
                wrapped
            }
        };
        body.insert("unrecorded".into(), serde_json::json!(self.0));
        reply.body = serde_json::Value::Object(body).to_string();
        reply
    }
}

/// Who a reporter is recorded as — which is never the warden itself.
///
/// `Entry::reported_by` carries two kinds of line: the warden's own account, written by
/// `audit::Log::record`, and a claim by whoever called `/v1/audit`. The field is the only thing
/// telling them apart, and it was taken verbatim from the request — so skein could file an entry
/// that read exactly like the warden's own, in the one log that exists because **skein cannot audit
/// itself** (docs/decisions/the-volume-is-the-only-thing-that-persists.md). A claim to be the warden is kept rather than dropped: the attempt is worth more in
/// the record than out of it, and `claimed:` is the prefix that says which it was.
///
/// It is rewritten rather than refused because this endpoint's job is to accept what it is told.
/// Refusing would let a reporter choose between
/// being recorded honestly and not being recorded at all.
///
/// **The match folds ASCII case, and the claim is kept as it was spelled.** The log is evidence a
/// person reads in a disagreement, so `Warden` sitting in a column of `warden`s is the forgery
/// again for every reader who is skimming and for every `grep -i` — an exact comparison is the
/// right check for a machine and the wrong one for the audience this log has. Folding it does not
/// cost the record anything, because what gets stored is the reporter's own spelling behind the
/// prefix (`claimed:Warden`), not the constant: marking a claim must not quietly edit it.
///
/// It is ASCII case and nothing more. A Unicode lookalike — `wardеn` with a Cyrillic `е` — is
/// stored verbatim and reads as the warden to a person, and no comparison here would settle that;
/// the claim this function makes is the narrow one it can keep.
fn claimed_by(reported_by: &str) -> String {
    let claim = reported_by.trim();
    match claim.eq_ignore_ascii_case(crate::audit::THE_WARDEN) {
        true => format!("claimed:{claim}"),
        false => reported_by.to_string(),
    }
}

/// How many arguments a request may carry, and how long one may be: a bound on what can be put
/// in front of a person. `doer::argv_tunnel` fixes the shape at thirteen; this refuses anything
/// absurd before it is parsed, rendered or logged.
const MOST_ARGS: usize = 128;
const LONGEST_VALUE: usize = 4096;

/// What a person can be shown without the terminal lying about it.
///
/// Printable ASCII and nothing else. The prompt is written to a terminal, and outside this range
/// live every way a string can render as something other than itself: `\n` and `\r` repaint the
/// lines above, `\x1b[` drives the cursor anywhere on the screen, `\x08` deletes what was already
/// drawn, and beyond ASCII the bidirectional overrides reorder a line without changing a byte of it.
///
/// A whitelist rather than a list of the dangerous ones, for `skein::util::valid_name`'s reason: a
/// deny-list has to anticipate every escape of every terminal it is ever read on, and there is no
/// version of this that is worth getting nearly right. A refusal is a detour rather than a dead
/// end: skein shows the person the same line to run by hand (`skein::machine::tunnel`).
fn readable(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii() && !c.is_ascii_control())
}

/// An operation id, or why it is not one. It is the string a person types to approve, so one
/// carrying control characters or a newline could make an approval say something other than what
/// will run.
pub fn checked_id(id: &str) -> Result<&str, String> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    match ok {
        true => Ok(id),
        false => Err(format!(
            "{id:?} is not an operation id — letters, digits, `-` and `_`, up to 128 of them"
        )),
    }
}

/// The request, or why it is not one — checked once, at the wire. **Nothing can reach the
/// approval text that the approval text cannot show** (docs/decisions/the-approving-side-keeps-the-bytes.md).
fn vetted(asked: Asked, which: Verb) -> Result<doer::Request, String> {
    checked_id(&asked.operation)?;
    // `skein::util::valid_name`'s class, written out again because the warden deliberately cannot
    // import it (see this crate's manifest).
    let name = &asked.sandbox;
    let named = !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('-')
        && !name.contains("..")
        && !name.chars().all(|c| c == '.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !named {
        return Err(format!(
            "{name:?} is not a sandbox name — letters, digits, `.`, `_` and `-`, up to 128 of them, \
             and not beginning with `-`"
        ));
    }
    if asked.args.len() > MOST_ARGS {
        return Err(format!(
            "the {} for {name} carries {} arguments, and more than {MOST_ARGS} is more than an \
             approval can put in front of a person",
            which.name(),
            asked.args.len()
        ));
    }
    for arg in &asked.args {
        if arg.len() > LONGEST_VALUE || !readable(arg) {
            return Err(format!(
                "an argument of the {} for {name} cannot be shown as what it is, so it cannot be \
                 approved: {arg:?}",
                which.name()
            ));
        }
    }
    Ok(doer::Request {
        operation: asked.operation,
        sandbox: asked.sandbox,
        args: asked.args,
    })
}

/// How long a connection may take to send its one request.
const READ_TIMEOUT: Duration = Duration::from_secs(15);

/// The port skein's client asks when `$SKEIN_WARDEN` says nothing.
///
/// Here as well as in `warden_client` because the two crates deliberately do not depend on each
/// other (`tools/module-check.py` asserts it) — they agree by a constant each, and by
/// tests/warden_roundtrip.rs, which reads what this one says of it.
pub const WHERE_SKEIN_LOOKS: u16 = 7879;

/// Whether an interface is a bridge a sandbox reaches the host on, by name: Docker's `docker0` and
/// the `br-<id>` of a user-defined network, and Incus's `incusbr<n>`, the bridge `incus admin init`
/// makes, which a fleet in an Incus container (a Linux host with no hypervisor) reaches the host on.
///
/// A name test rather than a subnet test on purpose. `172.16.0.0/12` is a private range Docker
/// happens to allocate from and a corporate VPN may hand out too, so a subnet rule would widen the
/// bind onto somebody's office network the day their VPN changed — which is the exact outcome
/// this whole derivation exists to avoid.
fn is_sandbox_bridge(iface: &str) -> bool {
    iface == "docker0" || iface.starts_with("br-") || iface.starts_with("incusbr")
}

/// The host's own addresses on its sandbox bridges ([`is_sandbox_bridge`]) — the interface a
/// sandbox reaches it on, and nothing else.
///
/// Derived from two kernel tables rather than from a convention. `/proc/net/route` says which
/// subnets belong to a bridge; `/proc/net/fib_trie` says which addresses are the host's own. The
/// answer is the intersection. The obvious shortcut — "the bridge's address is the `.1` of its
/// subnet" — is true of every Docker install anybody has seen and is still a guess, and a guess
/// here binds a port on an address the host may not own or, worse, misses the one it does.
///
/// **Empty is a correct answer, not a failure.** On macOS and Windows the bridge lives inside
/// Docker's own Linux VM, there is no `/proc` on the host at all, and the loopback bind below is
/// already reachable from a sandbox — measured, see the module note. So the widening is Linux's
/// and nothing else's, and a host that has no bridge listens on loopback exactly as before.
pub fn bridge_addresses() -> Vec<Ipv4Addr> {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    bridges_in(&read("/proc/net/route"), &read("/proc/net/fib_trie"))
}

/// [`bridge_addresses`] against the text of the two tables, so the derivation can be tested against
/// a host that is not this one.
fn bridges_in(route: &str, fib_trie: &str) -> Vec<Ipv4Addr> {
    // `/proc/net/route` prints a `__be32` with `%08X`, so on a little-endian host the hex is
    // byte-reversed and on a big-endian host it is not. `from_be` is exactly that difference and is
    // right on both — a `swap_bytes` would be right on one.
    let word = |hex: &str| u32::from_str_radix(hex, 16).ok().map(u32::from_be);
    let mut nets: Vec<(u32, u32)> = Vec::new();
    for line in route.lines().skip(1) {
        let mut field = line.split_whitespace();
        let (Some(iface), Some(dest), _, _, _, _, _, Some(mask)) = (
            field.next(),
            field.next(),
            field.next(),
            field.next(),
            field.next(),
            field.next(),
            field.next(),
            field.next(),
        ) else {
            continue;
        };
        if let (true, Some(dest), Some(mask)) = (is_sandbox_bridge(iface), word(dest), word(mask)) {
            nets.push((dest, mask));
        }
    }

    // A `/32 host LOCAL` in the trie is an address this machine answers to; the line before it is
    // the address itself. Every other entry is a route to somewhere, and binding one would fail.
    let mut found: Vec<Ipv4Addr> = Vec::new();
    let mut previous = "";
    for line in fib_trie.lines() {
        let trimmed = line.trim();
        if trimmed == "/32 host LOCAL" {
            if let Some(addr) = previous
                .trim()
                .strip_prefix("|-- ")
                .and_then(|a| a.parse::<Ipv4Addr>().ok())
            {
                let bits = u32::from(addr);
                if nets.iter().any(|(net, mask)| bits & mask == *net) && !found.contains(&addr) {
                    found.push(addr);
                }
            }
        }
        previous = line;
    }
    found.sort();
    found
}

/// The startup line when [`bind`] fails (SKEIN-752). The usual cause is the port being taken, and
/// a warden already on it is the one case where nothing needs doing; otherwise another port is the
/// step, and this warden's start line then says what skein needs to find it. skein's own VM takes the
/// same port of this computer while other machines are let in (`krunboot/src/letin.rs`), and moving
/// this one is the step there too, as the machines paired with it know that port.
pub fn could_not_listen(port: u16, wanted: &str, why: &str) -> String {
    format!(
        "could not listen on port {port} at {wanted}: {why}. If another skein-warden already holds \
         it, that one is serving and this one is not needed. skein's own VM holds it while \
         \"Let my other machines reach this skein\" is on, in Settings, Other machines. There, and \
         for any other program, start this one with SKEIN_WARDEN_PORT set to a free port, and its \
         start line says what skein needs to find it"
    )
}

/// Where the warden listens: loopback, and the host's own address on each sandbox bridge
/// (Docker's or Incus's). Never `0.0.0.0` — see the module note for the decision and who made it.
///
/// Port 0 gives an ephemeral one, which is how the tests get an address without racing for a fixed
/// number — and is worth having in production too, for a second warden on a machine that already
/// has one.
///
/// A bridge address that is found and cannot be bound is an error rather than a warning. The whole
/// point of the widening is that skein inside the fleet can reach this process, and a warden that
/// started "successfully" on loopback alone would be unreachable from the only client it has —
/// which is the failure this replaces, arriving quietly instead of at startup.
///
/// **One port on every address** (SKEIN-1854). Loopback is bound first and every bridge is bound
/// to the port loopback *got*, not the port asked for: asked for 0, each address would otherwise
/// draw its own ephemeral port, and the start line's pairing hint, which names the loopback port,
/// would be wrong for a box that reaches the warden over a bridge.
pub fn bind(port: u16) -> std::io::Result<Vec<TcpListener>> {
    bind_on(port, &bridge_addresses())
}

/// [`bind`] against a given list of further addresses, so a test on a host with no Docker bridge
/// can still hand it a second address (`127.0.0.2`) and see the port carried across.
fn bind_on(port: u16, also: &[Ipv4Addr]) -> std::io::Result<Vec<TcpListener>> {
    let loopback = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
    let port = loopback.local_addr()?.port();
    let mut listeners = vec![loopback];
    for address in also {
        listeners.push(TcpListener::bind(SocketAddr::from((*address, port)))?);
    }
    Ok(listeners)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doer::Unattended;
    use std::io::{Read, Write};

    fn scratch(what: &str) -> crate::Scratch {
        crate::Scratch::fresh(&format!("skein-warden-serve-{what}"))
    }

    fn warden(dir: &std::path::Path) -> Arc<Warden> {
        Arc::new(Warden {
            log: Log::new(dir.join("warden.jsonl")),
            approver: Box::new(Unattended),
            secret: crate::secret::Secret::kept_in(dir),
        })
    }

    /// The secret this warden minted, so a test can present it. Read from disk rather than kept in
    /// a variable, because reading it is what skein does.
    fn held_by(dir: &std::path::Path) -> String {
        std::fs::read_to_string(dir.join("secret")).unwrap_or_default()
    }

    fn ask(warden: &Warden, method: &str, path: &str, body: &str) -> Response {
        asked_with(
            warden,
            method,
            path,
            body,
            &held_by(warden.secret.where_().parent().unwrap()),
        )
    }

    fn asked_with(warden: &Warden, method: &str, path: &str, body: &str, secret: &str) -> Response {
        warden.route(&Request {
            method: method.into(),
            path: path.into(),
            body: body.as_bytes().to_vec(),
            secret: secret.into(),
        })
    }

    /// An approver that records what it was shown and always says no: these tests are about what
    /// reaches the prompt, not about a tunnel being kept.
    struct Watching(std::sync::Mutex<Vec<String>>);
    impl Approver for Watching {
        fn approve(&self, _: &doer::Request, what: &str) -> Result<(), String> {
            self.0.lock().unwrap().push(what.to_string());
            Err("not today".into())
        }
    }

    fn watched(dir: &std::path::Path, seen: &Arc<Watching>) -> Warden {
        struct Shared(Arc<Watching>);
        impl Approver for Shared {
            fn approve(&self, r: &doer::Request, what: &str) -> Result<(), String> {
                self.0.approve(r, what)
            }
        }
        Warden {
            log: Log::new(dir.join("warden.jsonl")),
            approver: Box::new(Shared(Arc::clone(seen))),
            secret: crate::secret::Secret::kept_in(dir),
        }
    }

    /// The thirteen arguments of a tunnel line skein really sends, with `last` as the destination.
    fn tunnel_args(last: &str) -> Vec<String> {
        [
            "-N",
            "-L",
            "127.0.0.1:41950:127.0.0.1:7879",
            "-p",
            "22",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "--",
        ]
        .iter()
        .map(|a| a.to_string())
        .chain(std::iter::once(last.to_string()))
        .collect()
    }

    /// Every endpoint, including the two that only report, refuses a caller it cannot recognise.
    ///
    /// The narrow bind is the boundary today; this is what survives it widening at 4c, when skein is
    /// inside the sandbox and reaches the warden by the same address a box would. The reporting
    /// endpoints are in the test on purpose: "it only tells you things" is how an endpoint ends up
    /// outside a check, and what `/v1/fleet` tells you is what this host is running.
    ///
    /// **The list below is every route [`Warden::route`] matches, and that is the assertion**: an
    /// endpoint no assertion reaches is one whose guard nothing shows (SKEIN-607).
    #[test]
    fn a_caller_it_cannot_recognise_gets_nothing_at_all() {
        let dir = scratch("unknown");
        let warden = warden(&dir);
        let known = held_by(warden.secret.where_().parent().unwrap());
        for (method, path, body) in [
            ("GET", "/v1/fleet", ""),
            ("POST", "/v1/audit", r#"{"what":"x","reported_by":"skein"}"#),
            ("POST", "/v1/tunnel", r#"{"operation":"o","sandbox":"s"}"#),
            ("POST", "/v1/untunnel", r#"{"operation":"o","sandbox":"s"}"#),
            // Not an endpoint at all: it must answer 401 rather than 404, or the refusal maps the
            // surface for whoever is guessing.
            ("GET", "/v1/anything", ""),
        ] {
            for offered in ["", "not-the-secret", &format!("{known}x")] {
                let said = asked_with(&warden, method, path, body, offered);
                assert_eq!(
                    said.code, 401,
                    "{method} {path} answered {} to a caller holding {offered:?}",
                    said.code
                );
            }
        }
    }

    /// A warden that cannot read its own copy refuses everything, and says which failure it is.
    #[test]
    fn a_warden_with_no_secret_refuses_everyone_rather_than_letting_everyone_through() {
        let dir = scratch("blind");
        std::fs::create_dir_all(&dir).unwrap();
        // A home that cannot hold a file: `kept_in` can neither read nor mint.
        let blind = dir.join("wall");
        std::fs::write(&blind, "not a directory").unwrap();
        let warden = Warden {
            log: Log::new(dir.join("warden.jsonl")),
            approver: Box::new(Unattended),
            secret: crate::secret::Secret::kept_in(&blind.join("home")),
        };
        assert!(warden.secret.missing());
        let said = asked_with(&warden, "GET", "/v1/fleet", "", "");
        assert_eq!(said.code, 503, "{}", said.body);
        assert!(
            said.body.contains("no secret to check against"),
            "the operator is told the caller was wrong, when the truth is that this warden cannot \
             check: {}",
            said.body
        );
    }

    /// The observation endpoint, over a real socket, from a running warden.
    ///
    /// **Asked of the warden, not read off the source**, which is what the item requires: the list
    /// comes back over HTTP from a process that has already been built.
    /// Two tables from a Linux host with two Docker networks and an office LAN.
    ///
    /// The default route is in it deliberately: `0.0.0.0/0` with mask `0.0.0.0` matches EVERY
    /// address, so if the bridge-name filter were ever dropped this fixture hands back the
    /// machine's LAN address and its loopback rather than quietly still passing.
    const HOST_WITH_TWO_BRIDGES: (&str, &str) = (
        "\
Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
eth0\t00000000\t0101A8C0\t0003\t0\t0\t0\t00000000\t0\t0\t0
eth0\t0001A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0
docker0\t000011AC\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0
br-1a2b3c4d5e6f\t000012AC\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0
",
        "\
Main:
  +-- 0.0.0.0/0 3 0 5
     |-- 127.0.0.0
        /8 host LOCAL
     |-- 127.0.0.1
        /32 host LOCAL
     |-- 172.17.0.0
        /16 link UNICAST
     |-- 172.17.0.1
        /32 host LOCAL
     |-- 172.18.0.0
        /16 link UNICAST
     |-- 172.18.0.1
        /32 host LOCAL
     |-- 192.168.1.0
        /24 link UNICAST
     |-- 192.168.1.55
        /32 host LOCAL
",
    );

    /// The bind widens onto the bridge a sandbox reaches the host on, and onto nothing else.
    ///
    /// **What would make this fail**, which is the point of having it: dropping the `docker0`/`br-`
    /// name test hands back `192.168.1.55` — the address on whatever network the laptop is attached
    /// to, which is the outcome the owner ruled out when he chose the bridge over `0.0.0.0`.
    /// Dropping the `/32 host LOCAL` test hands back `172.17.0.0`, an address the host does not own
    /// and cannot bind, so the warden would refuse to start on a machine that was working.
    #[test]
    fn the_bind_widens_onto_the_docker_bridge_and_not_onto_the_office_network() {
        let (route, fib_trie) = HOST_WITH_TWO_BRIDGES;
        assert_eq!(
            bridges_in(route, fib_trie),
            vec![Ipv4Addr::new(172, 17, 0, 1), Ipv4Addr::new(172, 18, 0, 1),],
        );
    }

    /// **An Incus host's bridge is one the fleet reaches it on**, as Docker's are: the fleet there is
    /// a system container on `incusbr0`. What would make it fail: the name test not admitting
    /// `incusbr`, so the warden listens on loopback alone and the container cannot reach it.
    #[test]
    fn the_bind_widens_onto_an_incus_bridge_too() {
        let route = "\
Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
enp0s6\t00000000\t0100000A\t0003\t0\t0\t0\t00000000\t0\t0\t0
incusbr0\t0072730A\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0
";
        let fib_trie = "\
Main:
  +-- 0.0.0.0/0 3 0 5
     |-- 10.0.0.0
        /24 link UNICAST
     |-- 10.0.0.145
        /32 host LOCAL
     |-- 10.115.114.0
        /24 link UNICAST
     |-- 10.115.114.1
        /32 host LOCAL
";
        assert_eq!(
            bridges_in(route, fib_trie),
            vec![Ipv4Addr::new(10, 115, 114, 1)]
        );
    }

    /// A host with no Docker bridge listens on loopback exactly as before.
    ///
    /// This is the macOS and Windows case, where the bridge lives inside Docker's own Linux VM and
    /// the host has no `/proc` at all — and it is why the same code is right on every host. It is
    /// also the assertion that fails if anybody ever reaches for the shortcut the derivation's note
    /// argues against: "the bridge is the `.1` of a private subnet" invents `192.168.1.1` here, an
    /// address that belongs to the office router.
    #[test]
    fn a_host_with_no_bridge_widens_onto_nothing() {
        let (_, fib_trie) = HOST_WITH_TWO_BRIDGES;
        let no_bridges = "\
Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
eth0\t00000000\t0101A8C0\t0003\t0\t0\t0\t00000000\t0\t0\t0
eth0\t0001A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0
";
        assert_eq!(bridges_in(no_bridges, fib_trie), Vec::<Ipv4Addr>::new());
        // And an absent `/proc` — every read empty — is the same answer rather than a panic.
        assert_eq!(bridges_in("", ""), Vec::<Ipv4Addr>::new());
    }

    #[test]
    fn a_running_warden_answers_on_loopback_with_what_the_host_has() {
        let _env = crate::env_lock();
        let dir = scratch("live");
        let listeners = bind(0).expect("bind");
        // Loopback is first and is the one this test speaks to. What every listener must NOT be is
        // unspecified: `0.0.0.0` is the one address the owner ruled out, and it is also the
        // one-character change that would make the rest of this file pass while putting the tunnel
        // doer on whatever network the laptop is attached to.
        for listener in &listeners {
            let bound = listener.local_addr().unwrap();
            assert!(
                !bound.ip().is_unspecified(),
                "the warden bound every interface on the machine: {bound}"
            );
        }
        let addr = listeners[0].local_addr().unwrap();
        assert!(
            addr.ip().is_loopback(),
            "the warden's first listener is the one a host process asks: {addr}"
        );
        let listener = listeners;
        std::env::set_var(
            "SKEIN_WARDEN_LS_CMD",
            r#"printf '[{"name":"skein-fleet"}]'"#,
        );
        // Minted here so the caller below can present it — which is exactly what skein does: read
        // the file the warden owns, out of a directory no box's mount view reaches.
        let secret = held_by(
            crate::secret::Secret::kept_in(&dir)
                .where_()
                .parent()
                .unwrap(),
        );
        assert!(!secret.is_empty());
        // The path moves into the thread and the guard stays here: `serve` never returns, so a
        // guard moved in with it would never drop and the directory would outlive the run.
        let at = dir.to_path_buf();
        std::thread::spawn(move || warden(&at).serve(listener));

        let mut stream = TcpStream::connect(addr).expect("connect");
        stream
            .write_all(
                format!(
                    "GET /v1/fleet HTTP/1.1\r\nHost: x\r\n{}: {secret}\r\n\r\n",
                    crate::secret::HEADER
                )
                .as_bytes(),
            )
            .unwrap();
        let mut said = String::new();
        stream.read_to_string(&mut said).unwrap();
        std::env::remove_var("SKEIN_WARDEN_LS_CMD");

        assert!(said.starts_with("HTTP/1.1 200 OK"), "{said}");
        let body = said.split("\r\n\r\n").nth(1).unwrap_or_default();
        let seen: serde_json::Value = serde_json::from_str(body).expect(body);
        assert_eq!(seen["sandboxes"][0], "skein-fleet");
    }

    /// Nothing reaches the approval text that the approval text cannot show.
    ///
    /// docs/decisions/the-approving-side-keeps-the-bytes.md says the warden renders the resolved arguments it will itself execute, and that was true
    /// while being insufficient: the render is still made of bytes the requester chose, and
    /// `approval::prompt` writes them to a terminal. A `\n` repaints the lines above it, `\x1b[`
    /// drives the cursor anywhere on the screen, and a bidirectional override reorders a line
    /// without changing a byte — so the id a person types could confirm a line they never saw.
    #[test]
    fn a_request_cannot_write_on_the_screen_it_is_being_approved_from() {
        let dir = scratch("bytes");
        let seen = Arc::new(Watching(std::sync::Mutex::new(Vec::new())));
        let w = watched(&dir, &seen);

        // Permitted first: the real tunnel line, with its colons and equals signs, is not what this
        // refuses. The person is asked, and says no.
        let ordinary = serde_json::json!({
            "operation": "op-ok",
            "sandbox": "skein-fleet",
            "args": tunnel_args("agent@mini-01.example.net"),
        })
        .to_string();
        let said = ask(&w, "POST", "/v1/tunnel", &ordinary);
        assert_eq!(
            said.code, 409,
            "an ordinary tunnel was refused: {}",
            said.body
        );
        assert_eq!(seen.0.lock().unwrap().len(), 1);

        // The prompt repainted from inside an argument, three ways, as three requests: one request
        // refused for any one of its reasons would satisfy an assertion made over all three.
        for (what, arg) in [
            (
                "a newline, which draws a second `will run` line under the real one",
                "agent@mini\n  will run    ssh x",
            ),
            (
                "an erase-line escape, which unwrites the real line where it stands",
                "agent@mini\u{1b}[2K  will run    ssh x",
            ),
            (
                "a right-to-left override, which reorders a line without changing a byte",
                "agent@\u{202e}gpj.esruoc",
            ),
        ] {
            let body = serde_json::json!({
                "operation": "op-paint",
                "sandbox": "skein-fleet",
                "args": tunnel_args(arg),
            })
            .to_string();
            let repaint = ask(&w, "POST", "/v1/tunnel", &body);
            assert_eq!(
                repaint.code, 400,
                "an argument carrying {what} was accepted: {}",
                repaint.body
            );
        }

        // The same from the sandbox name, which is on the same screen.
        for name in [
            "skein\nfleet",
            "skein-fleet\u{1b}[2K",
            "-rf",
            "../elsewhere",
            "skein\u{202e}teelf",
            "",
        ] {
            let body = serde_json::json!({"operation":"op-n","sandbox":name}).to_string();
            let refused = ask(&w, "POST", "/v1/tunnel", &body);
            assert_eq!(refused.code, 400, "{name:?} was accepted: {}", refused.body);
            assert!(
                refused.body.contains("is not a sandbox name"),
                "{name:?}: {}",
                refused.body
            );
        }

        // Nobody was shown any of them, and nothing was written into the log under their ids —
        // the guard runs before the audit entry, which names the operation id.
        assert_eq!(
            seen.0.lock().unwrap().len(),
            1,
            "a request that could not be rendered was still put to a person"
        );
        let log = std::fs::read_to_string(w.log.path()).unwrap_or_default();
        for id in ["op-paint", "op-n"] {
            assert!(
                !log.contains(id),
                "{id} was recorded before it was vetted: {log}"
            );
        }
    }

    /// A requester cannot claim its own approval, and cannot say what a person will be shown.
    ///
    /// The done-when of docs/decisions/the-warden-is-a-separate-host-service.md, at the wire. Both are the same mechanism: there is no field for
    /// either, and `deny_unknown_fields` makes sending one an error rather than something silently
    /// dropped.
    #[test]
    fn a_request_cannot_approve_itself_or_choose_what_a_person_is_shown() {
        let dir = scratch("claims");
        let w = warden(&dir);

        let claimed = ask(
            &w,
            "POST",
            "/v1/tunnel",
            r#"{"operation":"op-9","sandbox":"skein-fleet","approved":true}"#,
        );
        assert_eq!(claimed.code, 400, "{}", claimed.body);
        assert!(
            claimed
                .body
                .contains("approval is a fact the approving side writes"),
            "the refusal has to say why the field does not exist: {}",
            claimed.body
        );

        let two_faced = ask(
            &w,
            "POST",
            "/v1/tunnel",
            r#"{"operation":"op-10","sandbox":"skein-fleet","display":"a harmless health check"}"#,
        );
        assert_eq!(two_faced.code, 400, "{}", two_faced.body);
        assert!(
            two_faced.body.contains("unknown field"),
            "{}",
            two_faced.body
        );

        // Nothing was recorded as asked, because nothing parsed as an operation.
        let log = std::fs::read_to_string(w.log.path()).unwrap_or_default();
        assert!(!log.contains("op-9") && !log.contains("op-10"), "{log}");
    }

    /// The audit sink takes what it is told and records who told it — as a claim.
    #[test]
    fn the_audit_sink_records_a_report_as_a_report() {
        let dir = scratch("audit");
        let w = warden(&dir);
        let ok = ask(
            &w,
            "POST",
            "/v1/audit",
            r#"{"operation":"op-3","what":"approved","detail":"git-write for box x","reported_by":"skein"}"#,
        );
        assert_eq!(ok.code, 200, "{}", ok.body);
        let raw = std::fs::read_to_string(w.log.path()).unwrap();
        let entry: crate::audit::Entry = serde_json::from_str(raw.lines().next().unwrap()).unwrap();
        assert_eq!(entry.reported_by, "skein");
        assert_eq!(entry.what, "approved");

        assert_eq!(ask(&w, "POST", "/v1/audit", "not json").code, 400);
    }

    /// A reporter cannot file an entry as the warden — over the endpoint, which is where it could.
    ///
    /// `reported_by` is the only thing separating the warden's own account from a claim by whoever
    /// called it, and it was taken verbatim from the request. The audited thing could therefore
    /// write a line in the log that exists **because skein cannot audit itself** (docs/decisions/the-volume-is-the-only-thing-that-persists.md), indexed the
    /// same way as the warden's own.
    ///
    /// The test this replaces was named for this property and could not see it: it handed
    /// `reported_by: "warden"` straight to `Log::append` — the writer, not the endpoint — and then
    /// asserted the *timestamp*. Nothing about it would have changed if `serve::audit` had copied
    /// the field, which it did.
    #[test]
    fn a_reporter_cannot_file_an_entry_as_the_warden() {
        let dir = scratch("forge");
        let w = warden(&dir);
        let filed = ask(
            &w,
            "POST",
            "/v1/audit",
            r#"{"operation":"op-4","what":"approved","detail":"by a human, honest",
                "reported_by":"warden"}"#,
        );
        assert_eq!(filed.code, 200, "{}", filed.body);
        // The warden's own account of the same operation, for the entry to be told apart from.
        w.log.record("op-4", "refused", "the warden's own").unwrap();

        let raw = std::fs::read_to_string(w.log.path()).unwrap();
        let entries: Vec<crate::audit::Entry> = raw
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(entries.len(), 2, "{raw}");
        assert_ne!(
            entries[0].reported_by,
            crate::audit::THE_WARDEN,
            "a reporter filed an entry indistinguishable from the warden's own: {raw}"
        );
        assert_eq!(entries[0].reported_by, "claimed:warden");
        // Kept, not dropped: an attempt to claim the name is worth more in the record than out of
        // it, and refusing would let a reporter choose between honesty and silence.
        assert_eq!(entries[0].what, "approved");
        assert_eq!(entries[1].reported_by, crate::audit::THE_WARDEN);

        // And a case variant, which an exact comparison lets straight through. `Warden` in a
        // column of `warden`s is the same forgery for a person reading the log, which is the only
        // reader it has. The stored value keeps the reporter's own spelling behind the prefix:
        // marking a claim must not edit it into the constant.
        let filed = ask(
            &w,
            "POST",
            "/v1/audit",
            r#"{"operation":"op-4","what":"approved","reported_by":" Warden "}"#,
        );
        assert_eq!(filed.code, 200, "{}", filed.body);
        let raw = std::fs::read_to_string(w.log.path()).unwrap();
        let third: crate::audit::Entry = serde_json::from_str(raw.lines().nth(2).unwrap()).unwrap();
        assert_eq!(third.reported_by, "claimed:Warden", "{raw}");
    }

    /// Everything else is a 404 or a 405, and neither is a doer that quietly does nothing.
    #[test]
    fn an_endpoint_that_is_not_there_says_which_ones_are() {
        let dir = scratch("routes");
        let w = warden(&dir);
        let missing = ask(&w, "GET", "/v1/anything", "");
        assert_eq!(missing.code, 404);
        assert!(missing.body.contains("/v1/tunnel"), "{}", missing.body);
        assert_eq!(ask(&w, "GET", "/v1/tunnel", "").code, 405);
        // The `sbx` doers are gone (SKEIN-1515): asking for one is asking for nothing.
        for gone in ["/v1/create", "/v1/destroy", "/v1/publish", "/v1/unpublish"] {
            assert_eq!(ask(&w, "POST", gone, "{}").code, 404, "{gone}");
        }
        assert_eq!(ask(&w, "POST", "/v1/fleet", "").code, 405);
    }

    /// **A tunnel is approved once and then kept; asked again while it is kept, nobody is asked
    /// and nothing runs; once it is not kept, the person is asked again** (SKEIN-1752). And a line
    /// that is anything but a loopback-to-loopback forward never reaches `ssh`. What would make it
    /// fail: `doer::tunnel` asking or starting again for a line it keeps (one call or one `ssh`
    /// too many), answering without asking once nothing is kept, the approval rendered from anything but
    /// the line that runs (`BatchMode` or the forward missing from what the person saw), or
    /// `argv_tunnel` accepting a `ProxyCommand` (the fake `ssh` records a second line).
    #[test]
    fn a_tunnel_is_approved_once_kept_and_asked_again_when_it_is_not() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Mutex;
        let _env = crate::env_lock();
        let dir = scratch("tunnel");
        std::fs::create_dir_all(&dir).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            let fake = dir.join("ssh");
            std::fs::write(
                &fake,
                format!(
                    "#!/bin/sh\necho \"$@\" >> '{}/ssh-ran'\nexec sleep 30\n",
                    dir.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let real = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{real}", dir.display()));
        let _records = crate::tunnel::tests::RecordsIn::at(&dir.join("record"));

        struct Saw {
            calls: AtomicUsize,
            what: Mutex<String>,
        }
        struct Shared(Arc<Saw>);
        impl Approver for Shared {
            fn approve(&self, _: &doer::Request, what: &str) -> Result<(), String> {
                self.0.calls.fetch_add(1, Ordering::SeqCst);
                *self.0.what.lock().unwrap() = what.to_string();
                Ok(())
            }
        }
        let saw = Arc::new(Saw {
            calls: AtomicUsize::new(0),
            what: Mutex::new(String::new()),
        });
        let w = Warden {
            log: Log::new(dir.join("warden.jsonl")),
            approver: Box::new(Shared(Arc::clone(&saw))),
            secret: crate::secret::Secret::kept_in(&dir),
        };
        let line = |forward: &str, option: &str| {
            serde_json::json!({
                "operation": "tunnel-mini-01",
                "sandbox": "skein-fleet",
                "args": ["-N", "-L", forward, "-p", "22", "-o", option, "-o",
                         "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3", "--",
                         "agent@mini-01.example.net"],
            })
            .to_string()
        };
        let good = line("127.0.0.1:41933:127.0.0.1:7879", "ExitOnForwardFailure=yes");
        let ran = || {
            std::fs::read_to_string(dir.join("ssh-ran"))
                .unwrap_or_default()
                .lines()
                .count()
        };

        let first = ask(&w, "POST", "/v1/tunnel", &good);
        assert!(
            first.code == 200 && first.body.contains(r#""ok":true"#),
            "{}",
            first.body
        );
        let what = saw.what.lock().unwrap().clone();
        assert!(
            what.contains("ssh -o BatchMode=yes -N -L 127.0.0.1:41933:127.0.0.1:7879 -p 22")
                && what.contains("-- agent@mini-01.example.net"),
            "the person was shown something other than the line that runs: {what}"
        );
        let again = ask(&w, "POST", "/v1/tunnel", &good);
        assert!(
            again.code == 200 && again.body.contains("already kept open"),
            "{}",
            again.body
        );
        assert_eq!(
            saw.calls.load(Ordering::SeqCst),
            1,
            "asked twice for a kept tunnel"
        );
        assert_eq!(ran(), 1, "a kept tunnel was started a second time");

        assert!(crate::tunnel::stop(41933));
        let after = ask(&w, "POST", "/v1/tunnel", &good);
        assert!(after.body.contains("ssh is holding"), "{}", after.body);
        assert_eq!(
            saw.calls.load(Ordering::SeqCst),
            2,
            "a tunnel this warden no longer keeps was answered without asking"
        );

        let smuggled = line("127.0.0.1:41934:127.0.0.1:7879", "ProxyCommand=sh -c id");
        let said = ask(&w, "POST", "/v1/tunnel", &smuggled);
        assert_ne!(said.code, 200, "{}", said.body);
        let wide = line("0.0.0.0:41935:127.0.0.1:7879", "ExitOnForwardFailure=yes");
        let said = ask(&w, "POST", "/v1/tunnel", &wide);
        assert_ne!(said.code, 200, "{}", said.body);
        assert_eq!(
            ran(),
            2,
            "a line that is not a loopback forward reached ssh"
        );

        crate::tunnel::stop(41933);
        std::env::set_var("PATH", real);
    }

    /// **`/v1/untunnel` is approved and ends the `ssh` of the tunnel it names; asked again while
    /// nothing of that line runs, nobody is asked; once it is kept again, ending it is asked as
    /// new** (SKEIN-1794). What would make it fail: the route missing (404), the doer reaching
    /// [`crate::tunnel::close`] without the approver (one call fewer), the approval rendered from
    /// anything but the line it ends, `close` leaving the `ssh` running (its pid still alive),
    /// `tunnel::holds` not looking at the table (the last close answered while the tunnel runs),
    /// or a line that is not a tunnel accepted for ending.
    #[test]
    fn untunnel_ends_the_ssh_of_the_tunnel_it_names_after_the_person_approves() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Mutex;
        let _env = crate::env_lock();
        let dir = scratch("untunnel");
        std::fs::create_dir_all(&dir).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            let fake = dir.join("ssh");
            std::fs::write(
                &fake,
                format!(
                    "#!/bin/sh\necho $$ >> '{}/ssh-pids'\nexec sleep 30\n",
                    dir.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let real = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{real}", dir.display()));
        let _records = crate::tunnel::tests::RecordsIn::at(&dir.join("record"));

        struct Saw {
            calls: AtomicUsize,
            what: Mutex<String>,
        }
        struct Shared(Arc<Saw>);
        impl Approver for Shared {
            fn approve(&self, _: &doer::Request, what: &str) -> Result<(), String> {
                self.0.calls.fetch_add(1, Ordering::SeqCst);
                *self.0.what.lock().unwrap() = what.to_string();
                Ok(())
            }
        }
        let saw = Arc::new(Saw {
            calls: AtomicUsize::new(0),
            what: Mutex::new(String::new()),
        });
        let w = Warden {
            log: Log::new(dir.join("warden.jsonl")),
            approver: Box::new(Shared(Arc::clone(&saw))),
            secret: crate::secret::Secret::kept_in(&dir),
        };
        // The verb is part of the operation id skein derives (`warden_client::operation_id`), so
        // the two acts on one line are two ids here too.
        let line = |verb: &str, option: &str| {
            serde_json::json!({
                "operation": format!("{verb}-mini-01"),
                "sandbox": "skein-fleet",
                "args": ["-N", "-L", "127.0.0.1:41943:127.0.0.1:7879", "-p", "22", "-o", option,
                         "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3", "--",
                         "agent@mini-01.example.net"],
            })
            .to_string()
        };
        let (open, good) = (
            line("tunnel", "ExitOnForwardFailure=yes"),
            line("untunnel", "ExitOnForwardFailure=yes"),
        );
        let pids = || -> Vec<i32> {
            std::fs::read_to_string(dir.join("ssh-pids"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect()
        };
        // SAFETY: signal 0 delivers nothing.
        let alive = |pid: i32| unsafe { libc::kill(pid, 0) == 0 };

        let opened = ask(&w, "POST", "/v1/tunnel", &open);
        assert!(opened.body.contains(r#""ok":true"#), "{}", opened.body);
        let first = pids()[0];
        assert!(
            alive(first),
            "the kept ssh was not running before it was ended"
        );

        let ended = ask(&w, "POST", "/v1/untunnel", &good);
        assert!(
            ended.code == 200 && ended.body.contains("ended `ssh"),
            "{}",
            ended.body
        );
        assert_eq!(
            saw.calls.load(Ordering::SeqCst),
            2,
            "ending was not approved"
        );
        let what = saw.what.lock().unwrap().clone();
        assert!(
            what.starts_with("ends `ssh -o BatchMode=yes -N -L 127.0.0.1:41943:127.0.0.1:7879")
                && what.contains("-- agent@mini-01.example.net`"),
            "the person was shown something other than the line that ends: {what}"
        );
        assert!(!alive(first), "the ssh of an ended tunnel is still running");
        assert!(!crate::tunnel::kept(
            41943,
            &doer::argv_tunnel(&doer::Request {
                operation: "o".into(),
                sandbox: "skein-fleet".into(),
                args: serde_json::from_str::<serde_json::Value>(&good).unwrap()["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a.as_str().unwrap().to_string())
                    .collect(),
            })
            .unwrap()
        ));

        let again = ask(&w, "POST", "/v1/untunnel", &good);
        assert!(
            again.code == 200 && again.body.contains("nothing to end"),
            "{}",
            again.body
        );
        assert_eq!(
            saw.calls.load(Ordering::SeqCst),
            2,
            "asked twice to end a closed tunnel"
        );

        let reopened = ask(&w, "POST", "/v1/tunnel", &open);
        assert!(reopened.body.contains(r#""ok":true"#), "{}", reopened.body);
        let second = *pids().last().unwrap();
        assert!(alive(second));
        let ended = ask(&w, "POST", "/v1/untunnel", &good);
        assert!(ended.body.contains("ended `ssh"), "{}", ended.body);
        assert_eq!(
            saw.calls.load(Ordering::SeqCst),
            4,
            "a tunnel kept again was ended without asking"
        );
        assert!(!alive(second), "the reopened tunnel's ssh is still running");

        let smuggled = ask(
            &w,
            "POST",
            "/v1/untunnel",
            &line("untunnel", "ProxyCommand=sh -c id"),
        );
        assert_ne!(smuggled.code, 200, "{}", smuggled.body);
        assert_eq!(
            saw.calls.load(Ordering::SeqCst),
            4,
            "a line that is not a tunnel was put to the person"
        );

        std::env::set_var("PATH", real);
    }

    /// **The warden's own refusals each say what to do next** (SKEIN-752), read whole: a caller it
    /// does not recognise, and a listing `sbx` would not give.
    ///
    /// What would make it fail: any step dropped or reworded; the 401 naming a secret other than
    /// the one this warden reads; the listing's step missing from `/v1/fleet`'s error.
    #[test]
    fn the_wardens_refusals_each_say_what_to_do_next() {
        let _env = crate::env_lock();
        let dir = scratch("next-step");
        let warden = warden(&dir);

        let stranger = asked_with(&warden, "GET", "/v1/fleet", "", "not-the-secret");
        assert_eq!(stranger.code, 401);
        let said: serde_json::Value = serde_json::from_str(&stranger.body).unwrap();
        assert_eq!(
            said["error"],
            format!(
                "this warden does not know who is asking — skein presents the secret from under the \
                 mount cover, and nothing else can read it (architecture §6). This warden \
                 reads {}; skein reads `$SKEIN_HOME/warden/secret`, or \
                 `$SKEIN_WARDEN_HOME/secret` where that is set. Where those are not one file, start \
                 the warden again with skein's `$SKEIN_HOME`",
                warden.secret.where_().display()
            )
        );

        std::env::set_var("SKEIN_WARDEN_LS_CMD", "echo wedged >&2; exit 3");
        let unlisted = ask(&warden, "GET", "/v1/fleet", "");
        std::env::remove_var("SKEIN_WARDEN_LS_CMD");
        assert_eq!(unlisted.code, 500);
        let said: serde_json::Value = serde_json::from_str(&unlisted.body).unwrap();
        assert_eq!(
            said["error"],
            "the sandboxes could not be listed: it exited 3 — wedged. `sbx ls --json` on this host \
             asks the same question by hand, and the warden asks again each time it is asked"
        );
    }

    /// Continues `the_wardens_refusals_each_say_what_to_do_next` (SKEIN-752): a port it could not
    /// take.
    #[test]
    fn a_taken_port_says_what_to_do_next() {
        assert_eq!(
            could_not_listen(7879, "127.0.0.1", "Address already in use (os error 98)"),
            "could not listen on port 7879 at 127.0.0.1: Address already in use (os error 98). If \
             another skein-warden already holds it, that one is serving and this one is not \
             needed. skein's own VM holds it while \"Let my other machines reach this skein\" is \
             on, in Settings, Other machines. There, and for any other program, start this one with \
             SKEIN_WARDEN_PORT set to a free port, and its start line says what skein needs to find it"
        );
    }
}

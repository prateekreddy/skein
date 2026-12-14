//! The endpoints — the doers and the two reporters — and where the warden listens.
//!
//! # Where it listens, and why that is the answer
//!
//! **Loopback, and the host's own address on each Docker bridge. Never `0.0.0.0`** — the owner
//! decided that, and §9.5 records it. §8 left the address open and §2.3 says only that `http`
//! reaches "GitHub, and the warden", so the reason lives here with the code.
//!
//! ## What was measured, and what it corrects
//!
//! The note this replaces asserted that a loopback listener "answers host processes and nothing
//! inside the sandbox", because a box reaches the host through the gateway address rather than
//! through `127.0.0.1`. **That is true on a Linux host and false on Docker Desktop**, and the
//! whole of §8.6 was built on it. From inside the fleet sandbox, against a warden bound to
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
//! the fleet's create and destroy would have no path at all there. Binding the bridge is what
//! gives that host what Docker Desktop hands this one for free, and [`bridge_addresses`] finds
//! nothing on a host that has no bridge, which is why the same code is right on both.
//!
//! ## Why not `0.0.0.0`
//!
//! It is one line and it works everywhere, and it puts port 7879 on whatever network the laptop is
//! attached to, with the shared secret as the only thing between a café and `sbx rm -f`. The
//! bridge is reachable from the sandbox and from nowhere else. §9.4's exposure — "reach to the
//! warden over the gateway, indistinguishable from skein by address or uid" — is the one this
//! deliberately accepts, and step 4a's shared secret is what pays for it: [`crate::secret`] is
//! checked before anything is routed, so reaching the port and being skein are different things.
//!
//! # What is here and what is not
//!
//! **Doers and two reporters** (§8.3). Each doer is behind its own Cargo feature; the two that
//! only report have no feature at all. Said as a shape rather than a total, because the total is
//! the part that rots: §13 records the same count going wrong the day `unpublish` became the third
//! doer, and `publish` (SKEIN-1130) would have made it wrong again.
//!
//! A doer that was not built answers **404** — not 403, not "disabled": the difference
//! between "this warden will not" and "this warden cannot" is the whole of §8.3, and a client that
//! is told the wrong one retries the wrong thing.
//!
//! **Who is asking is answered twice, and the two answers are different questions.** A doer runs
//! because a human at the host confirmed it (§8.1) — that has not changed and is not a header. What
//! a header now answers is whether the caller is skein at all: [`crate::secret`] is checked before
//! anything is routed, so the two reporting endpoints are not readable by whoever can open the port
//! and §8.5's doorway cannot be spent by somebody who was never going to be approved. It is what
//! the bind widening above spends: the narrow bind used to stand beside the secret, and on a Linux
//! host it no longer does.

use crate::audit::Log;
use crate::capability;
use crate::doer::{self, Approver};
use crate::flooding::Doorway;
use crate::outcome::{Outcome, Store};
use crate::wire::{read_request, Request, Response};
use serde::Deserialize;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

/// How long a connection may take to send its one request.
const READ_TIMEOUT: Duration = Duration::from_secs(15);

/// Everything an endpoint needs, assembled once.
pub struct Warden {
    pub store: Store,
    pub log: Log,
    pub approver: Box<dyn Approver>,
    /// One operation in front of a person at a time, and not too many in a minute (§8.5).
    ///
    /// **Doers only.** Fleet observation and the audit sink do not pass through it — see the note in
    /// `flooding.rs` on why rate-limiting the check that gates skein's own first run would let a
    /// flood win by refusal what it could not win by approval.
    pub doorway: Doorway,
    /// What tells skein from anybody else who can open the port (§9.5 R5).
    pub secret: crate::secret::Secret,
}

/// What a doer is asked for, on the wire.
///
/// **`deny_unknown_fields` is the load-bearing attribute.** §8.1's rule is that approval is a fact
/// the approving side writes, never a field the requester supplies — and serde's default is to
/// *ignore* what it does not recognise, which would make `{"approved": true}` a field that is
/// silently dropped rather than one that does not exist. Those are the same outcome and a very
/// different message: a requester who sends it has misunderstood the boundary, and being told so is
/// how they find out.
///
/// It also forecloses the other half of §8.4 by construction. There is no field here for display
/// text, so the warden cannot be handed a description that disagrees with the arguments it will run
/// — and sending one is an error rather than something quietly ignored.
///
/// The cost is a wire that cannot be extended without both ends moving. For this component that is
/// the right trade: there is one client, and a field the warden does not understand is exactly the
/// thing it should not accept.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    operation: String,
    sandbox: String,
    #[serde(default)]
    args: Vec<String>,
    /// Environment for the command. Part of what will run, so part of what a person is shown.
    #[serde(default)]
    env: Vec<(String, String)>,
}

/// What the audit sink is told, on the wire.
#[derive(Debug, Deserialize)]
struct Told {
    #[serde(default)]
    operation: String,
    what: String,
    #[serde(default)]
    detail: String,
    /// Who is claiming this. Recorded as a claim — this endpoint cannot check one, and pretending
    /// otherwise would put a false attribution in the one log that is supposed to settle arguments.
    ///
    /// **It is a narrower claim than it was.** Since §9.5 R5, the caller held the shared secret, so
    /// the field says "whoever holds skein's secret says this is skein" rather than "whoever could
    /// open the port". That is worth the sentence: it is not a check, and it is no longer nothing.
    reported_by: String,
}

impl Warden {
    /// Serve until the listeners are dropped. One thread per listener, one thread per connection,
    /// one request per connection.
    ///
    /// Threads rather than a runtime: the warden takes a handful of requests a day, every one of
    /// them gated on a person, and an async runtime is the largest dependency it could acquire for
    /// the least reason.
    pub fn serve(self: Arc<Self>, mut listeners: Vec<TcpListener>) {
        // The last one is served on this thread so `serve` still blocks for as long as the warden
        // is up. Handing every listener to a spawned thread would return immediately and the
        // caller's `main` would exit under a warden that was working.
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

    /// Every endpoint: the doers, and the two that only report.
    pub fn route(&self, request: &Request) -> Response {
        // **Before the path is even looked at.** Putting it here rather than per endpoint is the
        // same argument the cockpit's gate makes: an endpoint added later is guarded on the day it
        // is added, rather than on the day somebody remembers.
        if self.secret.missing() {
            // Fails closed, and says which failure it is. "I cannot check" and "you are wrong" send
            // whoever is reading to completely different places, and the first is the one an
            // operator can fix.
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
                     under the mount cover, and nothing else can read it (architecture §9.5 R5). \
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
            ("POST", "/v1/create") => self.doer(request, capability::Capability::Create),
            ("POST", "/v1/destroy") => self.doer(request, capability::Capability::Destroy),
            ("POST", "/v1/publish") => self.doer(request, capability::Capability::Publish),
            ("POST", "/v1/unpublish") => self.doer(request, capability::Capability::Unpublish),
            ("POST", "/v1/tunnel") => self.doer(request, capability::Capability::Tunnel),
            ("POST", "/v1/untunnel") => self.doer(request, capability::Capability::Untunnel),
            (_, "/v1/fleet")
            | (_, "/v1/audit")
            | (_, "/v1/create")
            | (_, "/v1/destroy")
            | (_, "/v1/publish")
            | (_, "/v1/unpublish")
            | (_, "/v1/tunnel")
            | (_, "/v1/untunnel") => {
                Response::fault(405, "that endpoint does not take this method")
            }
            _ => Response::fault(
                404,
                "this warden serves /v1/fleet, /v1/audit, /v1/create, /v1/destroy, /v1/publish, \
                 /v1/unpublish, /v1/tunnel and /v1/untunnel",
            ),
        }
    }

    /// Fleet observation, and the capability list with it.
    ///
    /// The list rides on the observation rather than having an endpoint of its own — §8 fixes the
    /// surface, and "what this warden can do" is part of what there is to see. It is a courtesy
    /// to the client's UI and nothing more: **advertisement decides what skein offers; it never
    /// decides what skein believes.**
    fn fleet(&self) -> Response {
        match crate::sightings::look() {
            Ok(seen) => Response::json(
                200,
                serde_json::json!({
                    "sandboxes": seen.sandboxes,
                    "capabilities": capability::linked(),
                })
                .to_string(),
            ),
            // The capabilities still answer. A listing that failed is not a warden that cannot say
            // what it is, and a client that could not tell those apart would treat a wedged `sbx`
            // daemon as a warden with no doers.
            Err(why) => Response::json(
                500,
                serde_json::json!({
                    "error": format!(
                        "the sandboxes could not be listed: {why}. {}",
                        crate::sightings::ASK_BY_HAND
                    ),
                    "capabilities": capability::linked(),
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

    /// A doer, if this warden has one.
    fn doer(&self, request: &Request, which: capability::Capability) -> Response {
        // 404, because it is not here — see the module note on why that is not 403.
        if !capability::is_linked(which) {
            return Response::fault(
                404,
                &format!(
                    "this warden was built without `{}`. Nothing can turn it on: the doer is not in \
                     the binary (architecture §8.3). A skein-warden built with its default \
                     features has it — `cargo build --release -p skein-warden` — and is the one to \
                     start instead.",
                    which.name()
                ),
            );
        }
        let asked: Asked = match serde_json::from_slice(&request.body) {
            Ok(asked) => asked,
            Err(e) => {
                // Named, because the field somebody is most likely to send is the one whose absence
                // is the whole design, and "unknown field `approved`" alone does not explain why.
                let said = e.to_string();
                let why = match said.contains("approved") || said.contains("approve") {
                    true => format!(
                        "this warden has no `approved` field, and adding one to the request would not \
                         create it: approval is a fact the approving side writes, confirmed \
                         by a human at the host (architecture §8.1). {said}"
                    ),
                    false => format!("that is not an operation: {said}"),
                };
                return Response::fault(400, &why);
            }
        };
        // Before the audit entry, because that entry names the operation id and an id is one of the
        // things being vetted — a log line written from an unvetted request is a log line the
        // requester composed. Before the doorway and the store for the same reason in a different
        // currency: a malformed request must not spend the one outstanding slot, and must not claim
        // an id.
        let op = match vetted(asked, which) {
            Ok(op) => op,
            Err(why) => return Response::fault(400, &why),
        };
        // **Every audit line below is kept, and none of them decides whether the work goes on**
        // (SKEIN-554). The owner ruled on this on 2026-09-15: an approved command still runs when
        // the log cannot be written, and the person is told that it went unrecorded. So a failure
        // at any of these sites is neither discarded nor a refusal — it is collected here and
        // leaves in the reply, whichever reply that turns out to be, as `unrecorded`.
        let mut unrecorded = Unrecorded::default();
        // Site 1, `asked`. A failure here does not stop the operation; it rides to the reply.
        unrecorded.note(self.log.record(&op.operation, "asked", which.name()));

        // Before anything else that costs a person attention. Held for the whole operation and
        // released on every path out, including a panic — see `flooding::Turn`.
        let _turn = match self.doorway.enter(&op.operation) {
            Ok(turn) => turn,
            Err(refused) => {
                let why = refused.why();
                // Site 2, a doorway refusal. Nothing ran; the missing line still reaches the caller.
                unrecorded.note(self.log.record(&op.operation, "refused", &why));
                return unrecorded.onto(Response::fault(429, &why));
            }
        };

        // **A publish looks before it asks** (SKEIN-1130, the owner's "keep Publish for repair").
        // `sbx create` already publishes the cockpit's port, so a publish is a repair: when the
        // mapping is there nothing is put to the person and nothing runs, and the answer is a
        // success, because the state asked for holds. That is the same 200 and `ok: true` a replay
        // gets, with its own `state` so a client can tell "looked and found it" from "ran it". A
        // listing that cannot be read is answered as a refusal with the reason. It is never read as
        // "missing", because that would publish blind.
        #[cfg(feature = "publish")]
        if which == capability::Capability::Publish {
            match doer::already_published(&op) {
                Ok(false) => {}
                Ok(true) => {
                    let said = format!(
                        "{} is already published for {}, so nothing was asked and nothing ran",
                        op.args[3], op.sandbox
                    );
                    unrecorded.note(self.log.record(&op.operation, "settled", &said));
                    return unrecorded.onto(Response::json(
                        200,
                        serde_json::json!({ "state": "already", "ok": true, "said": said })
                            .to_string(),
                    ));
                }
                Err(why) => {
                    unrecorded.note(self.log.record(&op.operation, "refused", &why));
                    return unrecorded.onto(answer(&Outcome::Refused(why)));
                }
            }
        }

        // **A finished record answers only while the host is as that run left it** (SKEIN-1493).
        // The id is derived from the work, so the second destroy of a fleet — a resize, a month or
        // a minute after the first — arrives under the id the first one finished under, and used to
        // be told "destroyed" with nobody asked and `sbx` never run. `doer::undone` looks: a
        // destroy on record with the sandbox gone is a retry and is answered; with the sandbox
        // standing the record is about a fleet that no longer exists, so it is retired and this is
        // put to a person as new. The line saying so is written here, at the moment it is decided,
        // because the record it explains is about to stop existing.
        let superseding = std::cell::RefCell::new(Vec::new());
        let holds = |left: &str| -> Result<bool, String> {
            match doer::undone(&op, which) {
                Ok(None) => Ok(true),
                Ok(Some(found)) => {
                    superseding.borrow_mut().push(self.log.record(
                        &op.operation,
                        "superseded",
                        &format!(
                            "the record of this id {left}, and {found} — so it \
                             does not answer this request, which is asked as new"
                        ),
                    ));
                    Ok(false)
                }
                // Neither answer is taken on a guess. Nothing ran on this request and nothing is
                // replayed; it leaves as site 5 below, with the reason.
                Err(why) => Err(format!(
                    "{} has a record that {left}, and it was neither answered \
                     from that record nor run again, because whether the record still describes \
                     this host could not be checked: {why}",
                    op.operation
                )),
            }
        };

        // At-most-once, around the whole of it — one approval, one execution. A refusal is not
        // inside that: nothing ran, so the id is released and asking again asks a person again
        // (`outcome::Did::Never`).
        // `reach` is the marker a doer crosses on its way from the approval to the command
        // (SKEIN-533). It belongs to the store, not to the doer: what it writes is the store's own
        // record, and a doer cannot report having run without it.
        let ran = self.store.once(&op.operation, &holds, |reach| match which {
            #[cfg(feature = "create")]
            capability::Capability::Create => doer::create(self.approver.as_ref(), &op, reach),
            #[cfg(feature = "destroy")]
            capability::Capability::Destroy => doer::destroy(self.approver.as_ref(), &op, reach),
            #[cfg(feature = "publish")]
            capability::Capability::Publish => doer::publish(self.approver.as_ref(), &op, reach),
            #[cfg(feature = "unpublish")]
            capability::Capability::Unpublish => {
                doer::unpublish(self.approver.as_ref(), &op, reach)
            }
            #[cfg(feature = "tunnel")]
            capability::Capability::Tunnel => doer::tunnel(self.approver.as_ref(), &op, reach),
            #[cfg(feature = "untunnel")]
            capability::Capability::Untunnel => doer::untunnel(self.approver.as_ref(), &op, reach),
            #[allow(unreachable_patterns)]
            _ => {
                // A build with no doer at all never crosses. Naming it keeps the reduced build free
                // of an unused-variable warning.
                let _ = reach;
                crate::outcome::Did::Never("this warden was built without that doer".into())
            }
        });

        // The `superseded` lines, if a record was retired on the way in: kept or reported like
        // every other line this operation writes.
        for written in superseding.into_inner() {
            unrecorded.note(written);
        }

        match ran {
            // `settled` is for an operation that reached `sbx`; `refused` for one that did not.
            // They used to be the same line, so the one log that is supposed to settle an argument
            // recorded "ran and failed" for a create nobody had approved.
            // Site 3, a refusal by the approver or the doer's own parse. Nothing ran.
            Ok(Outcome::Refused(why)) => {
                unrecorded.note(self.log.record(&op.operation, "refused", &why));
                unrecorded.onto(answer(&Outcome::Refused(why)))
            }
            // Site 4, `settled` — the one the owner's decision is about: the command has already
            // run by the time this line is written, so its failure cannot un-run anything, and the
            // caller is the only one left who can tell a person the record is missing.
            Ok(outcome) => {
                unrecorded.note(
                    self.log
                        .record(&op.operation, "settled", &describe(&outcome)),
                );
                let reply = match &outcome {
                    Outcome::Undecided { started_at } => Response::json(
                        409,
                        serde_json::json!({
                            "state": "undecided",
                            "started_at": started_at,
                            "recovery": recovery(&op, &self.store),
                        })
                        .to_string(),
                    ),
                    _ => answer(&outcome),
                };
                unrecorded.onto(reply)
            }
            // Site 5, the store could not answer. Nothing ran on this request.
            Err(why) => {
                unrecorded.note(self.log.record(&op.operation, "refused", &why));
                unrecorded.onto(Response::fault(409, &why))
            }
        }
    }
}

/// The audit lines one operation could not write, carried out in its reply.
///
/// **A reply rather than stderr, because the warden's stderr is not where anybody is looking** when
/// it matters. A person who approved a destroy is reading skein, and the one log that exists
/// because skein cannot audit itself (§5) going quietly missing is the failure the audit sink is
/// meant to make impossible. `Log::append` already writes the path into every error it returns
/// (`open <path>: <why>`), so each entry here says where the record should have been and why it
/// is not.
///
/// It is added to whichever body the operation answers with — a run, a replay, a refusal, a 409 —
/// because a missing `asked` line is as missing on a refusal as a missing `settled` line is on a run,
/// and a field that appeared only on success would be the same silent drop moved one step along.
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
/// itself** (§5). A claim to be the warden is kept rather than dropped: the attempt is worth more in
/// the record than out of it, and `claimed:` is the prefix that says which it was.
///
/// It is rewritten rather than refused because this endpoint's job is to accept what it is told —
/// §8.5 exempts it from the doorway for that reason. Refusing would let a reporter choose between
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

/// Every environment key a doer may be handed, and nothing else reaches `sbx`.
///
/// **An allow-list, per verb, because the environment decides what runs and the argv does not say
/// so.** [`doer::run`] spells the program as the literal `"sbx"`, which is a relative name, and
/// Rust resolves a relative program through the `PATH` set on the `Command` — so `PATH` in a
/// request chooses which binary the host uid executes, while the approval text still reads
/// `sbx rm -f skein-fleet`. `LD_PRELOAD`, `DOCKER_HOST` and `DOCKER_CONFIG` are the same shape.
/// Rendering the environment (which every doer now does) is necessary and is not sufficient: a
/// person reading `PATH=/tmp/x sbx create …` is being shown the truth in a form that does not look
/// like the thing it is.
///
/// **Per verb rather than one list**, because the answer for all but one is "none". skein sends an
/// environment on `create` alone — `Warden::destroy`, `Warden::publish` and `Warden::unpublish` pass
/// `&[]` (`src/warden_client.rs`) — and `sbx rm -f` reads nothing from it. A shared list would have made
/// destroy carry a key it has no use for, which is the accident this is closing rather than a
/// smaller version of it.
///
/// **One key, and widening it means both ends move.** `skein::fleet::create_env` returns
/// `DOCKER_SANDBOXES_ROOT_SIZE` or nothing at all, and sbx takes disk from the environment because
/// its argv has no flag for it. That is the same trade `Asked`'s `deny_unknown_fields` makes, for
/// the same reason: there is one client, and a key the warden does not understand is exactly the
/// thing it should not pass to a privileged command.
fn env_a_doer_may_carry(which: capability::Capability) -> &'static [&'static str] {
    match which {
        capability::Capability::Create => &["DOCKER_SANDBOXES_ROOT_SIZE"],
        capability::Capability::Destroy
        | capability::Capability::Publish
        | capability::Capability::Unpublish
        | capability::Capability::Tunnel
        | capability::Capability::Untunnel => &[],
    }
}

/// The most a single argument or environment value may be, and how many arguments there may be.
///
/// Not a security boundary — the guards above it are — but a bound on what can be put in front of a
/// person. An approval nobody can read to the end is one that gets answered by rhythm, which is the
/// failure §8.1 makes them type the id to avoid. The real `sbx create` line carries about fifteen
/// arguments plus one per mount, and sbx's own limit on those is 25.
///
/// **Necessary and not sufficient, because they multiply.** Each item being readable says nothing
/// about the size of the screen they make together, and for a long time nothing here did:
/// [`LONGEST_APPROVAL`] is the bound on the whole, and it is the one this doc comment was always
/// describing.
const MOST_ARGS: usize = 128;
const LONGEST_VALUE: usize = 4096;

/// The most a whole approval may be, rendered: the frame, the operation, the sandbox, and the
/// `will run` line with its environment.
///
/// **The two bounds above are per item, and per-item bounds multiply.** 128 arguments of 4096
/// printable bytes each is half a megabyte of `will run`. That number was never reachable — `wire`
/// refuses a body over `MAX_BODY` before anything is routed, which puts the real ceiling near 252
/// KiB — and the correction makes it worse rather than better, because it says the bound governing
/// what a person is shown today is a *transport* constant. The comment above meant to set that
/// bound and never did.
///
/// 252 KiB is some three thousand lines at eighty columns, with the operation id a person has to
/// type scrolled off the top long before the cursor reaches the bottom. Every byte of it passes
/// [`readable`]: this is ordinary text at a size that defeats reading rather than rendering, which
/// is why it is bounded here and not there. And a caller who can choose where the wrapping falls
/// can pad an argument until it reads as a second `will run` line — the `\n` that `readable`
/// refuses, achieved with line width instead.
///
/// **Measured on the rendered prompt**, not on the request, because the rendered prompt is the
/// thing a person is actually asked about. `doer::described` is what renders it, and it renders it
/// once, so the ruler and the screen cannot come apart.
///
/// **8 KiB, chosen against what production sends.** A real `sbx create` is eleven fixed arguments
/// plus one per mount; sbx's own ceiling is 25 mounts, and at 200 bytes a path — long for a host
/// path — that is about 5 KiB, with the frame adding 359 bytes. So this clears the largest create
/// anyone has a use for and is thirty times tighter than the ceiling it replaces. It is not one
/// screenful and does not claim to be: it is the difference between a scroll and an endless one.
const LONGEST_APPROVAL: usize = 8 * 1024;

/// What a person can be shown without the terminal lying about it.
///
/// Printable ASCII and nothing else. The prompt is written to a terminal, and outside this range
/// live every way a string can render as something other than itself: `\n` and `\r` repaint the
/// lines above, `\x1b[` drives the cursor anywhere on the screen, `\x08` deletes what was already
/// drawn, and beyond ASCII the bidirectional overrides reorder a line without changing a byte of it.
///
/// A whitelist rather than a list of the dangerous ones, for `skein::util::valid_name`'s reason: a
/// deny-list has to anticipate every escape of every terminal it is ever read on, and there is no
/// version of this that is worth getting nearly right. The cost is a host path with a non-ASCII
/// character in it, which would arrive here inside a mount argument and be refused — visibly, with
/// the argument named, and skein's own fallback then offers the person the line to run by hand
/// (`skein::warden_client::perform_through`), so it is a detour rather than a dead end.
fn readable(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii() && !c.is_ascii_control())
}

/// The request, or why it is not one — checked once, at the wire, for every doer.
///
/// §8.4's rule is that the warden renders the resolved arguments it will itself execute. That was
/// true and it was not enough: what it renders is still made of bytes the requester chose, so the
/// rule needs the sentence under it, which is that **nothing can reach the approval text that the
/// approval text cannot show.** Everything below is that one sentence applied to each field.
fn vetted(asked: Asked, which: capability::Capability) -> Result<doer::Request, String> {
    // The same grammar the outcome store applies, rather than a second one beside it: the id names
    // a file there and a line of the prompt here, and two guards that agree today are two guards.
    crate::outcome::checked_id(&asked.operation)?;

    // `skein::util::valid_name`'s class, written out again because the warden deliberately cannot
    // import it (see this crate's manifest). A leading `-` argv-parses as a flag wherever a name
    // reaches a command — and `argv_destroy` puts this one straight after `rm -f`.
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

    let allowed = env_a_doer_may_carry(which);
    for (at, (key, value)) in asked.env.iter().enumerate() {
        // **Refused rather than merged, which is `argv_create`'s rule about `--name` in a second
        // currency.** `Command::envs` takes the last value for a repeated key, and `described_env`
        // renders every one of them — so `X=20g X=200g sbx create …` puts two answers on the screen
        // and runs the second. A person who reads the line from the left approves the first.
        if asked.env[..at].iter().any(|(seen, _)| seen == key) {
            return Err(format!(
                "`{key}` is given twice, and `sbx` would take the last one — so what ran would not \
                 be the first thing on the line that was approved"
            ));
        }
        if !allowed.contains(&key.as_str()) {
            return Err(format!(
                "this warden does not pass `{key}` to a {}. The environment decides what a relative \
                 program name resolves to, so it is an allow-list and not a filter: {}",
                which.name(),
                match allowed.is_empty() {
                    true => format!("a {} carries none at all", which.name()),
                    false => format!("this one takes {}", allowed.join(", ")),
                }
            ));
        }
        if value.len() > LONGEST_VALUE || !readable(value) {
            return Err(format!(
                "the value of `{key}` cannot be shown as what it is, so it cannot be approved: \
                 {value:?}"
            ));
        }
    }

    let op = doer::Request {
        operation: asked.operation,
        sandbox: asked.sandbox,
        args: asked.args,
        env: asked.env,
    };

    // Last, and on the rendered text rather than on the request. Everything above bounds one item;
    // this bounds the screen they add up to, and it can only do that by measuring the string the
    // approval will itself display — so it asks `doer::described`, which is the renderer the doer
    // uses, rather than composing a second one here.
    //
    // An argv that will not resolve is not measured, and is not refused here either: every doer
    // returns the same `Err` from the same call before it reaches `approve`, so there is no
    // approval text to be too long. Refusing it here would only turn that 409 into a 400.
    if let Ok(what) = doer::described(&op, which) {
        let shown = crate::approval::prompt(&op, &what);
        if shown.len() > LONGEST_APPROVAL {
            return Err(format!(
                "the approval for this {} would be {} bytes of text, and more than \
                 {LONGEST_APPROVAL} is more than a person can be asked to read to the end — the \
                 operation id they have to type is at the bottom of it. Every one of the {} \
                 arguments is within {LONGEST_VALUE} bytes and there are fewer than {MOST_ARGS} of \
                 them, which is the point: those bounds are per item and they multiply.",
                which.name(),
                shown.len(),
                op.args.len(),
            ));
        }
    }

    Ok(op)
}

/// What a person can do about an operation that never settled (SKEIN-1497).
///
/// The commands are spelled out because the record is on the host, where skein cannot reach it.
fn recovery(op: &doer::Request, store: &Store) -> String {
    let minutes = crate::outcome::DOER_DEADLINE.as_secs() / 60;
    let sandbox = &op.sandbox;
    let by_hand = match store.record_path(&op.operation) {
        Ok(path) => format!(
            "To settle it sooner, on the host: make sure no `sbx` command for {sandbox} is still \
             running, check `sbx ls`, then run `rm '{}'` and ask again, which puts it to a person.",
            path.display().to_string().replace('\'', r"'\''")
        ),
        Err(why) => format!("Its record could not be named: {why}"),
    };
    format!(
        "It is not run again while that is open. Once {minutes} minutes have passed since the \
         command started and no warden is still running it, the warden compares the host with \
         what this act would leave, and asks a person again if they differ. {by_hand}"
    )
}

fn describe(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Ran(Ok(said)) => format!("ran: {said}"),
        Outcome::Ran(Err(why)) => format!("ran and failed: {why}"),
        Outcome::Replayed(_) => {
            "replayed a previous outcome: the host is still as it left it".into()
        }
        Outcome::Undecided { started_at } => format!("undecided since {started_at}"),
        Outcome::Unknown => "past the retention window".into(),
        // Never reached: `doer` records a refusal as `refused` before this is consulted. Here so
        // that adding a variant is a compile error rather than a line in the log that says the
        // wrong thing.
        Outcome::Refused(why) => format!("nothing ran: {why}"),
    }
}

/// Turn an outcome into a reply.
///
/// **`state` and `ok` are two fields because they are two questions**, and the first draft of this
/// collapsed them: `Ran(Err)` and `Replayed(Err)` both rendered as `"failed"`, so a client could not
/// tell an operation that had just failed from one that failed an hour ago and is being answered
/// rather than re-run. That distinction is the entire point of §8.2 — a caller that reads a replay
/// as a fresh attempt has learnt nothing from the retry it just made. Its own test caught it.
///
/// So: `state` is what the **warden** did (ran it, answered from the record, cannot say), and `ok`
/// is what the **operation** did. The status code follows `ok`, because that is what a client's
/// error handling keys on.
fn answer(outcome: &Outcome) -> Response {
    let body = |state: &str, extra: serde_json::Value| {
        let mut value = serde_json::json!({ "state": state });
        if let (Some(map), Some(more)) = (value.as_object_mut(), extra.as_object()) {
            map.extend(more.clone());
        }
        value.to_string()
    };
    match outcome {
        Outcome::Ran(Ok(said)) => Response::json(
            200,
            body("ran", serde_json::json!({ "ok": true, "said": said })),
        ),
        Outcome::Replayed(Ok(said)) => Response::json(
            200,
            body("replayed", serde_json::json!({ "ok": true, "said": said })),
        ),
        Outcome::Ran(Err(why)) => Response::json(
            409,
            body("ran", serde_json::json!({ "ok": false, "error": why })),
        ),
        Outcome::Replayed(Err(why)) => Response::json(
            409,
            body("replayed", serde_json::json!({ "ok": false, "error": why })),
        ),
        // A third answer to "what did the warden do", and the one the first version could not give:
        // it put the operation to a person and the answer was no. `ok: false` and 409 keep a client
        // that reads only those two on exactly the path it was on before — what is new is that the
        // state is not `ran`, and that asking again asks a person again rather than replaying this.
        Outcome::Refused(why) => Response::json(
            409,
            body("refused", serde_json::json!({ "ok": false, "error": why })),
        ),
        // Not an error and not a success: the honest answer to "did it happen?" is that nobody
        // knows, and a client that treats this as failure retries a destroy.
        Outcome::Undecided { started_at } => Response::json(
            409,
            body("undecided", serde_json::json!({ "started_at": started_at })),
        ),
        Outcome::Unknown => Response::json(
            410,
            body(
                "unknown",
                serde_json::json!({
                    "error": "this operation is older than the warden's retention window, so its \
                              outcome is not recoverable. It was not run on this request, because \
                              the host still looks the way it would leave it; if that changes, \
                              the same request is put to a person as new"
                }),
            ),
        ),
    }
}

/// The port skein's client asks when `$SKEIN_WARDEN` says nothing.
///
/// Here as well as in `warden_client` because the two crates deliberately do not depend on each
/// other (`tools/module-check.py` asserts it) — they agree by a constant each, and by the test below
/// that would fail if they stopped.
pub const WHERE_SKEIN_LOOKS: u16 = 7879;

/// Whether an interface is a Docker bridge, by the only two names one can have: `docker0` is the
/// default bridge, and a user-defined network gets `br-<id>`.
///
/// A name test rather than a subnet test on purpose. `172.16.0.0/12` is a private range Docker
/// happens to allocate from and a corporate VPN may hand out too, so a subnet rule would widen the
/// bind onto somebody's office network the day their VPN changed — which is the exact outcome
/// this whole derivation exists to avoid.
fn is_docker_bridge(iface: &str) -> bool {
    iface == "docker0" || iface.starts_with("br-")
}

/// The host's own addresses on its Docker bridges — the interface a sandbox reaches it on, and
/// nothing else.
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
        if let (true, Some(dest), Some(mask)) = (is_docker_bridge(iface), word(dest), word(mask)) {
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
/// step, and this warden's start line then says what skein needs to find it.
pub fn could_not_listen(port: u16, wanted: &str, why: &str) -> String {
    format!(
        "could not listen on port {port} at {wanted}: {why}. If another skein-warden already holds \
         it, that one is serving and this one is not needed; otherwise start this one with \
         SKEIN_WARDEN_PORT set to a free port, and its start line says what skein needs to find it"
    )
}

/// Where the warden listens: loopback, and the host's own address on each Docker bridge. Never
/// `0.0.0.0` — see the module note for the decision and who made it.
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
            store: Store::new(dir.join("outcomes"), Duration::from_secs(3600)),
            log: Log::new(dir.join("warden.jsonl")),
            approver: Box::new(Unattended),
            doorway: Doorway::new(),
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

    /// An `sbx` with a host behind it: `create` makes a sandbox, `rm` removes one, and `ls` lists
    /// what is there — so a test can destroy a fleet and find it gone, which a script that only
    /// prints `made` cannot show (SKEIN-1493).
    ///
    /// The host is the directory `dir/host`, one empty file per sandbox, so a test arranges the
    /// world by touching a file and reads it by looking. Only `create` and `rm` are written to
    /// `dir/sbx-ran`: those are the executions a test counts, and a listing is not one. A file
    /// named `dir/unreadable` makes `ls` fail the way a daemon that is not answering does.
    ///
    /// Written with `replace` rather than `format!`, because the script is mostly braces. Every
    /// path is this test's own directory spelled out, and the name is `${3:?}` — a script that
    /// removes a file must not be able to name anything else when an argument is missing. The
    /// paths are quoted for the `ThreadId(n)` `scratch` once put in them — see the replay test.
    #[cfg(feature = "create")]
    fn sbx_with_a_host(dir: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir.join("host")).unwrap();
        let script = r#"#!/bin/sh
case "$1" in
  ls)
    [ -e '@DIR@/unreadable' ] && { echo 'the daemon is not answering' >&2; exit 1; }
    sep=''
    printf '['
    for f in '@DIR@/host'/*; do
      [ -e "$f" ] || continue
      printf '%s{"name":"%s"}' "$sep" "${f##*/}"
      sep=','
    done
    printf ']\n'
    ;;
  create) echo "$@" >> '@DIR@/sbx-ran'; : > '@DIR@/host/'"${3:?}"; echo made ;;
  rm) echo "$@" >> '@DIR@/sbx-ran'; rm -f '@DIR@/host/'"${3:?}"; echo removed ;;
  *) echo "this sbx does not know $1" >&2; exit 2 ;;
esac
"#
        .replace("@DIR@", &dir.display().to_string());
        let fake = dir.join("sbx");
        std::fs::write(&fake, script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Every endpoint, including the two that only report, refuses a caller it cannot recognise.
    ///
    /// The narrow bind is the boundary today; this is what survives it widening at 4c, when skein is
    /// inside the sandbox and reaches the warden by the same address a box would. The reporting
    /// endpoints are in the test on purpose: "it only tells you things" is how an endpoint ends up
    /// outside a check, and what `/v1/fleet` tells you is what this host is running.
    ///
    /// **The list below is every route [`Warden::route`] matches, and that is the assertion.** It
    /// enumerated four while the router answered five: `/v1/unpublish` — the third doer, added
    /// after this test was written — was the one endpoint no assertion here ever reached. The
    /// guard is placed before the path is looked at, so it covered `unpublish` the whole time; what
    /// was missing was any evidence of it, which is the same gap SKEIN-607 found in the prose.
    #[test]
    fn a_caller_it_cannot_recognise_gets_nothing_at_all() {
        let dir = scratch("unknown");
        let warden = warden(&dir);
        let known = held_by(warden.secret.where_().parent().unwrap());
        for (method, path, body) in [
            ("GET", "/v1/fleet", ""),
            ("POST", "/v1/audit", r#"{"what":"x","reported_by":"skein"}"#),
            ("POST", "/v1/create", r#"{"operation":"o","sandbox":"s"}"#),
            ("POST", "/v1/destroy", r#"{"operation":"o","sandbox":"s"}"#),
            ("POST", "/v1/publish", r#"{"operation":"o","sandbox":"s"}"#),
            (
                "POST",
                "/v1/unpublish",
                r#"{"operation":"o","sandbox":"s"}"#,
            ),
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
        // And the doorway is not spent by any of that: a caller that was never going to be approved
        // must not be able to use up the one operation a person can be asked about (§8.5).
        let said = ask(
            &warden,
            "POST",
            "/v1/create",
            r#"{"operation":"o","sandbox":"s"}"#,
        );
        assert_ne!(
            said.code, 429,
            "the refused callers spent the doorway, so a flood wins by refusal what it could not \
             win by approval: {}",
            said.body
        );
    }

    /// **An undecided answer carries the exact way out** (SKEIN-1497). The counterfactual is the
    /// reply going back to `answer`, which has no `recovery`; the `rm` target is then not named.
    #[cfg(feature = "destroy")]
    #[test]
    fn an_undecided_operation_is_answered_with_its_recovery() {
        let dir = scratch("undecided-recovery");
        let warden = warden(&dir);
        let outcomes = dir.join("outcomes");
        std::fs::create_dir_all(&outcomes).unwrap();
        let record = outcomes.join("op-stuck.json");
        std::fs::write(
            &record,
            format!(
                r#"{{"started_at":"{}","finished_at":"","outcome":null,"forgotten":false,"stage":"running"}}"#,
                chrono::Utc::now().to_rfc3339()
            ),
        )
        .unwrap();
        let said = ask(
            &warden,
            "POST",
            "/v1/destroy",
            r#"{"operation":"op-stuck","sandbox":"skein-fleet"}"#,
        );
        assert_eq!(said.code, 409, "{}", said.body);
        let body: serde_json::Value = serde_json::from_str(&said.body).unwrap();
        assert_eq!(body["state"], "undecided");
        let recovery = body["recovery"].as_str().unwrap_or_default();
        assert!(
            recovery.contains(&format!("rm '{}'", record.display())),
            "the way out does not name the record: {recovery}"
        );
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
            store: Store::new(dir.join("outcomes"), Duration::from_secs(3600)),
            log: Log::new(dir.join("warden.jsonl")),
            approver: Box::new(Unattended),
            doorway: Doorway::new(),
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

    /// Every endpoint, over a real socket, and the capability list the running warden reports.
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

    /// A warden asked for port 0 listens on ONE port on every address it binds (SKEIN-1854).
    ///
    /// `127.0.0.2` stands in for a bridge: every `127/8` address is loopback on Linux, so it binds
    /// on a test box with no Docker bridge. **What would make this fail**: binding each further
    /// address on the port asked for (0) rather than the port loopback got hands it a second
    /// ephemeral port, and the set of ports below has two members.
    #[test]
    fn a_warden_asked_for_port_0_listens_on_one_port_across_every_address() {
        let listeners = bind_on(0, &[Ipv4Addr::new(127, 0, 0, 2)]).unwrap();
        let addrs: Vec<SocketAddr> = listeners.iter().map(|l| l.local_addr().unwrap()).collect();
        assert_eq!(addrs.len(), 2, "{addrs:?}");
        assert_eq!(addrs[1].ip(), Ipv4Addr::new(127, 0, 0, 2), "{addrs:?}");
        assert_ne!(addrs[0].port(), 0, "{addrs:?}");
        let ports: std::collections::BTreeSet<u16> = addrs.iter().map(|a| a.port()).collect();
        assert_eq!(ports.len(), 1, "one port across every address: {addrs:?}");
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
    fn a_running_warden_answers_on_loopback_and_says_what_it_can_do() {
        let _env = crate::env_lock();
        let dir = scratch("live");
        let listeners = bind(0).expect("bind");
        // Loopback is first and is the one this test speaks to. What every listener must NOT be is
        // unspecified: `0.0.0.0` is the one address the owner ruled out, and it is also the
        // one-character change that would make the rest of this file pass while putting `sbx rm -f`
        // on whatever network the laptop is attached to.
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
        let can: Vec<String> = serde_json::from_value(seen["capabilities"].clone()).unwrap();
        assert_eq!(
            can,
            capability::linked()
                .iter()
                .map(|c| c.name().to_string())
                .collect::<Vec<_>>(),
            "what it says it can do must be what it was built with"
        );
    }

    /// A doer that is here refuses, because nobody can approve it yet — and the refusal is a 409
    /// naming the missing surface, not a 404 or a 500.
    #[test]
    #[cfg(all(feature = "create", feature = "destroy"))]
    fn a_doer_with_no_approval_surface_refuses_and_says_so() {
        let dir = scratch("refuse");
        let w = warden(&dir);
        let refused = ask(
            &w,
            "POST",
            "/v1/create",
            // The argv skein really sends — `sbx create [flags] AGENT PATH [PATH...]`. A fixture
            // carrying only the tail of one is what let the warden prepend a second verb and a
            // second name to every create unnoticed (SKEIN-456).
            &format!(
                r#"{{"operation":"op-1","sandbox":"skein-fleet","args":[{}]}}"#,
                r#""create","--name","skein-fleet","-m","26g","--cpus","7","shell","/h/.skein""#
            ),
        );
        assert_eq!(refused.code, 409, "{}", refused.body);
        assert!(
            refused.body.contains("no approval surface"),
            "{}",
            refused.body
        );

        // And it is in the log, both halves: what was asked and what was decided.
        let raw = std::fs::read_to_string(w.log.path()).unwrap();
        assert!(
            raw.contains("\"asked\"") && raw.contains("\"refused\""),
            "{raw}"
        );
        // **`refused`, and not `settled`.** `settled` is written with `describe`, which renders a
        // doer's `Err` as "ran and failed" — so the log said a create had run and failed on a host
        // where nobody could approve one and `sbx` was never invoked. The one log that exists to
        // settle an argument was the one asserting the thing that did not happen.
        assert!(
            !raw.contains("\"settled\"") && !raw.contains("ran and failed"),
            "an operation that never reached its command was recorded as one that ran: {raw}"
        );
    }

    /// Asking twice: answered when it **ran**, put to a person again when it did **not**.
    ///
    /// The two halves are one test because each is worthless alone. The permitted case first — an
    /// approved operation reaches `sbx` exactly once however many times it is asked for, which is
    /// §8.2 and the only reason the operation id exists. Then the refused case, which used to be
    /// answered from the record for thirty days: the same argv, sandbox and environment always
    /// derive the same id (`skein::warden_client::operation_id_with_env`), so one mistyped id at
    /// the terminal — or one warden started under a supervisor, where there is no terminal at all
    /// and every doer refuses — took that operation off the table until an argument changed.
    ///
    /// **Executions are counted, not states.** A test that read only the reply bodies would pass
    /// against a warden that ran the command twice and recorded it once, which is the failure that
    /// matters: a fleet created twice, or destroyed twice. So `sbx` is a script on `PATH` that
    /// appends a line, and the assertion is the number of lines.
    ///
    /// **And the `sbx` has a host behind it** ([`sbx_with_a_host`]), because the replay is no
    /// longer unconditional (SKEIN-1493): the retry is answered from the record *because the
    /// sandbox the create made is still there*. What happens when it is not is the next test.
    #[test]
    #[cfg(feature = "create")]
    fn a_retry_is_replayed_when_it_ran_and_re_asked_when_nobody_approved_it() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        // $PATH decides what every spawn in this process resolves to, and sibling tests hold this
        // lock for the same reason (SKEIN-307).
        let _env = crate::env_lock();
        let dir = scratch("replay");
        std::fs::create_dir_all(&dir).unwrap();
        let ran = dir.join("sbx-ran");
        // Its paths are quoted: `scratch` once put a `ThreadId(n)` in them, and an unquoted `(` is
        // a syntax error the shell reports as exit 2 — which arrives here as a doer that ran and
        // failed, and would have been read as one that was refused.
        sbx_with_a_host(&dir);
        let real = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{real}", dir.display()));

        struct Counting {
            calls: AtomicUsize,
            answer: Result<(), String>,
        }
        impl Approver for Counting {
            fn approve(&self, _: &doer::Request, _: &str) -> Result<(), String> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                self.answer.clone()
            }
        }
        struct Shared(Arc<Counting>);
        impl Approver for Shared {
            fn approve(&self, r: &doer::Request, what: &str) -> Result<(), String> {
                self.0.approve(r, what)
            }
        }
        let warden_saying = |name: &str, counted: &Arc<Counting>| Warden {
            store: Store::new(dir.join(name).join("outcomes"), Duration::from_secs(3600)),
            log: Log::new(dir.join(name).join("warden.jsonl")),
            approver: Box::new(Shared(Arc::clone(counted))),
            doorway: Doorway::new(),
            secret: crate::secret::Secret::kept_in(&dir.join(name)),
        };
        let body = |op: &str| {
            format!(
                r#"{{"operation":"{op}","sandbox":"skein-fleet","args":[{}]}}"#,
                r#""create","--name","skein-fleet","-m","26g","--cpus","7","shell","/h/.skein""#
            )
        };

        // **Approved.** It runs, and the retry is answered rather than obeyed.
        let yes = Arc::new(Counting {
            calls: AtomicUsize::new(0),
            answer: Ok(()),
        });
        let w = warden_saying("yes", &yes);
        let first = ask(&w, "POST", "/v1/create", &body("op-ran"));
        let again = ask(&w, "POST", "/v1/create", &body("op-ran"));
        assert!(
            first.body.contains(r#""state":"ran""#) && first.code == 200,
            "an approved create must run: {}",
            first.body
        );
        assert!(
            again.body.contains(r#""state":"replayed""#),
            "a retry of something that ran must be answered from the record, and say so: {}",
            again.body
        );
        assert_eq!(yes.calls.load(Ordering::SeqCst), 1, "asked twice");
        assert_eq!(
            std::fs::read_to_string(&ran)
                .unwrap_or_default()
                .lines()
                .count(),
            1,
            "the privileged command ran a second time for a retry — which is a fleet created twice"
        );

        // **Refused.** Nothing ran, so there is nothing to replay, and the person is asked again.
        let no = Arc::new(Counting {
            calls: AtomicUsize::new(0),
            answer: Err("the person said no".into()),
        });
        let w = warden_saying("no", &no);
        let once = ask(&w, "POST", "/v1/create", &body("op-refused"));
        let twice = ask(&w, "POST", "/v1/create", &body("op-refused"));
        std::env::set_var("PATH", real);

        for said in [&once, &twice] {
            assert_eq!(said.code, 409, "{}", said.body);
            assert!(
                said.body.contains(r#""state":"refused""#),
                "a refusal is neither a run nor a replay, and the state has to say which: {}",
                said.body
            );
        }
        assert!(
            !twice.body.contains("replayed"),
            "a refusal was answered from the record: {}",
            twice.body
        );
        assert_eq!(
            no.calls.load(Ordering::SeqCst),
            2,
            "asking again was answered with the old refusal instead of being put to a person — \
             which is the same id for thirty days after one mistyped confirmation"
        );
        assert_eq!(
            std::fs::read_to_string(&ran)
                .unwrap_or_default()
                .lines()
                .count(),
            1,
            "a refused create reached `sbx`"
        );
    }

    /// **A fleet destroyed, recreated with the same arguments and destroyed again is asked for and
    /// run every time** (SKEIN-1493).
    ///
    /// The id is derived from the work, so both destroys carry one id and both creates another.
    /// The record of the first used to answer the second: a resize was told "destroyed" with nobody
    /// asked and `sbx` never run, and skein went on believing a standing fleet was gone. Now a
    /// finished record answers only while the host is as it left it (`doer::undone`).
    ///
    /// **Three things are counted at every step, and each catches a different wrong warden**: the
    /// approvals asked for (a warden that ran without asking), the lines `sbx` wrote (a warden that
    /// said `ran` and ran nothing), and the reply's `state`. And the retries are in the same test
    /// as the repeats on purpose — the fix that makes every repeat run is also the one that makes
    /// every retry run, and only the two together say the host is what decides.
    ///
    /// What makes each part fail, named:
    /// * `holds` in `Warden::doer` answering `Ok(true)` whatever `undone` found — the second
    ///   destroy is `replayed`, and the count of approvals stays at 2;
    /// * the same closure answering `Ok(false)` for `Ok(None)` — the first retry is asked again;
    /// * its `Err` arm answering `Ok(true)` — the request on an unreadable host is `replayed`;
    /// * the `superseded` line not being written — the count of them is 0.
    #[test]
    #[cfg(all(feature = "create", feature = "destroy"))]
    fn a_fleet_destroyed_recreated_and_destroyed_again_is_asked_and_run_every_time() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        // $PATH decides what every spawn in this process resolves to, and `$SKEIN_WARDEN_LS_CMD`
        // — which would answer the listing instead of this test's `sbx` — is set and removed by
        // siblings under the same lock (SKEIN-307).
        let _env = crate::env_lock();
        let dir = scratch("twice");
        std::fs::create_dir_all(&dir).unwrap();
        sbx_with_a_host(&dir);
        let fleet = dir.join("host").join("skein-fleet");
        // The fleet exists to begin with: a destroy is being asked of something.
        std::fs::write(&fleet, b"").unwrap();
        let real = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{real}", dir.display()));

        struct Counting(AtomicUsize);
        impl Approver for Counting {
            fn approve(&self, _: &doer::Request, _: &str) -> Result<(), String> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }
        struct Shared(Arc<Counting>);
        impl Approver for Shared {
            fn approve(&self, r: &doer::Request, what: &str) -> Result<(), String> {
                self.0.approve(r, what)
            }
        }
        let approvals = Arc::new(Counting(AtomicUsize::new(0)));
        let w = Warden {
            store: Store::new(dir.join("outcomes"), Duration::from_secs(3600)),
            log: Log::new(dir.join("warden.jsonl")),
            approver: Box::new(Shared(Arc::clone(&approvals))),
            doorway: Doorway::new(),
            secret: crate::secret::Secret::kept_in(&dir),
        };
        // One body per verb, used every time: the same arguments, so the same id, which is what
        // `skein::warden_client` sends for the same work.
        let destroy = r#"{"operation":"destroy-skein-fleet-1","sandbox":"skein-fleet"}"#;
        let create = r#"{"operation":"create-skein-fleet-1","sandbox":"skein-fleet",
            "args":["create","--name","skein-fleet","-m","26g","--cpus","7","shell","/h/.skein"]}"#;
        let ran = |verb: &str| {
            std::fs::read_to_string(dir.join("sbx-ran"))
                .unwrap_or_default()
                .lines()
                .filter(|l| l.split(' ').next() == Some(verb))
                .count()
        };
        // (approvals so far, `sbx rm` so far, `sbx create` so far)
        let counts = || (approvals.0.load(Ordering::SeqCst), ran("rm"), ran("create"));
        let state = |said: &Response| {
            serde_json::from_str::<serde_json::Value>(&said.body)
                .ok()
                .and_then(|v| v["state"].as_str().map(str::to_string))
                .unwrap_or_default()
        };

        // The first destroy, and its retry — the caller whose reply was lost.
        let said = ask(&w, "POST", "/v1/destroy", destroy);
        assert_eq!(
            (said.code, state(&said).as_str()),
            (200, "ran"),
            "{}",
            said.body
        );
        assert_eq!(counts(), (1, 1, 0));
        assert!(!fleet.exists(), "the fake sbx did not remove the sandbox");
        let said = ask(&w, "POST", "/v1/destroy", destroy);
        assert_eq!(
            state(&said),
            "replayed",
            "a retry of a destroy whose sandbox is gone must be answered from the record: {}",
            said.body
        );
        assert_eq!(
            counts(),
            (1, 1, 0),
            "a retry was asked for, or run, a second time"
        );

        // The fleet is made again, and that has a retry too.
        let said = ask(&w, "POST", "/v1/create", create);
        assert_eq!(
            (said.code, state(&said).as_str()),
            (200, "ran"),
            "{}",
            said.body
        );
        assert_eq!(counts(), (2, 1, 1));
        assert!(fleet.exists(), "the fake sbx did not make the sandbox");
        let said = ask(&w, "POST", "/v1/create", create);
        assert_eq!(state(&said), "replayed", "{}", said.body);
        assert_eq!(
            counts(),
            (2, 1, 1),
            "a retry was asked for, or run, a second time"
        );

        // **The second destroy**: the same id as the first, whose record is still there and says
        // it succeeded. The sandbox is standing, so that record is not about this fleet.
        let said = ask(&w, "POST", "/v1/destroy", destroy);
        assert_eq!(
            (said.code, state(&said).as_str()),
            (200, "ran"),
            "the second destroy of a fleet was answered from the record of the first — skein is \
             told it is gone and it is standing: {}",
            said.body
        );
        assert_eq!(
            counts(),
            (3, 2, 1),
            "the second destroy must be put to a person and must reach `sbx`"
        );
        assert!(!fleet.exists());

        // **And the second create**, with the arguments of the first.
        let said = ask(&w, "POST", "/v1/create", create);
        assert_eq!(
            (said.code, state(&said).as_str()),
            (200, "ran"),
            "a fleet recreated with the same arguments was answered from the record of the last \
             create — skein is told it exists and there is none: {}",
            said.body
        );
        assert_eq!(counts(), (4, 2, 2));
        assert!(fleet.exists());

        // Each record that stopped being the answer says so in the log, because the record itself
        // is gone and this line is what is left to explain two `settled` lines under one id.
        let log = std::fs::read_to_string(dir.join("warden.jsonl")).unwrap_or_default();
        assert_eq!(
            log.matches(r#""what":"superseded""#).count(),
            2,
            "a retired record left no line saying why:\n{log}"
        );

        // **A host that cannot be read.** The fleet is standing and the destroy on record
        // succeeded, so a warden that could look would ask. One that cannot does neither thing.
        std::fs::write(dir.join("unreadable"), b"").unwrap();
        let said = ask(&w, "POST", "/v1/destroy", destroy);
        std::env::set_var("PATH", real);
        assert_eq!(said.code, 409, "{}", said.body);
        assert!(
            said.body.contains("could not be checked") && !said.body.contains("replayed"),
            "a destroy was answered from a record nobody could check against the host: {}",
            said.body
        );
        assert_eq!(
            counts(),
            (4, 2, 2),
            "a request on a host nobody could read was asked for, or run"
        );
    }

    /// **A log that cannot be written does not stop an approved command, and does not go unsaid.**
    ///
    /// The owner's decision (SKEIN-554, 2026-09-15): the command still runs, and the person is told
    /// it went unrecorded — so the failure has to leave in the reply, not on the warden's stderr.
    /// Every site in `Warden::doer` that writes a line is driven here, because a warning that
    /// appeared only on a run would be the same silent drop for a refusal: an `asked` line is as
    /// missing from a 409 as a `settled` line is from a 200.
    ///
    /// The log is a **directory where the file should be**. `open` refuses that with `EISDIR` for
    /// every uid, root included, so this is unwritable whoever runs the suite — a read-only
    /// directory would not be, because root writes through a mode.
    ///
    /// `sbx` is a script that counts itself, as in the replay test above: "it ran" is asserted on
    /// the executions, not on a state string a warden could print without running anything.
    #[test]
    #[cfg(feature = "create")]
    fn an_operation_whose_log_cannot_be_written_still_runs_and_its_reply_says_so() {
        use std::os::unix::fs::PermissionsExt;

        // $PATH decides what every spawn in this process resolves to (SKEIN-307).
        let _env = crate::env_lock();
        let dir = scratch("unrecorded");
        std::fs::create_dir_all(&dir).unwrap();
        let ran = dir.join("sbx-ran");
        let fake = dir.join("sbx");
        std::fs::write(
            &fake,
            format!("#!/bin/sh\necho \"$@\" >> '{}'\necho made\n", ran.display()),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let real = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{real}", dir.display()));

        /// Yes to an id beginning `op-yes`, no to anything else — one warden, both answers.
        struct ByName;
        impl Approver for ByName {
            fn approve(&self, r: &doer::Request, _: &str) -> Result<(), String> {
                match r.operation.starts_with("op-yes") {
                    true => Ok(()),
                    false => Err("the person said no".into()),
                }
            }
        }
        let logging_to = |name: &str, log: std::path::PathBuf| Warden {
            store: Store::new(dir.join(name).join("outcomes"), Duration::from_secs(3600)),
            log: Log::new(log),
            approver: Box::new(ByName),
            doorway: Doorway::new(),
            secret: crate::secret::Secret::kept_in(&dir.join(name)),
        };
        let body = |op: &str| {
            format!(
                r#"{{"operation":"{op}","sandbox":"skein-fleet","args":[{}]}}"#,
                r#""create","--name","skein-fleet","-m","26g","--cpus","7","shell","/h/.skein""#
            )
        };
        let runs = || {
            std::fs::read_to_string(&ran)
                .unwrap_or_default()
                .lines()
                .count()
        };

        // Permitted first: a log that CAN be written adds nothing, or the field's presence would
        // tell a caller nothing.
        let fine = logging_to("fine", dir.join("fine").join("audit.jsonl"));
        let written = ask(&fine, "POST", "/v1/create", &body("op-yes-fine"));
        let ran_with_a_log = runs();

        let wall = dir.join("walled").join("audit.jsonl");
        std::fs::create_dir_all(&wall).unwrap();
        let walled = logging_to("walled", wall.clone());
        let approved = ask(&walled, "POST", "/v1/create", &body("op-yes-walled"));
        let ran_without_one = runs();
        let said_no = ask(&walled, "POST", "/v1/create", &body("op-no"));
        // The doorway, held by an operation in front of a person — the 429 path.
        let holding = walled.doorway.enter("op-held");
        assert!(holding.is_ok(), "the doorway was not free to hold");
        let turned_away = ask(&walled, "POST", "/v1/create", &body("op-yes-door"));
        drop(holding);
        // The store unable to answer — the 409 that comes from an unreadable record, not a person.
        // Made here rather than trusted to exist: a warden that refused at `asked` never reaches the
        // store, and this write would then fail before the assertion it is here to serve.
        std::fs::create_dir_all(dir.join("walled").join("outcomes")).unwrap();
        std::fs::write(
            dir.join("walled").join("outcomes").join("op-yes-torn.json"),
            b"{\"started_at\": ",
        )
        .unwrap();
        let unreadable = ask(&walled, "POST", "/v1/create", &body("op-yes-torn"));
        let ran_at_the_end = runs();
        std::env::set_var("PATH", real);

        let unrecorded = |said: &Response| -> Vec<String> {
            serde_json::from_str::<serde_json::Value>(&said.body)
                .ok()
                .and_then(|v| v.get("unrecorded").cloned())
                .and_then(|u| serde_json::from_value(u).ok())
                .unwrap_or_default()
        };

        assert_eq!(written.code, 200, "{}", written.body);
        assert_eq!(ran_with_a_log, 1, "the control create never ran");
        assert!(
            !written.body.contains("unrecorded"),
            "a reply whose every line was written carries the warning anyway, so its presence \
             tells a caller nothing: {}",
            written.body
        );

        assert!(
            approved.code == 200 && approved.body.contains(r#""state":"ran""#),
            "an approved create whose log cannot be written must still run (SKEIN-554): {}",
            approved.body
        );
        assert_eq!(
            ran_without_one, 2,
            "the reply said `ran` and `sbx` was not run — or it was refused for the log"
        );
        let missing = unrecorded(&approved);
        assert_eq!(
            missing.len(),
            2,
            "a run writes `asked` and `settled`; neither was written, and the reply must say so \
             for each: {}",
            approved.body
        );
        for why in &missing {
            assert!(
                why.contains(&wall.display().to_string()),
                "an entry has to name where the record should have been: {why}"
            );
        }

        for (what, said, code) in [
            ("a person's refusal", &said_no, 409),
            ("the doorway", &turned_away, 429),
            ("an unreadable outcome record", &unreadable, 409),
        ] {
            assert_eq!(said.code, code, "{what}: {}", said.body);
            assert_eq!(
                unrecorded(said).len(),
                2,
                "{what} wrote `asked` and `refused` into a log that cannot take them, and its \
                 reply does not say so: {}",
                said.body
            );
        }
        assert_eq!(
            ran_at_the_end, 2,
            "a request that was refused reached `sbx` because its log was unwritable"
        );
    }

    /// An approver that records what it was shown and always says no.
    ///
    /// Refusing rather than approving on purpose: these tests are about what reaches the prompt, and
    /// a doer that went on to run `sbx` would be testing the host's `PATH` as well.
    #[cfg(all(feature = "create", feature = "destroy"))]
    struct Watching(std::sync::Mutex<Vec<String>>);
    #[cfg(all(feature = "create", feature = "destroy"))]
    impl Approver for Watching {
        fn approve(&self, _: &doer::Request, what: &str) -> Result<(), String> {
            self.0.lock().unwrap().push(what.to_string());
            Err("not today".into())
        }
    }

    #[cfg(all(feature = "create", feature = "destroy"))]
    fn watched(dir: &std::path::Path, seen: &Arc<Watching>) -> Warden {
        struct Shared(Arc<Watching>);
        impl Approver for Shared {
            fn approve(&self, r: &doer::Request, what: &str) -> Result<(), String> {
                self.0.approve(r, what)
            }
        }
        Warden {
            store: Store::new(dir.join("outcomes"), Duration::from_secs(3600)),
            log: Log::new(dir.join("warden.jsonl")),
            approver: Box::new(Shared(Arc::clone(seen))),
            doorway: Doorway::new(),
            secret: crate::secret::Secret::kept_in(dir),
        }
    }

    /// The environment is an allow-list per verb, and what survives it is on the screen.
    ///
    /// **The environment decides what runs, and the argv does not say so.** `doer::run` spells the
    /// program as the literal `"sbx"` — a relative name — and Rust resolves a relative program
    /// through the `PATH` set on the `Command`, so a request could choose which binary the host uid
    /// executed while the approval still read `sbx rm -f skein-fleet`. `destroy` and `unpublish`
    /// did not render the environment at all, which made it invisible as well as unfiltered.
    ///
    /// Both halves are asserted, in this order: the key skein really sends is accepted **and shown**
    /// (`skein::fleet::create_env` returns `DOCKER_SANDBOXES_ROOT_SIZE` or nothing), and the ones it
    /// never sends are refused before a person is troubled at all.
    #[test]
    #[cfg(all(feature = "create", feature = "destroy"))]
    fn only_the_environment_a_verb_has_a_use_for_reaches_it_and_a_person_sees_that_one() {
        let dir = scratch("env");
        let seen = Arc::new(Watching(std::sync::Mutex::new(Vec::new())));
        let w = watched(&dir, &seen);
        let create = |env: &str| {
            format!(
                r#"{{"operation":"op-e","sandbox":"skein-fleet","args":[{}],"env":{env}}}"#,
                r#""create","--name","skein-fleet","-m","26g","shell","/h/.skein""#
            )
        };

        // Permitted, first — a refusal test against something that was never allowed proves nothing.
        let allowed = ask(
            &w,
            "POST",
            "/v1/create",
            &create(r#"[["DOCKER_SANDBOXES_ROOT_SIZE","200g"]]"#),
        );
        assert_eq!(allowed.code, 409, "{}", allowed.body);
        let shown = seen.0.lock().unwrap().clone();
        assert_eq!(
            shown.len(),
            1,
            "the create never reached a person: {shown:?}"
        );
        assert!(
            shown[0].contains("DOCKER_SANDBOXES_ROOT_SIZE=200g sbx create"),
            "the size a fleet is created at is most of what that command does, and it has to be in \
             front of the person approving it: {}",
            shown[0]
        );

        // And the ones that decide what `sbx` even is — then `GH_TOKEN` and `HOME`, which decide
        // nothing of the sort and are the assertions that tell an allow-list from a deny-list. A
        // list of the four dangerous names would refuse every key above and pass these two, and it
        // is these two that a caller sends without looking like an attack: skein holds a GitHub
        // token and reads `$HOME` on every path it has, so either arriving here reads as plumbing.
        // The rule is that a key the warden has no use for does not reach a privileged command,
        // whether or not anyone has thought of what it could do.
        for key in [
            "PATH",
            "LD_PRELOAD",
            "DOCKER_HOST",
            "DOCKER_CONFIG",
            "GH_TOKEN",
            "HOME",
        ] {
            let refused = ask(
                &w,
                "POST",
                "/v1/create",
                &create(&format!(r#"[["{key}","/tmp/mine"]]"#)),
            );
            assert_eq!(refused.code, 400, "{key} was accepted: {}", refused.body);
            assert!(
                refused.body.contains(key),
                "the refusal has to name the key, or an operator cannot fix it: {}",
                refused.body
            );
        }

        // `destroy` takes none at all: `sbx rm -f` reads nothing from the environment, and skein
        // sends it none (`Warden::destroy` passes `&[]`). A shared list would have handed destroy a
        // key it has no use for, which is a smaller version of the same accident.
        let destroy = ask(
            &w,
            "POST",
            "/v1/destroy",
            r#"{"operation":"op-d","sandbox":"skein-fleet",
                "env":[["DOCKER_SANDBOXES_ROOT_SIZE","200g"]]}"#,
        );
        assert_eq!(destroy.code, 400, "{}", destroy.body);
        assert!(
            destroy.body.contains("carries none at all"),
            "{}",
            destroy.body
        );

        // A key given twice: allowed both times, rendered both times, and `Command::envs` takes the
        // last. The same failure `argv_create` refuses two `--name`s for — a person reading the
        // line from the left approves a value that will not be the one in effect.
        let twice = ask(
            &w,
            "POST",
            "/v1/create",
            &create(
                r#"[["DOCKER_SANDBOXES_ROOT_SIZE","20g"],["DOCKER_SANDBOXES_ROOT_SIZE","900g"]]"#,
            ),
        );
        assert_eq!(twice.code, 400, "{}", twice.body);
        assert!(twice.body.contains("given twice"), "{}", twice.body);

        // Nobody was asked about any of the refused ones.
        assert_eq!(
            seen.0.lock().unwrap().len(),
            1,
            "a request the warden was going to refuse still spent a person's attention"
        );
    }

    /// **An approval that could not be read to the end is refused before anybody is shown it.**
    ///
    /// `MOST_ARGS` and `LONGEST_VALUE` are per item, and per-item bounds multiply: the request
    /// below satisfies both with room to spare — sixteen arguments where 128 are allowed, each a
    /// quarter of `LONGEST_VALUE` — and still renders a `will run` line twice the size of the whole
    /// screen a person is supposed to read. Every byte of it passes `readable`, so this is not a
    /// control-character question; it is ordinary text at a size that defeats reading.
    ///
    /// It also fits inside `wire::MAX_BODY`, asserted below, because that transport cap was the
    /// only thing standing here before `LONGEST_APPROVAL` and this test would otherwise be
    /// measuring it by accident.
    ///
    /// Two things are asserted beyond the refusal itself. The message **names the actual size and
    /// the cap**, because "too long" without a number is a refusal an operator cannot act on. And
    /// **nobody was prompted**: the bound is in `vetted`, which runs before the audit entry, before
    /// the doorway and before the store, so an unreadable approval costs no attention and does not
    /// spend §8.5's one outstanding slot.
    #[cfg(all(feature = "create", feature = "destroy"))]
    #[test]
    fn an_approval_too_long_to_read_is_refused_though_every_argument_is_within_its_own_bound() {
        let dir = scratch("approval-too-long");
        let seen = Arc::new(Watching(std::sync::Mutex::new(Vec::new())));
        let w = watched(&dir, &seen);

        let mut argv = vec!["create".to_string(), "--name".into(), "skein-fleet".into()];
        argv.extend(std::iter::repeat_n("m".repeat(1024), 16));
        assert!(
            argv.len() <= MOST_ARGS && argv.iter().all(|a| a.len() <= LONGEST_VALUE),
            "the request has to pass the per-item bounds, or it proves nothing about the total"
        );

        let op = doer::Request {
            operation: "op-toolong".into(),
            sandbox: "skein-fleet".into(),
            args: argv.clone(),
            env: Vec::new(),
        };
        let would_be = crate::approval::prompt(
            &op,
            &doer::described(&op, capability::Capability::Create).expect("a resolvable create"),
        )
        .len();
        assert!(
            would_be > LONGEST_APPROVAL,
            "{would_be} bytes is not over the cap, so this request does not test it"
        );

        let body = serde_json::json!({
            "operation": op.operation,
            "sandbox": op.sandbox,
            "args": argv,
            "env": [],
        })
        .to_string();
        assert!(
            body.len() < crate::wire::MAX_BODY,
            "the body must be one the wire accepts ({} of {}), or the refusal under test is the \
             transport's and not this one",
            body.len(),
            crate::wire::MAX_BODY
        );

        let said = ask(&w, "POST", "/v1/create", &body);
        assert_eq!(said.code, 400, "{}", said.body);
        assert!(
            said.body.contains(&would_be.to_string())
                && said.body.contains(&LONGEST_APPROVAL.to_string()),
            "the refusal must name the size it would have been and the cap it passed: {}",
            said.body
        );
        assert!(
            seen.0.lock().unwrap().is_empty(),
            "somebody was shown an approval this warden had already decided was unreadable"
        );
    }

    /// **And the largest create anybody has a use for still reaches the person.**
    ///
    /// The other half of the bound, and the half that stops it being set below what production
    /// sends — a cap that refused a real create would be a warden that cannot make a fleet, which
    /// is the one thing skein cannot do without one.
    ///
    /// Built to `skein::fleet::create_argv`'s shape at the worst size that shape reaches: sbx's own
    /// ceiling of **25 mounts**, with 200-byte host paths, which is long for a real one — plus the
    /// `--kit` path at the same length and the one environment key `create` is allowed. `Watching`
    /// always says no, so the 409 is the approver's refusal and not the doer's: reaching a refusal
    /// at the surface is exactly the evidence that the request got to the surface.
    #[cfg(all(feature = "create", feature = "destroy"))]
    #[test]
    fn the_largest_create_anybody_has_a_use_for_still_reaches_the_person() {
        let dir = scratch("approval-real-create");
        let seen = Arc::new(Watching(std::sync::Mutex::new(Vec::new())));
        let w = watched(&dir, &seen);

        let long_path = |what: &str| format!("/{}{what}", "p".repeat(196));
        let mut argv = vec![
            "create".to_string(),
            "--name".into(),
            "skein-fleet".into(),
            "-m".into(),
            "26g".into(),
            "--cpus".into(),
            "15".into(),
            "-p".into(),
            "7878:7878".into(),
            "--kit".into(),
            long_path("kit"),
            "shell".into(),
        ];
        for i in 0..25 {
            argv.push(long_path(&format!("m{i:02}")));
        }

        let body = serde_json::json!({
            "operation": "op-realcreate",
            "sandbox": "skein-fleet",
            "args": argv,
            "env": [["DOCKER_SANDBOXES_ROOT_SIZE", "200g"]],
        })
        .to_string();

        let said = ask(&w, "POST", "/v1/create", &body);
        assert_eq!(
            said.code, 409,
            "a create at the size production really reaches was refused before anybody saw it: {}",
            said.body
        );
        let shown = seen.0.lock().unwrap();
        assert_eq!(shown.len(), 1, "the person was never asked: {shown:?}");
        assert!(
            shown[0].len() <= LONGEST_APPROVAL,
            "the real create renders {} bytes against a cap of {LONGEST_APPROVAL}, so the cap is \
             at or below what production sends",
            shown[0].len()
        );
        assert!(
            shown[0].contains("DOCKER_SANDBOXES_ROOT_SIZE=200g") && shown[0].ends_with("m24`"),
            "the whole line has to be on the screen, environment and last mount included: {}",
            shown[0]
        );
    }

    /// Nothing reaches the approval text that the approval text cannot show.
    ///
    /// §8.4 says the warden renders the resolved arguments it will itself execute, and that was true
    /// while being insufficient: the render is still made of bytes the requester chose, and
    /// `approval::prompt` writes them to a terminal. A `\n` repaints the lines above it, `\x1b[`
    /// drives the cursor anywhere on the screen, and a bidirectional override reorders a line
    /// without changing a byte — so the id a person types could confirm a line they never saw.
    /// Only the operation id was guarded (`outcome::checked_id`), and it is not the only field on
    /// the screen.
    #[test]
    #[cfg(all(feature = "create", feature = "destroy"))]
    fn a_request_cannot_write_on_the_screen_it_is_being_approved_from() {
        let dir = scratch("bytes");
        let seen = Arc::new(Watching(std::sync::Mutex::new(Vec::new())));
        let w = watched(&dir, &seen);

        // Permitted first: the real argv, with the paths and colons and equals signs a create
        // carries, is not what this refuses.
        let ordinary = ask(
            &w,
            "POST",
            "/v1/create",
            &format!(
                r#"{{"operation":"op-ok","sandbox":"skein-fleet","args":[{}]}}"#,
                r#""create","--name","skein-fleet","-p","8317:8317","--kit","/h/.skein/kit","shell","/h/.skein""#
            ),
        );
        assert_eq!(
            ordinary.code, 409,
            "an ordinary create was refused: {}",
            ordinary.body
        );
        assert_eq!(seen.0.lock().unwrap().len(), 1);

        // The prompt repainted from inside an argument, three ways — as three requests rather than
        // one argv, because a single request refused for any one of its reasons satisfies an
        // assertion made over all three at once.
        //
        // **The second and third are what this was missing.** It was one argument carrying both a
        // newline and an escape, so a guard that refused `\n` and `\r` alone — the deny-list
        // `readable` is a whitelist instead of — satisfied it. A bare `\x1b[2K` erases the line it
        // is drawn on with no newline anywhere, and `\u{202e}` reorders one with no control
        // character anywhere; the mount path in front of each is what an argument really looks
        // like, because a refusal is only worth as much as the thing it is refusing is plausible.
        for (what, arg) in [
            (
                "a newline, which draws a second `will run` line under the real one",
                "x\n  will run    sbx ls",
            ),
            (
                "an erase-line escape, which unwrites the real line where it stands",
                "/h/.skein\u{1b}[2K  will run    sbx ls",
            ),
            (
                "a right-to-left override, which reorders a line without changing a byte",
                "/h/\u{202e}gpj.esruoc",
            ),
        ] {
            let body = serde_json::json!({
                "operation": "op-paint",
                "sandbox": "skein-fleet",
                "args": ["create", "--name", "skein-fleet", arg],
            })
            .to_string();
            let repaint = ask(&w, "POST", "/v1/create", &body);
            assert_eq!(
                repaint.code, 400,
                "an argument carrying {what} was accepted: {}",
                repaint.body
            );
        }

        // The same from the sandbox name, which reaches `argv_destroy` as well as the screen — and
        // a leading `-` there argv-parses as a flag straight after `rm -f`.
        for name in [
            "skein\nfleet",
            "skein-fleet\u{1b}[2K",
            "-rf",
            "../elsewhere",
            "skein\u{202e}teelf",
            "",
        ] {
            let body = serde_json::json!({"operation":"op-n","sandbox":name}).to_string();
            let refused = ask(&w, "POST", "/v1/destroy", &body);
            assert_eq!(refused.code, 400, "{name:?} was accepted: {}", refused.body);
            assert!(
                refused.body.contains("is not a sandbox name"),
                "{name:?}: {}",
                refused.body
            );
        }

        // And from an environment value, which `described_env` renders in front of the command —
        // the same two shapes, because the value of the one key a create carries is written onto
        // the same line of the same screen as the argv is.
        for (what, value) in [
            ("a newline", "200g\n  will run    sbx ls"),
            ("an erase-line escape", "200g\u{1b}[2K  will run    sbx ls"),
        ] {
            let body = serde_json::json!({
                "operation": "op-v",
                "sandbox": "skein-fleet",
                "args": ["create", "--name", "skein-fleet", "shell", "/h/.skein"],
                "env": [["DOCKER_SANDBOXES_ROOT_SIZE", value]],
            })
            .to_string();
            let sneaky = ask(&w, "POST", "/v1/create", &body);
            assert_eq!(
                sneaky.code, 400,
                "an environment value carrying {what} was accepted: {}",
                sneaky.body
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
        for id in ["op-paint", "op-n", "op-v"] {
            assert!(
                !log.contains(id),
                "{id} was recorded before it was vetted: {log}"
            );
        }
    }

    /// A requester cannot claim its own approval, and cannot say what a person will be shown.
    ///
    /// The done-when of §8.1, at the wire. Both are the same mechanism: there is no field for
    /// either, and `deny_unknown_fields` makes sending one an error rather than something silently
    /// dropped — which matters, because "ignored" and "does not exist" look identical from the
    /// outside and only one of them is a boundary somebody can rely on.
    #[test]
    #[cfg(feature = "destroy")]
    fn a_request_cannot_approve_itself_or_choose_what_a_person_is_shown() {
        let dir = scratch("claims");
        let w = warden(&dir);

        let claimed = ask(
            &w,
            "POST",
            "/v1/destroy",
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

        // And the display half: a request that tries to describe itself as something harmless while
        // carrying the arguments of a destroy. There is nowhere to put the description.
        let two_faced = ask(
            &w,
            "POST",
            "/v1/destroy",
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

    /// End to end with a person at the terminal: the same request refused, then approved.
    ///
    /// The doer runs `sbx`, which is not here — so the approved case is expected to fail at the
    /// command, and that is the assertion. `ran` versus `refused at the host` is the difference
    /// between "the approval was consulted and passed" and "it was never asked".
    #[test]
    #[cfg(feature = "destroy")]
    fn an_approval_at_the_terminal_is_what_lets_a_doer_reach_its_command() {
        // The approved destroy runs `sbx`, so $PATH decides which one: a sibling holding this lock
        // puts a stub there that answers like `sbx ports` (SKEIN-307).
        let _env = crate::env_lock();
        use crate::approval::Console;
        let dir = scratch("terminal");
        let refuser = Warden {
            store: Store::new(dir.join("no"), Duration::from_secs(3600)),
            log: Log::new(dir.join("no.jsonl")),
            approver: Box::new(Console::over(
                Box::new(std::io::Cursor::new(
                    b"y
"
                    .to_vec(),
                )),
                Box::new(std::io::sink()),
            )),
            doorway: Doorway::new(),
            secret: crate::secret::Secret::kept_in(&dir),
        };
        let said_no = ask(
            &refuser,
            "POST",
            "/v1/destroy",
            r#"{"operation":"op-11","sandbox":"skein-fleet"}"#,
        );
        assert_eq!(said_no.code, 409);
        assert!(
            said_no.body.contains("refused at the host"),
            "{}",
            said_no.body
        );

        let approver = Warden {
            store: Store::new(dir.join("yes"), Duration::from_secs(3600)),
            log: Log::new(dir.join("yes.jsonl")),
            approver: Box::new(Console::over(
                Box::new(std::io::Cursor::new(
                    b"op-12
"
                    .to_vec(),
                )),
                Box::new(std::io::sink()),
            )),
            doorway: Doorway::new(),
            secret: crate::secret::Secret::kept_in(&dir),
        };
        let said_yes = ask(
            &approver,
            "POST",
            "/v1/destroy",
            r#"{"operation":"op-12","sandbox":"skein-fleet"}"#,
        );
        assert!(
            !said_yes.body.contains("refused at the host"),
            "the approval was not consulted: {}",
            said_yes.body
        );
        assert!(
            said_yes.body.contains("could not run `sbx`") || said_yes.body.contains("exited"),
            "an approved operation must reach its command: {}",
            said_yes.body
        );
    }

    /// **A publish reaches `sbx` only after its operation id is typed at the terminal** (SKEIN-1130).
    ///
    /// Publishing opens a host port into the network namespace every box shares, which is why it
    /// stays a prompted act; the warden performs it, but the person typing the id is the whole of
    /// what lets it. So every way of reaching `sbx` without that is tried here against a `sbx` that
    /// records being run, and the assertion is the number of lines it wrote — not the reply, which
    /// cannot tell a refusal from a refusal that ran the command first:
    ///
    /// * nobody at the terminal (`Unattended`), which is a warden started under a supervisor;
    /// * a person who typed `y`, and one who typed a different operation's id;
    /// * a request that says it is approved, which is the pre-approval a wire could carry;
    /// * and a retry of a refusal, which must be asked again rather than answered from the record.
    ///
    /// The warden looks before it asks (the owner's "keep Publish for repair"). A mapping already
    /// in `sbx ports` is answered `already`, with nobody asked and nothing run. A listing that
    /// cannot be read or parsed is refused, with nobody asked and nothing run. Both cases have a
    /// Console attached that would approve, so asking anyway would show up as a run.
    ///
    /// Then, with the mapping missing, the id is typed and it runs once: the approved `will run`
    /// line on the screen, the argv whole in the transcript. A retry finds the mapping the publish
    /// made and is answered `already`, without asking or running again. And when that mapping is
    /// lost — the sandbox was recreated, say — the same request, under the same id, is put to the
    /// person again rather than answered from the record of the publish that is no longer there
    /// (SKEIN-1493).
    ///
    /// **What makes this fail**: `doer::publish` calling [`doer::run`] without asking its approver
    /// (the first count goes to 1); a `serve::Asked` that accepted an `approved` field; skipping
    /// the look (the `already` case prompts and runs); reading an unreadable listing as
    /// "missing" (the blind cases prompt and run); or a finished record answering whatever the
    /// host shows (the last request is `replayed` and no second prompt is printed).
    #[test]
    #[cfg(feature = "publish")]
    fn a_publish_reaches_sbx_only_after_its_operation_id_is_typed_at_the_terminal() {
        use crate::approval::Console;
        use std::os::unix::fs::PermissionsExt;
        // $PATH decides what every spawn in this process resolves to (SKEIN-307).
        let _env = crate::env_lock();
        let dir = scratch("publish");
        std::fs::create_dir_all(&dir).unwrap();
        let ran = dir.join("sbx-ran");
        let listing = dir.join("listing");
        let fake = dir.join("sbx");
        // A publish is recorded and succeeds. A read prints the listing file, and fails the way an
        // unreachable daemon does when there is no listing file. Only publishes are counted.
        std::fs::write(
            &fake,
            // Quoted for the `ThreadId(n)` `scratch` puts in the path — see the replay test above.
            format!(
                "#!/bin/sh\n\
                 if [ \"$3\" = --publish ]; then echo \"$@\" >> '{ran}'; echo published; exit 0; fi\n\
                 [ -f '{listing}' ] || {{ echo 'the daemon is not answering' >&2; exit 1; }}\n\
                 cat '{listing}'\n",
                ran = ran.display(),
                listing = listing.display()
            ),
        )
        .unwrap();
        const HEADER: &str = "HOST IP\tHOST PORT\tSANDBOX PORT\tPROTOCOL\n";
        // The mapping is missing: another port is forwarded, and the one asked for is not.
        std::fs::write(&listing, format!("{HEADER}127.0.0.1\t9999\t22\ttcp\n")).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let real = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{real}", dir.display()));
        let runs = || {
            std::fs::read_to_string(&ran)
                .unwrap_or_default()
                .lines()
                .count()
        };

        #[derive(Clone, Default)]
        struct Screen(Arc<std::sync::Mutex<Vec<u8>>>);
        impl Write for Screen {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let at = |name: &str, approver: Box<dyn Approver>| Warden {
            store: Store::new(dir.join(name).join("outcomes"), Duration::from_secs(3600)),
            log: Log::new(dir.join(name).join("warden.jsonl")),
            approver,
            doorway: Doorway::new(),
            secret: crate::secret::Secret::kept_in(&dir.join(name)),
        };
        let typing = |typed: &str, screen: &Screen| -> Box<dyn Approver> {
            Box::new(Console::over(
                Box::new(std::io::Cursor::new(typed.as_bytes().to_vec())),
                Box::new(screen.clone()),
            ))
        };
        let body = |op: &str| {
            format!(
                r#"{{"operation":"{op}","sandbox":"skein-fleet","args":["ports","skein-fleet","--publish","7878:7878/tcp"]}}"#
            )
        };

        // Nobody at the terminal.
        let unattended = ask(
            &at("unattended", Box::new(Unattended)),
            "POST",
            "/v1/publish",
            &body("op-p1"),
        );
        assert_eq!(unattended.code, 409, "{}", unattended.body);
        assert_eq!(runs(), 0, "a publish ran with nobody at the terminal");

        // A person who typed `y`, then — on the retry, which must be put to them again rather
        // than answered from the record — the id of some other operation.
        let screen = Screen::default();
        let refusing = at("refusing", typing("y\nop-other\n", &screen));
        for _ in 0..2 {
            let said = ask(&refusing, "POST", "/v1/publish", &body("op-p2"));
            assert_eq!(said.code, 409, "{}", said.body);
            assert!(said.body.contains("refused at the host"), "{}", said.body);
        }
        let shown = String::from_utf8_lossy(&screen.0.lock().unwrap()).to_string();
        assert_eq!(
            shown.matches("Type the operation id").count(),
            2,
            "the retry of a refused publish was not put to the person again:\n{shown}"
        );
        assert_eq!(
            runs(),
            0,
            "a publish ran without its own operation id being typed"
        );

        // A request that claims its own approval.
        let claimed = ask(
            &at("claimed", Box::new(Unattended)),
            "POST",
            "/v1/publish",
            r#"{"operation":"op-p4","sandbox":"skein-fleet","approved":true,
                "args":["ports","skein-fleet","--publish","7878:7878/tcp"]}"#,
        );
        assert_eq!(claimed.code, 400, "{}", claimed.body);
        assert_eq!(runs(), 0, "a publish that approved itself ran");

        // **The mapping is already there**: nothing is put to the person and nothing runs. A
        // Console that would approve is attached, so a warden that asked anyway would publish.
        std::fs::write(
            &listing,
            format!("{HEADER}127.0.0.1\t7878\t7878\ttcp\n::1\t7878\t7878\ttcp\n"),
        )
        .unwrap();
        let screen = Screen::default();
        let there = ask(
            &at("there", typing("op-p6\n", &screen)),
            "POST",
            "/v1/publish",
            &body("op-p6"),
        );
        assert_eq!(there.code, 200, "{}", there.body);
        assert!(
            there.body.contains(r#""state":"already""#),
            "{}",
            there.body
        );
        assert!(
            screen.0.lock().unwrap().is_empty(),
            "a person was asked to publish a mapping that already exists"
        );
        assert_eq!(runs(), 0, "a publish ran for a mapping that already exists");

        // **The listing cannot be read, or is not the table**: nothing is published blind, and
        // nobody is asked, although the Console would approve.
        for (name, table) in [
            ("unreadable", None),
            ("unparsed", Some("sbx: a table in some other shape\n")),
        ] {
            match table {
                Some(table) => std::fs::write(&listing, table).unwrap(),
                None => std::fs::remove_file(&listing).unwrap(),
            }
            let screen = Screen::default();
            let said = ask(
                &at(name, typing("op-p7\n", &screen)),
                "POST",
                "/v1/publish",
                &body("op-p7"),
            );
            assert_eq!(said.code, 409, "{name}: {}", said.body);
            assert!(
                said.body.contains("nothing was published blind"),
                "{name}: {}",
                said.body
            );
            assert!(
                screen.0.lock().unwrap().is_empty(),
                "{name}: a person was asked on a listing nobody could read"
            );
            assert_eq!(
                runs(),
                0,
                "{name}: a publish ran on a listing nobody could read"
            );
        }
        std::fs::write(&listing, HEADER).unwrap();

        // And approved: the id typed, once.
        let screen = Screen::default();
        let w = at("approved", typing("op-p5\n", &screen));
        let approved = ask(&w, "POST", "/v1/publish", &body("op-p5"));
        assert_eq!(approved.code, 200, "{}", approved.body);
        assert!(
            approved.body.contains(r#""state":"ran""#),
            "{}",
            approved.body
        );
        let shown = String::from_utf8_lossy(&screen.0.lock().unwrap()).to_string();
        assert!(
            shown.contains(
                "will run    `sbx ports skein-fleet --publish 7878:7878/tcp` — forwards a host \
                 port into the sandbox"
            ),
            "the person was not shown the line that ran:\n{shown}"
        );
        // The retry. A real `sbx` would now list the mapping it just made, so the test's does —
        // and the warden finds it there: nobody asked, nothing run.
        std::fs::write(&listing, format!("{HEADER}127.0.0.1\t7878\t7878\ttcp\n")).unwrap();
        let again = ask(&w, "POST", "/v1/publish", &body("op-p5"));
        assert!(
            again.body.contains(r#""state":"already""#),
            "{}",
            again.body
        );
        // **And the mapping lost again**, with the record of the publish still there and still
        // saying it succeeded. That record is about a mapping that no longer exists, so the repair
        // is put to the person — whose Console has nothing left to read, so it refuses, and the
        // second prompt on the screen is what says they were asked.
        std::fs::write(&listing, HEADER).unwrap();
        let lost = ask(&w, "POST", "/v1/publish", &body("op-p5"));
        std::env::set_var("PATH", real);
        assert!(
            lost.body.contains(r#""state":"refused""#) && !lost.body.contains("replayed"),
            "a publish whose mapping is gone was answered from the record of the one that made \
             it: {}",
            lost.body
        );
        let shown = String::from_utf8_lossy(&screen.0.lock().unwrap()).to_string();
        assert_eq!(
            shown.matches("Type the operation id").count(),
            2,
            "the repair of a lost mapping was not put to the person:\n{shown}"
        );
        assert_eq!(
            std::fs::read_to_string(&ran).unwrap_or_default(),
            "ports skein-fleet --publish 7878:7878/tcp\n",
            "an approved publish did not run exactly once, with the argv it was approved for"
        );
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
    /// write a line in the log that exists **because skein cannot audit itself** (§5), indexed the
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

    /// A flood of proposals is refused, and the endpoint that lets skein start is untouched by it.
    ///
    /// The subtle half of §8.5 and the reason the doorway is on the doers only: rate-limiting fleet
    /// observation would let a flood achieve by refusal what it could not achieve by approval — skein
    /// unable to run the check that gates its own first run. So this floods until the limit bites,
    /// and then reads.
    #[test]
    #[cfg(feature = "create")]
    fn a_flood_is_refused_and_the_reading_endpoint_still_answers() {
        let _env = crate::env_lock();
        let dir = scratch("flood");
        let w = warden(&dir);
        std::env::set_var(
            "SKEIN_WARDEN_LS_CMD",
            r#"printf '[{"name":"skein-fleet"}]'"#,
        );

        let mut refusals = Vec::new();
        for n in 0..(crate::flooding::PER_MINUTE + 4) {
            let body = format!(r#"{{"operation":"op-flood-{n}","sandbox":"skein-fleet"}}"#);
            refusals.push(ask(&w, "POST", "/v1/create", &body));
        }
        let flooded = refusals
            .iter()
            .filter(|r| r.code == 429 && r.body.contains("more than"))
            .count();
        assert!(
            flooded >= 4,
            "the rate limit never bit: {:?}",
            refusals.iter().map(|r| r.code).collect::<Vec<_>>()
        );

        // And the check skein starts on is answerable throughout.
        let seen = ask(&w, "GET", "/v1/fleet", "");
        std::env::remove_var("SKEIN_WARDEN_LS_CMD");
        assert_eq!(
            seen.code, 200,
            "a flood of proposals made skein unable to start: {}",
            seen.body
        );
        assert!(seen.body.contains("skein-fleet"), "{}", seen.body);

        // The audit sink too — the account of what just happened must survive the thing it is
        // accounting for.
        assert_eq!(
            ask(
                &w,
                "POST",
                "/v1/audit",
                r#"{"what":"noticed a flood","reported_by":"skein"}"#
            )
            .code,
            200
        );
    }

    /// Everything else is a 404 or a 405, and neither is a doer that quietly does nothing.
    #[test]
    fn an_endpoint_that_is_not_there_says_which_ones_are() {
        let dir = scratch("routes");
        let w = warden(&dir);
        let missing = ask(&w, "GET", "/v1/anything", "");
        assert_eq!(missing.code, 404);
        assert!(missing.body.contains("/v1/create"), "{}", missing.body);
        assert_eq!(ask(&w, "GET", "/v1/create", "").code, 405);
        assert_eq!(ask(&w, "POST", "/v1/fleet", "").code, 405);
    }

    /// **A tunnel is approved once and then kept; asked again while it is kept, nobody is asked
    /// and nothing runs; once it is not kept, the person is asked again** (SKEIN-1752). And a line
    /// that is anything but a loopback-to-loopback forward never reaches `ssh`. What would make it
    /// fail: `doer::undone` answering `None` for a tunnel without looking at [`crate::tunnel::kept`]
    /// (the third request is replayed with nothing kept), the approval rendered from anything but
    /// the line that runs (`BatchMode` or the forward missing from what the person saw), or
    /// `argv_tunnel` accepting a `ProxyCommand` (the fake `ssh` records a second line).
    #[test]
    #[cfg(feature = "tunnel")]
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
            store: Store::new(dir.join("outcomes"), Duration::from_secs(3600)),
            log: Log::new(dir.join("warden.jsonl")),
            approver: Box::new(Shared(Arc::clone(&saw))),
            doorway: Doorway::new(),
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
            first.code == 200 && first.body.contains(r#""state":"ran""#),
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
            again.body.contains(r#""state":"replayed""#),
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
        assert!(after.body.contains(r#""state":"ran""#), "{}", after.body);
        assert_eq!(
            saw.calls.load(Ordering::SeqCst),
            2,
            "a tunnel this warden no longer keeps was answered from the record"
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

    /// **`/v1/untunnel` is approved like every doer and ends the `ssh` of the tunnel it names; a
    /// retry is answered from the record while the tunnel stays closed, and once it is kept again
    /// ending it is asked as new** (SKEIN-1794). What would make it fail: the route missing (404),
    /// the doer reaching [`crate::tunnel::close`] without the approver (one call fewer), the
    /// approval rendered from anything but the line it ends, `close` leaving the `ssh` running (its
    /// pid still alive), `doer::undone` for `Untunnel` not looking at the table (the last close is
    /// replayed while the tunnel runs), or a line that is not a tunnel accepted for ending.
    #[test]
    #[cfg(all(feature = "tunnel", feature = "untunnel"))]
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
            store: Store::new(dir.join("outcomes"), Duration::from_secs(3600)),
            log: Log::new(dir.join("warden.jsonl")),
            approver: Box::new(Shared(Arc::clone(&saw))),
            doorway: Doorway::new(),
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
        assert!(opened.body.contains(r#""state":"ran""#), "{}", opened.body);
        let first = pids()[0];
        assert!(
            alive(first),
            "the kept ssh was not running before it was ended"
        );

        let ended = ask(&w, "POST", "/v1/untunnel", &good);
        assert!(
            ended.code == 200 && ended.body.contains(r#""state":"ran""#),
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
                env: vec![],
            })
            .unwrap()
        ));

        let again = ask(&w, "POST", "/v1/untunnel", &good);
        assert!(
            again.body.contains(r#""state":"replayed""#),
            "{}",
            again.body
        );
        assert_eq!(
            saw.calls.load(Ordering::SeqCst),
            2,
            "asked twice to end a closed tunnel"
        );

        let reopened = ask(&w, "POST", "/v1/tunnel", &open);
        assert!(
            reopened.body.contains(r#""state":"ran""#),
            "{}",
            reopened.body
        );
        let second = *pids().last().unwrap();
        assert!(alive(second));
        let ended = ask(&w, "POST", "/v1/untunnel", &good);
        assert!(ended.body.contains(r#""state":"ran""#), "{}", ended.body);
        assert_eq!(
            saw.calls.load(Ordering::SeqCst),
            4,
            "a tunnel kept again was ended from the record of the first close"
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
    /// does not recognise, a listing `sbx` would not give, too many requests, and a port it could
    /// not take.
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
                 mount cover, and nothing else can read it (architecture §9.5 R5). This warden \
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

    /// Continues `the_wardens_refusals_each_say_what_to_do_next` (SKEIN-752): too many requests,
    /// and a port it could not take. Split so each test holds two assertions.
    #[test]
    fn too_many_requests_and_a_taken_port_each_say_what_to_do_next() {
        assert_eq!(
            crate::flooding::Refused::TooMany { per_minute: 12 }.why(),
            "more than 12 operations were proposed in a minute, which is more than a person can \
             confirm one at a time (architecture §8.5). Nothing was run. Every request counts, \
             refused ones too: ask nothing for a minute, and the next one is let through."
        );

        assert_eq!(
            could_not_listen(7879, "127.0.0.1", "Address already in use (os error 98)"),
            "could not listen on port 7879 at 127.0.0.1: Address already in use (os error 98). If \
             another skein-warden already holds it, that one is serving and this one is not \
             needed; otherwise start this one with SKEIN_WARDEN_PORT set to a free port, and its \
             start line says what skein needs to find it"
        );
    }
}

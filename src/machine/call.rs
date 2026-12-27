//! The one way this machine asks another one something, and what each route of the machine port asks
//! of its caller.
//!
//! A feature that needs another machine makes a [`Route`] and gives `skein-server` what answers it
//! (`pairing.rs`, `served`); the sending side asks with [`Link::ask`] or [`Link::send`]. This module
//! alone knows where a machine is reached, whose certificate it must show, which protocol it must
//! speak, and what is said when any of that fails.

use super::pair::{
    find_way, identity, other_protocol, parse_address, peers, reach_of, with_its_fleet, Address,
    Peer, PROTOCOL, PROTOCOL_HEADER,
};
use super::tls::{Identity, Pin};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::io::{ErrorKind, Read, Write};
use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Whom a route serves. A certificate nobody paired with reaches [`Who::Anyone`]'s routes only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// Any certificate: the pairing itself, which asks for the code.
    Anyone,
    /// A paired machine, whatever protocol it speaks: how the other's protocol is learnt, and a
    /// pairing's end.
    Paired,
    /// A paired machine that speaks [`PROTOCOL`].
    SameSkein,
}

/// One route of the machine port, as both ends know it. Every route is a POST.
#[derive(Debug)]
pub struct Route {
    pub path: &'static str,
    pub who: Who,
    /// The most bytes it is asked with; `None` for a body of any size, read as it arrives.
    pub asks: Option<usize>,
    /// How long its answer may take, and how many bytes it may be.
    pub wait: Duration,
    pub answers: usize,
}

impl Route {
    /// What is said, with its status, to a caller this route does not serve: `paired` is whether
    /// its certificate is a peer's, `None` while that cannot be told, and `speaks` what it says its
    /// protocol is. Only a pairing known to be gone is answered 403, on which the caller forgets
    /// this machine for good ([`super::pair::Unheard::Forgot`]).
    pub fn refusal(&self, paired: Option<bool>, speaks: Option<u32>) -> Option<(u16, String)> {
        let not_served = match paired {
            _ if self.who == Who::Anyone => None,
            Some(true) => None,
            Some(false) => Some((
                403,
                "this machine is not paired with the certificate that called; pair the two \
                 machines again",
            )),
            None => Some((
                503,
                "it cannot read which machines are paired with it, so it lets none of them in \
                 until it can; its own page says what to do, in Settings, Other machines",
            )),
        };
        if let Some((status, said)) = not_served {
            return Some((status, said.to_string()));
        }
        (self.who == Who::SameSkein && speaks != Some(PROTOCOL)).then(|| {
            let named = &super::status().machine;
            (426, other_protocol(named, PROTOCOL, speaks.unwrap_or(0)))
        })
    }
}

/// What the far machine answered.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Reply {
    /// The far side's own sentence when it refused: the `error` of its JSON answer, else its body.
    pub fn said(&self) -> String {
        self.read::<serde_json::Value>()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
            .unwrap_or_else(|| String::from_utf8_lossy(&self.body).trim().to_string())
    }

    /// Whether the far side only said that it is still starting, and so did nothing: what it was
    /// asked is asked again once it is up (`starting.rs` of the server).
    pub fn starting(&self) -> bool {
        self.status == 503
            && self
                .read::<serde_json::Value>()
                .is_some_and(|v| v["starting"] == true)
    }

    /// The answer as a `T`, when it is one.
    pub fn read<T: DeserializeOwned>(&self) -> Option<T> {
        serde_json::from_slice(&self.body).ok()
    }

    /// The answer of a route that did what it was asked, or what it said instead.
    pub fn done(self) -> Result<Reply, String> {
        match self.status {
            200 => Ok(self),
            _ => Err(self.said()),
        }
    }
}

/// The paired machine with fleet id `name`, or called `name`: the one [`peers`] gives it, or one it
/// had before, as a job sent then still says: before it was renamed, or while another machine of its
/// name was paired too.
pub fn peer_named(home: &Path, name: &str) -> Option<Peer> {
    let all = peers(home);
    all.iter()
        .find(|p| p.fleet_id == name)
        .or_else(|| all.iter().find(|p| p.name.eq_ignore_ascii_case(name)))
        .or_else(|| {
            all.iter()
                .find(|p| with_its_fleet(&p.name, &p.fleet_id).eq_ignore_ascii_case(name))
        })
        .or_else(|| {
            let had = |p: &&Peer| p.earlier_names.iter().any(|n| n.eq_ignore_ascii_case(name));
            all.iter().find(had)
        })
        .cloned()
}

/// This machine's way to one paired machine. Its connection is kept between two asks, and made
/// again when it has ended.
pub struct Link {
    home: PathBuf,
    pub peer: Peer,
    kept: Option<Open>,
}

impl Link {
    pub fn to(home: &Path, peer: &Peer) -> Link {
        Link {
            home: home.into(),
            peer: peer.clone(),
            kept: None,
        }
    }

    /// Whether the connection of the last ask is still there for the next.
    pub fn connected(&self) -> bool {
        self.kept.as_ref().is_some_and(Open::lasts)
    }

    /// Ask `route` with `body`, and wait for its answer. `Err` is that there was none, in words. A
    /// machine that did what it was asked and does not say it speaks [`PROTOCOL`] answers here as
    /// one that refused.
    pub fn ask(&mut self, route: &Route, body: &impl Serialize) -> Result<Reply, String> {
        let body = serde_json::to_vec(body).map_err(|e| e.to_string())?;
        self.send(route, body.len() as u64, &mut |w| w.write_all(&body))
    }

    /// [`Link::ask`] with a body of `len` bytes that `write` writes as it goes.
    pub fn send(&mut self, route: &Route, len: u64, write: Writes) -> Result<Reply, String> {
        self.send_while(route, len, write, &mut || Ok(()))
    }

    /// [`Link::send`], waiting only while `go_on` says so, for the answer and for the far machine to
    /// take more of the body: it is asked every [`LOOK`] of such a wait, and its `Err` ends the wait
    /// and is what is answered. A connection that died without a word reads as one that has not
    /// answered yet, so a long wait for the answer needs something else to say that it is over.
    pub fn send_while(
        &mut self,
        route: &Route,
        len: u64,
        write: Writes,
        go_on: GoOn,
    ) -> Result<Reply, String> {
        let mut open = match self.kept.take().filter(Open::lasts) {
            Some(open) => open,
            None => self.open()?,
        };
        let (reply, speaks) = open.send(route, len, write, go_on)?;
        if reply.status == 200 {
            self.kept = Some(open);
            if route.who == Who::SameSkein && speaks != Some(PROTOCOL) {
                return Ok(Reply {
                    status: 426,
                    body: other_protocol(&self.peer.name, speaks.unwrap_or(0), PROTOCOL)
                        .into_bytes(),
                });
            }
        }
        Ok(reply)
    }
}

impl Link {
    /// Connect where the peer is recorded to be reached, or else at another address it is known by
    /// ([`find_way`]). Nothing has been asked yet, so a second try asks nothing twice.
    fn open(&self) -> Result<Open, String> {
        let id = identity(&self.home)?;
        let at = |at: Address| Open::to(&id, &at, Pin::Exactly(self.peer.fingerprint.clone()));
        reach_of(&self.peer).and_then(at).or_else(|why| {
            if let Some(route) = &self.peer.ssh {
                return Err(match super::tunnel::held(route) {
                    true => why,
                    false => format!(
                        "the SSH tunnel to {} is not open. Open it on this machine, in Settings, \
                         Other machines",
                        self.peer.name
                    ),
                });
            }
            let said = super::look::heard(&self.peer.fleet_id).and_then(|h| h.status);
            match find_way(&self.home, &self.peer, &said.unwrap_or_default().reached_at) {
                Ok(Some(other)) => at(parse_address(&other)?),
                Ok(None) => Err(why),
                Err(e) => Err(format!(
                    "{why}; and another way to it was not recorded: {e}"
                )),
            }
        })
    }
}

/// What writes a request's body.
pub type Writes<'a> = &'a mut dyn FnMut(&mut dyn Write) -> std::io::Result<()>;

/// What says whether to go on waiting.
pub type GoOn<'a> = &'a mut dyn FnMut() -> Result<(), String>;

/// How often a wait is asked whether to go on.
const LOOK: Duration = Duration::from_secs(1);

/// How long connecting may take, and each step of the handshake and of writing a request
/// ([`Upload`]).
const CONNECT: Duration = Duration::from_secs(5);
const STEP: Duration = Duration::from_secs(15);

type Tls = rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream>;

/// A finished TLS handshake with the machine port at `at`, and the fingerprint it presented.
pub(super) struct Open {
    tls: Tls,
    pub(super) theirs: String,
    at: Address,
}

impl Open {
    /// Connect to `at` and finish the handshake, presenting `id` and trusting the server by `pin`.
    pub(super) fn to(id: &Identity, at: &Address, pin: Pin) -> Result<Open, String> {
        only_loopback_in_a_test(at)?;
        let nothing = |e: &dyn std::fmt::Display| {
            format!(
                "nothing answered at {at} ({e}). Check that \"Let my other machines reach this skein\" \
                 is on there, and that both machines are on one network"
            )
        };
        let addrs = (at.host.as_str(), at.port)
            .to_socket_addrs()
            .map_err(|e| nothing(&e))?;
        let mut last: Option<std::io::Error> = None;
        let mut stream = None;
        for addr in addrs {
            match std::net::TcpStream::connect_timeout(&addr, CONNECT) {
                Ok(s) => {
                    stream = Some(s);
                    break;
                }
                Err(e) => last = Some(e),
            }
        }
        let mut sock = stream.ok_or_else(|| match last {
            Some(e) => nothing(&e),
            None => nothing(&"the name resolved to no address"),
        })?;
        sock.set_read_timeout(Some(STEP)).ok();
        sock.set_write_timeout(Some(STEP)).ok();
        let pinned = match &pin {
            Pin::Exactly(fp) => Some(fp.clone()),
            Pin::Learn => None,
        };
        let (mut conn, seen) = super::tls::client(id, pin)?;
        while conn.is_handshaking() {
            if let Err(e) = conn.complete_io(&mut sock) {
                return Err(match (pinned, seen.get()) {
                    (Some(pinned), Some(shown)) if pinned != shown => format!(
                        "{at} answered with a different certificate from the one it paired with, \
                         so nothing was sent to it. If that machine was reinstalled, pair with it \
                         again; if not, something else is answering at its address."
                    ),
                    _ => format!(
                        "{at} answered, but not as a skein machine port does ({e}). Check the \
                         address, and that the other machine runs a skein that speaks TLS on its \
                         machine port."
                    ),
                });
            }
        }
        let theirs = super::tls::peer_fingerprint(&conn)
            .ok_or_else(|| format!("{at} presented no certificate"))?;
        Ok(Open {
            tls: rustls::StreamOwned::new(conn, sock),
            theirs,
            at: at.clone(),
        })
    }

    /// Whether a kept connection is still one: nothing is to be read between two asks but its end.
    fn lasts(&self) -> bool {
        let sock = &self.tls.sock;
        let quiet = sock.set_nonblocking(true).is_ok()
            && matches!(sock.peek(&mut [0]), Err(e) if e.kind() == ErrorKind::WouldBlock);
        quiet && sock.set_nonblocking(false).is_ok()
    }

    /// One request and its answer, with the protocol the answer says it speaks.
    pub(super) fn send(
        &mut self,
        route: &Route,
        len: u64,
        write: Writes,
        go_on: GoOn,
    ) -> Result<(Reply, Option<u32>), String> {
        let at = &self.at;
        let kind = match route.asks {
            Some(_) => "application/json",
            None => "application/octet-stream",
        };
        let head = format!(
            "POST {} HTTP/1.1\r\nHost: {at}\r\nContent-Type: {kind}\r\nContent-Length: {len}\r\n\
             {PROTOCOL_HEADER}: {PROTOCOL}\r\n\r\n",
            route.path
        );
        self.tls.sock.set_write_timeout(Some(LOOK)).ok();
        let mut upload = Upload {
            tls: &mut self.tls,
            go_on: &mut *go_on,
            over: None,
        };
        let sent = upload
            .write_all(head.as_bytes())
            .and_then(|_| write(&mut upload))
            .and_then(|_| upload.flush());
        if let Err(e) = sent {
            return Err(upload
                .over
                .unwrap_or_else(|| format!("{at} stopped answering: {e}")));
        }
        let look = LOOK.min(route.wait);
        self.tls.sock.set_read_timeout(Some(look)).ok();
        let mut heard = Instant::now();
        let mut raw = Vec::new();
        let mut some = [0u8; 16 << 10];
        loop {
            if let Some(answer) = answer(&raw) {
                return Ok(answer);
            }
            if raw.len() > route.answers + (16 << 10) {
                return Err(format!("{at} answered with more than it is asked for"));
            }
            match self.tls.read(&mut some) {
                Ok(0) => return Err(not_a_machine_port(at)),
                Ok(n) => {
                    raw.extend_from_slice(&some[..n]);
                    heard = Instant::now();
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e)
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
                        && heard.elapsed() < route.wait =>
                {
                    go_on()?
                }
                Err(e) => return Err(format!("{at}'s answer could not be read: {e}")),
            }
        }
    }
}

/// A request on its way to the far machine, which may stop taking it: its hanging up, `go_on`
/// saying no, and nothing taken for [`STEP`] each end the write that waits.
///
/// Not rustls' own `Stream`: when a write times out that one reads, takes the end of what the far
/// machine says for progress, and writes again. A far end that hung up with its window shut is only
/// probed by the kernel, so a move whose link was cut then stood still for 92 s (SKEIN-2150).
struct Upload<'a, 'g> {
    tls: &'a mut Tls,
    go_on: GoOn<'g>,
    /// What `go_on` said when it ended the write.
    over: Option<String>,
}

impl Upload<'_, '_> {
    /// Nothing was taken since `since`: whether to try again.
    fn wait(&mut self, since: Instant) -> std::io::Result<()> {
        if self.hung_up()? {
            return Err(std::io::Error::new(ErrorKind::BrokenPipe, "it hung up"));
        }
        if let Err(why) = (self.go_on)() {
            self.over = Some(why.clone());
            return Err(std::io::Error::other(why));
        }
        if since.elapsed() >= STEP {
            let said = format!("it took nothing for {} seconds", STEP.as_secs());
            return Err(std::io::Error::new(ErrorKind::TimedOut, said));
        }
        Ok(())
    }

    /// Whether the far machine has said its last. What it said before that is read on the way, as
    /// the end comes after it.
    fn hung_up(&mut self) -> std::io::Result<bool> {
        let (conn, sock) = (&mut self.tls.conn, &mut self.tls.sock);
        sock.set_nonblocking(true)?;
        let mut ended = Ok(false);
        while conn.wants_read() {
            match conn.read_tls(sock) {
                Ok(0) => ended = Ok(true),
                Ok(_) => match conn.process_new_packets() {
                    Ok(said) if said.peer_has_closed() => ended = Ok(true),
                    Ok(_) => continue,
                    Err(e) => ended = Err(std::io::Error::new(ErrorKind::InvalidData, e)),
                },
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => ended = Err(e),
            }
            break;
        }
        sock.set_nonblocking(false)?;
        ended
    }
}

impl Write for Upload<'_, '_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.flush()?;
        self.tls.conn.writer().write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut since = Instant::now();
        while self.tls.conn.wants_write() {
            match self.tls.conn.write_tls(&mut self.tls.sock) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(_) => since = Instant::now(),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    self.wait(since)?
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

fn only_loopback_in_a_test(at: &Address) -> Result<(), String> {
    if crate::util::in_test() && !loopback(&at.host) {
        return Err(format!(
            "refusing to reach {at} from a test process: a test pairs only over loopback"
        ));
    }
    Ok(())
}

fn loopback(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn not_a_machine_port(at: &Address) -> String {
    format!("{at} answered, but not as a skein machine port does")
}

/// The answer in `raw`, once all of it is there: a skein says how long each one is.
fn answer(raw: &[u8]) -> Option<(Reply, Option<u32>)> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    let named = |name: &str| {
        head.lines().find_map(|l| {
            let (n, value) = l.split_once(':')?;
            n.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    };
    let len: usize = named("content-length")?.parse().ok()?;
    let reply = Reply {
        status: head.split_whitespace().nth(1)?.parse().ok()?,
        body: raw[split + 4..].get(..len)?.to_vec(),
    };
    Some((reply, named(PROTOCOL_HEADER).and_then(|n| n.parse().ok())))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    static MADE_UP: Route = Route {
        path: "/machine/anything",
        who: Who::SameSkein,
        asks: Some(1 << 10),
        wait: Duration::from_secs(20),
        answers: 1 << 10,
    };

    /// What a stand-in machine port does with one request, given its path and body: a status and
    /// a body, or nothing, which closes the connection with no answer.
    pub(crate) type Answers = Box<dyn FnMut(&str, &[u8]) -> Option<(u16, Vec<u8>)> + Send>;

    /// A paired machine called `mini-01` on loopback, recorded in `home`, whose machine port is
    /// `answers`, saying it speaks `protocol`.
    pub(crate) fn stand_in(home: &Path, protocol: Option<u32>, answers: Answers) -> Peer {
        let answers = Arc::new(Mutex::new(answers));
        port(home, move |mut tls| {
            while let Some((path, body)) = request(&mut tls) {
                let Some((status, said)) = answers.lock().unwrap()(&path, &body) else {
                    return;
                };
                let speaks = protocol
                    .map(|n| format!("{PROTOCOL_HEADER}: {n}\r\n"))
                    .unwrap_or_default();
                let head = format!(
                    "HTTP/1.1 {status} X\r\n{speaks}Content-Length: {}\r\n\r\n",
                    said.len()
                );
                let _ = tls.write_all(&[head.as_bytes(), &said].concat());
            }
        })
    }

    /// [`stand_in`], whose machine port takes the first bytes of a request and then none, and
    /// `hangs_up` or stays. Its window is shut and its end stays open either way, which is how the
    /// kernel keeps a connection whose far end closed while it was full.
    pub(crate) fn takes_no_more(home: &Path, hangs_up: bool) -> Peer {
        port(home, move |mut tls| {
            let _ = tls.read(&mut [0]);
            // Long enough that all it can hold has come.
            std::thread::sleep(Duration::from_millis(500));
            if hangs_up {
                let _ = tls.sock.shutdown(std::net::Shutdown::Write);
            }
            std::thread::sleep(Duration::from_secs(120));
        })
    }

    type Served = rustls::StreamOwned<rustls::ServerConnection, std::net::TcpStream>;

    /// A paired machine recorded in `home`, each connection to whose machine port is `served` on a
    /// thread of its own.
    fn port(home: &Path, served: impl Fn(Served) + Send + Sync + 'static) -> Peer {
        let far = crate::testutil::tempdir();
        let dir = crate::state::home::machine(&far);
        std::fs::create_dir_all(&dir).unwrap();
        let id = super::super::tls::identity_in(&dir).unwrap();
        let config = super::super::tls::server_config(&id).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = Peer {
            fleet_id: "f1ee7mini".into(),
            name: "mini-01".into(),
            address: Some(listener.local_addr().unwrap().to_string()),
            first_address: None,
            paired_at: 0,
            fingerprint: id.fingerprint.clone(),
            ssh: None,
            earlier_names: Vec::new(),
        };
        let record = crate::state::home::machine(home).join("peers.json");
        crate::jobs::write_json(&record, &[&peer]).unwrap();
        let served = Arc::new(served);
        std::thread::spawn(move || {
            for sock in listener.incoming().flatten() {
                let conn = rustls::ServerConnection::new(config.clone()).unwrap();
                let (tls, served) = (rustls::StreamOwned::new(conn, sock), served.clone());
                std::thread::spawn(move || served(tls));
            }
        });
        peer
    }

    fn request(tls: &mut impl Read) -> Option<(String, Vec<u8>)> {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            tls.read_exact(&mut byte).ok()?;
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).ok()?;
        let path = head.split(' ').nth(1)?.to_string();
        let len = head
            .lines()
            .find_map(|l| l.strip_prefix("Content-Length: "))?;
        let mut body = vec![0; len.parse().ok()?];
        tls.read_exact(&mut body).ok()?;
        Some((path, body))
    }

    /// **An answer that does not say this protocol reads as a refusal**, whichever route gave it,
    /// and one that says it is the answer. What would make it fail: the answer's header not read
    /// (an older skein, which drops a field it does not know, is taken at its word).
    #[test]
    fn an_answer_from_another_protocol_is_a_refusal() {
        let _g = crate::testutil::env_lock();
        for (protocol, status) in [
            (None, 426),
            (Some(PROTOCOL + 1), 426),
            (Some(PROTOCOL), 200),
        ] {
            let home = crate::testutil::tempdir();
            let peer = stand_in(
                &home,
                protocol,
                Box::new(|_, _| Some((200, b"yes".to_vec()))),
            );
            let reply = Link::to(&home, &peer).ask(&MADE_UP, &()).unwrap();
            if status == 426 {
                let older = match protocol {
                    None => peer.name.as_str(),
                    Some(_) => "the machine asking it",
                };
                let what_to_do = format!("until skein is updated on {older} too");
                assert!(reply.said().ends_with(&what_to_do), "{}", reply.said());
            }
            assert_eq!(reply.status, status, "{protocol:?}: {}", reply.said());
        }
    }

    /// **Two asks go over one connection, and one the other end closed meanwhile is made again.**
    /// What would make it fail: the connection dropped after an answer (each ask connects), or a
    /// closed one used (the second ask fails).
    #[test]
    fn a_connection_is_kept_while_it_lasts() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let peer = stand_in(
            &home,
            Some(PROTOCOL),
            Box::new(|_, body| (body != b"\"end\"").then(|| (200, body.to_vec()))),
        );
        let mut link = Link::to(&home, &peer);
        let mut ask = |what: &str| {
            let said = link.ask(&MADE_UP, &what).map(|r| r.read::<String>());
            let from = link.kept.as_ref().map(|o| o.tls.sock.local_addr().unwrap());
            (said, from)
        };
        let (said, first) = ask("one");
        assert_eq!(said, Ok(Some("one".to_string())));
        assert!(
            first.is_some(),
            "the connection was dropped after an answer"
        );
        assert_eq!(ask("two"), (Ok(Some("two".to_string())), first));
        let (said, none) = ask("end");
        assert!(said.is_err() && none.is_none(), "{said:?}");
        let (said, again) = ask("three");
        assert_eq!(said, Ok(Some("three".to_string())));
        assert_ne!(again, first);
    }

    /// **A machine that left the address on record is asked at another it is known by**, at once and
    /// not only after the next look, and that one is on record from then on. What would make it
    /// fail: only the recorded address tried (whatever was pressed fails for up to a look).
    #[test]
    fn a_machine_that_moved_is_asked_where_it_is() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut peer = stand_in(
            &home,
            Some(PROTOCOL),
            Box::new(|_, _| Some((200, b"yes".to_vec()))),
        );
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        peer.first_address = peer.address.replace(gone.local_addr().unwrap().to_string());
        drop(gone);
        let record = crate::state::home::machine(&home).join("peers.json");
        crate::jobs::write_json(&record, &[&peer]).unwrap();

        let reply = Link::to(&home, &peer).ask(&MADE_UP, &());
        assert_eq!(reply.map(|r| r.status), Ok(200));
        assert_eq!(peers(&home)[0].address, peer.first_address);
    }

    /// An answer is one once all of it is there. What would make it fail: a length not waited for
    /// (part of a job's output taken for all of it).
    #[test]
    fn an_answer_is_read_to_the_length_it_says() {
        let raw = b"HTTP/1.1 503 X\r\nContent-Length: 7\r\n\r\n{\"a\":1}";
        let (reply, speaks) = answer(raw).unwrap();
        assert_eq!((reply.status, reply.body.as_slice()), (503, &raw[37..]));
        assert_eq!(speaks, None);
        assert!((0..raw.len()).all(|n| answer(&raw[..n]).is_none()));
    }

    /// **A machine reached through SSH whose tunnel is not open is said to need it opened**, not to be
    /// on another network; and one whose tunnel is open is said to be what it is found to be.
    ///
    /// What would make it fail: `Link::open` handing on what `Open::to` says of an address, or the
    /// tunnel not looked at (the second ask is told to open a tunnel that is open).
    #[test]
    fn a_closed_tunnel_is_said_to_be_closed() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let _warden = crate::testutil::no_warden();
        let near = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut peer = stand_in(&home, Some(PROTOCOL), Box::new(|_, _| None));
        peer.ssh = Some(super::super::tunnel::Route {
            destination: "me@mini-01".into(),
            ssh_port: 22,
            machine_port: 7879,
            local_port: near.local_addr().unwrap().port(),
        });
        std::thread::scope(|s| {
            // As an ssh whose far end answers nothing: taken, and closed.
            s.spawn(|| {
                for _ in 0..2 {
                    drop(near.accept());
                }
            });
            let open = Link::to(&home, &peer).ask(&MADE_UP, &()).unwrap_err();
            assert!(open.contains("not as a skein machine port does"), "{open}");
        });
        drop(near);
        let closed = Link::to(&home, &peer).ask(&MADE_UP, &()).unwrap_err();
        assert!(
            closed.starts_with("the SSH tunnel to mini-01 is not open. Open it"),
            "{closed}"
        );
    }
}

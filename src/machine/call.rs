//! One request to a paired machine's pinned routes, with a body of any size (SKEIN-1743).
//!
//! [`super::pair::hello`] is one small JSON request and a 64 KiB answer. A job's files are a tar of
//! any size, sent as it is written, and the answer to a list of thousands of files can be longer
//! than that; and the far side may take minutes to answer (it starts a box first). So this is the
//! same handshake, over both pins, with the body streamed and the wait and the answer's size the
//! caller's to choose.

use super::pair::{
    only_loopback_in_a_test, open, other_protocol, peers, reach_of, Peer, PROTOCOL, PROTOCOL_HEADER,
};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

/// What the far machine answered.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    /// The protocol it says it speaks ([`PROTOCOL_HEADER`]).
    protocol: Option<u32>,
}

impl Reply {
    /// The far side's own sentence when it refused: the `error` of its JSON answer, else its body.
    pub fn said(&self) -> String {
        serde_json::from_slice::<serde_json::Value>(&self.body)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
            .unwrap_or_else(|| String::from_utf8_lossy(&self.body).trim().to_string())
    }
}

/// The paired machine called `name` (as it paired) or with fleet id `name`.
pub fn peer_named(home: &Path, name: &str) -> Option<Peer> {
    let all = peers(home);
    all.iter()
        .find(|p| p.fleet_id == name)
        .or_else(|| all.iter().find(|p| p.name.eq_ignore_ascii_case(name)))
        .cloned()
}

/// A request's body: its type and length, and what writes it as it is sent.
pub struct Body<'a> {
    pub content_type: &'a str,
    pub len: u64,
    pub write: &'a mut dyn FnMut(&mut dyn Write) -> std::io::Result<()>,
}

/// How long to wait for the answer, and how much of it to read.
pub struct Wait {
    pub for_answer: Duration,
    pub max_reply: u64,
}

/// Send one request to `peer`'s machine port, where [`reach_of`] says it is, over both pins: the
/// body written as it goes, and the answer read for as long and as far as `wait` says. A machine
/// that carried the request out and does not say it speaks [`PROTOCOL`] answers here as one that
/// refused it.
pub fn call(
    home: &Path,
    peer: &Peer,
    method: &str,
    path: &str,
    body: Body,
    wait: Wait,
) -> Result<Reply, String> {
    call_while(home, peer, method, path, body, wait, &mut || Ok(()))
}

/// How often [`call_while`] asks whether to go on waiting.
const LOOK: Duration = Duration::from_secs(1);

/// [`call`], waiting for the answer only while `go_on` says so: it is asked every [`LOOK`], and its
/// `Err` ends the wait and is what is answered. A connection that died without a word reads as one
/// that has not answered yet, so a long wait needs something else to say that it is over.
pub fn call_while(
    home: &Path,
    peer: &Peer,
    method: &str,
    path: &str,
    body: Body,
    wait: Wait,
    go_on: &mut dyn FnMut() -> Result<(), String>,
) -> Result<Reply, String> {
    let pin = peer.fingerprint.clone();
    let at = reach_of(peer)?;
    only_loopback_in_a_test(&at)?;
    let id = super::pair::identity(home)?;
    let mut open = open(&id, &at, super::tls::Pin::Exactly(pin))?;
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {at}\r\nContent-Type: {content_type}\r\n\
         Content-Length: {len}\r\n{PROTOCOL_HEADER}: {PROTOCOL}\r\nConnection: close\r\n\r\n",
        content_type = body.content_type,
        len = body.len,
    );
    let lost = |e: std::io::Error| format!("{at} stopped answering: {e}");
    open.tls.write_all(head.as_bytes()).map_err(lost)?;
    (body.write)(&mut open.tls).map_err(lost)?;
    open.tls.flush().map_err(lost)?;
    let look = LOOK.min(wait.for_answer);
    open.tls.sock.set_read_timeout(Some(look)).ok();
    let mut raw = Vec::new();
    let mut heard = Instant::now();
    loop {
        // What was read before a timeout is kept, in `raw` and in the TLS session.
        let had = raw.len();
        let left = wait.max_reply - had as u64;
        match (&mut open.tls).take(left).read_to_end(&mut raw) {
            Ok(_) => break,
            Err(e) if e.kind() == ErrorKind::UnexpectedEof && !raw.is_empty() => break,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if raw.len() > had {
                    heard = Instant::now();
                }
                if heard.elapsed() >= wait.for_answer {
                    return Err(format!("{at}'s answer could not be read: {e}"));
                }
                go_on()?;
            }
            Err(e) => return Err(format!("{at}'s answer could not be read: {e}")),
        }
    }
    let reply = parse_reply(&raw)
        .ok_or_else(|| format!("{at} answered, but not as a skein machine port does"))?;
    if reply.status == 200 && reply.protocol != Some(PROTOCOL) {
        return Ok(Reply {
            status: 426,
            body: other_protocol(&peer.name).into_bytes(),
            ..reply
        });
    }
    Ok(reply)
}

/// An HTTP/1.1 answer read to its end: its status, and its body, unchunked when it was chunked.
fn parse_reply(raw: &[u8]) -> Option<Reply> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    let status = head
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()?;
    let rest = &raw[split + 4..];
    let chunked = head.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("transfer-encoding:") && l.contains("chunked")
    });
    let protocol = head.lines().find_map(|l| {
        let (name, value) = l.split_once(':')?;
        name.eq_ignore_ascii_case(PROTOCOL_HEADER)
            .then(|| value.trim().parse().ok())?
    });
    let body = if chunked {
        unchunk(rest)?
    } else {
        rest.to_vec()
    };
    Some(Reply {
        status,
        body,
        protocol,
    })
}

fn unchunk(mut rest: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = rest.windows(2).position(|w| w == b"\r\n")?;
        let size_text = std::str::from_utf8(&rest[..eol]).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        rest = &rest[eol + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(rest.get(..size)?);
        rest = rest.get(size + 2..)?;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// What a stand-in machine port does with one request, given its path and body: a status and
    /// a body, or nothing, which closes the connection with no answer.
    pub(crate) type Answers = Box<dyn FnMut(&str, &[u8]) -> Option<(u16, Vec<u8>)> + Send>;

    /// A paired machine called `mini-01` on loopback, recorded in `home`, whose machine port is
    /// `answers`, saying it speaks `protocol`.
    pub(crate) fn stand_in(home: &Path, protocol: Option<u32>, mut answers: Answers) -> Peer {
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
        };
        let record = crate::state::home::machine(home).join("peers.json");
        crate::jobs::write_json(&record, &[&peer]).unwrap();
        std::thread::spawn(move || {
            for sock in listener.incoming().flatten() {
                let conn = rustls::ServerConnection::new(config.clone()).unwrap();
                let mut tls = rustls::StreamOwned::new(conn, sock);
                let Some((path, body)) = request(&mut tls) else {
                    continue;
                };
                let Some((status, said)) = answers(&path, &body) else {
                    continue;
                };
                let speaks = protocol
                    .map(|n| format!("{PROTOCOL_HEADER}: {n}\r\n"))
                    .unwrap_or_default();
                let head = format!(
                    "HTTP/1.1 {status} X\r\n{speaks}Content-Length: {}\r\n\r\n",
                    said.len()
                );
                let _ = tls.write_all(&[head.as_bytes(), &said].concat());
                tls.conn.send_close_notify();
                let _ = tls.flush();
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
            let body = Body {
                content_type: "application/json",
                len: 2,
                write: &mut |w| w.write_all(b"{}"),
            };
            let wait = Wait {
                for_answer: Duration::from_secs(20),
                max_reply: 1 << 10,
            };
            let reply = call(&home, &peer, "POST", "/machine/anything", body, wait).unwrap();
            assert_eq!(reply.status, status, "{protocol:?}: {}", reply.said());
        }
    }

    /// An answer is read whether it came with a length or in chunks. What would make it fail:
    /// taking a chunked body as it stands, sizes and all, which no JSON reader parses.
    #[test]
    fn an_answer_reads_the_same_chunked_or_not() {
        let plain = parse_reply(b"HTTP/1.1 200 OK\r\ncontent-length: 7\r\n\r\n{\"a\":1}").unwrap();
        assert_eq!(
            (plain.status, plain.body.as_slice()),
            (200, &b"{\"a\":1}"[..])
        );
        let chunked = parse_reply(
            b"HTTP/1.1 503 X\r\ntransfer-encoding: chunked\r\n\r\n3\r\n{\"a\r\n4\r\n\":1}\r\n0\r\n\r\n",
        )
        .unwrap();
        assert_eq!(
            (chunked.status, chunked.body.as_slice()),
            (503, &b"{\"a\":1}"[..])
        );
        assert!(parse_reply(b"nothing").is_none());
    }
}

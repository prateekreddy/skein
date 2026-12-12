//! One request to a paired machine's pinned routes, with a body of any size (SKEIN-1743).
//!
//! [`super::pair::hello`] is one small JSON request and a 64 KiB answer. A job's files are a tar of
//! any size, sent as it is written, and the answer to a list of thousands of files can be longer
//! than that; and the far side may take minutes to answer (it starts a box first). So this is the
//! same handshake, over both pins, with the body streamed and the wait and the answer's size the
//! caller's to choose.

use super::pair::{only_loopback_in_a_test, open, parse_address, peers, Peer};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

/// What the far machine answered.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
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

/// Send one request to `peer`'s machine port over both pins: the body written as it goes, and the
/// answer read for as long and as far as `wait` says.
pub fn call(
    home: &Path,
    peer: &Peer,
    method: &str,
    path: &str,
    body: Body,
    wait: Wait,
) -> Result<Reply, String> {
    let pin = peer.fingerprint.clone().ok_or_else(|| {
        format!(
            "{} paired before machines pinned each other's certificates; pair with it again",
            peer.name
        )
    })?;
    let address = peer.address.as_deref().ok_or_else(|| {
        format!(
            "this machine does not know where {} is reached: {} paired with this one, so it \
             reaches this one and not the other way round",
            peer.name, peer.name
        )
    })?;
    let at = parse_address(address)?;
    only_loopback_in_a_test(&at)?;
    let id = super::pair::identity(home)?;
    let mut open = open(&id, &at, super::tls::Pin::Exactly(pin))?;
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {at}\r\nContent-Type: {content_type}\r\n\
         Content-Length: {len}\r\nConnection: close\r\n\r\n",
        content_type = body.content_type,
        len = body.len,
    );
    let lost = |e: std::io::Error| format!("{at} stopped answering: {e}");
    open.tls.write_all(head.as_bytes()).map_err(lost)?;
    (body.write)(&mut open.tls).map_err(lost)?;
    open.tls.flush().map_err(lost)?;
    open.tls.sock.set_read_timeout(Some(wait.for_answer)).ok();
    let mut raw = Vec::new();
    match (&mut open.tls).take(wait.max_reply).read_to_end(&mut raw) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof && !raw.is_empty() => {}
        Err(e) => return Err(format!("{at}'s answer could not be read: {e}")),
    }
    parse_reply(&raw).ok_or_else(|| format!("{at} answered, but not as a skein machine port does"))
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
    let body = if chunked {
        unchunk(rest)?
    } else {
        rest.to_vec()
    };
    Some(Reply { status, body })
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
mod tests {
    use super::*;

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

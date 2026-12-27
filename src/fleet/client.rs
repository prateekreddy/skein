//! The command line as a client of the cockpit's server (SKEIN-1519, decision 6 of the 2026-11
//! checkpoint): a verb that changes state and has a route asks the server to make the change, so
//! the server is the one process writing it, and starts the server when it is not answering.
//!
//! **Why the server and not a lock.** Two processes doing read-modify-write on the same files was
//! the problem, and a lock fixes the files but not the memory: the server keeps state a terminal's
//! process never sees — a box's restart hold, the board's caches, a refusal remembered since the
//! last login. A change made through the server is seen by all of it.
//!
//! **When there is no server to ask**, the verb runs here, as it always did:
//!
//! * none is installed in this fleet ([`server_path`] is not there). That is a fleet `bootstrap.sh`
//!   has not finished, a fleet whose cockpit was stopped with `skein cockpit-stop` (which takes the
//!   binary away on purpose), and a skein run from a source build with no fleet around it. A verb
//!   that refused there would refuse exactly when a person most needs the command line;
//! * the server that answers is fenced: this fleet does not own the volume, and a fenced server
//!   serves no route that writes;
//! * a test process that has not pinned `$SKEIN_SERVER_PORT`, whose default is the live cockpit's
//!   port, which no test may reach (`docs/decisions/tests-never-reach-a-live-fleet.md`).
//!
//! The verbs that stay standalone whatever the server is doing — `doctor`, `migrate`, `repoint`
//! and `attach` — never come here; `src/bin/skein.rs` says which verbs do.

use super::*;
use std::io::{Read, Write};
use std::net::TcpStream;

/// How long a server started here has to answer before the verb gives up and says so.
///
/// A server heals the fleet before it is ready (`heal_fleet`), and on a fleet that has just woken
/// that is tens of seconds of `exec`s. A minute is long enough for that and short enough that a
/// person who is told it failed is still at the terminal.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);

/// How long one "are you there" waits for its answer. The doorway holds the socket while no server
/// is behind it, so a connection is accepted and then simply not answered: silence is the answer
/// to time out on, not a refusal.
const PROBE: Duration = Duration::from_secs(3);

/// The request header that names the verb, which the server writes to its log beside the route
/// (`skein-server`'s `gate`), so the log says which writes came from the command line.
pub const VERB_HEADER: &str = "x-skein-verb";

/// The cockpit's server, answering, for one verb.
pub struct Server {
    addr: String,
    verb: String,
}

/// What one "are you there" found.
enum Probe {
    /// This fleet's server, serving.
    Ours,
    /// This fleet's server, fenced: it serves no route that writes.
    Fenced,
    /// A skein server that is still starting, in its words. It does nothing it is asked yet.
    Starting(String),
    /// The doorway, with no server behind it that stays up or answers, in its words.
    Stopped(String),
    /// Something answered, and it is not this fleet's server.
    NotOurs(String),
    /// Nothing answered in time.
    Silent,
}

/// The server for `verb`, started if it is not answering, or `None` where there is none to ask
/// (the module note says when). An `Err` is a server that was started and never answered, or
/// something else answering where it should be, each said in a sentence a person can act on.
pub fn server_for(verb: &str) -> Result<Option<Server>, String> {
    if !std::path::Path::new(&server_path()).is_file() {
        return Ok(None);
    }
    let Some(server) = server_at_its_port(verb) else {
        return Ok(None);
    };
    let found = server.probe();
    match found {
        Probe::Ours => return Ok(Some(server)),
        Probe::Fenced => return Ok(None),
        Probe::NotOurs(why) | Probe::Stopped(why) => return Err(why),
        Probe::Starting(_) | Probe::Silent => {}
    }
    let sandbox = fleet_sandbox();
    if let Probe::Starting(why) = found {
        eprintln!("{why} `skein {verb}` goes on when it is ready…");
    } else {
        eprintln!("skein: skein's server is not answering, so skein is starting it…");
        if let Err(why) = ensure_fleet_door(&sandbox) {
            return Err(server_never_answered(&server.addr, &sandbox, &why));
        }
    }
    let deadline = std::time::Instant::now() + ANSWER_WITHIN;
    loop {
        match server.probe() {
            Probe::Ours => return Ok(Some(server)),
            Probe::Fenced => return Ok(None),
            Probe::NotOurs(why) | Probe::Stopped(why) => return Err(why),
            Probe::Starting(why) if std::time::Instant::now() >= deadline => {
                return Err(format!(
                    "{why} Nothing was done: run `skein {verb}` again later."
                ))
            }
            Probe::Silent if std::time::Instant::now() >= deadline => {
                return Err(server_never_answered(
                    &server.addr,
                    &sandbox,
                    &format!(
                        "it did not answer within {} seconds",
                        ANSWER_WITHIN.as_secs()
                    ),
                ))
            }
            Probe::Starting(_) | Probe::Silent => std::thread::sleep(Duration::from_millis(300)),
        }
    }
}

/// The server on its port, not yet asked anything; `None` in a test that has not said which port.
fn server_at_its_port(verb: &str) -> Option<Server> {
    let pinned = std::env::var("SKEIN_SERVER_PORT").is_ok_and(|p| !p.trim().is_empty());
    (pinned || !crate::util::in_test()).then(|| Server {
        addr: format!("127.0.0.1:{}", server_sandbox_port()),
        verb: verb.to_string(),
    })
}

/// What this fleet's server answers to `GET path` for `verb`, or `None` when it is not serving:
/// nothing is started for it, and no answer is waited for longer than `within`.
pub fn ask_if_serving(verb: &str, path: &str, within: Duration) -> Option<serde_json::Value> {
    let server = server_at_its_port(verb)?;
    if !matches!(server.probe(), Probe::Ours) {
        return None;
    }
    match server.request("GET", path, None, true, Some(within)) {
        Ok((200, body)) => serde_json::from_str(&body).ok(),
        _ => None,
    }
}

/// The refusal when the server would not start, or started and never answered. Nothing was done,
/// and the two places that say why are the server's log and the doorway's pane.
fn server_never_answered(addr: &str, sandbox: &str, why: &str) -> String {
    format!(
        "skein started its server in {sandbox} and it is not answering on {addr} ({why}), so \
         nothing was done. {log} says why it did not start, as does `{pane}` in the sandbox; \
         `skein doctor` checks the rest.",
        log = server_log_path(),
        pane = doorway_pane_command(),
    )
}

/// What a server that is still starting says of it, or `None` for any other answer.
fn starting(body: &str) -> Option<String> {
    let said: serde_json::Value = serde_json::from_str(body).ok()?;
    (said["starting"] == true).then(|| said["error"].as_str().unwrap_or_default().to_string())
}

/// What the doorway says while no build of skein answers (`stopped_answer` in
/// `src/server-doorway.py`), or `None` for any other answer. It tells the owner alone why, and the
/// command.
fn stopped(body: &str) -> Option<String> {
    let said: serde_json::Value = serde_json::from_str(body).ok()?;
    if said["stopped"] != true {
        return None;
    }
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    let mut out = text(&said["error"]);
    for build in said["builds"].as_array().into_iter().flatten() {
        out += &format!(" {}: {}.", text(&build["build"]), text(&build["why"]));
    }
    out += " Nothing was done.";
    let (command, ends) = (text(&said["command"]), text(&said["ends"]));
    if !command.is_empty() {
        out += " To start skein again, run this on your host";
        if !ends.is_empty() {
            out += &format!(". {ends} The command");
        }
        out += &format!(": {command}");
    }
    Some(out)
}

/// The fleet's API token as it is on disk now, or `None` before the server has minted one. Read,
/// never minted: minting is the server's.
fn token() -> Option<crate::secret::Secret> {
    crate::secret::read(&crate::apiauth::token_path_in(&skein_home()))
        .ok()
        .flatten()
}

impl Server {
    /// Ask whether this fleet's server is serving: the fence question, which every server answers,
    /// fenced or not, and which writes nothing.
    fn probe(&self) -> Probe {
        let asked = || self.request("GET", "/api/fleet/owner", None, false, Some(PROBE));
        let mut answer = asked();
        // A server started a moment ago may have minted the token after this read it, or the
        // first request is what made it mint one: one more read and one more ask settle that.
        if matches!(answer, Ok((401, _))) {
            answer = asked();
        }
        match answer {
            Ok((200, body)) => match serde_json::from_str::<serde_json::Value>(&body) {
                Ok(v) if v["fenced"] == serde_json::json!(true) => Probe::Fenced,
                Ok(v) if v["fenced"] == serde_json::json!(false) => Probe::Ours,
                _ => Probe::NotOurs(self.not_ours("does not answer as skein's server")),
            },
            Ok((401, _)) => Probe::NotOurs(self.not_ours("refuses this volume's API token")),
            Ok((status, body)) => match starting(&body) {
                Some(why) => Probe::Starting(why),
                None => match stopped(&body) {
                    Some(why) => Probe::Stopped(why),
                    None => Probe::NotOurs(self.not_ours(&format!(
                        "answers {status} where skein's server answers 200"
                    ))),
                },
            },
            Err(_) => Probe::Silent,
        }
    }

    /// The refusal for something answering on the server's port that is not this fleet's server.
    fn not_ours(&self, how: &str) -> String {
        format!(
            "something on {addr} {how}, so it is not this fleet's server, and `skein {verb}` was \
             not sent to it; nothing was done. $SKEIN_SERVER_PORT names the port skein's server \
             listens on, and `skein doctor` says what is wrong with this fleet.",
            addr = self.addr,
            verb = self.verb,
        )
    }

    /// `method path` with `body` as JSON, answered as `T`: the route's own refusal is the error,
    /// in its words.
    pub fn call<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: serde_json::Value,
    ) -> Result<T, String> {
        let (status, text) = self
            .request(method, path, Some(&body), true, None)
            .map_err(|e| {
                format!(
                    "skein's server stopped answering during `skein {verb}` ({e}), so whether it \
                     finished is not known. `skein ls` and `skein repos` show where things are \
                     now; {log} says what the server did.",
                    verb = self.verb,
                    log = server_log_path(),
                )
            })?;
        if !(200..300).contains(&status) {
            let why = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_string))
                .unwrap_or_else(|| text.trim().to_string());
            return Err(match why.is_empty() {
                true => format!("skein's server answered {status} to `skein {}`", self.verb),
                false => why,
            });
        }
        let value: serde_json::Value = match text.trim() {
            "" => serde_json::Value::Null,
            text => serde_json::from_str(text)
                .map_err(|e| format!("skein's server answered something that is not JSON: {e}"))?,
        };
        serde_json::from_value(value)
            .map_err(|e| format!("skein's server answered in a shape this skein cannot read: {e}"))
    }

    /// One HTTP/1.1 exchange, `Connection: close`, read to the end. `wait` bounds the answer; a
    /// verb's own request has none, because a removal that deletes boxes takes as long as it takes.
    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
        named: bool,
        wait: Option<Duration>,
    ) -> std::io::Result<(u16, String)> {
        let mut stream = match wait {
            Some(wait) => TcpStream::connect_timeout(
                &self
                    .addr
                    .parse()
                    .map_err(|e| std::io::Error::other(format!("{e}")))?,
                wait,
            )?,
            None => TcpStream::connect(&self.addr)?,
        };
        stream.set_read_timeout(wait)?;
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
             Content-Type: application/json\r\nContent-Length: {len}\r\n",
            addr = self.addr,
            len = body.len(),
        );
        if let Some(token) = token() {
            // Exposed here and nowhere else: the request is the credential's delivery channel.
            head.push_str(&format!("Authorization: Bearer {}\r\n", token.expose()));
        }
        if named {
            head.push_str(&format!("{VERB_HEADER}: {}\r\n", self.verb));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        stream.write_all(body.as_bytes())?;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw)?;
        parse_response(&raw)
    }
}

/// The status and body of a whole HTTP/1.1 response, a chunked body decoded.
fn parse_response(raw: &[u8]) -> std::io::Result<(u16, String)> {
    let bad = |what: &str| std::io::Error::other(what.to_string());
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| bad("the answer ended before its headers did"))?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut body = &raw[split + 4..];
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| bad("the answer had no status line"))?;
    let chunked = head.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("transfer-encoding:") && l.contains("chunked")
    });
    if !chunked {
        return Ok((status, String::from_utf8_lossy(body).into_owned()));
    }
    let mut out = Vec::new();
    loop {
        let line_end = body
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| bad("a chunk had no size line"))?;
        let size = usize::from_str_radix(
            String::from_utf8_lossy(&body[..line_end])
                .split(';')
                .next()
                .unwrap_or("")
                .trim(),
            16,
        )
        .map_err(|_| bad("a chunk's size was not a number"))?;
        body = &body[line_end + 2..];
        if size == 0 {
            break;
        }
        if body.len() < size {
            return Err(bad("the answer ended inside a chunk"));
        }
        out.extend_from_slice(&body[..size]);
        body = body.get(size + 2..).unwrap_or_default();
    }
    Ok((status, String::from_utf8_lossy(&out).into_owned()))
}

/// `segment` made safe to stand as one segment of a URL's path.
pub fn path_segment(segment: &str) -> String {
    segment
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chunked answer is read whole, and a plain one as it came. What makes it fail: drop the
    /// chunked branch, and the body keeps the chunk sizes.
    #[test]
    fn an_answer_is_read_whole_chunked_or_not() {
        let plain = b"HTTP/1.1 400 Bad Request\r\ncontent-length: 4\r\n\r\nnope";
        assert_eq!(parse_response(plain).unwrap(), (400, "nope".to_string()));
        let chunked =
            b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n3\r\n{\"a\r\n4\r\n\":1}\r\n0\r\n\r\n";
        assert_eq!(
            parse_response(chunked).unwrap(),
            (200, "{\"a\":1}".to_string())
        );
        assert_eq!(path_segment("web app/x"), "web%20app%2Fx");
    }

    /// **A verb asked while the server is still starting waits for it, and is then sent**
    /// (SKEIN-2120). What would make it fail: that answer read as a program that is not skein's,
    /// which refuses the verb.
    #[test]
    fn a_verb_waits_for_a_server_that_is_starting() {
        use crate::testutil::{env_lock, env_pins, tempdir};
        let _env = env_lock();
        let dir = tempdir();
        std::fs::create_dir_all(dir.join(".skein")).unwrap();
        std::fs::write(dir.join(".skein/skein-server"), "").unwrap();
        let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = door.local_addr().unwrap().port().to_string();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", &dir)
            .set("SKEIN_SERVER_PORT", &port);
        let starting = r#"503 X|{"error":"skein is starting. It is …","starting":true}"#;
        let answers = [starting, starting, r#"200 OK|{"fenced":false}"#];
        let served = std::thread::spawn(move || {
            for answer in answers {
                let (mut asked, _) = door.accept().unwrap();
                let _ = asked.read(&mut [0; 2048]);
                let (status, body) = answer.split_once('|').unwrap();
                write!(
                    asked,
                    "HTTP/1.1 {status}\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
            }
        });
        assert!(matches!(server_for("new"), Ok(Some(_))));
        served.join().unwrap();
    }

    /// **A verb asked while no build of skein answers says so, with why and what starts it again**
    /// (SKEIN-2165). What would make it fail: that answer read as a program that is not skein's.
    #[test]
    fn a_verb_says_that_skein_is_stopped_and_what_starts_it() {
        use crate::testutil::{env_lock, env_pins, tempdir};
        let _env = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &dir).set("SKEIN_FLEET_ROOT", &dir);
        let said = |body: &str| stopped(body).unwrap();
        let mut answer = serde_json::json!({
            "error": "The cockpit is not running.", "stopped": true, "ends": "",
            "builds": [{ "build": "v2", "why": "it exited with status 1" }],
            "command": "sbx exec f start-door.sh",
        });
        let done = "The cockpit is not running. v2: it exited with status 1. Nothing was done.";
        assert_eq!(
            said(&answer.to_string()),
            format!("{done} To start skein again, run this on your host: sbx exec f start-door.sh")
        );
        answer["ends"] = "Your boxes' work ends.".into();
        assert!(said(&answer.to_string()).ends_with("ends. The command: sbx exec f start-door.sh"));

        let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = door.local_addr().unwrap().to_string();
        let served = std::thread::spawn(move || {
            let (mut asked, _) = door.accept().unwrap();
            let _ = asked.read(&mut [0; 2048]);
            let body = r#"{"error":"skein is stopped.","stopped":true}"#;
            write!(asked, "HTTP/1.1 503 X\r\nConnection: close\r\n\r\n{body}").unwrap();
        });
        let verb = "new".to_string();
        let found = Server { addr, verb }.probe();
        served.join().unwrap();
        assert!(
            matches!(found, Probe::Stopped(why) if why == "skein is stopped. Nothing was done.")
        );
    }
}

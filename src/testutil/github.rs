//! A fake GitHub for the lib tests: the REST API and git's push endpoint, at the address
//! `$SKEIN_GITHUB_API` is pinned to (`crate::github::api_base`), so no test asks the real one.
//!
//! Written for `gitgate::credentials`' tests and moved here when `crate::ci` needed the same thing.
//!
//! **One file, compiled twice** — as `testutil::github` inside the library's tests, and
//! `#[path]`-included by `tests/common/mod.rs` for the integration binaries. The crate boundary
//! means neither can call the other's: `testutil` is `#[cfg(test)]` inside the library, so no
//! integration binary reaches it, and the only other way to one copy would be test scaffolding made
//! `pub` in the shipped library. It does not force two *definitions*, though, which is the bargain
//! `box_script.rs` beside this file already makes, and why this is plain `std` with nothing from the
//! library in it. (SKEIN-566 asked for a `fake_github` on each side of the boundary; this is that
//! pair as one source, so the two cannot drift on what an unknown path gets.)
//!
//! **Strict by design, and a test relies on each part.** A path it was not told about is a 404,
//! matched on the path with the query left off; it does not look at the method, the headers or the
//! body. A stub that needs any of those (an `Authorization` check, a request body, a method, a
//! catch-all answer, a connection that dies) stays hand-rolled beside its test rather than making
//! this one permissive for everyone.

/// One answer of [`FakeGithub`]: a path (query left off), its status, its body, and any headers.
pub(crate) type GithubRoute = (String, u16, String, String);

/// A GitHub whose answers a test can change between checks, and which writes down every path it
/// was asked — so "flagged without probing" is a fact about requests, not about a field. It
/// serves the REST API and git's push endpoint alike, as `$SKEIN_GITHUB_API` makes it do for
/// [`crate::github::can_push_by_git`]; any path it was not told about is a 404.
pub(crate) struct FakeGithub {
    pub(crate) url: String,
    pub(crate) routes: std::sync::Arc<std::sync::Mutex<Vec<GithubRoute>>>,
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl FakeGithub {
    pub(crate) fn start(routes: Vec<GithubRoute>) -> FakeGithub {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes = std::sync::Arc::new(std::sync::Mutex::new(routes));
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (r, a) = (routes.clone(), asked.clone());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let url = head.split_whitespace().nth(1).unwrap_or("");
                let path = url.split('?').next().unwrap_or("").to_string();
                a.lock().unwrap().push(url.to_string());
                let (status, body, extra) = r
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(p, ..)| *p == path)
                    .map(|(_, s, b, h)| (*s, b.clone(), h.clone()))
                    .unwrap_or((404, r#"{"message":"Not Found"}"#.into(), String::new()));
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{extra}\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        FakeGithub {
            url: format!("http://127.0.0.1:{port}"),
            routes,
            asked,
        }
    }

    /// Answer `path` with `status` from now on.
    pub(crate) fn answer(&self, path: &str, status: u16) {
        let mut routes = self.routes.lock().unwrap();
        routes.retain(|(p, ..)| p != path);
        routes.push((path.into(), status, "{}".into(), String::new()));
    }

    /// Answer `path` with `status` and `body` from now on.
    pub(crate) fn answer_with(&self, path: &str, status: u16, body: &str) {
        let mut routes = self.routes.lock().unwrap();
        routes.retain(|(p, ..)| p != path);
        routes.push((path.into(), status, body.into(), String::new()));
    }

    /// Every request line's target, query included, in the order asked.
    pub(crate) fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

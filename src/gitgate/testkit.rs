//! Test helpers shared by more than one of this module's test files.

pub(super) fn now() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339("2026-08-13T12:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc)
}

/// A fresh `$SKEIN_HOME`, and a fleet root inside it, plus the guards that put both back. The
/// fleet root because [`super::decide`] reads the boxes' outboxes under it, and an unpinned one is
/// `/boxes`, a live fleet.
///
/// The pins come **last** so they drop **first**: bindings from one `let` are dropped in
/// reverse, so `$SKEIN_HOME` stops naming the temp directory before the temp directory is
/// removed, and it is put back on the unwinding path as well as the passing one.
pub(super) fn fresh_home() -> (
    crate::testutil::EnvGuard,
    crate::testutil::TempDir,
    crate::testutil::EnvPins,
) {
    let lock = crate::testutil::env_lock();
    let home = crate::testutil::tempdir();
    let mut env = crate::testutil::env_pins();
    env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
    env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
    (lock, home, env)
}

/// A stored token for each of `slugs`, so a grant for any of them has something to place: without
/// one, and with no GitHub App, [`super::decide`] refuses to approve (`token_blocker`).
pub(super) fn tokens_for(slugs: &[&str]) {
    for slug in slugs {
        super::store_repo_token(slug, "skein-test-pat").expect("a stored token");
    }
}

/// Repository `repo_id` (so its boxes, `<repo_id>-main`), at `slug`, registered under the first
/// identity, made with no credentials when there is none yet. A box of a repository with no
/// identity is given nothing (SKEIN-1643), and the tests calling this are about a grant, not
/// about that.
pub(super) fn repo_has_an_identity(repo_id: &str, slug: &str) {
    let id = super::update_identities(|ids| {
        if ids.identities.is_empty() {
            ids.identities.push(super::Identity {
                id: "me".into(),
                name: "Personal".into(),
                ..Default::default()
            });
        }
        Ok(ids.identities[0].id.clone())
    })
    .expect("an identity");
    let mut repos = crate::repos::load_repos().unwrap();
    repos.retain(|r| r.id != repo_id);
    repos.push(crate::repos::Repo {
        id: repo_id.into(),
        source: format!("https://github.com/{slug}.git"),
        identity: Some(id),
        ..Default::default()
    });
    crate::repos::save_repos(&repos).expect("register the repository");
}

/// [`repo_has_an_identity`] for the box these tests ask as: `web-main`, of `acme/web`.
pub(super) fn web_main_has_an_identity() {
    repo_has_an_identity("web", "acme/web");
}

/// File `r` as its box files a write request: one `write` envelope in that box's outbox, under the
/// fleet root the test pinned, which skein copies when it next reads the outbox. Returns `r`.
pub(super) fn filed(r: &super::Request) -> super::Request {
    let dir = std::path::PathBuf::from(crate::outbox::box_outbox_dir(&r.box_name));
    std::fs::create_dir_all(&dir).unwrap();
    let repo = if r.reads_only { "reads" } else { "repo" };
    let envelope = serde_json::json!({
        "schema": 1, "id": r.id, "kind": "write", "at": r.asked,
        "body": { repo: r.repo, "reason": r.reason },
    });
    std::fs::write(dir.join(format!("{}.json", r.id)), envelope.to_string()).unwrap();
    r.clone()
}

/// A server on this machine that answers each request with what `answer` says of its head and its
/// body, a status and JSON: where a made-up GitHub is.
pub(super) fn serve(
    mut answer: impl FnMut(&str, &[u8]) -> (u16, String) + Send + 'static,
) -> String {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
            let (head, body) = loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                got.extend_from_slice(&buf[..n]);
                let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") else {
                    if n == 0 {
                        break (String::from_utf8_lossy(&got).to_string(), Vec::new());
                    }
                    continue;
                };
                let head = String::from_utf8_lossy(&got[..at]).to_string();
                let long: usize = header(&head, "content-length").parse().unwrap_or(0);
                if got.len() >= at + 4 + long || n == 0 {
                    break (head, got[at + 4..].to_vec());
                }
            };
            let (status, reply) = answer(&head, &body);
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .as_bytes(),
            );
        }
    });
    format!("http://127.0.0.1:{port}")
}

/// The header `name` of a request, or nothing.
pub(super) fn header(head: &str, name: &str) -> String {
    head.lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default()
}

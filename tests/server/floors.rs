//! The floors, through the real server: each kind of decision has a lowest surface allowed to
//! answer it, read off the credential the call used (SKEIN-1565, TARGET 2c). Chat may answer a
//! question, deny anything and stop a box; deleting and removing a stored key are the host
//! terminal's (SKEIN-1944); everything else is the cockpit's.

use super::*;

/// The chat bridge's credential, as `apiauth::chat_token` would have minted it.
const CHAT_TOKEN: &str = "skein-test-chat-credential-not-the-api-token-0000000000000000000000";

fn serve(home: &Scratch) -> (Kid, String) {
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    (Kid(child), addr)
}

/// A fleet with the API token and a chat credential beside it.
fn chat_home(tag: &str) -> Scratch {
    let home = token_home(tag);
    std::fs::write(home.join("private/chat-token"), CHAT_TOKEN).unwrap();
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    std::fs::write(home.join("repos.json"), "[]").unwrap();
    std::fs::create_dir_all(home.join("boxes/web-main/inbox")).unwrap();
    home
}

/// One request carrying the chat credential and nothing else.
fn as_chat(addr: &str, method: &str, path: &str, body: &[u8]) -> (u16, String) {
    let mut raw = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {CHAT_TOKEN}\r\n\
         Connection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    raw.extend_from_slice(body);
    send(addr, &format!("{method} {path} (chat)"), &raw)
}

/// A box's write request, waiting.
fn write_request(home: &Scratch, id: &str) {
    let dir = fleet_root_in(home).join(".skein/gitgate/requests/web-main");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{id}.json")),
        format!(
            r#"{{"id":"{id}","box":"web-main","repo":"acme/docs","reason":"publish",
                "asked":"2026-12-15T10:00:00Z","state":"pending"}}"#
        ),
    )
    .unwrap();
}

/// **Chat cannot approve write access, is told why and where to approve it instead, and its deny
/// of the same request is taken.**
///
/// **What would make it fail**: the reply route not holding an answer to its kind's floor
/// (`reply::floor`), or reading the surface from anything but the credential; a deny from chat
/// refused along with the approval.
#[test]
fn chat_cannot_approve_write_access_and_its_deny_is_taken() {
    let home = chat_home("floor-write");
    write_request(&home, "20261215-110000-1");
    let (_kid, addr) = serve(&home);
    let r = ref_of(&addr, "git-write", "20261215-110000-1");

    let (code, raw) = as_chat(
        &addr,
        "POST",
        &format!("/api/queue/{r}"),
        br#"{"approve":true,"hours":24,"repo":"acme/docs"}"#,
    );
    assert_eq!(code, 403, "chat approved write access: {raw}");
    assert!(
        raw.contains(&format!(
            "Approving {r} from chat is refused: write access lets a box push to a repository, \
             so it needs the cockpit. Approve it in the cockpit's Inbox, or deny it from here."
        )),
        "the refusal does not say why or where: {raw}"
    );
    let decided = home.join("gitgate/web-main/20261215-110000-1.json");
    assert!(!decided.exists(), "a refused approval still recorded one");

    let (code, raw) = as_chat(
        &addr,
        "POST",
        &format!("/api/queue/{r}"),
        br#"{"approve":false,"hours":24,"repo":"acme/docs"}"#,
    );
    assert_eq!(code, 200, "chat's deny was refused: {raw}");
    let record: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&decided)
            .unwrap_or_else(|e| panic!("no decision at {}: {e}", decided.display())),
    )
    .unwrap();
    assert_eq!(record["state"], "denied", "{record}");
}

/// **Chat answers a box's question**, and the answer reaches the box.
///
/// **What would make it fail**: a question's floor set above chat; the gate refusing chat the
/// reply route.
#[test]
fn chat_answers_a_question() {
    let home = chat_home("floor-question");
    let queue = fleet_root_in(&home).join(".skein/asks/requests/web-main");
    std::fs::create_dir_all(&queue).unwrap();
    std::fs::write(
        queue.join("q-7f3a0101.json"),
        r#"{"id":"q-7f3a0101","box":"web-main","question":"staging or the stub?",
            "options":["Staging","The stub"],"asked":"2026-12-15T10:12:00Z"}"#,
    )
    .unwrap();
    let (_kid, addr) = serve(&home);
    let r = ref_of(&addr, "question", "q-7f3a0101");

    let (code, raw) = as_chat(
        &addr,
        "POST",
        &format!("/api/queue/{r}"),
        br#"{"question":"staging or the stub?","options":["Staging","The stub"],"answer":"Staging"}"#,
    );
    assert_eq!(code, 200, "chat could not answer a question: {raw}");
    let inbox: Vec<String> = std::fs::read_dir(home.join("boxes/web-main/inbox"))
        .map(|d| {
            d.flatten()
                .map(|e| std::fs::read_to_string(e.path()).unwrap())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        inbox.iter().any(|line| line.contains("Staging")),
        "the answer did not reach the box: {inbox:?}"
    );
}

/// **Chat reaches no route outside its floor, and cannot become a browser session**; it reads the
/// queue.
///
/// **What would make it fail**: the gate letting a chat credential through to any route that
/// is not on `apiauth::chat_may_reach`, or matching it by prefix; the `?t=` exchange or the cookie
/// taking the chat credential as the API token.
#[test]
fn chat_reaches_no_route_above_its_floor() {
    let home = chat_home("floor-routes");
    let (_kid, addr) = serve(&home);

    let (code, raw) = as_chat(&addr, "GET", "/api/queue", b"");
    assert_eq!(code, 200, "chat could not read the queue: {raw}");

    for (method, path) in [
        ("GET", "/api/boxes"),
        ("GET", "/api/settings"),
        ("POST", "/api/settings"),
        ("GET", "/api/fleet/git-grants"),
        ("POST", "/api/boxes/web-main/destroy"),
        ("POST", "/api/boxes/web-main/rules"),
        ("POST", "/api/boxes/web-main/stop/extra"),
        ("POST", "/api/queue/abcde/more"),
        ("GET", "/api/queue/../settings"),
    ] {
        let (code, raw) = as_chat(&addr, method, path, b"{}");
        assert_eq!(code, 403, "chat reached {method} {path}: {raw}");
        assert!(
            raw.contains(
                "From chat you can answer a box's question, deny a request or stop a box, and \
                 nothing else: everything more needs the cockpit."
            ),
            "{method} {path} was refused without the reason: {raw}"
        );
    }

    let (code, raw) = http_get_unauthenticated(&addr, &format!("/?t={CHAT_TOKEN}"));
    assert!(
        code == 200 && !raw.to_ascii_lowercase().contains("set-cookie"),
        "the chat credential was exchanged for a cockpit session: {raw}"
    );
    let cookie = format!(
        "GET /api/boxes HTTP/1.1\r\nHost: {addr}\r\nCookie: skein_api={CHAT_TOKEN}\r\n\
         Connection: close\r\n\r\n"
    );
    let (code, raw) = send(&addr, "GET /api/boxes (chat cookie)", cookie.as_bytes());
    assert_eq!(
        code, 401,
        "a chat credential in the cookie opened the API: {raw}"
    );
}

/// **The cockpit's credential is unchanged**: its link still becomes a session, the session still
/// reaches every route, and its approval of a permission prompt chat may not approve is taken.
///
/// **What would make it fail**: the API token read as chat, or the reply floor held against the
/// cockpit; the `?t=` exchange broken by the gate's new surface read.
#[test]
fn the_cockpit_credential_is_unchanged() {
    let home = chat_home("floor-cockpit");
    let outbox = fleet_root_in(&home).join(".skein/outbox/web-main");
    std::fs::create_dir_all(&outbox).unwrap();
    let now = chrono::Utc::now().to_rfc3339();
    std::fs::write(
        outbox.join("toolu_01floor.json"),
        serde_json::json!({"schema": 1, "id": "toolu_01floor", "kind": "permission", "at": now,
            "body": {"session": "s1", "tool": "Bash", "input": {"command": "ls"}, "rules": []}})
        .to_string(),
    )
    .unwrap();
    // The box's repo and its store. The engine's signal is in the box's own reports (SKEIN-1896).
    let store = home.join("store");
    std::fs::create_dir_all(store.join("status")).unwrap();
    std::fs::write(
        home.join("repos.json"),
        serde_json::json!([{"id": "web", "source": "https://example.com/web.git",
            "store": store, "agent": "claude"}])
        .to_string(),
    )
    .unwrap();
    let beat = || {
        std::fs::write(
            engine_report(&home, "web-main"),
            serde_json::json!({"box": "web-main", "from": "mod", "shape": "attention-1",
                "state": "permission", "at": chrono::Utc::now().to_rfc3339(),
                "seen": chrono::Utc::now().to_rfc3339(), "session": "s1"})
            .to_string(),
        )
        .unwrap();
    };
    beat();
    let (_kid, addr) = serve(&home);

    let (code, raw) = http_get_unauthenticated(&addr, &format!("/?t={API_TOKEN}"));
    assert!(
        code == 303 && raw.contains(&format!("skein_api={API_TOKEN}")),
        "the cockpit link no longer becomes a session: {raw}"
    );
    let cookie = format!(
        "GET /api/boxes HTTP/1.1\r\nHost: {addr}\r\nCookie: skein_api={API_TOKEN}\r\n\
         Connection: close\r\n\r\n"
    );
    let (code, raw) = send(&addr, "GET /api/boxes (cockpit cookie)", cookie.as_bytes());
    assert_eq!(code, 200, "the cockpit session lost a route: {raw}");

    let r = ref_of(&addr, "permission", "toolu_01floor");
    beat();
    let allow = br#"{"tool":"Bash","input":{"command":"ls"},"rules":[],"decision":"allow"}"#;
    let (code, raw) = as_chat(&addr, "POST", &format!("/api/queue/{r}"), allow);
    assert_eq!(code, 403, "chat allowed a tool: {raw}");
    beat();
    let (code, raw) = http_post(
        &addr,
        &format!("/api/queue/{r}"),
        "Content-Type: application/json\r\n",
        allow,
    );
    assert_eq!(code, 200, "the cockpit's approval was refused: {raw}");
    let answer = home.join("boxes/web-main/permission/toolu_01floor.json");
    let written: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&answer)
            .unwrap_or_else(|e| panic!("no answer at {}: {e}", answer.display())),
    )
    .unwrap();
    assert_eq!(written["decision"], "allow", "{written}");
}

/// One request with `credential` as its `Bearer`, or as the cockpit's cookie when `cookie`.
fn carrying(
    addr: &str,
    credential: &str,
    cookie: bool,
    method: &str,
    path: &str,
    body: &[u8],
) -> (u16, String) {
    let auth = match cookie {
        true => format!("Cookie: skein_api={credential}"),
        false => format!("Authorization: Bearer {credential}"),
    };
    let mut raw = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{auth}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    raw.extend_from_slice(body);
    send(addr, &format!("{method} {path}"), &raw)
}

/// **The host terminal's floor: a delete and a stored key's removal refuse the cockpit's
/// credential, as its link's cookie or as a `Bearer`, with a sentence naming the host terminal and
/// the credential that does it; the host's credential reaches both; and the host's credential is
/// never a browser session** (SKEIN-1944, owner answer Q6a).
///
/// One route of each class the floor holds: removing a repo (a delete) and forgetting a
/// work-tracking connection's token (a stored key). The repo is still registered after the
/// cockpit's call, so the refusal came before the handler, and gone after the host's. Host actions
/// have no route on the floor (`apiauth::host_floor` says why). That the command line still
/// reaches a floored route is `skein remove` in `cliclient.rs`, which goes through this gate.
///
/// **What would make it fail**: the gate not holding `apiauth::host_floor` (the cockpit's remove
/// goes through, and the repo is gone); the floor held against the host's credential too
/// (`surface` not reading it); the host's credential taken from the cookie or by the `?t=`
/// exchange.
#[test]
fn the_host_floor_holds_deletes_and_stored_keys_at_the_host_terminal() {
    let home = chat_home("floor-host");
    let store = home.join("store");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(
        home.join("repos.json"),
        serde_json::json!([{"id": "web", "source": "https://example.com/web.git",
            "store": store, "agent": "claude"}])
        .to_string(),
    )
    .unwrap();
    let (_kid, addr) = serve(&home);
    let registered = || {
        std::fs::read_to_string(home.join("repos.json"))
            .unwrap()
            .contains("\"web\"")
    };
    let remove = br#"{"name":"web","confirm":"flag"}"#;
    let held = |code: u16, raw: &str, what: &str| {
        assert_eq!(
            code, 403,
            "{what} reached a route the host's floor holds: {raw}"
        );
        assert!(
            raw.contains("This is done from the host terminal, not the cockpit")
                && raw.contains("~/.skein/private/host-token")
                && raw.contains(r#""floor":"host""#),
            "{what} was refused without saying where it is done instead: {raw}"
        );
    };

    for (method, path, body) in [
        ("DELETE", "/api/repos/web", &remove[..]),
        ("DELETE", "/api/sync/connections/plane/token", b""),
    ] {
        let (code, raw) = carrying(&addr, API_TOKEN, true, method, path, body);
        held(
            code,
            &raw,
            &format!("the cockpit's session, {method} {path}"),
        );
        let (code, raw) = carrying(&addr, API_TOKEN, false, method, path, body);
        held(code, &raw, &format!("the API token, {method} {path}"));
        let (code, raw) = carrying(&addr, HOST_TOKEN, true, method, path, body);
        assert_eq!(
            code, 401,
            "the host's credential worked as a cookie, {method} {path}: {raw}"
        );
    }
    assert!(registered(), "a refused remove removed the repo");

    let (code, raw) = carrying(
        &addr,
        HOST_TOKEN,
        false,
        "DELETE",
        "/api/sync/connections/plane/token",
        b"",
    );
    assert!(
        !raw.contains(r#""floor":"host""#),
        "the host's credential was held below its own floor ({code}): {raw}"
    );
    let (code, raw) = carrying(&addr, HOST_TOKEN, false, "DELETE", "/api/repos/web", remove);
    assert_eq!(code, 200, "the host could not remove the repo: {raw}");
    assert!(
        !registered(),
        "the host's remove left the repo registered: {raw}"
    );

    let (_, raw) = http_get_unauthenticated(&addr, &format!("/?t={HOST_TOKEN}"));
    assert!(
        !raw.to_ascii_lowercase().contains("set-cookie"),
        "the host's credential was exchanged for a cockpit session: {raw}"
    );
}

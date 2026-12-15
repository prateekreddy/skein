//! The one reply path, through the real server: every kind of owner decision is answered by its
//! row's short ref, `POST /api/queue/:ref` (SKEIN-1563). A question and a disk ask are answered
//! this way in `asks.rs`; the other four kinds are here, with the refs themselves.

use super::*;

/// A server over `home`, with its fleet under it.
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

fn fresh_home(tag: &str) -> Scratch {
    let home = token_home(tag);
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    std::fs::write(home.join("repos.json"), "[]").unwrap();
    std::fs::create_dir_all(home.join("boxes/web-main/inbox")).unwrap();
    home
}

fn body_of(raw: &str) -> serde_json::Value {
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {raw}"))
}

/// A box's package request, in its old drop-box.
fn package_request(home: &Scratch, id: &str, package: &str) {
    let dir = fleet_root_in(home).join(".skein/substrate/requests/web-main");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{id}.json")),
        serde_json::json!({"id": id, "box": "web-main", "kind": "apt", "packages": [package],
            "why": "the tests need it", "asked": "2026-12-15T10:00:00Z"})
        .to_string(),
    )
    .unwrap();
}

/// **A package request is denied by its ref**, and the host records the denial for that box and
/// that request; a body that names another box is refused before anything is recorded.
///
/// **What would make it fail**: `/api/queue/:ref` not routed, or not handing a `package` ref to
/// `substrate::fleet_decide`; the row given no ref; the box taken from the body over the ref's.
#[test]
fn a_package_request_is_denied_by_its_ref() {
    let home = fresh_home("reply-package");
    package_request(&home, "20261215-100000-1", "libnss3");
    let (_kid, addr) = serve(&home);

    let r = ref_of(&addr, "package", "20261215-100000-1");
    assert!(
        skein::reply::typed(&r).as_deref() == Some(r.as_str()) && r.len() == 5,
        "the ref is not five characters of the alphabet: {r:?}"
    );
    let (code, raw) = http_post(
        &addr,
        &format!("/api/queue/{r}"),
        "Content-Type: application/json\r\n",
        br#"{"box":"web-other","approve":false,"remember":false,"kind":"apt","packages":["libnss3"]}"#,
    );
    assert_eq!(code, 400, "an answer naming another box was taken: {raw}");
    assert!(raw.contains("Nothing was recorded"), "{raw}");
    assert!(
        !home.join("substrate/web-main").exists(),
        "a refused answer still recorded a decision"
    );

    let (code, raw) = http_post(
        &addr,
        &format!("/api/queue/{r}"),
        "Content-Type: application/json\r\n",
        br#"{"approve":false,"remember":false,"kind":"apt","packages":["libnss3"]}"#,
    );
    assert_eq!(code, 200, "{raw}");
    let decided = home.join("substrate/web-main/20261215-100000-1.json");
    let record: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&decided)
            .unwrap_or_else(|e| panic!("no decision at {}: {e}", decided.display())),
    )
    .unwrap();
    assert_eq!(record["state"], "denied", "{record}");
}

/// **A write request is denied by its ref**, and the host records the denial.
///
/// **What would make it fail**: a `git-write` ref not handed to `gitgate::fleet_decide`, or handed
/// another request's id.
#[test]
fn a_write_request_is_denied_by_its_ref() {
    let home = fresh_home("reply-write");
    let dir = fleet_root_in(&home).join(".skein/gitgate/requests/web-main");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("20261215-100000-2.json"),
        r#"{"id":"20261215-100000-2","box":"web-main","repo":"acme/docs","reason":"publish",
            "asked":"2026-12-15T10:00:00Z","state":"pending"}"#,
    )
    .unwrap();
    let (_kid, addr) = serve(&home);

    let (code, raw) = answer_by_ref(
        &addr,
        "git-write",
        "20261215-100000-2",
        br#"{"approve":false,"hours":24,"repo":"acme/docs"}"#,
    );
    assert_eq!(code, 200, "{raw}");
    let decided = home.join("gitgate/web-main/20261215-100000-2.json");
    let record: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&decided)
            .unwrap_or_else(|e| panic!("no decision at {}: {e}", decided.display())),
    )
    .unwrap();
    assert_eq!(record["state"], "denied", "{record}");
}

/// **A permission prompt is answered by its ref**, and the answer the box's plugin polls for is
/// written. The prompt is offered only while the session that filed it is the one beating, so the
/// box's engine signal says so.
///
/// **What would make it fail**: a `permission` ref not handed to `permask::answer`, or the
/// decision not carried through.
#[test]
fn a_permission_prompt_is_answered_by_its_ref() {
    let home = fresh_home("reply-permission");
    let outbox = fleet_root_in(&home).join(".skein/outbox/web-main");
    std::fs::create_dir_all(&outbox).unwrap();
    let now = chrono::Utc::now().to_rfc3339();
    std::fs::write(
        outbox.join("toolu_01reply.json"),
        serde_json::json!({"schema": 1, "id": "toolu_01reply", "kind": "permission", "at": now,
            "body": {"session": "s1", "tool": "Bash", "input": {"command": "ls"}, "rules": []}})
        .to_string(),
    )
    .unwrap();
    // The box's repo, whose store is where the engine's signals are read from: only a permission
    // prompt needs one.
    let store = home.join("store");
    std::fs::create_dir_all(store.join("status")).unwrap();
    std::fs::write(
        home.join("repos.json"),
        serde_json::json!([{"id": "web", "source": "https://example.com/web.git",
            "store": store}])
        .to_string(),
    )
    .unwrap();
    let beat = || {
        std::fs::write(
            store.join("status/web-main.mod.json"),
            serde_json::json!({"box": "web-main", "from": "mod", "shape": "attention-1",
                "state": "permission", "at": chrono::Utc::now().to_rfc3339(),
                "seen": chrono::Utc::now().to_rfc3339(), "session": "s1"})
            .to_string(),
        )
        .unwrap();
    };
    beat();
    let (_kid, addr) = serve(&home);

    let r = ref_of(&addr, "permission", "toolu_01reply");
    beat();
    let (code, raw) = http_post(
        &addr,
        &format!("/api/queue/{r}"),
        "Content-Type: application/json\r\n",
        br#"{"tool":"Bash","input":{"command":"ls"},"rules":[],"decision":"deny"}"#,
    );
    assert_eq!(code, 200, "{raw}");
    let answer = home.join("boxes/web-main/permission/toolu_01reply.json");
    let written: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&answer)
            .unwrap_or_else(|e| panic!("no answer at {}: {e}", answer.display())),
    )
    .unwrap();
    assert_eq!(written["decision"], "deny", "{written}");
}

/// **A box's ask to change a standing rule is declined by its ref**, and the rule-asks list says
/// it was declined. Anything but accept or decline is refused: the ref answers the ask, and the
/// rules route's own edits are not answers.
///
/// **What would make it fail**: a `rule` ref not handed to `box_rules::change_box_rules` with the
/// ask's id; another action let through.
#[test]
fn a_rule_ask_is_declined_by_its_ref() {
    let home = fresh_home("reply-rule");
    let outbox = fleet_root_in(&home).join(".skein/outbox/web-main");
    std::fs::create_dir_all(&outbox).unwrap();
    std::fs::write(
        outbox.join("p-0001reply.json"),
        r#"{"schema":1,"id":"p-0001reply","kind":"rule","at":"2026-12-15T10:00:00Z",
            "body":{"change":"add","text":"run clippy first","scope":"box","reason":"it failed twice"}}"#,
    )
    .unwrap();
    let (_kid, addr) = serve(&home);

    let r = ref_of(&addr, "rule", "p-0001reply");
    let (code, raw) = http_post(
        &addr,
        &format!("/api/queue/{r}"),
        "Content-Type: application/json\r\n",
        br#"{"action":"add","text":"something else"}"#,
    );
    assert_eq!(code, 400, "an edit was taken as an answer: {raw}");
    let (code, raw) = http_post(
        &addr,
        &format!("/api/queue/{r}"),
        "Content-Type: application/json\r\n",
        br#"{"action":"decline"}"#,
    );
    assert_eq!(code, 200, "{raw}");
    let (_, raw) = http_get(&addr, "/api/fleet/rule-asks");
    let asks = body_of(&raw);
    let ask = asks
        .as_array()
        .and_then(|a| a.iter().find(|x| x["id"] == "p-0001reply"))
        .unwrap_or_else(|| panic!("the ask is not listed: {asks}"));
    assert_eq!(ask["state"], "declined", "{ask}");
}

/// **A ref is never given twice, across a restart too, and an old one answers nothing.**
///
/// A request gets a ref and is answered by it; the server stops, and the ref is old enough to be
/// let go from the list. A new request after the restart gets a ref of its own,
/// not the one let go, and posting the old ref is refused as naming nothing.
///
/// **What would make it fail**: the counter kept in memory or recomputed from the list, so a
/// restarted server, or one whose list was pruned, spells the first ref again; refs derived from
/// anything the next request can repeat.
#[test]
fn a_ref_is_never_given_twice_across_a_restart() {
    let home = fresh_home("reply-restart");
    package_request(&home, "20261215-100000-3", "libnss3");
    let first = {
        let (_kid, addr) = serve(&home);
        let first = ref_of(&addr, "package", "20261215-100000-3");
        let (code, raw) = http_post(
            &addr,
            &format!("/api/queue/{first}"),
            "Content-Type: application/json\r\n",
            br#"{"approve":false,"remember":false,"kind":"apt","packages":["libnss3"]}"#,
        );
        assert_eq!(code, 200, "{raw}");
        first
    };
    // Its ref given long enough ago to be let go, now its request is answered.
    let path = home.join("queue-refs.json");
    let mut kept: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("the refs are kept on disk")).unwrap();
    kept["refs"][&first]["since"] = serde_json::json!("2026-01-01T00:00:00Z");
    std::fs::write(&path, kept.to_string()).unwrap();
    package_request(&home, "20261215-100000-4", "libvips");

    let (_kid, addr) = serve(&home);
    let second = ref_of(&addr, "package", "20261215-100000-4");
    assert_ne!(
        second, first,
        "after a restart the next request was given the ref an earlier one had"
    );
    let kept: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(
        kept["refs"].get(&first).is_none(),
        "the old ref was not let go, so this proves nothing about the counter: {kept}"
    );
    let (code, raw) = http_post(
        &addr,
        &format!("/api/queue/{first}"),
        "Content-Type: application/json\r\n",
        br#"{"approve":false,"remember":false,"kind":"apt","packages":["libnss3"]}"#,
    );
    assert_eq!(code, 404, "an old ref answered something: {raw}");
    assert!(
        raw.contains(&format!("Nothing in the queue has the ref {first}.")),
        "{raw}"
    );
}

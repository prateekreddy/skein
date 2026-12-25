//! The agent's own question dialog, answered from the cockpit or a chat surface through the one
//! reply path, by the real server (SKEIN-1369).
//!
//! The box's plugin files an `AskUserQuestion` call as a `permission` envelope
//! (`src/plugin/hooks/dialog.ts`), and the owner's answer is written where the plugin waits on it,
//! under the box's read-only state. Each test names the property it holds and the change that would
//! break it.

use super::*;

/// The chat bridge's credential, as `apiauth::chat_token` would have minted it.
const CHAT_TOKEN: &str = "skein-test-chat-credential-not-the-api-token-1369136913691369136913";

const QUESTION: &str = "Which database should the tests use?";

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

/// A fleet with two boxes of one repo, a chat credential, and `web-main`'s engine beating as
/// session `s1`: an ask is offered only while the session that filed it beats.
fn home_with_two_boxes(tag: &str) -> Scratch {
    let home = token_home(tag);
    std::fs::write(home.join("private/chat-token"), CHAT_TOKEN).unwrap();
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    let store = home.join("store");
    std::fs::create_dir_all(store.join("status")).unwrap();
    std::fs::write(
        home.join("repos.json"),
        serde_json::json!([{"id": "web", "source": "https://example.com/web.git", "store": store}])
            .to_string(),
    )
    .unwrap();
    for b in ["web-main", "web-two"] {
        std::fs::create_dir_all(home.join(format!("boxes/{b}/inbox"))).unwrap();
    }
    home
}

/// `name`'s engine says session `s1` is beating, asking a question.
fn beat(home: &Scratch, name: &str) {
    let now = chrono::Utc::now().to_rfc3339();
    std::fs::write(
        engine_report(home, name),
        serde_json::json!({"box": name, "from": "mod", "shape": "attention-1",
            "state": "question", "at": now, "seen": now, "session": "s1"})
        .to_string(),
    )
    .unwrap();
}

/// The input of the dialog the agent opened.
fn questions() -> serde_json::Value {
    serde_json::json!({"questions": [{"question": QUESTION, "header": "Database",
        "options": [{"label": "Postgres", "description": "as production"},
                    {"label": "SQLite", "description": "no server"}],
        "multiSelect": false}]})
}

/// `name` files its question dialog `id`, as the plugin does.
fn file_dialog(home: &Scratch, name: &str, id: &str) {
    file_in_outbox(
        home,
        name,
        id,
        "permission",
        serde_json::json!({"session": "s1", "tool": "AskUserQuestion", "input": questions(),
            "rules": [], "agent": ""}),
    );
}

/// One POST carrying `auth` as its bearer, or no credential at all.
fn post_as(addr: &str, auth: Option<&str>, path: &str, body: &[u8]) -> (u16, String) {
    let bearer = auth
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let mut raw = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\n{bearer}Connection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    raw.extend_from_slice(body);
    send(addr, &format!("POST {path}"), &raw)
}

/// The body that answers the dialog as it was shown, with `extra` fields over it.
fn answer_body(extra: serde_json::Value) -> Vec<u8> {
    let mut b = serde_json::json!({"tool": "AskUserQuestion", "input": questions(), "rules": []});
    for (k, v) in extra.as_object().unwrap() {
        b[k] = v.clone();
    }
    b.to_string().into_bytes()
}

/// The row of the queue drawn from request `id`.
fn row_of(addr: &str, id: &str) -> serde_json::Value {
    let (_, raw) = http_get(addr, "/api/queue");
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    let q: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    q["waiting"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == id).cloned())
        .unwrap_or_default()
}

/// **A question dialog is answered by its ref with the words chosen, from chat as from the
/// cockpit; it is never "allowed"; nothing without a credential answers it; and the first answer is
/// the one that counts.**
///
/// The answer is written where the plugin waits for it, `boxes/<box>/permission/<id>.json`, naming
/// the question and the label chosen. The row says the question in a sentence a chat can send.
///
/// **What would make it fail**, one per assertion, in order: the gate letting an unauthenticated
/// call through to the reply route; `request::floor` letting chat allow a permission row, or
/// `permask::check_answers` letting a question be allowed (the dialog would be answered with
/// nothing); an answer naming a question the box did not ask taken; `request::floor` holding a
/// question's answer to the cockpit (the phone could not answer it); the answers not carried to the
/// file the plugin reads; `util::write_once` not refusing a second answer.
#[test]
fn a_question_dialog_is_answered_with_words_by_its_ref_and_never_allowed() {
    let home = home_with_two_boxes("dialog-answer");
    file_dialog(&home, "web-main", "toolu_01ask");
    beat(&home, "web-main");
    let (_kid, addr) = serve(&home);
    let r = ref_of(&addr, "permission", "toolu_01ask");
    let path = format!("/api/queue/{r}");
    let answer = home.join("boxes/web-main/permission/toolu_01ask.json");
    assert_eq!(
        row_of(&addr, "toolu_01ask")["says"],
        format!("web-main asks you: {QUESTION}"),
        "the row does not say the question"
    );

    beat(&home, "web-main");
    let said = answer_body(serde_json::json!({"decision": "answer",
        "answers": {QUESTION: "Postgres"}}));
    let (code, raw) = post_as(&addr, None, &path, &said);
    assert_eq!(code, 401, "an answer with no credential was taken: {raw}");
    assert!(!answer.exists(), "an unauthenticated answer was written");

    let (code, raw) = post_as(
        &addr,
        Some(CHAT_TOKEN),
        &path,
        &answer_body(serde_json::json!({"decision": "allow"})),
    );
    assert_eq!(code, 403, "chat allowed a permission row: {raw}");
    let (code, raw) = http_post(
        &addr,
        &path,
        "Content-Type: application/json\r\n",
        &answer_body(serde_json::json!({"decision": "allow"})),
    );
    assert_eq!(
        code, 400,
        "a question was allowed rather than answered: {raw}"
    );
    let (code, raw) = http_post(
        &addr,
        &path,
        "Content-Type: application/json\r\n",
        &answer_body(serde_json::json!({"decision": "answer",
            "answers": {"Shall I delete the tests?": "Yes"}})),
    );
    assert_eq!(
        code, 400,
        "an answer to a question it never asked was taken: {raw}"
    );
    assert!(!answer.exists(), "a refused answer was written");

    beat(&home, "web-main");
    let (code, raw) = post_as(&addr, Some(CHAT_TOKEN), &path, &said);
    assert_eq!(code, 200, "chat could not answer the question: {raw}");
    let written: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&answer)
            .unwrap_or_else(|e| panic!("no answer at {}: {e}", answer.display())),
    )
    .unwrap();
    assert_eq!(written["decision"], "answer", "{written}");
    assert_eq!(written["answers"][QUESTION], "Postgres", "{written}");
    assert_eq!(written["box"], "web-main", "{written}");

    let (code, raw) = http_post(
        &addr,
        &path,
        "Content-Type: application/json\r\n",
        &answer_body(serde_json::json!({"decision": "answer", "answers": {QUESTION: "SQLite"}})),
    );
    assert_eq!(code, 409, "a second answer was not refused: {raw}");
    assert!(
        super::movestream::why_of(&raw).contains("answered \"Postgres\""),
        "the second answer was not told what the first said: {raw}"
    );
    let still: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&answer).unwrap()).unwrap();
    assert_eq!(
        still["answers"][QUESTION], "Postgres",
        "the second answer replaced the first"
    );
}

/// **One box's ref cannot answer another box's question, and an answer to an ask that is no longer
/// waiting is refused.**
///
/// Two boxes file a dialog under the same id. The ref names one box; a body that names the other is
/// refused, and an answer by the first box's ref lands in the first box's state alone. The second
/// box then settles its dialog in its terminal (a withdrawal), and an answer by its ref, sent after,
/// is refused and written nowhere.
///
/// **What would make it fail**: the reply route taking the box from the body over the ref's; the
/// answer path derived from anything but the ref's box; `permask::answer` answering an ask that is
/// no longer offered (a withdrawn one), which a late press from the Inbox or the phone would be.
#[test]
fn a_ref_answers_only_its_own_box_and_only_while_its_ask_waits() {
    let home = home_with_two_boxes("dialog-boxes");
    file_dialog(&home, "web-main", "toolu_01same");
    file_dialog(&home, "web-two", "toolu_01same");
    beat(&home, "web-main");
    beat(&home, "web-two");
    let (_kid, addr) = serve(&home);
    // Both rows, each with its ref, read from one queue: the queue's lists are kept a few seconds,
    // so the second box's row may come a read after the first's.
    let refs = |rows: &[serde_json::Value]| -> Option<(String, String)> {
        let of = |name: &str| {
            rows.iter()
                .find(|r| r["id"] == "toolu_01same" && r["name"] == name)
                .and_then(|r| r["ref"].as_str())
                .map(str::to_string)
        };
        Some((of("web-main")?, of("web-two")?))
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let (one, two) = loop {
        let (_, raw) = http_get(&addr, "/api/queue");
        let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        let q: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
        let rows = q["waiting"].as_array().cloned().unwrap_or_default();
        if let Some(both) = refs(&rows) {
            break both;
        }
        assert!(
            Instant::now() < deadline,
            "no row with a ref for both boxes' dialogs: {raw}"
        );
        beat(&home, "web-main");
        beat(&home, "web-two");
        std::thread::sleep(Duration::from_millis(300));
    };
    assert_ne!(one, two, "two boxes' asks share a ref");
    let said = |extra: serde_json::Value| answer_body(extra);
    let answers = serde_json::json!({QUESTION: "SQLite"});

    beat(&home, "web-main");
    beat(&home, "web-two");
    let (code, raw) = http_post(
        &addr,
        &format!("/api/queue/{one}"),
        "Content-Type: application/json\r\n",
        &said(serde_json::json!({"box": "web-two", "decision": "answer", "answers": answers})),
    );
    assert_eq!(code, 400, "a ref answered another box's ask: {raw}");
    let (code, raw) = http_post(
        &addr,
        &format!("/api/queue/{one}"),
        "Content-Type: application/json\r\n",
        &said(serde_json::json!({"decision": "answer", "answers": answers})),
    );
    assert_eq!(code, 200, "{raw}");
    assert!(home
        .join("boxes/web-main/permission/toolu_01same.json")
        .exists());
    assert!(
        !home
            .join("boxes/web-two/permission/toolu_01same.json")
            .exists(),
        "web-main's answer reached web-two"
    );

    // web-two's person answered in the terminal: the plugin withdraws the ask.
    let wid = "x-toolu_01same";
    let outbox = fleet_root_in(&home).join(".skein/outbox/web-two");
    std::fs::write(
        outbox.join(format!("{wid}.json")),
        serde_json::json!({"schema": 1, "id": wid, "kind": "withdraw",
            "at": "2026-12-15T10:01:00Z", "withdraws": "toolu_01same"})
        .to_string(),
    )
    .unwrap();
    beat(&home, "web-two");
    let (code, raw) = http_post(
        &addr,
        &format!("/api/queue/{two}"),
        "Content-Type: application/json\r\n",
        &said(serde_json::json!({"decision": "answer", "answers": answers})),
    );
    assert!(
        code == 400 || code == 404 || code == 409,
        "an answer to a withdrawn ask was taken (HTTP {code}): {raw}"
    );
    assert!(
        !home
            .join("boxes/web-two/permission/toolu_01same.json")
            .exists(),
        "an answer to a withdrawn ask was written"
    );
}

/// The agent's plan, as the engine hands the plugin the ExitPlanMode it puts to its person.
fn plan_input() -> serde_json::Value {
    serde_json::json!({"plan": "# Move the cache\n\n1. Copy it.\n2. Point the tools at it.",
        "planFilePath": "/home/agent/.claude/plans/move.md"})
}

/// The body that answers the plan as it was shown, with `extra` fields over it.
fn plan_body(extra: serde_json::Value) -> Vec<u8> {
    let mut b = serde_json::json!({"tool": "ExitPlanMode", "input": plan_input(),
        "rules": [{"type": "setMode", "mode": "acceptEdits", "destination": "session"}]});
    for (k, v) in extra.as_object().unwrap() {
        b[k] = v.clone();
    }
    b.to_string().into_bytes()
}

/// **A plan is approved only from the cockpit; a chat may send it back, with the owner's words,
/// which are written where the plugin reads them; and the row says what is asked** (SKEIN-2028).
///
/// **What would make it fail**, in order: the row not saying it is a plan to approve; chat's floor
/// letting it approve (approving lets the agent leave plan mode and act, which is more than
/// answering a question); the words not carried to the answer the plugin reads; a second answer,
/// the cockpit's approval after the chat sent it back, taken.
#[test]
fn a_plan_is_approved_from_the_cockpit_and_sent_back_from_anywhere() {
    let home = home_with_two_boxes("dialog-plan");
    let rules = serde_json::json!([{"type": "setMode", "mode": "acceptEdits",
        "destination": "session"}]);
    file_in_outbox(
        &home,
        "web-main",
        "toolu_01plan",
        "permission",
        serde_json::json!({"session": "s1", "tool": "ExitPlanMode", "input": plan_input(),
            "rules": rules, "agent": ""}),
    );
    beat(&home, "web-main");
    let (_kid, addr) = serve(&home);
    let r = ref_of(&addr, "permission", "toolu_01plan");
    let path = format!("/api/queue/{r}");
    let answer = home.join("boxes/web-main/permission/toolu_01plan.json");
    assert_eq!(
        row_of(&addr, "toolu_01plan")["says"],
        "web-main asks you to approve its plan: Move the cache.",
    );

    beat(&home, "web-main");
    let (code, raw) = post_as(
        &addr,
        Some(CHAT_TOKEN),
        &path,
        &plan_body(serde_json::json!({"decision": "allow"})),
    );
    assert_eq!(code, 403, "chat approved a plan: {raw}");
    assert!(!answer.exists(), "a refused approval was written");

    let (code, raw) = post_as(
        &addr,
        Some(CHAT_TOKEN),
        &path,
        &plan_body(serde_json::json!({"decision": "deny", "said": "Keep the old path too."})),
    );
    assert_eq!(code, 200, "chat could not send the plan back: {raw}");
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&answer).unwrap()).unwrap();
    assert_eq!(written["decision"], "deny", "{written}");
    assert_eq!(written["said"], "Keep the old path too.", "{written}");

    let (code, raw) = http_post(
        &addr,
        &path,
        "Content-Type: application/json\r\n",
        &plan_body(serde_json::json!({"decision": "allow"})),
    );
    assert_eq!(
        code, 409,
        "an approval after the plan was sent back was taken: {raw}"
    );
    assert!(raw.contains("sent back"), "{raw}");
}

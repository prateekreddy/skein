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
    // The box's repo and its store. The engine's signal, which only a permission prompt needs, is in
    // the box's own reports (SKEIN-1896).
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

/// **Two answers to one question sent at once, from two threads: one decision, and the other is
/// answered 409 with what the first said** (SKEIN-1564), through the real route.
///
/// Who wins is the server's to decide; what is asserted is that exactly one does, that the host
/// records the winner's words and the box is sent one answer, and that the loser's 409 names them.
/// `asks::tests::two_answers_sent_at_once_one_counts_and_the_other_is_told_the_first` holds the
/// two inside the gap; this one proves the route says it.
///
/// **What would make it fail**: both answers recorded, or the box sent two; the second answered
/// with the judge's generic refusal (400) instead of a conflict; the 409 not naming the first
/// answer.
#[test]
fn two_answers_to_one_question_sent_at_once_one_counts_and_the_other_hears_the_first() {
    let home = fresh_home("reply-race");
    let queue = fleet_root_in(&home).join(".skein/outbox/web-main");
    std::fs::create_dir_all(&queue).unwrap();
    std::fs::write(
        queue.join("q-3ace0001.json"),
        r#"{"schema":1,"id":"q-3ace0001","kind":"question","at":"2026-12-15T10:00:00Z",
            "body":{"question":"staging or the stub?","options":["Staging","The stub"]}}"#,
    )
    .unwrap();
    let (_kid, addr) = serve(&home);
    let r = ref_of(&addr, "question", "q-3ace0001");

    let together = std::sync::Arc::new(std::sync::Barrier::new(2));
    let sent: Vec<_> = ["Staging", "The stub"]
        .into_iter()
        .map(|label| {
            let (addr, r, together) = (addr.clone(), r.clone(), together.clone());
            std::thread::spawn(move || {
                let body = serde_json::json!({"question": "staging or the stub?",
                    "options": ["Staging", "The stub"], "answer": label});
                together.wait();
                let (code, raw) = http_post(
                    &addr,
                    &format!("/api/queue/{r}"),
                    "Content-Type: application/json\r\n",
                    body.to_string().as_bytes(),
                );
                (label, code, raw)
            })
        })
        .collect();
    let said: Vec<_> = sent.into_iter().map(|t| t.join().unwrap()).collect();

    let mut codes: Vec<u16> = said.iter().map(|(_, c, _)| *c).collect();
    codes.sort();
    assert_eq!(codes, [200, 409], "{said:?}");
    let first = said.iter().find(|(_, c, _)| *c == 200).unwrap().0;
    let (_, _, lost) = said.iter().find(|(_, c, _)| *c == 409).unwrap();
    let sentence = lost.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    assert!(
        sentence.starts_with("web-main's question was already answered, at ")
            && sentence.ends_with(&format!(
                ": \"{first}\". Yours came second, so it changed nothing."
            )),
        "{lost}"
    );
    let record: serde_json::Value = serde_json::from_slice(
        &std::fs::read(home.join("asks/web-main/q-3ace0001.json")).expect("no decision recorded"),
    )
    .unwrap();
    assert_eq!(record["answer"], first, "{record}");
    let sent_to_box = std::fs::read_dir(home.join("boxes/web-main/inbox"))
        .unwrap()
        .count();
    assert_eq!(sent_to_box, 1, "the box was sent {sent_to_box} answers");
}

/// **An answer always carries what it answers, and one that comes after the session that asked
/// has ended is marked late** (SKEIN-1566, TARGET 2d).
///
/// The box files two questions, a package request and a write request in its outbox, each naming
/// the agent session that filed it, as `skein_ask_person` and the shims write them. The box is then
/// restarted: its engine signal beats under a new session. A question and the package request were
/// filed by the session before the restart, the other question and the write request by the one
/// running now. Each is answered through the reply path, and the box's inbox is read as the box
/// reads it, by its fields: every answer quotes what was asked, so the restarted session is never
/// handed a bare "Keep it", and the two asked by the ended session say they came late. No
/// conversation record is on the host, so the late mark here is the session's alone.
///
/// **What would make it fail**: the envelope's `session` not read (`outbox::read_envelope`) or not
/// carried onto the request; `transcript::session_ended` not asked, or not comparing the session
/// that asked with the one beating; `late` set for the live session; a package or write decision
/// sent without `question` (`substrate::told`, `gitgate::told`); `answer_body` dropping the quote
/// or the late mark.
#[test]
fn an_answer_quotes_what_it_answers_and_is_late_once_the_session_that_asked_has_ended() {
    let home = fresh_home("reply-carries");
    let outbox = fleet_root_in(&home).join(".skein/outbox/web-main");
    std::fs::create_dir_all(&outbox).unwrap();
    let now = chrono::Utc::now().to_rfc3339();
    let file = |id: &str, kind: &str, session: &str, body: serde_json::Value| {
        std::fs::write(
            outbox.join(format!("{id}.json")),
            serde_json::json!({"schema": 1, "id": id, "kind": kind, "at": now,
                "session": session, "body": body})
            .to_string(),
        )
        .unwrap();
    };
    let question = serde_json::json!({"question": "keep the table?", "options": ["Keep it"]});
    file("q-0c000001", "question", "s-before", question.clone());
    file("q-0c000002", "question", "s-after", question);
    file(
        "p-0c000001",
        "package",
        "s-before",
        serde_json::json!({"manager": "apt", "packages": ["jq"], "why": "the tests need it"}),
    );
    file(
        "w-0c000001",
        "write",
        "s-after",
        serde_json::json!({"repo": "acme/docs", "reason": "publish"}),
    );
    // The box as restarted: its engine beats under the new session.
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
            engine_report(&home, "web-main"),
            serde_json::json!({"box": "web-main", "from": "mod", "shape": "attention-1",
                "state": "waiting", "at": chrono::Utc::now().to_rfc3339(),
                "seen": chrono::Utc::now().to_rfc3339(), "session": "s-after"})
            .to_string(),
        )
        .unwrap();
    };
    beat();
    let (_kid, addr) = serve(&home);

    let answers: [(&str, &str, &[u8]); 4] = [
        (
            "question",
            "q-0c000001",
            br#"{"box":"web-main","question":"keep the table?","options":["Keep it"],"answer":"Keep it"}"#,
        ),
        (
            "question",
            "q-0c000002",
            br#"{"box":"web-main","question":"keep the table?","options":["Keep it"],"answer":"Keep it"}"#,
        ),
        (
            "package",
            "p-0c000001",
            br#"{"approve":false,"remember":false,"kind":"apt","packages":["jq"]}"#,
        ),
        (
            "git-write",
            "w-0c000001",
            br#"{"approve":false,"hours":24,"repo":"acme/docs"}"#,
        ),
    ];
    for (source, id, body) in answers {
        beat();
        let (code, raw) = answer_by_ref(&addr, source, id, body);
        assert_eq!(code, 200, "{id}: {raw}");
    }

    let mut bodies: Vec<String> = std::fs::read_dir(home.join("boxes/web-main/inbox"))
        .unwrap()
        .flatten()
        .map(|e| {
            let m: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap();
            let fields: skein::mailbox::Answers = serde_json::from_value(m["answers"].clone())
                .unwrap_or_else(|e| panic!("an answer with no fields ({e}): {m}"));
            let body = m["body"].as_str().unwrap_or_default().to_string();
            assert_eq!(
                skein::mailbox::answer_body(&fields),
                body,
                "the fields say something else: {m}"
            );
            body
        })
        .collect();
    bodies.sort();
    assert_eq!(
        bodies,
        [
            r#"package request p-0c000001 "apt jq", answered late, after the turn or session that asked it had ended: denied"#,
            r#"question q-0c000001 "keep the table?", answered late, after the turn or session that asked it had ended: "Keep it""#,
            r#"question q-0c000002 "keep the table?", answered "Keep it""#,
            r#"write request w-0c000001 "write access to acme/docs", denied"#,
        ]
    );
}

/// **An ask made after a `/clear` names the session the `/clear` bound, though the tool that files
/// it was started under the one before, so its answer is not late; the answer to an ask made
/// before the `/clear` is** (SKEIN-1951).
///
/// A `/clear` moves the conversation to a new session id in the same process: no `session.start`,
/// and skein-mcp, started once with the CLI, is not started again, so its `CLAUDE_CODE_SESSION_ID`
/// still names the session the `/clear` ended. The box's engine signal follows the swap (the
/// plugin's attention module, tested in `src/plugin/tests/attention.test.ts`), and that is what this
/// test does between the two asks: it rewrites the box's engine signal, `mod.json` in its own
/// reports (SKEIN-1896), to the new session while one skein-mcp process, with the old id in its
/// environment, files a question before and a question and a package request after. The package
/// request goes through the launcher's `--request-package`, the path the sudo shim takes. The
/// reports are found the way the box finds them, by box-self.sh from the box's name.
///
/// **What would make it fail**: either envelope writer stamping `CLAUDE_CODE_SESSION_ID`, as both
/// did before SKEIN-1951 (the asks after the `/clear` are marked late); `live_session` reading
/// anything but the engine signal the host judges by, or failing to find it (no session: the
/// first answer is not late).
#[test]
fn an_ask_after_a_clear_names_the_new_session_and_only_the_one_before_is_answered_late() {
    if !have("python3") || !have("jq") || !have("git") {
        return skip("no python3, jq or git, so the box's tool and launcher cannot run");
    }
    let home = fresh_home("reply-clear");
    let fleet = fleet_root_in(&home);
    let outbox = fleet.join(".skein/outbox/web-main");
    std::fs::create_dir_all(&outbox).unwrap();
    // The fleet's launcher and the box-self.sh it finds the store with, where a box finds them.
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    std::fs::write(
        fleet.join(".skein/box-session.sh"),
        std::fs::read(src.join("box-session.sh")).unwrap(),
    )
    .unwrap();
    let probe = fleet.join(".skein/plugin-turn-state/probe");
    std::fs::create_dir_all(&probe).unwrap();
    std::fs::write(
        probe.join("box-self.sh"),
        std::fs::read(src.join("probe/box-self.sh")).unwrap(),
    )
    .unwrap();
    // The repo's store, and the box's checkout that records it.
    let store = home.join("store");
    std::fs::create_dir_all(store.join("status")).unwrap();
    std::fs::create_dir_all(store.join("skein")).unwrap();
    let tree = home.join("tree");
    std::fs::create_dir_all(&tree).unwrap();
    let init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&tree)
        .status()
        .unwrap();
    assert!(init.success());
    std::fs::write(
        tree.join(".git/skein-store"),
        format!("{}\n", store.display()),
    )
    .unwrap();
    // The box's repo and its store. The engine's signal is in the box's own reports (SKEIN-1896).
    std::fs::write(
        home.join("repos.json"),
        serde_json::json!([{"id": "web", "source": "https://example.com/web.git",
            "store": store}])
        .to_string(),
    )
    .unwrap();
    let beat = |session: &str| {
        let now = chrono::Utc::now().to_rfc3339();
        std::fs::write(
            engine_report(&home, "web-main"),
            serde_json::json!({"box": "web-main", "from": "mod", "shape": "attention-1",
                "state": "waiting", "at": now, "seen": now, "session": session})
            .to_string(),
        )
        .unwrap();
    };
    beat("s-before");

    let mut tool = Kid(Command::new("python3")
        .arg(src.join("plugin/bin/skein-mcp"))
        .current_dir(&tree)
        .env("SKEIN_BOX", "web-main")
        .env("SKEIN_HOME", home.path())
        .env("SKEIN_FLEET_ROOT", &fleet)
        .env("SKEIN_STATE", home.join("boxes/web-main"))
        .env("CLAUDE_CODE_SESSION_ID", "s-before")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the tool runs"));
    let mut stdin = tool.0.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(tool.0.stdout.take().unwrap());
    let mut call = |n: u32, name: &str, args: serde_json::Value| -> serde_json::Value {
        let line = serde_json::json!({"jsonrpc": "2.0", "id": n, "method": "tools/call",
            "params": {"name": name, "arguments": args}});
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
        let mut got = String::new();
        std::io::BufRead::read_line(&mut stdout, &mut got).unwrap();
        serde_json::from_str(&got).unwrap_or_else(|e| panic!("not JSON ({e}): {got}"))
    };
    let filed = |id_of: &dyn Fn(&serde_json::Value) -> bool| -> Vec<serde_json::Value> {
        std::fs::read_dir(&outbox)
            .unwrap()
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap())
            .filter(|v| id_of(v))
            .collect()
    };
    let question = |q: &str| serde_json::json!({"question": q, "options": ["Keep it"]});

    let said = call(1, "skein_ask_person", question("keep the table?"));
    let before = filed(&|_| true);
    assert_eq!(before.len(), 1, "{said}");
    // The /clear: the engine signal names the new session; skein-mcp runs on, unchanged.
    beat("s-after");
    let said = call(2, "skein_ask_person", question("drop the index?"));
    let said_package = call(
        3,
        "skein_request_package",
        serde_json::json!({"manager": "apt", "packages": ["jq"], "why": "the tests need it"}),
    );
    drop(stdin);
    let _ = tool.0.wait();
    let first = before[0]["id"].as_str().unwrap().to_string();
    let after = filed(&|v| v["id"] != first.as_str());
    assert_eq!(after.len(), 2, "{said} {said_package}");
    let sessions: Vec<(String, String)> = filed(&|_| true)
        .iter()
        .map(|v| {
            (
                v["kind"].as_str().unwrap_or_default().to_string(),
                v["session"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let id_of = |kind: &str| {
        after
            .iter()
            .find(|v| v["kind"] == kind)
            .and_then(|v| v["id"].as_str())
            .unwrap_or_else(|| panic!("no {kind} after the /clear: {after:?}"))
            .to_string()
    };
    let (second, package) = (id_of("question"), id_of("package"));

    let (_kid, addr) = serve(&home);
    let answers: [(&str, &str, &[u8]); 3] = [
        (
            "question",
            &first,
            br#"{"box":"web-main","question":"keep the table?","options":["Keep it"],"answer":"Keep it"}"#,
        ),
        (
            "question",
            &second,
            br#"{"box":"web-main","question":"drop the index?","options":["Keep it"],"answer":"Keep it"}"#,
        ),
        (
            "package",
            &package,
            br#"{"approve":false,"remember":false,"kind":"apt","packages":["jq"]}"#,
        ),
    ];
    for (source, id, body) in answers {
        beat("s-after");
        let (code, raw) = answer_by_ref(&addr, source, id, body);
        assert_eq!(code, 200, "{id}: {raw}");
    }

    let mut bodies: Vec<String> = std::fs::read_dir(home.join("boxes/web-main/inbox"))
        .unwrap()
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| {
            let m: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap();
            m["body"].as_str().unwrap_or_default().to_string()
        })
        .collect();
    bodies.sort();
    let mut expected = [
        format!(r#"package request {package} "apt jq", denied"#),
        format!(
            r#"question {first} "keep the table?", answered late, after the turn or session that asked it had ended: "Keep it""#
        ),
        format!(r#"question {second} "drop the index?", answered "Keep it""#),
    ];
    expected.sort();
    assert_eq!(
        bodies, expected,
        "the envelopes' (kind, session): {sessions:?}"
    );
}

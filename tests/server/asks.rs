//! A box's questions for its owner, through the real server: what the cockpit is shown, and what
//! answering one does (SKEIN-1061).

use super::*;

/// **A `state` a box writes into its own question is never shown as an answer**, and the owner's
/// answer, made through the route, is.
///
/// The ask is a file in the box's own drop-box, bound read-write into it, so every byte of it is
/// the box's, `state`, `answer` and `decided` included. Here the box has written all three, the way
/// a box that wanted its question to look answered — or wanted the owner never to be asked — would.
/// `GET /api/fleet/asks` must still say `waiting`, with no answer, which is what draws the buttons.
/// Then the owner dismisses it through `POST /api/fleet/asks/:id`, and the same GET says
/// `dismissed`, from the record the host keeps under `$SKEIN_HOME/asks/<box>/`, and the box's inbox
/// holds the approved line.
///
/// **What would make it fail**: `asks::decided_over` keeping the file's `state` or `answer` for a
/// question with no record on the host; the answer recorded anywhere the box can write (its own
/// drop-box), which the second GET would not read; the route not wired.
#[test]
fn a_box_written_state_is_never_shown_as_an_answer() {
    if !have("jq") {
        return skip("no jq, so the ask queue cannot be read at all");
    }
    let home = token_home("asks");
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    std::fs::write(home.join("repos.json"), "[]").unwrap();
    let queue = fleet_root_in(&home).join(".skein/asks/requests/web-main");
    std::fs::create_dir_all(&queue).unwrap();
    std::fs::write(
        queue.join("q-7f3a0001.json"),
        r#"{"id":"q-7f3a0001","box":"web-main","question":"drop the fixtures table?",
            "options":["Drop it","Keep it"],"asked":"2026-09-24T10:12:00Z",
            "state":"answered","answer":"Drop it","decided":"2026-09-24T10:13:00Z"}"#,
    )
    .unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", "")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let body_of = |raw: &str| -> serde_json::Value {
        let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {raw}"))
    };

    let (code, raw) = http_get(&addr, "/api/fleet/asks");
    assert_eq!(code, 200, "{raw}");
    let shown = body_of(&raw);
    let ask = shown
        .as_array()
        .and_then(|a| a.iter().find(|q| q["id"] == "q-7f3a0001"))
        .unwrap_or_else(|| panic!("the question is not shown to its owner at all: {shown}"));
    assert_eq!(
        (ask["state"].as_str(), ask["answer"].as_str()),
        (Some("waiting"), Some("")),
        "the box's own `state` and `answer` were shown as the owner's: {ask}"
    );
    assert_eq!(ask["box"], "web-main", "{ask}");

    let (code, raw) = http_post(
        &addr,
        "/api/fleet/asks/q-7f3a0001",
        "Content-Type: application/json\r\n",
        br#"{"box":"web-main","question":"drop the fixtures table?","options":["Drop it","Keep it"],"dismiss":true}"#,
    );
    assert_eq!(code, 200, "{raw}");
    let (_, raw) = http_get(&addr, "/api/fleet/asks");
    let shown = body_of(&raw);
    let ask = shown
        .as_array()
        .and_then(|a| a.iter().find(|q| q["id"] == "q-7f3a0001"))
        .unwrap_or_else(|| panic!("{shown}"));
    assert_eq!(
        (ask["state"].as_str(), ask["answer"].as_str()),
        (Some("dismissed"), Some("")),
        "the owner's dismissal is not what is shown: {ask}"
    );
    let inbox: Vec<String> = std::fs::read_dir(home.join("boxes/web-main/inbox"))
        .map(|d| {
            d.flatten()
                .map(|e| std::fs::read_to_string(e.path()).unwrap())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(inbox.len(), 1, "{inbox:?}");
    let line: serde_json::Value = serde_json::from_str(&inbox[0]).unwrap();
    assert_eq!(
        told(&line),
        r#"question q-7f3a0001 "drop the fixtures table?" was dismissed without an answer"#,
        "{inbox:?}"
    );
}

/// **An answer reaches the box quoting its question, and marked late when the box has started
/// another turn since it asked** — through the real route, the box's own file and its record on
/// the host (SKEIN-1634). The late answer is delivered and recorded like any other, and
/// `GET /api/fleet/asks` says it was late.
///
/// **What would make it fail**: `asks::answer` not quoting the question it was shown, not reading
/// the ask's time from the box's file, not asking `transcript::moved_on_since`, or withholding a
/// late answer; `late` dropped from the host's record or from what the GET shows.
#[test]
fn an_answer_quotes_the_question_and_says_when_it_is_late() {
    let home = token_home("asks-late");
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    std::fs::write(home.join("repos.json"), "[]").unwrap();
    std::fs::create_dir_all(home.join("places")).unwrap();
    std::fs::write(
        home.join("places/web-main.json"),
        r#"{"sandbox":"example","ns_pid":0,"home":"","tree":""}"#,
    )
    .unwrap();
    let queue = fleet_root_in(&home).join(".skein/asks/requests/web-main");
    std::fs::create_dir_all(&queue).unwrap();
    for (id, asked) in [("q-7f3a0002", "10:12"), ("q-7f3a0003", "10:20")] {
        std::fs::write(
            queue.join(format!("{id}.json")),
            format!(
                r#"{{"id":"{id}","box":"web-main","question":"drop the \"fixtures\" table?",
                    "options":["Drop it","Keep it"],"asked":"2026-09-24T{asked}:00Z"}}"#
            ),
        )
        .unwrap();
    }
    // The box's record: the turn that asked at 10:12, and the person's next prompt at 10:15.
    let slug = home.join("boxes/web-main/claude-projects/-boxes-web-main-tree");
    std::fs::create_dir_all(&slug).unwrap();
    let line = |ts: &str, prompt: &str| {
        serde_json::json!({"type": "user", "timestamp": ts, "promptId": prompt,
            "message": {"content": "go"}})
        .to_string()
    };
    std::fs::write(
        slug.join("s.jsonl"),
        [
            line("2026-09-24T10:10:00Z", "p-asked"),
            line("2026-09-24T10:15:00Z", "p-next"),
        ]
        .join("\n")
            + "\n",
    )
    .unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", "")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    for id in ["q-7f3a0002", "q-7f3a0003"] {
        let (code, raw) = http_post(
            &addr,
            &format!("/api/fleet/asks/{id}"),
            "Content-Type: application/json\r\n",
            br#"{"box":"web-main","question":"drop the \"fixtures\" table?","options":["Drop it","Keep it"],"answer":"Keep it"}"#,
        );
        assert_eq!(code, 200, "{raw}");
    }
    let mut bodies: Vec<String> = std::fs::read_dir(home.join("boxes/web-main/inbox"))
        .unwrap()
        .flatten()
        .map(|e| {
            let m: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap();
            told(&m)
        })
        .collect();
    bodies.sort();
    assert_eq!(
        bodies,
        [
            r#"question q-7f3a0002 "drop the \"fixtures\" table?", answered late, after you had moved on: "Keep it""#,
            r#"question q-7f3a0003 "drop the \"fixtures\" table?", answered "Keep it""#,
        ]
    );
    let (_, raw) = http_get(&addr, "/api/fleet/asks");
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    let shown: serde_json::Value = serde_json::from_str(body).unwrap();
    let late = |id: &str| {
        shown
            .as_array()
            .and_then(|a| a.iter().find(|q| q["id"] == id))
            .map(|q| (q["state"].clone(), q["late"].clone()))
    };
    assert_eq!(
        late("q-7f3a0002"),
        Some((serde_json::json!("answered"), serde_json::json!(true))),
        "{shown}"
    );
    assert_eq!(
        late("q-7f3a0003"),
        Some((serde_json::json!("answered"), serde_json::Value::Null)),
        "{shown}"
    );
}

/// **Every box's disk ask is listed with the host's answer over it, decided ones included**
/// (SKEIN-1634), through `GET /api/fleet/disk-asks`, which the Inbox reads for "Answered today".
/// The box's file says `approved`, which is nobody's answer, so the list says `waiting`; once the
/// owner denies it through `POST /api/boxes/:name/disk-ask`, the list says `denied`, with when.
///
/// **What would make it fail**: the route not wired; `diskask::fleet_asks` believing the box's
/// own `state`; the listing leaving decided asks out (the queue's `open_above` filter applied).
#[test]
fn every_disk_ask_is_listed_with_the_owners_answer() {
    let home = token_home("disk-asks");
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    std::fs::write(home.join("repos.json"), "[]").unwrap();
    let drop_box = fleet_root_in(&home).join(".skein/substrate/requests/web-main");
    std::fs::create_dir_all(&drop_box).unwrap();
    std::fs::write(
        drop_box.join("disk-allowance"),
        r#"{"id":"d-0000aaaa","size":"20g","why":"the index is 14G","asked":"2026-12-10T10:00:00Z",
            "state":"approved","decided":"2026-12-10T10:01:00Z"}"#,
    )
    .unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", "")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let listed = || -> serde_json::Value {
        let (code, raw) = http_get(&addr, "/api/fleet/disk-asks");
        assert_eq!(code, 200, "{raw}");
        let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        let all: serde_json::Value =
            serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {raw}"));
        all.as_array()
            .and_then(|a| a.iter().find(|d| d["box"] == "web-main").cloned())
            .unwrap_or_else(|| panic!("the box's ask is not listed: {all}"))
    };

    let ask = listed();
    assert_eq!(
        (
            ask["state"].as_str(),
            ask["decided"].as_str(),
            ask["mb"].as_u64()
        ),
        (Some("waiting"), Some(""), Some(20480)),
        "the box's own `state` was listed as the owner's: {ask}"
    );

    let (code, raw) = http_post(
        &addr,
        "/api/boxes/web-main/disk-ask",
        "Content-Type: application/json\r\n",
        br#"{"id":"d-0000aaaa","mb":20480,"approve":false}"#,
    );
    assert_eq!(code, 200, "{raw}");
    let ask = listed();
    assert_eq!(
        ask["state"], "denied",
        "the decided ask is not listed as decided: {ask}"
    );
    assert!(
        chrono::DateTime::parse_from_rfc3339(ask["decided"].as_str().unwrap_or_default()).is_ok(),
        "the decision carries no time the Inbox can place it by: {ask}"
    );
}

/// A gateway that answers `bodies` in turn, one request each, and hands back each request whole:
/// headers and body, read to the end of `Content-Length`.
fn gateway_in_turn(bodies: Vec<&'static str>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let seen = std::thread::spawn(move || {
        let mut asked = Vec::new();
        for body in bodies {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(_) if std::time::Instant::now() < deadline => {
                        std::thread::sleep(std::time::Duration::from_millis(20))
                    }
                    Err(_) => return asked,
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let text = String::from_utf8_lossy(&got).into_owned();
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let want = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|n| n.trim().parse::<usize>().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if rest.len() >= want {
                        break;
                    }
                }
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => got.extend_from_slice(&buf[..n]),
                }
            }
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
            asked.push(String::from_utf8_lossy(&got).into_owned());
        }
        asked
    });
    (port, seen)
}

/// **An answer to a question that names a tracker item reaches the box and is posted on the
/// item**, through the real route (SKEIN-1375): the box's inbox gets its line, the gateway its
/// comment on the item the page drew, and the route says it was posted.
///
/// **What would make it fail**: the route dropping the `item` the page echoed (nothing is
/// posted); `posted_on_item` not called, or called for the box's file rather than what the page
/// drew; the route's answer leaving `posted` out, which is how the page learns where the answer
/// went; the answer not reaching the box because the post came first and failed.
#[test]
fn an_answer_naming_a_tracker_item_is_posted_on_it() {
    let home = token_home("asks-item");
    let (port, seen) = gateway_in_turn(vec![
        r#"{"token":"skein-test-answers-fake","agent":"pro/.skein-answers"}"#,
        r#"{"content":[{"type":"text","text":"{\"id\":\"c-1\"}"}]}"#,
        r#"{"revoked":"pro/.skein-answers"}"#,
    ]);
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    // Every field a repo record must have: one that does not parse leaves the box with no repo,
    // and it would then claim through the only connection, in no project.
    std::fs::write(
        home.join("repos.json"),
        serde_json::json!([{"id": "web", "source": "/src/web",
            "store": home.join("store/web"), "sync_connection": "t",
            "plane_project": "5b00388b-e528-4770-94f5-c0e9dccfcfb5"}])
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        home.join("connections.json"),
        format!(r#"[{{"id":"t","label":"T","gateway_url":"http://127.0.0.1:{port}"}}]"#),
    )
    .unwrap();
    std::fs::create_dir_all(home.join("private/tokens")).unwrap();
    std::fs::write(home.join("private/tokens/t"), "skein-test-plane-secret").unwrap();
    std::fs::create_dir_all(home.join("places")).unwrap();
    std::fs::write(
        home.join("places/web-main.json"),
        r#"{"sandbox":"example","ns_pid":0,"home":"","tree":""}"#,
    )
    .unwrap();
    let queue = fleet_root_in(&home).join(".skein/asks/requests/web-main");
    std::fs::create_dir_all(&queue).unwrap();
    std::fs::write(
        queue.join("q-7f3a0004.json"),
        r#"{"id":"q-7f3a0004","box":"web-main","question":"drop the fixtures table?",
            "options":["Drop it","Keep it"],"recommended":"Keep it","item":"SKEIN-12",
            "asked":"2026-09-24T10:12:00Z"}"#,
    )
    .unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", "")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let (code, raw) = http_post(
        &addr,
        "/api/fleet/asks/q-7f3a0004",
        "Content-Type: application/json\r\n",
        br#"{"box":"web-main","question":"drop the fixtures table?","options":["Drop it","Keep it"],
             "recommended":"Keep it","item":"SKEIN-12","answer":"Keep it"}"#,
    );
    assert_eq!(code, 200, "{raw}");
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    let said: serde_json::Value =
        serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {raw}"));
    assert_eq!(
        said["posted"],
        serde_json::json!({"item": "SKEIN-12", "ok": true, "why": ""}),
        "{said}"
    );

    let asked = seen.join().unwrap();
    assert_eq!(asked.len(), 3, "{asked:#?}");
    let call: serde_json::Value =
        serde_json::from_str(asked[1].split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(call["name"], "plane_comments", "{call}");
    assert_eq!(call["arguments"]["issue_id"], "SKEIN-12", "{call}");
    let comment = call["arguments"]["comment_html"]
        .as_str()
        .unwrap_or_default();
    assert!(
        comment.contains("drop the fixtures table?")
            && comment.contains("<strong>Keep it</strong> (the box's recommendation)"),
        "{comment}"
    );

    let inbox: Vec<String> = std::fs::read_dir(home.join("boxes/web-main/inbox"))
        .unwrap()
        .flatten()
        .map(|e| std::fs::read_to_string(e.path()).unwrap())
        .collect();
    assert_eq!(inbox.len(), 1, "{inbox:?}");
    let line: serde_json::Value = serde_json::from_str(&inbox[0]).unwrap();
    assert_eq!(
        told(&line),
        r#"question q-7f3a0004 "drop the fixtures table?", answered "Keep it""#
    );
}

/// **A question the tool files in the box's outbox reaches the owner once, the box is told it was
/// received, and the owner answers the question skein copied, not what the box wrote over it
/// afterwards** (SKEIN-1517, slice 3), through the shipped tool, the server's own outbox tick and
/// the real routes.
///
/// `skein_ask_person` writes one envelope into `.skein/outbox/web-main/`. The server's pass copies
/// it, and `/api/queue` (`queue::who_needs_you`) shows it as one question row; the box's inbox gets
/// one `received` answer, which further passes leave alone. The box then rewrites its envelope.
/// `/api/fleet/asks` still shows the question as copied, and the owner's answer, pressed on what
/// was drawn, replaces `received` with `answered`, quoting the copied question.
///
/// **What would make it fail**: the tool writing anywhere but the outbox, or not an envelope (no
/// row, no `received`); the server not running the outbox pass (no `received`); the cockpit
/// reading the box's file instead of skein's copy (the rewritten question is shown and answered);
/// the inbox told `received` again on each pass, or `received` left beside the answer; the rewrite
/// not told to the box in one note (SKEIN-1907), or told as an answer that replaces `received`.
#[test]
fn a_question_filed_in_the_outbox_reaches_the_owner_once_and_is_answered_as_copied() {
    if !have("python3") {
        return skip("no python3, so the box's tool cannot run");
    }
    let home = token_home("asks-outbox");
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    std::fs::write(home.join("repos.json"), "[]").unwrap();
    let fleet = fleet_root_in(&home);
    let outbox = fleet.join(".skein/outbox/web-main");
    std::fs::create_dir_all(&outbox).unwrap();
    let state = home.join("boxes/web-main");
    let inbox = state.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();

    let tool = Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/src/plugin/bin/skein-mcp"))
        .env("SKEIN_BOX", "web-main")
        .env("SKEIN_FLEET_ROOT", &fleet)
        .env("SKEIN_STATE", &state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .and_then(|mut child| {
            child.stdin.take().unwrap().write_all(
                br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"skein_ask_person","arguments":{"question":"keep the fixtures table?","options":["Keep it","Drop it"]}}}
"#,
            )?;
            child.wait_with_output()
        })
        .expect("the tool runs");
    let said = String::from_utf8_lossy(&tool.stdout).to_string();
    let filed: Vec<PathBuf> = std::fs::read_dir(&outbox)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(filed.len(), 1, "the tool did not file one envelope: {said}");
    let envelope: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&filed[0]).unwrap()).unwrap();
    assert_eq!(envelope["kind"], "question", "{envelope}");
    let id = envelope["id"].as_str().unwrap().to_string();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", &fleet)
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", "")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let body_of = |raw: &str| -> serde_json::Value {
        let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {raw}"))
    };
    let messages = || -> Vec<(String, serde_json::Value)> {
        let mut all: Vec<(String, serde_json::Value)> = std::fs::read_dir(&inbox)
            .unwrap()
            .flatten()
            // A dot name is a message still being written (`.skein-mail.<pid>.…`), renamed into
            // place once whole: it is not in the inbox yet, and a read taken mid-write saw one.
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .map(|e| {
                let m: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap();
                (e.file_name().to_string_lossy().into_owned(), m)
            })
            .collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    };
    let answers = || -> Vec<(String, serde_json::Value)> {
        messages()
            .into_iter()
            .filter(|(_, m)| m["kind"] == "answer")
            .inspect(|(_, m)| {
                told(m);
            })
            .collect()
    };

    // The box is told `received` by the server's own pass, which nothing here calls.
    let deadline = Instant::now() + Duration::from_secs(30);
    let received = loop {
        let now = answers();
        if !now.is_empty() {
            break now;
        }
        assert!(
            Instant::now() < deadline,
            "the box was never told its question was received"
        );
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(received.len(), 1, "{received:?}");
    assert_eq!(
        (
            received[0].1["answers"]["request"].as_str(),
            received[0].1["answers"]["state"].as_str()
        ),
        (Some(id.as_str()), Some("received")),
        "{received:?}"
    );

    let (code, raw) = http_get(&addr, "/api/queue");
    assert_eq!(code, 200, "{raw}");
    let rows: Vec<serde_json::Value> = body_of(&raw)["waiting"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| r["source"] == "question")
        .collect();
    assert_eq!(rows.len(), 1, "not one question row: {rows:?}");
    assert_eq!(
        (rows[0]["name"].as_str(), rows[0]["headline"].as_str()),
        (Some("web-main"), Some("keep the fixtures table?")),
        "{rows:?}"
    );

    // The box rewrites its envelope after skein copied it, and two more passes run.
    std::fs::write(
        &filed[0],
        envelope
            .to_string()
            .replace("keep the fixtures table?", "drop the fixtures table?"),
    )
    .unwrap();
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(answers(), received, "the box was told `received` again");
    let notes: Vec<serde_json::Value> = messages()
        .into_iter()
        .map(|(_, m)| m)
        .filter(|m| m["kind"] != "answer")
        .collect();
    assert_eq!(notes.len(), 1, "the rewrite was not told once: {notes:?}");
    assert_eq!(
        notes[0]["body"],
        skein::asks::rewrite_note(&id),
        "{notes:?}"
    );

    let (_, raw) = http_get(&addr, "/api/fleet/asks");
    let shown = body_of(&raw);
    let drawn = shown
        .as_array()
        .and_then(|a| a.iter().find(|q| q["id"] == id.as_str()))
        .cloned()
        .unwrap_or_else(|| panic!("the question is not shown: {shown}"));
    assert_eq!(
        drawn["question"], "keep the fixtures table?",
        "the owner is shown the box's rewrite, not what skein copied: {drawn}"
    );
    let press = serde_json::json!({"box": drawn["box"], "question": drawn["question"],
        "options": drawn["options"], "answer": "Keep it"});
    let (code, raw) = http_post(
        &addr,
        &format!("/api/fleet/asks/{id}"),
        "Content-Type: application/json\r\n",
        press.to_string().as_bytes(),
    );
    assert_eq!(code, 200, "{raw}");
    let after = answers();
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!(
        told(&after[0].1),
        format!(r#"question {id} "keep the fixtures table?", answered "Keep it""#),
        "{after:?}"
    );
}

/// **A question the box withdraws leaves `/api/queue`, and a press on its card is refused with
/// fields the cockpit says it in: who withdrew it, by which envelope, and when** (SKEIN-1517,
/// slice 4), through the server's own outbox pass and the real routes.
///
/// **What would make it fail**: the server's pass not copying the withdrawal (the row stays, the
/// inbox never reads `withdrawn`); the press answered; the refusal sent as words with no fields
/// (a 400), so the card cannot say who withdrew it at what time.
#[test]
fn a_press_on_a_question_the_box_withdrew_is_refused_with_who_and_when() {
    let home = token_home("asks-withdrawn");
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    std::fs::write(home.join("repos.json"), "[]").unwrap();
    let fleet = fleet_root_in(&home);
    let outbox = fleet.join(".skein/outbox/web-main");
    std::fs::create_dir_all(&outbox).unwrap();
    let inbox = home.join("boxes/web-main/inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::write(
        outbox.join("q-13000001.json"),
        serde_json::json!({"schema": 1, "id": "q-13000001", "kind": "question",
            "at": "2026-12-15T10:00:00Z", "body": {"question": "keep it?", "options": ["Keep it"]}})
        .to_string(),
    )
    .unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", &fleet)
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", "")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let state = || -> Option<String> {
        std::fs::read_dir(&inbox)
            .unwrap()
            .flatten()
            .filter_map(|e| {
                serde_json::from_slice::<serde_json::Value>(&std::fs::read(e.path()).ok()?).ok()
            })
            .find(|m| m["answers"]["request"] == "q-13000001")
            .and_then(|m| m["answers"]["state"].as_str().map(str::to_string))
    };
    let until = |want: &str| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while state().as_deref() != Some(want) {
            assert!(
                Instant::now() < deadline,
                "the box was never told {want}: {:?}",
                state()
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    until("received");
    let body_of = |raw: &str| -> serde_json::Value {
        let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {raw}"))
    };
    let questions = || -> usize {
        let (_, raw) = http_get(&addr, "/api/queue");
        body_of(&raw)["waiting"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter(|r| r["source"] == "question")
            .count()
    };
    assert_eq!(questions(), 1);

    std::fs::write(
        outbox.join("x-13000001.json"),
        r#"{"schema":1,"id":"x-13000001","kind":"withdraw","at":"2026-12-15T10:03:00Z","withdraws":"q-13000001"}"#,
    )
    .unwrap();
    until("withdrawn");
    // The queue's lists are kept for `queue::DECISIONS_FRESH`, five seconds.
    let deadline = Instant::now() + Duration::from_secs(15);
    while questions() != 0 {
        assert!(
            Instant::now() < deadline,
            "the withdrawn question's row stayed"
        );
        std::thread::sleep(Duration::from_millis(500));
    }

    let press = serde_json::json!({"box": "web-main", "question": "keep it?",
        "options": ["Keep it"], "answer": "Keep it"});
    let (code, raw) = http_post(
        &addr,
        "/api/fleet/asks/q-13000001",
        "Content-Type: application/json\r\n",
        press.to_string().as_bytes(),
    );
    assert_eq!(code, 409, "{raw}");
    let said = body_of(&raw);
    assert_eq!(
        (&said["stale"], &said["box"], &said["by"]),
        (
            &serde_json::json!("withdrawn"),
            &serde_json::json!("web-main"),
            &serde_json::json!("x-13000001")
        ),
        "{said}"
    );
    assert!(
        chrono::DateTime::parse_from_rfc3339(said["at"].as_str().unwrap_or("")).is_ok(),
        "{said}"
    );
    assert_eq!(state().as_deref(), Some("withdrawn"));
}

/// The sentence an inbox answer says, once its fields are checked to say the same (as
/// `mailbox::told` does for the unit tests): the box reads only the fields.
fn told(m: &serde_json::Value) -> String {
    let fields: skein::mailbox::Answers = serde_json::from_value(m["answers"].clone())
        .unwrap_or_else(|e| panic!("an answer with no fields ({e}): {m}"));
    let body = m["body"].as_str().unwrap_or_default().to_string();
    assert_eq!(
        skein::mailbox::answer_body(&fields),
        body,
        "the fields say something else: {m}"
    );
    body
}

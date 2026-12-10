//! What a request can ask for and what it is refused: the review queue as rows, a path
//! that tries to climb out of `$SKEIN_HOME`, the token a printed cockpit URL carries, and a
//! store outside the home refused over HTTP.

use super::*;

/// **A string from a request that becomes a host path is refused when it is not a name — and an
/// ordinary name still works.**
///
/// Both halves, in one test, because the repo has been bitten by the other shape: an assertion that
/// something is absent proves nothing unless the same test has shown it can be present. So every
/// case below writes its file once with a name skein would accept, then asks for the same write
/// with `..%2F..%2F<marker>` and asserts the marker directory was never made.
///
/// Over the wire and through the real binary rather than as a unit test, because the question is
/// partly about the routing layer: `matchit` matches on the raw path, so `..%2F` never looks like a
/// separator to the router, and `Path<String>` then percent-decodes it into `../../`. That is the
/// step this exercises and a call to the library function cannot.
///
/// Four routes, and they were not all wrong the same way. `archive` and `snooze` had no check of
/// any kind where fifteen sibling `/api/repos/:id` routes resolve the id through `load_repos()`.
/// `tracking` and `mailbox` reach library functions that build a path out of a box name that no
/// caller had validated. `POST /api/repos` minted a repo id straight into a directory name.
#[test]
fn a_request_string_that_becomes_a_path_cannot_climb_out_of_skein_home() {
    let home = token_home("traversal");
    // The marker sits one level above `$SKEIN_HOME`, which is exactly where `../../` from
    // `<home>/review/<id>` and `<home>/boxes/<name>` lands.
    let marker = home
        .to_path_buf()
        .parent()
        .unwrap()
        .join(format!("skein-it-traversal-out-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&marker);
    let climb = format!(
        "..%2F..%2F{}",
        marker.file_name().unwrap().to_string_lossy()
    );
    let raw_climb = format!("../../{}", marker.file_name().unwrap().to_string_lossy());

    // One registered repo, so the ordinary half of each pair has something real to act on.
    std::fs::write(
        home.to_path_buf().join("repos.json"),
        br#"[{"id":"probe","source":"https://github.com/acme/thing.git","store":"/nonexistent","agent":"claude"}]"#,
    )
    .unwrap();
    // One configured work-tracking connection, so the ordinary tracking write below names one that
    // exists: a choice naming no configured connection is refused on its own (SKEIN-1134), and
    // without this the ordinary half would be refused for that instead of succeeding.
    std::fs::write(
        home.to_path_buf().join("connections.json"),
        br#"[{"id":"plane","label":"plane","gateway_url":"https://plane.example"}]"#,
    )
    .unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            // The warden too, where nothing listens — see the first spawn above.
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", home.to_path_buf().join("registry.json"))
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let json = "Content-Type: application/json\r\n";

    // ── the review archive and snooze ────────────────────────────────────────────────────────
    let (_, ok) = http_post(
        &addr,
        "/api/repos/probe/review/7/archive",
        json,
        br#"{"on":true}"#,
    );
    assert!(
        ok.contains("\"ok\":true"),
        "a registered repo cannot be archived, so the refusal below proves nothing: {ok}"
    );
    assert!(
        home.to_path_buf()
            .join("review/probe/archived.json")
            .exists(),
        "the ordinary archive wrote nothing"
    );
    let (_, no) = http_post(
        &addr,
        &format!("/api/repos/{climb}/review/7/archive"),
        json,
        br#"{"on":true}"#,
    );
    assert!(
        no.contains("no such repo"),
        "a traversing repo id was not refused as an unknown repo: {no}"
    );
    let (_, no) = http_post(
        &addr,
        &format!("/api/repos/{climb}/review/7/snooze"),
        json,
        br#"{"head_sha":"abc"}"#,
    );
    assert!(
        no.contains("no such repo"),
        "a traversing repo id was not refused by snooze: {no}"
    );

    // ── a box's tracking choice ──────────────────────────────────────────────────────────────
    let (st, _) = http_post(
        &addr,
        "/api/boxes/probe-a/tracking",
        json,
        br#"{"connection":"plane"}"#,
    );
    assert_eq!(st, 204, "an ordinary box name could not record a choice");
    assert!(
        home.to_path_buf().join("boxes/probe-a/tracking").exists(),
        "the ordinary tracking write left no file"
    );
    let (st, why) = http_post(
        &addr,
        &format!("/api/boxes/{climb}/tracking"),
        json,
        br#"{"connection":"plane"}"#,
    );
    // 400 specifically, not merely "not 204": a 500 would also satisfy `!= 204` and would mean the
    // write was attempted and failed for some other reason, which is a different outcome.
    assert_eq!(
        st, 400,
        "a traversing box name was not refused as one: {why}"
    );

    // ── the mailbox, where the name is a body field and needs no encoding at all ─────────────
    let (st, _) = http_post(
        &addr,
        "/api/mailbox",
        json,
        br#"{"to":"probe-a","kind":"note","body":"hello"}"#,
    );
    assert_eq!(st, 200, "an ordinary box could not be sent a message");
    assert!(
        home.to_path_buf().join("boxes/probe-a/inbox").exists(),
        "the ordinary send left no inbox"
    );
    // SKEIN-1502: the route serves who skein can say a message is from, not only the `from` in it.
    // Fails if `api_mailbox` goes back to `load_mailbox`.
    let (st, listed) = http_get(&addr, "/api/mailbox");
    assert_eq!(st, 200);
    assert!(
        listed.contains(r#""sender":"you""#),
        "the mailbox route did not say who the message is from: {listed}"
    );
    let (st, why) = http_post(
        &addr,
        "/api/mailbox",
        json,
        format!(r#"{{"to":"{raw_climb}","kind":"note","body":"hello"}}"#).as_bytes(),
    );
    assert_ne!(st, 200, "a traversing recipient was delivered to: {why}");

    // ── registering a repo, the one place an id is minted ────────────────────────────────────
    // The clone fails (there is no such repository, and no network here), so this asserts on WHICH
    // refusal comes back: an id that never reached the filesystem, not a clone that did.
    let (_, why) = http_post(
        &addr,
        "/api/repos",
        json,
        format!(r#"{{"source":"https://github.com/acme/thing.git","id":"{raw_climb}"}}"#)
            .as_bytes(),
    );
    assert!(
        why.contains("cannot be a repo id"),
        "a traversing repo id was not refused before it became a directory: {why}"
    );
    // And the non-vacuous half: a path source is refused for being a path, not for its id.
    let (_, why) = http_post(
        &addr,
        "/api/repos",
        json,
        br#"{"source":"/home/somebody/private.git","id":"local"}"#,
    );
    assert!(
        why.contains("registers repos by remote"),
        "a local path ending in .git was accepted as a remote: {why}"
    );

    // ── nothing at all, anywhere above `$SKEIN_HOME` ─────────────────────────────────────────
    assert!(
        !marker.exists(),
        "{} was created: something wrote outside SKEIN_HOME",
        marker.display()
    );
}

/// **The `?t=` the server prints is the real token, and it opens the API.**
///
/// This exists because of the shape of a near-miss rather than of a bug: `apiauth::token` returns a
/// `secret::Secret`, whose whole purpose is that `{t}` prints `<secret>`. Converting the function
/// without converting the two call sites that build this URL compiles clean, passes every type
/// check, and ships a cockpit link that cannot open the cockpit — a failure with no compiler and no
/// panic behind it, only a person pasting a URL and being refused.
///
/// So it asserts against the bytes on disk, not against a shape: a regex for "looks like a token"
/// would be satisfied by anything, and `!= "<secret>"` would be satisfied by the next placeholder.
/// Then it spends the token, because a token that is printed correctly and does not authenticate is
/// the same outcome for the person holding it.
#[test]
fn a_printed_cockpit_url_carries_a_token_that_opens_the_api() {
    let home = token_home("printed");
    // The URL is printed with the address the socket is actually on, which with a handed socket is
    // the one this test opened rather than one `$SKEIN_ADDR` asked for (`src/bin/skein-server/main.rs`,
    // "the address printed below has to be the one a browser can reach"). So the line read below is
    // checked against the port the requests below go to, and not against a number both sides took
    // on trust.
    let (mut child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            // The warden too, where nothing listens — see the first spawn above.
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", home.to_path_buf().join("registry.json"))
            .env_remove("SKEIN_NO_API_AUTH")
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::piped())
            .stderr(Stdio::null()),
    );
    // Taken after `serving` has seen a response, so the line is already written: the server prints
    // it as soon as it has the listener, which is before the accept loop it answered on.
    let mut out = child.stdout.take().unwrap();
    // Read only what has been written; the process stays up, so `read_to_end` would block for ever.
    let mut buf = vec![0u8; 4096];
    let n = std::io::Read::read(&mut out, &mut buf).unwrap();
    let printed = String::from_utf8_lossy(&buf[..n]).into_owned();
    let _kid = Kid(child);

    let carried = printed
        .split("?t=")
        .nth(1)
        .unwrap_or_else(|| panic!("no `?t=` in what the server printed: {printed}"))
        .trim()
        .to_string();
    let on_disk = std::fs::read_to_string(home.to_path_buf().join("api-token"))
        .expect("the server minted no token file");
    assert_eq!(
        carried,
        on_disk.trim(),
        "the printed URL does not carry the fleet's token, so the cockpit link is dead: {printed}"
    );

    // And it is a credential, not just a matching string.
    let raw = format!(
        "GET /api/boxes HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {carried}\r\n\
         Connection: close\r\n\r\n"
    );
    let (st, _) = send(&addr, "GET /api/boxes", raw.as_bytes());
    assert_eq!(st, 200, "the token in the printed URL was refused");
}

/// **`store` is refused over HTTP and still accepted from the CLI** (SKEIN-535).
///
/// `add_repo` takes `store` as an arbitrary host path and uses it as one: `ensure_store`
/// (`src/kit.rs`) scaffolds a whole `.claude` tree — `README.md`, `mailbox/`, `skein/bin/`,
/// `telemetry/`, a dozen more — wherever it points, and its only guard is that the path is
/// absolute. Over HTTP that wrote that tree anywhere on the host for anyone holding the API token,
/// which is printed into every cockpit URL.
///
/// **Both halves in one test, because each one alone is satisfiable by a wrong fix.** Refusing the
/// store inside `add_repo` would close the route and break `skein add --store`, which is a real and
/// wanted use of an absolute path; leaving the route alone keeps the hole. Only the pair pins the
/// refusal to the route, which is the one place that knows which caller it is talking to.
///
/// Each half goes through its own real front door — the wire for the route, the actual `skein`
/// binary for the CLI — so neither is a call to a library function standing in for the thing.
///
/// **Asserted on the scaffold rather than on a message.** The bug is a directory tree appearing on
/// disk, so that is what is measured on both sides: the same path, refused into non-existence over
/// HTTP and created by the CLI.
#[test]
fn a_store_outside_skein_home_is_refused_over_http_and_still_accepted_from_the_cli() {
    let home = token_home("storeguard");
    // Beside `$SKEIN_HOME`, not under it — the shape the reproduction on 2026-09-05 used
    // (`/tmp/outside/evilstore`), and the shape `--store ~/thing-shared/.claude` has.
    let outside = home
        .to_path_buf()
        .parent()
        .unwrap()
        .join(format!("skein-it-storeguard-out-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&outside);

    // Registrable (so `registrable_source` lets it past) and unconnectable (so the mirror clone
    // fails on a refused connection instead of a DNS lookup or a real network round trip). Both
    // halves use the same one, so what differs between them is the store and nothing else.
    //
    // The clone failing is expected and is not what either half measures: `add_repo` runs
    // `ensure_store` BEFORE `ensure_mirror` (`src/repos/add.rs`), so the store is on disk — or refused
    // — well before the remote is ever reached.
    const SOURCE: &str = "https://127.0.0.1:1/storeguard.git";

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", home.to_path_buf().join("registry.json"))
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let json = "Content-Type: application/json\r\n";

    // ── over HTTP: refused, and nothing written ──────────────────────────────────────────────
    let (code, why) = http_post(
        &addr,
        "/api/repos",
        json,
        format!(
            r#"{{"source":"{SOURCE}","id":"storeguard","store":"{}"}}"#,
            outside.display()
        )
        .as_bytes(),
    );
    assert_eq!(
        code, 400,
        "POST /api/repos did not refuse a `store` outside $SKEIN_HOME: {why}"
    );
    // The assertion the whole item is about. It is checked before the wording below because a
    // refusal that still scaffolds the tree is the bug, whatever it says.
    assert!(
        !outside.exists(),
        "the HTTP route scaffolded a store outside $SKEIN_HOME at {} — this is SKEIN-535 itself, \
         and the status code above says nothing about it",
        outside.display()
    );
    // Refused loudly, and pointing at the way through. A 400 that only says "no" leaves the person
    // who really does want to adopt a store with nowhere to go.
    assert!(
        why.contains("skein add") && why.contains("--store"),
        "the refusal does not name the CLI as the way to adopt a store, so it is a dead end: {why}"
    );

    // ── from the CLI: the same path, accepted ────────────────────────────────────────────────
    // `skein add <url> --store <path>` — the exact line `cmd_add` serves (`src/bin/skein.rs`).
    let out = Command::new(env!("CARGO_BIN_EXE_skein"))
        .args([
            "add",
            SOURCE,
            "--id",
            "storeguard",
            "--store",
            outside.to_str().unwrap(),
        ])
        .env("SKEIN_HOME", home.path())
        .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
        .env("SKEIN_REGISTRY", home.to_path_buf().join("registry.json"))
        .env_remove("SKEIN_SHARED")
        .output()
        .unwrap();
    // Two entries `ensure_store` itself writes, so this reads the scaffold rather than the exit
    // status — the command as a whole fails at the unreachable remote, by construction, and that
    // failure is downstream of everything being measured here.
    assert!(
        outside.join("README.md").is_file() && outside.join("mailbox").is_dir(),
        "`skein add --store {}` no longer provisions a store outside $SKEIN_HOME — the CLI half of \
         SKEIN-535 has been broken by fixing the HTTP half in `add_repo` instead of at the route.\n\
         stdout: {}\n  stderr: {}",
        outside.display(),
        String::from_utf8_lossy(&out.stdout).trim(),
        String::from_utf8_lossy(&out.stderr).trim(),
    );

    let _ = std::fs::remove_dir_all(&outside);
}

/// **A server that accepts and never answers fails a request helper instead of hanging it**
/// (SKEIN-817).
///
/// Every `http_get` and `http_post` in this suite goes through [`send`], and its read had no
/// ceiling: a server wedged mid-test, after it had answered once, held the whole binary for ever,
/// and a hang names nothing. So this stands up exactly that server — a listener whose connections
/// are accepted and then left alone — and requires the panic the retry path already writes, naming
/// the request and the socket error, well inside what a hang would be.
///
/// **What makes it fail**: take `set_read_timeout` back out of `send_once`. The call below then
/// blocks in `read_to_end` for as long as the listener lives, and the watchdog panics with the
/// sentence below instead.
#[test]
fn a_server_that_accepts_and_never_answers_fails_the_request_instead_of_hanging_it() {
    let quiet = TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let addr = quiet.local_addr().unwrap().to_string();
    // Accepted and held, so the connection is as established as a real server's would be: what is
    // missing is only the answer.
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for s in quiet.incoming().flatten() {
            held.push(s);
        }
    });
    let (done, said) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let got = std::panic::catch_unwind(|| {
            send_within(
                &addr,
                "GET /quiet",
                b"GET /quiet HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
                Duration::from_millis(200),
            )
        });
        let _ = done.send(got.map_err(|p| {
            p.downcast_ref::<String>()
                .cloned()
                .unwrap_or_else(|| "a panic with no message".into())
        }));
    });
    // Three tries of 200ms plus 600ms of backoff is under two seconds; thirty is only the point at
    // which "slow" has become "hung".
    let outcome = said.recv_timeout(Duration::from_secs(30)).expect(
        "the request to a server that never answers was still waiting after 30s — it hangs",
    );
    let message = match outcome {
        Ok(got) => panic!("a server that never wrote a byte produced a response: {got:?}"),
        Err(message) => message,
    };
    assert!(
        message.contains("GET /quiet") && message.contains("failed 3 times"),
        "the failure does not name the request it was making: {message}"
    );
}

/// **The cockpit's route says "granted" only for a token that is placed and unexpired.**
///
/// Through the real server, because the stale answer was in what this route served: a grant row
/// read `live` from its date alone, and a request read `granted` for ever. Each repository below is
/// one way for the two to disagree with what is in the box.
#[test]
fn the_grants_route_derives_granted_from_what_is_placed() {
    use std::os::unix::fs::PermissionsExt;
    let home = token_home("access");
    // An App "configured" by a key file that exists and is never read, so a missing token is not
    // explained away by there being no way to mint one. No box is placed, so no refresh runs.
    let key = home.join("app-key-fixture");
    std::fs::write(&key, "").unwrap();
    std::fs::write(
        home.join("config.json"),
        serde_json::json!({
            "fleet_sandbox": "example",
            "github_app_id": "123",
            "github_app_key": key,
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(home.join("repos.json"), "[]").unwrap();

    let now = chrono::Utc::now();
    let later = (now + chrono::Duration::hours(4)).to_rfc3339();
    let earlier = (now - chrono::Duration::hours(4)).to_rfc3339();
    let grant = |repo: &str, expires: &str| serde_json::json!({"box":"web-main","repo":repo,"granted":earlier,"expires":expires});
    std::fs::write(
        home.join("git-grants.json"),
        serde_json::json!([
            grant("acme/placed", &later),
            grant("acme/missing", &later),
            grant("acme/stale", &later),
            grant("acme/ended", &earlier),
        ])
        .to_string(),
    )
    .unwrap();

    let tokens = home.join("boxes/web-main/git-tokens");
    std::fs::create_dir_all(&tokens).unwrap();
    for name in ["acme%2Fplaced", "acme%2Fstale"] {
        let path = tokens.join(name);
        std::fs::write(&path, "fixture-token-value").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    // Written two hours ago: past the hour an App token lives.
    std::fs::File::options()
        .write(true)
        .open(tokens.join("acme%2Fstale"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(2 * 3600))
        .unwrap();

    // One answered request per repository, and one whose grant is gone from the record.
    let queue = fleet_root_in(&home).join(".skein/gitgate/requests/web-main");
    let decided = home.join("gitgate/web-main");
    std::fs::create_dir_all(&queue).unwrap();
    std::fs::create_dir_all(&decided).unwrap();
    for (n, repo) in ["placed", "missing", "stale", "ended", "gone"]
        .iter()
        .enumerate()
    {
        let id = format!("20261123-10000{n}-1");
        let row = serde_json::json!({
            "id": id, "box": "web-main", "repo": format!("acme/{repo}"),
            "asked": "2026-11-23T10:00:00Z", "state": "granted",
            "decided": "2026-11-23T10:01:00Z",
        })
        .to_string();
        std::fs::write(queue.join(format!("{id}.json")), &row).unwrap();
        std::fs::write(decided.join(format!("{id}.json")), &row).unwrap();
    }

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", "")
            .env_remove("SKEIN_SELF")
            .env_remove("SANDBOX_VM_ID")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let (code, raw) = http_get(&addr, "/api/fleet/git-grants");
    assert_eq!(code, 200, "{raw}");
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    assert!(
        !body.contains("fixture-token-value"),
        "a token's value reached the page"
    );
    let shown: serde_json::Value = serde_json::from_str(body).unwrap();

    let in_list = |list: &str, repo: &str| -> String {
        shown[list]
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["repo"] == repo))
            .unwrap_or_else(|| panic!("{repo} is not in {list}: {shown}"))["access"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    for list in ["grants", "requests"] {
        // Fails if the route answers from the grant's date alone: this one has no token at all.
        assert_eq!(in_list(list, "acme/missing"), "waiting", "{list}");
        // Fails if the token's age is not compared with the hour an App token lives.
        assert_eq!(in_list(list, "acme/stale"), "token_expired", "{list}");
        // Fails if an ended grant is shown from its request's `granted`.
        assert_eq!(in_list(list, "acme/ended"), "expired", "{list}");
        // Fails if a placed, live token stops being granted, which would make the rest vacuous.
        assert_eq!(in_list(list, "acme/placed"), "granted", "{list}");
    }
    // Fails if a request whose grant is off the record still reads as granted.
    assert_eq!(in_list("requests", "acme/gone"), "withdrawn");
}

/// **A repo that lives only on this machine is added over HTTP: empty, and from a folder uploaded
/// a file at a time** (SKEIN-1660). `POST /api/repos` with `local` in place of `source`, and
/// `POST /api/repo-folders/:ticket` for each of the folder's files.
///
/// Planted and watched to fail it: `add_local_repo` without its refusal of what is sent beside
/// `local`. The upload route's own refusals were broken only in the library
/// (`repos::folder_upload_file`), not here.
#[test]
fn a_repo_that_lives_only_on_this_machine_is_added_over_http_empty_and_from_a_folder() {
    let home = token_home("localrepo");
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", home.to_path_buf().join("registry.json"))
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let json = "Content-Type: application/json\r\n";
    let home = home.to_path_buf();
    let in_master = |id: &str, args: &[&str]| -> String {
        let out = Command::new("git")
            .arg("--git-dir")
            .arg(home.join("repos").join(id).join("master"))
            .args(args)
            .output()
            .expect("git");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };

    // ── empty ────────────────────────────────────────────────────────────────────────────────
    let (code, said) = http_post(
        &addr,
        "/api/repos",
        json,
        br#"{"local":{"name":"notes","start":"empty"}}"#,
    );
    assert_eq!(code, 200, "a machine-only repo was not added: {said}");
    assert!(
        said.contains(r#""machine_only":true"#) && said.contains(r#""slug":"""#),
        "the answer does not say what was added: {said}"
    );
    assert_eq!(in_master("notes", &["rev-list", "--count", "main"]), "1");
    let (_, listed) = http_get(&addr, "/api/repos");
    assert!(
        listed.contains(r#""id":"notes""#) && listed.contains(r#""machine_only":true"#),
        "the repo list does not carry it: {listed}"
    );

    // ── what it will not have, refused rather than dropped ───────────────────────────────────
    let (code, why) = http_post(
        &addr,
        "/api/repos",
        json,
        br#"{"source":"https://github.com/acme/thing.git","local":{"name":"both","start":"empty"}}"#,
    );
    assert_eq!(
        code, 400,
        "a remote named beside `local` was dropped without a word: {why}"
    );
    assert!(why.contains("takes no `source`"), "{why}");
    assert!(!home.join("repos/both").exists());
    let (code, why) = http_post(
        &addr,
        "/api/repos",
        json,
        br#"{"local":{"name":"odd","start":"sideways"}}"#,
    );
    assert_eq!(code, 400, "{why}");
    assert!(why.contains("is not a way to start a repo"), "{why}");
    let (code, why) = http_post(
        &addr,
        "/api/repos",
        json,
        br#"{"local":{"name":"nofolder","start":"folder","upload":"never-sent"}}"#,
    );
    assert_eq!(code, 400, "{why}");
    assert!(why.contains("no folder was uploaded"), "{why}");

    // ── from a folder, a file a request ──────────────────────────────────────────────────────
    let (code, said) = http_post(
        &addr,
        "/api/repo-folders/t1",
        "x-skein-name: src%2Fmain.rs\r\n",
        b"fn main() {}\n",
    );
    assert_eq!(code, 200, "a file of the folder was not taken: {said}");
    let (code, said) = http_post(
        &addr,
        "/api/repo-folders/t1",
        "x-skein-name: README.md\r\n",
        b"hello\n",
    );
    assert_eq!(code, 200, "{said}");
    let (code, why) = http_post(
        &addr,
        "/api/repo-folders/t1",
        "x-skein-name: ..%2F..%2Fescaped.txt\r\n",
        b"out\n",
    );
    assert_eq!(code, 400, "a path out of the upload was taken: {why}");
    assert!(
        !home.join("escaped.txt").exists() && !home.join("repo-folders/escaped.txt").exists(),
        "a file was written outside its upload"
    );
    let (code, said) = http_post(
        &addr,
        "/api/repos",
        json,
        br#"{"local":{"name":"site","start":"folder","upload":"t1"}}"#,
    );
    assert_eq!(
        code, 200,
        "a repo was not made from the uploaded folder: {said}"
    );
    let mut files: Vec<String> = in_master("site", &["ls-tree", "-r", "--name-only", "main"])
        .lines()
        .map(str::to_string)
        .collect();
    files.sort();
    assert_eq!(files, ["README.md", "src/main.rs"]);
    assert!(
        !home.join("repo-folders/t1").exists(),
        "the uploaded files were kept after the repo was made from them"
    );
}

/// **A folder handed over a file at a time keeps its scripts executable, is refused past its
/// limit in skein's own words, and is removed when no repo was ever added from it**
/// (SKEIN-1673), all through the running server.
///
/// Planted and watched to fail it, one at a time: `FolderUpload::finish` giving every file 0644
/// (the mode), `FolderUpload::write` without its check and `finish` without its second look,
/// both at once (the refusal), and main.rs without its call of `sweep_folder_uploads` (the stale
/// ticket).
#[test]
fn an_uploaded_folder_keeps_its_scripts_is_refused_past_its_limit_and_is_swept_when_left() {
    let home = token_home("folderupload");
    let folders = home.to_path_buf().join("repo-folders");
    // Left two days ago by a dialog that was closed: a file that arrived and one cut short.
    let two_days_ago = std::time::SystemTime::now() - Duration::from_secs(48 * 3600);
    for at in [
        ".parts-stale/7-0",
        ".parts-stale",
        "stale/src/a.txt",
        "stale/src",
        "stale",
    ] {
        let at = folders.join(at);
        if !at.exists() {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, "left").unwrap();
        }
        std::fs::File::open(&at)
            .unwrap()
            .set_modified(two_days_ago)
            .unwrap();
    }
    // One of today, three bytes short of what a ticket takes; no blocks, so it costs no disk.
    std::fs::create_dir_all(folders.join("big")).unwrap();
    std::fs::File::create(folders.join("big/video.bin"))
        .unwrap()
        .set_len(skein::repos::FOLDER_MAX_BYTES - 3)
        .unwrap();
    assert!(
        folders.join("stale/src/a.txt").is_file() && folders.join(".parts-stale/7-0").is_file()
    );

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", home.to_path_buf().join("registry.json"))
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let home = home.to_path_buf();

    // ── the stale one goes, on the server's own clock; today's stays ─────────────────────────
    let until = Instant::now() + Duration::from_secs(60);
    while (folders.join("stale").exists() || folders.join(".parts-stale").exists())
        && Instant::now() < until
    {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        !folders.join("stale").exists() && !folders.join(".parts-stale").exists(),
        "an upload left two days ago was not removed"
    );
    assert!(
        folders.join("big/video.bin").is_file(),
        "an upload of today was removed"
    );

    // ── past the limit ───────────────────────────────────────────────────────────────────────
    let (code, why) = http_post(
        &addr,
        "/api/repo-folders/big",
        "x-skein-name: four.txt\r\n",
        b"1234",
    );
    assert_eq!(code, 400, "a folder over its limit was taken: {why}");
    assert!(
        why.contains("is larger than 2048 MB") && why.contains("at most 20000 files and 2048 MB"),
        "the refusal does not say the limit: {why}"
    );
    assert!(!folders.join("big/four.txt").exists());
    let (code, said) = http_post(
        &addr,
        "/api/repo-folders/big",
        "x-skein-name: three.txt\r\n",
        b"123",
    );
    assert_eq!(code, 200, "a file within the limit was refused: {said}");

    // ── a script stays executable ────────────────────────────────────────────────────────────
    for (name, body) in [
        ("run.sh", &b"#!/bin/sh\necho hi\n"[..]),
        ("notes.txt", &b"plain\n"[..]),
    ] {
        let (code, said) = http_post(
            &addr,
            "/api/repo-folders/t1",
            &format!("x-skein-name: {name}\r\n"),
            body,
        );
        assert_eq!(code, 200, "{said}");
    }
    let (code, said) = http_post(
        &addr,
        "/api/repos",
        "Content-Type: application/json\r\n",
        br#"{"local":{"name":"tools","start":"folder","upload":"t1"}}"#,
    );
    assert_eq!(code, 200, "{said}");
    let out = Command::new("git")
        .arg("--git-dir")
        .arg(home.join("repos/tools/master"))
        .args(["ls-tree", "-r", "--format=%(objectmode) %(path)", "main"])
        .output()
        .expect("git");
    let tree = String::from_utf8_lossy(&out.stdout);
    let mut modes: Vec<&str> = tree.lines().collect();
    modes.sort();
    assert_eq!(modes, ["100644 notes.txt", "100755 run.sh"]);
    assert!(
        !folders.join("t1").exists() && !folders.join(".parts-t1").exists(),
        "the uploaded files were kept after the repo was made from them"
    );
}

/// **A folder the add dialog gives up on is removed by the server at once, unless a file of it is
/// still arriving** (SKEIN-1690): `DELETE /api/repo-folders/:ticket`.
///
/// Planted and watched to fail it, one at a time: the route without its `.delete` (405, the
/// removal), and `forget_folder_upload` without its look at `in_use` (the file still arriving).
#[test]
fn a_folder_given_up_on_is_removed_at_once_but_not_while_a_file_of_it_arrives() {
    let home = token_home("folderforget");
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", home.to_path_buf().join("registry.json"))
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let folders = home.to_path_buf().join("repo-folders");
    let delete = |ticket: &str| {
        let raw = format!(
            "DELETE /api/repo-folders/{ticket} HTTP/1.1\r\nHost: {addr}\r\n\
             Authorization: Bearer {API_TOKEN}\r\nConnection: close\r\n\r\n"
        );
        send(&addr, &format!("DELETE {ticket}"), raw.as_bytes())
    };

    let (code, said) = http_post(
        &addr,
        "/api/repo-folders/left",
        "x-skein-name: src%2Fa.txt\r\n",
        b"sent before the dialog was closed\n",
    );
    assert_eq!(code, 200, "{said}");
    assert!(folders.join("left/src/a.txt").is_file());
    let (code, said) = delete("left");
    assert_eq!(code, 200, "a folder given up on was not forgotten: {said}");
    assert!(
        !folders.join("left").exists() && !folders.join(".parts-left").exists(),
        "the folder given up on is still on the server"
    );

    // A file of it still arriving: its headers and half its bytes sent, the rest held back.
    let mut arriving = TcpStream::connect(&addr).unwrap();
    arriving
        .write_all(
            format!(
                "POST /api/repo-folders/busy HTTP/1.1\r\nHost: {addr}\r\n\
                 Authorization: Bearer {API_TOKEN}\r\nConnection: close\r\n\
                 x-skein-name: big.bin\r\nContent-Length: 1000\r\n\r\nhalf"
            )
            .as_bytes(),
        )
        .unwrap();
    let began = Instant::now();
    while !folders.join(".parts-busy").is_dir() && began.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        folders.join(".parts-busy").is_dir(),
        "the arriving file never began, so nothing here is in hand"
    );
    let (code, why) = delete("busy");
    assert_eq!(
        code, 409,
        "a folder with a file arriving was not kept: {why}"
    );
    assert!(
        why.contains("still being used") && why.contains("Nothing was removed"),
        "{why}"
    );
    assert!(
        folders.join(".parts-busy").is_dir(),
        "the arriving file was removed"
    );
    drop(arriving);

    let (code, _) = delete("..");
    assert_ne!(
        code, 200,
        "a ticket that is not a name was answered as forgotten"
    );
}

/// **The add dialog's first box can be given a first task, kept for its agent's first prompt,
/// and one too long is refused before any box is made** (SKEIN-1675). `POST
/// /api/boxes/:name/create` with `task`; the launch is a stand-in (`SKEIN_LAUNCH_CMD`), since
/// what reads the task is the first agent session's shell, run for real by
/// `sandbox::tests::a_first_task_is_the_first_sessions_prompt_as_typed_and_no_later_ones`.
///
/// Planted and watched to fail it, one at a time: the handler without its `give_first_task` call
/// (the kept task), `first_task_fits` without its length check (the refusal), and
/// `give_first_task` keeping nothing when the task is empty (the stale task forgotten).
#[test]
fn a_first_box_can_be_given_a_first_task_and_one_too_long_makes_no_box() {
    let home = token_home("firsttask");
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REGISTRY", home.to_path_buf().join("registry.json"))
            .env("SKEIN_LAUNCH_CMD", "true")
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let json = "Content-Type: application/json\r\n";
    let tasks = home.to_path_buf().join("first-tasks");
    let (code, said) = http_post(
        &addr,
        "/api/repos",
        json,
        br#"{"local":{"name":"notes","start":"empty"}}"#,
    );
    assert_eq!(code, 200, "{said}");

    let typed = "Fix the \"$(whoami)\" bug in `src/main.rs`,\nthen say what you changed.";
    let body = serde_json::json!({ "repo": "notes", "task": format!("  {typed}\n") }).to_string();
    let (code, said) = http_post(
        &addr,
        "/api/boxes/notes-first/create",
        json,
        body.as_bytes(),
    );
    assert_eq!(code, 202, "the box was not made: {said}");
    assert_eq!(
        std::fs::read_to_string(tasks.join("notes-first"))
            .ok()
            .as_deref(),
        Some(typed),
        "the first task was not kept, as typed, for the box's first prompt"
    );

    let long = "x".repeat(skein::sandbox::FIRST_TASK_MAX_CHARS + 1);
    let body = serde_json::json!({ "repo": "notes", "task": long }).to_string();
    let (code, why) = http_post(&addr, "/api/boxes/notes-long/create", json, body.as_bytes());
    assert_eq!(code, 400, "a first task too long was taken: {why}");
    assert!(
        why.contains("2001 characters")
            && why.contains("at most 2000")
            && why.contains("No box was made"),
        "{why}"
    );
    assert!(!tasks.join("notes-long").exists());
    let (code, _) = http_get(&addr, "/api/acts/create-notes-long");
    assert_eq!(
        code, 404,
        "a box refused for its task started a create anyway"
    );

    // A task left by an earlier box of a name is forgotten by a create that gives none.
    std::fs::write(tasks.join("notes-again"), "an old box's task").unwrap();
    let (code, said) = http_post(
        &addr,
        "/api/boxes/notes-again/create",
        json,
        br#"{"repo":"notes"}"#,
    );
    assert_eq!(code, 202, "{said}");
    assert!(
        !tasks.join("notes-again").exists(),
        "a box made with no task would open on an earlier box's"
    );
}

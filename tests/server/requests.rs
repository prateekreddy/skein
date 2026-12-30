//! What a request can ask for and what it is refused: a path that tries to climb out of
//! `$SKEIN_HOME`, the token a printed cockpit URL carries, and a store outside the home refused
//! over HTTP.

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
/// Two routes, and they were not wrong the same way. (The review queue's `archive` and `snooze`,
/// and sending to the mailbox, were three more until they went, SKEIN-1735.) `tracking` reaches a library function that
/// builds a path out of a box name that no caller had validated. `POST /api/repos` minted a repo id straight into a directory name.
#[test]
fn a_request_string_that_becomes_a_path_cannot_climb_out_of_skein_home() {
    let home = token_home("traversal");
    // The marker sits one level above `$SKEIN_HOME`, which is exactly where `../../` from
    // `<home>/boxes/<name>` lands.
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
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let json = "Content-Type: application/json\r\n";

    // ── a box's tracking choice ──────────────────────────────────────────────────────────────
    let (st, _) = http_post(
        &addr,
        "/api/boxes/probe-a/settings",
        json,
        br#"{"setting":"tracking","value":"plane"}"#,
    );
    assert_eq!(st, 204, "an ordinary box name could not record a choice");
    assert!(
        home.to_path_buf().join("boxes/probe-a/tracking").exists(),
        "the ordinary tracking write left no file"
    );
    let (st, why) = http_post(
        &addr,
        &format!("/api/boxes/{climb}/settings"),
        json,
        br#"{"setting":"tracking","value":"plane"}"#,
    );
    // 400 specifically, not merely "not 204": a 500 would also satisfy `!= 204` and would mean the
    // write was attempted and failed for some other reason, which is a different outcome.
    assert_eq!(
        st, 400,
        "a traversing box name was not refused as one: {why}"
    );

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

/// **The `?t=` the server prints to a terminal is the real token, and it opens the API.**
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
fn a_cockpit_url_printed_to_a_terminal_carries_a_token_that_opens_the_api() {
    let home = token_home("printed");
    // The URL is printed with the address the socket is actually on, which with a handed socket is
    // the one this test opened rather than one `$SKEIN_ADDR` asked for (`src/bin/skein-server/main.rs`,
    // "the address printed below has to be the one a browser can reach"). So the line read below is
    // checked against the port the requests below go to, and not against a number both sides took
    // on trust.
    let (mut out, theirs) = a_terminal();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            // The warden too, where nothing listens — see the first spawn above.
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env_remove("SKEIN_NO_API_AUTH")
            .stdout(Stdio::from(theirs))
            .stderr(Stdio::null()),
    );
    // Taken after `serving` has seen a response, so the line is already written: the server prints
    // it as soon as it has the listener, which is before the accept loop it answered on.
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
    let on_disk = std::fs::read_to_string(home.to_path_buf().join("private/api-token"))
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

/// A terminal: the side a person reads, and the side a process is started on.
fn a_terminal() -> (std::fs::File, std::os::fd::OwnedFd) {
    use std::os::fd::FromRawFd;
    let (mut ours, mut theirs) = (0, 0);
    let null = std::ptr::null_mut();
    // SAFETY: `openpty` writes the two descriptors and is given no name, modes or size to read.
    let made = unsafe { libc::openpty(&mut ours, &mut theirs, null, null as _, null as _) };
    assert_eq!(made, 0, "openpty: {}", std::io::Error::last_os_error());
    // SAFETY: `openpty` has just made both, and nothing else owns them. Close-on-exec, so the
    // server holds its own copy of one and no other.
    unsafe {
        libc::fcntl(ours, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(theirs, libc::F_SETFD, libc::FD_CLOEXEC);
        (
            std::fs::File::from_raw_fd(ours),
            std::os::fd::OwnedFd::from_raw_fd(theirs),
        )
    }
}

/// **What a server prints when it is no terminal that reads it says where the cockpit is and how to
/// open it, and never the key; and its start leaves the logs kept before it the same way**
/// (SKEIN-2166). Under a doorway and without one. The key is this fixture's own.
///
/// What makes it fail: the link printed whatever reads it (the first assertion); a line that does
/// not say how to open the cockpit; the start not calling `fleet::tidy_server_log`, or on one of the
/// two files only.
#[test]
fn a_servers_log_never_holds_the_cockpits_key() {
    use std::os::unix::fs::PermissionsExt;
    for (pin, way_in) in [
        (
            TheDoorwaysPin::Set,
            skein::apiauth::OPEN_FROM_THE_HOST.to_string(),
        ),
        (TheDoorwaysPin::Unset, "/private/api-token".to_string()),
    ] {
        let home = token_home("quiet-log");
        let logs = ["server.log", "server.log.1"].map(|n| home.to_path_buf().join(n));
        for log in &logs {
            let line =
                format!("before\nskein-server → http://127.0.0.1:7878/?t={API_TOKEN}\nafter\n");
            std::fs::write(log, line).unwrap();
            std::fs::set_permissions(log, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let said = home.to_path_buf().join("said");
        let out = std::fs::File::create(&said).unwrap();
        let (child, addr) = serving_with(
            skein_server()
                .env("SKEIN_HOME", home.path())
                .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
                .env("SKEIN_WARDEN", "127.0.0.1:1")
                .env_remove("SKEIN_NO_API_AUTH")
                .stdout(Stdio::from(out.try_clone().unwrap()))
                .stderr(Stdio::from(out)),
            pin,
        );
        let _kid = Kid(child);
        let said = std::fs::read_to_string(said).unwrap();
        assert!(!said.contains(API_TOKEN), "the key was printed");
        assert!(
            said.contains(&format!("http://{addr}")) && said.contains(&way_in),
            "it does not say where the cockpit is and how to open it: {said}"
        );
        for log in &logs {
            let now = std::fs::read_to_string(log).unwrap();
            assert!(
                !now.contains(API_TOKEN)
                    && now.starts_with("before\n")
                    && now.contains("\nafter\n"),
                "{}: {now}",
                log.display()
            );
            let mode = std::fs::metadata(log).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", log.display());
        }
    }
}

/// **`store` is refused over HTTP and from the CLI, and neither writes it** (SKEIN-535,
/// SKEIN-1607).
///
/// `ensure_store` (`src/kit.rs`) scaffolds a whole `.claude` tree — `README.md`, `mailbox/`,
/// `skein/bin/`, `telemetry/`, a dozen more — wherever it points, and its only guard is that the
/// path is absolute. Taken from a caller, that would write the tree anywhere on the host for anyone
/// holding the API token, which is printed into every cockpit URL. `add_repo` takes no store.
///
/// **Both front doors, because a caller who names a store must be refused rather than quietly
/// given skein's own**: the route reads `store` only to refuse it, and the CLI refuses `--store`
/// like `--agent`. Each half goes through its own real front door — the wire for the route, the
/// actual `skein` binary for the CLI.
///
/// **Asserted on the scaffold as well as on the refusal.** The harm is a directory tree appearing
/// on disk, so that is what is measured on both sides.
///
/// What fails it: the route's `store` check deleted (the add goes on, to the clone, and answers
/// with its error rather than this refusal's words), or `cmd_add`'s `--store` check deleted (the
/// flag is ignored and the CLI's error is the clone's).
#[test]
fn a_store_is_refused_over_http_and_from_the_cli_and_nothing_is_written() {
    let home = token_home("storeguard");
    // Beside `$SKEIN_HOME`, not under it — the shape the reproduction on 2026-09-05 used
    // (`/tmp/outside/evilstore`).
    let outside = home
        .to_path_buf()
        .parent()
        .unwrap()
        .join(format!("skein-it-storeguard-out-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&outside);

    // Registrable (so `registrable_source` lets it past) and unconnectable, so that an add which
    // got past the refusal fails on a refused connection instead of a real network round trip.
    const SOURCE: &str = "https://127.0.0.1:1/storeguard.git";

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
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
    assert_eq!(code, 400, "POST /api/repos did not refuse a `store`: {why}");
    assert!(
        !outside.exists(),
        "the HTTP route scaffolded a store outside $SKEIN_HOME at {} — this is SKEIN-535 itself, \
         and the status code above says nothing about it",
        outside.display()
    );
    assert!(
        why.contains("`store` is not accepted") && why.contains("Leave `store` out"),
        "the 400 is not the route's refusal, so the add went past it: {why}"
    );

    // ── from the CLI: the same path, refused ─────────────────────────────────────────────────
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
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && said.contains("leave out --store"),
        "`skein add --store` was not refused in its own words, so the flag was ignored: {said}"
    );
    assert!(
        !outside.exists() && !home.path().join("repos/storeguard").exists(),
        "a refused `skein add --store` wrote something: {}",
        outside.display()
    );

    let _ = std::fs::remove_dir_all(&outside);
}

/// The words of a refusal, as the page reads them out of its JSON.
fn refusal(answer: &str) -> String {
    let body = answer
        .split_once("\r\n\r\n")
        .map_or(answer, |(_, body)| body);
    let body: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let said = body["error"].as_str();
    said.unwrap_or_else(|| panic!("no refusal in {answer}"))
        .to_string()
}

/// **A second repo whose last path segment is a held id is refused over HTTP and from the CLI,
/// and the first is untouched** (SKEIN-1505).
///
/// The id defaults to the last segment, so `owner-b/tools` after `owner-a/tools` asks for
/// `tools`; before the refusal it replaced the first entry while its store, memory and boxes
/// stayed. The library's own test (`a_second_repo_with_the_same_last_segment_is_refused_and_the_first_kept`)
/// pins the decision; this pins that both front doors carry it to the person: a 400 whose body
/// names both repos and the command that adds it under another id (the add dialog shows those words
/// as they are), and the CLI's error in the same words.
///
/// What fails it: the early `id_collision` call in `add_repo_with_token_with` removed. The add
/// then goes on to make `repos/tools` and fails at the clone, with the clone's words.
#[test]
fn a_second_repo_with_the_same_last_segment_is_refused_over_http_and_from_the_cli() {
    let home = token_home("idclash");
    // Unconnectable, so an add that got past the refusal fails on a refused connection rather than
    // a real network round trip.
    const FIRST: &str = "https://127.0.0.1:1/owner-a/tools.git";
    const SECOND: &str = "https://127.0.0.1:1/owner-b/tools.git";
    std::fs::write(
        home.to_path_buf().join("repos.json"),
        format!(r#"[{{"id":"tools","source":"{FIRST}","store":"/var/tmp/skein-it-kept-store"}}]"#),
    )
    .unwrap();
    // Both repos, and the whole command that gives another id, as it is typed on the computer: no
    // shell there or in a box holds a bare `skein` (SKEIN-1939).
    let command = format!("\n    sbx exec skein-fleet skein add {SECOND} --id tools-2");
    let refused = |why: &str| why.contains(FIRST) && why.trim_end().ends_with(&command);

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let (code, why) = http_post(
        &addr,
        "/api/repos",
        "Content-Type: application/json\r\n",
        format!(r#"{{"source":"{SECOND}"}}"#).as_bytes(),
    );
    assert_eq!(
        code, 400,
        "POST /api/repos did not refuse the held id: {why}"
    );
    assert!(
        refused(&refusal(&why)),
        "the 400 does not name both repos and a way to choose an id: {why}"
    );

    let out = Command::new(env!("CARGO_BIN_EXE_skein"))
        .args(["add", SECOND])
        .env("SKEIN_HOME", home.path())
        .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && refused(&said),
        "`skein add` did not refuse the held id in the same words: {said}"
    );

    // By entry, not by byte: the server writes the registry back on start with every field
    // spelled out.
    let kept: serde_json::Value =
        serde_json::from_slice(&std::fs::read(home.to_path_buf().join("repos.json")).unwrap())
            .unwrap();
    let kept = kept.as_array().expect("the registry is a list");
    assert!(
        kept.len() == 1
            && kept[0]["id"] == "tools"
            && kept[0]["source"] == FIRST
            && kept[0]["store"] == "/var/tmp/skein-it-kept-store",
        "the first repo's entry did not survive as it was: {kept:?}"
    );
    assert!(
        !home.to_path_buf().join("repos/tools").exists(),
        "a refused add wrote a store or a mirror under the first repo's id"
    );
}

/// **A repo is not added from the page under the id of one that was removed** (SKEIN-2137): the first
/// is added and removed by the real `skein`, from a repository on this disk, and the 400 the dialog
/// gets for the second names both and gives the whole command. `tests/removed_repo.rs` has what each
/// add finds.
///
/// What fails it: `id_collision` asking only the registered repos. The add is then answered 200, with
/// the first repo's mirror under the second's address.
#[test]
fn a_repo_is_not_added_over_http_under_a_removed_ones_id() {
    const FIRST: &str = "https://git.example.test/a/tools.git";
    const SECOND: &str = "https://git.example.test/b/tools.git";
    let home = token_home("idremoved");
    let up = home.join("up/a/tools.git");
    let config = home.join("test-gitconfig");
    let to = home.join("up");
    std::fs::create_dir_all(&up).unwrap();
    let to = format!(
        "[url \"file://{}/\"]\n\tinsteadOf = https://git.example.test/\n",
        to.display()
    );
    std::fs::write(&config, to).unwrap();
    let made = Command::new("git")
        .args(["init", "-q", "--bare"])
        .arg(&up)
        .status();
    assert!(made.unwrap().success());
    let env = [
        ("SKEIN_HOME", home.to_path_buf()),
        ("SKEIN_FLEET_ROOT", fleet_root_in(&home)),
        ("GIT_CONFIG_GLOBAL", config),
        ("SKEIN_WARDEN", "127.0.0.1:1".into()),
        ("SKEIN_GITHUB_API", "http://127.0.0.1:1".into()),
    ];
    for args in [
        &["add", FIRST][..],
        &["remove", "tools", "--confirm", "tools"],
    ] {
        let mut skein = Command::new(env!("CARGO_BIN_EXE_skein"));
        let out = skein.args(args).envs(env.clone()).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "skein {args:?}: {said}");
    }

    let mut server = skein_server();
    let server = server.envs(env).stdout(Stdio::null()).stderr(Stdio::null());
    let (child, addr) = serving(server);
    let _kid = Kid(child);
    let body = format!(r#"{{"source":"{SECOND}"}}"#);
    let json = "Content-Type: application/json\r\n";
    let (code, why) = http_post(&addr, "/api/repos", json, body.as_bytes());
    let command = format!("\n    sbx exec skein-fleet skein add {SECOND} --id tools-2");
    assert_eq!(code, 400, "the add was not refused: {why}");
    let why = refusal(&why);
    assert!(
        why.contains(FIRST) && why.trim_end().ends_with(&command),
        "the 400 does not name the removed repo and a command that works: {why}"
    );
    let kept = std::fs::read_to_string(home.join("repos/tools/mirror/config")).unwrap();
    assert!(kept.contains(FIRST) && !kept.contains(SECOND), "{kept}");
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
    // `web-main`'s own repository, with an identity that owns the App: a box of a repository with
    // no identity is given no GitHub access at all (SKEIN-1643), which would answer `no_token`
    // for every grant below before the placed token was looked at.
    std::fs::write(
        home.join("repos.json"),
        br#"[{"id":"web","source":"https://github.com/acme/web.git","store":"/nonexistent","agent":"claude","identity":"me"}]"#,
    )
    .unwrap();
    std::fs::write(
        home.join("identities.json"),
        br#"{"identities":[{"id":"me","name":"Personal","credentials":[{"id":"app","label":"GitHub App 123","kind":"app"}]}]}"#,
    )
    .unwrap();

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
    let outbox = fleet_root_in(&home).join(".skein/outbox/web-main");
    let decided = home.join("gitgate/web-main");
    std::fs::create_dir_all(&outbox).unwrap();
    std::fs::create_dir_all(&decided).unwrap();
    for (n, repo) in ["placed", "missing", "stale", "ended", "gone"]
        .iter()
        .enumerate()
    {
        let id = format!("20261123-10000{n}-1");
        let envelope = serde_json::json!({
            "schema": 1, "id": id, "kind": "write", "at": "2026-11-23T10:00:00Z",
            "body": {"repo": format!("acme/{repo}"), "reason": ""},
        });
        std::fs::write(outbox.join(format!("{id}.json")), envelope.to_string()).unwrap();
        let row = serde_json::json!({
            "id": id, "box": "web-main", "repo": format!("acme/{repo}"),
            "asked": "2026-11-23T10:00:00Z", "state": "granted",
            "decided": "2026-11-23T10:01:00Z",
        });
        std::fs::write(decided.join(format!("{id}.json")), row.to_string()).unwrap();
    }

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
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

/// **The owner's answer decides whether a box may push, and the page is told which it was given**
/// (SKEIN-2153): an ask to push answered with reading only over `POST /api/queue/:ref`, and one to
/// read approved by an answer that does not say which. A token sent to be stored for reading is not
/// stored while GitHub cannot say that it cannot push.
///
/// What would make it fail: the route dropping `reads_only` from an answer (the first grant is one to
/// push), or reading its absence as "to push" (the second is); `GET /api/fleet/git-grants` not saying
/// it of a grant or of a token; the credential route saving a token for reading as one to push with,
/// which GitHub out of reach lets through unchecked.
#[test]
fn an_answer_for_reading_only_is_a_grant_the_page_shows_as_one() {
    use std::os::unix::fs::PermissionsExt;
    let home = token_home("reading-only");
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    std::fs::write(
        home.join("repos.json"),
        br#"[{"id":"web","source":"https://github.com/acme/web.git","store":"/nonexistent","agent":"claude","identity":"me"}]"#,
    )
    .unwrap();
    std::fs::write(
        home.join("identities.json"),
        br#"{"identities":[{"id":"me","name":"Personal","credentials":[
            {"id":"own","label":"own","repos":["acme/web"]},
            {"id":"reads","label":"reads","repos":["acme/lib","acme/docs"],"reads_only":true}]}]}"#,
    )
    .unwrap();
    let pats = home.join("private/github-pats");
    std::fs::create_dir_all(&pats).unwrap();
    for id in ["own", "reads"] {
        std::fs::write(pats.join(id), format!("skein-test-{id}")).unwrap();
        std::fs::set_permissions(pats.join(id), std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let outbox = fleet_root_in(&home).join(".skein/outbox/web-main");
    std::fs::create_dir_all(&outbox).unwrap();
    std::fs::create_dir_all(home.join("boxes/web-main/inbox")).unwrap();
    for (id, body) in [
        (
            "w-0c000001",
            serde_json::json!({"repo": "acme/lib", "reason": ""}),
        ),
        (
            "w-0c000002",
            serde_json::json!({"reads": "acme/docs", "reason": ""}),
        ),
    ] {
        let envelope = serde_json::json!({
            "schema": 1, "id": id, "kind": "write", "at": "2026-12-27T10:00:00Z", "body": body,
        });
        std::fs::write(outbox.join(format!("{id}.json")), envelope.to_string()).unwrap();
    }
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_GITHUB_API", "http://127.0.0.1:1")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    for hours in ["-1", "8761", "9223372036854775807"] {
        let answer = format!(r#"{{"approve":true,"hours":{hours},"repo":"acme/docs"}}"#);
        let (code, raw) = answer_by_ref(&addr, "git-write", "w-0c000002", answer.as_bytes());
        assert_eq!(code, 400, "{hours} hours: {raw}");
        assert!(raw.contains("1 hour to 365 days"), "{raw}");
    }
    for (id, answer) in [
        (
            "w-0c000001",
            &br#"{"approve":true,"hours":24,"reads_only":true,"repo":"acme/lib"}"#[..],
        ),
        (
            "w-0c000002",
            &br#"{"approve":true,"hours":168,"repo":"acme/docs"}"#[..],
        ),
    ] {
        let (code, raw) = answer_by_ref(&addr, "git-write", id, answer);
        assert_eq!(code, 200, "{id}: {raw}");
    }
    let (code, raw) = http_post(
        &addr,
        "/api/fleet/git-credentials",
        "Content-Type: application/json\r\n",
        br#"{"id":"new","label":"new","repos":["acme/lib"],"token":"skein-test-new","identity":"me","reads_only":true}"#,
    );
    assert_eq!(code, 400, "stored with GitHub out of reach: {raw}");
    assert!(raw.contains("not saved for reading only"), "{raw}");

    let (code, raw) = http_get(&addr, "/api/fleet/git-grants");
    assert_eq!(code, 200, "{raw}");
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    let shown: serde_json::Value = serde_json::from_str(body).unwrap();
    let grants = shown["grants"].as_array().unwrap();
    assert_eq!(grants.len(), 2, "{shown}");
    for g in grants {
        assert_eq!(g["reads_only"], true, "given to push: {g}");
        let at = |k: &str| chrono::DateTime::parse_from_rfc3339(g[k].as_str().unwrap()).unwrap();
        let days = if g["repo"] == "acme/docs" { 7 } else { 1 };
        assert_eq!((at("expires") - at("granted")).num_days(), days, "{g}");
    }
    let tokens: Vec<(&str, bool)> = shown["credentials"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["id"].as_str().unwrap(), c["reads_only"] == true))
        .collect();
    assert_eq!(tokens, [("own", false), ("reads", true)]);
}

/// **A standing grant for a pair of repos is withdrawn on its own** (SKEIN-1702), through
/// `POST /api/fleet/git-pairs/withdraw` as the identities page sends it: that pair leaves the record
/// and `GET /api/fleet/git-grants`'s `pairs`, the other pair stays, and so does the grant a box was
/// given under the pair, which is ended on its own. A second withdrawal of the same pair is refused
/// in words rather than answered as done.
///
/// What would make it fail: the route not wired or not a POST; `gitgate::withdraw_pair` removing
/// every pair, or the box grants too (`revoke`'s shape); a withdrawal that removed nothing
/// answering 204.
#[test]
fn a_standing_pair_grant_is_withdrawn_alone() {
    let home = token_home("pairs");
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    std::fs::write(home.join("repos.json"), "[]").unwrap();
    std::fs::write(
        home.join("git-pair-grants.json"),
        serde_json::json!([
            {"from": "acme/web", "repo": "acme/docs", "granted": "2026-12-10T09:30:00Z"},
            {"from": "acme/api", "repo": "acme/docs", "granted": "2026-12-10T10:00:00Z"},
        ])
        .to_string(),
    )
    .unwrap();
    let box_grant = serde_json::json!([{"box": "web-main", "repo": "acme/docs",
        "granted": "2026-12-10T09:30:00Z", "expires": ""}]);
    std::fs::write(home.join("git-grants.json"), box_grant.to_string()).unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let json = "Content-Type: application/json\r\n";
    let withdraw = br#"{"from":"acme/web","repo":"acme/docs"}"#;

    let (code, raw) = http_post(&addr, "/api/fleet/git-pairs/withdraw", json, withdraw);
    assert_eq!(code, 204, "{raw}");
    let left: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.join("git-pair-grants.json")).unwrap())
            .unwrap();
    let froms: Vec<&str> = left
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["from"].as_str())
        .collect();
    assert_eq!(froms, ["acme/api"], "the wrong pairs are left: {left}");
    let grants: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.join("git-grants.json")).unwrap())
            .unwrap();
    assert_eq!(
        grants[0]["box"], "web-main",
        "the box's own grant went with the pair: {grants}"
    );

    let (code, raw) = http_get(&addr, "/api/fleet/git-grants");
    assert_eq!(code, 200, "{raw}");
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    let shown: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(
        shown["pairs"].as_array().map(|p| p.len()),
        Some(1),
        "the page is not shown what is left: {shown}"
    );

    let (code, raw) = http_post(&addr, "/api/fleet/git-pairs/withdraw", json, withdraw);
    assert_eq!(
        code, 400,
        "a withdrawal that changed nothing read as done: {raw}"
    );
    assert!(
        raw.contains("no standing grant lets the boxes of acme/web push to acme/docs"),
        "the refusal does not say why: {raw}"
    );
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
    assert_eq!(code, 204, "a folder given up on was not forgotten: {said}");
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
    assert_eq!(
        code, 400,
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
/// `give_first_task` keeping nothing when the task is empty (the stale task forgotten). And an
/// unknown `agent` dropped for the repo's own (the box is made).
#[test]
fn a_first_box_can_be_given_a_first_task_and_one_too_long_makes_no_box() {
    let home = token_home("firsttask");
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_LAUNCH_CMD", "true")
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

    // An agent skein does not have is refused by name, not swapped for the repo's (SKEIN-2097).
    let body = serde_json::json!({ "repo": "notes", "agent": "nope" }).to_string();
    let (code, why) = http_post(&addr, "/api/boxes/notes-nope/create", json, body.as_bytes());
    assert_eq!(
        code, 400,
        "a box was made with an agent skein does not have: {why}"
    );
    assert!(
        why.contains("unsupported runtime")
            && why.contains("nope")
            && why.contains("No box was made"),
        "{why}"
    );
    let (code, _) = http_get(&addr, "/api/acts/create-notes-nope");
    assert_eq!(
        code, 404,
        "a create was begun for an agent skein does not have"
    );

    let long = "x".repeat(skein::sandbox::FIRST_TASK_MAX_BYTES + 1);
    let body = serde_json::json!({ "repo": "notes", "task": long }).to_string();
    let (code, why) = http_post(&addr, "/api/boxes/notes-long/create", json, body.as_bytes());
    assert_eq!(code, 400, "a first task too long was taken: {why}");
    assert!(
        why.contains("8001 bytes")
            && why.contains("at most 8000")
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

/// **A create sent again runs on the branch and the task the box was first given, and is refused
/// for a box with no failed start** (SKEIN-2084). `POST /api/boxes/:name/create` with `again`.
///
/// The launch is a stand-in that says the branch it was handed and fails, keeping its reason where
/// `skein start` does. What would make it fail: the handler taking the request's own empty branch
/// (the act says no branch), or calling `give_first_task` (the kept task is forgotten).
#[test]
fn a_create_sent_again_keeps_the_branch_and_the_task_the_box_was_given() {
    let home = token_home("createagain");
    let at = home.to_path_buf();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env(
                "SKEIN_LAUNCH_CMD",
                format!(
                    "echo on={{branch}}; mkdir -p '{0}/starts'; echo 'the clone was refused' > '{0}/starts/'{{name}}.err; exit 1",
                    at.display()
                ),
            )
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let json = "Content-Type: application/json\r\n";
    let (code, said) = http_post(
        &addr,
        "/api/repos",
        json,
        br#"{"local":{"name":"notes","start":"empty"}}"#,
    );
    assert_eq!(code, 200, "{said}");
    let ended = || {
        for _ in 0..200 {
            let (_, look) = http_get(&addr, "/api/acts/create-notes-first");
            if look.contains("ended") {
                return look;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the create never ended");
    };
    let create = "/api/boxes/notes-first/create";
    let (code, said) = http_post(&addr, create, json, br#"{"again":true}"#);
    assert_eq!(code, 400, "a box never asked for was made: {said}");

    let first = br#"{"repo":"notes","branch":"feat/x","task":"count the notes"}"#;
    let (code, said) = http_post(&addr, create, json, first);
    assert_eq!(code, 202, "{said}");
    ended();
    // The stand-in launch does not write the launch spec `skein`'s own does.
    std::fs::create_dir_all(at.join("launch")).unwrap();
    std::fs::write(
        at.join("launch/notes-first.json"),
        r#"{"branch":"feat/x","agent":"claude"}"#,
    )
    .unwrap();

    let (code, said) = http_post(&addr, create, json, br#"{"again":true}"#);
    assert_eq!(code, 202, "a failed create was not sent again: {said}");
    let look = ended();
    assert!(
        look.contains("on=feat/x"),
        "it ran without its branch: {look}"
    );
    assert_eq!(
        std::fs::read_to_string(at.join("first-tasks/notes-first"))
            .ok()
            .as_deref(),
        Some("count the notes"),
        "the task the box was given was lost"
    );
}

/// **A box being created when the server stops is made all the same, and the next server knows of
/// it** (SKEIN-2164): its row says starting, another create of it is refused and takes nothing of the
/// first's, asked for at the same moment or after the restart, and it goes on to its end, past what it
/// says on the way there.
///
/// The launch is a stand-in that writes the start record as `skein start` does and waits to be told to
/// go on. What would make it fail: what it says going to a pipe the first server read, which ends it at
/// its next line; or two creates admitted beside each other, the second of which leaves its own task.
#[test]
fn a_box_being_created_when_the_server_stops_is_made_and_known_to_the_next() {
    let home = token_home("createcut");
    let at = home.to_path_buf();
    let script = at.join("launch.sh");
    std::fs::write(
        &script,
        format!(
            "cd '{}'; mkdir -p starts\n\
             boot=$(cat /proc/sys/kernel/random/boot_id)\n\
             began=$(sed 's/.*) //' /proc/$$/stat | cut -d' ' -f20)\n\
             printf '{{\"pid\":%s,\"boot\":\"%s\",\"start\":%s,\"step\":\"clone\"}}' \
               $$ $boot $began > starts/new; mv starts/new starts/$1.starting\n\
             for i in $(seq 600); do [ -e go ] && break; sleep 0.1; done\n\
             echo 'step 4' >&2; echo 'step 5'; touch finished; rm starts/$1.starting\n",
            at.display()
        ),
    )
    .unwrap();
    let server = || {
        let (child, addr) = serving(
            skein_server()
                .env("SKEIN_HOME", home.path())
                .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
                .env("SKEIN_WARDEN", "127.0.0.1:1")
                .env(
                    "SKEIN_LAUNCH_CMD",
                    format!("exec sh '{}' {{name}}", script.display()),
                )
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        );
        (Kid(child), addr)
    };
    let until = |what: &str, done: &dyn Fn() -> bool| {
        for _ in 0..600 {
            if done() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{what}");
    };
    let json = "Content-Type: application/json\r\n";
    let (first, addr) = server();
    let (code, said) = http_post(
        &addr,
        "/api/repos",
        json,
        br#"{"local":{"name":"notes","start":"empty"}}"#,
    );
    assert_eq!(code, 200, "{said}");
    let create = |addr: &str, task: &str| {
        let body = serde_json::json!({ "repo": "notes", "task": task }).to_string();
        http_post(addr, "/api/boxes/notes-first/create", json, body.as_bytes())
    };
    let kept = || std::fs::read_to_string(at.join("first-tasks/notes-first")).unwrap_or_default();
    // Asked for many times at once: one is made, on its own task.
    let asked: Vec<(String, u16)> = std::thread::scope(|all| {
        let each: Vec<_> = (0..8)
            .map(|n| {
                let (create, addr) = (&create, &addr);
                all.spawn(move || {
                    let task = format!("count the notes, {n}");
                    let (code, _) = create(addr, &task);
                    (task, code)
                })
            })
            .collect();
        each.into_iter().map(|one| one.join().unwrap()).collect()
    });
    let made: Vec<_> = asked.iter().filter(|(_, code)| *code == 202).collect();
    assert!(
        made.len() == 1 && asked.iter().all(|(_, code)| [202, 409].contains(code)),
        "{asked:?}"
    );
    assert_eq!(kept(), made[0].0, "the box has a refused create's task");
    until("the create never began", &|| {
        at.join("starts/notes-first.starting").exists()
    });
    drop(first);

    let (_second, addr) = server();
    let (_, rows) = http_get(&addr, "/api/boxes");
    assert!(
        rows.contains("notes-first") && rows.contains("\"state\":\"starting\""),
        "the next server does not say the box is starting: {rows}"
    );
    let (code, said) = create(&addr, "something else");
    assert_eq!(code, 409, "{said}");
    assert_eq!(kept(), made[0].0, "the box has a refused create's task");
    std::fs::write(at.join("go"), "").unwrap();
    until("the create died with the server that began it", &|| {
        at.join("finished").exists()
    });
}

/// **A box whose create is sent again after it failed is starting from that moment, and says nothing
/// of the start before** (SKEIN-2134): before the new start has written any record, on the board and
/// in its terminal's words. A start that fails is then on the row with its own reason, and one that
/// is killed before it could write anything is said to have stopped, not to be starting still.
///
/// The launch is a stand-in that fails with a reason the first two times, waiting to be told to the
/// second time, and is killed the third. What would make it fail: the old failure read while the
/// create runs (the row says failed, and the first reason), or nothing kept for the killed one (the
/// row goes back to the second reason, or says starting for ever).
#[test]
fn a_create_sent_again_never_shows_the_reason_the_last_one_failed() {
    let home = token_home("createagainrow");
    let at = home.to_path_buf();
    let script = at.join("launch.sh");
    std::fs::write(
        &script,
        format!(
            "cd '{}'; mkdir -p starts; echo run >> runs\n\
             case $(wc -l < runs) in\n\
             1) echo 'the first reason' > starts/$1.err; exit 1 ;;\n\
             2) for i in $(seq 600); do [ -e go ] && break; sleep 0.1; done\n\
                echo 'the second reason' > starts/$1.err; exit 1 ;;\n\
             *) kill -9 $$ ;;\n\
             esac\n",
            at.display()
        ),
    )
    .unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env(
                "SKEIN_LAUNCH_CMD",
                format!("exec sh '{}' {{name}}", script.display()),
            )
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let json = "Content-Type: application/json\r\n";
    let (code, said) = http_post(
        &addr,
        "/api/repos",
        json,
        br#"{"local":{"name":"notes","start":"empty"}}"#,
    );
    assert_eq!(code, 200, "{said}");
    let row = || {
        let (_, body) = http_get(&addr, "/api/boxes");
        let rows = &body[body.find('[').expect("a list of boxes")..];
        let rows: serde_json::Value =
            serde_json::from_str(&rows[..=rows.rfind(']').unwrap()]).unwrap();
        let rows = rows.as_array().unwrap();
        let row = rows.iter().find(|b| b["name"] == "notes-first");
        let row = row.unwrap_or_else(|| panic!("the box has no row: {body}"));
        let said = |key: &str| row[key].as_str().unwrap_or_default().to_string();
        (said("state"), said("failure"))
    };
    // Until the board says other than starting, which each of these launches brings about.
    let ended = || {
        for _ in 0..600 {
            let now = row();
            if now.0 != "starting" {
                return now;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the box said starting for ever");
    };
    let create = |body: &[u8]| http_post(&addr, "/api/boxes/notes-first/create", json, body);
    // Sent again once the last command is over: its act refuses a second one until then.
    let again = || {
        for _ in 0..200 {
            let (code, said) = create(br#"{"again":true}"#);
            if code == 202 {
                return;
            }
            assert!(code == 409 && said.contains("already running"), "{said}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the last create never ended");
    };

    let (code, said) = create(br#"{"repo":"notes"}"#);
    assert_eq!(code, 202, "{said}");
    assert_eq!(ended(), ("failed".into(), "the first reason".into()));

    again();
    assert_eq!(row(), ("starting".into(), String::new()), "sent again");
    let (code, said) = create(br#"{"again":true}"#);
    assert!(
        code == 409 && said.contains("notes-first is already starting."),
        "{code} {said}"
    );
    std::fs::write(at.join("go"), "").unwrap();
    assert_eq!(ended(), ("failed".into(), "the second reason".into()));

    again();
    let (state, why) = ended();
    assert!(
        state == "failed" && why.starts_with("Its last start stopped before it finished"),
        "{state}: {why}"
    );
}

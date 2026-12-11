//! The HTTP surface as a person's browser meets it: the UI and vendored assets served, routes
//! guarded, a slow fleet not starving other requests, settings saved field by field, and the
//! repo list naming the repository the host will mint for.

use super::*;

#[test]
fn server_serves_ui_vendor_and_guards_routes() {
    let dir = Scratch::temp("skein-it-registry");
    let reg = dir.join("sandboxes.json");
    std::fs::write(
        &reg,
        r#"{"thing-a":{"branch":"a","dir":"/d","lastSeen":"2026-01-01T00:00:00Z","status":"done"}}"#,
    )
    .unwrap();

    // A placement, because that is what makes a box a box. `fleet_sandbox` defaults to
    // `skein-fleet`, so this host is in the fleet model — where the placement records are the
    // register and a registry entry alone is a box skein never placed. The board stopped asking
    // `sbx ls` on every tick, and this is the other side of that: it no longer needs to.
    let home = token_home("routes");
    let places = home.to_path_buf().join("places");
    std::fs::create_dir_all(&places).unwrap();
    std::fs::write(
        places.join("thing-a.json"),
        r#"{"sandbox":"skein-fleet","ns_pid":1,"home":"/boxes/thing-a/home","tree":"/boxes/thing-a/tree","sock":"/boxes/thing-a/session.sock"}"#,
    )
    .unwrap();

    // **No `$SKEIN_ADDR`, and no port chosen in advance.** `serving` hands the server a socket it
    // already holds — see [`handed`] for why every spawn in this file is written this way now.
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_REGISTRY", &reg)
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            // **And the warden, at an address where nothing listens.** This is a real
            // `skein-server`, so it asks one at boot — and it inherits `$SKEIN_TEST` from
            // cargo's `[env]` table, so `warden_client` refuses it the default rather than
            // letting it ask whatever warden the machine running the suite can reach
            // (SKEIN-762). Port 1 on loopback is refused by the kernel, which is also the
            // answer `the_server_says_at_boot_when_no_warden_is_answering` is about.
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let (st, body) = http_get(&addr, "/");
    assert_eq!(st, 200);
    assert!(
        body.to_ascii_lowercase()
            .contains("cache-control: no-store"),
        "embedded UI must not survive a binary upgrade in the browser cache"
    );
    assert!(
        body.contains("/vendor/xterm.js"),
        "UI must reference vendored xterm"
    );
    assert!(body.contains("</html>"), "UI must not be truncated");

    // The queue answers with the standing **and** the rows it was derived from. Two calls would be
    // two answers, and the pair that disagrees is the reassuring one: "nothing needs you" over a
    // list of things that do.
    let (st, queue) = http_get(&addr, "/api/queue");
    assert_eq!(st, 200);
    let body = queue.split("\r\n\r\n").nth(1).unwrap_or("");
    let queued: serde_json::Value = serde_json::from_str(body.trim()).expect("the queue is JSON");
    assert!(
        queued.get("waiting").map(|w| w.is_array()).unwrap_or(false),
        "the queue no longer sends its rows under `waiting`: {body}"
    );
    assert!(
        queued
            .get("standing")
            .and_then(|s| s.get("standing"))
            .and_then(|s| s.as_str())
            .is_some(),
        "the queue no longer sends the standing beside the rows: {body}"
    );

    // **`/api/path` is gone, and not moved** (SKEIN-947). It answered "is there a file, folder or
    // link here" for any path on the filesystem skein-server stands on, which in the fleet is the
    // sandbox: the fleet root, `.skein/private/`, `/etc`. Its one caller was a field naming a key
    // on the host, a machine it could not see. Both went.
    //
    // A 404 alone could come from a server that is not answering at all, so the check compares it
    // with a path that never existed: the same status and no answer about the path. A route left in
    // place, or a fallback that swallows it, would answer 200 or answer something else. The
    // settings read beside it proves the same server does answer a real route.
    let (st, gone) = http_get(&addr, "/api/path?p=/tmp");
    let (never_st, _) = http_get(&addr, "/api/never-a-route-skein-947?p=/tmp");
    assert_eq!(
        st, 404,
        "/api/path answers again — it resolves paths on the sandbox's filesystem: {gone}"
    );
    assert_eq!(
        st, never_st,
        "/api/path is answered differently from a path that never existed: {gone}"
    );
    assert!(
        !gone.contains("\"kind\"") && !gone.contains("\"resolved\""),
        "something still says what is at a path: {gone}"
    );
    let (st, _) = http_get(&addr, "/api/settings");
    assert_eq!(
        st, 200,
        "the server beside the 404 is not answering real routes either"
    );

    // The new board, beside the old one. `docs/delivery.md` names treating "ground-up surfaces" and
    // "new topology" as one project as the biggest avoidable risk in the plan, and this route is
    // what keeps them separate — so the test that matters is that BOTH answer.
    let (st, v2) = http_get(&addr, "/v2");
    assert_eq!(st, 200, "the new board is not served");
    assert!(
        v2.contains("/vendor/cockpit.js"),
        "the new board does not load the bundle"
    );
    assert!(v2.contains("</html>"), "the new board is truncated");
    assert!(
        v2.to_ascii_lowercase().contains("cache-control: no-store"),
        "a cached new board outlives the binary its API belongs to"
    );

    // `?t=` lands back on the page it was offered to. Redirecting to `/` would look exactly like
    // the new board silently not existing.
    let (st, exchanged) = http_get(&addr, &format!("/v2?t={API_TOKEN}"));
    assert_eq!(st, 303, "the token was not exchanged for a session");
    assert!(
        exchanged.to_ascii_lowercase().contains("location: /v2"),
        "the session exchange sent the visitor to a different board: {exchanged}"
    );
    assert!(
        exchanged.contains("HttpOnly"),
        "the session cookie is reachable from script"
    );

    // The new cockpit (SKEIN-1587), served the same way: the page, uncached, and a token offered
    // to it exchanged for a session that lands back on it.
    let (st, next) = http_get(&addr, "/next");
    assert_eq!(st, 200, "the new cockpit is not served");
    assert!(
        next.contains("/vendor/cockpit.js") && next.contains("id=\"rail\""),
        "/next is not the new cockpit: {}",
        &next[..next.len().min(400)]
    );
    assert!(
        next.to_ascii_lowercase()
            .contains("cache-control: no-store"),
        "a cached new cockpit outlives the binary its API belongs to"
    );
    // Open to a visitor with no session yet, like `/`: the `?t=` link a person is handed is exactly
    // such a visit, and a 401 there would leave them nowhere to land.
    let (st, _) = http_get_unauthenticated(&addr, "/next");
    assert_eq!(
        st, 200,
        "/next refuses a visitor who has not got a session yet"
    );
    let (st, exchanged) = http_get(&addr, &format!("/next?t={API_TOKEN}"));
    assert_eq!(
        st, 303,
        "the token offered to /next was not exchanged for a session"
    );
    assert!(
        exchanged.to_ascii_lowercase().contains("location: /next"),
        "the session exchange sent the visitor away from /next: {exchanged}"
    );

    // The four vendor URLs are unchanged — the code behind them moved to the generated table, and
    // "unchanged" is the whole claim of that move.
    for (path, ct) in [
        ("/vendor/xterm.js", "application/javascript"),
        ("/vendor/xterm.css", "text/css"),
        ("/vendor/addon-fit.js", "application/javascript"),
        ("/vendor/marked.js", "application/javascript"),
    ] {
        let (st, body) = http_get(&addr, path);
        assert_eq!(st, 200, "{path}");
        assert!(body.contains(ct), "{path} is served as the wrong type");
    }

    // One route for a directory of built files, with no code per file. Reached by the name it has
    // in the table, since there is no bundle yet.
    let (st, body) = http_get(&addr, "/assets/xterm.min.js");
    assert_eq!(st, 200);
    assert!(body.contains("application/javascript"));
    assert!(
        body.to_ascii_lowercase()
            .contains("cache-control: no-store"),
        "an asset whose name carries no hash must not be cached: {}",
        body.lines().take(8).collect::<Vec<_>>().join(" | ")
    );

    // And a path that climbs is a 404 rather than a file. The server never joins a caller's path
    // onto anything; this is the end-to-end proof of that.
    for climbing in [
        "/assets/../Cargo.toml",
        "/assets/a/../../Cargo.toml",
        "/assets/nothing-here.js",
    ] {
        let (st, _) = http_get(&addr, climbing);
        assert!(
            st == 404 || st == 301 || st == 400,
            "{climbing} answered {st}"
        );
    }

    let (st, body) = http_get(&addr, "/api/boxes");
    assert_eq!(st, 200);
    assert!(body.contains("thing-a"));

    // ---- one producer, and the stream opens with a snapshot ----
    // Every client used to build its own interval and run the whole fleet snapshot itself; five
    // tabs were five snapshots a tick. The wire proof is the opening event: a client is *given* the
    // picture rather than computing one, which is only possible when a producer already holds it.
    let (st, body) = http_get_for(&addr, "/api/events", Duration::from_secs(6));
    assert_eq!(st, 200);
    assert!(
        body.contains("event: snapshot"),
        "the stream must open with the picture, not with the next change: {}",
        body.lines().take(12).collect::<Vec<_>>().join(" | ")
    );
    assert!(
        body.contains("\"event\":\"snapshot\""),
        "the event name and the payload's tag must agree, or a client switches on two things: {body}"
    );

    // ---- creating a box is something a surface that is not a terminal can ask for ----
    // Before the route, creation was `?launch=` on the terminal WebSocket, so porting the REST API
    // alone would have lost it. Since short box names (SKEIN-1584) the route admits the box first:
    // `thing-a` belongs to no registered repo, so it is refused there, before any act starts, and
    // the refusal names what to do. That an act's outcome stays readable after its stream closes
    // is `act`'s own tests (`what_it_said_is_all_there_the_moment_it_says_it_ended`).
    let (st, body) = http_post(
        &addr,
        "/api/boxes/thing-a/create",
        "Content-Type: application/json\r\n",
        br#"{"branch":"feat/x"}"#,
    );
    assert_eq!(
        st, 400,
        "a box of no registered repo is refused up front: {body}"
    );
    assert!(
        body.contains("belongs to no registered repo") && body.contains("skein add"),
        "the refusal says why and what to do: {body}"
    );
    let (st, _) = http_get(&addr, "/api/acts/create-thing-a");
    assert_eq!(st, 404, "a refused create starts no act");

    // A second ask while one runs is a conflict, and an act nobody started is a 404.
    let (st, _) = http_get(&addr, "/api/acts/never-started");
    assert_eq!(st, 404);

    let (st, _) = http_get(&addr, "/api/boxes/x..y/diff");
    assert_eq!(st, 400, "path-traversal name must be rejected");

    // Attachments: the route is wired for any content type (not just images) and rejects a bad box
    // name before it can stream a byte into a sandbox. `sbx` is never invoked here.
    let (st, body) = http_post(
        &addr,
        "/api/boxes/x..y/upload",
        "Content-Type: video/mp4\r\nX-Skein-Name: clip.mp4\r\nX-Skein-Drop: b1\r\n",
        b"\0\0not-really-a-video",
    );
    assert_eq!(st, 200);
    assert!(
        body.contains("invalid box name"),
        "upload must guard the name: {body}"
    );

    // The default 2 MB body cap must be off on that route — a screenshot, let alone a video, is
    // bigger. axum rejects an over-cap upload from Content-Length alone, before the handler runs, so
    // announcing 3 MB and sending nothing is enough: with the cap this answers 413 immediately;
    // without it the request is either still waiting for the body or already failed on the *box*.
    // (Announce-only, so the test never races a 3 MB write against an early error response.)
    let mut s = TcpStream::connect(&addr).unwrap();
    s.write_all(
        format!(
            // The token matters here and not only for consistency: without it this answers 401,
            // which satisfies "not 413" and leaves the assertion below passing while testing
            // nothing at all.
            "POST /api/boxes/thing-a/upload HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
             Authorization: Bearer {API_TOKEN}\r\n\
             Content-Type: application/octet-stream\r\nX-Skein-Name: big.bin\r\n\
             Content-Length: {}\r\n\r\n",
            3 * 1024 * 1024
        )
        .as_bytes(),
    )
    .unwrap();
    s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf); // times out when the server is (correctly) awaiting the body
    let reply = String::from_utf8_lossy(&buf).to_ascii_lowercase();
    assert!(
        !reply.contains(" 413 ") && !reply.contains("length limit exceeded"),
        "body cap must be disabled on the upload route: {reply}"
    );
}

/// Regression guard for the "typing lags only when the box is idle" freeze.
///
/// The live-fleet snapshot (`load_views` — subprocess `sbx ls` + a per-box `git` + journal/diff
/// reads, 1-2s for a busy fleet) must run on the blocking pool, never inline on an async worker.
/// Inline (the original `api_events` `.map` / `api_boxes` body) it froze the worker for the whole
/// computation every 2s SSE tick, starving any terminal websocket sharing that worker: mid-stream
/// the output flood hid the gap, but at rest a lone keystroke's echo waited out the stall.
///
/// Proven at the HTTP layer — a terminal WS bridge is just another task on the same runtime, so if a
/// cheap request isn't starved, neither is the socket. Pin the server to ONE async worker thread
/// (`TOKIO_WORKER_THREADS=1`) so the starvation is deterministic (with the default worker-per-core
/// pool an inline block on one worker wouldn't reliably starve a task on another), make every
/// `load_views` sleep ~2s, then race a cheap static asset against an in-flight `/api/boxes`. Inline,
/// the sole worker is blocked and the asset can't be served until the sleep ends (~2s) → fails;
/// offloaded via `spawn_blocking`, the worker stays free and it returns in milliseconds.
#[test]
fn slow_fleet_snapshot_does_not_starve_concurrent_requests() {
    let home = token_home("starve");
    // `serving` and not a connect loop, and here it is load-bearing beyond the port: what this test
    // measures starts the moment it returns, and a connection is answered by the kernel long before
    // the server is serving. Waiting for an actual response means the ~2s that follows is the
    // starvation under test rather than the tail of a start-up.
    let (child, addr) = serving(
        skein_server()
            .env("TOKIO_WORKER_THREADS", "1") // one async worker → starvation is deterministic
            .env("SKEIN_LS_CMD", "sleep 2; echo '[]'") // every load_views() now takes ~2s
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            // The warden too, where nothing listens — see the first spawn above.
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env_remove("SKEIN_REGISTRY")
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    // Put a slow snapshot in-flight on the worker, then time a cheap static asset racing it.
    let slow_addr = addr.clone();
    let slow = std::thread::spawn(move || http_get(&slow_addr, "/api/boxes")); // ~2s
    std::thread::sleep(Duration::from_millis(200)); // let load_views reach its sleep
    let t0 = Instant::now();
    let (st, _) = http_get(&addr, "/vendor/xterm.js");
    let cheap = t0.elapsed();
    assert_eq!(st, 200);
    assert!(
        cheap < Duration::from_millis(1000),
        "a cheap request was blocked for {cheap:?} while the fleet snapshot ran — load_views is \
         blocking the sole async worker instead of the blocking pool (the idle-terminal freeze)"
    );
    let _ = slow.join();
}

/// Saving settings must never clear a setting the screen does not render.
///
/// Every `Config` field has a serde default, so a partial body deserialized straight into one turns
/// each absent field into its default and writes that back. `fleet_sandbox` is not on the settings
/// screen — so saving *anything* cleared it, skein forgot the fleet existed, every box read as
/// legacy and the board emptied. Measured on a live fleet of eight.
#[test]
fn saving_settings_leaves_untouched_fields_alone() {
    let dir = doorway_stopped(Scratch::temp("skein-settings-it"));
    std::fs::write(
        dir.join("config.json"),
        r#"{"fleet_sandbox":"skein-fleet","fleet_memory":"26g","git_name":"Example Person"}"#,
    )
    .unwrap();
    std::fs::write(dir.join("api-token"), API_TOKEN).unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", dir.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&dir))
            // The warden too, where nothing listens — see the first spawn above.
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    // Exactly what the settings screen sends: the fields it renders, and no others.
    let (st, _) = http_post(
        &addr,
        "/api/settings",
        "Content-Type: application/json\r\n",
        br#"{"fleet_memory":"32g"}"#,
    );
    assert_eq!(st, 200);

    let (_, body) = http_get(&addr, "/api/settings");
    let saved: serde_json::Value =
        serde_json::from_str(body.split("\r\n\r\n").nth(1).unwrap_or("{}"))
            .expect("settings are JSON");
    assert_eq!(
        saved["fleet_memory"], "32g",
        "the field sent must be applied"
    );
    assert_eq!(
        saved["fleet_sandbox"], "skein-fleet",
        "a field the screen never renders must survive a save — clearing this one unmakes the fleet"
    );
    assert_eq!(
        saved["git_name"], "Example Person",
        "and so must every other one"
    );
}

/// The repo list must name the GitHub repository the host will mint a token for — including for a
/// repo whose `source` is not a URL, where the answer is on the MIRROR and the browser has no way
/// to look. Parsing `source` in the page instead left such a repo reading "not a GitHub remote"
/// while its boxes needed a token to push at all.
///
/// `source` is a URL for every repo registered now, but a `repos.json` written before that still
/// carries a path — seen live on 2026-08-30, where a repo's `source` was a dead local path while
/// its mirror fetched from GitHub perfectly well. The mirror is the answer in that case.
#[test]
fn the_repo_list_names_the_repository_the_host_will_mint_for() {
    let dir = doorway_stopped(Scratch::temp("skein-repos-it"));
    std::fs::write(dir.join("api-token"), API_TOKEN).unwrap();

    // `source` is a path, and only the MIRROR knows it is a GitHub repo.
    let adopted = dir.join("code/adopted");
    let plain = dir.join("code/plain");
    for (id, origin) in [
        ("adopted", "git@github.com:acme/adopted.git"),
        ("plain", ""),
    ] {
        let mirror = dir.join("repos").join(id).join("mirror");
        std::fs::create_dir_all(&mirror).unwrap();
        let git = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(&mirror)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap()
        };
        git(&["init", "-q", "--bare"]);
        if !origin.is_empty() {
            git(&["remote", "add", "origin", origin]);
        }
    }
    // **Each repo names a store of its own, under this test's scratch.** All three carried
    // `"store": ""` until SKEIN-551: the server scaffolds every store `registry::all_stores`
    // yields, an empty one resolved against the server's own working directory — which is this
    // crate's root, since nothing below sets `current_dir` — and this single test put
    // `settings.json`, `skein/` and fourteen empty directories at the checkout root on every run.
    // `kit::ensure_store` refuses a path like that now, so the fixture is no longer load-bearing
    // for the defect; it is realistic instead, which is what a repo record looks like in the field.
    let store_of = |id: &str| {
        dir.join("repos")
            .join(id)
            .join("store/.claude")
            .to_string_lossy()
            .into_owned()
    };
    std::fs::write(
        dir.join("repos.json"),
        serde_json::json!([
            { "id": "adopted", "source": adopted.to_string_lossy(), "store": store_of("adopted") },
            { "id": "plain", "source": plain.to_string_lossy(), "store": store_of("plain") },
            { "id": "cloned", "source": "https://github.com/acme/cloned.git", "store": store_of("cloned") },
        ])
        .to_string(),
    )
    .unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", dir.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&dir))
            // The warden too, where nothing listens — see the first spawn above.
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let (_, body) = http_get(&addr, "/api/repos");
    let repos: Vec<serde_json::Value> =
        serde_json::from_str(body.split("\r\n\r\n").nth(1).unwrap_or("[]"))
            .expect("repos are JSON");
    let slug_of = |id: &str| -> String {
        repos
            .iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("{id} is in the list"))["slug"]
            .as_str()
            .unwrap_or("")
            .to_string()
    };
    assert_eq!(
        slug_of("adopted"),
        "acme/adopted",
        "the mirror's origin is what names it"
    );
    assert_eq!(
        slug_of("cloned"),
        "acme/cloned",
        "and a URL-added repo is named by the URL"
    );
    assert_eq!(
        slug_of("plain"),
        "",
        "a repo with no remote anywhere has nothing to name — and no token field to offer"
    );
}

/// **Forgetting a write token answers once the boxes' copies are taken back, and says what could
/// not be** (SKEIN-1278).
///
/// The route used to answer 204 at once and run the withdrawal behind the reply, throwing away
/// everything it said — so "Forget" read as done while a box could still hold the token, and
/// nobody was told. Here one box's token directory is a symbolic link, which `refresh_tokens`
/// refuses to write through or empty and says so; that sentence has to be in the reply, under the
/// box's name.
///
/// What makes this fail: putting the withdrawal back behind the reply (`tokio::spawn_blocking`
/// without waiting) — the reply is then a bare 204 with no `problems` — or dropping the box name
/// from `refresh_every_box`'s lines.
#[test]
fn forgetting_a_write_token_answers_with_what_the_boxes_could_not_give_back() {
    let home = token_home("forget-token");
    let places = home.to_path_buf().join("places");
    std::fs::create_dir_all(&places).unwrap();
    std::fs::write(
        places.join("thing-held.json"),
        r#"{"sandbox":"skein-fleet","ns_pid":1,"home":"/boxes/thing-held/home","tree":"/boxes/thing-held/tree","sock":"/boxes/thing-held/session.sock"}"#,
    )
    .unwrap();
    let state = home.to_path_buf().join("boxes/thing-held");
    std::fs::create_dir_all(&state).unwrap();
    let elsewhere = home.to_path_buf().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, state.join("git-tokens")).unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env_remove("SKEIN_SHARED")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let raw = format!(
        "DELETE /api/fleet/git-credentials/acme-thing HTTP/1.1\r\nHost: {addr}\r\n\
         Authorization: Bearer {API_TOKEN}\r\nConnection: close\r\n\r\n"
    );
    let (st, body) = send(&addr, "DELETE a write token", raw.as_bytes());
    assert_eq!(st, 200, "the reply carries what the boxes said: {body}");
    let said: serde_json::Value =
        serde_json::from_str(body.split("\r\n\r\n").nth(1).unwrap_or("")).expect("JSON");
    let problems: Vec<&str> = said["problems"]
        .as_array()
        .expect("a list of problems")
        .iter()
        .filter_map(|p| p.as_str())
        .collect();
    assert!(
        problems
            .iter()
            .any(|p| p.starts_with("thing-held: ") && p.contains("symbolic link")),
        "the box that could not be given back to is named, with why: {problems:?}"
    );
    assert!(
        std::fs::read_dir(&elsewhere).unwrap().next().is_none(),
        "and nothing was written through the link"
    );
}

/// A box `thing-held` of repo `thing` in a fresh home, as the board lists it: placed, with a state
/// directory. Answers the home and the box's token directory, which is made and left empty.
fn a_box_of_thing(tag: &str, archived: bool) -> (Scratch, PathBuf) {
    let home = token_home(tag);
    let places = home.to_path_buf().join("places");
    std::fs::create_dir_all(&places).unwrap();
    std::fs::write(
        places.join("thing-held.json"),
        r#"{"sandbox":"skein-fleet","ns_pid":1,"home":"/boxes/thing-held/home","tree":"/boxes/thing-held/tree","sock":"/boxes/thing-held/session.sock"}"#,
    )
    .unwrap();
    std::fs::write(
        home.join("repos.json"),
        serde_json::json!([{
            "id": "thing",
            "source": "https://github.com/acme/thing.git",
            "store": home.join("repos/thing/store/.claude").to_string_lossy(),
            "archived": archived,
        }])
        .to_string(),
    )
    .unwrap();
    let tokens = home.to_path_buf().join("boxes/thing-held/git-tokens");
    std::fs::create_dir_all(&tokens).unwrap();
    (home, tokens)
}

/// What a token pass can leave in a box: a write token for its own repository and for a granted
/// one, a read token, and a reason. None of the values is a token.
fn place_fake_tokens(tokens: &Path) {
    std::fs::create_dir_all(tokens.join("read")).unwrap();
    std::fs::create_dir_all(tokens.join("why")).unwrap();
    for file in ["acme%2Fthing", "b%2Ftwo", "read/_any", "why/c%2Fthree"] {
        std::fs::write(tokens.join(file), "skein-test-not-a-token\n").unwrap();
    }
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("the token directory")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A server on `home` that can reach neither a fleet, a warden nor GitHub.
fn serving_alone(home: &Scratch) -> (Child, String) {
    serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_GITHUB_API", "http://127.0.0.1:1")
            .env_remove("SKEIN_SHARED")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    )
}

/// **Archiving a repo empties its boxes' token directories before the route answers**
/// (SKEIN-1667): the tokens already placed do not stay on disk until they expire.
///
/// The server's token pass also runs once as it starts, and would take these files as an ordinary
/// prune (the repo has no identity). So the files are placed only after that pass has finished
/// with this box, which is known by the last thing a pass does: it removes a read token nobody
/// wants. From then nothing but the archive touches the directory for twenty minutes.
///
/// What makes this fail: `repos::archive_repo` not refreshing its boxes' tokens, or
/// `gitgate::refresh_tokens` not withdrawing for a box whose repo is archived.
#[test]
fn archiving_a_repo_takes_the_tokens_out_of_its_boxes_before_it_answers() {
    let (home, tokens) = a_box_of_thing("archive-tokens", false);
    std::fs::create_dir_all(tokens.join("read")).unwrap();
    let started = tokens.join("read/pass-not-finished");
    std::fs::write(&started, "skein-test-not-a-token\n").unwrap();

    let (child, addr) = serving_alone(&home);
    let _kid = Kid(child);
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while started.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the server's first token pass never reached thing-held"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    place_fake_tokens(&tokens);
    assert_eq!(names_in(&tokens).len(), 4);

    let (st, body) = http_post(
        &addr,
        "/api/repos/thing/archive",
        "Content-Type: application/json\r\n",
        br#"{"archived":true}"#,
    );
    assert_eq!(st, 200, "{body}");
    let said: serde_json::Value =
        serde_json::from_str(body.split("\r\n\r\n").nth(1).unwrap_or("")).expect("JSON");
    assert_eq!(said["repo"]["archived"], true, "{said}");
    assert_eq!(
        names_in(&tokens),
        Vec::<String>::new(),
        "the archive answered with its box still holding a token"
    );
    assert!(
        !said["warnings"].to_string().contains("GitHub token"),
        "nothing was left to warn about: {said}"
    );
}

/// **The server's token pass takes the tokens out of an archived repo's boxes** (SKEIN-1667), so a
/// server that stopped between writing the archive and withdrawing heals: here the repo is already
/// archived when the server starts and its box still holds what was placed.
///
/// Forgetting a write token runs the same pass (`refresh_every_box`) and waits for it, which is
/// what makes this readable without waiting on a timer. Emptied, and not pruned file by file: an
/// ordinary pass leaves `read/` and `why/` standing.
///
/// What makes this fail: `refresh_every_box` skipping an archived repo's boxes, as it did
/// (SKEIN-1657), or `gitgate::refresh_tokens` not withdrawing for one.
#[test]
fn the_token_pass_empties_the_boxes_of_a_repo_that_is_already_archived() {
    let (home, tokens) = a_box_of_thing("archived-pass", true);
    place_fake_tokens(&tokens);

    let (child, addr) = serving_alone(&home);
    let _kid = Kid(child);
    let raw = format!(
        "DELETE /api/fleet/git-credentials/acme-thing HTTP/1.1\r\nHost: {addr}\r\n\
         Authorization: Bearer {API_TOKEN}\r\nConnection: close\r\n\r\n"
    );
    let (st, body) = send(&addr, "DELETE a write token", raw.as_bytes());
    assert_eq!(st, 200, "{body}");
    assert_eq!(
        names_in(&tokens),
        Vec::<String>::new(),
        "an archived repo's box still holds what was placed before the archive"
    );
}

/// A GitHub for [`a_tokens_expiry_is_served_as_github_said_it_and_an_sso_refusal_names_githubs_address`]:
/// `/user` accepts the token and dates its expiry, `/repos/acme/api` refuses it for single
/// sign-on and names where to authorise it, and anything else is not found. Never the real one.
fn dating_and_refusing_github(expires: &'static str, sso: &'static str) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).into_owned();
            let url = head.split_whitespace().nth(1).unwrap_or("");
            let (status, extra, body) = match url.split('?').next().unwrap_or("") {
                "/user" => (
                    200,
                    format!("github-authentication-token-expiration: {expires}\r\n"),
                    r#"{"login":"someone"}"#,
                ),
                "/repos/acme/api" => (
                    403,
                    format!("X-GitHub-SSO: required; url={sso}\r\n"),
                    r#"{"message":"Resource protected by organization SAML enforcement. You must grant your Personal Access token access to this organization."}"#,
                ),
                _ => (404, String::new(), r#"{"message":"Not Found"}"#),
            };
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
    format!("http://127.0.0.1:{port}")
}

/// **A token's expiry is served as GitHub said it with when skein asked, and a tick GitHub refuses
/// for single sign-on answers with GitHub's address beside the reason** (SKEIN-1669).
///
/// The server asks at boot (its twenty-minute tick fires at once), so the date appears in
/// `GET /api/fleet/git-grants` without anything being pressed. No token is in either answer.
///
/// What makes this fail: the tick not calling `gitgate::recheck_expiry` (the date never appears
/// and the wait runs out); the refusal dropping the header (`x-skein-sso-url` is not in the
/// reply).
#[test]
fn a_tokens_expiry_is_served_as_github_said_it_and_an_sso_refusal_names_githubs_address() {
    use std::os::unix::fs::PermissionsExt;
    const EXPIRES: &str = "2027-01-05 09:00:00 UTC";
    const SSO: &str = "https://github.com/orgs/acme/sso?authorization_request=skein-test-request";
    let home = token_home("token-expiry");
    std::fs::write(
        home.join("identities.json"),
        br#"{"identities":[{"id":"me","name":"Personal","credentials":[
            {"id":"work","label":"work","repos":["a/one"],"kind":"fine_grained"}]}]}"#,
    )
    .unwrap();
    let pats = home.join("github-pats");
    std::fs::create_dir_all(&pats).unwrap();
    let token = pats.join("work");
    std::fs::write(&token, "skein-test-work-token").unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_GITHUB_API", dating_and_refusing_github(EXPIRES, SSO))
            .env_remove("SKEIN_SHARED")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let credential = |id: &str| -> (serde_json::Value, String) {
        let (st, raw) = http_get(&addr, "/api/fleet/git-grants");
        assert_eq!(st, 200, "{raw}");
        let body = raw.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        let all: serde_json::Value = serde_json::from_str(&body).expect("JSON");
        let found = all["credentials"]
            .as_array()
            .and_then(|list| list.iter().find(|c| c["id"] == id))
            .cloned()
            .unwrap_or_default();
        (found, body)
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let (work, body) = loop {
        let (work, body) = credential("work");
        if work["expires"] == EXPIRES || Instant::now() > deadline {
            break (work, body);
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(work["expires"], EXPIRES, "the date GitHub gave: {work}");
    assert!(
        chrono::DateTime::parse_from_rfc3339(work["expiry_asked"].as_str().unwrap_or("")).is_ok(),
        "and when skein asked: {work}"
    );
    assert!(
        !body.contains("skein-test-work-token"),
        "a token was served"
    );

    let tick = br#"{"id":"work","label":"work","repos":["a/one","acme/api"]}"#;
    let (st, raw) = http_post(
        &addr,
        "/api/fleet/git-credentials",
        "Content-Type: application/json\r\n",
        tick,
    );
    assert_eq!(st, 400, "{raw}");
    let (head, said) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    assert!(
        said.starts_with("acme/api was not ticked: ") && said.contains("SAML enforcement"),
        "{said}"
    );
    assert!(
        head.lines()
            .any(|l| l.eq_ignore_ascii_case(&format!("x-skein-sso-url: {SSO}"))),
        "the address GitHub gave is beside the reason: {head}"
    );
    assert!(!raw.contains("skein-test-work-token"), "a token was served");
    assert_eq!(
        credential("work").0["repos"],
        serde_json::json!(["a/one"]),
        "and the tick was not saved"
    );
}

/// **An address for single sign-on is served only when it is a page on github.com** (SKEIN-1669).
/// skein stores no other kind, but `identities.json` is the owner's file to edit and the page
/// draws this field as a link, so the route holds what it serves to the rule again. The one that
/// is on github.com is served as it is, with when GitHub gave it.
///
/// What makes this fail: the route serving `sso_url` as stored (the edited one is served).
#[test]
fn an_sso_address_that_is_not_on_github_is_not_served() {
    let home = token_home("sso-address");
    std::fs::write(
        home.join("identities.json"),
        br#"{"identities":[{"id":"me","name":"Personal","credentials":[
            {"id":"real","label":"real","repos":["a/one"],"kind":"fine_grained",
             "turned_down":"GitHub rejected it for a/one (403: Resource protected by organization SAML enforcement.)",
             "sso_url":"https://github.com/orgs/a/sso?authorization_request=skein-test-request","sso_asked":"2026-12-01T00:00:00Z"},
            {"id":"edited","label":"edited","repos":["a/two"],"kind":"fine_grained",
             "turned_down":"GitHub rejected it for a/two (403: Resource protected by organization SAML enforcement.)",
             "sso_url":"https://github.com.example.net/orgs/a/sso","sso_asked":"2026-12-01T00:00:00Z"}]}]}"#,
    )
    .unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_GITHUB_API", "http://127.0.0.1:1")
            .env_remove("SKEIN_SHARED")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let (st, raw) = http_get(&addr, "/api/fleet/git-grants");
    assert_eq!(st, 200, "{raw}");
    let all: serde_json::Value =
        serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap_or("")).expect("JSON");
    let served: Vec<(&str, &str, &str)> = all["credentials"]
        .as_array()
        .expect("credentials")
        .iter()
        .map(|c| {
            (
                c["id"].as_str().unwrap_or(""),
                c["sso_url"].as_str().unwrap_or("?"),
                c["sso_asked"].as_str().unwrap_or("?"),
            )
        })
        .collect();
    assert_eq!(
        served,
        vec![
            (
                "real",
                "https://github.com/orgs/a/sso?authorization_request=skein-test-request",
                "2026-12-01T00:00:00Z"
            ),
            ("edited", "", "2026-12-01T00:00:00Z"),
        ]
    );
}

/// A GitHub that lets any token push to `acme/api` and has nothing else. Never the real one.
fn accepting_github() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).into_owned();
            let url = head.split_whitespace().nth(1).unwrap_or("");
            let (status, body) = match url.split('?').next().unwrap_or("") {
                "/repos/acme/api" => (200, r#"{"permissions":{"push":true}}"#),
                _ => (404, r#"{"message":"Not Found"}"#),
            };
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    format!("http://127.0.0.1:{port}")
}

/// **A token GitHub turned down for single sign-on, and authorised on GitHub since, is served
/// cleared after the server's own tick, with nothing pressed** (SKEIN-1688).
///
/// What makes this fail: the tick not calling `gitgate::recheck_turned_down` (the wait runs out
/// with the refusal and its address still served).
#[test]
fn a_refused_token_authorised_on_github_is_served_cleared_after_the_tick() {
    use std::os::unix::fs::PermissionsExt;
    let home = token_home("refused-again");
    std::fs::write(
        home.join("identities.json"),
        br#"{"identities":[{"id":"me","name":"Personal","credentials":[
            {"id":"work","label":"work","repos":["acme/api"],"kind":"fine_grained",
             "turned_down":"GitHub rejected it for acme/api (403: Resource protected by organization SAML enforcement.)",
             "sso_url":"https://github.com/orgs/acme/sso?authorization_request=skein-test-request","sso_asked":"2026-12-01T00:00:00Z"}]}]}"#,
    )
    .unwrap();
    let pats = home.join("github-pats");
    std::fs::create_dir_all(&pats).unwrap();
    let token = pats.join("work");
    std::fs::write(&token, "skein-test-work-token").unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_GITHUB_API", accepting_github())
            .env_remove("SKEIN_SHARED")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let work = || -> (serde_json::Value, String) {
        let (st, raw) = http_get(&addr, "/api/fleet/git-grants");
        assert_eq!(st, 200, "{raw}");
        let body = raw.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        let all: serde_json::Value = serde_json::from_str(&body).expect("JSON");
        let found = all["credentials"]
            .as_array()
            .and_then(|list| list.iter().find(|c| c["id"] == "work"))
            .cloned()
            .unwrap_or_default();
        (found, body)
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    let (served, body) = loop {
        let (served, body) = work();
        if served["turned_down"] == "" || Instant::now() > deadline {
            break (served, body);
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(
        (
            &served["turned_down"],
            &served["sso_url"],
            &served["sso_asked"]
        ),
        (
            &serde_json::json!(""),
            &serde_json::json!(""),
            &serde_json::json!("")
        ),
        "{served}"
    );
    assert_eq!(served["repos"], serde_json::json!(["acme/api"]));
    assert!(
        !body.contains("skein-test-work-token"),
        "a token was served"
    );
}

/// A GitHub for the two tests below: `/repos/acme/api` refuses every token for single sign-on and
/// names an address on github.com, `/repos/acme/web` refuses it the same way and names one that is
/// not, `/user` accepts it, and anything else is not found. Never the real one.
fn sso_refusing_github(on_github: &'static str, elsewhere: &'static str) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        const SAML: &str = r#"{"message":"Resource protected by organization SAML enforcement. You must grant your Personal Access token access to this organization."}"#;
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).into_owned();
            let url = head.split_whitespace().nth(1).unwrap_or("");
            let sso = |at: &str| format!("X-GitHub-SSO: required; url={at}\r\n");
            let (status, extra, body) = match url.split('?').next().unwrap_or("") {
                "/user" => (200, String::new(), r#"{"login":"someone"}"#),
                "/repos/acme/api" => (403, sso(on_github), SAML),
                "/repos/acme/web" => (403, sso(elsewhere), SAML),
                _ => (404, String::new(), r#"{"message":"Not Found"}"#),
            };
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
    format!("http://127.0.0.1:{port}")
}

const SSO_ON_GITHUB: &str =
    "https://github.com/orgs/acme/sso?authorization_request=skein-test-request";
const SSO_ELSEWHERE: &str = "https://github.com.example.net/orgs/acme/sso?authorization_request=x";

/// A server with one stored token, `work`, for `a/one`, asking [`sso_refusing_github`].
fn serving_with_a_token_github_refuses_for_sso(tag: &str) -> (Kid, String, Scratch) {
    use std::os::unix::fs::PermissionsExt;
    let home = token_home(tag);
    std::fs::write(
        home.join("identities.json"),
        br#"{"identities":[{"id":"me","name":"Personal","credentials":[
            {"id":"work","label":"work","repos":["a/one"],"kind":"fine_grained"}]}]}"#,
    )
    .unwrap();
    let pats = home.join("github-pats");
    std::fs::create_dir_all(&pats).unwrap();
    let token = pats.join("work");
    std::fs::write(&token, "skein-test-work-token").unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env(
                "SKEIN_GITHUB_API",
                sso_refusing_github(SSO_ON_GITHUB, SSO_ELSEWHERE),
            )
            .env_remove("SKEIN_SHARED")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    (Kid(child), addr, home)
}

/// POST `body` to `path` and expect a refusal: its text, and the `x-skein-sso-url` it carried, or
/// "" when it carried none.
fn refused_with_sso(addr: &str, path: &str, body: &[u8]) -> (String, String) {
    let (st, raw) = http_post(addr, path, "Content-Type: application/json\r\n", body);
    assert_eq!(st, 400, "{raw}");
    assert!(
        !raw.contains("skein-test-alone") && !raw.contains("skein-test-work-token"),
        "a token was served: {raw}"
    );
    let (head, said) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let sso = head
        .lines()
        .find_map(|l| {
            let (name, value) = l.split_once(':')?;
            name.eq_ignore_ascii_case("x-skein-sso-url")
                .then(|| value.trim().to_string())
        })
        .unwrap_or_default();
    (said.to_string(), sso)
}

/// **Storing a token for one repository alone (`POST /api/fleet/repo-token`), refused by GitHub
/// for single sign-on, answers with GitHub's address beside the reason, as
/// `POST /api/fleet/git-credentials` does** (SKEIN-1700), and only when the address is on
/// github.com.
///
/// What makes this fail: the route answering the refusal as text alone (no header on the first);
/// an address off github.com let through both checks, `github::sso_url_in_headers`'s and
/// `gitgate::sso_url_to_show`'s (a header on the second).
#[test]
fn a_token_stored_alone_and_refused_for_sso_names_githubs_address() {
    let (_kid, addr, _home) = serving_with_a_token_github_refuses_for_sso("sso-alone");
    let (said, sso) = refused_with_sso(
        &addr,
        "/api/fleet/repo-token",
        br#"{"repo":"acme/api","token":"skein-test-alone"}"#,
    );
    assert!(
        said.starts_with("This token was not saved: ") && said.contains("SAML enforcement"),
        "{said}"
    );
    assert_eq!(sso, SSO_ON_GITHUB, "the address GitHub gave: {said}");

    let (said, sso) = refused_with_sso(
        &addr,
        "/api/fleet/repo-token",
        br#"{"repo":"acme/web","token":"skein-test-alone"}"#,
    );
    assert!(said.contains("SAML enforcement"), "{said}");
    assert_eq!(sso, "", "an address off github.com was served");
}

/// **Joining another repo's token (`POST /api/fleet/repo-share`), refused by GitHub for single
/// sign-on, answers with GitHub's address beside the reason, as `POST /api/fleet/git-credentials`
/// does** (SKEIN-1700), and only when the address is on github.com. The reason is GitHub's own
/// words, naming the token by the repos that use it.
///
/// What makes this fail: the route answering the refusal as text alone, or `shareable_token`
/// asking GitHub in a way that drops the address (no header on the first); an address off
/// github.com let through both checks (a header on the second).
#[test]
fn joining_a_token_refused_for_sso_names_githubs_address() {
    let (_kid, addr, _home) = serving_with_a_token_github_refuses_for_sso("sso-share");
    let (said, sso) = refused_with_sso(
        &addr,
        "/api/fleet/repo-share",
        br#"{"repo":"acme/api","share":"work"}"#,
    );
    assert!(
        said.starts_with(
            "the token a/one uses cannot push to acme/api: GitHub rejected it for acme/api"
        ) && said.contains("SAML enforcement"),
        "{said}"
    );
    assert_eq!(sso, SSO_ON_GITHUB, "the address GitHub gave: {said}");

    let (said, sso) = refused_with_sso(
        &addr,
        "/api/fleet/repo-share",
        br#"{"repo":"acme/web","share":"work"}"#,
    );
    assert!(said.contains("SAML enforcement"), "{said}");
    assert_eq!(sso, "", "an address off github.com was served");
}

/// A GitHub that is App 123, `skein-test-app`, and knows its private key `right`: `GET /app` is
/// answered only for a JWT whose signature is the one `right` gives its claim, which is GitHub's
/// own check made the other way round (RS256 signs deterministically). Anything else is GitHub's
/// 401. Never the real one.
fn github_knowing_the_app_key(right: PathBuf) -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).into_owned();
            let url = head.split_whitespace().nth(1).unwrap_or("").to_string();
            let jwt = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("authorization")
                        .then(|| v.trim().trim_start_matches("Bearer ").to_string())
                })
                .unwrap_or_default();
            let signed = jwt.rsplit_once('.').is_some_and(|(claim, sig)| {
                let mut openssl = Command::new("openssl")
                    .args(["dgst", "-sha256", "-binary", "-sign"])
                    .arg(&right)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                openssl
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(claim.as_bytes())
                    .unwrap();
                let out = openssl.wait_with_output().unwrap();
                skein::gitgate::b64url(&out.stdout) == sig
            });
            let (status, body) = match (url.as_str(), signed) {
                ("/app", true) => (
                    200,
                    r#"{"id":123,"slug":"skein-test-app","name":"skein test app","owner":{"login":"acme"}}"#,
                ),
                ("/app", false) => (
                    401,
                    r#"{"message":"A JSON web token could not be decoded"}"#,
                ),
                _ => (404, r#"{"message":"Not Found"}"#),
            };
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    format!("http://127.0.0.1:{port}")
}

/// **`POST /api/fleet/github-app` refuses a key that is not the App's in words and keeps nothing,
/// keeps the right one under the identity named, and the App's install link is served beside its
/// id; the key is in no answer** (SKEIN-1683).
///
/// Through the real server, so the route is wired where the page sends it. What makes this fail:
/// the route missing from the router (404 for both); the key kept before GitHub accepts it
/// (`github-app.pem` exists after the refusal); a refusal or an answer carrying the key; the slug
/// not kept, or `git-grants` not serving `app_install_url`; the identity sent not given the App.
#[test]
fn the_app_is_set_up_through_its_route_only_when_github_accepts_the_key() {
    let home = token_home("app-setup");
    std::fs::write(
        home.join("identities.json"),
        br#"{"identities":[{"id":"me","name":"Personal","credentials":[]}]}"#,
    )
    .unwrap();
    let keys = Scratch::temp("skein-it-app-keys");
    let key = |name: &str| -> (PathBuf, String) {
        let path = keys.join(name);
        let made = Command::new("openssl")
            .args(["genrsa", "-out"])
            .arg(&path)
            .arg("2048")
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let pem = std::fs::read_to_string(&path).unwrap();
        (path, pem)
    };
    let (right, right_pem) = key("right.pem");
    let (_, wrong_pem) = key("wrong.pem");
    let inside = |pem: &str| pem.lines().nth(3).unwrap().to_string();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_GITHUB_API", github_knowing_the_app_key(right))
            .env_remove("SKEIN_SHARED")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let send = |pem: &str| {
        http_post(
            &addr,
            "/api/fleet/github-app",
            "Content-Type: application/json\r\n",
            serde_json::json!({ "app_id": "123", "key": pem, "identity": "me" })
                .to_string()
                .as_bytes(),
        )
    };

    let (st, raw) = send(&wrong_pem);
    assert_eq!(st, 400, "{raw}");
    assert!(
        raw.contains("GitHub did not accept App ID 123 with this private key"),
        "{raw}"
    );
    assert!(
        !raw.contains(&inside(&wrong_pem)),
        "the refusal quotes the key"
    );
    assert!(
        !home.join("github-app.pem").exists(),
        "a refused key was kept"
    );

    let (st, raw) = send(&right_pem);
    assert_eq!(st, 200, "{raw}");
    assert!(
        !raw.contains(&inside(&right_pem)),
        "the answer carries the key"
    );
    let body = raw.split("\r\n\r\n").nth(1).unwrap_or("");
    let made: serde_json::Value = serde_json::from_str(body).expect("JSON");
    assert_eq!(
        made["install_url"],
        "https://github.com/apps/skein-test-app/installations/new"
    );
    assert!(home.join("github-app.pem").exists());

    let (st, raw) = http_get(&addr, "/api/fleet/git-grants");
    assert_eq!(st, 200, "{raw}");
    assert!(
        !raw.contains(&inside(&right_pem)),
        "git-grants carries the key"
    );
    let grants: serde_json::Value =
        serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap_or("")).expect("JSON");
    assert_eq!(
        (&grants["app_id"], &grants["app_install_url"]),
        (
            &serde_json::json!("123"),
            &serde_json::json!("https://github.com/apps/skein-test-app/installations/new")
        )
    );
    assert_eq!(
        grants["identities"][0]["credentials"][0]["id"], "app",
        "the identity named was not given the App: {grants}"
    );
}

//! The HTTP surface as a person's browser meets it: the UI and vendored assets served, routes
//! guarded, a slow fleet not starving other requests, settings saved field by field, and the
//! repo list naming the repository the host will mint for.

use super::movestream::{json_of, why_of};
use super::*;

#[test]
fn server_serves_ui_vendor_and_guards_routes() {
    // A placement, because that is what makes a box a box. `fleet_sandbox` defaults to
    // `skein-fleet`, so this host is in the fleet model — where the placement records are the
    // register and a registry entry alone is a box skein never placed. The board does not ask
    // `sbx ls`.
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
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            // **And the warden, at an address where nothing listens.** This is a real
            // `skein-server`, so it asks one at boot — and it inherits `$SKEIN_TEST` from
            // cargo's `[env]` table, so `warden_client` refuses it the default rather than
            // letting it ask whatever warden the machine running the suite can reach
            // (SKEIN-762). Port 1 on loopback is refused by the kernel, which is also the
            // answer `the_server_says_at_boot_when_no_warden_is_answering` is about.
            .env("SKEIN_WARDEN", "127.0.0.1:1")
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

    // The cockpit (SKEIN-1587) is what `/` serves, and the two pages it was served beside are gone
    // (SKEIN-1734): `/v2` and `/next` answer like a path that never existed. No redirect, by the
    // owner's word (2026-12-11): nothing needs a bookmark to them kept.
    let (st, page) = http_get(&addr, "/");
    assert_eq!(st, 200, "the cockpit is not served");
    assert!(
        page.contains("/vendor/cockpit.js") && page.contains("id=\"rail\""),
        "/ is not the cockpit built from src/web/next: {}",
        &page[..page.len().min(400)]
    );
    // Open to a visitor with no session yet: the `?t=` link a person is handed is exactly such a
    // visit, and a 401 there would leave them nowhere to land.
    let (st, _) = http_get_unauthenticated(&addr, "/");
    assert_eq!(st, 200, "/ refuses a visitor who has not got a session yet");
    let (st, exchanged) = http_get(&addr, &format!("/?t={API_TOKEN}"));
    assert_eq!(
        st, 303,
        "the token offered to / was not exchanged for a session"
    );
    assert!(
        exchanged.to_ascii_lowercase().contains("location: /#k="),
        "the session exchange sent the visitor somewhere other than /: {exchanged}"
    );
    assert!(
        exchanged.contains("HttpOnly"),
        "the session cookie is reachable from script"
    );
    let (never_st, _) = http_get(&addr, "/never-a-page-skein-1734");
    assert_eq!(never_st, 404, "an unknown page is not a 404 here");
    for gone in ["/v2", "/next"] {
        let (st, body) = http_get(&addr, gone);
        assert_eq!(
            st,
            never_st,
            "{gone} is answered differently from a page that never existed: {}",
            &body[..body.len().min(400)]
        );
    }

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
    // One producer for every client, not a snapshot per tab. The wire proof is the opening event: a client is *given* the
    // picture rather than computing one, which is only possible when a producer already holds it.
    let (st, body) = http_get_until(&addr, "/api/events", "queue", Duration::from_secs(30));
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
    // And the Inbox after it, as `/api/queue` answers it, so the page asks neither route (SKEIN-1523).
    // After, because it holds a health report and the board does not wait for one (SKEIN-2070).
    assert!(
        body.contains("event: queue") && body.contains("\"waiting\":["),
        "the stream must carry the Inbox, not only say the board moved: {}",
        body.lines().take(12).collect::<Vec<_>>().join(" | ")
    );

    // ---- creating a box is something a surface that is not a terminal can ask for ----
    // Before the route, creation was `?launch=` on the terminal WebSocket, so porting the REST API
    // alone would have lost it. Since short box names (SKEIN-1584) the route admits the box first:
    // `thing` is no registered repo, so `thing-a` is refused there, before any act starts, and
    // the refusal names what to do. That an act's outcome stays readable after its stream closes
    // is `act`'s own tests (`what_it_said_is_all_there_the_moment_it_says_it_ended`).
    let (st, body) = http_post(
        &addr,
        "/api/boxes/thing-a/create",
        "Content-Type: application/json\r\n",
        br#"{"repo":"thing","branch":"feat/x"}"#,
    );
    assert_eq!(
        st, 400,
        "a box of no registered repo is refused up front: {body}"
    );
    assert!(
        body.contains("no registered repo") && body.contains("the rail lists"),
        "the refusal says why and what to do: {body}"
    );
    let (st, _) = http_get(&addr, "/api/acts/create-thing-a");
    assert_eq!(st, 404, "a refused create starts no act");

    // A second ask while one runs is a conflict, and an act nobody started is a 404.
    let (st, _) = http_get(&addr, "/api/acts/never-started");
    assert_eq!(st, 404);

    let (st, body) = http_get(&addr, "/api/boxes/x..y/settings");
    assert_eq!(st, 400, "path-traversal name must be rejected");
    // The whole sentence, not "invalid box name": the cockpit's routes answered that and nothing
    // else while the CLI said what a name may hold and where the names are (SKEIN-752).
    assert!(
        why_of(&body).ends_with(
            "invalid box name \"x..y\": a box name is at most 128 letters, digits, `.`, `_` and \
             `-`, and may not begin with `-` or `.` or hold `..`. The rail lists the boxes there are"
        ),
        "a refused name says what a name may hold and where the boxes are listed: {body}"
    );
    // The same for a repo the cockpit has no record of, and a runtime it cannot log in to — each
    // refusal names the list that holds the right answer.
    for route in [
        "/api/repos/no-such-repo/kinds",
        "/api/repos/no-such-repo/memory",
    ] {
        let (st, body) = http_get(&addr, route);
        assert_eq!(st, 404, "{route}: {body}");
        assert!(
            why_of(&body).ends_with(
                "no repo with id \"no-such-repo\": the rail lists the ones this machine holds"
            ),
            "{route}: an unknown repo names where the repos are listed: {body}"
        );
    }
    let (st, body) = send(
        &addr,
        "GET /api/login/no-such-runtime/terminal",
        format!(
            "GET /api/login/no-such-runtime/terminal HTTP/1.1\r\nHost: {addr}\r\n\
             Authorization: Bearer {API_TOKEN}\r\nConnection: Upgrade, close\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        )
        .as_bytes(),
    );
    assert_eq!(st, 400, "{body}");
    let available = skein::runtime::supported_runtimes()
        .iter()
        .map(|r| r.id)
        .collect::<Vec<_>>()
        .join(", ");
    assert!(
        why_of(&body).ends_with(&format!(
            "unsupported runtime \"no-such-runtime\"; available: {available}"
        )),
        "an unknown runtime names the ones there are: {body}"
    );

    // Attachments: the route is wired for any content type (not just images) and rejects a bad box
    // name before it can stream a byte into a sandbox. `sbx` is never invoked here.
    let (st, body) = http_post(
        &addr,
        "/api/boxes/x..y/upload",
        "Content-Type: video/mp4\r\nX-Skein-Name: clip.mp4\r\nX-Skein-Drop: b1\r\n",
        b"\0\0not-really-a-video",
    );
    assert_eq!(st, 400);
    assert!(
        why_of(&body).starts_with("invalid box name"),
        "upload must guard the name: {body}"
    );
}

/// **A fleet read that stalls holds up only itself** (SKEIN-1969): the board's snapshot
/// (`load_views`) runs on the blocking pool, so while one is stuck, a cheap request on the same
/// server is still answered at once.
///
/// The test it replaces made its snapshot slow through `$SKEIN_LS_CMD`, and went with that seam
/// (SKEIN-1513). This one stalls a read the
/// snapshot makes on every call and that does not go through `sbx`: the heavy-work queue,
/// `$SKEIN_HOME/jobs/queue.json`, read with a plain `read_to_string` (`jobs::read_queue`). Made a
/// FIFO, that read parks in `open` until something opens it for writing, which this test does when
/// it has timed the cheap request. Not the liveness sweep, which is the other stall a box can
/// cause: it is behind a gate that, once warm, serves the remembered answer while it refreshes, and
/// the server's own start warms it.
///
/// One async worker (`TOKIO_WORKER_THREADS=1`), as before, so that an inline read would block the
/// only thread that could answer the cheap request, every time rather than sometimes.
///
/// What would make it fail: `api_boxes` calling `load_views` on the async worker instead of through
/// `spawn_blocking` (`cheap`), proved by doing it. `stalled` is the test's own precondition: if the
/// snapshot stops reading the queue, or reads it in a way a FIFO cannot hold, the snapshot was
/// never slow, and a fast cheap request would prove nothing.
#[test]
fn a_stalled_fleet_read_does_not_hold_up_other_requests() {
    let home = token_home("stall");
    let (child, addr) = serving(
        skein_server()
            .env("TOKIO_WORKER_THREADS", "1")
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            // The warden too, where nothing listens — see the first spawn above.
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    // Made after the server is serving, so its start is not the read that stalls.
    let queue = home.to_path_buf().join("jobs/queue.json");
    std::fs::create_dir_all(queue.parent().unwrap()).unwrap();
    let is_fifo = |path: &std::path::Path| {
        use std::os::unix::fs::FileTypeExt;
        std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_fifo())
    };
    // **The jobs tick writes this file too** (`jobs::watch_jobs`, every `jobs::LOOK_EVERY`): it
    // reads the queue, then puts the new one in its place by a rename. Its first look runs as the
    // server starts serving, so one that read before the FIFO was made renamed a plain file over it
    // after, and the snapshot below read that and answered at once: 3 runs in 20 on CI
    // (SKEIN-1969). A look that starts once the FIFO is there parks on it like the snapshot, and
    // writes nothing until this test lets it go. So the FIFO is made, and made again, until it has
    // outlasted a whole tick: by then a look that read before it has written, and every later one
    // is parked.
    let mut made = 0;
    while !(made > 0 && is_fifo(&queue)) {
        assert!(
            made < 4,
            "the jobs queue was replaced under the FIFO {made} times running, so something other \
             than one in-flight jobs tick keeps writing it, and the snapshot cannot be stalled on it"
        );
        let _ = std::fs::remove_file(&queue);
        let c = std::ffi::CString::new(queue.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a NUL-terminated path this function owns, for the length of the call.
        assert_eq!(
            unsafe { libc::mkfifo(c.as_ptr(), 0o600) },
            0,
            "a FIFO at {}: {}",
            queue.display(),
            std::io::Error::last_os_error()
        );
        made += 1;
        std::thread::sleep(skein::jobs::LOOK_EVERY + Duration::from_millis(500));
    }
    // Lets every read parked on the FIFO go however this test ends, a failed assertion included:
    // opened read-write, which never waits, it is the writer they wait for, and the path is gone
    // before it closes, so no read after it can park again.
    struct Release(PathBuf);
    impl Drop for Release {
        fn drop(&mut self) {
            let writer = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&self.0);
            let _ = std::fs::remove_file(&self.0);
            std::thread::sleep(Duration::from_millis(100));
            drop(writer);
        }
    }
    let release = Release(queue);

    let slow_addr = addr.clone();
    let slow = std::thread::spawn(move || {
        let t0 = Instant::now();
        let (st, _) = http_get(&slow_addr, "/api/boxes");
        (st, t0.elapsed())
    });
    // Long enough for the snapshot to reach the queue.
    std::thread::sleep(Duration::from_millis(300));
    // Waited for here rather than inside `http_get`, whose retries would outlast the stall and
    // fail naming the socket instead of the freeze.
    let (tx, rx) = std::sync::mpsc::channel();
    let cheap_addr = addr.clone();
    std::thread::spawn(move || {
        let _ = tx.send(http_get(&cheap_addr, "/vendor/xterm.js").0);
    });
    let st = rx
        .recv_timeout(Duration::from_millis(1000))
        .unwrap_or_else(|_| {
            panic!(
                "cheap: a request was held for over a second while a fleet snapshot was stalled; \
                 load_views is running on the sole async worker rather than the blocking pool \
                 (the idle-terminal freeze)"
            )
        });
    assert_eq!(st, 200);
    std::thread::sleep(Duration::from_millis(1500));
    drop(release);
    let (st, took) = slow.join().expect("the snapshot request");
    assert_eq!(st, 200);
    assert!(
        took >= Duration::from_millis(1500),
        "stalled: the snapshot answered in {took:?}, before its read of the jobs queue was let go, \
         so it was never stalled and the cheap request's time proves nothing"
    );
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
        r#"{"fleet_sandbox":"skein-fleet","fleet_memory":"26g","box_disk_max":"9g"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("private")).unwrap();
    std::fs::write(dir.join("private/api-token"), API_TOKEN).unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", dir.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&dir))
            // The warden too, where nothing listens — see the first spawn above.
            .env("SKEIN_WARDEN", "127.0.0.1:1")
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
    assert_eq!(saved["box_disk_max"], "9g", "and so must every other one");
}

/// The repo list must name the GitHub repository the host will mint a token for, answered by the
/// host from the repo's `source` rather than left to the page to parse; a repo whose `source` names
/// no GitHub repository has none, and no token field to offer.
#[test]
fn the_repo_list_names_the_repository_the_host_will_mint_for() {
    let dir = doorway_stopped(Scratch::temp("skein-repos-it"));
    std::fs::create_dir_all(dir.join("private")).unwrap();
    std::fs::write(dir.join("private/api-token"), API_TOKEN).unwrap();

    let plain = dir.join("code/plain");
    // **Each repo names a store of its own, under this test's scratch** (SKEIN-551): the server
    // scaffolds every store `registry::all_stores` yields, and a record is realistic with one.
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
        slug_of("cloned"),
        "acme/cloned",
        "and a URL-added repo is named by the URL"
    );
    assert_eq!(
        slug_of("plain"),
        "",
        "a repo with no GitHub source has nothing to name — and no token field to offer"
    );
}

/// **A box's settings say what its mount cover is** (SKEIN-864): `exposure` is what the box
/// settings pane draws its Mount cover row from, so the route serving it is pinned here, against a
/// real `repos.json`, for a box whose name matches a repository and one whose name matches none.
///
/// What makes this fail: dropping `"exposure"` from `api_box_settings`, or serving it from anything
/// but `fleet::box_exposure`.
#[test]
fn a_boxs_settings_say_whether_it_is_covered() {
    let dir = doorway_stopped(Scratch::temp("skein-cover-it"));
    std::fs::create_dir_all(dir.join("private")).unwrap();
    std::fs::write(dir.join("private/api-token"), API_TOKEN).unwrap();
    let store = dir.join("repos/alpha/store/.claude");
    std::fs::write(
        dir.join("repos.json"),
        serde_json::json!([{
            "id": "alpha",
            "source": "https://github.com/acme/alpha.git",
            "store": store.to_string_lossy(),
        }])
        .to_string(),
    )
    .unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", dir.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&dir))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let exposure = |name: &str| setting(&addr, name, "exposure")["hint"].clone();
    assert_eq!(
        exposure("alpha-main"),
        "This box sees only its own repo's folders.",
        "a box whose name matches a repository is covered"
    );
    assert_eq!(
        exposure("adrift-main"),
        "This box matches no repo, so it sees every repo.",
        "a box whose name matches no repository is uncovered"
    );
}

/// **A test's server does not serve the identity of whoever runs the suite**.
///
/// With nothing of a box's own, the committer the settings pane shows is the host's git config
/// (`fleet::box_identity`). Here the server is started as a runner's machine would start it: none
/// of the git config pins `common::skein_server` adds, and a `$HOME` whose `.gitconfig` names
/// somebody. The answer is no committer at all, because a test process reads the host's identity
/// from `/dev/null` unless it names a config of its own.
///
/// What makes this fail: the test-only blanking in `box_identity_with` removed, which serves
/// `Runner Person`.
#[test]
fn a_test_server_does_not_serve_the_identity_of_whoever_runs_it() {
    let dir = doorway_stopped(Scratch::temp("skein-runner-it"));
    std::fs::create_dir_all(dir.join("private")).unwrap();
    std::fs::write(dir.join("private/api-token"), API_TOKEN).unwrap();
    let runner = dir.join("runner");
    std::fs::create_dir_all(&runner).unwrap();
    std::fs::write(
        runner.join(".gitconfig"),
        "[user]\n\tname = Runner Person\n\temail = runner@example.invalid\n",
    )
    .unwrap();

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", dir.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&dir))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("HOME", &runner)
            .env("XDG_CONFIG_HOME", &runner)
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("GIT_CONFIG_SYSTEM")
            .env_remove("GIT_CONFIG_NOSYSTEM")
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    assert_eq!(
        setting(&addr, "alpha-main", "identity")["placeholder"],
        serde_json::json!(["name", "email"]),
        "a test's server served the committer of the machine running it"
    );
}

/// Box `name`'s row for setting `key`, as the server at `addr` answers it.
fn setting(addr: &str, name: &str, key: &str) -> serde_json::Value {
    let (_, raw) = http_get(addr, &format!("/api/boxes/{name}/settings"));
    let body = raw.split("\r\n\r\n").nth(1).unwrap_or_default();
    let said: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let mut rows = said["settings"].as_array().into_iter().flatten();
    let row = rows.find(|row| row["key"] == key);
    row.unwrap_or_else(|| panic!("no {key} in {raw}")).clone()
}

/// **The Start uncovered switch grants and revokes through its route, and a box cannot reach it**
/// (SKEIN-863).
///
/// Granted and revoked against a real server, read back two ways: the file the refusal reads
/// (`declared/<box>/uncovered`) and the settings field the pane draws the switch from. Then the
/// same request with no token, which is what a box can send, for each setting that is a wall: the
/// fleet's token is out of its reach. Each is refused, with nothing written.
///
/// What makes this fail: the route missing from the router (404 rather than 204), the writer
/// turning it on whatever it is sent (the revoke leaves the file), or the route moved somewhere the
/// `gate` layer does not cover (the bare request then writes the flag).
#[test]
fn the_uncovered_switch_grants_and_revokes_and_a_box_cannot_reach_it() {
    let dir = token_home("uncovered-863");
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", dir.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&dir))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let flag = dir.join("declared/adrift-main/uncovered");
    let json = "Content-Type: application/json\r\n";
    let allowed = || setting(&addr, "adrift-main", "uncovered")["value"].clone();
    assert_eq!(
        allowed(),
        serde_json::json!(false),
        "allowed before anyone said so"
    );

    let (st, body) = http_post(
        &addr,
        "/api/boxes/adrift-main/settings",
        json,
        br#"{"setting":"uncovered","value":true}"#,
    );
    assert_eq!(st, 204, "the grant was not accepted: {body}");
    assert_eq!(
        std::fs::read_to_string(&flag).ok().as_deref(),
        Some("1"),
        "the grant did not write the flag the refusal reads"
    );
    assert_eq!(
        allowed(),
        serde_json::json!(true),
        "the settings do not say it is allowed"
    );

    let (st, body) = http_post(
        &addr,
        "/api/boxes/adrift-main/settings",
        json,
        br#"{"setting":"uncovered","value":false}"#,
    );
    assert_eq!(st, 204, "the revoke was not accepted: {body}");
    assert!(!flag.exists(), "the revoke left the flag on disk");
    assert_eq!(
        allowed(),
        serde_json::json!(false),
        "the settings still say it is allowed"
    );

    // From a box: no token.
    for wall in ["privileged", "uncovered", "gh_broker"] {
        let route = "/api/boxes/adrift-main/settings";
        let body = format!(r#"{{"setting":"{wall}","value":true}}"#);
        let raw = format!(
            "POST {route} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{json}\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let (st, said) = send(&addr, &format!("POST {route} (no token)"), raw.as_bytes());
        assert_eq!(st, 401, "{wall} was not refused without the token: {said}");
        let left: Vec<_> = std::fs::read_dir(dir.join("declared/adrift-main"))
            .unwrap()
            .flatten()
            .collect();
        assert!(left.is_empty(), "without the token, {wall} left {left:?}");
    }
}

/// **Forgetting a write token answers once the boxes' copies are taken back, and says what could
/// not be** (SKEIN-1278).
///
/// Run behind the reply, the withdrawal would throw away everything it said, and "Forget" would read
/// as done while a box could still hold the token. Here one box's token directory is a symbolic
/// link, which `withdraw_now` refuses to write through or empty and says so; that sentence has to be
/// in the reply, under the box's name.
///
/// What makes this fail: putting the withdrawal back behind the reply (`tokio::spawn_blocking`
/// without waiting) — the reply is then a bare 204 with no `problems` — or dropping the box name
/// from its lines.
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
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let raw = format!(
        "DELETE /api/fleet/git-credentials/acme-thing HTTP/1.1\r\nHost: {addr}\r\n\
         Authorization: Bearer {API_TOKEN}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: 21\r\n\r\n{{\"name\":\"acme-thing\"}}"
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

/// **A forgotten token is out of the boxes when the route answers, while GitHub answers nothing**:
/// removed with its entry, or by an empty token in its place. The server's first token pass is asking
/// GitHub all the while, and is not waited for.
///
/// What makes this fail: either route answering before it takes the token back, or doing that with a
/// refresh, which waits for GitHub.
#[test]
fn a_forgotten_token_is_out_of_the_boxes_whatever_github_answers() {
    use std::os::unix::fs::PermissionsExt;
    let (home, tokens) = a_box_of_thing("forget-silent", false);
    let secret = |path: PathBuf, id: &str| {
        std::fs::write(&path, format!("skein-test-{id}")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    std::fs::write(
        home.join("repos.json"),
        serde_json::json!([{
            "id": "thing",
            "source": "https://github.com/acme/thing.git",
            "store": home.join("repos/thing/store/.claude").to_string_lossy(),
            "identity": "me",
        }])
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        home.join("identities.json"),
        br#"{"identities":[{"id":"me","name":"Personal","credentials":[
            {"id":"own","label":"own","repos":["acme/thing"]},
            {"id":"two","label":"two","repos":["acme/two"]},
            {"id":"reads","label":"reads","repos":["acme/lib"],"reads_only":true}]}]}"#,
    )
    .unwrap();
    // The one to read is asked about at GitHub before it is placed, which holds the first pass.
    std::fs::write(
        home.join("git-grants.json"),
        br#"[{"box":"thing-held","repo":"acme/two","expires":""},
             {"made":"reads-only","reads":{"box":"thing-held","repo":"acme/lib","expires":""}}]"#,
    )
    .unwrap();
    let pats = home.join("private/github-pats");
    std::fs::create_dir_all(&pats).unwrap();
    for id in ["own", "two", "reads"] {
        secret(pats.join(id), id);
    }
    // Takes every connection, by its backlog, and never answers one.
    let github = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env(
                "SKEIN_GITHUB_API",
                format!("http://{}", github.local_addr().unwrap()),
            )
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    secret(tokens.join("acme%2Fthing"), "own");
    secret(tokens.join("acme%2Ftwo"), "two");

    let began = Instant::now();
    let raw = format!(
        "DELETE /api/fleet/git-credentials/own HTTP/1.1\r\nHost: {addr}\r\n\
         Authorization: Bearer {API_TOKEN}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: 14\r\n\r\n{{\"name\":\"own\"}}"
    );
    let (st, body) = send(&addr, "DELETE a write token", raw.as_bytes());
    assert_eq!(st, 200, "{body}");
    assert!(!tokens.join("acme%2Fthing").exists(), "removed: {body}");
    assert!(tokens.join("acme%2Ftwo").exists(), "and no other");
    let (st, body) = http_post(
        &addr,
        "/api/fleet/git-credentials",
        "Content-Type: application/json\r\n",
        br#"{"id":"two","label":"two","repos":["acme/two"],"token":""}"#,
    );
    assert_eq!(st, 204, "{body}");
    assert!(!tokens.join("acme%2Ftwo").exists(), "emptied: {body}");
    // A question GitHub does not answer is given up after 15 s.
    let took = began.elapsed();
    assert!(
        took < Duration::from_secs(15),
        "waited for GitHub: {took:?}"
    );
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
    // Beside them, the pass's own line saying the box's repo has no identity chosen.
    assert_eq!(
        names_in(&tokens),
        ["acme%2Fthing", "b%2Ftwo", "identity", "read", "why"]
    );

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
/// Forgetting a write token takes out of every box what it may not hold (`gitgate::withdraw_now`) and
/// waits for that, which is what makes this readable without waiting on a timer. Emptied, and not pruned file by file: an
/// ordinary pass leaves `read/` and `why/` standing.
///
/// What makes this fail: the loop over every box skipping an archived repo's boxes, as it did
/// (SKEIN-1657), or neither pass withdrawing for one.
#[test]
fn the_token_pass_empties_the_boxes_of_a_repo_that_is_already_archived() {
    let (home, tokens) = a_box_of_thing("archived-pass", true);
    place_fake_tokens(&tokens);

    let (child, addr) = serving_alone(&home);
    let _kid = Kid(child);
    let raw = format!(
        "DELETE /api/fleet/git-credentials/acme-thing HTTP/1.1\r\nHost: {addr}\r\n\
         Authorization: Bearer {API_TOKEN}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: 21\r\n\r\n{{\"name\":\"acme-thing\"}}"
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
    common::FakeGithub::start(vec![
        (
            "/user".into(),
            200,
            r#"{"login":"someone"}"#.into(),
            format!("github-authentication-token-expiration: {expires}\r\n"),
        ),
        (
            "/repos/acme/api".into(),
            403,
            r#"{"message":"Resource protected by organization SAML enforcement. You must grant your Personal Access token access to this organization."}"#.into(),
            format!("X-GitHub-SSO: required; url={sso}\r\n"),
        ),
    ])
    .url
}

/// **A token's expiry is served as GitHub said it with when skein asked, and a tick GitHub refuses
/// for single sign-on answers with GitHub's address beside the reason** (SKEIN-1669).
///
/// The server asks at boot (its twenty-minute tick fires at once), so the date appears in
/// `GET /api/fleet/git-grants` without anything being pressed. No token is in either answer.
///
/// What makes this fail: the tick not calling `gitgate::recheck_expiry` (the date never appears
/// and the wait runs out); the refusal dropping the address (`sso_url` is not in the reply).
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
    let pats = home.join("private/github-pats");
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
    let said = why_of(&raw);
    assert!(
        said.starts_with("acme/api was not ticked: ") && said.contains("SAML enforcement"),
        "{said}"
    );
    assert_eq!(
        json_of(&raw)["sso_url"],
        SSO,
        "the address GitHub gave is beside the reason: {raw}"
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
    let answer = |path: &str| {
        let body = r#"{"permissions":{"push":true}}"#;
        (path.into(), 200, body.into(), String::new())
    };
    common::FakeGithub::start(vec![
        answer("/repos/acme/api"),
        answer("/acme/api.git/info/refs"),
    ])
    .url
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
    let pats = home.join("private/github-pats");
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
        !home.join("private/github-app.pem").exists(),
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
    assert!(home.join("private/github-app.pem").exists());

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

/// A GitHub with one repository, `acme/web`, whose default branch `master` has a failing check
/// run `clippy` at a known commit and a passing `build`.
fn github_with_red_master() -> String {
    common::FakeGithub::start(vec![
        (
            "/repos/acme/web".into(),
            200,
            r#"{"default_branch":"master"}"#.into(),
            String::new(),
        ),
        (
            "/repos/acme/web/commits/master/check-runs".into(),
            200,
            r#"{"total_count":2,"check_runs":[
                        {"name":"build","head_sha":"a1b2c3d4e5f6","status":"completed","conclusion":"success"},
                        {"name":"clippy","head_sha":"a1b2c3d4e5f6","status":"completed","conclusion":"failure",
                         "html_url":"https://github.com/acme/web/actions/runs/1/job/2"}]}"#
                .into(),
            String::new(),
        ),
    ])
    .url
}

/// **A red default branch reaches `/api/queue` as one `ci` row, from the server's own GitHub tick**
/// (SKEIN-1554). The tick fires as the server starts, so the row appears without anything being
/// pressed; `ci::tests` covers red twice, green and unreadable against a fake GitHub in the library.
///
/// What makes this fail: the server's twenty-minute tick not running `ci::watch_pass`, or
/// `queue::who_needs_you` not extending its rows with `ci::rows`.
#[test]
fn a_red_default_branch_reaches_the_queue_from_the_servers_github_tick() {
    let home = token_home("ci-red");
    std::fs::write(
        home.join("repos.json"),
        r#"[{"id":"web","source":"https://github.com/acme/web.git","store":"/nonexistent","agent":"claude"}]"#,
    )
    .unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_GITHUB_API", github_with_red_master())
            .env("GH_TOKEN", "skein-test-ci-token")
            .env_remove("GITHUB_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let deadline = Instant::now() + Duration::from_secs(60);
    let ci_rows = loop {
        let (st, queue) = http_get(&addr, "/api/queue");
        assert_eq!(st, 200);
        let body = queue
            .split("\r\n\r\n")
            .nth(1)
            .unwrap_or("")
            .trim()
            .to_string();
        let queued: serde_json::Value = serde_json::from_str(&body).expect("the queue is JSON");
        let rows: Vec<serde_json::Value> = queued["waiting"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r["source"] == "ci")
            .collect();
        if !rows.is_empty() {
            break rows;
        }
        assert!(
            Instant::now() < deadline,
            "no ci row reached the queue within a minute: {body}"
        );
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(ci_rows.len(), 1, "{ci_rows:?}");
    assert_eq!(ci_rows[0]["headline"], "clippy failed on master at a1b2c3d");
    assert_eq!(ci_rows[0]["name"], "acme/web");
    assert_eq!(ci_rows[0]["repo"], "web");
}

/// **The repo page's "Heavy jobs may run on other machines" switch is saved through the settings
/// route, both ways, and a save of another setting leaves it as it was** (SKEIN-1800). What would
/// make it fail: the field not read off the request (the switch never turns on, and every job
/// asked onto another machine runs here saying its page has the switch), or a save that writes a
/// default for it (turning it off whenever the base branch is changed).
#[test]
fn the_repo_switch_for_jobs_on_other_machines_is_saved_both_ways() {
    let dir = doorway_stopped(Scratch::temp("skein-leave-it"));
    std::fs::create_dir_all(dir.join("private")).unwrap();
    std::fs::write(dir.join("private/api-token"), API_TOKEN).unwrap();
    std::fs::write(
        dir.join("repos.json"),
        // As a registry row is written: `store` is required, and the route refuses to save over a
        // list it cannot read.
        r#"[{"id":"synapse","source":"https://github.com/acme/synapse.git","store":""}]"#,
    )
    .unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", dir.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&dir))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let saved = || -> bool {
        let text = std::fs::read_to_string(dir.join("repos.json")).unwrap();
        let repos: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
        repos[0]["jobs_may_leave"].as_bool().unwrap_or(false)
    };
    let post = |body: &[u8]| {
        let (st, said) = http_post(
            &addr,
            "/api/repos/synapse/settings",
            "Content-Type: application/json\r\n",
            body,
        );
        assert_eq!(st, 200, "{said}");
    };
    assert!(!saved(), "off until the owner turns it on");
    post(br#"{"jobs_may_leave":true}"#);
    assert!(saved(), "the switch did not turn on");
    post(br#"{"base_branch":"main"}"#);
    assert!(saved(), "saving another setting turned the switch off");
    post(br#"{"jobs_may_leave":false}"#);
    assert!(!saved(), "the switch did not turn off");
}

/// **Seal update is a route the real server serves, and it seals nothing this build did not hold**
/// (TARGET.md 1c). A build holding no schema change offers no seal (`/api/update`'s `seal` is null)
/// and refuses one as `moved`, so a page left open from another build cannot move the volume.
///
/// **What makes it fail**: the route not registered (a 404 or 405, not the refusal); `seal_offer`
/// offering a seal with nothing held; `seal_update` sealing to a number it was not holding.
#[test]
fn the_seal_route_is_served_and_seals_nothing_this_build_did_not_hold() {
    let home = token_home("seal");
    let (child, addr) = serving_alone(&home);
    let _kid = Kid(child);

    let (status, body) = http_get(&addr, "/api/update");
    assert_eq!(status, 200, "GET /api/update: {body}");
    let update: serde_json::Value =
        serde_json::from_str(body.split("\r\n\r\n").nth(1).unwrap_or("")).expect("JSON");
    assert_eq!(
        update["seal"],
        serde_json::Value::Null,
        "a seal offered with nothing held: {body}"
    );

    let (status, body) = http_post(
        &addr,
        "/api/update/seal",
        "Content-Type: application/json\r\n",
        br#"{"to":2}"#,
    );
    assert_eq!(status, 409, "POST /api/update/seal is not served: {body}");
    let said: serde_json::Value =
        serde_json::from_str(body.split("\r\n\r\n").nth(1).unwrap_or("")).expect("JSON");
    assert_eq!(
        said["code"], "moved",
        "a seal this build did not hold was made: {body}"
    );
}

/// **Roll back is a route the real server serves, and it moves nothing unless a doorway would
/// reload it** (SKEIN-1877). This server was started by the test, not by a doorway, so a reload
/// would replace nothing that is answering: `update::roll_back` refuses as a restart does, before
/// it touches the links. `/api/update` still offers the build before, as `previous`.
///
/// The roll itself, with a doorway serving each build in turn, is `tests/fleet_move.rs`'s
/// `rolling_back_and_forward_serves_each_build_in_turn`; it cannot be made through this server,
/// which no doorway started.
///
/// **What makes it fail**: the route not registered (a 404 or 405, not the refusal); the doorway
/// check in `update::roll_back` moved after `fleet::roll_releases`, or dropped (the links swap
/// under a doorway that is serving); `available()` not reading `previous` (the null).
#[test]
fn the_roll_back_route_refuses_a_server_no_doorway_started_and_moves_nothing() {
    let home = token_home("rollback");
    let skein = fleet_root_in(&home).join(".skein");
    for release in ["aaaa111", "bbbb222"] {
        let dir = skein.join("releases").join(release);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("skein-server"), "#!/bin/sh\n").unwrap();
        std::fs::write(dir.join("build"), format!("{release}\n")).unwrap();
    }
    std::os::unix::fs::symlink("releases/bbbb222", skein.join("current")).unwrap();
    std::os::unix::fs::symlink("releases/aaaa111", skein.join("previous")).unwrap();
    let (child, addr) = serving_alone(&home);
    let _kid = Kid(child);

    let (status, body) = http_get(&addr, "/api/update");
    assert_eq!(status, 200, "GET /api/update: {body}");
    let update: serde_json::Value =
        serde_json::from_str(body.split("\r\n\r\n").nth(1).unwrap_or("")).expect("JSON");
    assert_eq!(
        update["skein"]["previous"],
        serde_json::json!({ "name": "aaaa111", "build": "aaaa111" }),
        "/api/update does not offer the build before: {body}"
    );

    let (status, body) = http_post(
        &addr,
        "/api/update/rollback",
        "Content-Type: application/json\r\n",
        br#"{"to":"aaaa111"}"#,
    );
    assert_eq!(
        status, 409,
        "POST /api/update/rollback is not served: {body}"
    );
    let said: serde_json::Value =
        serde_json::from_str(body.split("\r\n\r\n").nth(1).unwrap_or("")).expect("JSON");
    assert_eq!(
        said["code"], "no-doorway",
        "a server no doorway started rolled back: {body}"
    );
    let link = |name: &str| std::fs::read_link(skein.join(name)).unwrap();
    assert_eq!(
        (link("current"), link("previous")),
        (
            PathBuf::from("releases/bbbb222"),
            PathBuf::from("releases/aaaa111")
        ),
        "the refused roll moved the links anyway"
    );
    assert!(
        !skein.join("release-state").exists(),
        "the refused roll wrote release-state"
    );
}

/// **Restart, Cancel and Restart now, pressed with nothing for them to do, each say so.** What each
/// does when there is something is tested where it is done: `update.rs`, `state/notice.rs`.
///
/// What makes it fail: a route not registered (404 or 405), its body read another way than the page
/// sends it (415 or 422), or a refusal without the words or the code the page shows it by.
#[test]
fn the_restart_and_cancel_buttons_say_when_there_is_nothing_to_do() {
    let home = token_home("nothingtodo");
    std::fs::write(home.join("config.json"), r#"{"fleet_sandbox":"example"}"#).unwrap();
    let (child, addr) = serving_alone(&home);
    let _kid = Kid(child);
    let press = |path: &str, body: &str| {
        let sent = "Content-Type: application/json\r\n";
        let (status, raw) = http_post(&addr, path, sent, body.as_bytes());
        let said = raw.split("\r\n\r\n").nth(1).unwrap_or("");
        let said: serde_json::Value = serde_json::from_str(said)
            .unwrap_or_else(|e| panic!("{path} answered {status} with no JSON ({e}): {raw}"));
        (status, said)
    };

    let (status, said) = press("/api/update/restart", "");
    assert_eq!((status, &said["code"]), (409, &"nothing-newer".into()));
    assert_eq!(
        said["error"],
        "Nothing to restart: the build answering this page is already the installed one."
    );

    let (status, said) = press("/api/update/cancel", r#"{"run":"one-that-ended"}"#);
    assert_eq!(
        (status, &said["ended"]),
        (200, &"finished".into()),
        "{said}"
    );

    let (status, said) = press("/api/restarts/now", "");
    assert_eq!(status, 409, "{said}");
    assert_eq!(said["error"], "nothing is waiting to be restarted");
}

/// **The server lists every unattended loop it runs, with its last run and result** (SKEIN-1516,
/// SKEIN-1523): `/api/reconcilers` names every loop the server runs on its registry, each with what
/// it keeps and its period, and `logins` and `fleet-disk`, a loop moved onto it later, whose first
/// passes run at start, each come to show a pass that ended, `ok` or `failed` with its reason. The
/// three loops on clocks of their own are listed too, each with why, and each — its first pass at
/// start — with a pass that ended, so a loop listed whose start site is gone shows no run.
///
/// What would make it fail: the route not registered; a loop started outside the registry, so the
/// list lacks it; a loop on its own clock not listed, listed without its reason, or never started
/// (no `last` ever); or a pass not recorded.
#[test]
fn the_server_lists_each_reconciler_with_its_last_run() {
    let home = token_home("reconcilers");
    let (child, addr) = serving_alone(&home);
    let _kid = Kid(child);
    let mut body = String::new();
    let mut listed = serde_json::Value::Null;
    for _ in 0..100 {
        let (st, got) = http_get(&addr, "/api/reconcilers");
        assert_eq!(st, 200, "/api/reconcilers is not a route: {got}");
        body = got;
        listed =
            serde_json::from_str(body.split("\r\n\r\n").nth(1).unwrap_or("{}")).unwrap_or_default();
        let ran = |name: &str| {
            listed["reconcilers"]
                .as_array()
                .and_then(|r| r.iter().find(|r| r["name"] == name))
                .is_some_and(|l| l["last"].is_string())
        };
        if [
            "logins",
            "fleet-disk",
            "docker",
            "fleet-owner",
            "heavy-jobs",
        ]
        .iter()
        .all(|n| ran(n))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let rows = listed["reconcilers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let names: Vec<&str> = rows
        .iter()
        .filter(|r| r["why"].is_null())
        .filter_map(|r| r["name"].as_str())
        .collect();
    let mut own_clock: Vec<&str> = rows
        .iter()
        .filter(|r| r["why"].as_str().is_some_and(|w| !w.is_empty()))
        .filter_map(|r| r["name"].as_str())
        .collect();
    own_clock.sort_unstable();
    assert_eq!(own_clock, ["docker", "fleet-owner", "heavy-jobs"], "{body}");
    assert_eq!(
        names,
        [
            "git-check",
            "github-check",
            "boxes-check",
            "disk-check",
            "scope-check",
            "tokens-check",
            "proxy-check",
            "warden-check",
            "security-updates-check",
            "repairs-check",
            "logins",
            "browsers",
            "pairs",
            "revocations",
            "moves",
            "uploads",
            "fleet-disk",
            "box-resources",
            "grants",
            "tool-caches",
            "tidy-facts",
            "usage",
            "versions",
            "rollout-restarts",
            "restarts",
            "memories",
            "unowned",
            "tokens",
            "disk-asks",
            "releases",
            "inboxes",
            "outboxes",
            "paired-machines",
            "visiting-boxes",
        ],
        "{body}"
    );
    let row_of = |name: &str| rows.iter().find(|r| r["name"] == name).unwrap();
    for (name, every) in [
        ("logins", 60),
        ("fleet-disk", 300),
        ("docker", 5),
        ("fleet-owner", skein::fence::BEAT_EVERY.as_secs()),
        ("heavy-jobs", 2),
    ] {
        let row = row_of(name);
        assert!(
            row["keeps"].as_str().is_some_and(|k| !k.is_empty())
                && row["every_secs"] == every
                && row["runs"].as_u64().is_some_and(|n| n >= 1)
                && row["last_ended"].is_string()
                && (row["last"] == "ok" || row["error"].is_string()),
            "a reconciler does not show its last run and result: {row}"
        );
    }
}

/// **There is one way to change which Claude Code a box runs, and the in-place one is gone from
/// both doors** (SKEIN-1655, SKEIN-1382). `POST /api/update-agents` npm-installed the agent CLI into
/// the prefix every box runs from; it answers as a route that never existed did, while the same
/// server answers `/api/fleet/versions`, the rollout's view. `skein update-agents` is refused with a
/// sentence that says where the rollout is shown, rather than "unknown command".
///
/// **What makes it fail**: the route registered again (anything but the never-a-route answer); the
/// command's arm dropped (the generic "unknown command") or its sentence no longer naming
/// Settings → Update.
#[test]
fn the_in_place_agent_update_is_gone_and_the_command_points_at_settings_update() {
    let home = token_home("update-agents");
    let (child, addr) = serving_alone(&home);
    let _kid = Kid(child);
    let (st, gone) = http_post(
        &addr,
        "/api/update-agents",
        "Content-Type: application/json\r\n",
        b"{}",
    );
    let (never_st, _) = http_post(
        &addr,
        "/api/never-a-route-skein-1382",
        "Content-Type: application/json\r\n",
        b"{}",
    );
    assert_eq!(
        st, never_st,
        "POST /api/update-agents is answered as a route again: {gone}"
    );
    let (st, body) = http_get(&addr, "/api/fleet/versions");
    assert_eq!(
        st, 200,
        "the server beside it does not answer the rollout's view: {body}"
    );

    let out = Command::new(env!("CARGO_BIN_EXE_skein"))
        .arg("update-agents")
        .env("SKEIN_HOME", home.as_ref() as &Path)
        .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run skein update-agents");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "skein update-agents succeeded: {said}"
    );
    assert!(
        said.contains("skein update-agents is gone")
            && said.contains("Settings → Update in the cockpit"),
        "skein update-agents does not say where the CLI a box runs is changed now: {said}"
    );
}

/// `DELETE <path>` with the API token and `body` as JSON, or no body at all for `None`.
fn http_delete(addr: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let tail = match body {
        Some(b) => format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => "\r\n".to_string(),
    };
    let raw = format!(
        "DELETE {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {API_TOKEN}\r\n\
         Connection: close\r\n{tail}"
    );
    send(addr, &format!("DELETE {path}"), raw.as_bytes())
}

/// **Removing a repo is refused unless the call carries the repo's name, even a repo with no box**
/// (SKEIN-1944): the delete class of the typed confirmation.
///
/// What would make it fail: `repos::removal_refused` answering `None` for a repo with no box (the
/// first call removes it); the name compared loosely (the wrong name removes it); the right name
/// refused (the repo stays registered).
#[test]
fn removing_a_repo_takes_its_name_typed_and_nothing_else() {
    let home = token_home("typed-repo");
    std::fs::write(
        home.join("repos.json"),
        serde_json::json!([{
            "id": "thing",
            "source": "https://github.com/acme/thing.git",
            "store": home.join("repos/thing/store/.claude").to_string_lossy(),
        }])
        .to_string(),
    )
    .unwrap();
    let registered = || {
        std::fs::read_to_string(home.join("repos.json"))
            .unwrap_or_default()
            .contains("\"thing\"")
    };
    let (child, addr) = serving_alone(&home);
    let _kid = Kid(child);

    let (st, body) = http_delete(&addr, "/api/repos/thing", None);
    assert_eq!(st, 400, "removed with no name: {body}");
    assert!(
        body.contains("Type the repo's name, thing, to remove it from skein."),
        "{body}"
    );
    assert!(registered(), "the unconfirmed call removed it");

    let (st, body) = http_delete(&addr, "/api/repos/thing", Some(r#"{"name":"thin"}"#));
    assert_eq!(st, 400, "removed by a wrong name: {body}");
    assert!(registered(), "the wrong name removed it");

    let (st, body) = http_delete(&addr, "/api/repos/thing", Some(r#"{"name":"thing"}"#));
    assert_eq!(st, 200, "{body}");
    assert!(!registered(), "the right name did not remove it");
}

/// **Removing a stored GitHub token is refused unless the call carries the name the cockpit shows
/// it by, its label** (SKEIN-1944): the stored-key class of the typed confirmation.
///
/// The token's id is the wrong name here, because it has a label: the person types what they see.
///
/// What would make it fail: `gitgate::credential_removal_refused` not checked by the route (the
/// first call deletes the token file); the id taken in place of the label; the right name refused.
#[test]
fn removing_a_stored_token_takes_its_label_typed() {
    let home = token_home("typed-token");
    std::fs::write(
        home.join("identities.json"),
        br#"{"identities":[{"id":"me","name":"Personal","credentials":[
            {"id":"work-pat","label":"work laptop","repos":["a/one"],"kind":"fine_grained"}]}]}"#,
    )
    .unwrap();
    let pats = home.join("private/github-pats");
    std::fs::create_dir_all(&pats).unwrap();
    let token = pats.join("work-pat");
    std::fs::write(&token, "skein-test-work-token").unwrap();
    let (child, addr) = serving_alone(&home);
    let _kid = Kid(child);
    let route = "/api/fleet/git-credentials/work-pat";

    let (st, body) = http_delete(&addr, route, None);
    assert_eq!(st, 400, "removed with no name: {body}");
    assert!(
        body.contains("Type the token's name, work laptop, to remove it."),
        "{body}"
    );
    assert!(token.exists(), "the unconfirmed call deleted the token");

    let (st, body) = http_delete(&addr, route, Some(r#"{"name":"work-pat"}"#));
    assert_eq!(st, 400, "removed by its id rather than its name: {body}");
    assert!(token.exists(), "the wrong name deleted the token");

    let (st, body) = http_delete(&addr, route, Some(r#"{"name":"work laptop"}"#));
    assert_eq!(st, 200, "{body}");
    assert!(!token.exists(), "the right name did not delete the token");
}

//! The health checks as a running server keeps them: the Inbox waits for none, and an act has the
//! one it may have cleared run at once.

use super::*;

/// The report `/api/health` serves.
fn report(addr: &str) -> serde_json::Value {
    let (status, said) = http_get(addr, "/api/health");
    assert_eq!(status, 200, "{said}");
    serde_json::from_str(said.split_once("\r\n\r\n").unwrap().1).unwrap()
}

/// Save the fleet's size, as Settings does.
fn save(addr: &str, size: &str) {
    let body = serde_json::json!({ "fleet_memory": size }).to_string();
    let json = "Content-Type: application/json\r\n";
    let (status, said) = http_post(addr, "/api/settings", json, body.as_bytes());
    assert_eq!(status, 200, "{said}");
}

/// **The Inbox follows the board in under a second while GitHub never answers, and the page is
/// told what every other check found** (SKEIN-2119). The check of GitHub's reach is a request with
/// five seconds to answer, and the listener here takes it and says nothing; a box's row comes while
/// it is out.
///
/// What would make it fail: `queue::who_needs_you_from` running the checks, the looks run one after
/// another, or a check that has not ended yet read as well.
#[test]
fn a_changed_row_does_not_wait_for_a_github_that_never_answers() {
    let home = token_home("health-hung");
    let github = TcpListener::bind("127.0.0.1:0").unwrap();
    let asked_at = github.local_addr().unwrap();
    let (asked, was_asked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for call in github.incoming().flatten() {
            held.push(call);
            let _ = asked.send(());
        }
    });
    let make = |name: &str| {
        let place = serde_json::json!({
            "sandbox": "skein-fleet", "ns_pid": 1, "home": format!("/boxes/{name}/home"),
            "tree": format!("/boxes/{name}/tree"), "sock": format!("/boxes/{name}/session.sock"),
        });
        std::fs::create_dir_all(home.join("places")).unwrap();
        std::fs::write(home.join(format!("places/{name}.json")), place.to_string()).unwrap();
    };
    make("pier-main");
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_GITHUB_API", "http://127.0.0.1:1")
            .env("SKEIN_GITHUB_REACH_URL", format!("http://{asked_at}/"))
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let mut stream = TcpStream::connect(&addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    write!(
        stream,
        "GET /api/events HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {API_TOKEN}\r\n\r\n"
    )
    .unwrap();
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(stream));
    let mut next = |event: &str, holding: &str| {
        let began = Instant::now();
        let mut named = false;
        for line in lines.by_ref().map(|l| l.expect("the stream ended")) {
            assert!(
                began.elapsed() < Duration::from_secs(60),
                "no {event} of {holding} in a minute"
            );
            match line.strip_prefix("event: ") {
                Some(name) => named = name == event,
                None if named && line.contains(holding) => return Instant::now(),
                None => {}
            }
        }
        panic!("the stream ended before a {event} of {holding}");
    };
    next("queue", "pier-main");
    // Asked again, so that a request is out while the row changes.
    save(&addr, "30g");
    while was_asked.try_recv().is_ok() {}
    was_asked.recv_timeout(Duration::from_secs(60)).unwrap();
    make("pier-second");
    let board = next("changed", "pier-second");
    let inbox = next("queue", "pier-second");
    assert!(
        inbox - board < Duration::from_secs(1),
        "the Inbox came {:?} after the board",
        inbox - board
    );

    let said = report(&addr);
    assert_eq!(said["git"]["level"], "satisfied", "{said}");
    assert_ne!(said["gh"]["level"], "satisfied", "{said}");
}

/// **A fault a person has just cleared is off the page at the next reading, not after the check's
/// period** (SKEIN-2119): a repo whose store is gone is a fault of a check that looks once a
/// minute. The store is put back, which skein cannot see, and the settings are saved, which has
/// that check run again.
///
/// What would make it fail: `save_config` not saying so, the look not waiting for it, or
/// `/api/health` not waiting for a look that was just asked.
#[test]
fn an_act_that_may_have_cleared_a_fault_has_its_check_run_at_once() {
    let home = token_home("health-act");
    let store = home.join("elsewhere/pier/store/data");
    std::fs::create_dir_all(&store).unwrap();
    let repos = serde_json::json!([{
        "id": "pier", "source": "https://example.com/pier.git", "store": store,
    }]);
    std::fs::write(home.join("repos.json"), repos.to_string()).unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_GITHUB_API", "http://127.0.0.1:1")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let aside = home.join("aside");
    std::fs::rename(&store, &aside).unwrap();
    save(&addr, "30g");
    let probes = report(&addr)["probes"].clone();
    assert_eq!(probes["level"], "unsatisfied", "{probes}");
    std::fs::rename(&aside, &store).unwrap();
    save(&addr, "31g");
    let probes = report(&addr)["probes"].clone();
    assert_eq!(probes["level"], "satisfied", "{probes}");
}

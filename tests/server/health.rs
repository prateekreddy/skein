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

/// **`skein doctor` prints the containers no box owns and a deleted box's processes with the
/// commands for each, from the server's last look or from its own, and its own removes nothing**
/// (SKEIN-2126).
///
/// What would make it fail: doctor not printing `HealthReport::unowned`, a report without a server
/// read as nothing found, or that look given the pass's own `rmdir`.
#[test]
fn doctor_prints_what_still_runs_and_belongs_to_no_box() {
    use std::os::unix::fs::PermissionsExt;
    let home = token_home("health-left");
    let root = fleet_root_in(&home);
    std::fs::create_dir_all(&root).unwrap();
    let cgroup = home.join("cgroup");
    for (at, procs) in [("skein/box-old", "11\n12\n"), ("skein/box-empty", "")] {
        std::fs::create_dir_all(cgroup.join(at)).unwrap();
        std::fs::write(cgroup.join(at).join("cgroup.procs"), procs).unwrap();
    }
    std::fs::write(
        cgroup.join("skein/box-old/memory.current"),
        (180u64 << 20).to_string(),
    )
    .unwrap();
    let asked = home.join("docker-asked");
    let docker = home.join("docker");
    let script = format!(
        "#!/bin/sh\necho \"$1\" >> '{}'\ncase $1 in\n ps) echo abc ;;\n \
         inspect) echo '\"/pg-scratch\" \"\" 1 1073741824' ;;\n *) exit 1 ;;\nesac\n",
        asked.display()
    );
    std::fs::write(&docker, script).unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    // What a look that removes calls when `rmdir` is refused, as it is on a scratch directory with
    // a file in it.
    let bin = home.join("bin");
    let sudo_asked = home.join("sudo-asked");
    std::fs::create_dir_all(&bin).unwrap();
    let script = format!(
        "#!/bin/sh\necho \"$@\" >> '{}'\nexit 1\n",
        sudo_asked.display()
    );
    std::fs::write(bin.join("sudo"), script).unwrap();
    std::fs::set_permissions(bin.join("sudo"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let doctor = |port: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_skein"))
            .arg("doctor")
            .env("PATH", &path)
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", &root)
            .env("SKEIN_SERVER_PORT", port)
            .env("SKEIN_WARDEN", common::NO_WARDEN)
            .env("SKEIN_GITHUB_API", common::NO_GITHUB)
            .env("SKEIN_TEST_DOCKER", &docker)
            .env("SKEIN_TEST_CGROUP_ROOT", &cgroup)
            .env_remove("SKEIN_BOX")
            .current_dir(home.path())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let told = |said: &str| {
        for want in [
            "left running  1 container belongs to no box skein can name: pg-scratch",
            "1.0G on disk",
            "docker stop pg-scratch",
            "docker rm -f pg-scratch",
            "box-old no longer exists, but 2 of its processes still run, using 180M of memory",
            "destroys something",
        ] {
            assert!(said.contains(want), "doctor does not say {want:?}: {said}");
        }
    };

    // Nothing serves on port 1, so doctor looks for itself.
    told(&doctor("1"));
    let sudo = std::fs::read_to_string(&sudo_asked).unwrap_or_default();
    assert!(
        cgroup.join("skein/box-empty").is_dir() && !sudo.contains("rmdir"),
        "doctor went to remove a cgroup: {sudo}"
    );

    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", &root)
            .env("SKEIN_TEST_DOCKER", &docker)
            .env("SKEIN_TEST_CGROUP_ROOT", &cgroup)
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let deadline = Instant::now() + Duration::from_secs(60);
    while report(&addr).get("unowned").is_none() {
        assert!(Instant::now() < deadline, "the server never looked");
        std::thread::sleep(Duration::from_millis(100));
    }
    // Doctor's own disk line asks `system df`; only the look at containers asks `inspect`.
    let looks = || {
        let asked = std::fs::read_to_string(&asked).unwrap();
        let verbs: Vec<&str> = asked.lines().collect();
        assert!(
            verbs
                .iter()
                .all(|v| matches!(*v, "ps" | "inspect" | "system")),
            "docker was asked to do more than answer: {verbs:?}"
        );
        verbs.iter().filter(|v| **v == "inspect").count()
    };
    let before = looks();
    told(&doctor(addr.rsplit(':').next().unwrap()));
    assert_eq!(
        looks(),
        before,
        "doctor asked docker what the server had found"
    );

    // What has ended since is not said, with nobody looking again (SKEIN-2135).
    std::fs::write(cgroup.join("skein/box-old/cgroup.procs"), "").unwrap();
    let said = doctor(addr.rsplit(':').next().unwrap());
    assert!(
        said.contains("pg-scratch") && !said.contains("box-old"),
        "{said}"
    );
    assert_eq!(looks(), before, "docker was asked again");
}

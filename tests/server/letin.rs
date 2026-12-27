//! "Let my other machines reach this skein" (SKEIN-2087): two real servers on loopback, paired with
//! the one line, as a person pairs them with both pages open. The machine port is opened by the
//! switch and by nothing else, and turning it off refuses the machine that used it a moment before.

use super::link::Link;
use super::pair::*;
use super::*;

fn turn(addr: &str, on: bool) -> serde_json::Value {
    let (status, raw) = post_json(
        addr,
        "/api/machine/let-in",
        &serde_json::json!({ "on": on }),
    );
    assert_eq!(status, 200, "{raw}");
    json_body(&raw)
}

fn switch(addr: &str) -> serde_json::Value {
    let (status, raw) = http_get(addr, "/api/machine/let-in");
    assert_eq!(status, 200, "{raw}");
    json_body(&raw)
}

/// The line `addr` shows, for its own address.
fn line_from(addr: &str) -> String {
    let (status, raw) = post_json(addr, "/api/machine/pair/offer", &serde_json::json!({}));
    assert_eq!(status, 200, "{raw}");
    json_body(&raw)["line"].as_str().unwrap().to_string()
}

fn paste(addr: &str, line: &str) -> (u16, String) {
    post_json(
        addr,
        "/api/machine/pair/join",
        &serde_json::json!({ "line": line }),
    )
}

/// Start `name` in `home` with the switch as it was left there, and its port, once open, one the
/// kernel picks. `env` goes over the rest.
fn install(home: &Scratch, name: &str, env: &[(&str, &OsStr)]) -> (Kid, String) {
    let dot = fleet_root_in(home).join(".skein");
    std::fs::create_dir_all(&dot).unwrap();
    std::fs::write(dot.join("machine-name"), name).unwrap();
    let around = home.join("around");
    std::fs::create_dir_all(&around).unwrap();
    let mut cmd = skein_server();
    cmd.env("SKEIN_HOME", home.path())
        .env("SKEIN_FLEET_ROOT", fleet_root_in(home))
        .env("SKEIN_MACHINE_LOOK", "1")
        .env("SKEIN_MACHINE_ADDR", "127.0.0.1:0")
        // What is around the fleet: nothing any place skein knows would show.
        .env("SKEIN_LXC_PROBE_ROOT", &around)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let (child, addr) = serving(&mut cmd);
    (Kid(child), addr)
}

fn refuses(port: &str) -> bool {
    TcpStream::connect(port).is_err()
}

/// **The port is shut until the switch is on, the switch outlives a restart, and off shuts the port
/// at once, with every connection through it.** No line is made while it is off, and one made
/// before it went off pairs nobody after.
///
/// What would make each part fail: a set `$SKEIN_MACHINE_ADDR` opening the port by itself (a port
/// file before the switch); the offer made whatever the switch says (a line that cannot work); the
/// switch kept in the process (the restarted server answers nobody); `settle` dropping the listener
/// and not its connections (the held one never ends); `letin::set` leaving the code open (the old
/// line pairs once the switch is on again).
#[test]
fn the_port_is_open_only_while_the_switch_is_on() {
    let (mini_home, max_home) = (token_home("letin-mini"), token_home("letin-max"));
    let port_file = mini_home.join("private/machine/port");
    let (mut kid, mini) = install(&mini_home, "mini-01", &[]);
    let (_max, max) = install(&max_home, "m3-max", &[]);
    let off = switch(&mini);
    assert_eq!(
        (&off["on"], &off["open"]),
        (&serde_json::json!(false), &serde_json::json!(false))
    );
    let (status, raw) = post_json(&mini, "/api/machine/pair/offer", &serde_json::json!({}));
    assert_eq!(status, 400, "{raw}");
    assert!(
        raw.contains("Let my other machines reach this skein"),
        "{raw}"
    );
    // Three looks at the paired machines, each of which makes the port what the switch says.
    std::thread::sleep(Duration::from_secs(3));
    assert!(!port_file.exists(), "the port opened with the switch off");

    let on = turn(&mini, true);
    let port = machine_port(&mini_home);
    assert_eq!(on["open"], true, "{on}");
    assert_eq!(on["address"], port.as_str(), "{on}");

    // A restart: the switch is where it was, and so the port is open again, on a new number.
    let _ = kid.0.kill();
    let _ = kid.0.wait();
    std::fs::remove_file(&port_file).unwrap();
    let (_kid, mini) = install(&mini_home, "mini-01", &[]);
    let port = machine_port(&mini_home);
    until("the restarted switch is not on", || {
        switch(&mini)["open"] == true
    });

    let line = line_from(&mini);
    let mut held = TcpStream::connect(&port).unwrap();
    held.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    let off = turn(&mini, false);
    assert_eq!(off["open"], false, "{off}");
    assert!(
        off["stops"][0]
            .as_str()
            .unwrap()
            .contains("The port is closed"),
        "{off}"
    );
    assert!(refuses(&port), "the port still answers with the switch off");
    let ended = held.read(&mut [0u8; 1]);
    assert!(
        matches!(&ended, Ok(0))
            || matches!(&ended, Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset),
        "a connection outlived the switch: {ended:?}"
    );
    let (status, raw) = paste(&max, &line);
    assert_eq!(status, 502, "{raw}");
    assert!(raw.contains("nothing answered at"), "{raw}");

    turn(&mini, true);
    let port = machine_port(&mini_home);
    let (_, code) = skein::machine::pair::parse_line(&line).unwrap();
    let (status, raw) = paste(&max, &format!("skein-pair://{port}/{code}"));
    assert_eq!(status, 502, "a line from before the switch paired: {raw}");
}

/// **One paste on one machine, and each knows which ways work.** m3-max pastes; while its own
/// switch is off mini-01 hears from it and has no way to it; once it is on, mini-01 finds the way
/// by itself, by the certificate it paired with.
///
/// What would make each part fail: the joiner's hello not saying its switch is off (`lets_in`); an
/// address taken from the joiner without trying it (mini-01 has one while m3-max is shut);
/// `find_way` not run (mini-01 never has one), or run without the pin (the first address, where
/// another machine answers, is recorded).
#[test]
fn one_line_pairs_both_and_the_way_back_is_found_when_there_is_one() {
    let (mini_home, max_home) = (token_home("ways-mini"), token_home("ways-max"));
    let (_mini, mini) = install(&mini_home, "mini-01", &[]);
    let (_max, max) = install(&max_home, "m3-max", &[]);
    turn(&mini, true);
    let (status, raw) = paste(&max, &line_from(&mini));
    assert_eq!(status, 200, "{raw}");
    assert_eq!(json_body(&raw)["peer"]["name"], "mini-01", "{raw}");

    until("mini-01 never heard from m3-max", || {
        peers_on(&mini)[0]["heard"]["asked_ago"].is_number()
    });
    std::thread::sleep(Duration::from_secs(2));
    let row = peers_on(&mini)[0].clone();
    assert_eq!(row["heard"]["status"]["lets_in"], false, "{row}");
    assert!(row["address"].is_null(), "{row}");
    assert!(row["heard"]["answered_ago"].is_null(), "{row}");
    assert!(
        peers_on(&max)[0]["heard"]["answered_ago"].is_number(),
        "m3-max does not say that mini-01 answers it"
    );

    turn(&max, true);
    let max_port = machine_port(&max_home);
    until("mini-01 never found its way to m3-max", || {
        peers_on(&mini)[0]["heard"]["answered_ago"].is_number()
    });
    assert_eq!(peers_on(&mini)[0]["address"], max_port.as_str());
    until("m3-max never heard mini-01 ask", || {
        peers_on(&max)[0]["heard"]["asked_ago"].is_number()
    });
}

/// **An address that answers with another machine's certificate is never taken for the paired
/// machine's.** What would make it fail: `find_way` trusting what a machine says about itself
/// without the pin.
#[test]
fn an_address_another_machine_answers_at_is_not_the_paired_ones() {
    let home = token_home("ways-other");
    let (_kid, addr) = install(&home, "studio", &[]);
    turn(&addr, true);
    let port = machine_port(&home);
    let seeker = Scratch::temp("skein-it-ways-seeker");
    let peer = |fingerprint: String| skein::machine::pair::Peer {
        fleet_id: "fleet-studio".into(),
        name: "studio".into(),
        address: None,
        first_address: None,
        paired_at: 1,
        fingerprint,
        ssh: None,
        earlier_names: Vec::new(),
    };
    let own = skein::machine::tls::fingerprint(
        &std::fs::read(home.join("private/machine/cert.der")).unwrap(),
    );
    let dir = seeker.path().join("private/machine");
    std::fs::create_dir_all(&dir).unwrap();
    for (pin, found) in [("ab".repeat(32), None), (own, Some(port.clone()))] {
        let peer = peer(pin);
        let row = serde_json::to_string(&[&peer]).unwrap();
        std::fs::write(dir.join("peers.json"), row).unwrap();
        let got = skein::machine::pair::find_way(
            seeker.path(),
            &peer,
            &["127.0.0.1:1".to_string(), port.clone()],
        )
        .unwrap();
        assert_eq!(got, found);
        assert_eq!(skein::machine::pair::peers(seeker.path())[0].address, found);
    }
}

/// **The address a machine was paired at is tried again after another took its place.** The
/// machine cannot say it: here it is a link in front of the port, as a forwarded port or a name is.
///
/// What would make it fail: `find_way` recording the new address over the old and keeping only it.
#[test]
fn the_address_a_machine_was_paired_at_is_found_again() {
    let home = token_home("ways-first");
    let (_kid, addr) = install(&home, "studio", &[]);
    turn(&addr, true);
    let port = machine_port(&home);
    let link = Link::to(&port);
    let seeker = Scratch::temp("skein-it-ways-first-seeker");
    let peer = skein::machine::pair::Peer {
        fleet_id: "fleet-studio".into(),
        name: "studio".into(),
        address: Some(link.port.clone()),
        first_address: None,
        paired_at: 1,
        fingerprint: skein::machine::tls::fingerprint(
            &std::fs::read(home.join("private/machine/cert.der")).unwrap(),
        ),
        ssh: None,
        earlier_names: Vec::new(),
    };
    let dir = seeker.path().join("private/machine");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("peers.json"),
        serde_json::to_string(&[&peer]).unwrap(),
    )
    .unwrap();
    let recorded = || skein::machine::pair::peers(seeker.path()).remove(0);
    let find =
        |said: &[String]| skein::machine::pair::find_way(seeker.path(), &recorded(), said).unwrap();
    // The link is down, and the machine is reached at the address it says.
    link.cut();
    assert_eq!(find(std::slice::from_ref(&port)), Some(port));
    // That one is gone, the link is back, and nothing it says answers.
    link.mend();
    assert_eq!(find(&["127.0.0.1:1".into()]), Some(link.port.clone()));
    assert_eq!(recorded().address, Some(link.port.clone()));
}

/// **In skein's own VM the switch asks the launcher for the port, only once the server holds it,
/// and off takes the request back.** The launcher here is a stand-in that answers as
/// `krunboot/src/letin.rs` does; that one is tried in the real VM by `krunboot/ci/boot.py`.
///
/// What would make it fail: no request made, one left behind by off or by an earlier run while the
/// port could not be bound, or the page's state not reading the launcher's answer.
#[test]
fn in_the_vm_the_launcher_is_asked_for_the_port_and_asked_to_close_it() {
    let home = token_home("letin-vm");
    let marker = home.join("around/usr/lib/skein/skein-cockpit");
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(&marker, "").unwrap();
    let dir = home.join("private/machine");
    std::fs::create_dir_all(&dir).unwrap();
    let ask = dir.join("open-port");
    // Taken by something else, and the request of a run before this one still there.
    let squatter = TcpListener::bind("0.0.0.0:0").unwrap();
    let at = format!("0.0.0.0:{}", squatter.local_addr().unwrap().port());
    std::fs::write(&ask, "").unwrap();
    let_in(&home);
    let says = |open: bool| {
        let text = serde_json::json!({"open": open, "port": 7879, "addresses":
            [{"interface": "en0", "ip": "192.168.1.20"}]});
        std::fs::write(dir.join("host.json"), text.to_string()).unwrap();
    };
    says(false);
    let (_kid, addr) = install(&home, "mini-01", &[("SKEIN_MACHINE_ADDR", OsStr::new(&at))]);
    until("the port that could not be taken is not said", || {
        switch(&addr)["problem"]
            .as_str()
            .is_some_and(|p| p.contains("could not take"))
    });
    assert!(
        !ask.exists(),
        "the launcher is asked to pass other machines to a port skein does not hold"
    );

    drop(squatter);
    until("the port was never tried again", || ask.exists());
    says(true);
    let on = switch(&addr);
    assert_eq!(on["open"], true, "{on}");
    assert_eq!(on["address"], "192.168.1.20:7879", "{on}");
    assert_eq!(on["place"], "vm", "{on}");

    // The launcher answers a turn of the switch while the person waits for it.
    let launcher = {
        let (ask, answer) = (ask.clone(), dir.join("host.json"));
        std::thread::spawn(move || {
            // Not for ever: a request that is never taken back is a failure below, not a hang.
            for _ in 0..200 {
                if !ask.exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            std::fs::write(answer, r#"{"open":false,"addresses":[]}"#).unwrap();
        })
    };
    let off = turn(&addr, false);
    launcher.join().unwrap();
    assert!(!ask.exists(), "the launcher is still asked for the port");
    assert_eq!(off["on"], false, "{off}");
    assert_eq!(
        off["stops"].as_array().unwrap().len(),
        1,
        "the launcher answered, and off says it did not: {off}"
    );
}

/// The boxes `home` was sent jobs in, ended with the test however it ends: one left running holds the
/// test process's output open, and a failure would then be a run that never finishes.
struct Visitors<'a>(&'a Scratch);
impl Drop for Visitors<'_> {
    fn drop(&mut self) {
        let _env = common::env_lock();
        let mut pins = common::env_pins();
        pins.set("SKEIN_HOME", self.0.path())
            .set("SKEIN_FLEET_ROOT", fleet_root_in(self.0))
            .set("SKEIN_WARDEN", "127.0.0.1:1")
            .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
            .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
        let _real = skein::place::seam::real_crossings();
        for v in skein::repos::visiting::all(self.0.path()) {
            let _ = skein::sandbox::destroy_box(&skein::util::Name::new(&v.box_name).unwrap());
        }
    }
}

/// **The whole of it: the switch, the line, and a job that runs on the other machine** in a real
/// visiting box, sent by the wrapper an agent runs. Then the switch goes off, and the next job is
/// not sent.
///
/// What would make each part fail: the pairing or the address in the line wrong (the first job says
/// it was not sent); the job run where it was asked for (its box is `web-main`, not a visiting
/// one); its status or output not brought back; the port still answering after off (the second job
/// goes across again and prints the same).
#[test]
fn a_job_runs_across_and_the_switch_off_refuses_the_next() {
    if !common::bwrap_works() || !have("tmux") || !have("python3") || !have("git") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux, python3 or git");
    }
    let (mini_home, max_home) = (
        token_home_for_boxes("across-mini"),
        token_home("across-max"),
    );
    std::fs::write(
        mini_home.join("config.json"),
        r#"{"fleet_sandbox":"test-fleet","takes_jobs":true}"#,
    )
    .unwrap();
    {
        let _env = common::env_lock();
        let mut pins = common::env_pins();
        pins.set("SKEIN_HOME", mini_home.path())
            .set("SKEIN_FLEET_ROOT", fleet_root_in(&mini_home));
        common::plant_claude_rollout();
    }
    // The home of the sandbox mini-01's boxes are made in, never this runner's.
    let user = mini_home.join("sandbox-home");
    std::fs::create_dir_all(user.join(".claude")).unwrap();
    let (_mini, mini) = install(&mini_home, "mini-01", &[("HOME", user.as_os_str())]);

    std::fs::write(
        max_home.join("repos.json"),
        serde_json::json!([{"id": "web", "source": "https://example.invalid/acme/web.git",
            "store": max_home.join("store/web"), "jobs_may_leave": true}])
        .to_string(),
    )
    .unwrap();
    let tree = fleet_root_in(&max_home).join("web-main/tree");
    std::fs::create_dir_all(&tree).unwrap();
    std::fs::write(tree.join("greeting.txt"), "hello from m3-max\n").unwrap();
    // The drop-box its launcher makes when a box starts.
    std::fs::create_dir_all(fleet_root_in(&max_home).join(".skein/jobs/requests/web-main"))
        .unwrap();
    let git = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&tree)
        .status()
        .unwrap();
    assert!(git.success());
    let state = max_home.join("boxes/web-main");
    std::fs::create_dir_all(state.join("signals")).unwrap();
    let (_max, max) = install(&max_home, "m3-max", &[]);

    turn(&mini, true);
    let (status, raw) = paste(&max, &line_from(&mini));
    assert_eq!(status, 200, "{raw}");
    until("m3-max never heard that mini-01 takes jobs", || {
        peers_on(&max)[0]["heard"]["status"]["takes_jobs"] == true
    });

    let _visitors = Visitors(&mini_home);
    let job = || {
        let out = Command::new("timeout")
            .args(["240", "python3"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/plugin/bin/skein-job"))
            .args(["run", "--on", "mini-01", "--", "sh", "-c"])
            .arg("echo \"in ${SKEIN_BOX:-no box}\"; cat greeting.txt; exit 3")
            .current_dir(&tree)
            .env("SKEIN_BOX", "web-main")
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&max_home))
            .env("SKEIN_HOME", max_home.path())
            .env("SKEIN_STATE", &state)
            .env("SKEIN_JOB_LOCK", max_home.join("heavy.lock"))
            .env_remove("SKEIN_JOB_ID")
            .env_remove("SKEIN_BOX_PRIVILEGED")
            .output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), said)
    };
    let (exit, said) = job();
    assert!(said.contains("in visiting-"), "not run on mini-01: {said}");
    assert!(said.contains("hello from m3-max"), "{said}");
    assert_eq!(exit, Some(3), "{said}");

    let off = turn(&mini, false);
    assert!(
        off["stops"]
            .to_string()
            .contains("m3-max can no longer send jobs"),
        "{off}"
    );
    let (exit, said) = job();
    assert!(
        said.contains("not sent to mini-01") && !said.contains("in visiting-"),
        "a job went across with the switch off: {said}"
    );
    assert_eq!(exit, Some(3), "it did not run here instead: {said}");
}

//! The terminal sockets, opened on a server whose `$PATH` holds nothing: what the person is shown
//! when the program behind a terminal cannot be started.

use super::*;

/// Everything a terminal socket at `route` sends, as text: skein's own sentences, which are text
/// frames, and what the program behind the terminal printed, which arrives in binary frames. Then
/// the code and reason of the close frame the server ends it with (`None` when it ended without
/// one).
fn terminal_says(addr: &str, route: &str) -> (String, Option<(u16, String)>) {
    terminal_told(addr, route, &mut |_| {})
}

/// [`terminal_says`], handing `each` every frame's text as it arrives.
fn terminal_told(
    addr: &str,
    route: &str,
    each: &mut dyn FnMut(&str),
) -> (String, Option<(u16, String)>) {
    let mut ws = TcpStream::connect(addr).expect("connect to skein-server");
    ws.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    ws.write_all(
        format!(
            "GET {route} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {API_TOKEN}\r\n\
             Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        )
        .as_bytes(),
    )
    .unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        ws.read_exact(&mut byte).expect("the upgrade's response");
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).to_string();
    assert!(
        head.starts_with("HTTP/1.1 101"),
        "{route}: no upgrade: {head}"
    );
    // Server frames are unmasked (RFC 6455 §5.1).
    let mut said = String::new();
    loop {
        let mut b = [0u8; 2];
        if ws.read_exact(&mut b).is_err() {
            return (said, None);
        }
        let mut len = u64::from(b[1] & 0x7f);
        if len == 126 {
            let mut l = [0u8; 2];
            ws.read_exact(&mut l).unwrap();
            len = u64::from(u16::from_be_bytes(l));
        } else if len == 127 {
            let mut l = [0u8; 8];
            ws.read_exact(&mut l).unwrap();
            len = u64::from_be_bytes(l);
        }
        let mut payload = vec![0u8; len as usize];
        ws.read_exact(&mut payload).unwrap();
        match b[0] & 0x0f {
            1 | 2 => {
                let text = String::from_utf8_lossy(&payload);
                each(&text);
                said.push_str(&text);
            }
            8 => {
                let code =
                    (payload.len() >= 2).then(|| u16::from_be_bytes([payload[0], payload[1]]));
                let reason =
                    String::from_utf8_lossy(payload.get(2..).unwrap_or_default()).to_string();
                // The close is answered, as a browser answers it, so the server's wait for it ends.
                let _ = ws.write_all(&[0x88, 0x80, 0, 0, 0, 0]);
                return (said, code.map(|c| (c, reason)));
            }
            _ => {}
        }
    }
}

/// **A terminal whose program cannot be started says so, names the program and the `$PATH` the
/// server was started with, and says what the pane does next: the box terminal tries again, the
/// login modal sends the person back to the sign-in** (SKEIN-673, SKEIN-883, SKEIN-752).
///
/// The server runs with a `$PATH` of one empty directory, so the login's `bash` and the box
/// attach's `sh` are found nowhere. The login modal has no Try again of its own (`src/web/next/login.js`
/// closes with its socket), so its close says `no-watch`; a box pane retries by itself, so its
/// close says `retry`. Both close with 4001, nothing to reconnect to.
///
/// **What would make this fail:** `login_session` handing `pump_pty` `AFTER_RETRY` (or the box
/// terminal `AFTER_NO_WATCH`); `skeins_own_fault` saying the same thing to both; `pump_pty`'s spawn
/// arm passing portable-pty's error on as it is, which names neither the program's PATH nor whose
/// it is; or `spawn_refused` reading portable-pty's not-found as some other failure.
#[test]
fn a_terminal_whose_program_is_not_on_the_servers_path_says_so_and_what_the_pane_does_next() {
    let home = token_home("terminal-path");
    let empty = home.join("empty-path");
    std::fs::create_dir_all(&empty).unwrap();
    // Placed, so opening its terminal reaches the attach.
    std::fs::create_dir_all(home.join("places")).unwrap();
    std::fs::write(
        home.join("places/acme-fox.json"),
        r#"{"sandbox":"skein-fleet","ns_pid":0,"home":"","tree":""}"#,
    )
    .unwrap();
    // Not `serving`: its readiness is a fleet repair that worked, and a repair needs programs this
    // server is deliberately given no way to find.
    let (mut child, addr) = handed(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("PATH", &empty)
            .env("SKEIN_ATTACH_CMD", "true")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    until_it_answers(&mut child, &addr);
    let _kid = Kid(child);
    let path_named = format!("is not on this process's PATH ({})", empty.display());

    let (said, close) = terminal_says(&addr, "/api/login/claude/terminal");
    assert!(
        said.contains(&format!(
            "skein: could not start the program behind this terminal: `bash` {path_named}"
        )),
        "the login terminal does not name `bash` and the server's PATH: {said}"
    );
    assert!(
        said.contains(
            "nothing will reopen this terminal by itself: start the sign-in again from where you \
             started it."
        ) && !said.contains("tries again by itself"),
        "the login terminal does not send the person back to the sign-in: {said}"
    );
    assert_eq!(
        close,
        Some((4001, "no-watch".to_string())),
        "the login terminal's close: {said}"
    );

    let (said, close) = terminal_says(&addr, "/api/boxes/acme-fox/terminal?agent=claude");
    assert!(
        said.contains(&format!(
            "skein: could not start the program behind this terminal: `sh` {path_named}"
        )),
        "the box terminal does not name `sh` and the server's PATH: {said}"
    );
    assert!(
        said.contains(
            "nothing in your box is wrong. This pane tries again by itself for a few minutes."
        ),
        "the box terminal does not say it tries again: {said}"
    );
    assert_eq!(
        close,
        Some((4001, "retry".to_string())),
        "the box terminal's close: {said}"
    );
}

/// **A box whose address the crossing's guard refuses, with no checkout and nothing running, says
/// one thing when its terminal is opened, and does not try the attach** (SKEIN-2006).
///
/// Two records, each the shape a fleet moved to a new sandbox keeps, with no `/boxes/<name>` at
/// all: one written before skein checked anchors (no `generation`, no `ns_start`), and one stamped
/// in another boot of the sandbox. Each box's name matches no repository, so the start that opening
/// it makes is refused, as uncovered. No `$SKEIN_ATTACH_CMD`: the attach would be skein's own,
/// which crosses through the address on record.
///
/// **What would make this fail:** the terminal running the attach after the start failed, which
/// adds the crossing guard's refusal with its other step ("placed before skein checked anchors",
/// "the sandbox has restarted since"); `ensure_box_session` refusing a box with no checkout as "a
/// start of it builds one" again rather than starting it; or the close no longer saying
/// `not-restored`, which is what makes the pane try again, each try being a start.
#[test]
fn a_box_the_guard_refuses_with_no_checkout_says_one_thing_and_skips_the_attach() {
    let home = token_home("terminal-preanchor");
    std::fs::create_dir_all(home.join("places")).unwrap();
    std::fs::create_dir_all(fleet_root_in(&home)).unwrap();
    let place = |name: &str, stamp: serde_json::Value| {
        let mut record = serde_json::json!({
            "sandbox": "skein-fleet",
            "ns_pid": 2984806,
            "home": "/home/agent",
            "tree": fleet_root_in(&home).join(name).join("tree").display().to_string(),
            "sock": fleet_root_in(&home).join(name).join("session.sock").display().to_string(),
        });
        record
            .as_object_mut()
            .unwrap()
            .extend(stamp.as_object().unwrap().clone());
        std::fs::write(
            home.join("places").join(format!("{name}.json")),
            record.to_string(),
        )
        .unwrap();
    };
    place("nomatch-preanchor", serde_json::json!({}));
    place(
        "nomatch-otherboot",
        serde_json::json!({"generation": "a-boot-of-another-sandbox", "ns_start": 13141997}),
    );
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env_remove("SKEIN_ATTACH_CMD")
            .env_remove("SKEIN_SHELL_CMD")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    for name in ["nomatch-preanchor", "nomatch-otherboot"] {
        let (said, close) = terminal_says(&addr, &format!("/api/boxes/{name}/terminal"));
        assert!(
            said.contains(&format!("box {name} would come up UNCOVERED"))
                && said.contains(&format!("could not start {name}'s session again")),
            "{name}: the terminal does not say the start it made was refused: {said}"
        );
        assert!(
            !said.contains("placed before skein checked anchors")
                && !said.contains("the sandbox has restarted since"),
            "{name}: the attach was tried, and its crossing refused the address as well: {said}"
        );
        assert!(
            !said.contains("a start of it builds one"),
            "{name}: a box with no checkout was refused rather than started: {said}"
        );
        assert!(
            close
                .as_ref()
                .is_some_and(|(code, why)| *code == 4001 && why.starts_with("not-restored ")),
            "{name}: the close does not tell the pane to try again: {close:?} after {said}"
        );
    }
}

/// **A terminal opened while another process is restarting its box says so and waits**
/// (SKEIN-2059). The other process is this test, holding the box's start lock as `skein restart`
/// does with no server to ask. Once it lets go, the terminal looks at the box and starts it, which
/// here is refused, since the box's name matches no repository: that refusal is how its own start
/// is seen, and it must not come before.
///
/// **What would make this fail:** `ensure_box_session_telling` holding relaunches apart within one
/// process only, or not at all: the terminal then starts the box at once.
#[test]
fn a_terminal_waits_for_a_restart_another_process_is_doing() {
    const HELD: &str = "nomatch-restarting";
    let home = token_home("terminal-restarting");
    std::fs::create_dir_all(home.join("places")).unwrap();
    std::fs::create_dir_all(fleet_root_in(&home)).unwrap();
    std::fs::write(
        home.join("places").join(format!("{HELD}.json")),
        serde_json::json!({
            "sandbox": "skein-fleet",
            "ns_pid": 2984806,
            "home": "/home/agent",
            "tree": fleet_root_in(&home).join(HELD).join("tree").display().to_string(),
            "sock": fleet_root_in(&home).join(HELD).join("session.sock").display().to_string(),
        })
        .to_string(),
    )
    .unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env_remove("SKEIN_ATTACH_CMD")
            .env_remove("SKEIN_SHELL_CMD")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let lock = skein::state::locks::box_start(home.path(), HELD);
    let restarting = skein::state::locks::take(&lock).unwrap();
    let terminal = std::thread::spawn({
        let addr = addr.clone();
        move || terminal_says(&addr, &format!("/api/boxes/{HELD}/terminal"))
    });
    std::thread::sleep(Duration::from_secs(4));
    assert!(
        !terminal.is_finished(),
        "the terminal went on while its box was being restarted: {:?}",
        terminal.join()
    );
    drop(restarting);

    let (said, _) = terminal.join().unwrap();
    let waits = said.find(&format!(
        "{HELD} is already being started, restarted or deleted, so this waits for that to finish"
    ));
    let starts = said.find(&format!("box {HELD} would come up UNCOVERED"));
    assert!(
        waits.is_some() && starts > waits,
        "the terminal did not say it waits and then look for itself: {said}"
    );
}

/// **A stopped box's terminal, opened on a fleet that stopped its boxes for a move, says so in the
/// fence's words and starts nothing** (SKEIN-2073).
///
/// **What would make this fail:** `ensure_box_session_telling` not asking the fence: the start then
/// goes on, and the box, whose name matches no repository, is refused as uncovered instead.
#[test]
fn a_terminal_on_a_fleet_stopped_for_a_move_starts_nothing_and_says_why() {
    const STOPPED: &str = "nomatch-moving";
    let home = token_home("terminal-moving");
    let fleet = fleet_root_in(&home);
    std::fs::create_dir_all(home.join("places")).unwrap();
    std::fs::create_dir_all(fleet.join(".skein")).unwrap();
    std::fs::create_dir_all(fleet.join(STOPPED).join("tree/.git")).unwrap();
    std::fs::write(home.join("VERSION"), "1\n").unwrap();
    std::fs::write(
        home.join("places").join(format!("{STOPPED}.json")),
        serde_json::json!({
            "sandbox": "skein-fleet",
            "ns_pid": 2984806,
            "home": "/home/agent",
            "tree": fleet.join(STOPPED).join("tree").display().to_string(),
            "sock": fleet.join(STOPPED).join("session.sock").display().to_string(),
        })
        .to_string(),
    )
    .unwrap();
    let adopted = std::process::Command::new(env!("CARGO_BIN_EXE_skein"))
        .args(["fleet-owner", "check"])
        .env("SKEIN_HOME", home.path())
        .env("SKEIN_FLEET_ROOT", &fleet)
        .env_remove("SKEIN_BOX")
        .output()
        .unwrap();
    assert!(adopted.status.success(), "{adopted:?}");
    let owner = skein::fence::read_owner(home.path())
        .unwrap()
        .expect("the fleet owns its volume");
    // What `skein migrate send --stop` leaves.
    let moving = skein::fence::moving_out_path(home.path());
    std::fs::write(
        &moving,
        serde_json::json!({"fleet_id": owner.fleet_id, "epoch": owner.epoch, "backup": null})
            .to_string(),
    )
    .unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", &fleet)
            .env_remove("SKEIN_ATTACH_CMD")
            .env_remove("SKEIN_SHELL_CMD")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let (said, _) = terminal_says(&addr, &format!("/api/boxes/{STOPPED}/terminal"));
    assert!(
        said.contains("this fleet stopped its boxes for a move")
            && said.contains(&moving.display().to_string())
            && !said.contains("would come up UNCOVERED"),
        "{said}"
    );
}

/// **A terminal opened while its box is being deleted says the box was deleted, and stops**
/// (SKEIN-2065). The delete is this test, holding the box's start lock and removing its placement as
/// `destroy_box` does. The close is the one a pane of a box that is not there gets, which reopens
/// only if a box of the name appears.
///
/// **What would make this fail:** the terminal route not asking again whether the box is there once
/// it has waited (it tries the attach, or says skein tries again by itself), or
/// `ensure_box_session_telling` answering that a deleted box is up.
#[test]
fn a_terminal_that_waited_out_a_delete_says_so_and_stops() {
    const HELD: &str = "nomatch-deleting";
    let home = token_home("terminal-deleting");
    let place = home.join("places").join(format!("{HELD}.json"));
    std::fs::create_dir_all(home.join("places")).unwrap();
    std::fs::create_dir_all(fleet_root_in(&home)).unwrap();
    std::fs::write(
        &place,
        serde_json::json!({
            "sandbox": "skein-fleet",
            "ns_pid": 2984806,
            "home": "/home/agent",
            "tree": fleet_root_in(&home).join(HELD).join("tree").display().to_string(),
            "sock": fleet_root_in(&home).join(HELD).join("session.sock").display().to_string(),
        })
        .to_string(),
    )
    .unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env_remove("SKEIN_ATTACH_CMD")
            .env_remove("SKEIN_SHELL_CMD")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let lock = skein::state::locks::box_start(home.path(), HELD);
    let deleting = skein::state::locks::take(&lock).unwrap();
    let terminal = std::thread::spawn({
        let addr = addr.clone();
        move || terminal_says(&addr, &format!("/api/boxes/{HELD}/terminal"))
    });
    std::thread::sleep(Duration::from_secs(4));
    assert!(!terminal.is_finished(), "{:?}", terminal.join());
    std::fs::remove_file(&place).unwrap();
    drop(deleting);

    let (said, close) = terminal.join().unwrap();
    assert!(
        said.contains(&format!("{HELD} was deleted, so it was not started"))
            && said.contains(&format!("watching the board for {HELD}"))
            && !said.contains("tries again by itself")
            && !said.contains("no placement"),
        "{said}"
    );
    assert!(
        close
            .as_ref()
            .is_some_and(|(code, why)| *code == 4001 && why == "wait-box"),
        "{close:?} after {said}"
    );
}

/// **A terminal that waited while its box was stopped says so and is over** (SKEIN-2066): it starts
/// nothing, and its pane does not try again by itself, which would start the box just stopped.
///
/// **What would make this fail:** the server closing it as a session that could not be restored,
/// which its pane tries again.
#[test]
fn a_terminal_that_waited_out_a_stop_says_so_and_does_not_try_again() {
    const HELD: &str = "nomatch-stopping";
    let home = token_home("terminal-stopping");
    std::fs::create_dir_all(home.join("places")).unwrap();
    std::fs::create_dir_all(fleet_root_in(&home)).unwrap();
    std::fs::write(
        home.join("places").join(format!("{HELD}.json")),
        serde_json::json!({
            "sandbox": "skein-fleet",
            "ns_pid": 2984806,
            "home": "/home/agent",
            "tree": fleet_root_in(&home).join(HELD).join("tree").display().to_string(),
            "sock": fleet_root_in(&home).join(HELD).join("session.sock").display().to_string(),
        })
        .to_string(),
    )
    .unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env_remove("SKEIN_ATTACH_CMD")
            .env_remove("SKEIN_SHELL_CMD")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    // As a stop in another process does it: the box held, and its starts told.
    let lock = skein::state::locks::box_start(home.path(), HELD);
    let stopping = skein::state::locks::take(&lock).unwrap();
    let terminal = std::thread::spawn({
        let addr = addr.clone();
        move || terminal_says(&addr, &format!("/api/boxes/{HELD}/terminal"))
    });
    std::thread::sleep(Duration::from_secs(4));
    assert!(!terminal.is_finished(), "{:?}", terminal.join());
    let told = skein::state::starts::stop_asked(home.path(), HELD);
    std::fs::create_dir_all(told.parent().unwrap()).unwrap();
    std::fs::write(&told, "a stop").unwrap();
    drop(stopping);

    let (said, close) = terminal.join().unwrap();
    assert!(
        said.contains(&format!("{HELD} was stopped, so its start did not go on")),
        "{said}"
    );
    assert!(
        close
            .as_ref()
            .is_some_and(|(code, why)| *code == 4001 && why == "child-ended"),
        "{close:?} after {said}"
    );
}

/// **From the moment a create is taken, the board lists its box as starting and its terminal says it
/// is being made** (SKEIN-2127): before the start has written any record, and once it has.
///
/// The launch is a stand-in that writes nothing until it is told to end. What would make this fail:
/// the board listing only boxes with a record (the box is absent, and the page says it is not in the
/// fleet), or the terminal answering "no record of a start having been attempted" in either half.
#[test]
fn a_box_just_asked_for_is_starting_before_its_start_has_a_record() {
    let home = token_home("terminal-made");
    let end = home.join("end");
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env(
                "SKEIN_LAUNCH_CMD",
                format!(
                    "for i in $(seq 600); do [ -e '{}' ] && exit 1; sleep 0.1; done",
                    end.display()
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
    let state = || {
        let (_, body) = http_get(&addr, "/api/boxes");
        let rows = body[body.find('[').expect("a list of boxes")..].to_string();
        let rows: serde_json::Value =
            serde_json::from_str(&rows[..=rows.rfind(']').unwrap()]).unwrap();
        rows.as_array()
            .unwrap()
            .iter()
            .find(|b| b["name"] == "notes-first")
            .map(|b| b["state"].as_str().unwrap_or_default().to_string())
    };
    let being_made = |when: &str| {
        let (said, close) = terminal_says(&addr, "/api/boxes/notes-first/terminal");
        assert!(
            said.contains("box notes-first is still being made")
                && said.contains("watching the board for notes-first")
                && !said.contains("no record of a start"),
            "{when}: {said}"
        );
        assert!(
            close.as_ref().is_some_and(|(_, why)| why == "wait-box"),
            "{when}: {close:?}"
        );
    };
    let (code, said) = http_post(
        &addr,
        "/api/boxes/notes-first/create",
        json,
        br#"{"repo":"notes"}"#,
    );
    assert_eq!(code, 202, "{said}");
    assert_eq!(state().as_deref(), Some("starting"), "before any record");
    being_made("before any record");

    // The record a start writes, held by a process that is alive: this one.
    let starts = home.join("starts");
    std::fs::create_dir_all(&starts).unwrap();
    let record = skein::state::starts::Starting::here();
    std::fs::write(starts.join("notes-first.starting"), record.render()).unwrap();
    std::fs::write(&end, "").unwrap();
    for _ in 0..200 {
        if http_get(&addr, "/api/acts/create-notes-first")
            .1
            .contains("ended")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(state().as_deref(), Some("starting"), "with a record");
    being_made("with a record");
}

/// **A box that is slow to start keeps nobody else from a terminal** (SKEIN-2143): as many
/// terminals as there are slots wait on a box another process is starting, and another box's terminal is
/// still opened.
///
/// **What would make this fail:** the slot taken before the box is started, not when its terminal's
/// program is: the other box's terminal is then refused for the limit.
#[test]
fn a_slow_start_keeps_no_other_box_from_a_terminal() {
    const SLOW: &str = "nomatch-slow";
    const OTHER: &str = "nomatch-other";
    // `PTY_MAX` in src/bin/skein-server/terminal.rs.
    const SLOTS: usize = 24;
    let home = token_home("terminal-slots");
    std::fs::create_dir_all(home.join("places")).unwrap();
    std::fs::create_dir_all(fleet_root_in(&home)).unwrap();
    for name in [SLOW, OTHER] {
        std::fs::write(
            home.join("places").join(format!("{name}.json")),
            r#"{"sandbox":"skein-fleet","ns_pid":0,"home":"","tree":""}"#,
        )
        .unwrap();
    }
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_ATTACH_CMD", "echo attached")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let lock = skein::state::locks::box_start(home.path(), SLOW);
    let starting = skein::state::locks::take(&lock).unwrap();
    let (waits, waiting) = std::sync::mpsc::channel();
    let slow: Vec<_> = (0..SLOTS)
        .map(|_| {
            let (addr, waits) = (addr.clone(), waits.clone());
            std::thread::spawn(move || {
                terminal_told(&addr, &format!("/api/boxes/{SLOW}/terminal"), &mut |said| {
                    if said.contains("so this waits for that to finish") {
                        let _ = waits.send(());
                    }
                })
            })
        })
        .collect();
    for n in 0..SLOTS {
        waiting
            .recv_timeout(Duration::from_secs(60))
            .unwrap_or_else(|_| panic!("only {n} of {SLOTS} terminals wait for the slow start"));
    }
    let (said, _) = terminal_says(&addr, &format!("/api/boxes/{OTHER}/terminal"));
    drop(starting);
    assert!(
        said.contains("attached") && !said.contains("too many terminals open"),
        "a slow start kept another box's terminal shut: {said}"
    );
    for terminal in slow {
        let _ = terminal.join();
    }
}

/// **A box's transcript is that of the session in its terminal, whatever else in the box writes a
/// newer one** (SKEIN-2143), while the box runs and once it has stopped. The box's engine signal
/// names the session.
///
/// **What would make this fail:** the newest file taken, which a `claude -p` in the box writes; or an
/// engine that stopped long before the newest was written still believed, which is a session whose mod
/// did not load.
#[test]
fn a_boxs_transcript_is_the_one_of_the_session_in_its_terminal() {
    let home = token_home("terminal-transcript");
    std::fs::create_dir_all(home.join("places")).unwrap();
    std::fs::write(
        home.join("places/web-main.json"),
        r#"{"sandbox":"skein-fleet","ns_pid":0,"home":"","tree":""}"#,
    )
    .unwrap();
    let records = skein::state::boxes::projects(home.path(), "web-main").join("-tree");
    std::fs::create_dir_all(&records).unwrap();
    let ago = |secs: u64| std::time::SystemTime::now() - Duration::from_secs(secs);
    for (session, words, secs) in [
        ("in-the-terminal", "ship it", 600),
        ("a-helper", "sum up", 300),
    ] {
        let line = serde_json::json!({"type": "user", "timestamp": "2026-12-27T05:00:00Z",
            "promptId": session, "message": {"content": words}});
        let at = records.join(format!("{session}.jsonl"));
        std::fs::write(&at, format!("{line}\n")).unwrap();
        let file = std::fs::File::options().write(true).open(&at).unwrap();
        file.set_modified(ago(secs)).unwrap();
    }
    let beat = |secs: i64| {
        let seen = (chrono::Utc::now() - chrono::Duration::seconds(secs)).to_rfc3339();
        let said = serde_json::json!({"box": "web-main", "from": "mod", "shape": "attention-1",
            "state": "waiting", "at": seen, "seen": seen, "session": "in-the-terminal"});
        std::fs::write(engine_report(&home, "web-main"), said.to_string()).unwrap();
    };
    beat(0);
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);
    let shown = |route: &str, key: &str| {
        let (code, body) = http_get(&addr, &format!("/api/boxes/web-main/{route}"));
        assert_eq!(code, 200, "{body}");
        let json = &body[body.find("\r\n\r\n").unwrap()..];
        let json = &json[json.find('{').unwrap()..=json.rfind('}').unwrap()];
        let said: serde_json::Value = serde_json::from_str(json).unwrap();
        said[key].as_str().unwrap_or_default().to_string()
    };
    for (when, secs, session) in [
        ("while it runs", 0, "in-the-terminal"),
        ("once it has stopped", 280, "in-the-terminal"),
        ("after a session with no mod", 500, "a-helper"),
    ] {
        beat(secs);
        assert_eq!(shown("transcript", "session"), session, "{when}");
        assert_eq!(
            shown("transcript?before=2026-12-27T06:00:00Z", "session"),
            session,
            "what led up to a moment, {when}"
        );
        assert_eq!(shown("transcript/search?q=i", "current"), session, "{when}");
    }
}

/// **A terminal that finds every slot taken once its box has started is told so, and that it opens
/// again by itself, and its pane is told what to wait for** (SKEIN-2148): the box's start is held
/// here while other terminals take every slot. The pane acting on that close is
/// tests/ui/recovery.mjs's.
///
/// **What would make this fail:** the slot waited for without a word, the terminal opened over the
/// limit, or the refusal closed as a failed attach is, whose pane tries five times and stops.
#[test]
fn a_terminal_whose_slot_went_while_its_box_started_waits_for_one() {
    const SLOW: &str = "nomatch-slow";
    const OTHER: &str = "nomatch-other";
    // `PTY_MAX` in src/bin/skein-server/terminal.rs.
    const SLOTS: usize = 24;
    let home = token_home("terminal-late");
    std::fs::create_dir_all(home.join("places")).unwrap();
    std::fs::create_dir_all(fleet_root_in(&home)).unwrap();
    for name in [SLOW, OTHER] {
        std::fs::write(
            home.join("places").join(format!("{name}.json")),
            r#"{"sandbox":"skein-fleet","ns_pid":0,"home":"","tree":""}"#,
        )
        .unwrap();
    }
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_ATTACH_CMD", "echo attached; exec sleep 300")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let kid = Kid(child);

    let (tells, told) = std::sync::mpsc::channel();
    let open = |name: &str, awaited: &'static str| {
        let (addr, tells) = (addr.clone(), tells.clone());
        let route = format!("/api/boxes/{name}/terminal");
        std::thread::spawn(move || {
            terminal_told(&addr, &route, &mut |said| {
                if said.contains(awaited) {
                    let _ = tells.send(());
                }
            })
        })
    };
    let heard = |what: &str| {
        told.recv_timeout(Duration::from_secs(60))
            .unwrap_or_else(|_| panic!("{what}"));
    };
    let lock = skein::state::locks::box_start(home.path(), SLOW);
    let starting = skein::state::locks::take(&lock).unwrap();
    let late = open(SLOW, "so this waits for that to finish");
    heard("the terminal does not wait for its box's start");
    let taken: Vec<_> = (0..SLOTS).map(|_| open(OTHER, "attached")).collect();
    for n in 0..SLOTS {
        heard(&format!("only {n} of {SLOTS} slots were taken"));
    }
    drop(starting);
    let (ended, end) = std::sync::mpsc::channel();
    std::thread::spawn(move || ended.send(late.join()));
    let (said, close) = end
        .recv_timeout(Duration::from_secs(60))
        .expect("the terminal was neither opened nor refused")
        .unwrap();
    assert!(
        said.contains("too many terminals open") && said.contains("reopens on its own"),
        "{said}"
    );
    assert!(!said.contains("attached"), "opened over the limit: {said}");
    assert!(
        close.as_ref().is_some_and(|(_, why)| why == "wait-pty"),
        "{close:?}"
    );
    drop(kid);
    for terminal in taken {
        let _ = terminal.join();
    }
}

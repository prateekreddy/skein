//! The GitHub broker behind the fleet's doorway (SKEIN-2002): a server that dies does not take the
//! broker's port with it.

use super::*;

/// One CONNECT through the broker at `broker` as box `alpha` with `key`, to the plain listener at
/// `target`, and what came back through the tunnel; or why it did not.
fn through(broker: u16, key: &str, target: u16, patience: Duration) -> Result<String, String> {
    use base64::Engine as _;
    let mut s = TcpStream::connect(("127.0.0.1", broker)).map_err(|e| format!("connect: {e}"))?;
    s.set_read_timeout(Some(patience)).unwrap();
    let auth = base64::engine::general_purpose::STANDARD.encode(format!("alpha:{key}"));
    s.write_all(
        format!(
            "CONNECT 127.0.0.1:{target} HTTP/1.1\r\nHost: 127.0.0.1:{target}\r\n\
             Proxy-Authorization: Basic {auth}\r\n\r\n"
        )
        .as_bytes(),
    )
    .map_err(|e| format!("write: {e}"))?;
    let mut got = Vec::new();
    let mut buf = [0u8; 256];
    while !String::from_utf8_lossy(&got).contains("pong") {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => got.extend_from_slice(&buf[..n]),
            Err(e) => {
                return Err(format!(
                    "read: {e}; had {:?}",
                    String::from_utf8_lossy(&got)
                ))
            }
        }
    }
    Ok(String::from_utf8_lossy(&got).into_owned())
}

/// The broker's listen file: its port and the pid of the server serving it.
fn listening(home: &Path) -> Option<(u16, u32)> {
    skein::ghbroker::configured(home).map(|at| (at.port, at.pid))
}

/// **A box's next request through the GitHub broker succeeds after the server behind it is
/// killed**, because the doorway holds the broker's listener and hands it to the server it starts
/// next, so the port every box was started with stays the broker's and a connection made while no
/// server is up waits in its queue rather than being refused.
///
/// The real doorway and the real skein-server, with `SKEIN_GH_BROKER=1`. One CONNECT through the
/// broker as a box, to a plain listener here; then the server is killed (SIGKILL, not asked: a
/// crash), and at once a second CONNECT on the same port, which must come through, served by a
/// server with another pid on the same port.
///
/// **What makes it fail**: the doorway not opening the broker's listener (`broker_listener`
/// answering `None`), or not handing it down (`hand_down`), or the server binding a port of its own
/// in place of the one handed in (`doorway::gh_broker_listener` not read): the broker's port is
/// then the dead server's, the second CONNECT is refused, and the new server's port is another.
#[test]
fn a_box_request_through_the_broker_succeeds_after_the_server_is_killed() {
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot run the doorway or its fleet");
    }
    let home = token_home("ghbroker");
    let root = fleet_root_in(&home);
    let (door_port, fleet_port) = (free_port(), free_port());
    let child = skein_server_behind(
        "python3",
        [
            concat!(env!("CARGO_MANIFEST_DIR"), "/src/server-doorway.py").to_string(),
            door_port.to_string(),
        ],
    )
    .arg(home.join("door-stamp"))
    .env("SKEIN_HOME", home.path())
    .env("SKEIN_FLEET_ROOT", &root)
    .env("SKEIN_SERVER_PORT", fleet_port.to_string())
    .env("SKEIN_GH_BROKER", "1")
    .env_remove("LISTEN_FDS")
    .env_remove("LISTEN_PID")
    .env_remove(skein::doorway::GH_BROKER_FD)
    .env_remove("HTTPS_PROXY")
    .env_remove("https_proxy")
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .expect("python3 runs the doorway");
    let mut door = Kid(child);
    until_it_answers(&mut door.0, &format!("127.0.0.1:{door_port}"));

    // Somewhere for a box to go that is not GitHub, so the broker tunnels to it untouched.
    let target = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let target_port = target.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for conn in target.incoming() {
            let Ok(mut conn) = conn else { break };
            let _ = conn.write_all(b"pong\n");
        }
    });

    let deadline = Instant::now() + Duration::from_secs(30);
    let (port, first) = loop {
        if let Some(at) = listening(home.path()) {
            break at;
        }
        assert!(
            Instant::now() < deadline,
            "the server answered and never wrote the broker's listen file"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    let alpha = skein::util::Name::new("alpha").unwrap();
    let key = skein::ghbroker::book::box_key(home.path(), &alpha).expect("box alpha's key");
    let before = through(port, key.expose(), target_port, Duration::from_secs(10))
        .expect("the broker tunnels a box's first request");
    assert!(
        before.starts_with("HTTP/1.1 200") && before.contains("pong"),
        "{before:?}"
    );

    // The crash: the server, not the doorway.
    let killed = std::process::Command::new("kill")
        .args(["-KILL", &first.to_string()])
        .status()
        .unwrap();
    assert!(killed.success(), "the server {first} could not be killed");

    let after = through(port, key.expose(), target_port, Duration::from_secs(60));
    let (port_now, second) = listening(home.path()).unwrap_or((0, 0));
    assert!(
        after
            .as_deref()
            .is_ok_and(|a| a.starts_with("HTTP/1.1 200") && a.contains("pong")),
        "a box's request through the broker on :{port} after the server was killed: {after:?}; \
         the listen file now says :{port_now} for pid {second}"
    );
    assert_ne!(second, first, "the request was not served by a new server");
    assert_eq!(
        port_now, port,
        "the new server's broker is on another port than every box was started with"
    );
}

//! Pairing two machines (SKEIN-1740): two real servers, each with its own home and fleet root, on
//! loopback. mini-01 answers other machines on a machine port; m3-max pairs with it from its own
//! cockpit, as a person would with both pages open. The machine port speaks TLS, and each side pins
//! the other's certificate (SKEIN-1766).

use super::*;

/// Start a server for `machine` in `home`, answering other machines on `machine_port` when it is
/// given (`127.0.0.1:0` for a port the kernel picks).
fn machine(home: &Scratch, name: &str, machine_port: Option<&str>) -> (Kid, String) {
    let dot = fleet_root_in(home).join(".skein");
    std::fs::create_dir_all(&dot).unwrap();
    // Two servers in one sandbox share a hostname, so each is given the name a person would.
    std::fs::write(dot.join("machine-name"), name).unwrap();
    let mut cmd = skein_server();
    cmd.env("SKEIN_HOME", home.path())
        .env("SKEIN_FLEET_ROOT", fleet_root_in(home))
        .env("SKEIN_WARDEN", "127.0.0.1:1")
        .env_remove("SKEIN_SHARED")
        .env_remove("SKEIN_MACHINE_ADDR")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(at) = machine_port {
        // Port 0: the kernel picks, and the server writes the number it got beside its records,
        // so there is no window in which a number is free for a sibling to take (SKEIN-526). A
        // number from an earlier run is removed first, so waiting for the file waits for this one.
        let _ = std::fs::remove_file(home.join("private/machine/port"));
        cmd.env("SKEIN_MACHINE_ADDR", at);
    }
    let (child, addr) = serving(&mut cmd);
    (Kid(child), addr)
}

fn machine_port(home: &Scratch) -> String {
    let file = home.join("private/machine/port");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(port) = std::fs::read_to_string(&file) {
            return format!("127.0.0.1:{}", port.trim());
        }
        assert!(
            Instant::now() < deadline,
            "the server never answered other machines: {} was not written",
            file.display()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn post_json(addr: &str, path: &str, body: &serde_json::Value) -> (u16, String) {
    http_post(
        addr,
        path,
        "Content-Type: application/json\r\n",
        body.to_string().as_bytes(),
    )
}

fn json_body(raw: &str) -> serde_json::Value {
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {raw}"))
}

fn fleet_id(home: &Scratch) -> String {
    std::fs::read_to_string(fleet_root_in(home).join(".skein/fleet-id"))
        .unwrap()
        .trim()
        .to_string()
}

/// The fingerprint of the certificate a machine answers with, read off its own file.
fn own_fingerprint(home: &Scratch) -> String {
    skein::machine::tls::fingerprint(&std::fs::read(home.join("private/machine/cert.der")).unwrap())
}

/// One request to a machine port over TLS, presenting the identity kept in `identity_dir` and
/// trusting whatever the port presents: what any caller on the network can do.
fn machine_get(port: &str, identity_dir: &Path, path: &str) -> (u16, String) {
    let id = skein::machine::tls::identity_in(identity_dir).unwrap();
    let (conn, _) = skein::machine::tls::client(&id, skein::machine::tls::Pin::Learn).unwrap();
    let sock = TcpStream::connect(port).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut tls = rustls::StreamOwned::new(conn, sock);
    write!(
        tls,
        "GET {path} HTTP/1.1\r\nHost: {port}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut raw = Vec::new();
    let _ = tls.read_to_end(&mut raw);
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let status = raw
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    (status, raw)
}

/// Copy a machine's records into another home, leaving its certificate and key behind: a machine
/// that knows everything the real one knows, the pair secrets included, and answers with a
/// certificate of its own.
fn impostor_of(real: &Scratch, tag: &str) -> Scratch {
    let fake = token_home(tag);
    let (from, to) = (real.join("private/machine"), fake.join("private/machine"));
    copy_tree(&from, &to, &["cert.der", "key", "port"]);
    let dot = fleet_root_in(&fake).join(".skein");
    std::fs::create_dir_all(&dot).unwrap();
    std::fs::copy(
        fleet_root_in(real).join(".skein/fleet-id"),
        dot.join("fleet-id"),
    )
    .unwrap();
    fake
}

fn copy_tree(from: &Path, to: &Path, leave: &[&str]) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if leave.iter().any(|l| name == *l) {
            continue;
        }
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &to.join(&name), leave);
        } else {
            std::fs::copy(entry.path(), to.join(&name)).unwrap();
        }
    }
}

fn pair_secret(home: &Scratch, peer: &str) -> String {
    std::fs::read_to_string(home.join("private/machine/pair").join(peer))
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// **Two machines pair once with a code typed in the other's cockpit, each records the other, and
/// both hold the same pair secret, which no answer carries.** A wrong code pairs nobody, a used
/// code pairs nobody again, and the machine port serves none of the cockpit's routes.
///
/// What would make each part fail: the machine port not started or its number not recorded (no
/// port file); `answer` taking any proof (the wrong code pairs); the joiner not recording the
/// answer, or the offerer not recording the joiner (an empty peers list on that side); the two
/// sides deriving the secret from different inputs (the secrets differ); a secret serialised into
/// a route's answer (found in a body); the code left open after pairing (the second join pairs);
/// the machine port routed to the cockpit's router (its `/api/` answers).
#[test]
fn two_machines_pair_once_and_hold_one_secret_no_answer_carries() {
    let (mini_home, max_home) = (token_home("pair-mini"), token_home("pair-max"));
    let (_mini, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (_max, max) = machine(&max_home, "m3-max", None);
    let port = machine_port(&mini_home);

    let (status, offered) = post_json(
        &mini,
        "/api/machine/pair/offer",
        &serde_json::json!({ "address": port }),
    );
    assert_eq!(status, 200, "{offered}");
    let offered = json_body(&offered);
    let code = offered["code"].as_str().unwrap().to_string();
    assert_eq!(code.len(), 24, "twenty characters in five groups: {code}");
    assert!(
        offered["answering_at"].is_string(),
        "the offer did not say this machine answers other machines: {offered}"
    );

    let (status, wrong) = post_json(
        &max,
        "/api/machine/pair/join",
        &serde_json::json!({ "address": port, "code": "0000-0000-0000-0000-0000" }),
    );
    assert_eq!(status, 502, "a wrong code was not refused: {wrong}");
    assert!(wrong.contains("did not take that code"), "{wrong}");
    let (_, peers) = http_get(&mini, "/api/machine/peers");
    assert_eq!(
        json_body(&peers),
        serde_json::json!([]),
        "a wrong code paired"
    );

    let (status, joined) = post_json(
        &max,
        "/api/machine/pair/join",
        &serde_json::json!({ "address": port, "code": code.to_lowercase() }),
    );
    assert_eq!(status, 200, "{joined}");
    assert_eq!(json_body(&joined)["peer"]["name"], "mini-01", "{joined}");

    let (mini_id, max_id) = (fleet_id(&mini_home), fleet_id(&max_home));
    assert_ne!(mini_id, max_id);
    let (_, on_mini) = http_get(&mini, "/api/machine/peers");
    let (_, on_max) = http_get(&max, "/api/machine/peers");
    let (on_mini_v, on_max_v) = (json_body(&on_mini), json_body(&on_max));
    assert_eq!(on_mini_v[0]["fleet_id"], max_id.as_str(), "{on_mini}");
    assert_eq!(on_mini_v[0]["name"], "m3-max", "{on_mini}");
    assert_eq!(on_max_v[0]["fleet_id"], mini_id.as_str(), "{on_max}");
    assert_eq!(on_max_v[0]["address"], port.as_str(), "{on_max}");

    let (kept_on_mini, kept_on_max) = (
        pair_secret(&mini_home, &max_id),
        pair_secret(&max_home, &mini_id),
    );
    assert_eq!(
        kept_on_mini.len(),
        64,
        "mini-01 holds no pair secret for m3-max"
    );
    // Compared without printing either: a failure message is a log line too.
    assert!(
        kept_on_mini == kept_on_max,
        "the two machines derived different pair secrets"
    );
    for (what, body) in [
        ("offer", offered.to_string()),
        ("join", joined.clone()),
        ("peers on mini-01", on_mini.clone()),
        ("peers on m3-max", on_max.clone()),
    ] {
        assert!(
            !body.contains(&kept_on_mini),
            "the {what} answer carries the pair secret"
        );
    }

    let (status, again) = post_json(
        &max,
        "/api/machine/pair/join",
        &serde_json::json!({ "address": port, "code": code }),
    );
    assert_eq!(status, 502, "one code paired twice: {again}");

    let stranger = Scratch::temp("skein-it-pair-stranger");
    for path in ["/api/machine/peers", "/api/boxes", "/"] {
        let (status, raw) = machine_get(&port, stranger.path(), path);
        assert_eq!(
            status, 404,
            "the machine port answered the cockpit's {path}: {raw}"
        );
    }
}

fn http_delete(addr: &str, path: &str) -> (u16, String) {
    let raw = format!(
        "DELETE {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {API_TOKEN}\r\n\
         Connection: close\r\n\r\n"
    );
    send(addr, &format!("DELETE {path}"), raw.as_bytes())
}

/// **Forgetting a paired machine removes the pairing on this side only: its record and its secret
/// file go here, and the other machine still lists this one and holds its copy** (SKEIN-1767).
///
/// What would make each part fail: the route not registered or not removing the record (mini-01
/// still lists m3-max); the secret file left behind (it still holds 64 characters); the forget
/// reaching the other machine (m3-max no longer lists mini-01, or its secret is gone); a forget
/// answer carrying the secret; a second forget of the same machine answered as a success.
#[test]
fn forgetting_a_machine_removes_its_record_and_secret_here_and_leaves_the_other_side() {
    let (mini_home, max_home) = (token_home("forget-mini"), token_home("forget-max"));
    let (_mini, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (_max, max) = machine(&max_home, "m3-max", None);
    let port = machine_port(&mini_home);
    let (_, offered) = post_json(
        &mini,
        "/api/machine/pair/offer",
        &serde_json::json!({ "address": port }),
    );
    let code = json_body(&offered)["code"].as_str().unwrap().to_string();
    let (status, joined) = post_json(
        &max,
        "/api/machine/pair/join",
        &serde_json::json!({ "address": port, "code": code }),
    );
    assert_eq!(status, 200, "{joined}");
    let (mini_id, max_id) = (fleet_id(&mini_home), fleet_id(&max_home));
    let secret = pair_secret(&mini_home, &max_id);
    assert_eq!(secret.len(), 64, "mini-01 holds no pair secret for m3-max");

    let (status, gone) = http_delete(&mini, &format!("/api/machine/peers/{max_id}"));
    assert_eq!(status, 200, "{gone}");
    assert_eq!(json_body(&gone)["forgotten"]["name"], "m3-max", "{gone}");
    assert!(
        !gone.contains(&secret),
        "the forget answer carries the pair secret"
    );
    let (_, on_mini) = http_get(&mini, "/api/machine/peers");
    assert_eq!(
        json_body(&on_mini),
        serde_json::json!([]),
        "mini-01 still lists m3-max"
    );
    assert!(
        !mini_home
            .join("private/machine/pair")
            .join(&max_id)
            .exists(),
        "mini-01 kept the pair secret's file"
    );

    let (_, on_max) = http_get(&max, "/api/machine/peers");
    assert_eq!(
        json_body(&on_max)[0]["fleet_id"],
        mini_id.as_str(),
        "the other side's record went too: {on_max}"
    );
    assert!(
        pair_secret(&max_home, &mini_id) == secret,
        "the other side's secret went too"
    );

    let (status, again) = http_delete(&mini, &format!("/api/machine/peers/{max_id}"));
    assert_eq!(status, 404, "a machine forgotten twice: {again}");
}

/// **The machine port speaks TLS and nothing else, each machine pins the certificate the other
/// paired with, and after pairing a request is answered only across both pins.** m3-max asks
/// mini-01 who it is; a machine holding every one of m3-max's records but not its key is refused
/// by mini-01; a machine holding every one of mini-01's records, at mini-01's address, but
/// answering with its own certificate, is refused by m3-max; and mini-01 itself, back at the same
/// address, is answered again.
///
/// What would make each part fail: the port served in plain HTTP (the plain request is answered);
/// a side recording the wrong fingerprint or none (the pins differ from the certificates); the
/// server's pinned-route check matching any certificate (the impostor client is answered); the
/// client's pin comparison removed (the impostor server is believed); a certificate made anew on
/// every start (mini-01 is refused after its restart).
#[test]
fn paired_machines_pin_each_others_certificate() {
    let (mini_home, max_home) = (token_home("pin-mini"), token_home("pin-max"));
    let (mini_kid, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (_max, max) = machine(&max_home, "m3-max", None);
    let port = machine_port(&mini_home);

    // Plain HTTP, as the port spoke before SKEIN-1766: no HTTP answer comes back, only TLS's
    // refusal or nothing.
    let mut plain = TcpStream::connect(&port).unwrap();
    plain
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    plain
        .write_all(b"GET /machine/hello HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut raw = Vec::new();
    let _ = plain.read_to_end(&mut raw);
    assert!(
        !raw.starts_with(b"HTTP/"),
        "the machine port answered plain HTTP: {}",
        String::from_utf8_lossy(&raw)
    );

    let (_, offered) = post_json(
        &mini,
        "/api/machine/pair/offer",
        &serde_json::json!({ "address": port }),
    );
    let code = json_body(&offered)["code"].as_str().unwrap().to_string();
    let (status, joined) = post_json(
        &max,
        "/api/machine/pair/join",
        &serde_json::json!({ "address": port, "code": code }),
    );
    assert_eq!(status, 200, "{joined}");
    let mini_id = fleet_id(&mini_home);
    let (_, on_mini) = http_get(&mini, "/api/machine/peers");
    let (_, on_max) = http_get(&max, "/api/machine/peers");
    assert_eq!(
        json_body(&on_max)[0]["fingerprint"],
        own_fingerprint(&mini_home).as_str(),
        "m3-max did not pin mini-01's certificate: {on_max}"
    );
    assert_eq!(
        json_body(&on_mini)[0]["fingerprint"],
        own_fingerprint(&max_home).as_str(),
        "mini-01 did not pin m3-max's certificate: {on_mini}"
    );

    let hello = skein::machine::pair::hello(max_home.path(), &mini_id)
        .expect("m3-max could not reach mini-01 across both pins");
    assert_eq!(hello.fleet_id, mini_id);
    assert_eq!(hello.machine, "mini-01");

    // m3-max's records and pair secret, without its key.
    let fake_max = impostor_of(&max_home, "pin-fake-max");
    let refused = skein::machine::pair::hello(fake_max.path(), &mini_id)
        .expect_err("mini-01 answered a certificate it never pinned");
    assert!(
        refused.contains("does not know this machine's certificate"),
        "{refused}"
    );
    let (status, raw) = machine_get(&port, &fake_max.join("private/machine"), "/machine/hello");
    assert_eq!(status, 403, "{raw}");

    // mini-01's records and pair secret, at mini-01's address, without its key.
    drop(mini_kid);
    let fake_mini = impostor_of(&mini_home, "pin-fake-mini");
    let impostor = machine(&fake_mini, "mini-01", Some(port.as_str()));
    assert_eq!(
        machine_port(&fake_mini),
        port,
        "the impostor is not at mini-01's address"
    );
    assert_ne!(own_fingerprint(&fake_mini), own_fingerprint(&mini_home));
    let refused = skein::machine::pair::hello(max_home.path(), &mini_id)
        .expect_err("m3-max believed a certificate at mini-01's address that it never pinned");
    assert!(refused.contains("different certificate"), "{refused}");
    drop(impostor);

    // The real mini-01, back at the same address with the certificate it paired with.
    let _mini_again = machine(&mini_home, "mini-01", Some(port.as_str()));
    assert_eq!(machine_port(&mini_home), port);
    let hello = skein::machine::pair::hello(max_home.path(), &mini_id)
        .expect("m3-max refused mini-01 itself after a restart");
    assert_eq!(hello.fleet_id, mini_id);
}

// ------------------------------------------------------------------------------------------------
// A machine reached through SSH (SKEIN-1752).
//
// No sshd runs unprivileged in this sandbox (`/usr/sbin/sshd` is not installed) and a test never
// reaches a real host, so `ssh -N -L` is stood in for by what it is on the near side: a listener on
// this machine's loopback that carries every connection to the other machine's port. What is
// tested is everything skein does around it: the line it builds, asking the warden, the prompt
// when there is none, noticing the tunnel come up, and the pinned TLS running through it.
// ------------------------------------------------------------------------------------------------

/// The stand-in for `ssh -N -L 127.0.0.1:<local>:<to>`: carries each connection on `local` to
/// `to`, until the flag it returns is set.
fn forward(local: u16, to: String) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    // A forward just stopped lets go of the port within one turn of its loop.
    let deadline = Instant::now() + Duration::from_secs(3);
    let listener = loop {
        match std::net::TcpListener::bind(("127.0.0.1", local)) {
            Ok(l) => break l,
            Err(e) if Instant::now() > deadline => {
                panic!("the stand-in tunnel could not hold 127.0.0.1:{local}: {e}")
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    listener.set_nonblocking(true).unwrap();
    let flag = stop.clone();
    std::thread::spawn(move || {
        while !flag.load(Ordering::SeqCst) {
            let Ok((near, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            };
            near.set_nonblocking(false).unwrap();
            let Ok(far) = TcpStream::connect(&to) else {
                continue;
            };
            for (mut from, mut into) in [
                (near.try_clone().unwrap(), far.try_clone().unwrap()),
                (far, near),
            ] {
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from, &mut into);
                    let _ = into.shutdown(std::net::Shutdown::Write);
                });
            }
        }
    });
    stop
}

/// The near end a tunnel line forwards from, read off the line.
fn local_port_in(line: &str) -> u16 {
    line.split(['\'', ' '])
        .find(|a| a.starts_with("127.0.0.1:") && a.matches(':').count() == 3)
        .and_then(|f| f.split(':').nth(1))
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("no forward in {line}"))
}

/// **With no warden, a machine reached through SSH is paired by the person running the line skein
/// fills in; the page's question notices the tunnel come up, and the same pinned TLS runs through
/// it.** What would make it fail: the join dialling the `ssh://` text instead of the tunnel's near
/// end, a 409 without the line or a line that is not the forward to the other machine's port,
/// `tunnel/up` answering up before anything listens, the peer recorded without its route, or the
/// pin not held through the tunnel (`tunnels` reading up against an unpinned certificate).
#[test]
fn a_machine_reached_through_ssh_pairs_once_the_person_opens_the_tunnel() {
    let (mini_home, max_home) = (token_home("ssh-mini"), token_home("ssh-max"));
    let (_mini, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (_max, max) = machine(&max_home, "m3-max", None);
    let port = machine_port(&mini_home);
    let far = port.rsplit(':').next().unwrap().to_string();
    let typed = format!("ssh://agent@mini-01.example.net/{far}");

    let (_, offered) = post_json(
        &mini,
        "/api/machine/pair/offer",
        &serde_json::json!({ "address": "mini-01.example.net" }),
    );
    let code = json_body(&offered)["code"].as_str().unwrap().to_string();
    let ask = serde_json::json!({ "address": typed, "code": code });

    let (status, raw) = post_json(&max, "/api/machine/pair/join", &ask);
    assert_eq!(status, 409, "{raw}");
    let said = json_body(&raw);
    let line = said["tunnel"]["command"].as_str().unwrap().to_string();
    let local = local_port_in(&line);
    assert!(
        line.starts_with("ssh ")
            && line.contains(&format!("'127.0.0.1:{local}:127.0.0.1:{far}'"))
            && line.ends_with("'--' 'agent@mini-01.example.net'"),
        "{line}"
    );
    assert!(
        said["tunnel"]["warden_said"]
            .as_str()
            .unwrap_or("")
            .contains("127.0.0.1:1"),
        "the prompt does not say the warden was asked first: {raw}"
    );
    let up = |addr: &str| {
        let (_, raw) = post_json(
            addr,
            "/api/machine/tunnel/up",
            &serde_json::json!({ "address": typed }),
        );
        json_body(&raw)["up"].as_bool().unwrap()
    };
    assert!(!up(&max), "the tunnel read up before anything listened");

    // The person runs the line.
    let tunnel = forward(local, port.clone());
    assert!(up(&max), "the tunnel did not read up once it was open");
    let (status, raw) = post_json(&max, "/api/machine/pair/join", &ask);
    assert_eq!(status, 200, "{raw}");

    let (_, on_max) = http_get(&max, "/api/machine/peers");
    let peer = &json_body(&on_max)[0];
    assert_eq!(peer["address"], typed.as_str(), "{on_max}");
    assert_eq!(peer["ssh"]["local_port"], local, "{on_max}");
    assert_eq!(peer["fingerprint"], own_fingerprint(&mini_home).as_str());

    let (_, rows) = http_get(&max, "/api/machine/tunnels");
    let rows = json_body(&rows);
    assert_eq!(rows[0]["up"], true, "{rows}");
    assert_eq!(rows[0]["name"], "mini-01");

    // The tunnel drops: the row says so and offers the same line again.
    tunnel.store(true, std::sync::atomic::Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(10);
    let rows = loop {
        let (_, rows) = http_get(&max, "/api/machine/tunnels");
        let rows = json_body(&rows);
        if rows[0]["up"] == false || Instant::now() > deadline {
            break rows;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(rows[0]["up"], false, "{rows}");
    assert_eq!(rows[0]["tunnel"]["command"], line.as_str());

    // Something else answers at the tunnel's near end: mini-01's records and pair secret, with a
    // certificate of its own. The pin refuses it through the tunnel as it would at an address.
    let fake_mini = impostor_of(&mini_home, "ssh-fake-mini");
    let _fake = machine(&fake_mini, "mini-01", Some("127.0.0.1:0"));
    let _wrong = forward(local, machine_port(&fake_mini));
    let (_, rows) = http_get(&max, "/api/machine/tunnels");
    let rows = json_body(&rows);
    assert_eq!(
        rows[0]["up"], false,
        "a certificate mini-01 never paired with read as its tunnel: {rows}"
    );
    assert!(
        rows[0]["said"]
            .as_str()
            .unwrap_or("")
            .contains("different certificate"),
        "{rows}"
    );
}

/// **A warden that keeps the tunnel is asked first, and the pairing then runs through it with
/// nobody given a line.** The warden here is a stand-in that answers `/v1/tunnel` by opening the
/// forward the line names, as the real one's `ssh` would. What would make it fail: the warden not
/// asked (no request reaches it and the join answers 409), the line it is sent not the forward to
/// the other machine's port, or the join not waiting for the tunnel the warden opened.
#[test]
fn a_warden_that_keeps_the_tunnel_is_asked_and_nobody_is_given_a_line() {
    let (mini_home, max_home) = (token_home("sshw-mini"), token_home("sshw-max"));
    let (_mini, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let port = machine_port(&mini_home);
    let far = port.rsplit(':').next().unwrap().to_string();

    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let warden = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let warden_port = warden.local_addr().unwrap().port();
    {
        let asked = asked.clone();
        let to = port.clone();
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            for mut stream in warden.incoming().flatten() {
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                // Read until the body the header promises is in.
                while let Ok(n) = stream.read(&mut buf) {
                    raw.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&raw).to_string();
                    let want = text.lines().find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                    });
                    if let (Some(want), Some((_, body))) = (want, text.split_once("\r\n\r\n")) {
                        if body.len() >= want {
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&raw).to_string();
                let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
                asked
                    .lock()
                    .unwrap()
                    .push(text.lines().next().unwrap_or("").to_string() + " " + body);
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
                    let line: Vec<String> = v["args"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();
                    if let Some(local) = line
                        .iter()
                        .position(|a| a == "-L")
                        .and_then(|at| line.get(at + 1))
                        .and_then(|f| f.split(':').nth(1))
                        .and_then(|p| p.parse::<u16>().ok())
                    {
                        kept.push(forward(local, to.clone()));
                    }
                }
                let reply = r#"{"state":"ran","ok":true,"said":"kept"}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
    }

    let dot = fleet_root_in(&max_home).join(".skein");
    std::fs::create_dir_all(&dot).unwrap();
    std::fs::write(dot.join("machine-name"), "m3-max").unwrap();
    let mut cmd = skein_server();
    cmd.env("SKEIN_HOME", max_home.path())
        .env("SKEIN_FLEET_ROOT", fleet_root_in(&max_home))
        .env("SKEIN_WARDEN", format!("127.0.0.1:{warden_port}"))
        .env_remove("SKEIN_SHARED")
        .env_remove("SKEIN_MACHINE_ADDR")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let (child, max) = serving(&mut cmd);
    let _max = Kid(child);

    let (_, offered) = post_json(
        &mini,
        "/api/machine/pair/offer",
        &serde_json::json!({ "address": "mini-01.example.net" }),
    );
    let code = json_body(&offered)["code"].as_str().unwrap().to_string();
    let (status, raw) = post_json(
        &max,
        "/api/machine/pair/join",
        &serde_json::json!({ "address": format!("agent@mini-01.example.net/{far}"), "code": code }),
    );
    assert_eq!(status, 200, "{raw}");
    let asked = asked.lock().unwrap().clone();
    let tunnels: Vec<&String> = asked
        .iter()
        .filter(|a| a.starts_with("POST /v1/tunnel "))
        .collect();
    assert_eq!(tunnels.len(), 1, "{asked:?}");
    assert!(
        tunnels[0].contains(&format!(":127.0.0.1:{far}\""))
            && tunnels[0].contains("\"agent@mini-01.example.net\""),
        "{}",
        tunnels[0]
    );
    let (_, rows) = http_get(&max, "/api/machine/tunnels");
    assert_eq!(json_body(&rows)[0]["up"], true, "{rows}");
}

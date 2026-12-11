//! Pairing two machines (SKEIN-1740): two real servers, each with its own home and fleet root, on
//! loopback. mini-01 answers other machines on a machine port; m3-max pairs with it from its own
//! cockpit, as a person would with both pages open.

use super::*;

/// Start a server for `machine` in `home`, with a machine port when `machine_port` is set.
fn machine(home: &Scratch, name: &str, machine_port: bool) -> (Kid, String) {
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
    if machine_port {
        // Port 0: the kernel picks, and the server writes the number it got beside its records,
        // so there is no window in which a number is free for a sibling to take (SKEIN-526).
        cmd.env("SKEIN_MACHINE_ADDR", "127.0.0.1:0");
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
    let (_mini, mini) = machine(&mini_home, "mini-01", true);
    let (_max, max) = machine(&max_home, "m3-max", false);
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

    for path in ["/api/machine/peers", "/api/boxes", "/"] {
        let (status, raw) = http_get(&port, path);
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
    let (_mini, mini) = machine(&mini_home, "mini-01", true);
    let (_max, max) = machine(&max_home, "m3-max", false);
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

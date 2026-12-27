//! Pairing two machines (SKEIN-1740): two real servers, each with its own home and fleet root, on
//! loopback. mini-01 answers other machines on a machine port; m3-max pairs with it from its own
//! cockpit, as a person would with both pages open. The machine port speaks TLS, and each side pins
//! the other's certificate (SKEIN-1766).

use super::*;

/// Start a server for `machine` in `home`, answering other machines on `machine_port` when it is
/// given (`127.0.0.1:0` for a port the kernel picks).
pub(super) fn machine(home: &Scratch, name: &str, machine_port: Option<&str>) -> (Kid, String) {
    machine_asking(home, name, machine_port, "127.0.0.1:1")
}

/// [`machine`], whose warden is at `warden`: where nothing listens, unless the test put a stand-in
/// there. The host is also where the tunnels to the machines it reaches through SSH listen
/// (`Route::reach`), which is why a tunnel test names it ([`the_macs_loopback`]).
pub(super) fn machine_asking(
    home: &Scratch,
    name: &str,
    machine_port: Option<&str>,
    warden: &str,
) -> (Kid, String) {
    let dot = fleet_root_in(home).join(".skein");
    std::fs::create_dir_all(&dot).unwrap();
    // Two servers in one sandbox share a hostname, so each is given the name a person would.
    std::fs::write(dot.join("machine-name"), name).unwrap();
    let mut cmd = skein_server();
    cmd.env("SKEIN_HOME", home.path())
        .env("SKEIN_FLEET_ROOT", fleet_root_in(home))
        .env("SKEIN_WARDEN", warden)
        // A look at each paired machine every second rather than ten (`machine::look`), so a test
        // sees one without waiting the design's cadence.
        .env("SKEIN_MACHINE_LOOK", "1")
        .env_remove("SKEIN_MACHINE_ADDR")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(at) = machine_port {
        // Port 0: the kernel picks, and the server writes the number it got beside its records,
        // so there is no window in which a number is free for a sibling to take (SKEIN-526). A
        // number from an earlier run is removed first, so waiting for the file waits for this one.
        let _ = std::fs::remove_file(home.join("private/machine/port"));
        cmd.env("SKEIN_MACHINE_ADDR", at);
        let_in(home);
    }
    let (child, addr) = serving(&mut cmd);
    (Kid(child), addr)
}

/// Turn on "Let my other machines reach this skein" for a server not started yet, as an earlier run
/// of it left the switch.
pub(super) fn let_in(home: &Scratch) {
    std::fs::create_dir_all(home.join("private/machine")).unwrap();
    std::fs::write(home.join("private/machine/let-in"), "").unwrap();
}

pub(super) fn machine_port(home: &Scratch) -> String {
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

pub(super) fn post_json(addr: &str, path: &str, body: &serde_json::Value) -> (u16, String) {
    http_post(
        addr,
        path,
        "Content-Type: application/json\r\n",
        body.to_string().as_bytes(),
    )
}

pub(super) fn json_body(raw: &str) -> serde_json::Value {
    let body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {raw}"))
}

pub(super) fn fleet_id(home: &Scratch) -> String {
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
    machine_req(port, identity_dir, "GET", path, "")
}

fn machine_req(
    port: &str,
    identity_dir: &Path,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, String) {
    machine_req_saying(port, identity_dir, method, path, "", body)
}

/// [`machine_req`] with `headers`, each ending in a line break.
fn machine_req_saying(
    port: &str,
    identity_dir: &Path,
    method: &str,
    path: &str,
    headers: &str,
    body: &str,
) -> (u16, String) {
    std::fs::create_dir_all(identity_dir).unwrap();
    let id = skein::machine::tls::identity_in(identity_dir).unwrap();
    let (conn, _) = skein::machine::tls::client(&id, skein::machine::tls::Pin::Learn).unwrap();
    let sock = TcpStream::connect(port).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut tls = rustls::StreamOwned::new(conn, sock);
    write!(
        tls,
        "{method} {path} HTTP/1.1\r\nHost: {port}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n{headers}Connection: close\r\n\r\n{body}",
        body.len()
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

/// A status as a machine sends it on a hello, for a test that calls one itself.
fn a_status(fleet_id: &str, machine: &str) -> skein::machine::pair::Hello {
    skein::machine::pair::Hello {
        fleet_id: fleet_id.to_string(),
        machine: machine.to_string(),
        protocol: skein::machine::pair::PROTOCOL,
        arch: std::env::consts::ARCH.to_string(),
        cores: 1,
        cores_free: None,
        holds_repos: true,
        takes_jobs: false,
        ..Default::default()
    }
}

/// A hello from the certificate in `identity_dir`, with a status that names `fleet_id`.
fn hello_from(port: &str, identity_dir: &Path, fleet_id: &str) -> (u16, String) {
    let body = serde_json::to_string(&a_status(fleet_id, "m3-max")).unwrap();
    machine_req(
        port,
        identity_dir,
        "POST",
        skein::machine::pair::HELLO_PATH,
        &body,
    )
}

/// `/api/machine/peers`, as its `peers` list.
pub(super) fn peers_on(addr: &str) -> serde_json::Value {
    let (status, raw) = http_get(addr, "/api/machine/peers");
    assert_eq!(status, 200, "{raw}");
    json_body(&raw)["peers"].clone()
}

/// `/api/machine/peers`, as its `forgotten_by` notes.
fn notes_on(addr: &str) -> serde_json::Value {
    json_body(&http_get(addr, "/api/machine/peers").1)["forgotten_by"].clone()
}

/// Wait up to 20 s for `f` to hold, saying `what` if it never does.
pub(super) fn until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Pair `max` with `mini` through both cockpits, as a person would, at the machine port `port`.
pub(super) fn pair_through_the_pages(mini: &str, max: &str, port: &str) {
    let (_, offered) = post_json(
        mini,
        "/api/machine/pair/offer",
        &serde_json::json!({ "address": port }),
    );
    let code = json_body(&offered)["code"].as_str().unwrap().to_string();
    let (status, joined) = post_json(
        max,
        "/api/machine/pair/join",
        &serde_json::json!({ "address": port, "code": code }),
    );
    assert_eq!(status, 200, "{joined}");
}

/// Copy a machine's records into another home, leaving its certificate and key behind: a machine
/// that knows everything the real one knows, and answers with a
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

/// **Two machines pair once with a code typed in the other's cockpit, and each records the
/// other.** A wrong code pairs nobody, a used
/// code pairs nobody again, and the machine port serves none of the cockpit's routes.
///
/// What would make each part fail: the machine port not started or its number not recorded (no
/// port file); `answer` taking any proof (the wrong code pairs); the joiner not recording the
/// answer, or the offerer not recording the joiner (an empty peers list on that side); the
/// code left open after pairing (the second join pairs);
/// the machine port routed to the cockpit's router (its `/api/` answers).
#[test]
fn two_machines_pair_once_and_each_records_the_other() {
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
    assert_eq!(
        offered["line"],
        format!("skein-pair://{port}/{code}").as_str(),
        "{offered}"
    );

    let (status, wrong) = post_json(
        &max,
        "/api/machine/pair/join",
        &serde_json::json!({ "address": port, "code": "0000-0000-0000-0000-0000" }),
    );
    assert_eq!(status, 502, "a wrong code was not refused: {wrong}");
    assert!(wrong.contains("did not take that line"), "{wrong}");
    assert_eq!(
        peers_on(&mini),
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
    let (on_mini_v, on_max_v) = (
        json_body(&on_mini)["peers"].clone(),
        json_body(&on_max)["peers"].clone(),
    );
    assert_eq!(on_mini_v[0]["fleet_id"], max_id.as_str(), "{on_mini}");
    assert_eq!(on_mini_v[0]["name"], "m3-max", "{on_mini}");
    assert_eq!(on_max_v[0]["fleet_id"], mini_id.as_str(), "{on_max}");
    assert_eq!(on_max_v[0]["address"], port.as_str(), "{on_max}");

    let (status, again) = post_json(
        &max,
        "/api/machine/pair/join",
        &serde_json::json!({ "address": port, "code": code }),
    );
    assert_eq!(status, 502, "one code paired twice: {again}");

    let stranger = Scratch::temp("skein-it-pair-stranger");
    for path in ["/api/machine/peers", "/api/boxes", "/"] {
        let (status, raw) = machine_get(&port, &stranger.path().join("private/machine"), path);
        assert_eq!(
            status, 404,
            "the machine port answered the cockpit's {path}: {raw}"
        );
    }
}

/// **A second machine of a name already paired here is not paired, on either side, until one of them
/// has another name** (SKEIN-2142). This machine learns the other's name only once the other has
/// recorded it, so it tells it to forget.
///
/// What would make it fail: the join recording it (two rows of one name, and `--on` reaching only
/// the first), or leaving the other machine with a pairing this one does not have.
#[test]
fn a_second_machine_of_one_name_is_not_paired_on_either_side() {
    let homes = ["one", "two", "max"].map(|t| token_home(&format!("pair-name-{t}")));
    let (_one, one) = machine(&homes[0], "mini", Some("127.0.0.1:0"));
    let (_two, two) = machine(&homes[1], "Mini", Some("127.0.0.1:0"));
    let (_max, max) = machine(&homes[2], "m3-max", None);
    pair_through_the_pages(&one, &max, &machine_port(&homes[0]));
    let port = machine_port(&homes[1]);
    let (_, offered) = post_json(
        &two,
        "/api/machine/pair/offer",
        &serde_json::json!({ "address": port }),
    );
    let (status, said) = post_json(
        &max,
        "/api/machine/pair/join",
        &serde_json::json!({ "address": port, "code": json_body(&offered)["code"] }),
    );
    assert_ne!(status, 200, "{said}");
    assert!(
        said.contains("already paired with another machine called Mini")
            && !said.contains("could not be told"),
        "{said}"
    );
    assert_eq!(
        peers_on(&two),
        serde_json::json!([]),
        "half a pairing is left"
    );
    assert_eq!(peers_on(&max).as_array().unwrap().len(), 1);
}

/// **A pairing made while each machine kept a secret beside it goes on working once both are
/// updated, and the secrets are removed at the first start** (SKEIN-2096): what a peer is known by is
/// the certificate it paired with. The files are planted as that version left them, one per peer
/// under `private/machine/pair/`.
///
/// What would make it fail: the server not removing them as it starts (they are still there), or
/// removing anything else of the pairing (either machine refuses the other, or lists nobody).
#[test]
fn a_pairing_made_with_the_old_secret_keeps_working_and_the_secret_goes() {
    let (mini_home, max_home) = (token_home("oldsec-mini"), token_home("oldsec-max"));
    let (mini_kid, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (max_kid, max) = machine(&max_home, "m3-max", None);
    let port = machine_port(&mini_home);
    pair_through_the_pages(&mini, &max, &port);
    drop((mini_kid, max_kid));
    let (mini_id, max_id) = (fleet_id(&mini_home), fleet_id(&max_home));
    let old = |home: &Scratch| home.join("private/machine/pair");
    for (home, peer) in [(&mini_home, &max_id), (&max_home, &mini_id)] {
        std::fs::create_dir_all(old(home)).unwrap();
        std::fs::write(old(home).join(peer), "0".repeat(64)).unwrap();
    }

    let (_mini, mini) = machine(&mini_home, "mini-01", Some(port.as_str()));
    let (_max, max) = machine(&max_home, "m3-max", None);
    until("the old secrets are still there", || {
        !old(&mini_home).exists() && !old(&max_home).exists()
    });
    assert_eq!(peers_on(&mini)[0]["fleet_id"], max_id.as_str());
    assert_eq!(peers_on(&max)[0]["fleet_id"], mini_id.as_str());
    let hello =
        skein::machine::pair::hello(max_home.path(), &mini_id, &a_status(&max_id, "m3-max"))
            .expect("mini-01 no longer answers m3-max");
    assert_eq!(hello.fleet_id, mini_id);
}

fn http_delete(addr: &str, path: &str) -> (u16, String) {
    let raw = format!(
        "DELETE {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {API_TOKEN}\r\n\
         Connection: close\r\n\r\n"
    );
    send(addr, &format!("DELETE {path}"), raw.as_bytes())
}

/// **Forgetting a paired machine tells it when it can be reached, and it forgets this one too; when
/// this machine has no address for it, it finds out at its next look; and when it cannot be
/// reached, the pairing is forgotten here all the same** (SKEIN-1767, SKEIN-1777). After each, the
/// machine port refuses the forgotten machine's certificate, and the side that was forgotten says
/// so on its page until the person dismisses it.
///
/// What would make each part fail: the notice not sent (mini-01 still lists m3-max after m3-max
/// forgot it); `machine_forget` not removing the record (it is still on mini-01);
/// no note written (`forgotten_by` empty); `told` not reported (the answer's `told` is not `yes`);
/// the look not treating a refusal from the pinned machine as having been forgotten (m3-max still
/// lists mini-01 after mini-01 forgot it with no address); `forget` stopping at an unreachable
/// machine (the third forget answered as an error, or m3-max still listing mini-01); a forgotten
/// certificate still served (the hello answered 200); a dismiss that leaves the note.
#[test]
fn forgetting_a_machine_tells_it_and_it_forgets_this_one_too() {
    let (mini_home, max_home) = (token_home("forget-mini"), token_home("forget-max"));
    let (mini_kid, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (_max, max) = machine(&max_home, "m3-max", None);
    let port = machine_port(&mini_home);
    let (mini_id, max_id) = {
        pair_through_the_pages(&mini, &max, &port);
        (fleet_id(&mini_home), fleet_id(&max_home))
    };
    let max_identity = max_home.join("private/machine");
    assert_eq!(
        hello_from(&port, &max_identity, &max_id).0,
        200,
        "paired, and not answered"
    );

    // m3-max joined, so it has mini-01's address, and tells it.
    let (status, gone) = http_delete(&max, &format!("/api/machine/peers/{mini_id}"));
    assert_eq!(status, 200, "{gone}");
    let gone_v = json_body(&gone);
    assert_eq!(gone_v["forgotten"]["name"], "mini-01", "{gone}");
    assert_eq!(gone_v["told"]["told"], "yes", "{gone}");
    assert_eq!(
        peers_on(&max),
        serde_json::json!([]),
        "m3-max still lists mini-01"
    );
    assert_eq!(
        peers_on(&mini),
        serde_json::json!([]),
        "mini-01 was told and still lists m3-max"
    );
    let notes = notes_on(&mini);
    assert_eq!(
        notes[0]["name"], "m3-max",
        "mini-01 does not say m3-max forgot it: {notes}"
    );
    assert_eq!(
        notes_on(&max),
        serde_json::json!([]),
        "the side that forgot was noted as forgotten"
    );
    let (status, raw) = hello_from(&port, &max_identity, &max_id);
    assert_eq!(status, 403, "a forgotten certificate was served: {raw}");

    let (status, dismissed) = http_delete(&mini, &format!("/api/machine/peers/{max_id}"));
    assert_eq!(status, 200, "{dismissed}");
    assert_eq!(
        json_body(&dismissed)["dismissed"]["name"],
        "m3-max",
        "{dismissed}"
    );
    assert_eq!(
        notes_on(&mini),
        serde_json::json!([]),
        "the note is still there"
    );
    let (status, again) = http_delete(&mini, &format!("/api/machine/peers/{max_id}"));
    assert_eq!(status, 404, "a machine forgotten twice: {again}");

    // mini-01 offered the code, so it has no address for m3-max: m3-max is not told, and finds out
    // at its next look, when mini-01 refuses its certificate.
    pair_through_the_pages(&mini, &max, &port);
    assert_eq!(peers_on(&mini)[0]["address"], serde_json::Value::Null);
    let (status, gone) = http_delete(&mini, &format!("/api/machine/peers/{max_id}"));
    assert_eq!(status, 200, "{gone}");
    assert_eq!(json_body(&gone)["told"]["told"], "no_address", "{gone}");
    // Both halves, in one wait: `was_forgotten_by` drops the peer and then writes the note, and the
    // page reads the two files without the pairing lock, so a read between those writes sees the
    // peer gone and no note yet.
    until("m3-max never found out that mini-01 forgot it", || {
        peers_on(&max) == serde_json::json!([]) && !notes_on(&max)[0]["name"].is_null()
    });
    let notes = notes_on(&max);
    assert_eq!(
        notes[0]["name"], "mini-01",
        "m3-max does not say mini-01 forgot it: {notes}"
    );

    // mini-01 switched off: forgetting it still forgets it here, and says it was not told.
    pair_through_the_pages(&mini, &max, &port);
    assert_eq!(
        notes_on(&max),
        serde_json::json!([]),
        "paired again, and still noted as forgotten"
    );
    drop(mini_kid);
    let (status, gone) = http_delete(&max, &format!("/api/machine/peers/{mini_id}"));
    assert_eq!(status, 200, "{gone}");
    let gone_v = json_body(&gone);
    assert_eq!(gone_v["told"]["told"], "unreachable", "{gone}");
    assert!(
        gone_v["told"]["why"]
            .as_str()
            .unwrap_or("")
            .contains("nothing answered"),
        "{gone}"
    );
    assert_eq!(
        peers_on(&max),
        serde_json::json!([]),
        "an unreachable machine was not forgotten"
    );
    assert_eq!(
        skein::machine::pair::peers(mini_home.path()).len(),
        1,
        "mini-01, switched off, lost its record anyway"
    );
}

/// **Each paired machine is heard from with its status and its age, both ways; a machine port
/// answers paired machines only; and a machine that stops answering keeps its last status and is
/// "not heard from since", never removed** (SKEIN-1741). m3-max looks at mini-01, whose address it
/// typed; mini-01 has no address for m3-max and hears it when m3-max asks.
///
/// What would make each part fail: the look thread not started (m3-max never hears mini-01); the
/// hello not carrying the caller's status, or `machine_hello` not recording it (mini-01 never
/// hears m3-max); `our_hello` sending a constant in place of a switch (the flip of mini-01's Takes
/// jobs never reaches m3-max); `ago` not worked out (absent); the pinned layer taken off the hello
/// (a stranger's certificate answered 200); `missed` clearing what was heard (`at` or `status`
/// gone once mini-01 stops); a machine that stops answering being forgotten (m3-max no longer lists
/// it).
#[test]
fn paired_machines_hear_each_others_status_with_its_age() {
    let (mini_home, max_home) = (token_home("heard-mini"), token_home("heard-max"));
    let (mini_kid, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (_max, max) = machine(&max_home, "m3-max", None);
    let port = machine_port(&mini_home);
    pair_through_the_pages(&mini, &max, &port);
    let (mini_id, max_id) = (fleet_id(&mini_home), fleet_id(&max_home));

    let stranger = Scratch::temp("skein-it-heard-stranger");
    let (status, raw) = hello_from(&port, &stranger.path().join("private/machine"), &max_id);
    assert_eq!(
        status, 403,
        "a certificate nobody paired with was answered: {raw}"
    );

    until("m3-max never heard from mini-01", || {
        peers_on(&max)[0]["heard"]["status"]["fleet_id"] == mini_id.as_str()
    });
    let row = peers_on(&max)[0].clone();
    let heard = &row["heard"];
    assert_eq!(heard["status"]["machine"], "mini-01", "{row}");
    assert_eq!(
        heard["status"]["protocol"],
        skein::machine::pair::PROTOCOL,
        "{row}"
    );
    assert_eq!(heard["status"]["arch"], std::env::consts::ARCH, "{row}");
    assert!(heard["status"]["cores"].as_u64().unwrap_or(0) > 0, "{row}");
    assert_eq!(heard["status"]["holds_repos"], true, "{row}");
    assert_eq!(heard["status"]["takes_jobs"], false, "{row}");
    assert!(heard["ago"].as_u64().is_some_and(|a| a < 10), "{row}");
    assert_eq!(heard["missed"], serde_json::Value::Null, "{row}");

    until(
        "mini-01 never heard from m3-max, which it has no address for",
        || peers_on(&mini)[0]["heard"]["status"]["fleet_id"] == max_id.as_str(),
    );
    assert_eq!(peers_on(&mini)[0]["address"], serde_json::Value::Null);

    let (status, saved) = post_json(
        &mini,
        "/api/settings",
        &serde_json::json!({ "takes_jobs": true }),
    );
    assert_eq!(status, 200, "{saved}");
    until("mini-01's Takes jobs never reached m3-max", || {
        peers_on(&max)[0]["heard"]["status"]["takes_jobs"] == true
    });

    drop(mini_kid);
    until("m3-max never noticed mini-01 stop answering", || {
        peers_on(&max)[0]["heard"]["missed"].is_string()
    });
    let row = peers_on(&max)[0].clone();
    assert_eq!(
        row["fleet_id"],
        mini_id.as_str(),
        "a machine that stopped answering was removed"
    );
    assert!(
        row["heard"]["at"].is_u64(),
        "when it was last heard from went: {row}"
    );
    assert_eq!(
        row["heard"]["status"]["fleet_id"],
        mini_id.as_str(),
        "what it said last went: {row}"
    );
}

/// **A flood of connections that never finish their TLS handshake does not tie the machine port
/// up: past its room the oldest are closed, long before their grace runs out, and a paired machine
/// is still answered** (SKEIN-1780).
///
/// What would make it fail: the machine port's loop not admitting through a doorstep (the oldest
/// idle connections stay open until the ten-second grace, so none is closed within three); the
/// doorstep keyed so that an arrival evicts itself (the newest close, not the oldest). The paired
/// hello at the end could not be made to fail by removing the doorstep, since this test does not
/// run the process out of descriptors; it is there to show the eviction leaves a paired machine
/// served, not to prove the cap.
///
/// And the flood is seen (SKEIN-1793): mini-01's `/api/machine/doorstep` serves the machine port's
/// doorstep beside the cockpit's, and its `turned_away` has risen by at least the room once the
/// oldest are closed, while the cockpit's has not moved. What would make that fail: the endpoint
/// reading a doorstep other than the one the port admits through (the sabotage that was run: the
/// port given a fresh `Doorstep::with_room` again, and the count stays at zero).
#[test]
fn a_flood_of_unfinished_handshakes_does_not_tie_up_the_machine_port() {
    let (mini_home, max_home) = (token_home("flood-mini"), token_home("flood-max"));
    let (_mini, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (_max, max) = machine(&max_home, "m3-max", None);
    let port = machine_port(&mini_home);
    pair_through_the_pages(&mini, &max, &port);
    let max_id = fleet_id(&max_home);
    let doorstep = || {
        let (status, raw) = http_get(&mini, "/api/machine/doorstep");
        assert_eq!(status, 200, "{raw}");
        json_body(&raw)
    };
    let before = doorstep();
    assert_eq!(before["machine_port"]["room"], 16, "{before}");

    // The server's room is `MACHINE_ROOM`, 16; twice that, held open and silent.
    const ROOM: usize = 16;
    let idle: Vec<TcpStream> = (0..2 * ROOM)
        .map(|_| {
            let s = TcpStream::connect(&port).unwrap();
            s.set_read_timeout(Some(Duration::from_millis(200)))
                .unwrap();
            s
        })
        .collect();
    let started = Instant::now();
    let closed = |s: &TcpStream| {
        let mut b = [0u8; 1];
        match (&*s).read(&mut b) {
            Ok(0) => true,
            Ok(_) => false,
            Err(e) => !matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
        }
    };
    let mut oldest_closed = [false; ROOM];
    while started.elapsed() < Duration::from_secs(3) && !oldest_closed.iter().all(|c| *c) {
        for (i, s) in idle.iter().take(ROOM).enumerate() {
            if !oldest_closed[i] {
                oldest_closed[i] = closed(s);
            }
        }
    }
    let shut = oldest_closed.iter().filter(|c| **c).count();
    assert_eq!(
        shut, ROOM,
        "{shut} of the oldest {ROOM} idle connections were closed within 3 s; the grace is 10 s"
    );
    let newest_open = idle.iter().skip(ROOM).filter(|s| !closed(s)).count();
    assert!(
        newest_open > ROOM / 2,
        "the newest arrivals were closed rather than the oldest ({newest_open} of {ROOM} open)"
    );

    let after = doorstep();
    let turned = |d: &serde_json::Value| d["machine_port"]["turned_away"].as_u64().unwrap();
    assert!(
        turned(&after) >= turned(&before) + ROOM as u64,
        "the machine port closed {ROOM} connections and its doorstep's count did not say so: \
         {before} then {after}"
    );
    assert_eq!(
        after["turned_away"], before["turned_away"],
        "the machine port's flood was counted against the cockpit's doorstep: {after}"
    );

    let (status, raw) = hello_from(&port, &max_home.join("private/machine"), &max_id);
    assert_eq!(
        status, 200,
        "a paired machine was not answered past a full doorstep: {raw}"
    );
    drop(idle);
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

    // Plain HTTP (SKEIN-1766): no HTTP answer comes back, only TLS's refusal or nothing.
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
        json_body(&on_max)["peers"][0]["fingerprint"],
        own_fingerprint(&mini_home).as_str(),
        "m3-max did not pin mini-01's certificate: {on_max}"
    );
    assert_eq!(
        json_body(&on_mini)["peers"][0]["fingerprint"],
        own_fingerprint(&max_home).as_str(),
        "mini-01 did not pin m3-max's certificate: {on_mini}"
    );

    let max_id = fleet_id(&max_home);
    let ours = a_status(&max_id, "m3-max");
    let hello = skein::machine::pair::hello(max_home.path(), &mini_id, &ours)
        .expect("m3-max could not reach mini-01 across both pins");
    assert_eq!(hello.fleet_id, mini_id);
    assert_eq!(hello.machine, "mini-01");

    // m3-max's records, without its key.
    let fake_max = impostor_of(&max_home, "pin-fake-max");
    let refused = skein::machine::pair::hello(fake_max.path(), &mini_id, &ours)
        .expect_err("mini-01 answered a certificate it never pinned");
    assert!(
        refused
            .said()
            .contains("does not know this machine's certificate"),
        "{refused:?}"
    );
    let (status, raw) = hello_from(&port, &fake_max.join("private/machine"), &max_id);
    assert_eq!(status, 403, "{raw}");

    // mini-01's records, at mini-01's address, without its key.
    drop(mini_kid);
    let fake_mini = impostor_of(&mini_home, "pin-fake-mini");
    let impostor = machine(&fake_mini, "mini-01", Some(port.as_str()));
    assert_eq!(
        machine_port(&fake_mini),
        port,
        "the impostor is not at mini-01's address"
    );
    assert_ne!(own_fingerprint(&fake_mini), own_fingerprint(&mini_home));
    let refused = skein::machine::pair::hello(max_home.path(), &mini_id, &ours)
        .expect_err("m3-max believed a certificate at mini-01's address that it never pinned");
    assert!(
        refused.said().contains("different certificate"),
        "{refused:?}"
    );
    drop(impostor);

    // The real mini-01, back at the same address with the certificate it paired with.
    let _mini_again = machine(&mini_home, "mini-01", Some(port.as_str()));
    assert_eq!(machine_port(&mini_home), port);
    let hello = skein::machine::pair::hello(max_home.path(), &mini_id, &ours)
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
/// `to`, until the flag it returns is set. It listens on `host`, the Mac as the sandbox reaches it
/// ([`the_macs_loopback`]), since that is where skein looks for the near end.
fn forward(host: &str, local: u16, to: String) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    // A forward just stopped lets go of the port within one turn of its loop.
    let deadline = Instant::now() + Duration::from_secs(3);
    let listener = loop {
        match std::net::TcpListener::bind((host, local)) {
            Ok(l) => break l,
            Err(e) if Instant::now() > deadline => {
                panic!("the stand-in tunnel could not hold {host}:{local}: {e}")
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

/// Where a stand-in warden, and so the tunnels it keeps, answers: the Mac, as the sandbox reaches it
/// (`Route::reach` is the warden's host and the tunnel's near end).
///
/// **Not 127.0.0.1 where another loopback address is routed** (SKEIN-1878). A near end is picked
/// from 41000-42999 (`machine::tunnel::FIRST_LOCAL`), which on Linux is inside the ephemeral range
/// (32768-60999), so on 127.0.0.1 it can already be held by a socket of some other test running
/// beside this one: a server's port-0 listener, or a connection's own end. The stand-in tunnel then
/// cannot bind, the stand-in warden closes without answering, and the join is refused 409. That is
/// a collision only the fixture has: the real near end is on the Mac, which is not the sandbox
/// every other socket here lives in, and macOS's ephemeral range starts at 49152. Every other
/// socket in these tests is bound to, or connects from, 127.0.0.1, so 127.0.0.2 is the Mac's own
/// address as the real one is. Where the kernel routes only 127.0.0.1 (macOS), it falls back.
///
/// **One address per test, named by the caller** (SKEIN-1905). Each test is its own Mac, with a
/// home of its own, so neither knows the near end the other's skein picked, and the pick is a hash
/// of the far machine's port, which is a different port-0 listener on every run. On one shared
/// address the two SSH tests ask for the same port about once in 2,000 runs while both tunnels are
/// open, and the second stand-in cannot hold it: "Address already in use". The real Macs could not
/// collide, being two machines.
fn the_macs_loopback(own: &'static str) -> &'static str {
    match std::net::TcpListener::bind((own, 0)) {
        Ok(_) => own,
        Err(_) => "127.0.0.1",
    }
}

/// A listener on `host` whose port no tunnel can be given: one outside
/// `FIRST_LOCAL..FIRST_LOCAL + LOCALS` (SKEIN-1905). A port-0 bind on the Mac's address is taken
/// from the ephemeral range, which contains that one, so a stand-in warden held there for the
/// whole test could sit on the very port its own skein then picks for the tunnel, and the
/// stand-in tunnel could not hold it. Ports refused on the way are held until one is found, so the
/// kernel cannot hand the same one back.
fn a_listener_no_tunnel_wants(host: &str) -> std::net::TcpListener {
    use skein::machine::tunnel::{FIRST_LOCAL, LOCALS};
    let mut refused = Vec::new();
    loop {
        let listener = std::net::TcpListener::bind((host, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        if !(FIRST_LOCAL..FIRST_LOCAL + LOCALS).contains(&port) {
            return listener;
        }
        refused.push(listener);
    }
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
    // No warden listens there, so the person is given the line; it is also where the tunnel's
    // near end is looked for.
    let mac = the_macs_loopback("127.0.0.2");
    let (_max, max) = machine_asking(&max_home, "m3-max", None, &format!("{mac}:1"));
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
            .contains(&format!("{mac}:1")),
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
    let tunnel = forward(mac, local, port.clone());
    assert!(up(&max), "the tunnel did not read up once it was open");
    let (status, raw) = post_json(&max, "/api/machine/pair/join", &ask);
    assert_eq!(status, 200, "{raw}");

    let (_, on_max) = http_get(&max, "/api/machine/peers");
    let peer = &json_body(&on_max)["peers"][0];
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

    // Something else answers at the tunnel's near end: mini-01's records, with a
    // certificate of its own. The pin refuses it through the tunnel as it would at an address.
    let fake_mini = impostor_of(&mini_home, "ssh-fake-mini");
    let _fake = machine(&fake_mini, "mini-01", Some("127.0.0.1:0"));
    let _wrong = forward(mac, local, machine_port(&fake_mini));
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

    // Forgotten with no warden to ask: the person is given the line that ends their ssh, with why
    // and what declining costs (SKEIN-1794, `docs/decisions/warden-audits-and-observes.md`).
    let mini_id = fleet_id(&mini_home);
    let (status, gone) = http_delete(&max, &format!("/api/machine/peers/{mini_id}"));
    assert_eq!(status, 200, "{gone}");
    let prompt = &json_body(&gone)["tunnel"]["prompt"];
    assert_eq!(
        prompt["command"],
        format!("pkill -f '^([^ ]*/)?ssh .*-L 127\\.0\\.0\\.1:{local}:127\\.0\\.0\\.1:{far} '")
            .as_str(),
        "{gone}"
    );
    for part in ["why", "if_declined"] {
        assert!(
            prompt[part].as_str().unwrap_or("").contains("mini-01"),
            "the prompt says nothing under {part}: {gone}"
        );
    }
    assert!(
        prompt["warden_said"]
            .as_str()
            .unwrap_or("")
            .contains(&format!("{mac}:1")),
        "the prompt does not say the warden was asked first: {gone}"
    );
}

/// **A job and a repo's first question reach a machine paired through SSH**, through its tunnel's
/// near end as its status does: each is answered by that machine's own refusal, with its two
/// switches off. The job is filed as a box's wrapper files one and sent by the server's own queue.
///
/// What would make it fail: `machine::call::Link` dialling the peer's `address`, which for this
/// peer is the `ssh://` text (both then say mini-01 did not answer).
#[test]
fn a_job_and_a_repos_first_question_go_through_the_tunnel() {
    let (mini_home, max_home) = (token_home("ssh-job-mini"), token_home("ssh-job-max"));
    std::fs::write(
        mini_home.join("config.json"),
        r#"{"takes_jobs":false,"holds_repos":false}"#,
    )
    .unwrap();
    std::fs::write(
        max_home.join("repos.json"),
        serde_json::json!([{"id": "web", "source": "https://example.invalid/acme/web.git",
            "store": max_home.join("store/web"), "jobs_may_leave": true}])
        .to_string(),
    )
    .unwrap();
    let (_mini, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let mac = the_macs_loopback("127.0.0.4");
    let (_max, max) = machine_asking(&max_home, "m3-max", None, &format!("{mac}:1"));
    let port = machine_port(&mini_home);
    let far = port.rsplit(':').next().unwrap();
    let typed = format!("ssh://agent@mini-01.example.net/{far}");
    let (_, offered) = post_json(
        &mini,
        "/api/machine/pair/offer",
        &serde_json::json!({ "address": "mini-01.example.net" }),
    );
    let ask = serde_json::json!({
        "address": typed, "code": json_body(&offered)["code"].as_str().unwrap()
    });
    let (_, raw) = post_json(&max, "/api/machine/pair/join", &ask);
    let line = json_body(&raw)["tunnel"]["command"]
        .as_str()
        .unwrap()
        .to_string();
    let _tunnel = forward(mac, local_port_in(&line), port.clone());
    let (status, raw) = post_json(&max, "/api/machine/pair/join", &ask);
    assert_eq!(status, 200, "{raw}");

    let (status, raw) = post_json(
        &max,
        "/api/repos/web/move-to-machine",
        &serde_json::json!({ "machine": "mini-01" }),
    );
    assert_eq!(status, 409, "{raw}");
    assert!(
        raw.contains("mini-01 is set to hold no repos"),
        "the repo's first question was not answered by mini-01: {raw}"
    );

    let fleet = fleet_root_in(&max_home);
    let tree = fleet.join("web-main/tree");
    std::fs::create_dir_all(&tree).unwrap();
    std::fs::write(tree.join("a.rs"), "\n").unwrap();
    let drop = fleet.join(".skein/jobs/requests/web-main");
    std::fs::create_dir_all(&drop).unwrap();
    std::fs::write(drop.join("j-1.files"), b"a.rs\0").unwrap();
    // Its wrapper is this test's process, so the job stays while the test runs.
    let request = serde_json::json!({
        "id": "j-1", "argv": ["true"], "cwd": tree, "top": tree, "pid": std::process::id(),
        "state": "waiting", "on": "mini-01",
    });
    std::fs::write(drop.join("j-1.json"), request.to_string()).unwrap();
    let queue = skein::state::home::jobs_queue(max_home.path());
    let mut said = String::new();
    until("the job never came back from its send", || {
        said = skein::jobs::read_queue(&queue)
            .ok()
            .and_then(|q| q.jobs.into_iter().find(|j| j.id == "j-1"))
            .map(|j| j.on_said)
            .unwrap_or_default();
        !said.is_empty()
    });
    assert_eq!(
        said,
        "mini-01 does not take jobs from other machines now; running here"
    );
}

/// **Every job and repo route refuses a paired machine that speaks another protocol, or does not
/// say which it speaks, before the route runs; the status is still answered.**
///
/// What would make it fail: a route left out of `same_protocol`'s layer (its own answer to `{}`
/// comes back), or the hello put under it (a machine could not learn that the other's differs).
#[test]
fn a_machine_of_another_protocol_is_refused_on_every_job_and_repo_route() {
    use skein::machine::pair::{PROTOCOL, PROTOCOL_HEADER};
    use skein::{machine::repo, remotejob};
    let (mini_home, max_home) = (token_home("proto-mini"), token_home("proto-max"));
    let (_mini, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (_max, max) = machine(&max_home, "m3-max", None);
    let port = machine_port(&mini_home);
    pair_through_the_pages(&mini, &max, &port);
    let identity = max_home.join("private/machine");
    let other = format!("{PROTOCOL_HEADER}: {}\r\n", PROTOCOL + 1);
    let same = format!("{PROTOCOL_HEADER}: {PROTOCOL}\r\n");
    for path in [
        remotejob::OFFER_PATH,
        remotejob::SEND_PATH,
        remotejob::OUTPUT_PATH,
        remotejob::STOP_PATH,
        repo::ROOM_PATH,
        repo::SEND_PATH,
        repo::START_PATH,
    ] {
        for says in ["", other.as_str()] {
            let (status, raw) = machine_req_saying(&port, &identity, "POST", path, says, "{}");
            assert_eq!(status, 426, "{path} was served to {says:?}: {raw}");
            let older = match says {
                "" => "the machine asking it",
                _ => "mini-01",
            };
            let told = format!(
                "mini-01 runs a different skein from the machine asking it, so no job or repo goes \
                 between them until skein is updated on {older} too"
            );
            assert!(raw.contains(&told), "{raw}");
        }
        let (status, raw) = machine_req_saying(&port, &identity, "POST", path, &same, "{}");
        assert!(status != 426 && status != 0, "{path}: {raw}");
    }
    assert_eq!(
        hello_from(&port, &identity, &fleet_id(&max_home)).0,
        200,
        "a status was refused for its protocol"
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
    let mac = the_macs_loopback("127.0.0.3");
    let warden = a_listener_no_tunnel_wants(mac);
    let warden_port = warden.local_addr().unwrap().port();
    {
        let asked = asked.clone();
        let to = port.clone();
        std::thread::spawn(move || {
            let mut kept = std::collections::HashMap::new();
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
                        // `/v1/untunnel` ends the forward, as the real one ends its ssh; the pause
                        // lets the stand-in's listener let go of the port before the answer goes.
                        if text.starts_with("POST /v1/untunnel ") {
                            if let Some(stop) = kept.remove(&local) {
                                let stop: std::sync::Arc<std::sync::atomic::AtomicBool> = stop;
                                stop.store(true, std::sync::atomic::Ordering::SeqCst);
                                std::thread::sleep(Duration::from_millis(200));
                            }
                        } else {
                            kept.insert(local, forward(mac, local, to.clone()));
                        }
                    }
                }
                let reply = r#"{"ok":true,"said":"kept"}"#;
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
        .env("SKEIN_WARDEN", format!("{mac}:{warden_port}"))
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
    let asked_of_warden = asked.clone();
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
    let kept_line = tunnels[0].clone();
    let (_, rows) = http_get(&max, "/api/machine/tunnels");
    assert_eq!(json_body(&rows)[0]["up"], true, "{rows}");

    // Forgetting mini-01 tells it through the tunnel, and then the warden ends the tunnel
    // (SKEIN-1794). Closed first, the notice would find nothing at the near end and mini-01 would
    // not be told.
    let local = peers_on(&max)[0]["ssh"]["local_port"].as_u64().unwrap();
    let mini_id = fleet_id(&mini_home);
    let (status, gone) = http_delete(&max, &format!("/api/machine/peers/{mini_id}"));
    assert_eq!(status, 200, "{gone}");
    let gone = json_body(&gone);
    assert_eq!(
        gone["told"]["told"], "yes",
        "mini-01 did not hear it was forgotten before its tunnel closed: {gone}"
    );
    assert_eq!(
        peers_on(&mini),
        serde_json::json!([]),
        "mini-01 still lists m3-max"
    );
    let asked = asked_of_warden.lock().unwrap().clone();
    let ends: Vec<&String> = asked
        .iter()
        .filter(|a| a.starts_with("POST /v1/untunnel "))
        .collect();
    assert_eq!(
        ends.len(),
        1,
        "the warden was not asked to end the tunnel: {asked:?}"
    );
    let args = |asked: &str| -> serde_json::Value {
        let body = asked
            .split_once(" {")
            .map(|(_, b)| format!("{{{b}"))
            .unwrap_or_default();
        serde_json::from_str::<serde_json::Value>(&body).unwrap_or_default()["args"].clone()
    };
    assert!(args(ends[0]).is_array(), "{}", ends[0]);
    assert_eq!(
        args(ends[0]),
        args(&kept_line),
        "the line the warden was asked to end is not the one it was asked to keep"
    );
    assert_eq!(
        gone["tunnel"]["ended"], true,
        "the forget did not say the tunnel was ended: {gone}"
    );
    assert!(
        TcpStream::connect((mac, local as u16)).is_err(),
        "something still listens at the tunnel's near end"
    );
}

/// **A pairing's end takes the other machine's visiting boxes with it on the machine that did not end
/// it too**, whether that one is told or finds out at its next look, and what a skein stopped before
/// is taken up by the next.
///
/// Records with no box behind them, which is what a box never brought up leaves: removing a real one
/// is `destroy_box`'s.
///
/// What would make each part fail: `end_pairing` not waking `visiting-boxes` for a machine that ended
/// it from its side (the records stay a minute more, past the wait), or the look or the notice ending
/// the pairing some other way; `remove_unpaired` taking the boxes of a machine that is still paired.
#[test]
fn a_pairing_ended_by_the_other_machine_takes_its_visiting_boxes() {
    use skein::repos::visiting;
    let (mini_home, max_home) = (token_home("boxes-mini"), token_home("boxes-max"));
    let (_mini, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (_max, max) = machine(&max_home, "m3-max", None);
    let port = machine_port(&mini_home);
    pair_through_the_pages(&mini, &max, &port);
    let (mini_id, max_id) = (fleet_id(&mini_home), fleet_id(&max_home));
    let boxes = |home: &Scratch| visiting::all_or_why(home.path()).unwrap();
    let visits = |home: &Scratch, from: &str, name: &str| {
        visiting::ensure(home.path(), from, name, "web", "web-amber").unwrap();
    };

    // Told: m3-max forgets mini-01, where its jobs ran.
    visits(&mini_home, &max_id, "m3-max");
    let (status, gone) = http_delete(&max, &format!("/api/machine/peers/{mini_id}"));
    assert_eq!(status, 200, "{gone}");
    until("mini-01 was told, and keeps m3-max's box", || {
        boxes(&mini_home).is_empty()
    });

    // Found out: mini-01 has no address for m3-max.
    pair_through_the_pages(&mini, &max, &port);
    visits(&max_home, &mini_id, "mini-01");
    visits(&mini_home, &max_id, "m3-max");
    let (status, gone) = http_delete(&mini, &format!("/api/machine/peers/{max_id}"));
    assert_eq!(status, 200, "{gone}");
    assert_eq!(json_body(&gone)["told"]["told"], "no_address", "{gone}");
    assert_eq!(boxes(&mini_home), [], "the one that forgot keeps the box");
    until("m3-max found out, and keeps mini-01's box", || {
        boxes(&max_home).is_empty()
    });

    // Left by a skein that stopped in between, beside one of a machine that is paired.
    pair_through_the_pages(&mini, &max, &port);
    visits(&mini_home, &max_id, "m3-max");
    visits(&mini_home, "gone1111-x", "air");
    let said = {
        let _env = common::env_lock();
        let mut pins = common::env_pins();
        pins.set("SKEIN_HOME", mini_home.path())
            .set("SKEIN_FLEET_ROOT", fleet_root_in(&mini_home));
        skein::remotejob::remove_unpaired(mini_home.path()).unwrap()
    };
    assert!(said.len() == 1 && said[0].contains("air"), "{said:?}");
    assert_eq!(boxes(&mini_home).len(), 1);
    assert_eq!(boxes(&mini_home)[0].from_fleet, max_id);
}

/// **A machine that cannot read which machines are paired with it says so, and none of them forgets
/// it**; once it reads them again the pairing works as before.
///
/// What would make it fail: `admitted` taking a record it cannot read for one that names nobody (403,
/// and m3-max drops its pairing at the next look).
#[test]
fn a_machine_that_cannot_read_its_pairings_is_not_forgotten_by_the_others() {
    let (mini_home, max_home) = (token_home("unread-mini"), token_home("unread-max"));
    let (_mini, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (_max, max) = machine(&max_home, "m3-max", None);
    let port = machine_port(&mini_home);
    pair_through_the_pages(&mini, &max, &port);
    let max_id = fleet_id(&max_home);
    let record = mini_home.join("private/machine/peers.json");
    let whole = std::fs::read_to_string(&record).unwrap();
    std::fs::write(&record, "[{").unwrap();

    let missed = || {
        let row = peers_on(&max)[0].clone();
        row["heard"]["missed"].as_str().map(str::to_string)
    };
    until("m3-max does not say what is wrong on mini-01", || {
        assert_eq!(notes_on(&max), serde_json::json!([]), "forgotten for good");
        missed().is_some_and(|why| why.contains("cannot read which machines are paired with it"))
    });
    let identity = max_home.join("private/machine");
    let (status, raw) = hello_from(&port, &identity, &max_id);
    assert_eq!(status, 503, "{raw}");
    assert!(
        !raw.contains("peers.json"),
        "a path left the machine: {raw}"
    );

    std::fs::write(&record, whole).unwrap();
    until("the pairing did not come back", || {
        !peers_on(&max)[0].is_null() && missed().is_none()
    });
    assert_eq!(hello_from(&port, &identity, &max_id).0, 200);
}

/// **A machine given another name has it on the machines it is paired with too**, on the one that asks
/// it and on the one it asks.
///
/// What would make it fail: `heard_from` not taking the name in, either way it is heard.
#[test]
fn a_machine_given_another_name_has_it_on_the_others() {
    let (mini_home, max_home) = (token_home("name-mini"), token_home("name-max"));
    let (_mini, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (_max, max) = machine(&max_home, "m3-max", None);
    pair_through_the_pages(&mini, &max, &machine_port(&mini_home));
    for (home, name) in [(&mini_home, "studio"), (&max_home, "laptop")] {
        std::fs::write(fleet_root_in(home).join(".skein/machine-name"), name).unwrap();
    }
    until("m3-max calls it by its old name", || {
        peers_on(&max)[0]["name"] == "studio"
    });
    until("mini-01 calls it by its old name", || {
        peers_on(&mini)[0]["name"] == "laptop"
    });
}

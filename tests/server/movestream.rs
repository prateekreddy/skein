//! Moving a repo straight to a paired machine (SKEIN-1805, `docs/designs/move-a-repo.md` §1, §4
//! and §6): two real servers on loopback, paired through their cockpits, the target answering on a
//! machine port. The source's cockpit is asked to move a repo; the room is asked over the machine
//! port, the repo is stopped and packed by the real `skein send-repo`, streamed through
//! `machine::call`, imported there by the real import, and the two codes carried both ways.
//!
//! The repo has no boxes: each server has a fleet root of its own (the fleet id and the machine's
//! name live there), and a box's checkout must land at the path it had, so only a repo with no
//! boxes can move between them. What a box's move carries is tests/move_repo.rs's.
//!
//! # How each check was made to fail
//!
//! - `import_refusal`'s room check removed: "a target out of room refuses, and nothing stops here".
//! - its check for a repo already there removed: "a target that already holds the repo refuses …".
//! - its Holds check removed: "a target that holds no repos refuses …". The send route's own Holds
//!   check, removed, leaves it green: the import it runs refuses the stream for the same reason, so
//!   that early check only spares the bytes, and nothing here tells the two apart.
//! - `stop_command` signalling the command's pid and not its group, or not killing it after the
//!   grace: the bin's `cancel_stops_the_whole_command_and_kills_what_will_not_stop`.
//! - `run_command` waiting for the error stream to close: the bin's
//!   `a_move_ends_when_its_command_does`.
//! - `follow_machine_move` not calling `confirm_arrival` (the code not carried back): "a move to a
//!   paired machine lands …" fails on the source's record.
//! - `Sending::cancel` answering `true` without changing the state, so the stream goes on: "Cancel
//!   before the target has it whole …".

use super::pair::let_in;
use super::*;

/// The source's repo: a few files in its store, and one large enough that packing it and sending
/// it take long enough for a Cancel to arrive partway.
fn a_repo(home: &Scratch, id: &str, big: usize) {
    let store = home.join("repos").join(id).join("store/data");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("notes.md"), "x".repeat(3000)).unwrap();
    if big > 0 {
        std::fs::write(store.join("big.bin"), vec![b'b'; big]).unwrap();
    }
    std::fs::create_dir_all(home.join("rules")).unwrap();
    std::fs::write(
        home.join("rules").join(format!("{id}.jsonl")),
        "{\"rule\":\"repo-wide\"}\n",
    )
    .unwrap();
}

fn a_row(home: &Scratch, id: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "source": format!("https://example.invalid/acme/{id}.git"),
        "store": home.join("repos").join(id).join("store/data").to_string_lossy(),
    })
}

/// Start a server called `name` in `home`; `machine_port` as `pair.rs`'s `machine` takes it, and
/// `env` beside it.
fn mover(
    home: &Scratch,
    name: &str,
    machine_port: Option<&str>,
    env: &[(&str, &str)],
) -> (Kid, String) {
    let dot = fleet_root_in(home).join(".skein");
    std::fs::create_dir_all(&dot).unwrap();
    std::fs::write(dot.join("machine-name"), name).unwrap();
    let mut cmd = skein_server();
    cmd.env("SKEIN_HOME", home.path())
        .env("SKEIN_FLEET_ROOT", fleet_root_in(home))
        .env("SKEIN_WARDEN", "127.0.0.1:1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("SKEIN_MACHINE_ADDR")
        // A disk with room, unless a test pins its own below: both homes are temp directories on
        // the real disk, so unpinned the target measured the machine running the suite, and with
        // that disk nearly full a move this file expects to land was refused as "does not fit"
        // (SKEIN-1447: both moves failed with `$TMPDIR` on a tmpfs 90% full).
        .env(common::roomy_disk().0, common::roomy_disk().1)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    if let Some(at) = machine_port {
        let _ = std::fs::remove_file(home.join("private/machine/port"));
        cmd.env("SKEIN_MACHINE_ADDR", at);
        let_in(home);
    }
    let (child, addr) = serving(&mut cmd);
    (Kid(child), addr)
}

pub(super) fn port_of(home: &Scratch) -> String {
    let file = home.join("private/machine/port");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(port) = std::fs::read_to_string(&file) {
            return format!("127.0.0.1:{}", port.trim());
        }
        assert!(
            Instant::now() < deadline,
            "the target never answered other machines"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub(super) fn post(addr: &str, path: &str, body: serde_json::Value) -> (u16, String) {
    http_post(
        addr,
        path,
        "Content-Type: application/json\r\n",
        body.to_string().as_bytes(),
    )
}

pub(super) fn body_of(raw: &str) -> &str {
    raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("")
}

pub(super) fn json_of(raw: &str) -> serde_json::Value {
    serde_json::from_str(body_of(raw)).unwrap_or(serde_json::Value::Null)
}

/// The reason a refusal gives.
pub(super) fn why_of(raw: &str) -> String {
    json_of(raw)["error"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The repo's row as `addr`'s server serves it, or null.
pub(super) fn row_on(addr: &str, id: &str) -> serde_json::Value {
    let (status, raw) = http_get(addr, "/api/repos");
    assert_eq!(status, 200, "{raw}");
    json_of(&raw)
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == id).cloned())
        .unwrap_or(serde_json::Value::Null)
}

/// The move's progress until it reads one of `stages`, for up to `secs`.
pub(super) fn progress_until(
    addr: &str,
    id: &str,
    stages: &[&str],
    secs: u64,
) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let (_, raw) = http_get(addr, &format!("/api/repos/{id}/move-progress"));
        let pr = json_of(&raw);
        if stages.iter().any(|s| pr["stage"] == *s) {
            return pr;
        }
        assert!(
            Instant::now() < deadline,
            "the move never reached {stages:?}: {pr}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Names in a directory, none when it is not there.
pub(super) fn names_in(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|e| {
            e.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Two servers, `from` holding repo `web` and `to` answering on a machine port, paired. `target`
/// prepares the target's home before it starts, and `env` is its environment.
struct Pair {
    from_home: Scratch,
    to_home: Scratch,
    from: String,
    to: String,
    _kids: (Kid, Kid),
}

fn paired(tag: &str, big: usize, target: impl FnOnce(&Scratch), env: &[(&str, &str)]) -> Pair {
    let (from_home, to_home) = (
        token_home(&format!("move-{tag}-from")),
        token_home(&format!("move-{tag}-to")),
    );
    a_repo(&from_home, "web", big);
    std::fs::write(
        from_home.join("repos.json"),
        serde_json::json!([a_row(&from_home, "web")]).to_string(),
    )
    .unwrap();
    std::fs::write(to_home.join("repos.json"), "[]").unwrap();
    target(&to_home);
    let (to_kid, to) = mover(&to_home, "mac-studio", Some("127.0.0.1:0"), env);
    let (from_kid, from) = mover(&from_home, "laptop", None, &[]);
    let port = port_of(&to_home);
    let (_, offered) = post(
        &to,
        "/api/machine/pair/offer",
        serde_json::json!({ "address": port }),
    );
    let code = json_of(&offered)["code"].as_str().unwrap().to_string();
    let (status, joined) = post(
        &from,
        "/api/machine/pair/join",
        serde_json::json!({ "address": port, "code": code }),
    );
    assert_eq!(status, 200, "{joined}");
    Pair {
        from_home,
        to_home,
        from,
        to,
        _kids: (to_kid, from_kid),
    }
}

/// Asking for the move: `(status, body)`.
fn move_it(p: &Pair) -> (u16, String) {
    let (status, raw) = post(
        &p.from,
        "/api/repos/web/move-to-machine",
        serde_json::json!({ "machine": "mac-studio" }),
    );
    (status, body_of(&raw).to_string())
}

/// A refusal: said in the dialog's words, and nothing has stopped or left here.
fn refused_with(p: &Pair, words: &str) {
    let (status, said) = move_it(p);
    assert_eq!(status, 409, "the move was not refused: {said}");
    assert!(said.contains(words), "it said {said:?}");
    let row = row_on(&p.from, "web");
    assert!(
        row["archived"] != true && row["moving"].is_null(),
        "a refused move stopped the repo here: {row}"
    );
    assert!(
        names_in(&p.from_home.join("moves")).is_empty(),
        "a refused move packed something"
    );
    let (_, raw) = http_get(&p.from, "/api/repos/web/move-progress");
    assert_eq!(body_of(&raw), "null", "a refused move started: {raw}");
}

/// **A move to a paired machine lands**: the repo arrives there checked and running, its files
/// there; here it reads moved to that machine, with the arrival recorded by the code carried back;
/// and no bundle is left on either side.
#[test]
fn a_move_to_a_paired_machine_lands_and_both_sides_record_it() {
    let p = paired("lands", 0, |_| {}, &[]);
    let (status, said) = move_it(&p);
    assert_eq!(status, 200, "{said}");
    let pr = progress_until(&p.from, "web", &["done", "failed", "cancelled"], 120);
    assert_eq!(pr["stage"], "done", "{pr}");
    assert_eq!(pr["to"], "mac-studio", "{pr}");
    assert!(
        pr["said"]
            .as_str()
            .unwrap()
            .starts_with("web is on mac-studio, checked and running there."),
        "{pr}"
    );

    let here = row_on(&p.from, "web");
    assert_eq!(here["archived"], true, "{here}");
    assert_eq!(
        here["moving"]["to"]["machine"], "mac-studio",
        "the source does not read moved to mac-studio: {here}"
    );
    assert_eq!(
        here["moving"]["arrived"], true,
        "the arrival code was not carried back: {here}"
    );

    let there = row_on(&p.to, "web");
    assert!(
        there["archived"] != true && there["arrival"].is_null(),
        "the target did not start it: {there}"
    );
    let notes = p.to_home.join("repos/web/store/data/notes.md");
    assert_eq!(std::fs::read_to_string(&notes).unwrap().len(), 3000);
    assert!(p.to_home.join("rules/web.jsonl").is_file());

    let left: Vec<String> = names_in(&p.from_home.join("moves"));
    assert!(left.is_empty(), "the bundle was left here: {left:?}");
    let left = names_in(&p.to_home.join(".skein-import-files"));
    assert!(left.is_empty(), "the stream was left there: {left:?}");
}

/// **A target out of room refuses, and nothing stops here.**
#[test]
fn a_target_out_of_room_refuses_and_nothing_stops_here() {
    // One MiB free there, and the repo is three.
    let p = paired("room", 3 << 20, |_| {}, &[("SKEIN_TEST_DISK", "100 99 1")]);
    refused_with(&p, "mac-studio has 1.0 MB free and web needs about");
}

/// **A target that already holds the repo refuses, and says to remove it there first.**
#[test]
fn a_target_that_already_holds_the_repo_refuses() {
    let p = paired(
        "holds-it",
        0,
        |to| {
            std::fs::write(
                to.join("repos.json"),
                serde_json::json!([a_row(to, "web")]).to_string(),
            )
            .unwrap();
        },
        &[],
    );
    refused_with(
        &p,
        "mac-studio already has a repo called web, so it was not moved",
    );
    assert_eq!(
        row_on(&p.to, "web")["archived"],
        serde_json::Value::Null,
        "the target's own web was touched"
    );
}

/// **A target whose Holds repos and boxes is off refuses**, in the switch's own words; and its
/// send route refuses a stream too, so a source that skipped the room still lands nothing there.
#[test]
fn a_target_that_holds_no_repos_refuses() {
    let p = paired(
        "holds-off",
        0,
        |to| {
            std::fs::write(
                to.join("config.json"),
                serde_json::json!({ "holds_repos": false }).to_string(),
            )
            .unwrap();
        },
        &[],
    );
    refused_with(
        &p,
        "mac-studio is set to hold no repos; turn on Holds repos and boxes in its Fleet page",
    );
    let home = p.from_home.path().to_path_buf();
    let peer = skein_peer(&home, "mac-studio");
    let bundle = p.from_home.join("not-a-bundle");
    std::fs::write(&bundle, b"anything").unwrap();
    let sending = skein::machine::repo::Sending::default();
    let sent = skein::machine::repo::send_bundle(&home, &peer, &bundle, &sending);
    let why = sent.expect_err("a stream was taken by a machine that holds no repos");
    assert!(why.contains("set to hold no repos"), "{why}");
    assert!(names_in(&p.to_home.join(".skein-import-files")).is_empty());
}

/// **Cancel while the bundle streams, before the target has it whole, leaves both sides as they
/// were**: the repo runs here again, unarchived with no move, nothing of the bundle is left here,
/// and the target holds no repo and none of the stream.
#[test]
fn cancel_before_the_target_has_it_whole_leaves_both_sides_as_they_were() {
    let p = paired("cancel", 96 << 20, |_| {}, &[]);
    let (status, said) = move_it(&p);
    assert_eq!(status, 200, "{said}");
    // Once it is streaming, which is the Cancel that has to stop the other machine's half too.
    let pr = progress_until(&p.from, "web", &["send", "check", "done", "failed"], 60);
    assert_eq!(
        pr["stage"], "send",
        "the stream was whole before it could be cancelled: {pr}"
    );
    let (status, raw) = post(&p.from, "/api/repos/web/move-cancel", serde_json::json!({}));
    assert_eq!(status, 200, "{raw}");
    let pr = progress_until(&p.from, "web", &["cancelled", "done", "failed"], 60);
    assert_eq!(pr["stage"], "cancelled", "{pr}");
    assert!(
        pr["said"]
            .as_str()
            .unwrap()
            .starts_with("web runs here again. Nothing was started on mac-studio."),
        "{pr}"
    );
    let here = row_on(&p.from, "web");
    assert!(
        here["archived"] != true && here["moving"].is_null(),
        "Cancel did not bring it back: {here}"
    );
    assert!(names_in(&p.from_home.join("moves")).is_empty());
    assert!(row_on(&p.to, "web").is_null(), "the target holds the repo");
    // The target discards a stream cut short as it notices; give it a moment.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !names_in(&p.to_home.join(".skein-import-files")).is_empty() {
        assert!(
            Instant::now() < deadline,
            "the target kept the stream: {:?}",
            names_in(&p.to_home.join(".skein-import-files"))
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!p.to_home.join("repos/web").exists());
}

/// The paired machine `name`, as the source recorded it.
fn skein_peer(home: &Path, name: &str) -> skein::machine::pair::Peer {
    skein::machine::call::peer_named(home, name).expect("paired")
}

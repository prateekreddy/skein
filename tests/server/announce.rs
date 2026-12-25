//! The fleet's disk, announced by a running server without anybody asking.

use super::*;

/// **A server that starts on a disk past the line tells the running box holding most of it**
/// (SKEIN-734), and not a stopped one that holds more, whose agent is not there to read it
/// (SKEIN-2077).
///
/// `announce` decides what is said and to whom; its own tests drive that and the loop's timer.
/// This is the other half: that the server runs the loop at all. The disk is pinned 1 MiB past the
/// line with `$SKEIN_TEST_DISK`, two boxes each hold more than that under the fleet root, the larger
/// with no session and the other with a session socket something listens on, and the real server is
/// started: the loop's first look is at once, so the running box's inbox gets a `fleet-disk` note
/// naming how much has to go.
///
/// What would make it fail: the server not starting the loop, the loop measuring anything but
/// `health::disk_health`, the note going anywhere but the box's own inbox, or the ranking counting
/// a stopped box, which then covers the overage alone.
#[test]
fn a_server_started_on_a_full_disk_tells_the_box_holding_it() {
    let home = token_home("announce");
    let held = fleet_root_in(&home).join("announce-it-main/home");
    std::fs::create_dir_all(&held).unwrap();
    std::fs::write(held.join("build.bin"), vec![1u8; 3 << 20]).unwrap();
    let sock = fleet_root_in(&home).join("announce-it-main/session.sock");
    let up = std::os::unix::net::UnixListener::bind(&sock).expect("a session socket");
    // Answered for the life of the test process: each look at which boxes run is a connection.
    std::thread::spawn(move || up.incoming().for_each(drop));
    let stopped = fleet_root_in(&home).join("announce-it-stopped/home");
    std::fs::create_dir_all(&stopped).unwrap();
    std::fs::write(stopped.join("build.bin"), vec![1u8; 9 << 20]).unwrap();

    let (child, _addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_TEST_DISK", "100000 85001 14999")
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env_remove("SKEIN_REGISTRY")
            .env_remove("SKEIN_SHARED")
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    );
    let _kid = Kid(child);

    let inbox = home.path().join("boxes/announce-it-main/inbox");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let note = loop {
        let found = std::fs::read_dir(&inbox)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .find(|text| text.contains("fleet-disk"));
        if let Some(text) = found {
            break text;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "thirty seconds on a disk past its line and nothing in {}: the server does not run the \
             announcement",
            inbox.display()
        );
        std::thread::sleep(std::time::Duration::from_millis(200));
    };
    assert!(
        note.contains("\"from\":\"skein\"") || note.contains("\"from\": \"skein\""),
        "the note is not from skein: {note}"
    );
    let unread = std::fs::read_dir(home.path().join("boxes/announce-it-stopped/inbox"))
        .into_iter()
        .flatten()
        .count();
    assert_eq!(unread, 0, "a stopped box was asked to clear storage");
}

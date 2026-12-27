//! What a server does while the fleet works: twenty running boxes, eight of them changing state
//! every three seconds, and a page open. What it does is counted, not timed (SKEIN-2125): reads,
//! forks and passes come to the same on a slow runner as on a fast one, and CPU does not.

use super::idle::{cpu_ticks, fleet, listen, turn_lines, BOXES, USER_HZ};
use super::*;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;

/// Boxes that change state, each every [`EACH`]: one after another, so that a row has moved at
/// every turn of the board.
const BUSY: usize = 8;
const EACH: Duration = Duration::from_secs(3);

const WARM: Duration = Duration::from_secs(20);
const WINDOW: Duration = Duration::from_secs(60);

/// Reads a minute. It makes 46,300, nearly all of them reading the fleet at each turn of the board:
/// once for the page, and again for the look at the boxes that a changed row wakes. One more
/// reading of the board a turn makes it 62,000, which is what this is here to refuse; halfway
/// leaves room for a few reads more a box.
const READS: f64 = 54_000.0;

/// Programs started a minute.
const FORKS: f64 = 15.0;

/// Passes a minute of any one loop: the shortest period is two seconds, and a pass more for what
/// wakes one early.
const PASSES: u64 = 36;

/// The boxes, and what each says of itself.
struct Boxes {
    home: PathBuf,
    names: Vec<String>,
}

impl Boxes {
    fn says(&self, i: usize, file: &str, said: serde_json::Value) {
        let dir = fleet_root_in(&self.home)
            .join(".skein/reports")
            .join(&self.names[i]);
        // Renamed into place, as a box's hooks do it, so no reader finds half of one.
        let whole = dir.join(format!(".{file}.whole"));
        std::fs::write(&whole, said.to_string()).unwrap();
        std::fs::rename(whole, dir.join(file)).unwrap();
    }

    fn turn(&self, i: usize, of: &str) {
        let now = chrono::Utc::now().to_rfc3339();
        self.says(
            i,
            "turn.json",
            serde_json::json!({"status": "waiting", "ts": now, "box": of}),
        );
    }

    /// Box `i`'s `n`th change of state, with a turn's lines in its conversation.
    fn moves_on(&self, i: usize, n: usize, payload: &str) {
        let now = chrono::Utc::now().to_rfc3339();
        let name = &self.names[i];
        let state = ["working", "permission", "working", "waiting"][n % 4];
        self.says(
            i,
            "mod.json",
            serde_json::json!({"box": name, "from": "mod", "shape": "attention-1", "state": state,
                "at": now, "seen": now, "session": format!("s-{i}")}),
        );
        self.turn(i, name);
        self.says(
            i,
            "session.json",
            serde_json::json!({"ts": now, "kind": "stop", "box": name,
                "lastMessage": format!("Step {n} done.")}),
        );
        let talk = format!("boxes/{name}/claude-projects/-boxes-{name}-tree/s-{i}.jsonl");
        let mut talk = std::fs::OpenOptions::new()
            .append(true)
            .open(self.home.join(talk))
            .unwrap();
        let lines = turn_lines(1_000_000 + n, &format!("s-{i}"), payload);
        talk.write_all(lines.as_bytes()).unwrap();
    }
}

/// How many passes each loop has made.
fn passes(addr: &str) -> BTreeMap<String, u64> {
    let (_, raw) = http_get(addr, "/api/reconcilers");
    let body = raw.split("\r\n\r\n").nth(1).unwrap();
    let said: serde_json::Value = serde_json::from_str(body.trim()).unwrap();
    let loops = said["reconcilers"].as_array().unwrap().iter();
    loops
        .map(|r| {
            let name = r["name"].as_str().unwrap().to_string();
            (name, r["runs"].as_u64().unwrap())
        })
        .collect()
}

/// The reads process `pid` has made, by the kernel's count.
fn reads(pid: u32) -> u64 {
    let io = std::fs::read_to_string(format!("/proc/{pid}/io")).unwrap();
    let count = io.lines().find_map(|l| l.strip_prefix("syscr: "));
    count.unwrap().parse().unwrap()
}

/// **A server with twenty boxes, eight of them at work, reads the fleet twice a turn and no more,
/// and what a change breaks is in the Inbox at once** (SKEIN-2125).
///
/// What would make it fail: another reading of the fleet on every turn, past [`READS`]; a program
/// started on each turn, past [`FORKS`]; a loop woken more often than the board turns, past
/// [`PASSES`]; or a changed row that no longer has the boxes looked at, so that the fault waits for
/// the look's own minute.
#[test]
fn a_server_with_busy_boxes_reads_the_fleet_twice_a_turn() {
    if !Path::new("/proc/self/io").exists() {
        skip("no /proc here, so the server's reads cannot be counted");
        return;
    }
    let home = token_home("busy");
    let boxes = Arc::new(Boxes {
        names: fleet(&home),
        home: home.path().to_path_buf(),
    });
    for (i, name) in boxes.names.iter().enumerate() {
        // Running, by the socket its session would answer on.
        let root = fleet_root_in(&home).join(name);
        let session = std::os::unix::net::UnixListener::bind(root.join("session.sock")).unwrap();
        std::thread::spawn(move || session.incoming().for_each(drop));
        boxes.says(
            i,
            "boot.json",
            serde_json::json!({"jq": true, "tmux": true, "shared_home": "linked",
                "agent_guide": "installed"}),
        );
    }
    let real_path = std::env::var("PATH").unwrap_or_default();
    common::counting_path(&home.join("bin"), &real_path);
    let spawned = home.join("spawned");
    std::fs::write(&spawned, "").unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_REAL_PATH", &real_path)
            .env("SKEIN_SPAWN_LOG", &spawned)
            .env(
                "PATH",
                format!("{}:{real_path}", home.join("bin").display()),
            )
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(home.join("server.out")).unwrap()),
    );
    let pid = child.id();
    let _kid = Kid(child);
    let stop = Arc::new(AtomicBool::new(false));
    let page = listen(&addr, stop.clone());
    let work = {
        let (boxes, stop) = (boxes.clone(), stop.clone());
        std::thread::spawn(move || {
            let payload = "y".repeat(20 * 1024);
            let began = Instant::now();
            for n in 0.. {
                if stop.load(Relaxed) {
                    return;
                }
                boxes.moves_on(n % BUSY, n / BUSY, &payload);
                let next = EACH / BUSY as u32 * (n as u32 + 1);
                std::thread::sleep(next.saturating_sub(began.elapsed()));
            }
        })
    };

    std::thread::sleep(WARM);
    let forks = || std::fs::read_to_string(&spawned).unwrap();
    let before = (passes(&addr), reads(pid), forks(), cpu_ticks(pid));
    let began = Instant::now();
    std::thread::sleep(WINDOW);
    let minutes = began.elapsed().as_secs_f64() / 60.0;
    let read = (reads(pid) - before.1) as f64 / minutes;
    let ticks = (cpu_ticks(pid) - before.3) as f64;
    let forked = forks()[before.2.len()..].to_string();
    let mut passed = passes(&addr);
    for (name, runs) in &mut passed {
        *runs -= before.0.get(name).copied().unwrap_or(0);
    }

    // A box of the still ones files its turn under another's name: a fault of the check of the
    // boxes, which a changed row alone has looked at before its minute is up.
    let still = BOXES - 1;
    boxes.turn(still, "another-box");
    let broke = Instant::now();
    let said = format!("so they are refused: {}", boxes.names[still]);
    let in_the_inbox = loop {
        if http_get(&addr, "/api/queue").1.contains(&said) {
            break Some(broke.elapsed());
        }
        if broke.elapsed() > Duration::from_secs(20) {
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    stop.store(true, Relaxed);
    work.join().unwrap();
    let streamed = page.join().unwrap();

    let report = format!(
        "busy-cost: {read:.0} reads a minute, {:.1}% of a core, {streamed} bytes streamed, the \
         fault in the Inbox after {in_the_inbox:?}, passes {passed:?}, started {:?}",
        ticks / USER_HZ / minutes / 60.0 * 100.0,
        forked.lines().collect::<Vec<_>>(),
    );
    eprintln!("{report}");
    assert!(in_the_inbox.is_some(), "the fault came late: {report}");
    assert!(
        passed["boxes-check"] >= 10,
        "a changed row has the boxes looked at too seldom: {report}"
    );
    let often: Vec<_> = passed.iter().filter(|(_, n)| **n > PASSES).collect();
    assert!(often.is_empty(), "{often:?} woke too often: {report}");
    let forked = forked.lines().count() as f64 / minutes;
    assert!(forked <= FORKS, "over {FORKS} forks a minute: {report}");
    assert!(read <= READS, "over {READS} reads a minute: {report}");
}

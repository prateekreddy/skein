//! What a server does while the fleet works: twenty running boxes, eight of them changing state
//! every three seconds, and a page open. What it does is counted, not timed (SKEIN-2125): reads,
//! forks and passes come to the same on a slow runner as on a fast one, and CPU does not.

use super::idle::{cpu_ticks, fleet, turn_lines, BOXES, USER_HZ};
use super::*;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// Boxes that change state, each every [`EACH`]: one after another, so that a row has moved at
/// every turn of the board.
const BUSY: usize = 8;
const EACH: Duration = Duration::from_secs(3);

const WARM: Duration = Duration::from_secs(20);
const WINDOW: Duration = Duration::from_secs(60);

/// Reads a minute. It makes 22,900, nearly all of them reading the fleet once at each turn of the
/// board, for the page and for the look at the boxes that a changed row wakes. A second reading a
/// turn, as when that look reads the fleet again for itself, costs 15,000 more and makes it 37,900,
/// which is what this is here to refuse; halfway leaves room for a few reads more a box.
const READS: f64 = 30_400.0;

/// Programs started a minute.
const FORKS: f64 = 15.0;

/// Passes a minute of any one loop: the shortest period is two seconds, and a pass more for what
/// wakes one early.
const PASSES: u64 = 36;

/// How long after a box's row says what is wrong with it the page's Inbox may say it. A turn of the
/// board is two seconds, so this is before the next.
const AFTER_ROW: Duration = Duration::from_secs(1);

/// Inboxes sent a minute. One a turn, 30, though a look follows every turn: what it finds here is
/// what it found before. Checks that list the boxes in the board's order send 60, the same faults
/// in another order each time.
const INBOXES: f64 = 45.0;

/// The minute's end, when nothing changes: long enough for eight turns of the board.
const QUIET: Duration = Duration::from_secs(16);

/// What a page has heard on its stream, and when each piece of it came.
#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Pieces>>);

#[derive(Default)]
struct Pieces {
    said: String,
    /// Where each piece ends in `said`, and when it came.
    ends: Vec<(usize, Instant)>,
}

impl Heard {
    /// Listen for as long as the server runs.
    fn on(addr: &str) -> Heard {
        let mut page = TcpStream::connect(addr).unwrap();
        let ask = format!(
            "GET /api/events HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {API_TOKEN}\r\n\r\n"
        );
        page.write_all(ask.as_bytes()).unwrap();
        let heard = Heard::default();
        let hears = heard.clone();
        std::thread::spawn(move || {
            let mut piece = vec![0u8; 256 * 1024];
            while let Ok(n @ 1..) = page.read(&mut piece) {
                let mut held = hears.0.lock().unwrap();
                held.said.push_str(&String::from_utf8_lossy(&piece[..n]));
                let end = held.said.len();
                held.ends.push((end, Instant::now()));
            }
        });
        heard
    }

    fn len(&self) -> usize {
        self.0.lock().unwrap().said.len()
    }

    /// How many Inboxes came after the first `from` bytes.
    fn inboxes(&self, from: usize) -> usize {
        let held = self.0.lock().unwrap();
        held.said[from..].matches("event: queue").count()
    }

    /// When `words` first came after the first `from` bytes, waited for up to twenty seconds.
    fn when(&self, words: &str, from: usize) -> Option<Instant> {
        let asked = Instant::now();
        while asked.elapsed() < Duration::from_secs(20) {
            {
                let held = self.0.lock().unwrap();
                if let Some(at) = held.said[from..].find(words) {
                    let ends = |(end, _): &&(usize, Instant)| *end > from + at;
                    return held.ends.iter().find(ends).map(|(_, at)| *at);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}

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

    fn engine(&self, i: usize, state: &str) {
        let now = chrono::Utc::now().to_rfc3339();
        self.says(
            i,
            "mod.json",
            serde_json::json!({"box": self.names[i], "from": "mod", "shape": "attention-1",
                "state": state, "at": now, "seen": now, "session": format!("s-{i}")}),
        );
    }

    /// Box `i`'s `n`th change of state, with a turn's lines in its conversation.
    fn moves_on(&self, i: usize, n: usize, payload: &str) {
        let now = chrono::Utc::now().to_rfc3339();
        let name = &self.names[i];
        self.engine(i, ["working", "permission", "working", "waiting"][n % 4]);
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

/// **A server with twenty boxes, eight of them at work, reads the fleet once a turn and no more,
/// and what a change breaks is in the page's Inbox before the next turn** (SKEIN-2125, SKEIN-2146).
///
/// What would make it fail: another reading of the fleet on every turn, past [`READS`]; a program
/// started on each turn, past [`FORKS`]; a loop woken more often than the board turns, past
/// [`PASSES`]; a changed row that no longer has the boxes looked at, or what the look finds sent
/// only with the next turn, past [`AFTER_ROW`]; or an Inbox sent again with nothing new in it.
#[test]
fn a_server_with_busy_boxes_reads_the_fleet_once_a_turn() {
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
    let page = Heard::on(&addr);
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
    let heard = page.len();
    let began = Instant::now();
    std::thread::sleep(WINDOW);
    let minutes = began.elapsed().as_secs_f64() / 60.0;
    let read = (reads(pid) - before.1) as f64 / minutes;
    let ticks = (cpu_ticks(pid) - before.3) as f64;
    let forked = forks()[before.2.len()..].to_string();
    let inboxes = page.inboxes(heard) as f64 / minutes;
    let streamed = page.len() - heard;
    let mut passed = passes(&addr);
    for (name, runs) in &mut passed {
        *runs -= before.0.get(name).copied().unwrap_or(0);
    }

    // A box of the still ones files its turn under another's name: a fault of the check of the
    // boxes, which a changed row alone has looked at before its minute is up.
    let still = BOXES - 1;
    let from = page.len();
    boxes.turn(still, "another-box");
    let row = page.when(r#""hook_health":"misfiled""#, from);
    let said = format!("so they are refused: {}", boxes.names[still]);
    let in_the_inbox = page.when(&said, from);
    let after_row = in_the_inbox
        .zip(row)
        .map(|(inbox, row)| inbox.saturating_duration_since(row));
    stop.store(true, Relaxed);
    work.join().unwrap();

    // Nothing changes now, once the last change has been told: each box has just said it waits, so
    // none is taken for one that has stopped reporting.
    for i in 0..BOXES {
        boxes.engine(i, "waiting");
    }
    std::thread::sleep(Duration::from_secs(5));
    let (quiet, looks) = (page.len(), passes(&addr)["boxes-check"]);
    std::thread::sleep(QUIET);
    let quiet = (page.inboxes(quiet), passes(&addr)["boxes-check"] - looks);

    let report = format!(
        "busy-cost: {read:.0} reads a minute, {:.1}% of a core, {streamed} bytes and \
         {inboxes:.0} Inboxes streamed, the fault in the Inbox {after_row:?} after its row, \
         Inboxes and looks with nothing changed {quiet:?}, passes {passed:?}, started {:?}",
        ticks / USER_HZ / minutes / 60.0 * 100.0,
        forked.lines().collect::<Vec<_>>(),
    );
    eprintln!("{report}");
    assert!(
        after_row.is_some_and(|after| after <= AFTER_ROW),
        "the fault came late: {report}"
    );
    assert!(
        quiet.0 == 0 && quiet.1 <= 1,
        "something was sent or looked at with nothing changed: {report}"
    );
    assert!(
        inboxes <= INBOXES,
        "over {INBOXES} Inboxes a minute: {report}"
    );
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

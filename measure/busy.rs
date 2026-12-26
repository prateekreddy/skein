//! What a server costs while twenty boxes run and eight of them change state every three seconds.

use super::idle::{fleet, turn_lines, BOXES, USER_HZ, cpu_ticks, listen, status_kb};
use super::*;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

const BUSY: usize = 8;

fn github(hits: Arc<std::sync::Mutex<std::collections::BTreeMap<String, u64>>>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = vec![0u8; 8192];
            let n = s.read(&mut buf).unwrap_or(0);
            let said = String::from_utf8_lossy(&buf[..n]).into_owned();
            let line = said.lines().next().unwrap_or("").to_string();
            *hits.lock().unwrap().entry(line).or_default() += 1;
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        }
    });
    at
}

fn io(pid: u32) -> std::collections::BTreeMap<String, u64> {
    std::fs::read_to_string(format!("/proc/{pid}/io"))
        .unwrap()
        .lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(": ")?;
            Some((k.to_string(), v.parse().ok()?))
        })
        .collect()
}

fn runs(addr: &str) -> std::collections::BTreeMap<String, u64> {
    let (_, raw) = http_get(addr, "/api/reconcilers");
    let v: serde_json::Value =
        serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap().trim()).unwrap();
    v["reconcilers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["name"].as_str().unwrap().to_string(),
                r["runs"].as_u64().unwrap(),
            )
        })
        .collect()
}

struct Boxes {
    home: PathBuf,
    root: PathBuf,
    names: Vec<String>,
}

impl Boxes {
    fn put(&self, i: usize, file: &str, body: String) {
        let dir = self.root.join(".skein/reports").join(&self.names[i]);
        let tmp = dir.join(format!(".{file}.tmp"));
        std::fs::write(&tmp, body).unwrap();
        std::fs::rename(tmp, dir.join(file)).unwrap();
    }

    fn engine(&self, i: usize, state: &str, at: &str) {
        let now = chrono::Utc::now().to_rfc3339();
        self.put(
            i,
            "mod.json",
            serde_json::json!({"box": self.names[i], "from": "mod", "shape": "attention-1",
                "state": state, "at": at, "seen": now, "session": format!("s-{i}")})
            .to_string(),
        );
    }

    fn step(&self, i: usize, n: usize, payload: &str) {
        let now = chrono::Utc::now().to_rfc3339();
        let name = &self.names[i];
        let state = ["working", "permission", "working", "waiting"][n % 4];
        self.engine(i, state, &now);
        let turn = if state == "working" { "working" } else { "waiting" };
        self.put(i, "turn.json", format!(r#"{{"status":"{turn}","ts":"{now}","box":"{name}"}}"#));
        self.put(i, "session.json", format!(
            r#"{{"ts":"{now}","kind":"stop","lastMessage":"Step {n} done.","box":"{name}"}}"#));
        let append = |path: PathBuf, text: String| {
            let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
            f.write_all(text.as_bytes()).unwrap();
        };
        append(
            self.root.join(".skein/reports").join(name).join("hook-log.jsonl"),
            format!("{{\"ts\":\"{now}\",\"hook\":\"Stop\"}}\n"),
        );
        append(
            self.home.join("boxes").join(name).join(format!(
                "claude-projects/-boxes-{name}-tree/s-{i}.jsonl")),
            turn_lines(1_000_000 + n, &format!("s-{i}"), payload),
        );
    }
}

fn secs(var: &str, or: u64) -> Duration {
    Duration::from_secs(std::env::var(var).ok().and_then(|v| v.parse().ok()).unwrap_or(or))
}

#[test]
fn a_server_with_busy_boxes() {
    let home = token_home("busy");
    let names = fleet(&home);
    let root = fleet_root_in(&home);
    std::fs::write(home.join("repos.json"), serde_json::json!([{"id": "idle",
        "source": "https://github.com/example/idle.git", "store": home.join("store")}]).to_string()).unwrap();
    let live = Arc::new(AtomicBool::new(true));
    for name in &names {
        let sock = root.join(name).join("session.sock");
        let l = UnixListener::bind(&sock).unwrap();
        std::thread::spawn(move || for s in l.incoming() { drop(s) });
        let claude = root.join(name).join("home/.claude");
        std::fs::create_dir_all(&claude).unwrap();
        let ms = chrono::Utc::now().timestamp_millis();
        std::fs::write(claude.join(".credentials.json"), serde_json::json!({"claudeAiOauth": {
            "accessToken": "skein-test-not-a-key", "refreshToken": "skein-test-not-a-key",
            "expiresAt": ms + 6 * 3_600_000, "refreshTokenExpiresAt": ms + 300 * 3_600_000}}).to_string()).unwrap();
        std::fs::write(root.join(".skein/reports").join(name).join("boot.json"),
            r#"{"jq":true,"tmux":true,"shared_home":"linked","agent_guide":"installed"}"#).unwrap();
    }
    let hits = Arc::new(std::sync::Mutex::new(Default::default()));
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", &root)
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_GITHUB_API", github(hits.clone()))
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(home.join("server.out")).unwrap()),
    );
    let pid = child.id();
    let _kid = Kid(child);
    let boxes = Arc::new(Boxes { home: home.path().to_path_buf(), root, names });
    let moves = Arc::new(AtomicU64::new(0));
    let writer = {
        let (live, boxes, moves) = (live.clone(), boxes.clone(), moves.clone());
        std::thread::spawn(move || {
            let payload = "y".repeat(20 * 1024);
            let began = Instant::now();
            let entered = chrono::Utc::now().to_rfc3339();
            let mut n = 0usize;
            while live.load(Relaxed) {
                // Eight boxes, each every three seconds: one every 375 ms.
                boxes.step(n % BUSY, n / BUSY, &payload);
                moves.fetch_add(1, Relaxed);
                if n % 54 == 0 {
                    for i in BUSY..BOXES {
                        boxes.engine(i, "waiting", &entered);
                    }
                }
                n += 1;
                let due = Duration::from_millis(375 * n as u64);
                std::thread::sleep(due.saturating_sub(began.elapsed()));
            }
        })
    };
    let stop = Arc::new(AtomicBool::new(false));
    let pages: Vec<_> = (0..secs("BUSY_PAGES", 1).as_secs())
        .map(|_| listen(&addr, stop.clone()))
        .collect();
    std::thread::sleep(secs("BUSY_WARM", 30));
    let running = {
        let (_, raw) = http_get(&addr, "/api/boxes");
        let v: serde_json::Value = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap().trim()).unwrap();
        v.as_array().or(v["boxes"].as_array()).unwrap().iter().map(|b| b["state"].as_str().unwrap_or("?").to_string()).collect::<Vec<_>>()
    };
    let at = std::env::var("BUSY_PID_FILE").ok();
    let (runs0, io0, cpu0, m0) = (runs(&addr), io(pid), cpu_ticks(pid), moves.load(Relaxed));
    let hits0: std::collections::BTreeMap<String, u64> = hits.lock().unwrap().clone();
    if let Some(at) = &at {
        std::fs::write(at, pid.to_string()).unwrap();
    }
    let began = Instant::now();
    std::thread::sleep(secs("BUSY_WINDOW", 60));
    let took = began.elapsed().as_secs_f64();
    let (cpu1, io1, m1) = (cpu_ticks(pid), io(pid), moves.load(Relaxed));
    if let Some(at) = &at {
        std::fs::write(at, "done").unwrap();
    }
    let runs1 = runs(&addr);
    let hits1 = hits.lock().unwrap().clone();
    if std::env::var("BUSY_LATE").is_ok() {
        println!("PROBE {}", lateness(&boxes, &addr));
    }
    stop.store(true, Relaxed);
    live.store(false, Relaxed);
    writer.join().unwrap();
    let streamed: u64 = pages.into_iter().map(|p| p.join().unwrap()).sum();
    let per = 60.0 / took;
    let diff = |a: &std::collections::BTreeMap<String, u64>, b: &std::collections::BTreeMap<String, u64>| {
        b.iter().map(|(k, v)| (k.clone(), (*v - a.get(k).copied().unwrap_or(0)) as f64 * per))
            .filter(|(_, v)| *v > 0.0).collect::<std::collections::BTreeMap<_, _>>()
    };
    println!("BUSY {}", serde_json::json!({
        "cpu_pct": 100.0 * (cpu1 - cpu0) as f64 / USER_HZ / took,
        "moves_min": (m1 - m0) as f64 * per, "io_min": diff(&io0, &io1),
        "runs_min": diff(&runs0, &runs1), "github_min": diff(&hits0, &hits1),
        "rss_mb": status_kb(pid, "VmRSS") / 1024, "streamed": streamed, "states": running,
    }));
}

/// Everything the stream says, with when each piece arrived.
fn hear(addr: &str, heard: Arc<std::sync::Mutex<(String, Vec<(usize, Instant)>)>>) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.write_all(format!("GET /api/events HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {API_TOKEN}\r\n\r\n").as_bytes()).unwrap();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 256 * 1024];
        while let Ok(n) = s.read(&mut buf) {
            if n == 0 { return; }
            let mut h = heard.lock().unwrap();
            h.0.push_str(&String::from_utf8_lossy(&buf[..n]));
            let at = h.0.len();
            h.1.push((at, Instant::now()));
        }
    });
}

/// How long after the write a fault of one box is in the board's event and in the Inbox's.
fn lateness(boxes: &Boxes, addr: &str) -> serde_json::Value {
    let heard = Arc::new(std::sync::Mutex::new((String::new(), Vec::new())));
    hear(addr, heard.clone());
    std::thread::sleep(Duration::from_secs(5));
    let i = BOXES - 1;
    let turn = |of: &str| {
        let now = chrono::Utc::now().to_rfc3339();
        boxes.put(i, "turn.json", format!(r#"{{"status":"waiting","ts":"{now}","box":"{of}"}}"#));
    };
    let (mut board, mut inbox) = (Vec::new(), Vec::new());
    for trial in 0..28u64 {
        let from = heard.lock().unwrap().0.len();
        let wrote = Instant::now();
        turn("another-box");
        let when = |marks: &str| {
            let end = Instant::now() + Duration::from_secs(70);
            while Instant::now() < end {
                {
                    let h = heard.lock().unwrap();
                    if let Some(p) = h.0[from..].find(marks) {
                        let p = from + p;
                        let at = h.1.iter().find(|(end, _)| *end > p).unwrap().1;
                        return at.saturating_duration_since(wrote).as_millis() as i64;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            -1
        };
        board.push(when(r#""hook_health":"misfiled""#));
        inbox.push(when("so they are refused: "));
        turn(&boxes.names[i]);
        // Another moment of the board's two seconds each time.
        std::thread::sleep(Duration::from_millis(6000 + if trial < 13 { 143 * trial } else { 8 * (trial - 13) }));
    }
    board.sort();
    inbox.sort();
    serde_json::json!({"board_ms": board, "inbox_ms": inbox})
}

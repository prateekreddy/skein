//! What a server costs while nobody asks it anything: a fleet of [`BOXES`] boxes with conversations
//! the size real ones reach, three pages holding the event stream open, three boxes at work, and the
//! server's CPU and memory read from `/proc` over five minutes, and held to a budget (SKEIN-2022).
//!
//! A board tick, a health report and a usage pass each cost something no fork count sees: what
//! they read, parse and keep. `tests/board_cost.rs` counts the forks a tick makes; this counts what
//! the whole server spends, every timer at once, the way the owner's machine meets it.

use super::*;

/// Boxes in the fleet: about the owner's (19 on 2026-12-22).
pub(super) const BOXES: usize = 20;

/// How long the server is given to start and finish its first passes (the usage reading among them,
/// whose first pass runs at start) before the measured minute begins.
const WARM: Duration = Duration::from_secs(25);

/// The measured window. Five minutes, because memory that grows does so in steps of a megabyte
/// or two a minute, which a shorter window cannot tell from a settling heap.
const WINDOW: Duration = Duration::from_secs(300);

/// How far into the window the heap is taken as settled: the first passes' and the first ticks'
/// allocations are made by then (on CI, 12 MB of the first minute, whatever the allocator).
const SETTLED: Duration = Duration::from_secs(60);

/// What an idle server may spend, averaged over [`WINDOW`]: a share of one core. A debug build
/// over this fixture measured 4-5% on GitHub's runner (SKEIN-2022).
const CPU_BUDGET: f64 = 15.0;

/// How much RSS may grow from [`SETTLED`] to the end of the window, in MB. Measured on GitHub's
/// runner from minute one to minute five: 0.7 MB with two malloc heaps, 8.4 MB with glibc's
/// default of eight a core, the growth that took the owner's server to 3.8 GB (SKEIN-2022).
const RSS_GROWTH_BUDGET: f64 = 3.0;

/// The highest RSS an idle server may reach, in MB: 66-87 MB measured.
const PEAK_RSS_BUDGET: f64 = 150.0;

/// The kernel's clock ticks per second for `/proc/<pid>/stat` times: `USER_HZ`, fixed at 100 on
/// Linux whatever the kernel's own `HZ`.
pub(super) const USER_HZ: f64 = 100.0;

/// One transcript line of each kind a conversation is made of, with ids from `n`. A tool's output
/// is most of a real conversation's bytes, so most lines carry `payload`.
pub(super) fn turn_lines(n: usize, session: &str, payload: &str) -> String {
    let ts = "2026-12-21T12:00:00.000Z";
    format!(
        "{{\"type\":\"user\",\"isSidechain\":false,\"promptId\":\"p-{p}\",\"timestamp\":\"{ts}\",\
         \"sessionId\":\"{session}\",\"uuid\":\"u-{n}\",\"message\":{{\"role\":\"user\",\
         \"content\":\"carry on with step {n}\"}}}}\n\
         {{\"type\":\"assistant\",\"timestamp\":\"{ts}\",\"requestId\":\"req_{n}\",\
         \"sessionId\":\"{session}\",\"uuid\":\"a-{n}\",\"message\":{{\"id\":\"msg_{n}\",\
         \"model\":\"claude-opus-5\",\"role\":\"assistant\",\"content\":[{{\"type\":\"tool_use\",\
         \"id\":\"toolu_{n}\",\"name\":\"Bash\",\"input\":{{\"command\":\"cargo test\"}}}}],\
         \"usage\":{{\"input_tokens\":3,\"output_tokens\":120,\"cache_read_input_tokens\":90000,\
         \"cache_creation_input_tokens\":400}}}}}}\n\
         {{\"type\":\"user\",\"isSidechain\":false,\"promptId\":\"p-{p}\",\"timestamp\":\"{ts}\",\
         \"sessionId\":\"{session}\",\"uuid\":\"r-{n}\",\"message\":{{\"role\":\"user\",\
         \"content\":[{{\"type\":\"tool_result\",\"tool_use_id\":\"toolu_{n}\",\
         \"content\":\"{payload}\"}}]}}}}\n",
        p = n / 8,
    )
}

/// A transcript of about `bytes`, written in one pass.
fn transcript(path: &Path, bytes: usize, payload: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let session = path.file_stem().unwrap().to_string_lossy().into_owned();
    let mut out = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let (mut n, mut written) = (0, 0);
    while written < bytes {
        let lines = turn_lines(n, &session, payload);
        out.write_all(lines.as_bytes()).unwrap();
        written += lines.len();
        n += 1;
    }
    out.flush().unwrap();
}

/// The fleet: placed boxes of one registered repo, each with its reports, a checkout to walk and
/// a conversation record. Four boxes hold a long conversation (120 MB, where the owner's reach a
/// gigabyte), the rest 8 MB; every box has three older sessions and a subagent's records.
pub(super) fn fleet(home: &Path) -> Vec<String> {
    let fleet_root = fleet_root_in(home);
    let store = home.join("store");
    std::fs::create_dir_all(store.join("status")).unwrap();
    std::fs::write(
        home.join("repos.json"),
        serde_json::json!([{"id": "idle", "source": "https://example.com/idle.git",
            "store": store}])
        .to_string(),
    )
    .unwrap();
    let payload = "x".repeat(20 * 1024);
    let now = chrono::Utc::now().to_rfc3339();
    let mut names = Vec::new();
    for i in 0..BOXES {
        let name = format!("idle-b{i}");
        std::fs::create_dir_all(home.join("places")).unwrap();
        std::fs::write(
            home.join(format!("places/{name}.json")),
            serde_json::json!({"sandbox": "skein-fleet", "ns_pid": 1,
                "home": format!("/boxes/{name}/home"), "tree": format!("/boxes/{name}/tree"),
                "sock": format!("/boxes/{name}/session.sock")})
            .to_string(),
        )
        .unwrap();
        let reports = fleet_root.join(".skein/reports").join(&name);
        std::fs::create_dir_all(&reports).unwrap();
        let write = |file: &str, body: String| std::fs::write(reports.join(file), body).unwrap();
        write(
            "registry.json",
            format!(r#"{{"branch":"feat/b{i}","lastSeen":"{now}"}}"#),
        );
        write(
            "turn.json",
            format!(r#"{{"status":"idle","ts":"{now}","box":"{name}"}}"#),
        );
        write(
            "session.json",
            format!(
                r#"{{"ts":"{now}","kind":"stop","lastMessage":"Done with step {i}.","box":"{name}"}}"#
            ),
        );
        write(
            "mod.json",
            serde_json::json!({"box": name, "from": "mod", "shape": "attention-1",
                "state": "idle", "at": now, "seen": now, "session": format!("s-{i}")})
            .to_string(),
        );
        write(
            "diff.json",
            r#"{"files":3,"insertions":40,"deletions":2}"#.to_string(),
        );
        write(
            "hook-log.jsonl",
            format!("{{\"ts\":\"{now}\",\"hook\":\"Stop\"}}\n").repeat(4000),
        );
        // The checkout the disk walk measures. `$SKEIN_IDLE_TREE_DIRS` makes it as big as a real
        // one, ten files a directory, for a try run that asks what a walk costs at the owner's
        // two million entries.
        let tree = fleet_root.join(&name).join("tree");
        let dirs = std::env::var("SKEIN_IDLE_TREE_DIRS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(20);
        for d in 0..dirs {
            let dir = tree.join(format!("src/m{d}"));
            std::fs::create_dir_all(&dir).unwrap();
            for f in 0..10 {
                let bytes = if d < 20 { 2048 } else { 0 };
                std::fs::write(dir.join(format!("f{f}.rs")), vec![b'x'; bytes]).unwrap();
            }
        }
        // And a build folder, the largest thing in a real checkout and the one the clean list
        // reads: cargo's incremental sessions, every one but the newest an old copy.
        let target = tree.join("target");
        std::fs::create_dir_all(target.join("debug/deps")).unwrap();
        std::fs::write(target.join(".rustc_info.json"), "{}").unwrap();
        for f in 0..2000 {
            std::fs::write(
                target.join(format!("debug/deps/dep{f}-0123456789abcdef.rmeta")),
                vec![b'r'; 4096],
            )
            .unwrap();
        }
        for session in 0..3 {
            build_session(&target, session);
        }
        let projects = home
            .join("boxes")
            .join(&name)
            .join("claude-projects")
            .join(format!("-boxes-{name}-tree"));
        let long = if i < 4 { 120 << 20 } else { 8 << 20 };
        transcript(&projects.join(format!("s-{i}.jsonl")), long, &payload);
        for old in 0..3 {
            transcript(
                &projects.join(format!("old-{i}-{old}.jsonl")),
                4 << 20,
                &payload,
            );
        }
        for agent in 0..10 {
            transcript(
                &projects.join(format!("s-{i}/subagents/agent-{agent}.jsonl")),
                200 << 10,
                &payload,
            );
        }
        names.push(name);
    }
    names
}

/// Incremental session `n` of the workspace crate in `target`, as cargo writes one per build.
fn build_session(target: &Path, n: usize) {
    let dir = target.join(format!(
        "debug/incremental/idle-0123456789abcdef/s-{n:08x}-0123456789abcdef"
    ));
    std::fs::create_dir_all(&dir).unwrap();
    for f in 0..300 {
        std::fs::write(dir.join(format!("q{f}.o")), vec![b'o'; 1024]).unwrap();
    }
}

/// `utime + stime + cutime + cstime` of `pid`, in clock ticks.
pub(super) fn cpu_ticks(pid: u32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let rest = &stat[stat.rfind(')').unwrap() + 2..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    fields[11..15]
        .iter()
        .map(|f| f.parse::<u64>().unwrap())
        .sum()
}

/// A `/proc/<pid>/status` figure in kB, such as `VmHWM`.
pub(super) fn status_kb(pid: u32, field: &str) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    status
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{field}:")))
        .and_then(|v| v.split_whitespace().next())
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| panic!("no {field} in /proc/{pid}/status"))
}

/// A page with the event stream open: the producer runs only while somebody listens. Read and
/// thrown away until `stop` is set.
pub(super) fn listen(
    addr: &str,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> std::thread::JoinHandle<u64> {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    s.write_all(
        format!(
            "GET /api/events HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {API_TOKEN}\r\n\r\n"
        )
        .as_bytes(),
    )
    .unwrap();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        let mut got = 0u64;
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            match s.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => got += n as u64,
                Err(_) => {}
            }
        }
        got
    })
}

/// When box `name`'s disk figure was measured, as its resource signal file says, or `None` before
/// the first tick writes it.
fn measured_at(home: &Path, name: &str) -> Option<String> {
    let text =
        std::fs::read_to_string(home.join("boxes").join(name).join("signals/resources.json"))
            .ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v["disk"]["measured_at"].as_str().map(str::to_string)
}

/// **What makes it fail:** the server's `few_heap_arenas` dropped, so glibc keeps eight malloc
/// heaps a core and RSS climbs about 2 MB a minute past the first; a timer that reads or walks
/// more than it did, past [`CPU_BUDGET`]; a pass that holds whole files, past [`PEAK_RSS_BUDGET`];
/// or one box's clean making the resource tick walk the whole fleet rather than that box, which the
/// box left alone sees as its disk figure measured again every minute.
#[test]
fn an_idle_server_over_a_working_fleet_spends_little_cpu_and_memory() {
    if !Path::new("/proc/self/stat").exists() {
        skip("no /proc here, so the server's CPU and memory cannot be read");
        return;
    }
    let home = token_home("idle");
    let built = Instant::now();
    let names = fleet(&home);
    // The first box holds more than it is allowed, so it is asked for disk all through, and what it
    // removes is measured at the next tick.
    let declared = home.join("declared").join(&names[0]);
    std::fs::create_dir_all(&declared).unwrap();
    std::fs::write(declared.join("disk"), "1m").unwrap();
    eprintln!(
        "idle-cost: fleet of {BOXES} boxes written in {:.1?}",
        built.elapsed()
    );

    let log = std::fs::File::create(home.join("server.out")).unwrap();
    let (child, addr) = serving(
        skein_server()
            .env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet_root_in(&home))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .stdout(Stdio::null())
            .stderr(log),
    );
    let pid = child.id();
    let _kid = Kid(child);
    if let Some(path) = std::env::var_os("SKEIN_IDLE_PID_FILE") {
        std::fs::write(path, pid.to_string()).unwrap();
    }
    // `$SKEIN_IDLE_PROCS` more processes on the machine, for a try run that asks how what reads
    // `/proc` grows with a fleet's thousands.
    let _crowd: Vec<Kid> = (0..std::env::var("SKEIN_IDLE_PROCS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0))
        .map(|_| {
            Kid(Command::new("sleep")
                .arg("3600")
                .stdin(Stdio::null())
                .spawn()
                .unwrap())
        })
        .collect();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    // Three pages, as an owner with the cockpit open on a laptop and a phone has.
    let pages: Vec<_> = (0..3).map(|_| listen(&addr, stop.clone())).collect();

    // Three boxes at work: a turn's lines appended to the conversation and the session's word
    // rewritten every two seconds, so the board moves as a working fleet's does.
    let working: Vec<String> = names.iter().take(3).cloned().collect();
    let fleet_root = fleet_root_in(&home);
    let payload = "y".repeat(20 * 1024);
    let mut step = 1_000_000;
    let work = |step: &mut usize| {
        for (i, name) in working.iter().enumerate() {
            let path = home
                .join("boxes")
                .join(name)
                .join(format!("claude-projects/-boxes-{name}-tree/s-{i}.jsonl"));
            let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
            f.write_all(turn_lines(*step, &format!("s-{i}"), &payload).as_bytes())
                .unwrap();
            std::fs::write(
                fleet_root.join(".skein/reports").join(name).join("session.json"),
                format!(
                    r#"{{"ts":"{}","kind":"stop","lastMessage":"Step {step} done.","box":"{name}"}}"#,
                    chrono::Utc::now().to_rfc3339()
                ),
            )
            .unwrap();
            // A build: a new incremental session, and the oldest gone.
            let target = fleet_root.join(name).join("tree/target");
            build_session(&target, *step);
            let incremental = target.join("debug/incremental/idle-0123456789abcdef");
            let mut sessions: Vec<_> = std::fs::read_dir(&incremental)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .collect();
            sessions.sort();
            if sessions.len() > 3 {
                std::fs::remove_dir_all(&sessions[0]).unwrap();
            }
            *step += 1;
        }
    };

    let warm_until = Instant::now() + WARM;
    while Instant::now() < warm_until {
        work(&mut step);
        std::thread::sleep(Duration::from_secs(2));
    }
    let before = cpu_ticks(pid);
    let rss_before = status_kb(pid, "VmRSS");
    let began = Instant::now();
    // `$SKEIN_IDLE_WINDOW_SECS` lengthens the window for a longer look, as a try run takes one.
    let length = std::env::var("SKEIN_IDLE_WINDOW_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .map_or(WINDOW, Duration::from_secs);
    let mut series: Vec<String> = Vec::new();
    let mut settled_mb: Option<f64> = None;
    let mut said = Instant::now();
    let mut ticks_said = before;
    // When the disk figure in each box's signal file was measured, every value the window saw: for
    // one box at work, which removes an old build session every two seconds, and one left alone.
    let (busy, still) = (&names[0], &names[BOXES - 1]);
    let mut measured: [std::collections::BTreeSet<String>; 2] = Default::default();
    while began.elapsed() < length {
        work(&mut step);
        std::thread::sleep(Duration::from_secs(2));
        for (seen, name) in measured.iter_mut().zip([busy, still]) {
            seen.extend(measured_at(&home, name));
        }
        if settled_mb.is_none() && began.elapsed() >= SETTLED {
            settled_mb = Some(status_kb(pid, "VmRSS") as f64 / 1024.0);
        }
        if said.elapsed() >= Duration::from_secs(30) {
            let now = cpu_ticks(pid);
            series.push(format!(
                "at {:.0} s, {:.1}% of a core over the last {:.0} s, RSS {:.1} MB",
                began.elapsed().as_secs_f64(),
                (now - ticks_said) as f64 / USER_HZ * 100.0 / said.elapsed().as_secs_f64(),
                said.elapsed().as_secs_f64(),
                status_kb(pid, "VmRSS") as f64 / 1024.0
            ));
            said = Instant::now();
            ticks_said = now;
        }
    }
    let spent = (cpu_ticks(pid) - before) as f64 / USER_HZ;
    let window = began.elapsed().as_secs_f64();
    let peak_mb = status_kb(pid, "VmHWM") as f64 / 1024.0;
    let rss_mb = status_kb(pid, "VmRSS") as f64 / 1024.0;
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let streamed: u64 = pages.into_iter().map(|p| p.join().unwrap()).sum();
    let (_, reconcilers) = http_get(&addr, "/api/reconcilers");
    if let Some(body) = reconcilers.split("\r\n\r\n").nth(1) {
        let v: serde_json::Value = serde_json::from_str(body.trim()).unwrap_or_default();
        for r in v["reconcilers"].as_array().into_iter().flatten() {
            eprintln!(
                "idle-cost: reconciler {} every {}s ran {} times, last {} .. {}",
                r["name"], r["every_secs"], r["runs"], r["last_started"], r["last_ended"]
            );
        }
    }
    let cpu = 100.0 * spent / window;
    let settled_mb = settled_mb.expect("the window is longer than the settling time");
    let report = format!(
        "idle-cost: {spent:.2} CPU seconds in {window:.0} s ({cpu:.1}% of a core), peak RSS \
         {peak_mb:.0} MB, RSS {:.0} MB at the window's start, {settled_mb:.1} MB at {} s and \
         {rss_mb:.1} MB at its end, {streamed} bytes streamed to the pages",
        rss_before as f64 / 1024.0,
        SETTLED.as_secs(),
    );
    eprintln!("{report}");
    if let Some(path) = std::env::var_os("SKEIN_IDLE_REPORT") {
        std::fs::write(path, format!("{report}\n{}\n", series.join("\n"))).unwrap();
    }
    assert!(
        streamed > 0,
        "the page's stream carried nothing, so the producer may not have run: {report}"
    );
    let grew = rss_mb - settled_mb;
    assert!(
        grew <= RSS_GROWTH_BUDGET,
        "an idle server's memory grew {grew:.1} MB in {:.0} s after it settled, over the \
         {RSS_GROWTH_BUDGET} MB budget, which at that rate is gigabytes a day: {report}\n{}",
        window - SETTLED.as_secs_f64(),
        series.join("\n")
    );
    // A box asked for disk that removed something it was listed with is walked again on the next
    // resource tick, alone; the rest of the fleet keeps the walk the five-minute gate made. The
    // window is five minutes after the server's own first walk, so the box left alone may see that
    // walk and its one refresh.
    let [busy_at, still_at] = &measured;
    assert!(
        busy_at.difference(still_at).next().is_some(),
        "box {busy} is asked for disk and removes old build sessions, and its disk figure was \
         measured only with the fleet's, at {busy_at:?}, in {window:.0} s: {report}"
    );
    assert!(
        still_at.len() <= 2,
        "box {still} changed nothing, and its disk figure was measured at {still_at:?} in \
         {window:.0} s: the whole fleet is walked whenever one box cleans, which is 5-10 s of a \
         core a minute on a fleet of two million entries (SKEIN-2029): {report}"
    );
    assert!(
        cpu <= CPU_BUDGET,
        "an idle server spent {cpu:.1}% of a core, over the {CPU_BUDGET}% budget: {report}\n{}",
        series.join("\n")
    );
    assert!(
        peak_mb <= PEAK_RSS_BUDGET,
        "an idle server's RSS peaked at {peak_mb:.0} MB, over the {PEAK_RSS_BUDGET} MB budget: \
         {report}"
    );
}

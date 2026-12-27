//! What a person is told of each fault of skein's own environment, on every surface that says it:
//! the health report, which `/api/health` serves as it is, the Inbox (`queue::who_needs_you`) and
//! `skein doctor` (SKEIN-2119).
//!
//! Each case plants one fault in a fleet made for it. `tests/data/health_table.txt` holds, for
//! each, the checks that say something else than in the fleet with no fault: the check's level, its
//! words, what would clear it and what leaving it costs; the Inbox's line when it lists one; and
//! doctor's mark, with `same words` when doctor gives the report's. What the warden's line says is
//! in `src/health/sandbox.rs`: skein remembers its answer for longer than a case lasts.
//!
//! `SKEIN_HEALTH_TABLE=print` prints the table as this build says it.

#![cfg(target_os = "linux")]

mod common;

use common::Scratch;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The fleet a case plants its fault in.
struct Fleet {
    dir: Scratch,
    pins: common::EnvPins,
    /// The PATH doctor is run with, when it is not this process's.
    doctors_path: Option<PathBuf>,
}

impl Fleet {
    fn home(&self) -> PathBuf {
        self.dir.path().join("skein")
    }
    fn root(&self) -> PathBuf {
        self.dir.path().join("fleet")
    }
    fn store(&self) -> PathBuf {
        self.home().join("repos/app/store/data")
    }

    /// A box of repo `app` that runs, as far as skein can tell: placed at this process. It has
    /// reported a turn, so nothing is said of its probes.
    fn running(&self, name: &str, ceiling: &str) {
        let stat = fs::read_to_string("/proc/self/stat").unwrap();
        let start = stat[stat.rfind(')').unwrap() + 2..].split(' ').nth(19);
        skein::place::record_place(
            name,
            &skein::place::PlaceRecord {
                sandbox: skein::place::fleet_sandbox(),
                ns_pid: std::process::id(),
                generation: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                    .unwrap()
                    .trim()
                    .into(),
                ns_start: start.unwrap().parse().unwrap(),
                home: format!("{}/{name}/home", self.root().display()),
                tree: format!("{}/{name}/tree", self.root().display()),
                sock: format!("{}/{name}/session.sock", self.root().display()),
                ceiling: ceiling.into(),
                ..Default::default()
            },
        )
        .unwrap();
        self.report(
            name,
            skein::reports::TURN,
            serde_json::json!({"box": name, "state": "idle", "ts": ago(5)}),
        );
    }

    fn report(&self, name: &str, file: &str, said: serde_json::Value) {
        write(&skein::reports::report(name, file), &said.to_string());
    }

    /// A login of Claude's in the fleet's shared home, whose refresh token lasts `days` more and
    /// whose access token was last got `got` days ago.
    fn login(&self, days: i64, got: i64) {
        let at = |d: i64| (chrono::Utc::now() + chrono::Duration::days(d)).timestamp_millis();
        write(
            &self
                .home()
                .join("private/fleet-home/.claude/.credentials.json"),
            &serde_json::json!({"claudeAiOauth": {"accessToken": "a", "refreshToken": "r",
                "scopes": ["user:inference"], "expiresAt": at(-got),
                "refreshTokenExpiresAt": at(days)}})
            .to_string(),
        );
    }
}

fn ago(secs: i64) -> String {
    (chrono::Utc::now() - chrono::Duration::seconds(secs))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn write(at: &Path, text: &str) {
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    fs::write(at, text).unwrap();
}

/// A port that answers every request with `answer` for as long as the test runs.
fn answering(answer: &'static str) -> String {
    let at = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = at.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for mut conn in at.incoming().flatten() {
            let _ = conn.read(&mut [0u8; 4096]);
            let _ = conn.write_all(answer.as_bytes());
        }
    });
    addr
}

type Plant = fn(&mut Fleet);

/// Each fault, and how it is planted. The first is the fleet with none.
const CASES: &[(&str, Plant)] = &[
    ("no fault", |_| {}),
    // Only for doctor, which is a process of its own: every thread here shares one PATH.
    ("git is not installed", |f| {
        let bin = f.dir.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        // Every program there is, but for git.
        let path = std::env::var("PATH").unwrap();
        for tool in path
            .split(':')
            .filter_map(|d| fs::read_dir(d).ok())
            .flatten()
        {
            let tool = tool.unwrap();
            if tool.file_name() != "git" {
                let _ = std::os::unix::fs::symlink(tool.path(), bin.join(tool.file_name()));
            }
        }
        f.doctors_path = Some(bin);
    }),
    ("GitHub cannot be reached", |f| {
        f.pins.set("SKEIN_GITHUB_REACH_URL", "http://127.0.0.1:1/");
    }),
    ("the GitHub broker does not answer", |f| {
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        write(
            &skein::ghbroker::listen_path(&f.home()),
            &format!("{port} {}\n", std::process::id()),
        );
        std::mem::forget(held);
    }),
    ("a box is to use a broker that is not running", |f| {
        f.running("app-a", "");
        let name = skein::util::Name::new("app-a").unwrap();
        skein::ghbroker::set_for(&f.home(), &name, true).unwrap();
    }),
    ("a repo has no store", |f| {
        fs::remove_dir_all(f.store()).unwrap();
    }),
    ("a repo's store cannot be looked at", |f| {
        fs::remove_dir_all(f.store()).unwrap();
        std::os::unix::fs::symlink("data", f.store()).unwrap();
    }),
    ("the repo list cannot be read", |f| {
        write(&f.home().join("repos.json"), "[ {");
        let _ = skein::repos::reread_repos();
    }),
    ("a repo's store is missing a probe and its mailbox", |f| {
        fs::remove_dir_all(f.store().join("mailbox")).unwrap();
        fs::remove_file(f.store().join("skein/bin/box-status.sh")).unwrap();
    }),
    ("a box has neither jq nor tmux", |f| {
        f.report(
            "app-a",
            skein::reports::BOOT,
            serde_json::json!({"ts": ago(60), "jq": false, "tmux": false}),
        );
    }),
    ("a running box has never reported", |f| {
        f.running("app-a", "");
        fs::remove_file(skein::reports::report("app-a", skein::reports::TURN)).unwrap();
    }),
    ("a running box started before the fleet had a plan", |f| {
        f.running("app-a", "uncapped no-limit-computed");
    }),
    ("a box lost processes for memory", |f| {
        let signals = skein::resource_signal::Signals {
            at: ago(5),
            notes: vec![skein::resource_signal::Note {
                kind: "oom-kill".into(),
                since: ago(60),
                crossing_id: format!("oom-kill-{}", chrono::Utc::now().timestamp_millis()),
                count: 2,
                ..Default::default()
            }],
            ..Default::default()
        };
        write(
            &skein::resource_signal::signal_path(
                &skein::state::boxes::root(&f.home()).join("app-a"),
            ),
            &serde_json::to_string(&signals).unwrap(),
        );
    }),
    ("the disk is past its line", |f| {
        f.pins.set("SKEIN_TEST_DISK", "100000 90000 10000");
    }),
    ("the disk is nearly full", |f| {
        f.pins.set("SKEIN_TEST_DISK", "100000 98000 2000");
    }),
    ("the stored disk share is not a size", |_| {
        skein::config::update_config(|c| {
            c.box_disk_max = "lots".into();
            Ok(())
        })
        .unwrap();
    }),
    ("the GitHub identities cannot be read", |f| {
        write(&f.home().join("identities.json"), "{ damaged");
    }),
    ("a repo's identity is gone", |f| {
        let mut repos = skein::repos::load_repos().unwrap();
        repos[0].identity = Some("work".into());
        skein::repos::save_repos(&repos).unwrap();
        write(&f.home().join("identities.json"), r#"{"identities":[]}"#);
    }),
    ("no identity is chosen for a repo", |_| {
        let mut repos = skein::repos::load_repos().unwrap();
        repos[0].source = "https://github.com/a/app".into();
        skein::repos::save_repos(&repos).unwrap();
    }),
    ("the proxy answers GitHub as the account", |f| {
        let proxy = answering(
            "HTTP/1.1 200 OK\r\nx-ratelimit-limit: 5000\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        f.pins
            .set("HTTPS_PROXY", format!("http://{proxy}"))
            .set("SKEIN_PROXY_PROBE_URL", "http://github.test/rate_limit");
    }),
    ("the proxy cannot be asked", |f| {
        f.pins
            .set("HTTPS_PROXY", "http://127.0.0.1:1")
            .set("SKEIN_PROXY_PROBE_URL", "http://github.test/rate_limit");
    }),
    ("the last start's repair failed", |f| {
        skein::state::server_start::write(
            &f.home(),
            &skein::state::server_start::StartRecord {
                pid: Some(1),
                fleet_repair: Some(skein::state::server_start::Repair {
                    ok: Some(false),
                    error: Some("the launcher could not be written".into()),
                }),
                ..Default::default()
            },
        )
        .unwrap();
    }),
    ("an approved package did not install", |f| {
        write(
            &f.home().join("substrate.json"),
            r#"{"apt":["figlet"],"npm":[]}"#,
        );
        write(
            &f.home().join("substrate-failed.json"),
            r#"[{"kind":"apt","name":"figlet","why":"no such package"}]"#,
        );
    }),
    ("a box will open on both of Claude Code's prompts", |f| {
        f.report(
            "app-a",
            skein::reports::BOOT,
            serde_json::json!({"ts": ago(60), "jq": true, "tmux": true, "agent_trust": "asks"}),
        );
        fs::create_dir_all(f.root().join("app-a/home/.claude")).unwrap();
    }),
    ("the fleet's login has died", |f| f.login(-2, 3)),
    ("the fleet's login was last renewed long ago", |f| {
        f.login(200, 60)
    }),
];

/// What one case is told, in the order of the report's own labels: `(check, what)`, then the
/// Inbox's rows no check made.
fn told(plant: Plant) -> Vec<(String, String)> {
    let dir = Scratch::temp("skein-health-table");
    let mut f = Fleet {
        dir,
        pins: common::env_pins(),
        doctors_path: None,
    };
    let (home, root) = (f.home(), f.root());
    let (disk, figures) = common::roomy_disk();
    f.pins
        .set("SKEIN_HOME", &home)
        .set("SKEIN_FLEET_ROOT", &root)
        .set("HOME", f.dir.path().join("me"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        .set("SKEIN_GITHUB_API", common::NO_GITHUB)
        .set("SKEIN_WARDEN", common::NO_WARDEN)
        .set(disk, figures);
    for name in [
        "HTTPS_PROXY",
        "https_proxy",
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "SKEIN_BOX",
    ] {
        f.pins.unset(name);
    }
    let store = f.store();
    common::register_store(&store, &["app"]);
    for at in [
        "box-status.sh",
        "mailbox.sh",
        "shared-home.sh",
        "agent-guide.sh",
    ] {
        write(&store.join("skein/bin").join(at), "");
    }
    fs::create_dir_all(store.join("mailbox")).unwrap();
    skein::kit::ensure_store(&store).unwrap();
    plant(&mut f);
    // What an earlier case's fleet answered is not this one's.
    // The sandbox's own readings: a machine of a fixed size, with the disk the case pinned.
    let disk = std::env::var(disk).unwrap();
    let _seam = skein::place::seam::install(Box::new(move |argv| {
        argv.iter().any(|a| a.contains("/proc/meminfo")).then(|| {
            let d: Vec<&str> = disk.split(' ').collect();
            let said = format!(
                "mem_total 8192\\nmem_used 1024\\ncpus 4\\ndisk_dev /dev/x\\ndisk_total {}\\n\
                 disk_used {}\\ndisk_avail {}\\n",
                d[0], d[1], d[2]
            );
            ["sh", "-c", &format!("printf '{said}'")]
                .map(String::from)
                .to_vec()
        })
    }));
    use skein::fleet::Remembered::{BoxDisk, BoxLiveness, FleetResources};
    skein::fleet::disturbing(&[BoxLiveness, BoxDisk, FleetResources], || ());
    std::thread::sleep(std::time::Duration::from_millis(20));

    let report = serde_json::to_value(skein::health::health_report()).unwrap();
    let inbox = skein::queue::who_needs_you();
    let doctor = doctor(&f);
    let said = |v: &serde_json::Value, key: &str| v[key].as_str().unwrap_or("").to_string();
    let mut out = Vec::new();
    for l in report["labels"].as_array().unwrap() {
        let (key, label) = (said(l, "key"), said(l, "label"));
        let check = &report[&key];
        let mut line = format!("{}: {}", said(check, "level"), said(check, "detail"));
        for (what, field) in [("clears", "fix"), ("costs", "if_declined")] {
            if !said(check, field).is_empty() {
                write!(line, "\n    {what}: {}", said(check, field)).unwrap();
            }
        }
        if check["destructive"] == true {
            line += "\n    destructive";
        }
        if !check["boxes"].is_null() {
            write!(line, "\n    boxes: {}", check["boxes"]).unwrap();
        }
        for row in inbox.iter().filter(|r| r.name == label) {
            let words = match row.headline == said(check, "detail") {
                true => "same words",
                false => &row.headline,
            };
            write!(line, "\n    inbox: {words}").unwrap();
        }
        let named = format!(" {label:<13} ");
        // Doctor is a process of its own, so its memory line has this machine's figures.
        if let Some(at) = doctor.lines().find(|l| {
            let mark = l.find(' ').unwrap_or(0);
            key != "memory" && l[mark..].starts_with(&named)
        }) {
            let first = said(check, "detail");
            let first = first.lines().next().unwrap_or("");
            let words = &at[at.find(' ').unwrap() + named.len()..];
            let mark = at.split(' ').next().unwrap();
            let words = if words == first { "same words" } else { words };
            write!(line, "\n    doctor: {mark} {words}").unwrap();
        }
        out.push((key, line));
    }
    for row in &inbox {
        let source = serde_json::to_value(row.source).unwrap();
        if source != "setup" && source != "box" {
            out.push((
                format!("inbox {}", source.as_str().unwrap()),
                format!("{} / {}", row.headline, row.fix),
            ));
        }
    }
    let ok = format!(
        "{} for {}",
        report["ok"],
        report["counted"].as_array().unwrap().len()
    );
    out.push(("ok".into(), ok));
    let own = f.dir.path().display().to_string();
    out.into_iter()
        .map(|(key, line)| (key, steady(&line.replace(&own, "<dir>"))))
        .collect()
}

/// What `skein doctor` prints, run in the fleet's folder.
fn doctor(f: &Fleet) -> String {
    let mut run = Command::new(env!("CARGO_BIN_EXE_skein"));
    run.arg("doctor").current_dir(f.dir.path());
    if let Some(path) = &f.doctors_path {
        run.env("PATH", path);
    }
    let said = run.output().unwrap();
    plain(&String::from_utf8_lossy(&said.stdout))
}

/// `text` without its colour codes.
fn plain(text: &str) -> String {
    let mut parts = text.split('\x1b');
    let first = parts.next().unwrap_or("").to_string();
    parts.fold(first, |out, part| {
        out + part.split_once('m').map_or(part, |(_, rest)| rest)
    })
}

/// `line` without what differs from one run or machine to the next: a port, a time, an amount of
/// memory.
fn steady(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find(|c: char| c.is_ascii_digit()) {
        out.push_str(&rest[..at]);
        let end = rest[at..]
            .find(|c: char| !c.is_ascii_digit())
            .map_or(rest.len(), |n| at + n);
        let n = &rest[at..end];
        let port = n.len() >= 4 && (out.ends_with("port ") || out.ends_with("127.0.0.1:"));
        out.push_str(if port { "<port>" } else { n });
        rest = &rest[end..];
        // A day, with its time of day and how long ago that was.
        if n.starts_with("20") && rest.starts_with('-') {
            rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || "-:TZ".contains(c));
            let time =
                rest.trim_start_matches(|c: char| c.is_ascii_digit() || " :UTC,".contains(c));
            rest = time.strip_prefix("s ago").unwrap_or(rest);
            out.truncate(out.len() - n.len());
            out.push_str("<when>");
        }
    }
    out + rest
}

/// **Each fault is said in the same words as before, on each surface that says it.**
///
/// What would make it fail: a check left out of the report, the Inbox or doctor, a fault read as
/// well, or its words, its way out or its cost changed.
#[test]
fn each_fault_is_told_as_the_table_has_it() {
    let _lock = common::env_lock();
    let none: BTreeMap<String, String> = told(CASES[0].1).into_iter().collect();
    let mut table = String::new();
    for (name, plant) in CASES {
        writeln!(table, "== {name}").unwrap();
        for (key, line) in told(*plant) {
            if *name == CASES[0].0 || none.get(&key) != Some(&line) {
                writeln!(table, "{key} = {line}").unwrap();
            }
        }
    }
    if std::env::var("SKEIN_HEALTH_TABLE").is_ok_and(|v| v == "print") {
        println!("{table}");
    }
    let want = include_str!("data/health_table.txt");
    let differ: Vec<String> = common_lines(want, &table);
    assert!(
        differ.is_empty(),
        "the table and this build differ:\n{}",
        differ.join("\n")
    );
}

/// The entries of the table that are in only one of `want` and `is`, each under its case.
fn common_lines(want: &str, is: &str) -> Vec<String> {
    let entries = |text: &str| -> Vec<(String, String)> {
        let mut case = String::new();
        let mut out: Vec<(String, String)> = Vec::new();
        for l in text.lines() {
            if l.starts_with("== ") {
                case = l.to_string();
                out.push((case.clone(), String::new()));
            } else if l.contains(" = ") && !l.starts_with(' ') {
                out.push((case.clone(), l.to_string()));
            } else if let Some(last) = out.last_mut() {
                last.1 += &format!("\n{l}");
            }
        }
        out
    };
    let (want, is) = (entries(want), entries(is));
    let mut out = Vec::new();
    for (mark, one, other) in [("want", &want, &is), ("is", &is, &want)] {
        for e in one.iter().filter(|e| !other.contains(e)) {
            out.push(format!("{}\n  {mark}: {}", e.0, e.1));
        }
    }
    out
}

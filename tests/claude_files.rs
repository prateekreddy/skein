//! The files Claude Code keeps, as skein reads and writes them, held against the Claude Code that
//! `src/claude-code.version` pins (SKEIN-2081). Everywhere else in the suite a test writes such a
//! file by hand.
//!
//! The CLI runs in a home of its own, with a made-up login, and everything it asks of the API is
//! answered here ([`StandIn`]); a proxy that is not there refuses anything else it would send.
//!
//! **What this cannot show is the login file as a real sign-in writes it**, or as a refresh renews
//! it: both need an account. The login here has the fields such a file is known to have, and what is
//! shown is that the CLI and skein read it alike.

mod common;

use common::{env_lock, env_pins, pinned_claude, skip, Scratch};
use serde_json::{json, Value};
use skein::fleet::boxstart::{say_onboarding, say_trust, Held};
use skein::fleet::{login_state, realign_transcript, transcript_slug, LoginState};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const NO_CLAUDE: &str = "the pinned Claude Code is not on this machine";
const BOX: &str = "my_app-main";
/// A pipe in the tree: the turn that reads it runs until it is written to.
const GO: &str = "go";

/// What an answer says it took in, that has the CLI compact before it asks again.
const FULL: u64 = 990_000;

/// The API, as far as the CLI asks it here. A first turn sends a subagent on an errand, or reads
/// [`GO`], or runs a command and says the context is [`FULL`]; asked for a summary it gives one; every
/// other answer is a line of text. Each has an id of its own, and but for that one the same use of tokens.
struct StandIn {
    url: String,
}

impl StandIn {
    fn new() -> StandIn {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(AtomicUsize::new(0));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let asked = asked.clone();
                std::thread::spawn(move || StandIn::answer(stream, &asked));
            }
        });
        StandIn { url }
    }

    fn answer(mut stream: TcpStream, asked: &AtomicUsize) -> Option<()> {
        let mut raw = Vec::new();
        let mut buf = [0u8; 65536];
        let body = loop {
            let n = stream.read(&mut buf).ok().filter(|n| *n > 0)?;
            raw.extend_from_slice(&buf[..n]);
            let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let head = String::from_utf8_lossy(&raw[..end]).to_ascii_lowercase();
            let length: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .map_or(0, |v| v.trim().parse().unwrap());
            if raw.len() >= end + 4 + length {
                break raw[end + 4..].to_vec();
            }
        };
        let Ok(request) = serde_json::from_slice::<Value>(&body) else {
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            );
            return None;
        };
        let n = asked.fetch_add(1, Ordering::SeqCst) + 1;
        let said = request["messages"].to_string();
        let text = |t: &str| json!({ "type": "text", "text": t });
        let mut used = 11;
        // What was said since the last answer.
        let new: Vec<&Value> = request["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .rev()
            .take_while(|m| m["role"] != "assistant")
            .collect();
        let new = json!(new).to_string();
        let (blocks, stop) = if new.contains("detailed summary") {
            (
                vec![text("<summary>The door is painted.</summary>")],
                "end_turn",
            )
        } else if new.contains("fill it up") {
            used = FULL;
            let call = json!({ "type": "tool_use", "id": "toolu_1", "name": "Bash",
                "input": { "command": "echo full", "description": "fill it" } });
            (vec![text("Filling it."), call], "tool_use")
        } else if said.contains("the errand itself") && !said.contains("tool_use") {
            (vec![text("The errand is done.")], "end_turn")
        } else if said.contains("send someone") && !said.contains("tool_use") {
            let errand = json!({ "description": "an errand", "prompt": "the errand itself",
                "subagent_type": "general-purpose" });
            let call = json!({ "type": "tool_use", "id": "toolu_1", "name": "Agent",
                "input": errand });
            (vec![text("Sending one."), call], "tool_use")
        } else if said.contains("read the pipe") && !said.contains("tool_use") {
            let call = json!({ "type": "tool_use", "id": "toolu_1", "name": "Bash",
                "input": { "command": format!("cat {GO}"), "description": "read it" } });
            (vec![text("Reading it."), call], "tool_use")
        } else {
            (vec![text("The stand-in answers.")], "end_turn")
        };
        let mut events = vec![json!({ "type": "message_start", "message": {
            "id": format!("msg_{n}"), "type": "message", "role": "assistant",
            "model": request["model"], "content": [], "stop_reason": null, "stop_sequence": null,
            "usage": { "input_tokens": used, "output_tokens": 1, "cache_read_input_tokens": 7,
                "cache_creation_input_tokens": 5, "cache_creation": {
                    "ephemeral_5m_input_tokens": 2, "ephemeral_1h_input_tokens": 3 } } } })];
        for (index, block) in blocks.iter().enumerate() {
            let (start, delta) = match block["type"].as_str().unwrap() {
                "text" => (
                    text(""),
                    json!({ "type": "text_delta", "text": block["text"] }),
                ),
                _ => {
                    let mut empty = block.clone();
                    empty["input"] = json!({});
                    let input = block["input"].to_string();
                    let delta = json!({ "type": "input_json_delta", "partial_json": input });
                    (empty, delta)
                }
            };
            events.extend([
                json!({ "type": "content_block_start", "index": index, "content_block": start }),
                json!({ "type": "content_block_delta", "index": index, "delta": delta }),
                json!({ "type": "content_block_stop", "index": index }),
            ]);
        }
        events.push(
            json!({ "type": "message_delta", "usage": { "output_tokens": 42 },
            "delta": { "stop_reason": stop, "stop_sequence": null } }),
        );
        events.push(json!({ "type": "message_stop" }));
        let out: String = events
            .iter()
            .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
            .collect();
        stream
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nrequest-id: req_{n}\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{out}",
                    out.len()
                )
                .as_bytes(),
            )
            .ok()
    }
}

/// A home the CLI runs in, and the tree of a box named [`BOX`].
struct Home {
    root: Scratch,
    api: StandIn,
}

impl Home {
    fn new(tag: &str) -> Home {
        let root = Scratch::temp(tag);
        std::fs::create_dir_all(root.join("home/.claude")).unwrap();
        // The renderer it has always had: it offers the new one, on a screen of its own, to a
        // terminal it finds able, once another start of it was cut short, as each here is.
        std::fs::write(
            root.join("home/.claude/settings.json"),
            r#"{"tui":"default"}"#,
        )
        .unwrap();
        let home = Home {
            root,
            api: StandIn::new(),
        };
        std::fs::create_dir_all(home.tree()).unwrap();
        home
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.root.join("home").join(rel)
    }

    fn tree(&self) -> PathBuf {
        self.root.join("boxes").join(BOX).join("tree")
    }

    fn sign_in(&self, login: &Value) {
        std::fs::write(self.at(".claude/.credentials.json"), login.to_string()).unwrap();
    }

    /// `~/.claude.json` as it is now.
    fn config(&self) -> Value {
        let text = std::fs::read(self.at(".claude.json")).unwrap_or_else(|_| b"{}".to_vec());
        serde_json::from_slice(&text).unwrap_or_default()
    }

    /// `env` with nothing of this process's in it, then the pinned CLI.
    fn claude(&self) -> Vec<String> {
        let claude =
            std::env::var("SKEIN_TEST_CLAUDE").unwrap_or_else(|_| common::CLAUDE_AT.into());
        vec![
            "env".into(),
            "-i".into(),
            format!("PATH={}", std::env::var("PATH").unwrap()),
            format!("HOME={}", self.at("").display()),
            "TERM=xterm-256color".into(),
            "DISABLE_AUTOUPDATER=1".into(),
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1".into(),
            format!("CLAUDE_CODE_TMPDIR={}", self.root.path().display()),
            "HTTPS_PROXY=http://127.0.0.1:1".into(),
            "NO_PROXY=127.0.0.1".into(),
            format!("ANTHROPIC_BASE_URL={}", self.api.url),
            claude,
        ]
    }

    fn run(&self, args: &[&str]) -> Output {
        let claude = self.claude();
        Command::new("timeout")
            .arg("60")
            .args(claude)
            .args(args)
            .current_dir(self.tree())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    }

    /// The CLI opened on a terminal in `tree`, as a box's agent is.
    fn open(&self, tree: &Path) -> Screen {
        // One socket for each: a server that is ending still answers on its own.
        static OPENED: AtomicUsize = AtomicUsize::new(0);
        let n = OPENED.fetch_add(1, Ordering::SeqCst);
        let sock = self.root.join(format!("screen-{n}.sock"));
        let line: Vec<String> = self
            .claude()
            .iter()
            .map(|a| skein::util::sh_quote(a))
            .collect();
        let out = Command::new("tmux")
            .arg("-S")
            .arg(&sock)
            .args([
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-x",
                "120",
                "-y",
                "40",
                "-c",
            ])
            .arg(tree)
            .arg(format!("{}; echo it ended; exec sleep 120", line.join(" ")))
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        Screen { sock }
    }
}

struct Screen {
    sock: PathBuf,
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.tmux(&["kill-server"]);
    }
}

impl Screen {
    fn tmux(&self, args: &[&str]) -> String {
        let out = Command::new("tmux")
            .arg("-S")
            .arg(&self.sock)
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Type `words` at the prompt, and Enter once they are shown there.
    fn say(&self, words: &str) {
        self.tmux(&["send-keys", "-l", words]);
        self.until(&[words]);
        self.tmux(&["send-keys", "Enter"]);
    }

    /// The screen, once it holds one of `any`.
    fn until(&self, any: &[&str]) -> String {
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            let shown = self.tmux(&["capture-pane", "-p"]);
            if any.iter().any(|words| shown.contains(words)) {
                return shown;
            }
            assert!(Instant::now() < deadline, "never {any:?}:\n{shown}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

const ASKS_TRUST: &str = "Yes, I trust this folder";
const WELCOME: &str = "Welcome to Claude Code";
/// The line under the prompt, which no question before it has.
const READY: &str = "(shift+tab to cycle)";

/// The fields a login that `claude` wrote is known to have, with tokens nobody issued.
fn login(expires_in_ms: i64) -> Value {
    json!({ "claudeAiOauth": {
        "accessToken": "skein-test-access",
        "refreshToken": "skein-test-refresh",
        "expiresAt": now_ms() + expires_in_ms,
        "scopes": ["user:inference", "user:profile"],
        "subscriptionType": "max",
    } })
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Every record of the `.jsonl` at `at`.
fn records(at: &Path) -> Vec<Value> {
    std::fs::read_to_string(at)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// `a.b.c: type` for every value in `v`; what an array holds is not told apart by place.
fn shape(v: &Value, at: &str, out: &mut std::collections::BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            for (k, v) in o {
                shape(v, &format!("{at}.{k}"), out);
            }
        }
        Value::Array(a) => {
            for v in a {
                shape(v, &format!("{at}[]"), out);
            }
        }
        Value::Null => {}
        Value::Bool(_) => drop(out.insert(format!("{at}: bool"))),
        Value::Number(_) => drop(out.insert(format!("{at}: number"))),
        Value::String(_) => drop(out.insert(format!("{at}: string"))),
    }
}

/// **What the CLI keeps of a conversation is what skein reads as one**: in the folder skein knows
/// for a box's tree, a `_` in the box's name included, so a start leaves it alone; the box's own
/// session, and not the subagent's; what each request spent, the subagent's too, counted once
/// although the CLI writes a record for each block of an answer; and a new turn told from the one
/// before it. The notice that the subagent finished is the CLI's, and what was asked the person's.
///
/// What would make it fail: a slug that is not the CLI's, when a start copies the conversation into
/// a second folder; and any field skein reads having another name or place in what the CLI writes.
#[test]
fn a_conversation_the_cli_wrote_reads_as_the_one_it_had() {
    if !pinned_claude() {
        return skip(NO_CLAUDE);
    }
    let home = Home::new("skein-claude-files-talk");
    home.sign_in(&login(3_600_000));
    let one = home.run(&["-p", "send someone"]);
    assert!(one.status.success(), "{one:?}");
    std::thread::sleep(Duration::from_millis(20));
    let between = chrono::Utc::now();
    std::thread::sleep(Duration::from_millis(20));
    let two = home.run(&["-p", "--continue", "and once more"]);
    assert!(two.status.success(), "{two:?}");

    let _env = env_lock();
    let mut pins = env_pins();
    let skein_home = home.root.join("skein");
    pins.set("SKEIN_HOME", &skein_home)
        .set("SKEIN_FLEET_ROOT", home.root.join("boxes"));
    let projects = skein::state::boxes::projects(&skein_home, BOX);
    std::fs::create_dir_all(projects.parent().unwrap()).unwrap();
    std::fs::rename(home.at(".claude/projects"), &projects).unwrap();
    let folders = || -> Vec<String> {
        std::fs::read_dir(&projects)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    };
    let slug = transcript_slug(&home.tree().display().to_string());
    assert_eq!(folders(), [slug.as_str()], "where the CLI keeps it");
    let name = skein::util::Name::new(BOX).unwrap();
    assert_eq!(realign_transcript(&name), Ok(0));
    assert_eq!(
        folders(),
        [slug.as_str()],
        "a start made another folder of it"
    );

    let place = json!({ "sandbox": "test-fleet", "ns_pid": 1, "home": "/", "tree": home.tree() });
    skein::place::record_place(BOX, &serde_json::from_value(place).unwrap()).unwrap();
    let view = skein::transcript::read_transcript(BOX, 1 << 20).unwrap();
    let said: Vec<(&str, &str)> = view
        .messages
        .iter()
        .map(|m| (m.role.as_str(), m.text.as_str()))
        .filter(|(role, text)| !text.is_empty() && *role != "harness")
        .collect();
    assert_eq!(said.first(), Some(&("user", "send someone")), "{view:?}");
    assert_eq!(said[1], ("assistant", "Sending one."), "{view:?}");
    assert_eq!(
        said[said.len() - 2..],
        [
            ("user", "and once more"),
            ("assistant", "The stand-in answers.")
        ],
        "{view:?}"
    );
    let noticed = "Agent \"an errand\" finished";
    assert!(
        view.messages
            .iter()
            .any(|m| m.text == noticed && m.role == "harness"),
        "the subagent's end, told as the CLI's words and in a sentence: {view:?}"
    );
    assert!(
        view.messages.iter().any(|m| !m.tools.is_empty()),
        "the call of the subagent: {view:?}"
    );
    assert!(
        view.messages
            .iter()
            .all(|m| !m.sidechain && !m.ts.is_empty()),
        "{view:?}"
    );

    let session = projects.join(&slug).join(format!("{}.jsonl", view.session));
    let own = records(&session);
    let errands = projects.join(&slug).join(&view.session).join("subagents");
    let errand: Vec<Value> = std::fs::read_dir(&errands)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .flat_map(|p| records(&p))
        .filter(|r| r["type"] == "user" || r["type"] == "assistant")
        .collect();
    assert!(
        !errand.is_empty() && errand.iter().all(|r| r["isSidechain"] == true),
        "{errand:?}"
    );

    let requests: std::collections::BTreeSet<&str> = own
        .iter()
        .chain(&errand)
        .filter(|r| r["type"] == "assistant")
        .map(|r| r["requestId"].as_str().unwrap())
        .collect();
    let answers = own.iter().filter(|r| r["type"] == "assistant").count();
    assert!(answers + 1 > requests.len(), "no answer took two records");
    let (cells, _) = skein::usage::cells_for(&projects);
    let n = requests.len() as u64;
    let spent: Vec<[u64; 6]> = cells
        .values()
        .map(|t| {
            [
                t.input,
                t.output,
                t.cache_read,
                t.cache_write,
                t.cache_write_5m,
                t.cache_write_1h,
            ]
        })
        .collect();
    assert_eq!(spent, [[11 * n, 42 * n, 7 * n, 5 * n, 2 * n, 3 * n]]);

    let moved = |since| skein::transcript::moved_on_since(BOX, since);
    assert_eq!(moved(between), Some(true), "the second turn");
    assert_eq!(moved(chrono::Utc::now()), Some(false), "no turn since");

    // And the hand-written records the spend is tallied from hold nothing the CLI does not write.
    let mut real = std::collections::BTreeSet::new();
    for r in own.iter().chain(&errand) {
        shape(r, r["type"].as_str().unwrap(), &mut real);
    }
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/usage-corpus");
    let by_hand = jsonl_under(&corpus);
    assert!(!by_hand.is_empty());
    for at in by_hand {
        let mut hand = std::collections::BTreeSet::new();
        for r in std::fs::read_to_string(&at).unwrap().lines() {
            if let Ok(r) = serde_json::from_str::<Value>(r) {
                shape(&r, r["type"].as_str().unwrap_or("?"), &mut hand);
            }
        }
        let made_up: Vec<&String> = hand.difference(&real).collect();
        assert!(made_up.is_empty(), "{}: {made_up:?}", at.display());
    }
}

/// **What the person types while a turn runs is in what the CLI keeps, once, and skein shows it as
/// theirs**: taken in by the turn beside a tool's result, it comes before the answer to it. A
/// message from the person that began a turn stands as before.
///
/// What would make it fail: the CLI keeping it as another kind of record, or skein not reading that
/// kind (SKEIN-2108).
#[test]
fn what_is_typed_while_a_turn_runs_reads_as_the_persons_once() {
    use std::os::unix::fs::OpenOptionsExt;
    if !pinned_claude() || !common::have("tmux") {
        return skip("the pinned Claude Code or tmux is not on this machine");
    }
    let home = Home::new("skein-claude-files-typed");
    home.sign_in(&login(3_600_000));
    let tree = home.tree();
    let quiet = &mut |said: &str| panic!("{said}");
    let held = Held::open_path(&home.at("")).unwrap();
    let claude = Held::open_path(&home.at(".claude")).unwrap();
    say_onboarding(BOX, &held, &claude, quiet);
    say_trust(BOX, &held, &tree.display().to_string(), quiet);
    let pipe = tree.join(GO);
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());

    let screen = home.open(&tree);
    screen.until(&[READY]);
    screen.say("read the pipe");
    screen.until(&["Reading it."]);
    screen.say("and check the hinges");
    let kept = home.at(".claude/projects");
    let deadline = Instant::now() + Duration::from_secs(40);
    let wait = |what: &str| {
        assert!(
            Instant::now() < deadline,
            "{what}:\n{}",
            screen.until(&[""])
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    // Whether a whole line of what is kept so far passes `is`: the CLI may be writing another.
    let holds = |is: &dyn Fn(&Value) -> bool| {
        jsonl_under(&kept).iter().any(|at| {
            let text = std::fs::read_to_string(at).unwrap();
            let mut lines = text.lines().filter_map(|l| serde_json::from_str(l).ok());
            lines.any(|r| is(&r))
        })
    };
    while !holds(&|r| r["operation"] == "enqueue" && r["content"] == "and check the hinges") {
        wait("never queued");
    }
    // With no reader yet there is nothing to open, so this waits for the call to be running.
    let mut go = loop {
        let mut open = std::fs::OpenOptions::new();
        match open.write(true).custom_flags(libc::O_NONBLOCK).open(&pipe) {
            Ok(go) => break go,
            Err(_) => wait("never read"),
        }
    };
    go.write_all(b"gone\n").unwrap();
    drop(go);
    // Kept a moment after it is shown.
    while !holds(&|r| r["message"]["content"][0]["text"] == "The stand-in answers.") {
        wait("never answered");
    }
    drop(screen);

    let _env = env_lock();
    let mut pins = env_pins();
    let skein_home = home.root.join("skein");
    pins.set("SKEIN_HOME", &skein_home)
        .set("SKEIN_FLEET_ROOT", home.root.join("boxes"));
    let projects = skein::state::boxes::projects(&skein_home, BOX);
    std::fs::create_dir_all(projects.parent().unwrap()).unwrap();
    std::fs::rename(&kept, &projects).unwrap();
    let place = json!({ "sandbox": "test-fleet", "ns_pid": 1, "home": "/", "tree": tree });
    skein::place::record_place(BOX, &serde_json::from_value(place).unwrap()).unwrap();
    let view = skein::transcript::read_transcript(BOX, 1 << 20).unwrap();
    let said: Vec<(&str, &str)> = view
        .messages
        .iter()
        .map(|m| (m.role.as_str(), m.text.as_str()))
        .filter(|(_, text)| !text.is_empty())
        .collect();
    assert_eq!(
        said,
        [
            ("user", "read the pipe"),
            ("assistant", "Reading it."),
            ("user", "and check the hinges"),
            ("assistant", "The stand-in answers."),
        ],
        "{view:?}"
    );
}

/// **What the CLI writes again as it compacts is shown and counted once** (SKEIN-2113): the answer,
/// its call and the call's result, which it keeps because they came last. A plugin that adds to
/// what a compaction keeps, as skein's does, is what has it write them again.
///
/// What would make it fail: the CLI writing a copy otherwise than skein knows one, or no longer
/// writing any, which the first check of the record would say.
#[test]
fn what_the_cli_writes_again_as_it_compacts_is_shown_once() {
    if !pinned_claude() {
        return skip(NO_CLAUDE);
    }
    let home = Home::new("skein-claude-files-compacted");
    home.sign_in(&login(3_600_000));
    let plugin = home.root.join("adds");
    let put = |rel: &str, text: &str| {
        let at = plugin.join(rel);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    };
    put(
        ".claude-plugin/plugin.json",
        r#"{"name":"adds","version":"0.0.1","description":"adds a line"}"#,
    );
    put("hooks/hooks.json", r#"{"modules":["./adds.ts"]}"#);
    put(
        "hooks/adds.ts",
        "export function register(on: any): void {
  on('session.compact', { trigger: ['auto'] }, async ($: any, e: any, next: any) => {
    const done = await next(e)
    if (done.skip !== undefined) return done
    return { ...done, messages: [...done.messages, { role: 'user', text: 'the door is blue', toolUses: [] }] }
  })
}
",
    );
    // It keeps nothing of a conversation's first turn.
    let one = home.run(&["-p", "paint the door"]);
    assert!(one.status.success(), "{one:?}");
    let adds = plugin.display().to_string();
    let two = home.run(&["--plugin-dir", &adds, "-p", "--continue", "fill it up"]);
    assert!(two.status.success(), "{two:?}");

    let _env = env_lock();
    let mut pins = env_pins();
    let skein_home = home.root.join("skein");
    pins.set("SKEIN_HOME", &skein_home)
        .set("SKEIN_FLEET_ROOT", home.root.join("boxes"));
    let projects = skein::state::boxes::projects(&skein_home, BOX);
    std::fs::create_dir_all(projects.parent().unwrap()).unwrap();
    std::fs::rename(home.at(".claude/projects"), &projects).unwrap();
    let place = json!({ "sandbox": "test-fleet", "ns_pid": 1, "home": "/", "tree": home.tree() });
    skein::place::record_place(BOX, &serde_json::from_value(place).unwrap()).unwrap();

    let own: Vec<Value> = jsonl_under(&projects)
        .iter()
        .flat_map(|at| records(at))
        .collect();
    let written = |kind: &str, block: &str| {
        let is = |r: &&Value| r["type"] == kind && r["message"]["content"][0]["type"] == block;
        own.iter().filter(is).count()
    };
    assert_eq!(written("assistant", "tool_use"), 2, "the call, again");
    assert_eq!(written("user", "tool_result"), 2, "its result, again");

    let view = skein::transcript::read_transcript(BOX, 1 << 20).unwrap();
    let said: Vec<String> = view
        .messages
        .iter()
        .filter(|m| m.role != "harness")
        .map(|m| format!("{}{}", m.text, m.tools.join(",")))
        .collect();
    assert_eq!(
        said,
        [
            "paint the door",
            "The stand-in answers.",
            "fill it up",
            "Filling it.",
            "Bash(echo full)",
            "the door is blue",
            "The stand-in answers."
        ],
        "{view:?}"
    );
    let ids: std::collections::BTreeSet<&str> =
        own.iter().filter_map(|r| r["requestId"].as_str()).collect();
    let (cells, _) = skein::usage::cells_for(&projects);
    let input: u64 = cells.values().map(|t| t.input).sum();
    assert_eq!(input, FULL + 11 * (ids.len() as u64 - 1), "{cells:?}");
}

fn jsonl_under(dir: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let at = e.unwrap().path();
        match at.is_dir() {
            true => all.extend(jsonl_under(&at)),
            false if at.extension().is_some_and(|x| x == "jsonl") => all.push(at),
            false => {}
        }
    }
    all
}

/// **A box skein signed in and trusted opens at its prompt**: with no `~/.claude.json` the CLI
/// welcomes a new user, with skein's onboarding flag it asks whether the tree is trusted, and with
/// skein's trust as well it asks nothing. A tree beside the trusted one is still asked about, and
/// saying yes there writes the key skein writes.
///
/// What would make it fail: either flag at another key or place than the CLI reads it from.
#[test]
fn a_box_skein_signed_in_and_trusted_is_asked_nothing() {
    if !pinned_claude() || !common::have("tmux") {
        return skip("the pinned Claude Code or tmux is not on this machine");
    }
    let home = Home::new("skein-claude-files-trust");
    home.sign_in(&login(3_600_000));
    let tree = home.tree();
    let shown = home.open(&tree).until(&[WELCOME, ASKS_TRUST, READY]);
    assert!(shown.contains(WELCOME), "{shown}");

    let quiet = &mut |said: &str| panic!("{said}");
    let held = Held::open_path(&home.at("")).unwrap();
    let claude = Held::open_path(&home.at(".claude")).unwrap();
    say_onboarding(BOX, &held, &claude, quiet);
    let shown = home.open(&tree).until(&[WELCOME, ASKS_TRUST, READY]);
    assert!(shown.contains(ASKS_TRUST), "{shown}");

    say_trust(BOX, &held, &tree.display().to_string(), quiet);
    let shown = home.open(&tree).until(&[WELCOME, ASKS_TRUST, READY]);
    assert!(shown.contains(READY), "{shown}");

    let beside = home.root.join("boxes/other-main/tree");
    std::fs::create_dir_all(&beside).unwrap();
    let screen = home.open(&beside);
    let shown = screen.until(&[WELCOME, ASKS_TRUST, READY]);
    assert!(shown.contains(ASKS_TRUST), "{shown}");
    // The list can be drawn again with its first choice marked while it is being answered, so each
    // key is for what the screen shows at the time, and Enter only for a Yes that has stayed.
    let yes = format!("❯ {ASKS_TRUST}");
    let marked = || screen.tmux(&["capture-pane", "-p"]).contains(&yes);
    let trusted = |at: &Path| {
        home.config()["projects"][at.display().to_string()]["hasTrustDialogAccepted"].clone()
    };
    let deadline = Instant::now() + Duration::from_secs(40);
    while trusted(&beside) != true {
        assert!(Instant::now() < deadline, "{}", screen.until(&[""]));
        let was = marked();
        std::thread::sleep(Duration::from_millis(300));
        match (was, marked()) {
            (true, true) => drop(screen.tmux(&["send-keys", "Enter"])),
            (false, false) => drop(screen.tmux(&["send-keys", "Down"])),
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    assert_eq!(trusted(&tree), true, "the CLI dropped what skein wrote");
}

/// **The CLI and skein agree on what a login is**: one with its tokens, in date or past it, or with
/// an access token alone; none where the tokens are blank, where there is only a refresh token,
/// where no scope lets it ask a model, where the file holds only another server's grant, and where
/// it was signed out by the CLI itself, which leaves no file.
///
/// What would make it fail: any token at all counted as a login (SKEIN-2104).
#[test]
fn the_cli_and_skein_agree_on_which_file_is_a_login() {
    if !pinned_claude() {
        return skip(NO_CLAUDE);
    }
    let home = Home::new("skein-claude-files-login");
    let file = home.at(".claude/.credentials.json");
    let agree = |what: &str, signed_in: bool| {
        let out = home.run(&["auth", "status"]);
        let said: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!("{what}: {e}: {out:?}");
        });
        assert_eq!(said["loggedIn"], signed_in, "{what}, to the CLI: {said}");
        let state = login_state(&std::fs::read(&file).unwrap_or_default(), now_ms());
        assert_eq!(
            state != LoginState::Absent,
            signed_in,
            "{what}, to skein: {state:?}"
        );
    };
    let grant = json!({ "a server|1": { "serverName": "a server",
        "serverUrl": "http://127.0.0.1:1", "accessToken": "skein-test-grant" } });
    agree("no file", false);
    let mut blank = login(0);
    blank["claudeAiOauth"]["accessToken"] = "".into();
    blank["claudeAiOauth"]["refreshToken"] = "".into();
    home.sign_in(&blank);
    agree("blank tokens", false);
    home.sign_in(&json!({ "mcpOAuth": grant }));
    agree("only a server's grant", false);
    let without = |field: &str, instead: Value| {
        let mut one = login(3_600_000);
        one["claudeAiOauth"][field] = instead;
        home.sign_in(&one);
    };
    without("accessToken", Value::Null);
    agree("only a refresh token", false);
    without("scopes", Value::Null);
    agree("no scopes", false);
    without("scopes", json!(["user:profile"]));
    agree("no scope to ask a model", false);
    without("refreshToken", Value::Null);
    agree("only an access token", true);
    home.sign_in(&login(-3_600_000));
    agree("past its date", true);
    let mut whole = login(3_600_000);
    whole["mcpOAuth"] = grant;
    home.sign_in(&whole);
    agree("in date", true);
    let out = home.run(&["auth", "logout"]);
    assert!(out.status.success(), "{out:?}");
    agree("signed out", false);
    assert!(!file.exists(), "a sign-out keeps the servers' grants");
}

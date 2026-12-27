//! skein's in-box tools, the plugin's MCP server (box-plugin.md §2.3, SKEIN-1059), driven over stdio
//! the way an agent's CLI drives it, against a fake `/proc`, `/sys` and fleet root.
//!
//! The server is the shipped bytes — `include_str!` of the file `runtime::PLUGIN_FILES` installs —
//! run by `python3` with a JSON-RPC conversation on stdin. Nothing here reads the real `/proc`.
//!
//! The two tests the item names are the first two: `top` never names a pid outside the box's own
//! cgroup, and a `state` a box wrote into its own request is never an answer.

mod common;

use common::Scratch;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

/// An answer to one of a box's requests as `mailbox::send_answer` writes it into the box's inbox:
/// the owner's sentence for a person, and the fields the box's tools read (SKEIN-1517). Built from
/// skein's own `mailbox::Answers`, so a field renamed there is renamed here.
fn answer_value(queue: &str, id: &str, state: &str, why: Option<&str>, ts: &str) -> Value {
    let outcome = match (state, why) {
        ("not-installed", Some(w)) => format!("not installed: {w}"),
        (s, Some(w)) => format!("{s}: {w}"),
        (s, None) => s.to_string(),
    };
    let fields = skein::mailbox::Answers {
        schema: skein::mailbox::ANSWERS_SCHEMA,
        request: id.into(),
        queue: queue.into(),
        state: state.into(),
        why: why.map(str::to_string),
        said: None,
        question: None,
        late: false,
        by: None,
    };
    json!({"from": "skein", "kind": "answer", "body": format!("{queue} request {id}, {outcome}"),
           "ts": ts, "answers": fields})
}

/// [`answer_value`], as the file's text.
fn answer_json(queue: &str, id: &str, state: &str, why: Option<&str>, ts: &str) -> String {
    answer_value(queue, id, state, why, ts).to_string()
}

/// The owner's answer to one question as `mailbox::send_question_answer` writes it: `said` is the
/// owner's words, or `None` for a dismissal.
fn question_json(id: &str, said: Option<&str>) -> String {
    let body = match said {
        Some(l) => format!("question {id} \"keep it?\", answered \"{l}\""),
        None => format!("question {id} \"keep it?\" was dismissed without an answer"),
    };
    let fields = skein::mailbox::Answers {
        schema: skein::mailbox::ANSWERS_SCHEMA,
        request: id.into(),
        queue: "question".into(),
        state: if said.is_some() {
            "answered"
        } else {
            "dismissed"
        }
        .into(),
        why: None,
        said: said.map(str::to_string),
        question: Some("keep it?".into()),
        late: false,
        by: None,
    };
    json!({"from": "skein", "kind": "answer", "body": body, "ts": "2026-09-24T11:00:00Z",
           "answers": fields})
    .to_string()
}

const SERVER: &str = include_str!("../src/plugin/bin/skein-mcp");

/// **The installed plugin's own `.mcp.json` starts the server that has the tools**, by the name a
/// box's agent calls them under. Every other test here starts the script itself.
///
/// What would make it fail: `.mcp.json` naming a file the plugin does not install, or registering
/// no `skein` server.
#[test]
fn the_plugins_own_config_starts_the_tools_server() {
    let dir = Scratch::temp("skein-tools-it-config");
    let root = dir.path().to_str().unwrap();
    for (path, body) in skein::probes::plugin_install_under(root) {
        fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    let plugin = format!("{root}/.skein/plugin");
    let config: Value =
        serde_json::from_str(&fs::read_to_string(format!("{plugin}/.mcp.json")).unwrap()).unwrap();
    let server = &config["mcpServers"]["skein"];
    let args = server["args"].as_array().expect("no `skein` server");
    let mut child = Command::new(server["command"].as_str().unwrap())
        .args(args.iter().map(|a| {
            a.as_str()
                .unwrap()
                .replace("${CLAUDE_PLUGIN_ROOT}", &plugin)
        }))
        .env("SKEIN_FLEET_ROOT", root)
        .env("SKEIN_HOME", root)
        .env("SKEIN_STATE", root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let ask = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    writeln!(child.stdin.take().unwrap(), "{ask}").unwrap();
    let out = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("\"skein_ask_person\""), "{said}");
}

/// A fake machine: `root` stands in for `/`, `state` is the box's state directory, `fleet` its
/// fleet root, and the server script sits beside them.
struct Box_ {
    dir: Scratch,
    /// `$HOME` for the server, when a test needs it to be the box's own home.
    home: std::cell::RefCell<Option<std::path::PathBuf>>,
    /// `$SKEIN_GIT_TOKENS`, when a test gives the box a token directory. Never the ambient one:
    /// these tests run inside a real box, whose own tokens are none of their business.
    git_tokens: std::cell::RefCell<Option<std::path::PathBuf>>,
    /// The free space the server reads for its filesystem, one reading per call to `statvfs`
    /// (`SKEIN_TOOLS_FAKE_FREE`), when a test needs a clean's measured figure to hold still.
    free: std::cell::RefCell<Option<String>>,
}

impl Box_ {
    fn new(prefix: &str) -> Box_ {
        let dir = Scratch::temp(prefix);
        fs::write(dir.path().join("skein-mcp"), SERVER).unwrap();
        for d in [
            "root/proc/self",
            "state/inbox",
            "state/signals",
            "fleet",
            "checkout",
        ] {
            fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        fs::write(dir.path().join("root/proc/uptime"), "10000.00 9000.00\n").unwrap();
        Box_ {
            dir,
            home: std::cell::RefCell::new(None),
            git_tokens: std::cell::RefCell::new(None),
            free: std::cell::RefCell::new(None),
        }
    }

    fn at(&self, rel: &str) -> std::path::PathBuf {
        self.dir.path().join(rel)
    }

    /// The fleet's own `skein`, where a box's tools find it (skein-mcp's `box_request()`).
    fn with_skein(&self) {
        fs::create_dir_all(self.at("fleet/.skein")).unwrap();
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_skein"), self.at("fleet/.skein/skein"))
            .unwrap();
    }

    fn put(&self, rel: &str, body: &str) {
        let p = self.at(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    /// A `package` request, filed as the verb files one.
    fn package(&self, box_name: &str, id: &str, at: &str, manager: &str, packages: &[&str]) {
        self.file(
            box_name,
            json!({"schema": 1, "id": id, "kind": "package", "at": at,
                   "body": {"manager": manager, "packages": packages, "why": ""}}),
        );
    }

    /// A `write` request, filed as the verb files one.
    fn write_request(&self, box_name: &str, id: &str, at: &str, repo: &str) {
        self.file(
            box_name,
            json!({"schema": 1, "id": id, "kind": "write", "at": at,
                   "body": {"repo": repo, "reason": "a fix"}}),
        );
    }

    /// File `envelope` in `box_name`'s outbox under its own `id`, as the box's tools file one.
    fn file(&self, box_name: &str, envelope: Value) {
        let id = envelope["id"]
            .as_str()
            .expect("an envelope names its id")
            .to_string();
        self.put(
            &format!("fleet/.skein/outbox/{box_name}/{id}.json"),
            &envelope.to_string(),
        );
    }

    /// Say which cgroup this process is in, as the kernel would.
    fn in_cgroup(&self, rel: &str) {
        self.put("root/proc/self/cgroup", &format!("0::{rel}\n"));
    }

    /// A process in the fake `/proc`: `rss_pages` resident, `ticks` of CPU, started at 100 s.
    fn process(&self, pid: u32, ppid: u32, rss_pages: u64, ticks: u64, cmd: &str) {
        // Fields 3.. after `(comm)`: state ppid pgrp session tty tpgid flags minflt cminflt majflt
        // cmajflt utime stime cutime cstime priority nice threads itrealvalue starttime …
        self.put(
            &format!("root/proc/{pid}/stat"),
            &format!("{pid} (x y) S {ppid} 1 1 0 -1 0 0 0 0 0 {ticks} 0 0 0 20 0 1 0 10000 0 0\n"),
        );
        self.put(
            &format!("root/proc/{pid}/statm"),
            &format!("1000 {rss_pages} 0 0 0 0 0\n"),
        );
        self.put(
            &format!("root/proc/{pid}/cmdline"),
            &format!("{cmd}\0--flag\0"),
        );
    }

    /// Run the server over one conversation and return every reply, in order.
    fn talk(&self, box_name: &str, messages: &[Value]) -> Vec<Value> {
        self.talk_in(&self.at("state"), box_name, messages)
    }

    fn talk_in(&self, state: &std::path::Path, box_name: &str, messages: &[Value]) -> Vec<Value> {
        let mut cmd = Command::new("python3");
        if let Some(home) = self.home.borrow().as_ref() {
            cmd.env("HOME", home);
        }
        cmd.env_remove("SKEIN_GIT_TOKENS");
        cmd.env_remove("SKEIN_TOOLS_FAKE_FREE");
        // The job lock is read from the environment ahead of the fake root's, and a lane runs this
        // suite under `skein-job`, which sets it to a lock the lane holds (SKEIN-1889).
        cmd.env_remove("SKEIN_JOB_LOCK");
        if let Some(free) = self.free.borrow().as_ref() {
            cmd.env("SKEIN_TOOLS_FAKE_FREE", free);
        }
        if let Some(tokens) = self.git_tokens.borrow().as_ref() {
            cmd.env("SKEIN_GIT_TOKENS", tokens);
        }
        let mut child = cmd
            .arg(self.at("skein-mcp"))
            .current_dir(self.at("checkout"))
            .env("SKEIN_TOOLS_FAKE_ROOT", self.at("root"))
            .env("SKEIN_STATE", state)
            .env("SKEIN_FLEET_ROOT", self.at("fleet"))
            .env("SKEIN_HOME", self.at("home"))
            .env("SKEIN_BOX", box_name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("python3");
        let mut stdin = child.stdin.take().unwrap();
        for m in messages {
            writeln!(stdin, "{m}").unwrap();
        }
        drop(stdin);
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "the server failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// Call one tool and return what it said, parsed.
    fn call(&self, box_name: &str, tool: &str, args: Value) -> Value {
        self.call_in(&self.at("state"), box_name, tool, args)
    }

    /// Call one tool and return what it said, parsed, and the sentence it said to the agent after
    /// it (the second content block), or "" when there was none.
    fn call_said(&self, box_name: &str, tool: &str, args: Value) -> (Value, String) {
        let replies = self.talk(
            box_name,
            &[json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                     "params":{"name":tool,"arguments":args}})],
        );
        let content = &replies[0]["result"]["content"];
        let json = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
        (json, content[1]["text"].as_str().unwrap_or("").to_string())
    }

    /// One answer from the owner, where skein puts it: the box's read-only inbox, as
    /// [`answer_json`] or [`question_json`] writes it.
    fn answered(&self, n: u32, answer: &str) {
        self.put(&format!("state/inbox/{n}-skein.json"), answer);
    }

    /// The same, with `$SKEIN_STATE` at `state`: the directory skein's own code wrote into.
    fn call_in(&self, state: &std::path::Path, box_name: &str, tool: &str, args: Value) -> Value {
        let replies = self.talk_in(
            state,
            box_name,
            &[json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                     "params":{"name":tool,"arguments":args}})],
        );
        assert_eq!(replies.len(), 1, "{replies:?}");
        let text = replies[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("no text in {}", replies[0]));
        serde_json::from_str(text).unwrap()
    }

    /// `skein_resources` with `by` (and `n`): the listing it gives under `top` (SKEIN-1611).
    fn top(&self, box_name: &str, args: Value) -> Value {
        let got = self.call(box_name, "skein_resources", args);
        got.get("top")
            .cloned()
            .unwrap_or_else(|| panic!("no top in {got}"))
    }
}

fn pids(top: &Value) -> Vec<u64> {
    let mut v: Vec<u64> = top["processes"]
        .as_array()
        .unwrap_or_else(|| panic!("no processes in {top}"))
        .iter()
        .map(|p| p["pid"].as_u64().unwrap())
        .collect();
    v.sort();
    v
}

/// **`skein_resources` by memory or CPU never names a pid outside the box's own cgroup**, however
/// much larger the processes outside it are.
///
/// Four processes are in the fake `/proc`, and the two outside the cgroup are the largest by both
/// memory and CPU, so a list drawn from all of `/proc` puts them first. The PID namespace is shared
/// (SKEIN-964): that list is every box's processes.
///
/// What would make it fail: `top` listing the digit directories of `/proc` instead of reading
/// `cgroup.procs`, or unioning the two; or the server taking its own cgroup from anywhere but
/// `/proc/self/cgroup` (the neighbour's `cgroup.procs` names 200 and 300).
#[test]
fn top_never_names_a_pid_outside_the_boxs_cgroup() {
    let b = Box_::new("skein-tools-it-top");
    b.in_cgroup("/skein/example");
    b.put(
        "root/sys/fs/cgroup/skein/example/cgroup.procs",
        "100\n101\n",
    );
    b.put(
        "root/sys/fs/cgroup/skein/neighbour/cgroup.procs",
        "200\n300\n",
    );
    b.process(100, 101, 2_000, 50, "cargo build");
    b.process(101, 1, 1_000, 10, "node server.js");
    b.process(200, 1, 900_000, 90_000, "the neighbour's build");
    b.process(300, 1, 800_000, 80_000, "the neighbour's agent");
    // An absence proves nothing unless the presence was there to be missed.
    for pid in [200, 300] {
        assert!(b.at(&format!("root/proc/{pid}/stat")).exists());
    }

    for by in ["memory", "cpu"] {
        let top = b.top("example", json!({"by": by, "n": 50}));
        assert_eq!(pids(&top), vec![100, 101], "by {by}: {top}");
        assert_eq!(top["processes_in_box"], 2, "{top}");
        // Largest first, within the box.
        assert_eq!(top["processes"][0]["pid"], 100, "by {by}: {top}");
    }

    // SKEIN_BOX is a variable a box sets; it does not choose the cgroup.
    let top = b.top("neighbour", json!({"by": "memory"}));
    assert_eq!(pids(&top), vec![100, 101], "{top}");
}

/// **A box whose processes are in its leaf and its jobs' cgroups is still one box to `top`**
/// (SKEIN-1419): the server runs in the leaf, `skein/<box>/box`, a heavy job's processes in
/// `skein/<box>/job-<id>`, and the box's own `cgroup.procs` is empty.
///
/// What would make it fail: `own_cgroup` accepting only `skein/<box>` (the sabotage that was run:
/// `not-in-a-box-cgroup`, so a box started by this launcher has no process list), taking the leaf
/// as the box (the job's build is missing), or walking up out of the box (the neighbour's pids).
#[test]
fn top_counts_a_boxs_leaf_and_its_jobs_as_the_box() {
    let b = Box_::new("skein-tools-it-leaf");
    b.in_cgroup("/skein/example/box");
    b.put("root/sys/fs/cgroup/skein/example/cgroup.procs", "");
    b.put("root/sys/fs/cgroup/skein/example/box/cgroup.procs", "101\n");
    b.put(
        "root/sys/fs/cgroup/skein/example/job-j-1/cgroup.procs",
        "100\n",
    );
    b.put(
        "root/sys/fs/cgroup/skein/neighbour/box/cgroup.procs",
        "200\n",
    );
    b.process(100, 101, 2_000, 50, "cargo build");
    b.process(101, 1, 1_000, 10, "node server.js");
    b.process(200, 1, 900_000, 90_000, "the neighbour's build");
    let top = b.top("example", json!({"by": "memory", "n": 50}));
    assert_eq!(pids(&top), vec![100, 101], "{top}");
    assert_eq!(top["processes_in_box"], 2, "{top}");
}

/// **A process that is not in a box's cgroup gets no process list at all**, never everybody's.
///
/// A box started without cgroup delegation (`uncapped no-cgroup-delegation`) runs in the
/// sandbox's own cgroup. There is no "this box's processes" to show there.
///
/// What would make it fail: any fallback from a missing box cgroup to scanning `/proc`, or the
/// server accepting a cgroup outside `skein/<box>` (the sandbox's `user.slice` here, or
/// Docker's `skein/containers`).
#[test]
fn outside_a_box_cgroup_top_lists_nothing() {
    let b = Box_::new("skein-tools-it-nocg");
    b.put("root/sys/fs/cgroup/user.slice/cgroup.procs", "100\n200\n");
    b.put(
        "root/sys/fs/cgroup/skein/containers/cgroup.procs",
        "100\n200\n",
    );
    b.process(100, 1, 2_000, 50, "cargo build");
    b.process(200, 1, 900_000, 90_000, "the neighbour's build");
    for cg in ["/user.slice", "/skein/containers", "/skein"] {
        b.in_cgroup(cg);
        let top = b.top("example", json!({"by": "memory"}));
        assert!(top.get("processes").is_none(), "in {cg}: {top}");
        assert_eq!(top["error"], "not-in-a-box-cgroup", "in {cg}: {top}");
    }
}

/// **Each process says how old it is and whether it has a parent**, which is what (3) points the
/// agent at: "`skein_resources` with `by: "memory"` lists the ones with no parent."
///
/// What would make it fail: `parentless` computed from anything but the ppid in `stat`, the
/// age read from the wrong field (start time is field 22, in clock ticks since boot), or the
/// counts not covering the whole box when `n` cuts the list.
#[test]
fn top_says_which_processes_have_no_parent_and_how_old_they_are() {
    let b = Box_::new("skein-tools-it-orphans");
    b.in_cgroup("/skein/example");
    b.put(
        "root/sys/fs/cgroup/skein/example/cgroup.procs",
        "100\n101\n102\n",
    );
    b.process(100, 101, 3_000, 5, "child");
    b.process(101, 555, 2_000, 5, "parent");
    b.process(102, 1, 1_000, 5, "orphan");
    let top = b.top("example", json!({"by": "memory", "n": 1}));
    assert_eq!(top["processes_in_box"], 3, "{top}");
    assert_eq!(top["parentless_in_box"], 1, "{top}");
    assert_eq!(top["processes"].as_array().unwrap().len(), 1, "{top}");
    let all = b.top("example", json!({"by": "memory"}));
    let orphan = all["processes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["pid"] == 102)
        .unwrap();
    assert_eq!(orphan["parentless"], true, "{orphan}");
    assert_eq!(orphan["command"], "orphan --flag", "{orphan}");
    // Uptime 10000 s; started 10000 clock ticks after boot, which is 100 s at Linux's 100 Hz.
    assert_eq!(orphan["age_seconds"], 9900, "{orphan}");
    for p in all["processes"].as_array().unwrap() {
        if p["pid"] != 102 {
            assert_eq!(p["parentless"], false, "{p}");
        }
    }
}

/// **A `state: granted` a box wrote into its own request is never reported as an answer**, in
/// either queue; an answer in the owner's inbox, in the shape skein writes it, is.
///
/// Both request files say `granted` with a `decided` time, as the host's courtesy write-back would
/// leave them and as a box can write them itself. Only the inbox, bound read-only into the box, can
/// say the owner answered, and there the answer is `mailbox::send_answer`'s body, matched whole.
///
/// What would make it fail: `requests` carrying the file's `state` (or `decided`) into its answer;
/// matching an inbox note of another kind (`fleet-disk`) as an answer; matching an answer to a
/// request whose id is only a prefix of the one it names; or a package answer answering a write
/// request that carries the same id.
#[test]
fn a_box_written_granted_is_never_an_answer() {
    let b = Box_::new("skein-tools-it-requests");
    b.file(
        "example",
        json!({"schema": 1, "id": "20260924-101200-7", "kind": "package",
               "at": "2026-09-24T10:12:00Z", "state": "granted", "decided": "2026-09-24T10:13:00Z",
               "body": {"manager": "apt", "packages": ["libnss3"], "state": "granted",
                        "decided": "2026-09-24T10:13:00Z"}}),
    );
    b.file(
        "example",
        json!({"schema": 1, "id": "20260924-101500-9", "kind": "write",
               "at": "2026-09-24T10:15:00Z", "state": "granted", "decided": "2026-09-24T10:16:00Z",
               "body": {"repo": "thing/example", "reason": "a fix", "state": "granted",
                        "decided": "2026-09-24T10:16:00Z"}}),
    );
    // Not answers: a note of another kind carrying an answer's fields; an answer naming a longer
    // id; and a PACKAGE answer naming the write request's id.
    let mut note = answer_value(
        "package",
        "20260924-101200-7",
        "granted",
        None,
        "2026-09-24T10:20:00Z",
    );
    note["kind"] = json!("fleet-disk");
    b.put("state/inbox/1-skein.json", &note.to_string());
    b.put(
        "state/inbox/2-skein.json",
        &answer_json(
            "write",
            "20260924-101500-90",
            "granted",
            None,
            "2026-09-24T10:21:00Z",
        ),
    );
    b.put(
        "state/inbox/3-skein.json",
        &answer_json(
            "package",
            "20260924-101500-9",
            "granted",
            None,
            "2026-09-24T10:21:30Z",
        ),
    );

    let got = b.call("example", "skein_requests", json!({}));
    let rows = got["requests"]
        .as_array()
        .unwrap_or_else(|| panic!("{got}"));
    assert_eq!(rows.len(), 2, "{got}");
    for r in rows {
        assert_eq!(
            r["state"], "waiting",
            "reported as answered with no answer of its own in the inbox: {r}"
        );
        assert!(r["answer"].is_null(), "{r}");
        assert!(r.get("decided").is_none(), "{r}");
    }
    assert_eq!(rows[0]["packages"], json!(["libnss3"]), "{got}");
    assert_eq!(rows[1]["repo"], "thing/example", "{got}");

    // The owner's answer, where only the host can put it, and it is the opposite of what the box
    // wrote into its own file.
    b.put(
        "state/inbox/4-skein.json",
        &answer_json(
            "package",
            "20260924-101200-7",
            "denied",
            None,
            "2026-09-24T10:22:00Z",
        ),
    );
    let got = b.call("example", "skein_requests", json!({}));
    let rows = got["requests"].as_array().unwrap();
    assert_eq!(rows[0]["state"], "denied", "{got}");
    assert_eq!(
        rows[0]["answer"]["body"], "package request 20260924-101200-7, denied",
        "{got}"
    );
    assert_eq!(rows[1]["state"], "waiting", "{got}");
}

/// **A rule the box asked its owner for is listed with the owner's answer** (SKEIN-2147).
///
/// What would make it fail: `rule` missing from the server's `QUEUES` (no row at all), or from its
/// `STATES` (the approved one still reads `waiting`).
#[test]
fn a_rule_request_is_listed_with_its_answer() {
    let b = Box_::new("skein-tools-it-rule");
    for (n, id) in [(1, "20261227-100000-1"), (2, "20261227-100000-2")] {
        b.file(
            "example",
            json!({"schema": 1, "id": id, "kind": "rule", "at": format!("2026-12-27T10:00:0{n}Z"),
                   "body": {"change": "add", "text": "no pushes on Friday"}}),
        );
    }
    for (n, id, state) in [
        (1, "20261227-100000-1", "received"),
        (2, "20261227-100000-2", "approved"),
    ] {
        b.put(
            &format!("state/inbox/{n}-skein.json"),
            &answer_json("rule", id, state, None, "2026-12-27T10:01:00Z"),
        );
    }
    let got = b.call("example", "skein_requests", json!({}));
    let rows = got["requests"].as_array().unwrap();
    let said: Vec<_> = rows.iter().map(|r| (&r["queue"], &r["state"])).collect();
    let rule = json!("rule");
    assert_eq!(
        said,
        [(&rule, &json!("waiting")), (&rule, &json!("approved"))],
        "{got}"
    );
    assert_eq!(rows[0]["text"], "no pushes on Friday", "{got}");
}

/// **An answer is read from its fields and never from its sentence** (SKEIN-1517). The sentence is
/// the owner's wording for a person, and rewording it must change nothing a box decides on.
///
/// Two package requests. The first has an answer whose fields say `granted` and whose sentence is
/// nothing skein ever wrote; the second has an answer that is a sentence alone, with no fields
/// (the server moves any such answer to fields once, at its start).
///
/// What would make it fail: `answer_for` matching the sentence. The second request then reads
/// `granted`, and the first, whose sentence matches no shape, reads `waiting`.
#[test]
fn an_answer_is_read_from_its_fields_and_never_from_its_sentence() {
    let b = Box_::new("skein-tools-it-fields");
    for (n, id) in [(1, "20261215-100000-1"), (2, "20261215-100000-2")] {
        b.package(
            "example",
            id,
            &format!("2026-12-15T10:00:0{n}Z"),
            "apt",
            &["libnss3"],
        );
    }
    let mut fields_only = answer_value(
        "package",
        "20261215-100000-1",
        "granted",
        None,
        "2026-12-15T10:01:00Z",
    );
    fields_only["body"] = json!("the owner said something that is no answer's sentence");
    b.put("state/inbox/1-skein.json", &fields_only.to_string());
    b.put(
        "state/inbox/2-skein.json",
        &json!({"from": "skein", "kind": "answer", "ts": "2026-12-15T10:01:00Z",
                "body": "package request 20261215-100000-2, granted"})
        .to_string(),
    );

    let got = b.call("example", "skein_requests", json!({}));
    let state = |id: &str| {
        got["requests"]
            .as_array()
            .unwrap_or_else(|| panic!("{got}"))
            .iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("no row for {id}: {got}"))["state"]
            .clone()
    };
    assert_eq!(
        state("20261215-100000-1"),
        "granted",
        "an answer's fields were not read: {got}"
    );
    assert_eq!(
        state("20261215-100000-2"),
        "waiting",
        "a sentence with no fields was read as an answer: {got}"
    );
}

/// **An install and a revoke are answers too, in the owner's approved words**: `package request
/// <id>, installed`, `package request <id>, not installed: <why>` (the state reads `not installed`
/// and `why` carries the reason), and `write request <id>, revoked`.
///
/// What would make it fail: the server's outcome words missing `installed`, `not installed: …` or
/// `revoked` (that request keeps its earlier `granted`); `why` not split out of the body; a
/// revocation written in the same second as its grant reading as the grant (the tie must go to the
/// later file); or an outcome of the other queue counting (`revoked` on a package, `installed` on a
/// write), which the newer bogus lines below would otherwise win with.
#[test]
fn an_install_and_a_revoke_are_answers_skein_requests_reports() {
    let b = Box_::new("skein-tools-it-outcomes");
    for (id, pkg) in [
        ("20260924-130000-1", "libnss3"),
        ("20260924-130000-2", "libgbm1"),
    ] {
        let at = format!("2026-09-24T13:00:0{}Z", &id[id.len() - 1..]);
        b.package("example", id, &at, "apt", &[pkg]);
    }
    b.write_request(
        "example",
        "20260924-130000-3",
        "2026-09-24T13:00:03Z",
        "thing/example",
    );
    let answer = |n: u32, queue: &str, id: &str, state: &str, why: Option<&str>, ts: &str| {
        b.put(
            &format!("state/inbox/{n}-skein.json"),
            &answer_json(queue, id, state, why, ts),
        );
    };
    answer(
        1,
        "package",
        "20260924-130000-1",
        "granted",
        None,
        "2026-09-24T13:01:00Z",
    );
    answer(
        2,
        "package",
        "20260924-130000-2",
        "granted",
        None,
        "2026-09-24T13:01:00Z",
    );
    answer(
        3,
        "write",
        "20260924-130000-3",
        "granted",
        None,
        "2026-09-24T13:02:00Z",
    );
    answer(
        4,
        "package",
        "20260924-130000-1",
        "installed",
        None,
        "2026-09-24T13:03:00Z",
    );
    answer(
        5,
        "package",
        "20260924-130000-2",
        "not-installed",
        Some("E: Unable to locate package libgbm1"),
        "2026-09-24T13:03:00Z",
    );
    // The same second as the grant: only the file name says which came last.
    answer(
        6,
        "write",
        "20260924-130000-3",
        "revoked",
        None,
        "2026-09-24T13:02:00Z",
    );
    // Newer, and each in the other queue's words: not answers.
    answer(
        7,
        "package",
        "20260924-130000-1",
        "revoked",
        None,
        "2026-09-24T13:09:00Z",
    );
    answer(
        8,
        "write",
        "20260924-130000-3",
        "installed",
        None,
        "2026-09-24T13:09:00Z",
    );

    let got = b.call("example", "skein_requests", json!({}));
    let rows = got["requests"]
        .as_array()
        .unwrap_or_else(|| panic!("{got}"));
    let row = |id: &str| {
        rows.iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("no row for {id}: {got}"))
    };
    let ok = row("20260924-130000-1");
    assert_eq!(ok["state"], "installed", "{got}");
    assert_eq!(
        ok["answer"]["body"], "package request 20260924-130000-1, installed",
        "{got}"
    );
    assert!(ok.get("why").is_none(), "{ok}");
    let bad = row("20260924-130000-2");
    assert_eq!(bad["state"], "not installed", "{got}");
    assert_eq!(bad["why"], "E: Unable to locate package libgbm1", "{got}");
    let write = row("20260924-130000-3");
    assert_eq!(write["state"], "revoked", "{got}");
    assert_eq!(
        write["answer"]["body"], "write request 20260924-130000-3, revoked",
        "{got}"
    );
}

/// **A browser request the inbox answers `installed` tells the agent how to link the browser into
/// its own box now, by the one script skein and the kit run; nothing else carries that line**
/// (SKEIN-1355).
///
/// What would make it fail: the hint dropped, or naming another script than the installed
/// `skein-link-browsers.sh`; it being given for an apt install, for a browser that did not install,
/// or for one whose request file merely says `installed` (a box can write that file, and only the
/// inbox answers).
#[test]
fn a_filled_browser_request_says_how_to_link_it_now() {
    let b = Box_::new("skein-tools-it-pwlink");
    for (id, kind, pkg, state) in [
        (
            "20261030-100000-1",
            "playwright",
            "chromium@1.62.0",
            "approved",
        ),
        ("20261030-100000-2", "apt", "libnss3", "approved"),
        (
            "20261030-100000-3",
            "playwright",
            "firefox@1.62.0",
            "approved",
        ),
        (
            "20261030-100000-4",
            "playwright",
            "webkit@1.62.0",
            "installed",
        ),
    ] {
        b.file(
            "example",
            json!({"schema": 1, "id": id, "kind": "package",
                   "at": format!("2026-10-30T10:00:0{}Z", &id[id.len() - 1..]),
                   "body": {"manager": kind, "packages": [pkg], "why": "", "state": state}}),
        );
    }
    for (n, id, state, why) in [
        (1, "20261030-100000-1", "installed", None),
        (2, "20261030-100000-2", "installed", None),
        (
            3,
            "20261030-100000-3",
            "not-installed",
            Some("the fetch staged no browser"),
        ),
    ] {
        b.put(
            &format!("state/inbox/{n}-skein.json"),
            &answer_json("package", id, state, why, "2026-10-30T10:01:00Z"),
        );
    }
    let got = b.call("example", "skein_requests", json!({}));
    let rows = got["requests"]
        .as_array()
        .unwrap_or_else(|| panic!("{got}"));
    let row = |id: &str| {
        rows.iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("no row for {id}: {got}"))
    };
    let script = format!(
        "bash {}/.skein/skein-link-browsers.sh",
        b.at("fleet").display()
    );
    let link = row("20261030-100000-1")["link"]
        .as_str()
        .unwrap_or_else(|| panic!("a filled browser request has no link line: {got}"))
        .to_string();
    assert!(link.ends_with(&script), "{link}");
    for id in [
        "20261030-100000-2",
        "20261030-100000-3",
        "20261030-100000-4",
    ] {
        assert!(row(id).get("link").is_none(), "{id} has a link line: {got}");
    }
}

/// **A decision the owner makes is the answer `skein_requests` reports**, end to end: the real
/// `substrate::decide` and `gitgate::decide`, the real inbox they write into, and the shipped
/// server reading it back as the box would (SKEIN-1142).
///
/// Each request file says `granted`, as a box can write it. The owner denies the package and
/// grants the write, so a tool that believed the file would report the package wrong.
///
/// What would make it fail: either decide not writing to the inbox (that request stays
/// `waiting`); the body drifting from the shape the server matches; or the server reading the
/// file's `state` (the package would read `granted`).
#[test]
fn a_decision_is_the_answer_skein_requests_reports() {
    let _lock = common::env_lock();
    let b = Box_::new("skein-tools-it-decided");
    let mut env = common::env_pins();
    env.set("SKEIN_HOME", b.at("home"));
    env.set("SKEIN_FLEET_ROOT", b.at("fleet"));
    b.file(
        "example",
        json!({"schema": 1, "id": "20260924-101200-7", "kind": "package",
               "at": "2026-09-24T10:12:00Z", "state": "granted",
               "body": {"manager": "apt", "packages": ["libnss3"], "why": "", "state": "granted"}}),
    );
    b.file(
        "example",
        json!({"schema": 1, "id": "20260924-101500-9", "kind": "write",
               "at": "2026-09-24T10:15:00Z", "state": "granted",
               "body": {"repo": "thing/example", "reason": "a fix", "state": "granted"}}),
    );
    let package = skein::substrate::Request {
        id: "20260924-101200-7".into(),
        box_name: "example".into(),
        kind: "apt".into(),
        packages: vec!["libnss3".into()],
        state: "pending".into(),
        ..Default::default()
    };
    let write = skein::gitgate::Request {
        id: "20260924-101500-9".into(),
        box_name: "example".into(),
        repo: "thing/example".into(),
        state: "pending".into(),
        ..Default::default()
    };
    // The box's own repository, with an identity: a box of no repository has no GitHub identity to
    // act as, and `gitgate::decide` refuses every grant for it (SKEIN-1643).
    b.put(
        "home/repos.json",
        r#"[{"id":"example","source":"https://github.com/thing/own.git","store":"/nonexistent","agent":"claude","identity":"me"}]"#,
    );
    b.put(
        "home/identities.json",
        r#"{"identities":[{"id":"me","name":"Personal","credentials":[]}]}"#,
    );
    // A stored token for the repository, so the write has something to place: with none and no
    // GitHub App, `gitgate::decide` refuses to grant it.
    skein::gitgate::store_repo_token("thing/example", "skein-test-pat").expect("a stored token");
    // The press copies the box's outbox first, and decides on skein's copy (SKEIN-1517).
    skein::substrate::decide(&package, false, false).expect("decided");
    skein::gitgate::decide(&write, true, Some(24)).expect("decided");

    let state = b.at("home/boxes/example");
    let got = b.call_in(&state, "example", "skein_requests", json!({}));
    let rows = got["requests"]
        .as_array()
        .unwrap_or_else(|| panic!("{got}"));
    assert_eq!(rows.len(), 2, "{got}");
    assert_eq!(rows[0]["id"], "20260924-101200-7", "{got}");
    assert_eq!(rows[0]["state"], "denied", "{got}");
    assert_eq!(rows[1]["id"], "20260924-101500-9", "{got}");
    assert_eq!(rows[1]["state"], "granted", "{got}");
}

/// **A box is told `granted` only while its token is there.** The inbox answer never changes, so a
/// grant that expired would otherwise read as granted for ever.
#[test]
fn a_granted_write_with_no_token_placed_is_not_reported_as_granted() {
    let b = Box_::new("skein-tools-it-write-access");
    b.file(
        "example",
        json!({"schema": 1, "id": "20260924-101500-9", "kind": "write",
               "at": "2026-09-24T10:15:00Z", "state": "granted",
               "body": {"repo": "thing/example", "reason": "a fix", "state": "granted"}}),
    );
    b.put(
        "state/inbox/1-skein.json",
        &answer_json(
            "write",
            "20260924-101500-9",
            "granted",
            None,
            "2026-09-24T10:20:00Z",
        ),
    );
    fs::create_dir_all(b.at("tokens")).unwrap();
    *b.git_tokens.borrow_mut() = Some(b.at("tokens"));
    let row = || b.call("example", "skein_requests", json!({}))["requests"][0].clone();

    // Fails if `requests` reports the inbox's `granted` without looking at the token directory.
    let none = row();
    assert_eq!(none["state"], "no token", "{none}");
    assert!(
        none["why"]
            .as_str()
            .unwrap()
            .contains("skein_request_write"),
        "it has to say what to do next: {none}"
    );

    // Fails if the host's reason for there being no token is dropped.
    b.put("tokens/why/thing%2Fexample", "the App is not installed\n");
    let why = row();
    assert_eq!(why["state"], "no token", "{why}");
    assert!(
        why["why"]
            .as_str()
            .unwrap()
            .contains("the App is not installed"),
        "{why}"
    );

    // Fails if an empty file counts as a token.
    b.put("tokens/thing%2Fexample", "");
    assert_eq!(row()["state"], "no token");

    // Fails if a grant for reading only reads as ended, or as one the box can push with (SKEIN-2153).
    fs::remove_file(b.at("tokens/why/thing%2Fexample")).unwrap();
    b.put("tokens/read/thing%2Fexample", "fixture-value");
    let reads = row();
    assert_eq!(reads["state"], "granted", "{reads}");
    assert_eq!(reads["access"], "reading only", "{reads}");
    assert!(
        reads["why"].as_str().unwrap().contains("cannot push to it"),
        "{reads}"
    );
    fs::remove_file(b.at("tokens/read/thing%2Fexample")).unwrap();
    b.put(
        "tokens/why/read/thing%2Fexample",
        "The one token can push.\n",
    );
    let none = row();
    assert_eq!(none["state"], "no token", "{none}");
    assert!(
        none["why"]
            .as_str()
            .unwrap()
            .contains("Granted for reading only, but skein has no token to give this box: The one"),
        "{none}"
    );

    // Fails if a placed token stops counting.
    b.put("tokens/thing%2Fexample", "fixture-value");
    let placed = row();
    assert_eq!(placed["state"], "granted", "{placed}");
    assert!(
        !placed.to_string().contains("fixture-value"),
        "the token's value reached the answer: {placed}"
    );

    // Fails if the file is looked for only as the request spells the repository: the host names it
    // as the repo was added.
    fs::remove_file(b.at("tokens/thing%2Fexample")).unwrap();
    b.put("tokens/Thing%2FExample", "fixture-value");
    assert_eq!(row()["state"], "granted");
}

/// **`reading_only` asks to read, and is told apart from an ask to push** (SKEIN-2153): in what is
/// filed, and in the list of what this box asked for.
///
/// What would make it fail: the field dropped, so the owner is asked to let the box push; an ask
/// without it filed as one to read; anything but true or false taken; the list giving an ask to
/// read no repository, or not saying it is one.
#[test]
fn an_ask_with_reading_only_is_filed_and_listed_as_one() {
    let b = Box_::new("skein-tools-it-reading-only");
    b.with_skein();
    fs::create_dir_all(b.at("fleet/.skein/outbox/example")).unwrap();
    let wrong = b.call(
        "example",
        "skein_request_write",
        json!({"repo": "acme/lib", "why": "w", "reading_only": "yes"}),
    );
    assert_eq!(wrong["error"], "reading_only-must-be-true-or-false");
    for (repo, reading) in [("acme/lib", true), ("acme/docs", false)] {
        let said = b.call(
            "example",
            "skein_request_write",
            json!({"repo": repo, "why": "a submodule", "reading_only": reading}),
        );
        assert!(said.get("error").is_none(), "{said}");
    }
    let filed: Vec<Value> = fs::read_dir(b.at("fleet/.skein/outbox/example"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .map(|e| serde_json::from_str(&fs::read_to_string(e.path()).unwrap()).unwrap())
        .collect();
    let bodies: Vec<&Value> = filed.iter().map(|f| &f["body"]).collect();
    assert_eq!(bodies.len(), 2, "{filed:?}");
    assert!(
        bodies
            .iter()
            .any(|b| b["reads"] == "acme/lib" && b.get("repo").is_none()),
        "{bodies:?}"
    );
    assert!(
        bodies
            .iter()
            .any(|b| b["repo"] == "acme/docs" && b.get("reads").is_none()),
        "{bodies:?}"
    );
    let got = b.call("example", "skein_requests", json!({}));
    let rows = got["requests"].as_array().unwrap();
    let asked = |repo: &str| rows.iter().find(|r| r["repo"] == repo).expect(repo).clone();
    assert_eq!(asked("acme/lib")["reading_only"], true, "{got}");
    assert!(asked("acme/docs").get("reading_only").is_none(), "{got}");
}

/// **Only this box's outbox is read.** A neighbour's request is not listed as this box's.
///
/// What would make it fail: globbing `outbox/*/` rather than `outbox/<box>/`, or a box name with a
/// traversal (`..`) being joined into the path.
#[test]
fn requests_lists_only_this_boxs_own() {
    let b = Box_::new("skein-tools-it-own");
    b.package("example", "a", "2026-09-24T10:00:00Z", "npm", &["left-pad"]);
    b.package(
        "neighbour",
        "b",
        "2026-09-24T10:00:00Z",
        "npm",
        &["right-pad"],
    );
    let got = b.call("example", "skein_requests", json!({}));
    let ids: Vec<&str> = got["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["a"], "{got}");
    let got = b.call("../outbox/neighbour", "skein_requests", json!({}));
    assert_eq!(got["requests"], json!([]), "{got}");
    assert_eq!(got["error"], "no-box-name", "{got}");
}

/// **`skein_resources` is the signal file, as skein wrote it.**
///
/// What would make it fail: the tool reading anywhere but `$SKEIN_STATE/signals/resources.json`,
/// or rewriting what it read.
#[test]
fn resources_returns_the_signal_file() {
    let b = Box_::new("skein-tools-it-resources");
    let file = json!({"at":"2026-09-24T10:00:00Z","asks":[{"kind":"pids","crossing_id":"c-1"}],
                      "pids":7000});
    b.put("state/signals/resources.json", &file.to_string());
    assert_eq!(b.call("example", "skein_resources", json!({})), file);
    fs::remove_file(b.at("state/signals/resources.json")).unwrap();
    let got = b.call("example", "skein_resources", json!({}));
    assert_eq!(got["error"], "no-signal-file", "{got}");
}

/// **`skein_repo` is the repo view skein wrote into the box's own state, whole** (SKEIN-1390).
///
/// What would make it fail: the tool reading anywhere but `$SKEIN_STATE/signals/repo.json` (the
/// repo's store, which every box of the repo can write, among them), rewriting what it read, or
/// answering a view from a newer skein as if it understood it.
#[test]
fn repo_returns_the_view_skein_wrote() {
    let b = Box_::new("skein-tools-it-repo");
    let got = b.call("example", "skein_repo", json!({}));
    assert_eq!(got["error"], "no-repo-view", "{got}");
    let file = json!({"schema":1,"at":"2026-12-15T10:00:00Z","repo":"web","box":"example",
                      "boxes":[{"name":"example","running":true,"cpu_cores":1.5,
                                "disk_mb":900,"disk_limit_mb":10240,
                                "worktrees":[{"path":"/boxes/example/tree","main":true,
                                              "branch":"master","state":"idle"}],
                                "jobs":[]}]});
    b.put("state/signals/repo.json", &file.to_string());
    assert_eq!(b.call("example", "skein_repo", json!({})), file);
    // A queue skein cannot read is said, beside the view (SKEIN-2044). Watched: with the tool
    // returning the view alone, nothing was said.
    let mut unread = file.clone();
    unread["unread"] = json!("skein cannot read the fleet's heavy-work queue");
    unread["boxes"][0]["jobs_unread"] = json!(true);
    b.put("state/signals/repo.json", &unread.to_string());
    let (got, said) = b.call_said("example", "skein_repo", json!({}));
    assert_eq!(got, unread);
    assert!(
        said.contains("no box's jobs are shown: skein cannot read the fleet's heavy-work queue"),
        "{said}"
    );
    b.put(
        "state/signals/repo.json",
        &json!({"schema": 2, "boxes": []}).to_string(),
    );
    let got = b.call("example", "skein_repo", json!({}));
    assert_eq!(got["error"], "newer-schema", "{got}");
}

/// **`skein_resources` with `by` is the signal file and, under `top`, the box's largest users of
/// it** (SKEIN-1611): one tool says what the box is using and what it is asked to give back.
///
/// What would make it fail: `by` answered with the listing alone (the asks are gone), the signal
/// file rewritten around it, `n` not reaching the listing, or a `by` it does not know answered
/// with a listing instead of refused.
#[test]
fn resources_by_adds_the_listing_beside_the_signal_file() {
    let b = Box_::new("skein-tools-it-resources-by");
    let file = json!({"at":"2026-09-24T10:00:00Z","asks":[{"kind":"memory","crossing_id":"c-2"}],
                      "pids":7000});
    b.put("state/signals/resources.json", &file.to_string());
    b.in_cgroup("/skein/example");
    b.put(
        "root/sys/fs/cgroup/skein/example/cgroup.procs",
        "100\n101\n",
    );
    b.process(100, 1, 2_000, 50, "cargo build");
    b.process(101, 1, 1_000, 10, "node server.js");

    let mut got = b.call(
        "example",
        "skein_resources",
        json!({"by": "memory", "n": 1}),
    );
    let top = got.as_object_mut().unwrap().remove("top").expect("no top");
    assert_eq!(got, file, "the signal file beside the listing");
    assert_eq!(top["by"], "memory", "{top}");
    assert_eq!(top["processes_in_box"], 2, "{top}");
    assert_eq!(pids(&top), vec![100], "n reaches the listing: {top}");

    let got = b.call("example", "skein_resources", json!({"by": "size"}));
    assert_eq!(got["error"], "by-must-be-memory-cpu-or-disk", "{got}");
    assert!(
        got.get("top").is_none() && got.get("asks").is_none(),
        "{got}"
    );
}

/// **`skein_top` still answers, for one release, with the same listing and a line naming
/// `skein_resources`** (SKEIN-1611): an agent with the old name in its context is not stranded.
///
/// What would make it fail: the old name removed (`unknown-tool`), answering with something other
/// than the listing `skein_resources` gives under `top`, or saying nothing about the new name.
#[test]
fn the_old_skein_top_answers_and_points_at_skein_resources() {
    let b = Box_::new("skein-tools-it-old-top");
    b.in_cgroup("/skein/example");
    b.put("root/sys/fs/cgroup/skein/example/cgroup.procs", "100\n");
    b.process(100, 1, 2_000, 50, "cargo build");
    let (old, said) = b.call_said("example", "skein_top", json!({"by": "cpu"}));
    assert_eq!(old, b.top("example", json!({"by": "cpu"})), "{old}");
    assert_eq!(pids(&old), vec![100], "{old}");
    assert!(
        said.contains("skein_resources with by") && said.contains("next release"),
        "{said:?}"
    );
}

/// **The server speaks MCP over stdio**: it answers `initialize`, is silent on a notification,
/// lists exactly the tools named below, only the ones that merely read marked read-only, and
/// answers an unknown method with an error rather than exiting.
///
/// What would make it fail: a reply to `notifications/initialized` (the client would read it as a
/// reply to its next request), a tool added or renamed without this list, or one bad line ending
/// the conversation.
#[test]
fn it_speaks_mcp_over_stdio() {
    let b = Box_::new("skein-tools-it-protocol");
    let replies = b.talk(
        "example",
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                   "params":{"protocolVersion":"2025-06-18","capabilities":{},
                             "clientInfo":{"name":"test","version":"0"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"no/such"}),
            json!({"jsonrpc":"2.0","id":4,"method":"ping"}),
        ],
    );
    let ids: Vec<i64> = replies.iter().map(|r| r["id"].as_i64().unwrap()).collect();
    assert_eq!(ids, vec![1, 2, 3, 4], "{replies:?}");
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    assert!(replies[0]["result"]["capabilities"]["tools"].is_object());
    let names: Vec<&str> = replies[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "skein_resources",
            "skein_top",
            "skein_clean",
            "skein_repo",
            "skein_requests",
            "skein_request_package",
            "skein_request_write",
            "skein_ask_person",
            "skein_withdraw",
            "skein_request_disk",
            "skein_lane"
        ]
    );
    // The ones that only read say so; every other one does not, skein_resources included, which
    // with `restart` writes the box's restart ask (SKEIN-1372).
    for t in replies[1]["result"]["tools"].as_array().unwrap() {
        let reads = !t["name"].as_str().unwrap().starts_with("skein_request_")
            && t["name"] != "skein_ask_person"
            && t["name"] != "skein_withdraw"
            && t["name"] != "skein_clean"
            && t["name"] != "skein_lane"
            && t["name"] != "skein_resources";
        assert_eq!(t["annotations"]["readOnlyHint"], reads, "{t}");
    }
    assert_eq!(replies[2]["error"]["code"], -32601);
    assert!(replies[3]["result"].is_object());
}

/// **It makes no network call, and runs nothing but `du`, `skein box-request` and a git that reaches no
/// remote**, whichever tool is called.
///
/// The server runs under a Python audit hook (`sys.addaudithook`) that records every socket the
/// process makes or uses and every program it starts. Every tool it lists is called once with no
/// arguments, which most refuse, and once with arguments that do its work, on a box that has what
/// each works on: a question, a package and a write request, a disk ask, a withdrawal, a restart, a
/// measure, the listings, a clean, a lane. None of those may answer an error. The log is read back: no socket event at all, and every program started is `du`, the fleet's own
/// `skein box-request`, or `git` with a subcommand that stays in the box.
///
/// What would make it fail: any network module used by any tool (`socket`, `urllib`, `http`,
/// whatever imports them); a subprocess other than those three; a `git fetch`, `push`, `pull`,
/// `clone` or `ls-remote`; and a tool stopped at an error before its work, or one added without a
/// call here that does it.
#[test]
fn it_makes_no_network_call_and_runs_only_du_the_request_verb_and_local_git() {
    let b = Box_::new("skein-tools-audit");
    let log = b.at("audit.log");
    // The harness runs whatever is at `skein-mcp`: the shipped bytes move beside it, and a wrapper
    // that installs the hook and then runs them takes their place.
    let shipped = b.at("skein-mcp.py");
    fs::rename(b.at("skein-mcp"), &shipped).unwrap();
    fs::write(
        b.at("skein-mcp"),
        format!(
            r#"import json, runpy, sys
_log = open({log:?}, "a")
def _hook(event, args):
    if event.startswith("socket.") or event in ("subprocess.Popen", "os.system", "os.exec", "os.posix_spawn", "os.spawn", "os.fork"):
        _log.write(json.dumps([event, list(args)], default=repr) + "\n")
        _log.flush()
sys.addaudithook(_hook)
sys.argv = [{shipped:?}]
runpy.run_path({shipped:?}, run_name="__main__")
"#,
            log = log.to_string_lossy(),
            shipped = shipped.to_string_lossy(),
        ),
    )
    .unwrap();
    b.with_skein();
    b.put(
        "state/signals/repo.json",
        r#"{"schema":1,"repo":"acme/web"}"#,
    );
    let fixture = Cleanable::plant(&b);
    fixture.listed(&b, &fixture.root, (0, 0), None);
    // A version rolled out that a restart would give the box, or it refuses to ask for one.
    let signals = fs::read_to_string(b.at("state/signals/resources.json")).unwrap();
    let mut signals: Value = serde_json::from_str(&signals).unwrap();
    signals["updates"] = json!([{"component": "claude-code", "have": "2.1.300",
        "new": "2.1.320", "restart_requested": false}]);
    b.put("state/signals/resources.json", &signals.to_string());
    b.file(
        "web-main",
        json!({"schema": 1, "id": "q-3f9a2c1d", "kind": "question", "at": stamp_ago(60),
               "body": {"question": "drop it?", "options": ["Drop it"]}}),
    );
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(b.at("checkout"))
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);

    let listed = b.talk(
        "web-main",
        &[json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})],
    );
    let names: Vec<String> = listed[0]["result"]["tools"]
        .as_array()
        .expect("tools/list answered")
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert!(
        names.len() > 5,
        "listed too few tools to say anything: {names:?}"
    );
    let mut calls: Vec<(String, Value)> = names.iter().map(|n| (n.clone(), json!({}))).collect();
    let bare = calls.len();
    calls.extend([
        (
            "skein_ask_person".into(),
            json!({"question": "keep it?", "options": ["Keep it"]}),
        ),
        (
            "skein_request_package".into(),
            json!({"manager": "apt", "packages": ["jq"], "why": "tests"}),
        ),
        (
            "skein_request_write".into(),
            json!({"repo": "acme/docs", "reason": "publish"}),
        ),
        (
            "skein_request_disk".into(),
            json!({"size": "20g", "why": "the index"}),
        ),
        ("skein_withdraw".into(), json!({"id": "q-3f9a2c1d"})),
        ("skein_resources".into(), json!({"by": "disk"})),
        ("skein_resources".into(), json!({"restart": "when-idle"})),
        ("skein_resources".into(), json!({"measure": "disk"})),
        ("skein_requests".into(), json!({})),
        ("skein_repo".into(), json!({})),
        ("skein_top".into(), json!({"by": "disk"})),
        ("skein_clean".into(), json!({"paths": [fixture.pip()]})),
        ("skein_lane".into(), json!({"action": "list"})),
    ]);
    for name in &names {
        assert!(
            calls[bare..].iter().any(|(called, _)| called == name),
            "{name} is not called with arguments that do its work"
        );
    }
    let messages: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(i, (name, args))| {
            json!({"jsonrpc":"2.0","id":i + 2,"method":"tools/call",
                   "params":{"name":name,"arguments":args}})
        })
        .collect();
    let replies = b.talk("web-main", &messages);
    assert_eq!(
        replies.len(),
        calls.len(),
        "a call went unanswered: {replies:?}"
    );
    for ((name, args), reply) in calls.iter().zip(&replies).skip(bare) {
        let said = reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        let answer: Value = serde_json::from_str(said).unwrap_or_default();
        assert!(
            answer.is_object()
                && !said.contains("\"error\"")
                && reply["result"]["isError"] != json!(true),
            "{name} {args} stopped before its work: {reply}"
        );
    }

    let events: Vec<Value> = fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    // `subprocess` starts a program it is given by its whole path with `posix_spawn`, which the hook
    // hears of as well; each names the program and its arguments in the same place.
    const STARTS: [&str; 2] = ["subprocess.Popen", "os.posix_spawn"];
    let started: Vec<Vec<String>> = events
        .iter()
        .filter(|e| STARTS.contains(&e[0].as_str().unwrap_or_default()))
        .map(|e| {
            e[1][1]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|x| x.as_str().unwrap_or("").to_string())
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect();
    assert!(
        started
            .iter()
            .any(|argv| argv.first().map(String::as_str) == Some("du")),
        "the disk listing ran no du, so the hook saw nothing and this proves nothing: {events:?}"
    );
    for e in &events {
        let event = e[0].as_str().unwrap_or_default();
        assert!(
            !event.starts_with("socket."),
            "a tool used the network: {e}"
        );
        assert!(
            STARTS.contains(&event),
            "a tool started a program another way: {e}"
        );
    }
    let asks = b.at("fleet/.skein/skein");
    let asks = asks.to_string_lossy();
    for argv in &started {
        match argv.first().map(String::as_str) {
            Some("du") => {}
            Some(program)
                if program == asks.as_ref()
                    && argv.get(1).map(String::as_str) == Some(skein::fleet::boxrequest::VERB) => {}
            Some("git") => {
                for remote in ["fetch", "push", "pull", "clone", "ls-remote"] {
                    assert!(
                        !argv.iter().any(|a| a == remote),
                        "a tool ran git {remote}: {argv:?}"
                    );
                }
            }
            other => panic!("a tool started {other:?}: {argv:?}"),
        }
    }
}

/// **The sixth waiting question is refused, with the approved words and the five it is waiting
/// on**; and an answered or dismissed question frees its slot.
///
/// The cap is counted from the box's own drop-box, with "answered" taken from the inbox only, as
/// `skein_requests` takes it — so a box cannot free a slot by writing `answered` into its own file,
/// and the owner's answer does free one.
///
/// What would make it fail: the question tool filing without checking the cap (the sixth is
/// filed); `CAP` other than 5; the sentence drifting from feature-wording.md's; a waiting count that believes the
/// file's own `state`, or one that ignores the inbox (the seventh ask after an answer would be
/// refused).
#[test]
fn the_sixth_waiting_question_is_refused_in_the_approved_words() {
    let b = Box_::new("skein-tools-it-askcap");
    fs::create_dir_all(b.at("fleet/.skein/outbox/example")).unwrap();
    let mut ids = Vec::new();
    for n in 0..5 {
        let (got, said) = b.call_said(
            "example",
            "skein_ask_person",
            json!({"question": format!("question {n}?"), "options": ["Drop it", "Keep it"]}),
        );
        let id = got["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{got}"))
            .to_string();
        assert_eq!(got["state"], "waiting", "{got}");
        assert_eq!(
            said,
            format!(
                "skein: asked the person (question {id}). The answer arrives in your inbox; \
                 nothing is answered yet."
            )
        );
        ids.push(id);
        // One second apart in `asked`, so "oldest first" is a fact about the files and not about
        // the order `listdir` happens to return.
        std::thread::sleep(std::time::Duration::from_millis(1100));
    }
    // A box that writes `answered` into its own file frees nothing.
    let first = b.at(&format!("fleet/.skein/outbox/example/{}.json", ids[0]));
    let mut forged: Value = serde_json::from_str(&fs::read_to_string(&first).unwrap()).unwrap();
    forged["state"] = json!("answered");
    fs::write(&first, forged.to_string()).unwrap();

    let (got, said) = b.call_said(
        "example",
        "skein_ask_person",
        json!({"question": "a sixth?"}),
    );
    assert_eq!(
        got["error"], "at-cap",
        "the sixth waiting question was filed: {got}"
    );
    assert_eq!(
        said,
        format!(
            "skein: you already have 5 waiting: {}. Ask again once one is answered or dismissed. \
             skein_requests lists them.",
            ids.join(", ")
        )
    );
    let files = fs::read_dir(b.at("fleet/.skein/outbox/example"))
        .unwrap()
        .count();
    assert_eq!(files, 5, "a refused ask still left a file");

    // The owner dismisses one: its slot is free, and the next ask is filed.
    b.answered(1, &question_json(&ids[2], None));
    let (got, _) = b.call_said("example", "skein_ask_person", json!({"question": "now?"}));
    assert_eq!(
        got["state"], "waiting",
        "a dismissal did not free the slot: {got}"
    );
}

/// **A question over 2 KB is refused in the approved words**, counting its options with its text,
/// and nothing is filed.
///
/// What would make it fail: the size check dropped or counting the question alone (the options
/// below carry it over), or the sentence's size printed as "2.0 KB" for a question just over.
#[test]
fn a_question_over_two_kilobytes_is_refused() {
    let b = Box_::new("skein-tools-it-asksize");
    fs::create_dir_all(b.at("fleet/.skein/outbox/example")).unwrap();
    let (got, said) = b.call_said(
        "example",
        "skein_ask_person",
        json!({"question": "x".repeat(2040), "options": ["123456789"]}),
    );
    assert_eq!(got["error"], "too-long", "{got}");
    assert_eq!(
        said,
        "skein: a question is at most 2 KB and this one is 2.1 KB. Shorten it and ask again."
    );
    assert_eq!(
        fs::read_dir(b.at("fleet/.skein/outbox/example"))
            .unwrap()
            .count(),
        0
    );
}

/// **A question carries the box's recommendation and the tracker item it is about** (SKEIN-1375),
/// and the tool refuses a recommendation that is not one of the options, or an item that is not a
/// tracker id, filing nothing.
///
/// What would make it fail: either field left out of the file the cockpit reads; a recommendation
/// filed that the owner cannot press; an item filed that the server would post on blindly.
#[test]
fn a_question_carries_its_recommendation_and_item() {
    let b = Box_::new("skein-tools-it-askrec");
    let dir = b.at("fleet/.skein/outbox/example");
    fs::create_dir_all(&dir).unwrap();
    let opts = json!(["Drop it", "Keep it"]);
    let (got, said) = b.call_said(
        "example",
        "skein_ask_person",
        json!({"question": "keep it?", "options": opts, "recommended": "keep it"}),
    );
    assert_eq!(got["error"], "recommended-must-be-an-option", "{got}");
    assert_eq!(
        said,
        "skein: recommended has to be one of the options, word for word."
    );
    let (got, said) = b.call_said(
        "example",
        "skein_ask_person",
        json!({"question": "keep it?", "options": opts, "item": "skein-12"}),
    );
    assert_eq!(got["error"], "item-must-be-a-tracker-id", "{got}");
    assert_eq!(
        said,
        "skein: item is a tracker item's id, such as SKEIN-12."
    );
    assert_eq!(
        fs::read_dir(&dir).unwrap().count(),
        0,
        "a refused ask left a file"
    );

    let (got, _) = b.call_said(
        "example",
        "skein_ask_person",
        json!({"question": "keep it?", "options": opts, "recommended": "Keep it", "item": "SKEIN-12"}),
    );
    let id = got["id"].as_str().unwrap_or_else(|| panic!("{got}"));
    let filed: Value =
        serde_json::from_str(&fs::read_to_string(dir.join(format!("{id}.json"))).unwrap()).unwrap();
    assert_eq!(
        (&filed["body"]["recommended"], &filed["body"]["item"]),
        (&json!("Keep it"), &json!("SKEIN-12")),
        "{filed}"
    );
}

/// **`skein_requests` lists a question with the owner's answer, from the inbox only**: answered
/// with the chosen label, dismissed, or waiting whatever the file says.
///
/// What would make it fail: the `question` queue missing from `QUEUES`; the answer read from the
/// file's `state` or `answer`; the approved inbox shapes not matched, or matched as a prefix of a
/// longer id.
#[test]
fn a_question_is_answered_only_from_the_inbox() {
    let b = Box_::new("skein-tools-it-askanswer");
    for (id, at) in [("q-1", "10:00"), ("q-2", "10:01"), ("q-3", "10:02")] {
        b.file(
            "example",
            json!({"schema": 1, "id": id, "kind": "question", "at": format!("2026-09-24T{at}:00Z"),
                   "state": "answered", "answer": "Drop it",
                   "body": {"question": "keep it?", "options": ["Drop it", "Keep it"],
                            "state": "answered", "answer": "Drop it"}}),
        );
    }
    b.answered(1, &question_json("q-1", Some("Keep it")));
    b.answered(2, &question_json("q-2", None));
    b.answered(3, &question_json("q-30", Some("Drop it")));
    let got = b.call("example", "skein_requests", json!({}));
    let rows: Vec<(String, String, Value)> = got["requests"]
        .as_array()
        .unwrap_or_else(|| panic!("{got}"))
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap().to_string(),
                r["state"].as_str().unwrap().to_string(),
                r["answered"].clone(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            ("q-1".into(), "answered".into(), json!("Keep it")),
            ("q-2".into(), "dismissed".into(), Value::Null),
            ("q-3".into(), "waiting".into(), Value::Null),
        ],
        "{got}"
    );
}

/// **A question in the box's outbox is listed from its envelope: `received` reads as still waiting,
/// and `refused` reads as refused with skein's reason** (SKEIN-1517), so the box can tell a question
/// skein has from one it turned away, and what to change.
///
/// What would make it fail: `skein_requests` not reading the outbox (no rows); `received` reported
/// as an answer (the band and the keeper count only `waiting`); `refused` read as waiting, or its
/// reason dropped or put where an owner's answer goes.
#[test]
fn an_outbox_question_reads_received_as_waiting_and_refused_with_its_reason() {
    let b = Box_::new("skein-tools-it-outbox");
    for (id, at) in [("q-1", "10:00"), ("q-2", "10:01")] {
        b.put(
            &format!("fleet/.skein/outbox/example/{id}.json"),
            &json!({"schema": 1, "id": id, "kind": "question", "at": format!("2026-12-15T{at}:00Z"),
                    "body": {"question": "keep it?", "options": ["Keep it"]}})
            .to_string(),
        );
    }
    b.answered(
        1,
        &answer_json("question", "q-1", "received", None, "2026-12-15T10:00:02Z"),
    );
    b.answered(
        2,
        &answer_json(
            "question",
            "q-2",
            "refused",
            Some("an empty question"),
            "2026-12-15T10:01:02Z",
        ),
    );
    let got = b.call("example", "skein_requests", json!({}));
    let rows: Vec<Value> = got["requests"]
        .as_array()
        .unwrap_or_else(|| panic!("{got}"))
        .iter()
        .map(|r| {
            json!([
                r["id"],
                r["state"],
                r["received"],
                r["why"],
                r["answered"],
                r["question"]
            ])
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            json!(["q-1", "waiting", true, null, null, "keep it?"]),
            json!([
                "q-2",
                "refused",
                null,
                "an empty question",
                null,
                "keep it?"
            ]),
        ],
        "{got}"
    );
}

/// **A file in the box's outbox whose name skein cannot read as an id is listed as unreadable, with
/// why** (SKEIN-1907): skein reads only `<id>.json` and answers by id, so such a file is never
/// answered, and this list is the one place the box learns it was lost.
///
/// What would make it fail: `skein_requests` not listing such files (no `unreadable` rows); a name
/// skein does read listed as unreadable (the question or the dot-named file the tools write first);
/// the row without its reason, or without when skein deletes it, seven days after it was written
/// (SKEIN-1908).
#[test]
fn a_file_in_the_outbox_skein_cannot_name_is_listed_as_unreadable() {
    let b = Box_::new("skein-tools-it-unreadable");
    let envelope = json!({"schema": 1, "id": "q-1", "kind": "question",
        "at": "2026-12-15T10:00:00Z", "body": {"question": "keep it?", "options": ["Keep it"]}})
    .to_string();
    for name in [
        "q-1.json",
        "q 2.json",
        "-q3.json",
        "q..4.json",
        "q-5",
        ".tmp.q-6",
    ] {
        b.put(&format!("fleet/.skein/outbox/example/{name}"), &envelope);
    }
    let got = b.call("example", "skein_requests", json!({}));
    let rows = got["requests"]
        .as_array()
        .unwrap_or_else(|| panic!("{got}"));
    let mut unreadable: Vec<String> = rows
        .iter()
        .filter(|r| r["state"] == "unreadable")
        .map(|r| {
            assert_eq!(r["queue"], "envelope", "{r}");
            assert_eq!(
                r["why"],
                "skein never read it, because its file name is not <id>.json with an id of 1 to \
                 64 letters, digits, dots, dashes and underscores, not starting with a dash and \
                 without \"..\". Nothing will answer it, and skein deletes it seven days after \
                 it was last written. To ask it, file it again with its tool, such as \
                 skein_ask_person, which names the file for you.",
                "{r}"
            );
            let at = |field: &str| {
                chrono::NaiveDateTime::parse_from_str(
                    r[field].as_str().unwrap(),
                    "%Y-%m-%dT%H:%M:%SZ",
                )
                .unwrap_or_else(|e| panic!("{field}: {e}: {r}"))
            };
            assert_eq!(
                at("deleted_at") - at("asked"),
                chrono::Duration::days(7),
                "{r}"
            );
            r["id"].as_str().unwrap().to_string()
        })
        .collect();
    unreadable.sort();
    assert_eq!(
        unreadable,
        ["-q3.json", "q 2.json", "q-5", "q..4.json"],
        "{got}"
    );
    let rest: Vec<(&Value, &Value)> = rows
        .iter()
        .filter(|r| r["state"] != "unreadable")
        .map(|r| (&r["id"], &r["state"]))
        .collect();
    assert_eq!(
        rest,
        [(&json!("q-1"), &json!("waiting"))],
        "a file skein never reads is listed as a waiting question: {got}"
    );
}

/// **An envelope skein refused before it could read its kind is listed as refused, with why, for a
/// day after skein refused it, and never as a request of the kind its text claims** (SKEIN-1908).
/// Only the inbox's answer and the wake told the box before.
///
/// Planted: `q-1.json`, not JSON, refused an hour ago; `q-2.json`, a question whose schema skein
/// does not read, refused a minute ago; `q-3.json`, not JSON, refused two days ago; and `q-4.json`,
/// a question skein received.
///
/// What would make it fail: refusals in the `envelope` queue not listed (no `q-1` or `q-2` row);
/// listed with no reason; listed past a day (a `q-3` row); `q-2` listed as a waiting question,
/// or counted against the limit of five.
#[test]
fn an_envelope_skein_refused_unread_is_listed_for_a_day_with_why() {
    let b = Box_::new("skein-tools-it-refused-unread");
    let outbox = "fleet/.skein/outbox/example";
    b.put(&format!("{outbox}/q-1.json"), "{not json");
    b.put(
        &format!("{outbox}/q-2.json"),
        &json!({"schema": 2, "id": "q-2", "kind": "question", "at": "2026-12-15T10:02:00Z",
                "body": {"question": "keep it?", "options": ["Keep it"]}})
        .to_string(),
    );
    b.put(&format!("{outbox}/q-3.json"), "{not json");
    b.put(
        &format!("{outbox}/q-4.json"),
        &json!({"schema": 1, "id": "q-4", "kind": "question", "at": "2026-12-15T10:04:00Z",
                "body": {"question": "keep it?", "options": ["Keep it"]}})
        .to_string(),
    );
    let not_json = "it is not one JSON object";
    let schema = "its schema is not 1";
    b.answered(
        1,
        &answer_json(
            "envelope",
            "q-1",
            "refused",
            Some(not_json),
            &stamp_ago(3600),
        ),
    );
    b.answered(
        2,
        &answer_json("envelope", "q-2", "refused", Some(schema), &stamp_ago(60)),
    );
    b.answered(
        3,
        &answer_json(
            "envelope",
            "q-3",
            "refused",
            Some(not_json),
            &stamp_ago(2 * 86400),
        ),
    );
    b.answered(
        4,
        &answer_json("question", "q-4", "received", None, &stamp_ago(30)),
    );

    let got = b.call("example", "skein_requests", json!({}));
    let mut rows: Vec<Value> = got["requests"]
        .as_array()
        .unwrap_or_else(|| panic!("{got}"))
        .iter()
        .map(|r| json!([r["id"], r["queue"], r["state"], r["why"]]))
        .collect();
    rows.sort_by_key(|r| r[0].to_string());
    assert_eq!(
        rows,
        vec![
            json!(["q-1", "envelope", "refused", not_json]),
            json!(["q-2", "envelope", "refused", schema]),
            json!(["q-4", "question", "waiting", null]),
        ],
        "{got}"
    );

    // Four more questions make five waiting with q-4, which q-2 does not join: the sixth is refused.
    for i in 5..=8 {
        let got = b.call(
            "example",
            "skein_ask_person",
            json!({"question": format!("q{i}?")}),
        );
        assert!(got["id"].is_string(), "question {i} was refused: {got}");
    }
    let sixth = b.call("example", "skein_ask_person", json!({"question": "sixth?"}));
    assert_eq!(sixth["error"], "at-cap", "{sixth}");
    let mut waiting: Vec<String> = sixth["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap().to_string())
        .collect();
    waiting.retain(|w| w.len() == 3);
    assert_eq!(waiting, ["q-4"], "{sixth}");
}

/// **`skein_withdraw` refuses, up front, an id that names no request skein reads: one taken from a
/// file skein never reads, naming that file, and one skein refused unread** (SKEIN-1908). skein
/// would refuse either withdrawal, so writing it only made the box wait to be told.
///
/// What would make it fail: either withdrawal written into the outbox (an `id` comes back, and a
/// `withdraw` envelope is there); the refusal not naming the unreadable file.
#[test]
fn a_withdrawal_of_a_file_skein_never_reads_is_refused_naming_the_file() {
    let b = Box_::new("skein-tools-it-withdraw-unread");
    let outbox = "fleet/.skein/outbox/example";
    let question = |id: &str| {
        json!({"schema": 1, "id": id, "kind": "question", "at": "2026-12-15T10:00:00Z",
               "body": {"question": "keep it?", "options": ["Keep it"]}})
        .to_string()
    };
    b.put(&format!("{outbox}/my question.json"), &question("q-1"));
    b.put(&format!("{outbox}/q-2.json"), "{not json");
    b.answered(
        1,
        &answer_json(
            "envelope",
            "q-2",
            "refused",
            Some("it is not one JSON object"),
            &stamp_ago(60),
        ),
    );

    let (got, said) = b.call_said("example", "skein_withdraw", json!({"id": "q-1"}));
    assert_eq!(
        (&got["error"], &got["file"]),
        (&json!("unreadable"), &json!("my question.json")),
        "{got}"
    );
    assert_eq!(
        said,
        "skein: q-1 is in your outbox as my question.json, a file skein never reads, because its \
         name is not q-1.json. It was never a request, so there is nothing to withdraw; skein \
         deletes it seven days after it was last written. skein_requests lists it as unreadable."
    );
    let (got, said) = b.call_said("example", "skein_withdraw", json!({"id": "q-2"}));
    assert_eq!(got["error"], "refused-unread", "{got}");
    assert_eq!(
        said,
        "skein: q-2 was refused when skein read it (it is not one JSON object), so it was never a \
         request and there is nothing to withdraw."
    );
    let mut left: Vec<String> = fs::read_dir(b.at(outbox))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(
        left,
        ["my question.json", "q-2.json"],
        "a withdrawal was written"
    );
}

/// **`skein_withdraw` refuses, up front, a question skein already refused when it read it, quoting
/// skein's why** (SKEIN-1910). skein refuses a withdrawal of it (`asks::judge_withdrawal`), so
/// writing one only made the box wait to be told.
///
/// What would make it fail: the withdrawal written into the outbox (an `id` comes back, and an
/// envelope is there beside the question); the refusal not quoting skein's why.
#[test]
fn a_withdrawal_of_a_question_skein_refused_is_refused_with_its_why() {
    let b = Box_::new("skein-tools-it-withdraw-refused");
    let outbox = "fleet/.skein/outbox/example";
    b.put(
        &format!("{outbox}/q-1.json"),
        &json!({"schema": 1, "id": "q-1", "kind": "question", "at": "2026-12-15T10:00:00Z",
                "body": {"question": "keep it?", "options": ["Keep it"]}})
        .to_string(),
    );
    let why = "you already have 5 questions waiting; ask again once one is answered or dismissed";
    b.answered(
        1,
        &answer_json("question", "q-1", "refused", Some(why), &stamp_ago(60)),
    );

    let (got, said) = b.call_said("example", "skein_withdraw", json!({"id": "q-1"}));
    assert_eq!(
        (&got["error"], &got["queue"], &got["why"]),
        (&json!("refused"), &json!("question"), &json!(why)),
        "{got}"
    );
    assert_eq!(
        said,
        "skein: q-1 was refused when skein read it (you already have 5 questions waiting; ask \
         again once one is answered or dismissed), so it never reached the owner and there is \
         nothing to withdraw."
    );
    let left: Vec<String> = fs::read_dir(b.at(outbox))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    assert_eq!(left, ["q-1.json"], "a withdrawal was written");
}

/// **`skein_withdraw` refuses, up front, an ask about a standing rule, which skein takes none of
/// back** (`box_rules::judge`, SKEIN-2167), rather than say its card leaves the Inbox.
///
/// What would make it fail: the withdrawal written into the outbox.
#[test]
fn a_withdrawal_of_a_rule_ask_is_refused_at_once() {
    let b = Box_::new("skein-tools-it-withdraw-rule");
    b.file(
        "example",
        json!({"schema": 1, "id": "p-1", "kind": "rule", "at": "2026-12-27T10:00:00Z",
               "body": {"change": "add", "text": "no pushes on Friday"}}),
    );
    let (got, said) = b.call_said("example", "skein_withdraw", json!({"id": "p-1"}));
    assert_eq!(got["error"], "rule-asks-stand", "{got}");
    assert!(said.contains("Nothing was withdrawn"), "{said}");
    let left = fs::read_dir(b.at("fleet/.skein/outbox/example")).unwrap();
    assert_eq!(left.count(), 1, "a withdrawal was written");
}

/// **A measure that was asked for is no error where skein has written no signal file** (SKEIN-2167).
///
/// What would make it fail: the missing file's `error` passed on with the ask, so the call is an
/// error beside a sentence saying it worked.
#[test]
fn a_measure_asked_with_no_signal_file_is_no_error() {
    let b = Box_::new("skein-tools-it-measure-blind");
    fs::create_dir_all(b.at("fleet/.skein/outbox/example")).unwrap();
    let (got, _) = b.call_said("example", "skein_resources", json!({"measure": "disk"}));
    assert_eq!(got["measure"], "asked", "{got}");
    assert!(got.get("error").is_none(), "{got}");
    let filed = fs::read_dir(b.at("fleet/.skein/outbox/example")).unwrap();
    assert_eq!(filed.count(), 1, "nothing was asked");
}

/// **`skein_requests` reads a request's id as skein does: an outbox envelope's from its file name;
/// and it says a refused withdrawal beside the request it named without mistaking the withdrawal's why
/// for the request's** (SKEIN-1910).
///
/// Planted: the withdrawals `x-late.json` and `x-early.json`, whose text says other ids, refused by
/// skein under their file names, of `q-4`, which the owner answered, and of `q-5`, which nobody
/// has.
///
/// What would make it fail: a withdrawal read by its `id` field (no `withdrawal` beside q-4 or
/// q-5); the withdrawal's why read as q-4's answer, or q-5's (which ended the call).
#[test]
fn a_request_id_is_read_as_skein_reads_it() {
    let b = Box_::new("skein-tools-it-ids");
    let outbox = "fleet/.skein/outbox/example";
    let put = |name: &str, v: Value| b.put(&format!("{outbox}/{name}.json"), &v.to_string());
    for id in ["q-4", "q-5"] {
        put(
            id,
            json!({"schema": 1, "id": id, "kind": "question", "at": "2026-12-15T10:04:00Z",
                   "body": {"question": "keep it?", "options": ["Keep it"]}}),
        );
    }
    put(
        "x-late",
        json!({"schema": 1, "id": "x-other", "kind": "withdraw", "at": "2026-12-15T10:09:00Z",
               "withdraws": "q-4"}),
    );
    put(
        "x-early",
        json!({"schema": 1, "id": "x-else", "kind": "withdraw", "at": "2026-12-15T10:09:00Z",
               "withdraws": "q-5"}),
    );
    let mut answered = answer_value("question", "q-4", "answered", None, &stamp_ago(90));
    answered["answers"]["said"] = json!("Keep it");
    b.answered(1, &answered.to_string());
    let late = "question q-4 was already answered at 2026-12-15T10:08:00Z, before skein read your withdrawal";
    b.answered(
        2,
        &answer_json("withdraw", "x-late", "refused", Some(late), &stamp_ago(30)),
    );
    let unknown = "skein has no request q-5 from you";
    b.answered(
        3,
        &answer_json(
            "withdraw",
            "x-early",
            "refused",
            Some(unknown),
            &stamp_ago(30),
        ),
    );

    let got = b.call("example", "skein_requests", json!({}));
    let mut rows: Vec<Value> = got["requests"]
        .as_array()
        .unwrap_or_else(|| panic!("{got}"))
        .iter()
        .map(|r| {
            json!([
                r["queue"],
                r["id"],
                r["state"],
                r["answered"],
                r["withdrawal"]
            ])
        })
        .collect();
    rows.sort_by_key(|r| r[1].to_string());
    assert_eq!(
        rows,
        vec![
            json!(["question", "q-4", "answered", "Keep it",
                   {"id": "x-late", "state": "refused", "why": late}]),
            json!(["question", "q-5", "waiting", null,
                   {"id": "x-early", "state": "refused", "why": unknown}]),
        ],
        "{got}"
    );
}

/// **A box replaces a question with `skein_ask_person`'s `supersedes` and takes one back with
/// `skein_withdraw`, each an envelope in its outbox; `skein_requests` lists a withdrawn or replaced
/// question for a day, and says what a question withdrawn too late was decided as** (SKEIN-1517,
/// slice 4).
///
/// What would make it fail: a replacement counted against the limit (refused with five waiting);
/// `supersedes` or `withdraws` not written into the envelope; a request the box never filed
/// accepted; a withdrawn or replaced question dropped at once, or kept past a day; a refused
/// withdrawal not said beside the question it named.
#[test]
fn a_box_withdraws_and_replaces_its_questions_and_lists_them_for_a_day() {
    let b = Box_::new("skein-tools-it-withdraw");
    let outbox = "fleet/.skein/outbox/example";
    fs::create_dir_all(b.at(outbox)).unwrap();
    let stamp = |ago: i64| {
        (chrono::Utc::now() - chrono::Duration::seconds(ago))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    };
    let told = |n: u32, id: &str, queue: &str, state: &str, extra: Value, ago: i64| {
        let mut fields = json!({"schema": 1, "request": id, "queue": queue, "state": state});
        fields
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        b.answered(
            n,
            &json!({"from": "skein", "to": "example", "kind": "answer", "body": "-",
                    "ts": stamp(ago), "answers": fields})
            .to_string(),
        );
    };
    for i in 1..=5 {
        let id = format!("q-{i}");
        b.put(
            &format!("{outbox}/{id}.json"),
            &json!({"schema": 1, "id": id, "kind": "question",
                    "at": format!("2026-12-15T10:0{i}:00Z"),
                    "body": {"question": "keep it?", "options": ["Keep it"]}})
            .to_string(),
        );
        told(i, &id, "question", "received", json!({}), 60);
    }

    let got = b.call(
        "example",
        "skein_ask_person",
        json!({"question": "keep the fixtures table?", "supersedes": "q-1"}),
    );
    let new = got["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{got}"))
        .to_string();
    assert_eq!(got["supersedes"], "q-1", "{got}");
    let filed: Value =
        serde_json::from_str(&fs::read_to_string(b.at(&format!("{outbox}/{new}.json"))).unwrap())
            .unwrap();
    assert_eq!(
        (&filed["kind"], &filed["supersedes"]),
        (&json!("question"), &json!("q-1"))
    );
    let nothing = b.call(
        "example",
        "skein_ask_person",
        json!({"question": "x?", "supersedes": "q-9"}),
    );
    assert_eq!(nothing["error"], "no-such-question", "{nothing}");

    let got = b.call("example", "skein_withdraw", json!({"id": "q-2"}));
    let wid = got["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{got}"))
        .to_string();
    let filed: Value =
        serde_json::from_str(&fs::read_to_string(b.at(&format!("{outbox}/{wid}.json"))).unwrap())
            .unwrap();
    assert_eq!(
        (&filed["kind"], &filed["withdraws"], filed.get("body")),
        (&json!("withdraw"), &json!("q-2"), None)
    );
    for id in ["q-9", wid.as_str()] {
        let refused = b.call("example", "skein_withdraw", json!({"id": id}));
        assert_eq!(refused["error"], "no-such-request", "{id}: {refused}");
    }

    // What skein answered: q-1 replaced an hour ago, q-2 withdrawn now, q-3 withdrawn two days
    // ago, and q-4 answered before the box's withdrawal of it was read.
    told(1, "q-1", "question", "superseded", json!({"by": new}), 3600);
    told(2, "q-2", "question", "withdrawn", json!({"by": wid}), 5);
    told(
        3,
        "q-3",
        "question",
        "withdrawn",
        json!({"by": "x-old"}),
        2 * 86400,
    );
    told(
        4,
        "q-4",
        "question",
        "answered",
        json!({"said": "Keep it", "question": "keep it?"}),
        60,
    );
    b.put(
        &format!("{outbox}/x-late.json"),
        &json!({"schema": 1, "id": "x-late", "kind": "withdraw", "at": "2026-12-15T10:09:00Z",
                "withdraws": "q-4"})
        .to_string(),
    );
    told(
        6,
        "x-late",
        "withdraw",
        "refused",
        json!({"why": "question q-4 was already answered at 2026-12-15T10:08:00Z, before skein read your withdrawal"}),
        30,
    );

    let got = b.call("example", "skein_requests", json!({}));
    let rows: Vec<Value> = got["requests"]
        .as_array()
        .unwrap_or_else(|| panic!("{got}"))
        .iter()
        .filter(|r| r["id"].as_str().is_some_and(|id| id.len() == 3))
        .map(|r| json!([r["id"], r["state"], r["by"], r["withdrawal"]]))
        .collect();
    assert_eq!(
        rows,
        vec![
            json!(["q-1", "superseded", new, null]),
            json!(["q-2", "withdrawn", wid, null]),
            json!([
                "q-4",
                "answered",
                null,
                {"id": "x-late", "state": "refused",
                 "why": "question q-4 was already answered at 2026-12-15T10:08:00Z, before skein read your withdrawal"}
            ]),
            json!(["q-5", "waiting", null, null]),
        ],
        "{got}"
    );
}

/// **The line skein delivers for an answer is the one `skein_requests` reads**: skein's own
/// `asks::answer`, quoting a question with a `"` and `", answered "` in it, into the box's inbox,
/// and the tool reading back the owner's answer whole, and `late` for the box that had started
/// another turn since it asked (SKEIN-1634).
///
/// What would make it fail: the tool's question shapes drifting from `send_question_answer`'s (the
/// rows read `waiting`); the quote matched as anything but a JSON string, so the answer read is
/// the question's tail; `late` not read from the line, or set on the on-time answer.
#[test]
fn the_answer_skein_delivers_is_the_one_skein_requests_reads() {
    let _lock = common::env_lock();
    let b = Box_::new("skein-tools-it-quoted");
    let mut env = common::env_pins();
    env.set("SKEIN_HOME", b.at("home"));
    env.set("SKEIN_FLEET_ROOT", b.at("fleet"));
    b.put(
        "home/places/example.json",
        r#"{"sandbox":"example","ns_pid":0,"home":"","tree":""}"#,
    );
    // The turn that asked q-1 at 10:00, and the next prompt at 10:05, before q-2 was asked.
    b.put(
        "home/boxes/example/claude-projects/-boxes-example-tree/s.jsonl",
        &[
            json!({"type":"user","timestamp":"2026-09-24T09:59:00Z","promptId":"p-1","message":{"content":"go"}}),
            json!({"type":"user","timestamp":"2026-09-24T10:05:00Z","promptId":"p-2","message":{"content":"next"}}),
        ]
        .map(|l| l.to_string())
        .join("\n"),
    );
    let question = r#"keep "it", answered "no"?"#;
    let mut asks = Vec::new();
    for (id, at) in [("q-1", "10:00"), ("q-2", "10:06")] {
        b.file(
            "example",
            json!({"schema": 1, "id": id, "kind": "question", "at": format!("2026-09-24T{at}:00Z"),
                   "body": {"question": question, "options": ["Keep it"]}}),
        );
        asks.push(skein::asks::Ask {
            id: id.into(),
            box_name: "example".into(),
            question: question.into(),
            options: vec!["Keep it".into()],
            ..Default::default()
        });
    }
    for ask in &asks {
        skein::asks::answer(ask, &skein::asks::Reply::Answer("Keep it".into())).expect("answered");
    }

    let got = b.call_in(
        &b.at("home/boxes/example"),
        "example",
        "skein_requests",
        json!({}),
    );
    let rows: Vec<(String, String, Value, Value)> = got["requests"]
        .as_array()
        .unwrap_or_else(|| panic!("{got}"))
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap().to_string(),
                r["state"].as_str().unwrap().to_string(),
                r["answered"].clone(),
                r["late"].clone(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (
                "q-1".into(),
                "answered".into(),
                json!("Keep it"),
                json!(true)
            ),
            (
                "q-2".into(),
                "answered".into(),
                json!("Keep it"),
                Value::Null
            ),
        ],
        "{got}"
    );
}

/// **`skein_request_package` files through the verb's own entry point, one `package` envelope
/// in this box's own outbox (SKEIN-1517, slice 7), with the agent's `why` in its body, and answers
/// with the id and the verb's sentence**; and it is capped at five waiting, with the ending the owner chose for this queue:
/// "granted or denied", where a question's is "answered or dismissed".
///
/// What would make it fail: the tool writing the file itself (no launcher sentence, and a second
/// copy of the package-name rules); the id not parsed from what the verb said; `--why` not
/// passed, or not written into the request by the verb; the cap not applied to this
/// queue, or its sentence ending as a question's does.
#[test]
fn a_package_request_goes_through_the_launcher_and_is_capped() {
    let b = Box_::new("skein-tools-it-askpkg");
    b.with_skein();
    fs::create_dir_all(b.at("fleet/.skein/outbox/example")).unwrap();
    let (got, said) = b.call_said(
        "example",
        "skein_request_package",
        json!({"manager": "apt", "packages": ["libnss3"], "why": "chromium needs it to start"}),
    );
    let id = got["id"].as_str().unwrap_or_else(|| panic!("{got} {said}"));
    assert_eq!(got["state"], "waiting", "{got}");
    assert!(
        said.starts_with(&format!(
            "skein: asked the fleet for apt (libnss3). Request {id} is pending approval."
        )),
        "{said}"
    );
    let filed: Value = serde_json::from_str(
        &fs::read_to_string(b.at(&format!("fleet/.skein/outbox/example/{id}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(filed["kind"], "package", "{filed}");
    assert_eq!(filed["body"]["manager"], "apt", "{filed}");
    assert_eq!(filed["body"]["packages"], json!(["libnss3"]));
    assert_eq!(
        filed["body"]["why"], "chromium needs it to start",
        "{filed}"
    );
    assert!(
        !b.at("fleet/.skein/substrate/requests/example").exists(),
        "a box with an outbox filed in its old drop-box"
    );
    let id = id.to_string();

    // Four more waiting, filed by hand in the verb's shape, make five.
    for n in 1..5 {
        let rid = format!("2026010{n}-000000-1");
        b.put(
            &format!("fleet/.skein/outbox/example/{rid}.json"),
            &json!({"schema": 1, "id": rid, "kind": "package",
                    "at": format!("2026-01-0{n}T00:00:00Z"),
                    "body": {"manager": "apt", "packages": [format!("p{n}")], "why": "x"}})
            .to_string(),
        );
    }
    let (got, said) = b.call_said(
        "example",
        "skein_request_package",
        json!({"manager": "npm", "packages": ["left-pad"], "why": "the build script wants it"}),
    );
    assert_eq!(got["error"], "at-cap", "{got} {said}");
    assert_eq!(
        said,
        format!(
            "skein: you already have 5 waiting: 20260101-000000-1, 20260102-000000-1, \
             20260103-000000-1, 20260104-000000-1, {id}. Ask again once one is granted or denied. \
             skein_requests lists them."
        )
    );
}

/// **A package request without a `why` is refused, and nothing is filed**: missing, blank, not
/// text, or more than one line.
///
/// What would make it fail: the tool not checking `why` before it calls the verb — the
/// verb files a request with or without one, because the sudo shim never has one, so only the
/// tool can require it.
#[test]
fn a_package_request_without_a_why_is_refused() {
    let b = Box_::new("skein-tools-it-askwhy");
    b.with_skein();
    fs::create_dir_all(b.at("fleet/.skein/outbox/example")).unwrap();
    for (what, args) in [
        (
            "missing",
            json!({"manager": "apt", "packages": ["libnss3"]}),
        ),
        (
            "blank",
            json!({"manager": "apt", "packages": ["libnss3"], "why": "  "}),
        ),
        (
            "not text",
            json!({"manager": "apt", "packages": ["libnss3"], "why": 7}),
        ),
        (
            "two lines",
            json!({"manager": "apt", "packages": ["libnss3"], "why": "a\nb"}),
        ),
    ] {
        let got = b.call("example", "skein_request_package", args);
        assert_eq!(got["error"], "why-must-be-text", "{what}: {got}");
    }
    assert_eq!(
        fs::read_dir(b.at("fleet/.skein/outbox/example"))
            .unwrap()
            .count(),
        0,
        "a request with no why was filed"
    );
}

// ------------------------------------------------------------------------------------------------
// skein_clean (SKEIN-1356)
// ------------------------------------------------------------------------------------------------

/// An RFC3339 stamp `ago` seconds in the past, as skein writes them.
fn stamp_ago(ago: i64) -> String {
    (chrono::Utc::now() - chrono::Duration::seconds(ago))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

/// Box `web-main` under the fixture's fleet root, laid out as a real one is, with `$HOME` its own
/// home. Planted: a download cache holding a link to `outside/keep`, a build directory, a
/// session's scratchpad (listed as running, `listed_with`), the agent's own notes in `~/.cache`
/// (not on the list), and the repo's shared cache with cargo's credentials in it (never on the
/// list).
struct Cleanable {
    root: std::path::PathBuf,
    cache: std::path::PathBuf,
    outside: std::path::PathBuf,
}

impl Cleanable {
    fn plant(b: &Box_) -> Cleanable {
        let root = b.at("fleet/web-main");
        let cache = b.at("home/repos/web/store/cache");
        let outside = b.at("outside/keep");
        for rel in [
            "fleet/web-main/home/.cache/pip/wheels/x.whl",
            "fleet/web-main/home/.cache/agent-notes/today.md",
            "fleet/web-main/home/.cache/skein/claude/claude-1000/-p/old/notes",
            "fleet/web-main/tree/target/debug/big",
            "outside/keep/precious",
            "home/repos/web/store/cache/pip/http/x",
            "home/repos/web/store/cache/cargo/registry/cache/x.crate",
            "home/repos/web/store/cache/cargo/credentials.toml",
        ] {
            b.put(rel, "data");
        }
        std::os::unix::fs::symlink(&outside, root.join("home/.cache/pip/evil")).unwrap();
        *b.home.borrow_mut() = Some(root.join("home"));
        Cleanable {
            root,
            cache,
            outside,
        }
    }

    fn pip(&self) -> String {
        self.root.join("home/.cache/pip").display().to_string()
    }

    /// skein's list for the box, in the signal file. `others` is (running, unknown) for the
    /// repo's other boxes, `quiet` when skein last saw none of them running.
    fn listed(
        &self,
        b: &Box_,
        box_root: &std::path::Path,
        others: (u64, u64),
        quiet: Option<String>,
    ) {
        self.listed_ago(b, box_root, others, quiet, 30)
    }

    /// [`Cleanable::listed`], with the list itself written `ago` seconds in the past.
    fn listed_ago(
        &self,
        b: &Box_,
        box_root: &std::path::Path,
        others: (u64, u64),
        quiet: Option<String>,
        ago: i64,
    ) {
        self.listed_with(b, box_root, others, quiet, ago, Vec::new())
    }

    /// [`Cleanable::listed_ago`], with `extra` items on the box's list after the planted three.
    fn listed_with(
        &self,
        b: &Box_,
        box_root: &std::path::Path,
        others: (u64, u64),
        quiet: Option<String>,
        ago: i64,
        extra: Vec<Value>,
    ) {
        let item = |path: std::path::PathBuf, kind: &str| json!({"path": path.display().to_string(), "shown": "x", "kind": kind, "bytes": 4096});
        let mut pad = item(
            self.root
                .join("home/.cache/skein/claude/claude-1000/-p/old"),
            "scratchpad",
        );
        // skein's word from its last tick: a process of the box carries this session's id.
        pad["session_running"] = json!(true);
        let mut items = vec![
            item(self.root.join("home/.cache/pip"), "download cache"),
            item(self.root.join("tree/target"), "build output"),
            pad,
        ];
        items.extend(extra);
        let file = json!({
            "at": stamp_ago(5),
            "disk": {"mb": 2048, "limit_mb": 10240, "fleet": "under", "fleet_over_by_mb": 0},
            "asks": [],
            "clean": {
                "at": stamp_ago(ago),
                "box_root": box_root.display().to_string(),
                "items": items,
                "repo_cache": {
                    "path": self.cache.display().to_string(),
                    "bytes": 8192,
                    "items": [
                        item(self.cache.join("pip"), "download cache"),
                        item(self.cache.join("cargo/registry"), "download cache"),
                    ],
                    "others_running": others.0,
                    "others_unknown": others.1,
                    "none_running_at": quiet,
                },
            },
        });
        b.put("state/signals/resources.json", &file.to_string());
    }
}

fn clean_said(b: &Box_, paths: &[String]) -> (Value, String) {
    b.call_said("web-main", "skein_clean", json!({ "paths": paths }))
}

/// Set `path`'s modification time an hour back: written well before skein listed it.
fn written_an_hour_ago(path: &std::path::Path) {
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    fs::File::open(path).unwrap().set_modified(then).unwrap();
}

/// A pnpm `node_modules` and a build's old copies, planted beside [`Cleanable::plant`]'s fixture,
/// and the two items skein lists for them (SKEIN-1609).
///
/// The `node_modules` is listed at 100M, as skein's walk of it sizes it, and holds one package
/// whose file is a hard link into pnpm's store, which stays, and 1M of its own. The old copies
/// item is `tree/target/debug`, whose parts are an old hash's `.rlib` (a file) and an old
/// incremental directory, both written an hour before the list; the newest build's `.rlib` and
/// incremental directory are not parts.
struct Extras {
    modules: std::path::PathBuf,
    store_file: std::path::PathBuf,
    debug: std::path::PathBuf,
    old_rlib: std::path::PathBuf,
    old_incr: std::path::PathBuf,
    new_rlib: std::path::PathBuf,
    new_incr: std::path::PathBuf,
}

impl Extras {
    fn plant(b: &Box_, c: &Cleanable) -> Extras {
        let modules = c.root.join("tree/web/node_modules");
        let store_file = c
            .root
            .join("home/.local/share/pnpm/store/v3/files/ab/left-pad");
        b.put(
            "fleet/web-main/home/.local/share/pnpm/store/v3/files/ab/left-pad",
            "module.exports = pad",
        );
        fs::create_dir_all(modules.join(".pnpm/left-pad/node_modules/left-pad")).unwrap();
        fs::hard_link(
            &store_file,
            modules.join(".pnpm/left-pad/node_modules/left-pad/index.js"),
        )
        .unwrap();
        // 1M of its own, and not a run of one byte a compressing filesystem could fold away.
        let mut x: u32 = 2463534242;
        let own: Vec<u8> = (0..1024 * 1024)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        fs::write(modules.join(".modules.yaml"), own).unwrap();

        let debug = c.root.join("tree/target/debug");
        let old_rlib = debug.join("deps/libweb-0123456789abcdef.rlib");
        let new_rlib = debug.join("deps/libweb-fedcba9876543210.rlib");
        let old_incr = debug.join("incremental/web-old");
        let new_incr = debug.join("incremental/web-new");
        for f in [&old_rlib, &new_rlib] {
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, "rlib").unwrap();
        }
        for d in [&old_incr, &new_incr] {
            fs::create_dir_all(d.join("s-1")).unwrap();
            fs::write(d.join("s-1/dep-graph.bin"), "graph").unwrap();
        }
        for p in [
            old_incr.join("s-1/dep-graph.bin"),
            old_incr.join("s-1"),
            old_incr.clone(),
            old_rlib.clone(),
        ] {
            written_an_hour_ago(&p);
        }
        Extras {
            modules,
            store_file,
            debug,
            old_rlib,
            old_incr,
            new_rlib,
            new_incr,
        }
    }

    fn items(&self) -> Vec<Value> {
        vec![
            json!({"path": self.modules.display().to_string(), "shown": "x",
                   "kind": "build output", "bytes": 104857600}),
            json!({"path": self.debug.display().to_string(), "shown": "x",
                   "kind": "old build copies", "bytes": 8192,
                   "parts": [self.old_rlib.display().to_string(), self.old_incr.display().to_string()]}),
        ]
    }
}

/// What `path` and everything under it hold on disk, each inode once, links not followed: `du`'s
/// figure, which a clean's measured freed may never exceed.
fn allocated(path: &std::path::Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let mut seen = std::collections::HashSet::new();
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(p) = stack.pop() {
        let m = fs::symlink_metadata(&p).unwrap();
        if seen.insert(m.ino()) {
            total += m.blocks() * 512;
        }
        if m.is_dir() {
            stack.extend(fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
        }
    }
    total
}

/// **A link planted inside a listed cache is removed as a link, and what it leads to is kept**
/// (SKEIN-1356). The same for a listed directory that has itself become a link since skein looked.
///
/// A box writes its own caches, so it can put a link to anything it can name inside one. A
/// removal that follows it empties the target as if it were part of the cache.
///
/// What would make it fail: walking with links followed — `os.stat(…, follow_symlinks=True)` in
/// `remove_tree_at` and `O_NOFOLLOW` dropped from its directory opens — which empties `outside/keep` through
/// `pip/evil`. Watched: with exactly that sabotage, `outside/keep/precious` was removed and this
/// failed.
#[test]
fn a_link_in_a_listed_cache_is_removed_and_its_target_kept() {
    let b = Box_::new("skein-tools-it-clean-link");
    let c = Cleanable::plant(&b);
    c.listed(&b, &c.root, (0, 0), Some(stamp_ago(10)));
    let (got, said) = clean_said(&b, &[c.pip()]);
    // First, so a removal that followed the link is named as that, whatever else it did.
    assert!(
        c.outside.join("precious").exists(),
        "the removal followed a link out of the cache: {got}"
    );
    assert_eq!(
        got["removed"].as_array().map(Vec::len),
        Some(1),
        "{got} {said}"
    );
    assert!(
        !c.root.join("home/.cache/pip").exists(),
        "the cache is still there"
    );
    assert!(said.starts_with("skein: removed 1,"), "{said}");

    // The listed directory itself is now a link to the outside.
    let target = c.root.join("tree/target");
    fs::remove_dir_all(&target).unwrap();
    std::os::unix::fs::symlink(&c.outside, &target).unwrap();
    let (got, _) = clean_said(&b, &[target.display().to_string()]);
    assert_eq!(got["removed"], json!([]), "{got}");
    assert_eq!(got["failed"].as_array().map(Vec::len), Some(1), "{got}");
    assert!(c.outside.join("precious").exists(), "{got}");
    assert!(
        fs::symlink_metadata(&target).is_ok(),
        "the link itself was removed: {got}"
    );
}

/// **A clean that removed something asks skein to measure the box's disk again** (SKEIN-1870), as
/// a `measure` envelope in the box's own outbox (SKEIN-1517), so the figure it is held on is walked
/// at skein's next look and not up to five minutes later. A refused clean asks nothing: it removed
/// nothing.
///
/// What would make it fail: `skein_clean` not filing the ask, or filing it before its refusals.
#[test]
fn a_clean_that_removed_something_asks_to_be_measured_again() {
    let b = Box_::new("skein-tools-it-clean-measure");
    let c = Cleanable::plant(&b);
    c.listed(&b, &c.root, (0, 0), Some(stamp_ago(10)));
    let outbox = b.at("fleet/.skein/outbox/web-main");
    fs::create_dir_all(&outbox).unwrap();
    let measures = || -> Vec<Value> {
        fs::read_dir(&outbox)
            .unwrap()
            .flatten()
            .filter_map(|e| serde_json::from_str::<Value>(&fs::read_to_string(e.path()).ok()?).ok())
            .filter(|m| m["kind"] == "measure" && m["body"] == json!({"what": "disk"}))
            .collect()
    };

    let (got, _) = clean_said(
        &b,
        &[b.at("fleet/web-main/home/.cache/agent-notes")
            .display()
            .to_string()],
    );
    assert_eq!(got["error"], "not-on-the-list", "{got}");
    assert!(
        measures().is_empty(),
        "a clean that removed nothing asked to be measured"
    );

    let (got, said) = clean_said(&b, &[c.pip()]);
    assert_eq!(got["removed"].as_array().map(Vec::len), Some(1), "{got}");
    assert_eq!(
        measures().len(),
        1,
        "a clean that removed something asked nothing: {said}"
    );
}

/// **A path that is not on skein's list is refused, and then nothing is removed**, not even the
/// listed paths asked for beside it (SKEIN-1356). That covers what the agent put in `~/.cache`
/// itself, and cargo's `credentials.toml` in the repo's cache.
///
/// What would make it fail: the tool removing a path on the agent's word (the notes go), or
/// removing what is listed and skipping the rest (the pip cache goes with the refusal). Watched:
/// with the `if missing:` refusal removed, the listed pip cache was removed and this failed.
#[test]
fn a_path_not_on_the_list_is_refused_and_nothing_is_removed() {
    let b = Box_::new("skein-tools-it-clean-list");
    let c = Cleanable::plant(&b);
    c.listed(&b, &c.root, (0, 0), Some(stamp_ago(10)));
    for stray in [
        c.root.join("home/.cache/agent-notes"),
        c.cache.join("cargo/credentials.toml"),
        c.cache.join("cargo"),
        c.outside.clone(),
    ] {
        let asked = vec![c.pip(), stray.display().to_string()];
        let (got, said) = clean_said(&b, &asked);
        assert_eq!(got["error"], "not-on-the-list", "{stray:?}: {got}");
        assert!(said.starts_with("skein: removed nothing."), "{said}");
        assert!(stray.exists(), "{stray:?} was removed");
        assert!(
            c.root.join("home/.cache/pip/wheels/x.whl").exists(),
            "{stray:?}: {got}"
        );
    }
    // The list itself never names them.
    let listing = b.call("web-main", "skein_clean", json!({}));
    let text = listing.to_string();
    assert!(
        !text.contains("agent-notes") && !text.contains("credentials"),
        "{listing}"
    );
}

/// **`skein_clean` passes skein's facts on with each item and keeps the list's own order**,
/// biggest first: no verdict, and no item put first for one (SKEIN-1814; owner, 2026-12-14: the
/// agent judges what is stale). An item may be named by the name the list shows.
///
/// What would make it fail: the tool dropping a fact (no `merged`, no `uncommitted` when it is
/// false), sorting the list by anything of its own, or refusing a path given as its shown name.
/// Watched: with `FACTS` emptied in skein-mcp, `merged` was missing and this failed.
#[test]
fn the_list_carries_skeins_facts_and_no_order_of_its_own() {
    let b = Box_::new("skein-tools-it-clean-facts");
    let c = Cleanable::plant(&b);
    b.put("fleet/web-main/tree/.worktrees/a/target/debug/x", "built");
    let lane = c
        .root
        .join("tree/.worktrees/a/target")
        .display()
        .to_string();
    let worktree = c.root.join("tree/.worktrees/a").display().to_string();
    let file = json!({
        "at": stamp_ago(5),
        "disk": {"mb": 2048, "limit_mb": 10240, "fleet": "under", "fleet_over_by_mb": 0},
        "asks": [],
        "clean": {
            "at": stamp_ago(30),
            "box_root": c.root.display().to_string(),
            "items": [
                {"path": c.pip(), "shown": "~/.cache/pip", "kind": "download cache",
                 "bytes": 8192, "used_at": "2026-12-01T00:00:00Z"},
                {"path": lane, "shown": "tree/.worktrees/a/target", "kind": "build output",
                 "bytes": 4096, "branch": "lane/a", "merged": "merged into master",
                 "uncommitted": false, "unpushed": false, "worktree": worktree},
            ],
        },
    });
    b.put("state/signals/resources.json", &file.to_string());
    let listing = b.call("web-main", "skein_clean", json!({}));
    let items = listing["items"].as_array().expect("a list");
    assert_eq!(items.len(), 2, "{listing}");
    assert_eq!(
        items[0]["path"],
        json!(c.pip()),
        "the order moved: {listing}"
    );
    assert_eq!(items[0]["used_at"], "2026-12-01T00:00:00Z");
    assert_eq!(items[1]["branch"], "lane/a");
    assert_eq!(items[1]["merged"], "merged into master");
    assert_eq!(items[1]["uncommitted"], false, "{listing}");
    assert_eq!(items[1]["unpushed"], false, "{listing}");
    assert_eq!(items[1]["worktree"], json!(worktree));
    assert_eq!(items[1]["safe_now"], true, "{listing}");
    assert!(items[0].get("finished_work").is_none(), "{listing}");

    let (got, said) = clean_said(&b, &["tree/.worktrees/a/target".to_string()]);
    assert_eq!(got["removed"], json!([lane]), "{got} {said}");
}

/// **`skein_clean` totals the caches per worktree, with whether its branch is pushed and whether
/// a process uses it** (SKEIN-1507). Worktree `a` holds a `node_modules` and a `.next`, one of them
/// held by a process skein named, its branch with nothing unpushed; worktree `b` holds a `target`,
/// its branch with commits nothing else has. The download cache belongs to no worktree and is in
/// no total.
///
/// What would make it fail: no `by_worktree` in the listing; a total of one row rather than every
/// row in the worktree (`a` reads 8192 or 4096); `pushed` read the wrong way round; `in_use` not
/// carried from the held row (`a` reads false), or carried to a worktree with nothing held (`b`
/// reads true); or the order not biggest first.
#[test]
fn the_list_totals_each_worktrees_caches_with_its_branch_and_use() {
    let b = Box_::new("skein-tools-it-clean-worktrees");
    let c = Cleanable::plant(&b);
    for rel in [
        "fleet/web-main/tree/.worktrees/a/node_modules/left-pad/index.js",
        "fleet/web-main/tree/.worktrees/a/apps/web/.next/cache/x",
        "fleet/web-main/tree/.worktrees/b/target/debug/x",
    ] {
        b.put(rel, "built");
    }
    let at = |rel: &str| c.root.join(rel).display().to_string();
    let (wa, wb) = (at("tree/.worktrees/a"), at("tree/.worktrees/b"));
    let file = json!({
        "at": stamp_ago(5),
        "disk": {"mb": 2048, "limit_mb": 10240, "fleet": "under", "fleet_over_by_mb": 0},
        "asks": [],
        "clean": {
            "at": stamp_ago(30),
            "box_root": c.root.display().to_string(),
            "items": [
                {"path": c.pip(), "shown": "~/.cache/pip", "kind": "download cache",
                 "bytes": 65536},
                {"path": at("tree/.worktrees/a/node_modules"), "shown": "a/node_modules",
                 "kind": "build output", "bytes": 8192, "branch": "lane/a",
                 "merged": "not merged", "uncommitted": false, "unpushed": false,
                 "worktree": wa},
                {"path": at("tree/.worktrees/b/target"), "shown": "b/target",
                 "kind": "build output", "bytes": 6144, "branch": "lane/b",
                 "merged": "2 commits not in origin/master", "unpushed": true, "worktree": wb},
                {"path": at("tree/.worktrees/a/apps/web/.next"), "shown": "a/.next",
                 "kind": "build output", "bytes": 4096, "branch": "lane/a",
                 "merged": "not merged", "uncommitted": false, "unpushed": false,
                 "worktree": wa, "live": true, "held_by": "next-server (pid 4242)"},
            ],
        },
    });
    b.put("state/signals/resources.json", &file.to_string());
    let listing = b.call("web-main", "skein_clean", json!({}));
    assert_eq!(
        listing["by_worktree"],
        json!([
            {"worktree": wa, "bytes": 12288, "items": 2, "branch": "lane/a",
             "merged": "not merged", "unpushed": false, "pushed": true, "uncommitted": false,
             "in_use": true, "held_by": ["next-server (pid 4242)"]},
            {"worktree": wb, "bytes": 6144, "items": 1, "branch": "lane/b",
             "merged": "2 commits not in origin/master", "unpushed": true, "pushed": false,
             "in_use": false},
        ]),
        "{listing}"
    );
}

/// **A scratchpad is removable unless its session is running, and a running one is refused at
/// the call** (SKEIN-1814): by skein's word from its last tick, and by this box's processes now,
/// though skein said it was not running. A process carries its session's id in its environment
/// as the agent's CLI puts it there; here a real child does, read through the fake root's
/// `/proc/<pid>`, which links to the real one. Once it is gone, the scratchpad goes.
///
/// What would make it fail: scratchpads refused whatever their session (the ended one is
/// refused); the call believing skein's word alone (the live one is offered and removed under its
/// session); skein's word not read (the planted one is offered). Watched: with the `pads` recheck
/// in `clean_rows` removed, the live scratchpad read `safe_now: true` and this failed; with the
/// `session_running` arm removed, the planted one did.
#[test]
fn a_running_sessions_scratchpad_is_refused_at_the_call() {
    let b = Box_::new("skein-tools-it-clean-session");
    let c = Cleanable::plant(&b);
    let pads = "fleet/web-main/home/.cache/skein/claude/claude-1000/-p";
    b.put(&format!("{pads}/live-session/scratchpad/notes"), "mine");
    b.put(&format!("{pads}/ended-session/scratchpad/notes"), "old");
    let live = c
        .root
        .join("home/.cache/skein/claude/claude-1000/-p/live-session")
        .canonicalize()
        .unwrap();
    let ended = c
        .root
        .join("home/.cache/skein/claude/claude-1000/-p/ended-session")
        .canonicalize()
        .unwrap();
    let pad = |p: &std::path::Path, shown: &str| {
        json!({"path": p.display().to_string(), "shown": shown, "kind": "scratchpad",
               "bytes": 4096})
    };
    let root = c.root.canonicalize().unwrap();
    c.listed_with(
        &b,
        &root,
        (0, 0),
        Some(stamp_ago(10)),
        30,
        vec![
            pad(&live, "~/.cache/skein/claude/claude-1000/-p/live-session"),
            pad(&ended, "~/.cache/skein/claude/claude-1000/-p/ended-session"),
        ],
    );
    b.put("root/proc/locks", "");
    b.in_cgroup("/skein/web-main/box");
    let session = Holder(
        Command::new("python3")
            .arg("-c")
            .arg("import time; print('ready', flush=True); time.sleep(60)")
            .env("CLAUDE_CODE_SESSION_ID", "live-session")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .expect("python3"),
    );
    let mut session = session;
    // Read only once it has started: before its exec a child's environment is its parent's.
    let mut line = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(session.0.stdout.take().unwrap()),
        &mut line,
    )
    .unwrap();
    assert_eq!(line.trim(), "ready");
    let pid = session.0.id();
    std::os::unix::fs::symlink(format!("/proc/{pid}"), b.at(&format!("root/proc/{pid}"))).unwrap();
    b.put(
        "root/sys/fs/cgroup/skein/web-main/cgroup.procs",
        &format!("{pid}\n"),
    );

    let listing = b.call("web-main", "skein_clean", json!({}));
    let row = |path: &std::path::Path| {
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["path"] == path.display().to_string())
            .cloned()
            .unwrap_or_else(|| panic!("{path:?} not listed: {listing}"))
    };
    let r = row(&live);
    assert_eq!(r["safe_now"], false, "{r}");
    assert_eq!(
        r["why_not"],
        format!("its session is running in this box: python3 (pid {pid})"),
        "{r}"
    );
    let planted = root.join("home/.cache/skein/claude/claude-1000/-p/old");
    let r = row(&planted);
    assert_eq!(r["why_not"], "its session is running in this box", "{r}");
    assert_eq!(row(&ended)["safe_now"], true, "{listing}");

    let (got, said) = clean_said(&b, &[live.display().to_string()]);
    assert_eq!(got["error"], "not-safe-now", "{got}");
    assert!(
        said.contains("its session is running in this box"),
        "{said}"
    );
    assert!(live.exists(), "a running session's scratchpad was removed");

    let (got, said) = clean_said(
        &b,
        &["~/.cache/skein/claude/claude-1000/-p/ended-session".to_string()],
    );
    assert_eq!(
        got["removed"],
        json!([ended.display().to_string()]),
        "{got} {said}"
    );

    drop(session);
    let (got, said) = clean_said(&b, &[live.display().to_string()]);
    assert_eq!(
        got["removed"],
        json!([live.display().to_string()]),
        "{got} {said}"
    );
}

/// A process that takes an exclusive `flock` on the file it is given and holds it itself, as cargo
/// does. Not `flock(1)` handing its descriptor to a child: `/proc/locks` lists a lock under the pid
/// that took it, and hides it once that pid is gone, so a lock `flock(1)` took and then left to
/// `sleep` is held and not listed (measured: `fdinfo` showed it under pid 0).
const HOLD_A_LOCK: &str = "import fcntl, sys, time\n\
                           f = open(sys.argv[1], 'w')\n\
                           fcntl.flock(f, fcntl.LOCK_EX)\n\
                           time.sleep(60)\n";

/// A child holding an exclusive `flock` on a file, as cargo holds its `.cargo-lock`, killed and
/// reaped however the test ends.
struct Holder(std::process::Child);

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `path` as `/proc/locks` names a file: the device's major and minor in hex, then the inode.
fn proc_locks_name(path: &std::path::Path) -> String {
    use std::os::unix::fs::MetadataExt;
    let dev = fs::metadata(path).unwrap().dev();
    let major = ((dev >> 8) & 0xfff) | ((dev >> 32) & 0xffff_f000);
    let minor = (dev & 0xff) | ((dev >> 12) & 0xffff_ff00);
    format!(
        "{major:02x}:{minor:02x}:{}",
        fs::metadata(path).unwrap().ino()
    )
}

/// The real `/proc/locks` once it does (or does not) list `name`, within ten seconds.
fn proc_locks_when(name: &str, listed: bool) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let text = fs::read_to_string("/proc/locks").unwrap_or_default();
        let has = text.split_whitespace().any(|w| w == name);
        if has == listed {
            return text;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "/proc/locks never {} {name}",
            if listed { "listed" } else { "stopped listing" }
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// **A build directory skein listed as not running is refused when a build holds its cargo lock
/// at the moment of the call, and removed once the lock is gone** (SKEIN-1391). The list can be a
/// minute old; a build started since is as running as one skein saw.
///
/// The lock is real: a child process takes an exclusive `flock` on
/// `tree/target/debug/.cargo-lock` and holds it ([`HOLD_A_LOCK`]), and the real `/proc/locks`, read while it holds it and asserted
/// to list it, is what the server reads as the box's (the fake root stands in for `/`).
///
/// What would make it fail: skein-mcp's listing believing the list's `live` alone and dropping
/// its recheck of `/proc/locks` (the target is removed under the build), or a recheck that refuses
/// whatever the lock says (the second call is refused too). Watched: with the recheck removed from
/// the listing's build-output branch, the first call removed the target and this failed.
#[test]
fn a_build_running_at_the_call_is_refused_though_the_list_says_it_is_not() {
    let b = Box_::new("skein-tools-it-clean-live");
    let c = Cleanable::plant(&b);
    c.listed(&b, &c.root, (0, 0), Some(stamp_ago(10)));
    let target = c.root.join("tree/target");
    let lock = target.join("debug/.cargo-lock");
    b.put("fleet/web-main/tree/target/debug/.cargo-lock", "");
    let name = proc_locks_name(&lock);
    let listed = fs::read_to_string(b.at("state/signals/resources.json")).unwrap();
    assert!(
        !listed.contains("\"live\":true"),
        "the list must say the build is not running: {listed}"
    );

    let mut holder = Holder(
        Command::new("python3")
            .arg("-c")
            .arg(HOLD_A_LOCK)
            .arg(&lock)
            .stdin(Stdio::null())
            .spawn()
            .expect("python3"),
    );
    b.put("root/proc/locks", &proc_locks_when(&name, true));
    let listing = b.call("web-main", "skein_clean", json!({}));
    let row = listing["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "build output")
        .cloned()
        .unwrap_or_else(|| panic!("no build output listed: {listing}"));
    assert_eq!(row["safe_now"], false, "{row}");
    assert_eq!(row["why_not"], "a build is running in it now", "{row}");
    assert_eq!(
        listing["removable_now_bytes"], 12288,
        "everything listed but the running build and the scratchpad can be removed now: {listing}"
    );
    let (got, said) = clean_said(&b, &[target.display().to_string()]);
    assert_eq!(got["error"], "not-safe-now", "{got}");
    assert!(said.contains("a build is running in it now"), "{said}");
    assert!(
        lock.exists(),
        "the target was removed under a running build"
    );

    let _ = holder.0.kill();
    let _ = holder.0.wait();
    b.put("root/proc/locks", &proc_locks_when(&name, false));
    let (got, _) = clean_said(&b, &[target.display().to_string()]);
    assert_eq!(got["removed"].as_array().map(Vec::len), Some(1), "{got}");
    assert!(!target.exists(), "the build ended and its target was kept");
}

/// **What skein's list marks live is refused, whatever its kind, though no cargo lock is held**
/// (SKEIN-1461). skein marks an item live when one of the box's processes runs from it, works in
/// it or holds a file in it open: a test binary in a target, a browser in `~/.cache/ms-playwright`.
/// None of them holds a lock, so the recheck of `/proc/locks` at the call must not overrule it.
///
/// What would make it fail: the listing believing the lock over the list for build output (the
/// target is removed), or reading `live` for build output only (the cache is removed). Watched:
/// with the `elif it.get("live") is True` branch removed, the listing called the target safe now
/// and this failed.
#[test]
fn what_skein_marks_in_use_is_refused_with_no_lock_held() {
    let b = Box_::new("skein-tools-it-clean-inuse");
    let c = Cleanable::plant(&b);
    c.listed(&b, &c.root, (0, 0), Some(stamp_ago(10)));
    let mut file: Value =
        serde_json::from_str(&fs::read_to_string(b.at("state/signals/resources.json")).unwrap())
            .unwrap();
    for it in file["clean"]["items"].as_array_mut().unwrap() {
        it["live"] = json!(true);
    }
    b.put("state/signals/resources.json", &file.to_string());
    b.put("root/proc/locks", "");
    let target = c.root.join("tree/target");
    let pip = c.root.join("home/.cache/pip");

    let listing = b.call("web-main", "skein_clean", json!({}));
    for kind in ["build output", "download cache"] {
        let row = listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["kind"] == kind)
            .cloned()
            .unwrap_or_else(|| panic!("no {kind} listed: {listing}"));
        assert_eq!(row["safe_now"], false, "{row}");
        assert_eq!(
            row["why_not"], "a process in this box is using it now",
            "{row}"
        );
    }
    for path in [&target, &pip] {
        let (got, said) = clean_said(&b, &[path.display().to_string()]);
        assert_eq!(got["error"], "not-safe-now", "{path:?}: {got}");
        assert!(
            said.contains("a process in this box is using it now"),
            "{said}"
        );
        assert!(path.exists(), "{path:?} was removed while in use");
    }
}

/// **A refusal names the process that holds the item**: "cargo (pid 1234) in this box is using it
/// now", in the listing and in the sentence the agent reads when it asks to remove it anyway. The
/// holder is the box's own process whose working directory, program or open file is inside the
/// item. A path above an item holds nothing: the shell works in `$HOME`, above the cache, and
/// node in the checkout, above its target.
///
/// What would make it fail: `holders` finding nothing (the generic words stay), or matching the
/// other way round, a process whose path is above the item. Watched: with `holders` returning
/// `{}`, the first assertion failed on the generic words; with the match made `under(p, name)`,
/// it failed naming `node (pid 4321)` for the target.
#[test]
fn a_refusal_names_the_process_that_holds_the_item() {
    let b = Box_::new("skein-tools-it-clean-holder");
    let c = Cleanable::plant(&b);
    c.listed(&b, &c.root, (0, 0), Some(stamp_ago(10)));
    let mut file: Value =
        serde_json::from_str(&fs::read_to_string(b.at("state/signals/resources.json")).unwrap())
            .unwrap();
    for it in file["clean"]["items"].as_array_mut().unwrap() {
        it["live"] = json!(true);
    }
    b.put("state/signals/resources.json", &file.to_string());
    b.put("root/proc/locks", "");
    b.in_cgroup("/skein/web-main/box");
    b.put(
        "root/sys/fs/cgroup/skein/web-main/cgroup.procs",
        "1000\n1234\n4321\n",
    );
    let home = c.root.join("home");
    let target = c.root.join("tree/target");
    let pip = home.join(".cache/pip");
    let proc_ = |pid: u32, comm: &str, cwd: &std::path::Path, fd: Option<std::path::PathBuf>| {
        b.put(&format!("root/proc/{pid}/comm"), &format!("{comm}\n"));
        let at = b.at(&format!("root/proc/{pid}"));
        fs::create_dir_all(at.join("fd")).unwrap();
        std::os::unix::fs::symlink(cwd, at.join("cwd")).unwrap();
        std::os::unix::fs::symlink(format!("/usr/bin/{comm}"), at.join("exe")).unwrap();
        if let Some(fd) = fd {
            std::os::unix::fs::symlink(fd, at.join("fd/3")).unwrap();
        }
    };
    proc_(1000, "bash", &home, None);
    proc_(1234, "cargo", &target.join("debug"), None);
    proc_(
        4321,
        "node",
        &c.root.join("tree"),
        Some(pip.join("wheels/x.whl")),
    );

    let listing = b.call("web-main", "skein_clean", json!({}));
    let why = |path: &std::path::Path| {
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["path"] == path.display().to_string())
            .unwrap_or_else(|| panic!("{path:?} not listed: {listing}"))["why_not"]
            .clone()
    };
    assert_eq!(why(&target), "cargo (pid 1234) in this box is using it now");
    assert_eq!(why(&pip), "node (pid 4321) in this box is using it now");
    let (got, said) = clean_said(&b, &[target.display().to_string()]);
    assert_eq!(got["error"], "not-safe-now", "{got}");
    assert!(said.contains("cargo (pid 1234)"), "{said}");
    assert!(target.exists(), "the target was removed while in use");
}

/// Makes `dir` unreadable for as long as it lives (mode 000, so a listing of it is EACCES), and
/// readable again when dropped, so that the fixture can be removed even after a failed assertion.
struct Unreadable(std::path::PathBuf);

impl Unreadable {
    fn make(dir: std::path::PathBuf) -> Unreadable {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
        let err = fs::read_dir(&dir).expect_err(
            "a directory of mode 000 was listed: this test cannot run as root, which reads anything",
        );
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
        Unreadable(dir)
    }
}

impl Drop for Unreadable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

/// The box `web-main` with two processes listed in its cgroup, `bash (pid 1000)` working in
/// `$HOME`, which holds none of the items, and pid 77, which each test plants or leaves gone.
fn two_processes(b: &Box_, c: &Cleanable) {
    c.listed(b, &c.root, (0, 0), Some(stamp_ago(10)));
    b.put("root/proc/locks", "");
    b.in_cgroup("/skein/web-main/box");
    b.put(
        "root/sys/fs/cgroup/skein/web-main/cgroup.procs",
        "1000\n77\n",
    );
    b.put("root/proc/1000/comm", "bash\n");
    let at = b.at("root/proc/1000");
    fs::create_dir_all(at.join("fd")).unwrap();
    std::os::unix::fs::symlink(c.root.join("home"), at.join("cwd")).unwrap();
    std::os::unix::fs::symlink("/usr/bin/bash", at.join("exe")).unwrap();
}

/// **A process of the box whose open files the box may not read is not one that holds nothing**
/// (SKEIN-1899): `skein_clean` offers nothing it cannot clear, and says which process it could
/// not read. sshd (pid 77) is still there, and listing its `fd` is EACCES, as it is for a process
/// the box may not look into: it may hold the cache or the target, so neither is offered, and a
/// removal of the cache is refused with the same words.
///
/// What would make it fail: `holders` skipping a refused read, which offers both
/// items. Watched: with `refused` in skein-mcp made `False`, the first assertion failed on
/// `safe_now: true`.
#[test]
fn a_process_the_box_may_not_read_withholds_what_it_may_hold() {
    let b = Box_::new("skein-tools-it-clean-unreadable");
    let c = Cleanable::plant(&b);
    two_processes(&b, &c);
    b.put("root/proc/77/comm", "sshd\n");
    let at = b.at("root/proc/77");
    fs::create_dir_all(at.join("fd")).unwrap();
    std::os::unix::fs::symlink("/", at.join("cwd")).unwrap();
    std::os::unix::fs::symlink("/usr/sbin/sshd", at.join("exe")).unwrap();
    let _fd = Unreadable::make(at.join("fd"));

    let listing = b.call("web-main", "skein_clean", json!({}));
    let words =
        "this box cannot read sshd (pid 77) to tell whether it is using it. Try again in a \
                 minute; if it says the same, that program has to end first, so stop it if you \
                 started it, or ask the person";
    for path in [c.root.join("home/.cache/pip"), c.root.join("tree/target")] {
        let row = listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["path"] == path.display().to_string())
            .cloned()
            .unwrap_or_else(|| panic!("{path:?} not listed: {listing}"));
        assert_eq!(row["safe_now"], false, "{row}");
        assert_eq!(row["why_not"], words, "{row}");
    }
    let (got, said) = clean_said(&b, &[c.pip()]);
    assert_eq!(got["error"], "not-safe-now", "{got}");
    assert!(said.contains(words), "{said}");
    assert!(
        c.root.join("home/.cache/pip/wheels/x.whl").exists(),
        "the cache was removed though a process that may hold it could not be read"
    );
}

/// Plant `pid` as a process of the box that it may not read, named `comm` and started at `started`
/// clock ticks: `stat` and `comm` read, as they do for every process, and listing `fd` is EACCES.
fn unreadable_process(b: &Box_, pid: u32, comm: &str, started: u64) -> Unreadable {
    let at = b.at(&format!("root/proc/{pid}"));
    fs::create_dir_all(at.join("fd")).unwrap();
    b.put(&format!("root/proc/{pid}/comm"), &format!("{comm}\n"));
    b.put(
        &format!("root/proc/{pid}/stat"),
        &format!("{pid} ({comm}) S 20 {pid}{} {started} 0\n", " 0".repeat(16)),
    );
    Unreadable::make(at.join("fd"))
}

/// Skein's list for the box again, naming pid 77 as skein's own terminal there, started at 5000.
fn with_terminal(b: &Box_) {
    let path = b.at("state/signals/resources.json");
    let mut sig: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    sig["clean"]["terminals"] = json!([{"pid": 77, "started": 5000, "comm": "tmux: client"}]);
    b.put("state/signals/resources.json", &sig.to_string());
}

/// **Skein's own terminal on a box keeps nothing from being removed** (SKEIN-2045). The kernel
/// refuses the box a read of it, but skein has read it and names it in the list, so an idle build
/// folder is offered and goes, and so does the scratchpad of a session that has ended.
///
/// What would make it fail: `skein_clean` counting every process it may not read, whatever skein
/// says of it. Watched: with the tool passing over no unreadable process, the removal was refused.
#[test]
fn skeins_own_terminal_keeps_no_idle_build_folder() {
    let b = Box_::new("skein-tools-it-clean-terminal");
    let c = Cleanable::plant(&b);
    two_processes(&b, &c);
    with_terminal(&b);
    let path = b.at("state/signals/resources.json");
    let mut sig: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    sig["clean"]["items"][2]["session_running"] = json!(false);
    b.put("state/signals/resources.json", &sig.to_string());
    let _fd = unreadable_process(&b, 77, "tmux: client", 5000);
    b.put("root/proc/77/environ", "HOME=/home/agent");
    let environ = b.at("root/proc/77/environ");
    let refused = std::os::unix::fs::PermissionsExt::from_mode(0o000);
    fs::set_permissions(&environ, refused).unwrap();
    assert!(fs::read(&environ).is_err(), "pid 77's environment was read");

    let target = c.root.join("tree/target");
    let pad = c.root.join("home/.cache/skein/claude/claude-1000/-p/old");
    let (got, said) = clean_said(
        &b,
        &[target.display().to_string(), pad.display().to_string()],
    );
    assert_eq!(
        got["removed"].as_array().map(Vec::len),
        Some(2),
        "{got} {said}"
    );
    assert!(!target.exists() && !pad.exists(), "{got}");
}

/// **Only the process skein named is passed over** (SKEIN-2045): not one that calls itself the
/// same, not a later process with the terminal's pid, and not the terminal's process once it runs
/// something else, as `tmux detach-client -E` has it do. Each may be using the folder, so it
/// stays, and the refusal says what to do.
///
/// What would make it fail: a process known by its name, or by its pid alone. Watched: with
/// the tool comparing only `comm`, `name` removed the folder; with it asking only whether the pid is
/// listed, `later` did.
#[test]
fn a_process_that_only_looks_like_skeins_terminal_keeps_the_folder() {
    for (tag, pid, comm, started) in [
        ("name", 78, "tmux: client", 5000),
        ("later", 77, "tmux: client", 6000),
        ("became", 77, "cargo", 5000),
    ] {
        let b = Box_::new(&format!("skein-tools-it-clean-lookalike-{tag}"));
        let c = Cleanable::plant(&b);
        two_processes(&b, &c);
        b.put(
            "root/sys/fs/cgroup/skein/web-main/cgroup.procs",
            "1000\n77\n78\n",
        );
        with_terminal(&b);
        let _fd = unreadable_process(&b, pid, comm, started);

        let target = c.root.join("tree/target");
        let (got, said) = clean_said(&b, &[target.display().to_string()]);
        assert_eq!(got["error"], "not-safe-now", "{tag}: {got}");
        assert!(target.join("debug/big").exists(), "{tag}: {got}");
        assert!(
            said.contains(&format!("cannot read {comm} (pid {pid})"))
                && said.contains("Try again in a minute"),
            "{tag}: {said}"
        );
    }
}

/// **A process that ended mid-scan withholds nothing** (SKEIN-1899): pid 77 is in the box's
/// cgroup list but gone from `/proc` (ENOENT), as a process that exited between the two reads
/// is, and the cache no process holds is offered and removed.
///
/// What would make it fail: a scan that refuses on any failed read rather than on a refused one
/// for a process still there. Watched: with `refused` in skein-mcp made `True` for every
/// `OSError`, the cache read `safe_now: false`.
#[test]
fn a_process_that_ended_mid_scan_withholds_nothing() {
    let b = Box_::new("skein-tools-it-clean-vanished");
    let c = Cleanable::plant(&b);
    two_processes(&b, &c);

    let listing = b.call("web-main", "skein_clean", json!({}));
    let row = listing["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["path"] == c.pip())
        .cloned()
        .unwrap_or_else(|| panic!("the cache is not listed: {listing}"));
    assert_eq!(row["safe_now"], true, "{row}");
    let (got, _) = clean_said(&b, &[c.pip()]);
    assert_eq!(got["removed"].as_array().map(Vec::len), Some(1), "{got}");
}

/// A child that holds a file under a directory open (`open`), or works in the directory (`cwd`),
/// says `ready` once it does, and sleeps.
const HOLD_OPEN: &str = "import os, sys, time\n\
                         f = open(sys.argv[2], 'w') if sys.argv[1] == 'open' else None\n\
                         if sys.argv[1] == 'cwd': os.chdir(sys.argv[2])\n\
                         print('ready', flush=True)\n\
                         time.sleep(60)\n";

/// Start [`HOLD_OPEN`] as `how` on `path`, wait for it to say it holds it, and put it in the
/// fake `/proc` as the real process it is: `root/proc/<pid>` is a link to `/proc/<pid>`.
fn hold_open(b: &Box_, how: &str, path: &std::path::Path) -> Holder {
    use std::io::BufRead;
    let mut child = Command::new("python3")
        .arg("-c")
        .arg(HOLD_OPEN)
        .arg(how)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("python3");
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(
        line.trim(),
        "ready",
        "the holder never said it holds {path:?}"
    );
    let pid = child.id();
    std::os::unix::fs::symlink(format!("/proc/{pid}"), b.at(&format!("root/proc/{pid}"))).unwrap();
    Holder(child)
}

/// **A directory a process in the box holds a file in open, or works in, is refused at the call
/// though skein's list says nothing uses it, and is removed once nothing does** (SKEIN-1736).
/// A synapse box was offered a worktree's `node_modules` while a CI run there was reading it:
/// skein's `live` is a tick old, and a run started since is as much in use as one skein saw.
///
/// Both holds are real: one child keeps a file under `tree/web/node_modules` open, another works
/// in `tree/app/node_modules`, and the server reads them through `/proc/<pid>`, which the fake
/// root links to the real one. The cache beside them, which neither uses, stays removable.
///
/// What would make it fail: the listing believing skein's `live` alone (both directories are
/// offered and the first is removed under its reader), or a check that refuses whatever holds
/// it (the last removal is refused too). Watched: with the recheck in `clean_rows` removed, the
/// first assertion failed on `safe_now: true`; with `cwd` dropped from `holders`' links, the
/// second directory was offered.
#[test]
fn a_directory_a_process_holds_open_or_works_in_is_refused_at_the_call() {
    let b = Box_::new("skein-tools-it-clean-open");
    let c = Cleanable::plant(&b);
    b.put(
        "fleet/web-main/tree/web/node_modules/left-pad/index.js",
        "pad",
    );
    b.put(
        "fleet/web-main/tree/app/node_modules/right-pad/index.js",
        "pad",
    );
    let read = c.root.join("tree/web/node_modules").canonicalize().unwrap();
    let worked = c.root.join("tree/app/node_modules").canonicalize().unwrap();
    let item = |p: &std::path::Path| json!({"path": p.display().to_string(), "shown": "x", "kind": "build output", "bytes": 4096});
    let root = c.root.canonicalize().unwrap();
    c.listed_with(
        &b,
        &root,
        (0, 0),
        Some(stamp_ago(10)),
        30,
        vec![item(&read), item(&worked)],
    );
    let listed = fs::read_to_string(b.at("state/signals/resources.json")).unwrap();
    assert!(
        !listed.contains("\"live\":true"),
        "the list must say nothing uses them: {listed}"
    );
    b.put("root/proc/locks", "");
    b.in_cgroup("/skein/web-main/box");

    let reader = hold_open(&b, "open", &read.join("left-pad/index.js"));
    let worker = hold_open(&b, "cwd", &worked);
    b.put(
        "root/sys/fs/cgroup/skein/web-main/cgroup.procs",
        &format!("{}\n{}\n", reader.0.id(), worker.0.id()),
    );
    let row = |listing: &Value, path: &std::path::Path| {
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["path"] == path.display().to_string())
            .cloned()
            .unwrap_or_else(|| panic!("{path:?} not listed: {listing}"))
    };
    let listing = b.call("web-main", "skein_clean", json!({}));
    for (path, pid) in [(&read, reader.0.id()), (&worked, worker.0.id())] {
        let r = row(&listing, path);
        assert_eq!(r["safe_now"], false, "{r}");
        assert_eq!(
            r["why_not"],
            format!("python3 (pid {pid}) in this box is using it now"),
            "{r}"
        );
    }
    assert_eq!(
        row(&listing, &root.join("home/.cache/pip"))["safe_now"],
        true,
        "{listing}"
    );
    for path in [&read, &worked] {
        let (got, said) = clean_said(&b, &[path.display().to_string()]);
        assert_eq!(got["error"], "not-safe-now", "{path:?}: {got}");
        assert!(said.contains("in this box is using it now"), "{said}");
        assert!(path.exists(), "{path:?} was removed while in use");
    }

    drop(reader);
    drop(worker);
    let (got, _) = clean_said(
        &b,
        &[read.display().to_string(), worked.display().to_string()],
    );
    assert_eq!(got["removed"].as_array().map(Vec::len), Some(2), "{got}");
    assert!(
        !read.exists() && !worked.exists(),
        "nothing uses them now, and they were kept"
    );
}

/// **A lock on another filesystem's file with the target's inode number is not a build in it**
/// (SKEIN-1391): skein-mcp's recheck at the call matches `/proc/locks` by device and inode
/// together, so the target is removed.
///
/// What would make it fail: the recheck matching the inode alone (the target is refused as
/// running). Watched: with the match made `any(st.st_ino == l[2] for l in locks)`, the call was
/// refused and this failed.
#[test]
fn a_lock_with_the_targets_inode_on_another_device_does_not_refuse_it() {
    use std::os::unix::fs::MetadataExt;
    let b = Box_::new("skein-tools-it-clean-otherdev");
    let c = Cleanable::plant(&b);
    c.listed(&b, &c.root, (0, 0), Some(stamp_ago(10)));
    let target = c.root.join("tree/target");
    let lock = target.join("debug/.cargo-lock");
    b.put("fleet/web-main/tree/target/debug/.cargo-lock", "");
    let ino = fs::metadata(&lock).unwrap().ino();
    let own = proc_locks_name(&lock);
    let other = format!("ff:ff:{ino}");
    assert_ne!(own, other, "the fixture's own device is ff:ff");
    b.put(
        "root/proc/locks",
        &format!("1: FLOCK  ADVISORY  WRITE 4242 {other} 0 EOF\n"),
    );
    let (got, said) = clean_said(&b, &[target.display().to_string()]);
    assert_eq!(
        got["removed"].as_array().map(Vec::len),
        Some(1),
        "{got} {said}"
    );
    assert!(
        !target.exists(),
        "a lock on another device's file kept the target"
    );
}

/// **The repo's shared cache is refused while another box of the repo runs, while skein cannot
/// tell, and when skein's word that none runs is stale or missing; and removed when it is fresh**
/// (SKEIN-1356): the rule for the cache, applied by a box that cannot see its siblings
/// (SKEIN-1735).
///
/// What would make it fail: ignoring `others_running` or `others_unknown`, or dropping the
/// freshness check on `none_running_at` (the cache is then removed on a word ten minutes old).
/// Watched: with `or quiet > SIBLINGS_FRESH_SECONDS` removed, the stale case removed the cache and
/// this failed.
#[test]
fn the_shared_cache_is_refused_while_a_sibling_runs_or_the_word_is_stale() {
    let b = Box_::new("skein-tools-it-clean-shared");
    let c = Cleanable::plant(&b);
    let pip = c.cache.join("pip").display().to_string();
    for (others, quiet, why) in [
        (
            (1, 0),
            Some(stamp_ago(600)),
            "1 other box of this repo is running",
        ),
        (
            (0, 2),
            Some(stamp_ago(600)),
            "cannot tell whether 2 other boxes",
        ),
        ((0, 0), Some(stamp_ago(600)), "has not confirmed"),
        ((0, 0), None, "has not confirmed"),
    ] {
        c.listed(&b, &c.root, others, quiet.clone());
        let (got, said) = clean_said(&b, std::slice::from_ref(&pip));
        assert_eq!(got["error"], "not-safe-now", "{others:?} {quiet:?}: {got}");
        assert!(said.contains(why), "{others:?} {quiet:?}: {said}");
        assert!(c.cache.join("pip/http/x").exists(), "{others:?} {quiet:?}");
        let listing = b.call("web-main", "skein_clean", json!({}));
        assert_eq!(
            listing["shared_repo_cache"]["safe_to_clean_now"], false,
            "{listing}"
        );
    }
    c.listed(&b, &c.root, (0, 0), Some(stamp_ago(20)));
    let (got, said) = clean_said(&b, std::slice::from_ref(&pip));
    assert_eq!(got["removed"], json!([pip]), "{got} {said}");
    assert!(!c.cache.join("pip").exists());
    assert!(c.cache.join("cargo/credentials.toml").exists());
    assert!(c.cache.join("cargo/registry/cache/x.crate").exists());
}

/// **skein's paths are mapped to where the box sees them, and a list naming a directory that is
/// not this box's is refused whole** (SKEIN-1356).
///
/// The list's paths are the fleet's. The box's home is the fleet's `<box>/home` bound at `$HOME`,
/// so the tool shows `$HOME/.cache/pip` and takes that path back as the same item; and it believes
/// a list only when `<box_root>/home` is one directory with `$HOME`.
///
/// What would make it fail: the plugin skipping its inode check (the list naming `other-main`
/// is then acted on), or `in_box` not mapping the home (the `$HOME` path is refused as not on the
/// list). Watched: with that inode check answering True, `other-main`'s pip cache was removed and this
/// failed.
#[test]
fn paths_are_mapped_to_the_boxs_view_and_a_foreign_list_is_refused() {
    let b = Box_::new("skein-tools-it-clean-map");
    let c = Cleanable::plant(&b);
    // A list for some other directory, with this box's items moved under it.
    let other = b.at("fleet/other-main");
    b.put("fleet/other-main/home/.cache/pip/wheels/y.whl", "data");
    let foreign = |p: String| p.replace("/web-main/", "/other-main/");
    c.listed(&b, &other, (0, 0), Some(stamp_ago(10)));
    let raw = fs::read_to_string(b.at("state/signals/resources.json")).unwrap();
    b.put("state/signals/resources.json", &foreign(raw));
    let (got, said) = clean_said(&b, &[other.join("home/.cache/pip").display().to_string()]);
    assert_eq!(got["error"], "not-safe-now", "{got}");
    assert!(said.contains("not this box's"), "{said}");
    assert!(other.join("home/.cache/pip/wheels/y.whl").exists());

    // `$HOME` as the box sees it: another name for the same directory, which is what the
    // launcher's bind of `<box>/home` at `$HOME` makes. A link stands in for the bind here.
    c.listed(&b, &c.root, (0, 0), Some(stamp_ago(10)));
    let home = b.at("boxhome");
    std::os::unix::fs::symlink(c.root.join("home"), &home).unwrap();
    *b.home.borrow_mut() = Some(home.clone());
    let listing = b.call("web-main", "skein_clean", json!({}));
    let pip_row = listing["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "download cache")
        .cloned()
        .unwrap_or_else(|| panic!("{listing}"));
    let seen = format!("{}/.cache/pip", home.display());
    assert_eq!(pip_row["in_box"], json!(seen), "{listing}");
    let (got, said) = clean_said(&b, &[seen]);
    assert_eq!(
        got["removed"].as_array().map(Vec::len),
        Some(1),
        "{got} {said}"
    );
    assert!(!c.root.join("home/.cache/pip").exists());
}

/// **`skein_resources` by disk shows what the box is charged for, by kind, and the repo's shared
/// cache on a line of its own that is not counted against the box** (SKEIN-1356).
///
/// What would make it fail: by-disk reading only the checkout (no `cleanable`), the shared cache
/// folded into the box's kinds, or its line claiming it counts against the box.
#[test]
fn top_by_disk_shows_the_box_and_the_shared_cache_apart() {
    let b = Box_::new("skein-tools-it-clean-top");
    let c = Cleanable::plant(&b);
    c.listed(&b, &c.root, (1, 0), Some(stamp_ago(600)));
    let top = b.top("web-main", json!({"by": "disk"}));
    assert_eq!(top["charged_mb"], 2048, "{top}");
    let kinds = &top["cleanable"]["bytes_by_kind"];
    assert_eq!(kinds["download cache"], 4096, "{top}");
    assert_eq!(kinds["build output"], 4096, "{top}");
    assert_eq!(kinds["scratchpad"], 4096, "{top}");
    assert!(kinds.get("shared download cache").is_none(), "{top}");
    let shared = &top["shared_repo_cache"];
    assert_eq!(shared["counted_against_this_box"], false, "{top}");
    assert_eq!(shared["shared_with"], "every box of this repo", "{top}");
    assert_eq!(shared["safe_to_clean_now"], false, "{top}");
    assert!(
        top["dirs"].is_array(),
        "the checkout's directories are gone: {top}"
    );
}

/// **The repo's CI build output is listed as the repo's, on its own line in `top`, and is
/// never safe to remove while a skein-job runs or waits in the box** (SKEIN-1476). skein lists it
/// under `repo CI output`; the box's charged kinds leave it out. Three ways a job is seen: skein's
/// view says one is `granted` (running) or `waiting` (queued), or the box's job lock is in
/// `/proc/locks` with no view at all. With none of them it is safe like any build output.
///
/// What would make it fail: the listing treating the kind as build output (it is then safe while
/// a job runs), reading only the lock or only the view (the case the other source covers comes back
/// safe), or `top` folding it into the box's kinds. Watched, in `bin/skein-mcp`: with the
/// listing's busy-job branch removed, the granted case read safe_now true; with the job check's
/// loop over the view skipped, so did the granted case (the lock was free); with its lock check
/// answering no, the lock case did; with the box's own rows keeping the CI rows, `bytes_by_kind`
/// carried `repo CI output`.
#[test]
fn ci_output_is_the_repos_and_never_safe_while_a_job_runs() {
    let b = Box_::new("skein-tools-it-clean-ci");
    let c = Cleanable::plant(&b);
    c.listed(&b, &c.root, (0, 0), Some(stamp_ago(10)));
    b.put(
        "fleet/web-main/home/.cache/synapse-target-ci/debug/deps/enclave",
        "data",
    );
    let ci = c.root.join("home/.cache/synapse-target-ci");
    let mut file: Value =
        serde_json::from_str(&fs::read_to_string(b.at("state/signals/resources.json")).unwrap())
            .unwrap();
    file["clean"]["items"].as_array_mut().unwrap().push(json!({
        "path": ci.display().to_string(), "shown": "~/.cache/synapse-target-ci",
        "kind": "repo CI output", "bytes": 4096,
    }));
    b.put("state/signals/resources.json", &file.to_string());
    b.put("root/proc/locks", "");
    let row = |listing: &Value| {
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["kind"] == "repo CI output")
            .cloned()
            .unwrap_or_else(|| panic!("no CI output listed: {listing}"))
    };
    let jobs = |state: &str| {
        b.put(
            "state/signals/jobs.json",
            &json!({"at": stamp_ago(1), "jobs": [{"id": "j-1", "state": state}]}).to_string(),
        )
    };

    for (state, words) in [("granted", "running"), ("waiting", "queued")] {
        jobs(state);
        let r = row(&b.call("web-main", "skein_clean", json!({})));
        assert_eq!(r["safe_now"], false, "{state}: {r}");
        assert!(
            r["why_not"].as_str().unwrap().contains(words),
            "{state}: {r}"
        );
        let (got, _) = clean_said(&b, &[ci.display().to_string()]);
        assert_eq!(got["error"], "not-safe-now", "{state}: {got}");
        assert!(
            ci.exists(),
            "the CI output was removed while a job was {words}"
        );
    }

    // No view at all, and the job lock held: skein-job running on the box's lock alone.
    fs::remove_file(b.at("state/signals/jobs.json")).unwrap();
    b.put("root/var/tmp/skein-lanes-heavy.lock", "");
    let lock = b.at("root/var/tmp/skein-lanes-heavy.lock");
    b.put(
        "root/proc/locks",
        &format!(
            "1: FLOCK  ADVISORY  WRITE 4242 {} 0 EOF\n",
            proc_locks_name(&lock)
        ),
    );
    let r = row(&b.call("web-main", "skein_clean", json!({})));
    assert_eq!(r["safe_now"], false, "lock held: {r}");

    // skein_resources by disk: its own line, out of the box's charged kinds.
    let top = b.top("web-main", json!({"by": "disk"}));
    assert!(
        top["cleanable"]["bytes_by_kind"]
            .get("repo CI output")
            .is_none(),
        "{top}"
    );
    let line = &top["repo_ci_output"];
    assert_eq!(line["counted_against_this_box"], false, "{top}");
    assert_eq!(line["bytes"], 4096, "{top}");

    // Every job done, and the lock free: safe like any build output.
    jobs("done");
    b.put("root/proc/locks", "");
    let r = row(&b.call("web-main", "skein_clean", json!({})));
    assert_eq!(r["safe_now"], true, "no job: {r}");
}

/// **Over the repo's CI cap, the box's view says how much of its CI output it is charged and how
/// much the cap covers** (SKEIN-1885). skein lists the directory as build output then, with the part
/// the cap covers in `repo_covers`, so an ask still counts it as room; `top` keeps it among the
/// box's build output and puts it on the `repo_ci_output` line too, with the two parts and the
/// sentence that names them. Under the cap the line says the cap covers all of it.
///
/// What would make it fail: `clean_rows` dropping `repo_covers` (no line over the cap), the line
/// shown only for the `repo CI output` kind, the two parts swapped or not adding up to what the box
/// holds, or the directory taken out of the box's build output over the cap (an ask would then not
/// see it as room). Watched, in `bin/skein-mcp`: with `clean_rows` not keeping `repo_covers`, the
/// line's `bytes` was null; with the line shown only for `ci`, the same; with `charged_bytes` set to
/// the covered part, it read 10G against 6G; with the over-cap rows left out of `bytes_by_kind`,
/// build output read 4096 against 16G and 4096.
#[test]
fn over_the_ci_cap_the_box_sees_its_charged_part_and_its_covered_part() {
    let b = Box_::new("skein-tools-it-clean-cicap");
    let c = Cleanable::plant(&b);
    b.put(
        "fleet/web-main/home/.cache/synapse-target-ci/debug/deps/enclave",
        "data",
    );
    let ci = c.root.join("home/.cache/synapse-target-ci");
    let gib = 1024 * 1024 * 1024u64;
    c.listed_with(
        &b,
        &c.root,
        (0, 0),
        Some(stamp_ago(600)),
        30,
        vec![json!({
            "path": ci.display().to_string(), "shown": "~/.cache/synapse-target-ci",
            "kind": "build output", "bytes": 16 * gib, "repo_covers": 10 * gib,
        })],
    );
    let top = b.top("web-main", json!({"by": "disk"}));
    let line = &top["repo_ci_output"];
    assert_eq!(line["bytes"], 16 * gib, "{top}");
    assert_eq!(line["covered_bytes"], 10 * gib, "{top}");
    assert_eq!(line["charged_bytes"], 6 * gib, "{top}");
    assert_eq!(line["counted_against_this_box"], true, "{top}");
    let what = line["what"].as_str().unwrap();
    assert!(
        what.contains("has passed its cap")
            && what.contains("covered_bytes is this box's part")
            && what
                .contains("charged_bytes, what this box holds beyond it, counts against its disk"),
        "{what}"
    );
    let item = &line["items"][0];
    assert_eq!(item["path"], ci.display().to_string(), "{top}");
    assert_eq!(item["covered_bytes"], 10 * gib, "{top}");
    // Still the box's build output, whole: what an ask counts as room.
    assert_eq!(
        top["cleanable"]["bytes_by_kind"]["build output"],
        16 * gib + 4096,
        "{top}"
    );

    // Under the cap: listed as the repo's, all of it covered, none charged.
    c.listed_with(
        &b,
        &c.root,
        (0, 0),
        Some(stamp_ago(600)),
        30,
        vec![json!({
            "path": ci.display().to_string(), "shown": "~/.cache/synapse-target-ci",
            "kind": "repo CI output", "bytes": 3 * gib, "repo_covers": 3 * gib,
        })],
    );
    let top = b.top("web-main", json!({"by": "disk"}));
    let line = &top["repo_ci_output"];
    assert_eq!(line["covered_bytes"], 3 * gib, "{top}");
    assert_eq!(line["charged_bytes"], 0, "{top}");
    assert_eq!(line["counted_against_this_box"], false, "{top}");
    assert!(
        line["what"]
            .as_str()
            .unwrap()
            .contains("Once the repo's CI output passes its cap"),
        "{top}"
    );
}

/// The repo's tools area under the fixture's fleet root, with four tool versions in it, and
/// skein's list of them as unused in the signal file: Rust, a Go toolchain whose directories are
/// read-only as go's module cache makes them, Node, and Python, which skein saw a box of the repo
/// holding open. `checked_ago` is when skein last looked at the machine's processes.
fn tools_listed(b: &Box_, c: &Cleanable, checked_ago: i64) -> std::path::PathBuf {
    let area = b.at("fleet/.repo-tools/web");
    let rust = "rustup/toolchains/1.80.0-x86_64-unknown-linux-gnu";
    let go = "go/pkg/mod/golang.org/toolchain@v0.0.1-go1.22.0.linux-amd64";
    let node = "nvm/versions/node/v20.11.1";
    let python = "pyenv/versions/3.11.4";
    for rel in [rust, go, node, python] {
        b.put(&format!("fleet/.repo-tools/web/{rel}/bin/tool"), "data");
    }
    use std::os::unix::fs::PermissionsExt;
    for d in [area.join(go).join("bin"), area.join(go)] {
        fs::set_permissions(&d, fs::Permissions::from_mode(0o555)).unwrap();
    }
    let v = |rel: &str, shown: &str, open: bool| {
        json!({"rel": rel,
               "shown": shown, "bytes": 4096, "open": open})
    };
    let file = json!({
        "at": stamp_ago(5),
        "disk": {"mb": 2048, "limit_mb": 10240, "fleet": "under", "fleet_over_by_mb": 0},
        "asks": [],
        "clean": {
            "at": stamp_ago(30),
            "box_root": c.root.display().to_string(),
            "items": [],
            "repo_cache": null,
            "repo_tools": {
                "path": area.display().to_string(),
                "bytes": 5 * 1024 * 1024 * 1024u64,
                "unused_after_days": 30,
                "versions": [
                    v(rust, "Rust 1.80.0 · unused 41 days · 1.3 GB", false),
                    v(go, "Go 1.22.0 · unused 41 days · 200 MB", false),
                    v(node, "Node 20.11.1 · unused 41 days · 90 MB", false),
                    v(python, "Python 3.11.4 · unused 41 days · 80 MB", true),
                    // Never followed out of the area, whatever skein's list says.
                    v("../../../outside/keep", "Escape 1 · unused 41 days · 1 MB", false),
                ],
                "open_checked_at": stamp_ago(checked_ago),
            },
        },
    });
    b.put("state/signals/resources.json", &file.to_string());
    // A process in this box runs the Node version now, as its own process table says.
    fs::create_dir_all(b.at("root/proc/4242/fd")).unwrap();
    let fd = b.at("root/proc/4242/fd/3");
    if fs::symlink_metadata(&fd).is_err() {
        std::os::unix::fs::symlink(area.join(node).join("bin/tool"), fd).unwrap();
    }
    area
}

/// **A tool version nobody has used is listed with its line, and removed when asked, but never
/// while a box of the repo has a file in it open, nor on an old look at who has** (SKEIN-1432,
/// the owner's rule on SKEIN-1426: removable only while no running box of the repo has it open).
///
/// skein looks at every process on the machine and says which versions are open; this box also
/// looks at its own processes, for the minutes since skein last did. The area's size is on
/// `skein_resources`' disk line, counted against no box.
///
/// What would make it fail: ignoring skein's `open` (Python is removed); not looking at this box's
/// own processes (Node is removed); trusting an old look (the first Rust removal goes through);
/// a read-only directory not made writable before it is emptied (Go is reported not removed); a
/// version's `rel` with `..` in it taken as given (the escape is listed); or the area missing from
/// `skein_resources` by disk.
#[test]
fn an_unused_tool_version_is_removed_only_while_nothing_has_it_open() {
    let b = Box_::new("skein-tools-it-clean-tools");
    let c = Cleanable::plant(&b);
    let area = tools_listed(&b, &c, 400);
    let rust = area.join("rustup/toolchains/1.80.0-x86_64-unknown-linux-gnu");
    let go = area.join("go/pkg/mod/golang.org/toolchain@v0.0.1-go1.22.0.linux-amd64");
    let node = area.join("nvm/versions/node/v20.11.1");
    let python = area.join("pyenv/versions/3.11.4");
    let s = |p: &std::path::Path| p.display().to_string();

    let (got, said) = clean_said(&b, &[s(&rust)]);
    assert_eq!(got["error"], "not-safe-now", "{got} {said}");
    assert!(
        said.contains("has not checked in the last few minutes"),
        "{said}"
    );
    assert!(rust.exists());

    let area = tools_listed(&b, &c, 20);
    let listed = b.call("web-main", "skein_clean", json!({}));
    let rows: Vec<&Value> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["kind"] == "unused tool version")
        .collect();
    let shown: Vec<(&str, bool)> = rows
        .iter()
        .map(|r| {
            (
                r["shown"].as_str().unwrap(),
                r["safe_now"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        vec![
            ("Rust 1.80.0 · unused 41 days · 1.3 GB", true),
            ("Go 1.22.0 · unused 41 days · 200 MB", true),
            ("Node 20.11.1 · unused 41 days · 90 MB", false),
            ("Python 3.11.4 · unused 41 days · 80 MB", false),
        ],
        "{listed}"
    );
    assert_eq!(listed["repo_tools"]["path"], s(&area), "{listed}");

    let (got, said) = clean_said(&b, &[s(&python)]);
    assert_eq!(got["error"], "not-safe-now", "{got}");
    assert!(
        said.contains("a box of this repo has a file in it open now"),
        "{said}"
    );
    let (got, said) = clean_said(&b, &[s(&node)]);
    assert_eq!(got["error"], "not-safe-now", "{got}");
    assert!(
        said.contains("a process in this box has a file in it open now"),
        "{said}"
    );
    assert!(python.exists() && node.exists());

    let (got, said) = clean_said(&b, &[s(&rust), s(&go)]);
    assert_eq!(
        got["removed"].as_array().map(Vec::len),
        Some(2),
        "{got} {said}"
    );
    assert!(!rust.exists() && !go.exists(), "{got}");
    assert!(area.join("go/pkg/mod/golang.org").exists());
    assert!(b.at("outside/keep/precious").exists());

    let top = b.top("web-main", json!({"by": "disk"}));
    let tools = &top["repo_tools"];
    assert_eq!(tools["bytes"], 5 * 1024 * 1024 * 1024u64, "{top}");
    assert_eq!(tools["counted_against_this_box"], false, "{top}");
}

/// **`skein-mcp clean` on the command line is the same `skein_clean`**: one list, one set of
/// refusals, one removal, for a caller that is not an MCP client (SKEIN-1356, for the mod of
/// SKEIN-1358).
///
/// What would make it fail: the command line answering from a copy of the logic that drifts (a
/// path not on the list removed, or a listed one refused), or a refusal that exits 0.
#[test]
fn the_command_line_clean_is_the_same_tool() {
    let b = Box_::new("skein-tools-it-clean-cli");
    let c = Cleanable::plant(&b);
    c.listed(&b, &c.root, (0, 0), Some(stamp_ago(10)));
    let run = |paths: &[String]| {
        let out = Command::new("python3")
            .arg(b.at("skein-mcp"))
            .arg("clean")
            .args(paths)
            .env_remove("SKEIN_JOB_LOCK")
            .env("SKEIN_STATE", b.at("state"))
            .env("HOME", c.root.join("home"))
            // The fixture's machine, not the one running the test: a box's real processes, which
            // a nested sandbox may not read, would withhold the cache (SKEIN-1899).
            .env("SKEIN_TOOLS_FAKE_ROOT", b.at("root"))
            .output()
            .expect("python3");
        let v: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
        (out.status.code(), v)
    };
    let (code, listed) = run(&[]);
    assert_eq!(code, Some(0), "{listed}");
    assert_eq!(
        listed["result"]["items"].as_array().map(Vec::len),
        Some(5),
        "{listed}"
    );
    let notes = c.root.join("home/.cache/agent-notes").display().to_string();
    let (code, refused) = run(&[c.pip(), notes.clone()]);
    assert_eq!(code, Some(1), "{refused}");
    assert_eq!(refused["result"]["error"], "not-on-the-list", "{refused}");
    assert!(std::path::Path::new(&notes).exists());
    let (code, done) = run(&[c.pip()]);
    assert_eq!(code, Some(0), "{done}");
    assert!(
        done["said"]
            .as_str()
            .unwrap()
            .starts_with("skein: removed 1,"),
        "{done}"
    );
    assert!(!c.root.join("home/.cache/pip").exists());
}

/// **A list skein wrote more than fifteen minutes ago is acted on for nothing**, own items and the
/// shared cache alike, however fresh the word about the repo's other boxes (SKEIN-1356). skein
/// lists every five minutes, so a list that old means skein is not looking, and what it says may no
/// longer be true: a build directory may since have become tracked work.
///
/// What would make it fail: the plugin treating every list as fresh (`stale = False`), which
/// removes the own cache and the shared one from a list twenty minutes old. Watched: with exactly
/// that, the own-cache removal went ahead and this failed; with only the shared-cache branch's
/// stale refusal removed, the shared `pip` was removed and this failed on the second call.
#[test]
fn a_list_skein_wrote_long_ago_is_refused_for_everything() {
    let b = Box_::new("skein-tools-it-clean-stale");
    let c = Cleanable::plant(&b);
    // The sibling word is fresh; only the list is old.
    c.listed_ago(&b, &c.root, (0, 0), Some(stamp_ago(10)), 20 * 60);

    let (got, said) = clean_said(&b, &[c.pip()]);
    assert_eq!(got["error"], "not-safe-now", "{got} {said}");
    assert!(
        said.contains("has not listed this box's disk lately"),
        "{said}"
    );
    assert!(
        c.root.join("home/.cache/pip/wheels/x.whl").exists(),
        "{got}"
    );

    let shared = c.cache.join("pip").display().to_string();
    let (got, said) = clean_said(&b, std::slice::from_ref(&shared));
    assert_eq!(got["error"], "not-safe-now", "{got} {said}");
    assert!(said.contains("has not listed this cache lately"), "{said}");
    assert!(c.cache.join("pip/http/x").exists(), "{got}");

    let listing = b.call("web-main", "skein_clean", json!({}));
    let rows = listing["items"]
        .as_array()
        .unwrap_or_else(|| panic!("{listing}"));
    assert_eq!(rows.len(), 5, "{listing}");
    for r in rows {
        assert_eq!(r["safe_now"], false, "{r}");
        if r["kind"] != "scratchpad" {
            assert!(
                r["why_not"]
                    .as_str()
                    .is_some_and(|w| w.contains("has not listed")),
                "{r}"
            );
        }
    }
    assert_eq!(listing["removable_now_bytes"], 0, "{listing}");
    assert_eq!(
        listing["shared_repo_cache"]["safe_to_clean_now"], false,
        "{listing}"
    );
}

// ------------------------------------------------------------------------------------------------
// The two doors of skein's clean, and of skein's requests (SKEIN-1362)
/// **A build's old copies are removed part by part, and the newest build stays** (SKEIN-1609).
/// skein lists `tree/target/debug` as `old build copies` with the parts its clean removes: an old
/// hash's `.rlib`, a file, and an old incremental directory. The clean removes exactly those; the
/// profile directory, the newest `.rlib` and the newest incremental directory stay. The listing
/// counts the old copies once, inside the build directory they are part of. A part that has
/// become a link is refused and what it leads to is kept, and a part written since skein listed
/// it belongs to a newer build and is kept.
///
/// What would make it fail: the kind refused as a scratchpad (it is not safe now), `remove_listed`
/// refusing a file (the `.rlib` is left and the item fails), the item's own path removed (the
/// newest build goes), `removable_now_bytes` summing every safe item (8192 more), a link part
/// followed (`outside/keep` emptied), or the mtime recheck dropped (the rewritten part goes).
/// Watched, each in turn: with the kind left out of `ANY_TIME`, files refused, the item removed
/// whole, the plain sum, a link part unlinked and the mtime recheck dropped, this failed.
#[test]
fn old_build_copies_are_removed_part_by_part_and_the_newest_build_stays() {
    let b = Box_::new("skein-tools-it-clean-oldcopies");
    let c = Cleanable::plant(&b);
    let e = Extras::plant(&b, &c);
    c.listed_with(&b, &c.root, (0, 0), Some(stamp_ago(10)), 30, e.items());
    b.put("root/proc/locks", "");

    let listing = b.call("web-main", "skein_clean", json!({}));
    let items = listing["items"].as_array().unwrap();
    let row = items
        .iter()
        .find(|r| r["kind"] == "old build copies")
        .unwrap_or_else(|| panic!("no old build copies listed: {listing}"));
    assert_eq!(row["safe_now"], true, "{row}");
    assert_eq!(row["old_copies"], 2, "{row}");
    assert!(
        row.get("parts").is_none(),
        "the parts are skein's, not the agent's: {row}"
    );
    let safe: u64 = items
        .iter()
        .filter(|r| r["safe_now"] == true && r["kind"] != "old build copies")
        .map(|r| r["bytes"].as_u64().unwrap())
        .sum();
    assert_eq!(
        listing["removable_now_bytes"], safe,
        "the old copies were counted beside the build directory they are in: {listing}"
    );

    let (got, said) = clean_said(&b, &[e.debug.display().to_string()]);
    assert_eq!(
        got["removed"],
        json!([e.debug.display().to_string()]),
        "{got} {said}"
    );
    assert_eq!(got["failed"], json!([]), "{got}");
    assert!(
        !e.old_rlib.exists() && !e.old_incr.exists(),
        "an old copy is left: {got}"
    );
    assert!(e.debug.is_dir(), "the profile directory itself was removed");
    assert!(
        e.new_rlib.exists() && e.new_incr.join("s-1/dep-graph.bin").exists(),
        "the newest build went"
    );
    assert!(
        c.root.join("tree/target/debug/big").exists(),
        "more than the parts went"
    );

    // A part that is now a link, and one a newer build has written since the list.
    let link = e.debug.join("deps/libweb-link.rlib");
    std::os::unix::fs::symlink(c.outside.join("precious"), &link).unwrap();
    // Old enough to be removed, so only its being a link keeps it.
    let touched = Command::new("touch")
        .args(["-h", "-d", "1 hour ago"])
        .arg(&link)
        .status()
        .unwrap();
    assert!(touched.success());
    fs::create_dir_all(&e.old_incr).unwrap();
    fs::write(e.old_incr.join("fresh"), "new").unwrap();
    let mut file: Value =
        serde_json::from_str(&fs::read_to_string(b.at("state/signals/resources.json")).unwrap())
            .unwrap();
    for it in file["clean"]["items"].as_array_mut().unwrap() {
        if it["kind"] == "old build copies" {
            it["parts"] = json!([e.old_incr.display().to_string(), link.display().to_string()]);
        }
    }
    b.put("state/signals/resources.json", &file.to_string());
    let (got, _) = clean_said(&b, &[e.debug.display().to_string()]);
    assert_eq!(got["failed"].as_array().map(Vec::len), Some(1), "{got}");
    assert!(
        c.outside.join("precious").exists(),
        "a link part was followed: {got}"
    );
    assert!(
        fs::symlink_metadata(&link).is_ok(),
        "the link was removed: {got}"
    );
    assert!(
        e.old_incr.join("fresh").exists(),
        "a part written since the list was removed: {got}"
    );
}

/// **A build's old copies are refused while a build runs in the build directory above them, and
/// while skein says a skein-job is waiting to run in it, which is named** (SKEIN-1609). The item
/// is a profile directory; cargo's lock is read from every profile of the build directory above
/// it, as skein reads it. A queued job holds no file yet, so skein's `held_by` is the only word
/// for it, and the agent is told that word.
///
/// What would make it fail: the lock read under the item itself (a `release` build is missed and
/// the parts go), or `held_by` ignored (the generic "a process in this box" words). Watched: with
/// the lock read under the item, the parts were removed; with the skein-job branch removed, the
/// refusal read "… in this box is using it now"; each failed this.
#[test]
fn old_build_copies_wait_for_a_build_or_a_queued_job_above_them() {
    let b = Box_::new("skein-tools-it-clean-oldlive");
    let c = Cleanable::plant(&b);
    let e = Extras::plant(&b, &c);
    c.listed_with(&b, &c.root, (0, 0), Some(stamp_ago(10)), 30, e.items());
    let lock = c.root.join("tree/target/release/.cargo-lock");
    b.put("fleet/web-main/tree/target/release/.cargo-lock", "");
    let name = proc_locks_name(&lock);
    let mut holder = Holder(
        Command::new("python3")
            .arg("-c")
            .arg(HOLD_A_LOCK)
            .arg(&lock)
            .stdin(Stdio::null())
            .spawn()
            .expect("python3"),
    );
    b.put("root/proc/locks", &proc_locks_when(&name, true));
    let (got, said) = clean_said(&b, &[e.debug.display().to_string()]);
    assert_eq!(got["error"], "not-safe-now", "{got}");
    assert!(said.contains("a build is running in it now"), "{said}");
    assert!(
        e.old_rlib.exists(),
        "an old copy went under a running build"
    );
    let _ = holder.0.kill();
    let _ = holder.0.wait();
    b.put("root/proc/locks", &proc_locks_when(&name, false));

    let mut file: Value =
        serde_json::from_str(&fs::read_to_string(b.at("state/signals/resources.json")).unwrap())
            .unwrap();
    for it in file["clean"]["items"].as_array_mut().unwrap() {
        if it["kind"] == "old build copies" {
            it["live"] = json!(true);
            it["held_by"] = json!("a skein-job waiting to run in it (cargo test)");
        }
    }
    b.put("state/signals/resources.json", &file.to_string());
    let (got, said) = clean_said(&b, &[e.debug.display().to_string()]);
    assert_eq!(
        got["paths"][0]["why"],
        "a skein-job waiting to run in it (cargo test), and it stays until that job has run",
        "{got}"
    );
    assert!(
        said.contains("a skein-job waiting to run in it (cargo test)"),
        "{said}"
    );
    assert!(e.old_rlib.exists(), "an old copy went under a queued job");
}

/// **While skein cannot read the job queue, a build folder is not removed, and the refusal says
/// why and what to do; the download cache still goes** (SKEIN-2049). skein marks the folder in its
/// list, since only the queue names a skein-job waiting to run in it.
///
/// What would make it fail: `jobs_unread` not read, which says a process is using it.
#[test]
fn a_build_folder_stays_while_skein_cannot_read_the_job_queue() {
    let b = Box_::new("skein-tools-it-clean-queue");
    let c = Cleanable::plant(&b);
    c.listed(&b, &c.root, (0, 0), Some(stamp_ago(10)));
    b.put("root/proc/locks", "");
    let mut file: Value =
        serde_json::from_str(&fs::read_to_string(b.at("state/signals/resources.json")).unwrap())
            .unwrap();
    for it in file["clean"]["items"].as_array_mut().unwrap() {
        if it["kind"] == "build output" {
            it["live"] = json!(true);
            it["jobs_unread"] = json!(true);
        }
    }
    b.put("state/signals/resources.json", &file.to_string());
    let target = c.root.join("tree/target");
    let (got, said) = clean_said(&b, &[target.display().to_string()]);
    let why = "skein cannot read the fleet's heavy-work queue to tell whether a skein-job is \
               waiting to run in it. The owner's Fleet page says why and what to do; try again a \
               minute after that is done";
    assert_eq!(got["paths"][0]["why"], why, "{got}");
    assert!(said.contains(why), "{said}");
    assert!(
        target.exists(),
        "a build folder a job may wait in was removed"
    );
    let (got, _) = clean_said(&b, &[c.pip()]);
    assert_eq!(got["removed"].as_array().map(Vec::len), Some(1), "{got}");
}

/// **A clean reports what it measured freeing, never more than the removed items held, and keeps
/// the list's figure beside it** (SKEIN-1609). A box was told "about 0.1G" for a pnpm
/// `node_modules` whose removal freed 1M: its packages are links into the store, which stays.
///
/// Three readings of the filesystem's free space: one that rose by 10G while the clean ran (other
/// work freed space meanwhile), where the figure is what the removed tree held as `du` counts it;
/// one that fell (other work wrote), where it is 0; and the real `statvfs` of this machine, where
/// it is at most what the tree held. The store's file is kept.
///
/// What would make it fail: `freed_bytes` summed from the list (100M in every case), no cap (10G),
/// or a fall read as a negative figure. Watched, each in turn: with freed set to the listed sum it
/// read 104857600, with the cap dropped 10737418240, and with the clamp dropped a negative figure.
#[test]
fn a_clean_reports_what_it_measured_freeing() {
    for (free, want) in [
        (Some("1073741824,11811160064"), Some(None)),
        (Some("11811160064,1073741824"), Some(Some(0))),
        (None, None),
    ] {
        let b = Box_::new("skein-tools-it-clean-freed");
        let c = Cleanable::plant(&b);
        let e = Extras::plant(&b, &c);
        c.listed_with(&b, &c.root, (0, 0), Some(stamp_ago(10)), 30, e.items());
        *b.free.borrow_mut() = free.map(str::to_string);
        let held = allocated(&e.modules);
        let (got, said) = clean_said(&b, &[e.modules.display().to_string()]);
        assert_eq!(got["removed"].as_array().map(Vec::len), Some(1), "{got}");
        assert_eq!(got["listed_bytes"], 104857600, "{got}");
        let freed = got["freed_bytes"].as_u64().unwrap();
        match want {
            Some(None) => assert_eq!(freed, held, "{free:?}: not what the tree held: {got}"),
            Some(Some(n)) => assert_eq!(freed, n, "{free:?}: {got}"),
            None => assert!(
                freed <= held,
                "freed more than the tree held ({held}): {got}"
            ),
        }
        assert!(e.store_file.exists(), "the store's file went with its link");
        // Held is about 1M, so the agent is told both figures.
        assert!(said.contains("of the 100M listed"), "{said}");
    }
}

// ------------------------------------------------------------------------------------------------

/// The answers both doors of skein's clean are held to, shared with the hooks module's own test.
const CLEAN_CONTRACT: &str = include_str!("../src/plugin/tests/clean-contract.ts");

/// The contract's cases, read as the JSON that follows `CLEAN_CONTRACT = ` in its file.
fn contract_cases() -> Vec<Value> {
    let (_, json) = CLEAN_CONTRACT
        .split_once("export const CLEAN_CONTRACT = ")
        .expect("clean-contract.ts declares CLEAN_CONTRACT");
    let cases: Value = serde_json::from_str(json.trim()).expect("CLEAN_CONTRACT is JSON");
    cases.as_array().expect("CLEAN_CONTRACT is a list").clone()
}

/// The case's `free`, as `SKEIN_TOOLS_FAKE_FREE` takes it.
fn free_readings(case: &Value) -> String {
    let free: Vec<String> = case["free"]
        .as_array()
        .expect("every contract case says what free space reads")
        .iter()
        .map(|n| n.as_u64().unwrap().to_string())
        .collect();
    free.join(",")
}

/// A value with the fixture's directory written as `/fixture`, as the contract writes it.
fn as_contract(v: &Value, fixture: &str) -> Value {
    serde_json::from_str(&v.to_string().replace(fixture, "/fixture")).unwrap()
}

/// A fresh box with its list written, the contract's paths for it, and its directory.
fn contract_box(case: &Value) -> (Box_, Vec<String>, String) {
    let b = Box_::new("skein-tools-it-clean-contract");
    let c = Cleanable::plant(&b);
    let e = Extras::plant(&b, &c);
    c.listed_with(&b, &c.root, (0, 0), Some(stamp_ago(10)), 30, e.items());
    *b.free.borrow_mut() = Some(free_readings(case));
    let fixture = b.dir.path().display().to_string();
    let paths = case["paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap().replace("/fixture", &fixture))
        .collect();
    (b, paths, fixture)
}

/// **One input gives one answer at both doors of skein's clean**: the `skein_clean` MCP tool, and
/// `skein-mcp clean` on the command line, which `/skein clean PATH` runs
/// (docs/decisions/skein-is-a-mod.md, SKEIN-1362). Each is held to the answer
/// `src/plugin/tests/clean-contract.ts` writes down, and `band.test.tsx` holds `/skein clean PATH`
/// to the same sentence given the command line's output, so the three cannot drift apart. The
/// free space each door reads is the case's `free`, so the measured figure the contract writes down
/// is the one both doors report (SKEIN-1609). Watched: with freed set to the listed sum, the
/// `node_modules` case read 104857600; with old build copies refused or a file part refused, the
/// old copies case failed.
///
/// What would make it fail: a removal, a refusal or its sentence changed at one door and not the
/// other (the command line building its own answer rather than calling `clean`), a refusal that
/// exits 0, or the contract no longer saying what skein says. Watched: with the command line's
/// `said` replaced by "", this failed on the first case; with the success sentence's "about"
/// changed in `clean` alone, it failed on the MCP door against the contract.
#[test]
fn both_doors_of_clean_give_the_contracts_answer() {
    let cases = contract_cases();
    assert_eq!(cases.len(), 5, "the contract lost a case");
    for case in &cases {
        let wanted_error = case["result"].get("error").is_some();

        let (b, paths, fixture) = contract_box(case);
        let replies = b.talk(
            "web-main",
            &[json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                     "params":{"name":"skein_clean","arguments":{"paths":paths}}})],
        );
        let content = &replies[0]["result"]["content"];
        let result: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
        let said = content[1]["text"]
            .as_str()
            .unwrap_or("")
            .replace(&fixture, "/fixture");
        assert_eq!(
            as_contract(&result, &fixture),
            case["result"],
            "MCP: {result}"
        );
        assert_eq!(said, case["said"].as_str().unwrap(), "MCP");
        assert_eq!(replies[0]["result"]["isError"], json!(wanted_error), "MCP");

        // A fresh fixture: the MCP door's removal took the first one's cache.
        let (b, paths, fixture) = contract_box(case);
        let out = Command::new("python3")
            .arg(b.at("skein-mcp"))
            .arg("clean")
            .args(&paths)
            .env_remove("SKEIN_JOB_LOCK")
            .env("SKEIN_STATE", b.at("state"))
            .env("HOME", b.at("fleet/web-main/home"))
            .env("SKEIN_TOOLS_FAKE_ROOT", b.at("root"))
            .env("SKEIN_TOOLS_FAKE_FREE", free_readings(case))
            .output()
            .expect("python3");
        let line: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
        assert_eq!(
            as_contract(&line, &fixture),
            json!({"result": case["result"], "said": case["said"]}),
            "the command line"
        );
        assert_eq!(out.status.code(), Some(if wanted_error { 1 } else { 0 }));
    }
}

/// **`skein-mcp requests` on the command line is the `skein_requests` tool**, for the line the
/// hooks module draws above the prompt (SKEIN-1362): the same rows, the same states, read the same
/// way, and only the inbox's word is an answer.
///
/// What would make it fail: the command line answering from anything but `requests` (a copy that
/// trusts the file's own `state`, which reads the box-written `granted` as granted), or exiting
/// non-zero on a list. Watched: with the door answering `{"requests": []}`, this failed.
#[test]
fn the_command_line_requests_is_the_same_tool() {
    let b = Box_::new("skein-tools-it-requests-cli");
    b.file(
        "web-main",
        json!({"schema": 1, "id": "7", "kind": "package", "at": "2026-09-24T10:00:00Z",
               "state": "granted",
               "body": {"manager": "apt", "packages": ["jq"], "why": "", "state": "granted"}}),
    );
    b.write_request("web-main", "8", "2026-09-24T10:01:00Z", "acme/site");
    b.answered(
        1,
        &answer_json("write", "8", "granted", None, "2026-09-24T11:00:00Z"),
    );
    let tool = b.call("web-main", "skein_requests", json!({}));
    let out = Command::new("python3")
        .arg(b.at("skein-mcp"))
        .arg("requests")
        .env_remove("SKEIN_GIT_TOKENS")
        .env("SKEIN_STATE", b.at("state"))
        .env("SKEIN_FLEET_ROOT", b.at("fleet"))
        .env("SKEIN_HOME", b.at("home"))
        .env("SKEIN_BOX", "web-main")
        .output()
        .expect("python3");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let line: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(line["result"], tool, "{line}");
    let states: Vec<&str> = tool["requests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, vec!["waiting", "granted"], "{tool}");
}

/// One tool call with `$SKEIN_STATE` at `state`, and the sentence after the result.
fn said_in(b: &Box_, state: &std::path::Path, tool: &str, args: Value) -> (Value, String) {
    let replies = b.talk_in(
        state,
        "example",
        &[json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                 "params":{"name":tool,"arguments":args}})],
    );
    let content = &replies[0]["result"]["content"];
    let json = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
    (json, content[1]["text"].as_str().unwrap_or("").to_string())
}

/// A box whose state directory is skein's own (`$SKEIN_HOME/boxes/example`), with its outbox made
/// as the launcher makes it and a signal file saying it holds 12.6G
/// of a 10G share.
fn disk_box(prefix: &str) -> (Box_, std::path::PathBuf) {
    let b = Box_::new(prefix);
    fs::create_dir_all(b.at("fleet/.skein/outbox/example")).unwrap();
    // Its launcher's too, without which it is a box that is gone (`resource_signal::destroyed`).
    fs::create_dir_all(b.at("fleet/.skein/reports/example")).unwrap();
    let state = b.at("home/boxes/example");
    b.put(
        "home/boxes/example/signals/resources.json",
        &json!({"at": "2026-10-31T10:00:00Z", "disk": {"mb": 12902, "limit_mb": 10240,
                "fleet": "under", "fleet_over_by_mb": 0}, "asks": []})
        .to_string(),
    );
    (b, state)
}

/// **A box over its share that removes files skein never listed, and asks, is measured again and
/// released on the next tick**, rather than held on the old figure for up to five minutes
/// (SKEIN-1870). And the file says when its figure was measured, not when it was written.
///
/// Through `tests/` because the disk gate is live only here: `cfg!(test)` turns it off inside the
/// crate, where every read is a walk and a stale figure cannot happen. The box's half is the shipped
/// `skein_resources` writing its ask; skein's half is `write_every_box`, the tick itself.
///
/// The ask is a `measure` envelope in the box's outbox (SKEIN-1517, slice 7), which skein's outbox
/// pass copies, and the walk that answers it is told to the box as `granted` in its inbox.
///
/// What would make it fail: the tick not reading the ask (the box is still asked for disk, 3M of
/// 1M); the tool writing anywhere but a `measure` envelope in the outbox, or `inbox::copy_box`
/// not sending one to `fleet::self_asks` (it is refused, and nothing is walked);
/// `disk.measured_at` stamped with the tick's time (the stale tick's stamp is then a second after
/// the walk's); the ask left waiting once answered, or answered without the box being told.
#[test]
fn a_box_over_its_share_that_removes_files_and_asks_is_released_on_the_next_tick() {
    let _lock = common::env_lock();
    let (b, state) = disk_box("skein-tools-it-measure");
    let mut env = common::env_pins();
    env.set("SKEIN_HOME", b.at("home"));
    env.set("SKEIN_FLEET_ROOT", b.at("fleet"));
    // The tick reads the fleet's cgroups for its memory figures, which are not asserted here.
    env.set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    // The fleet's own reading answers for a roomy disk: this machine's real one may be over its
    // line, and then every box is asked for the fleet's sake, which is not this test's subject.
    let _seam = skein::place::seam::install(Box::new(|argv| {
        let fleet = argv.iter().any(|a| a.contains("/proc/meminfo"));
        let out = match fleet {
            true => {
                "printf 'mem_total 8192\\nmem_used 1024\\ncpus 4\\ndisk_dev /dev/x\\n\
                     disk_total 102400\\ndisk_used 1024\\ndisk_avail 101376\\n'"
            }
            false => return None,
        };
        Some(vec!["sh".to_string(), "-c".to_string(), out.to_string()])
    }));
    let name = skein::util::Name::new("example").unwrap();
    skein::fleet::set_box_disk_limit(&name, Some("1m")).unwrap();
    // Not on the box's clean list: a file of its own work, as `rm` or `git worktree remove` takes.
    let big = b.at("fleet/example/tree/big");
    fs::create_dir_all(big.parent().unwrap()).unwrap();
    fs::write(&big, vec![7u8; 3 * 1024 * 1024]).unwrap();
    let signals = || -> Value {
        serde_json::from_str(&fs::read_to_string(state.join("signals/resources.json")).unwrap())
            .unwrap()
    };
    let asked_for_disk = |s: &Value| {
        s["asks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["kind"] == "disk")
    };

    // The gate warmed on this fleet, as a tick five minutes ago would have left it.
    let walked = skein::fleet::fleet_disk_measured(Some(chrono::Utc::now()), &[])
        .expect("the fleet walked")["example"]
        .0;
    assert!(
        skein::fleet::fleet_resources().is_some(),
        "the fleet's disk cannot be read, so its band never moves and this proves nothing"
    );
    skein::resource_signal::write_every_box().unwrap();
    let first = signals();
    assert!(
        asked_for_disk(&first),
        "3M of a 1M share asks nothing: {first}"
    );

    std::thread::sleep(std::time::Duration::from_millis(1100));
    fs::remove_file(&big).unwrap();
    skein::resource_signal::write_every_box().unwrap();
    let stale = signals();
    assert!(
        asked_for_disk(&stale),
        "the figure was not stale to begin with, so this proves nothing: {stale}"
    );
    let stamp = walked.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    assert_eq!(
        stale["disk"]["measured_at"], stamp,
        "the remembered figure was stamped with something other than its walk: {stale}"
    );
    assert_ne!(stale["at"], stale["disk"]["measured_at"], "{stale}");

    let (got, said) = said_in(&b, &state, "skein_resources", json!({"measure": "disk"}));
    assert_eq!(got["measure"], "asked", "{got} {said}");
    let name = skein::util::Name::new("example").unwrap();
    // The outbox tick's pass, which judges every kind.
    skein::inbox::copy_box(&name).expect("copied");
    let asks = skein::fleet::self_asks::measure_asks(&name);
    assert_eq!(
        asks.len(),
        1,
        "skein did not take the measure ask: {asks:?}"
    );
    let id = asks[0].0.clone();
    // A second ask while one waits is the same ask.
    let (again, _) = said_in(&b, &state, "skein_resources", json!({"measure": "disk"}));
    assert_eq!(again["measure"], "asked", "{again}");
    skein::inbox::copy_box(&name).expect("copied");
    assert_eq!(skein::fleet::self_asks::measure_asks(&name).len(), 1);

    let asked_at = chrono::Utc::now() - chrono::Duration::seconds(1);
    skein::resource_signal::write_every_box().unwrap();
    let after = signals();
    assert!(
        !asked_for_disk(&after),
        "still asked for disk a tick after removing it and asking: {after}"
    );
    assert!(after["disk"]["mb"].as_u64().unwrap() <= 1, "{after}");
    let measured: chrono::DateTime<chrono::Utc> = after["disk"]["measured_at"]
        .as_str()
        .unwrap_or_else(|| panic!("no measured_at: {after}"))
        .parse()
        .unwrap();
    assert!(
        measured >= asked_at,
        "measured {measured}, asked {asked_at}"
    );
    assert!(
        skein::fleet::self_asks::measure_asks(&name).is_empty(),
        "the ask outlived the walk that answered it"
    );
    let told: Vec<Value> = fs::read_dir(state.join("inbox"))
        .unwrap()
        .flatten()
        .filter_map(|e| serde_json::from_str::<Value>(&fs::read_to_string(e.path()).ok()?).ok())
        .filter(|m| m["answers"]["request"] == id.as_str())
        .collect();
    assert_eq!(
        told.iter()
            .map(|m| (m["answers"]["queue"].clone(), m["answers"]["state"].clone()))
            .collect::<Vec<_>>(),
        [(json!("measure"), json!("granted"))],
        "{told:?}"
    );
}

/// **A box's restart ask is a `restart` envelope in its outbox, one at a time, `cancel` withdraws
/// it, and a restart answers it** (SKEIN-1372, SKEIN-1517 slice 7). Through the shipped
/// `skein_resources` and skein's own outbox pass, `inbox::copy_box`, so what the restart rule reads
/// (`versions::restart_requested`) is skein's copy of what the tool filed.
///
/// What would make it fail: the tool writing anywhere but a `restart` envelope in the outbox, or
/// filing a second while one waits; `inbox::copy_box` not sending a restart envelope or its
/// withdrawal to `fleet::self_asks` (it is refused, and the rule never reads an ask); `cancel`
/// deleting instead of withdrawing (the copy still waits); the restart not answering the ask, or
/// the box not told of each state in its inbox.
#[test]
fn a_restart_ask_is_an_envelope_cancel_withdraws_it_and_a_restart_answers_it() {
    let _lock = common::env_lock();
    let (b, state) = disk_box("skein-tools-it-restart");
    let mut env = common::env_pins();
    env.set("SKEIN_HOME", b.at("home"));
    env.set("SKEIN_FLEET_ROOT", b.at("fleet"));
    b.put(
        "home/boxes/example/signals/resources.json",
        &json!({"at": "2026-10-31T10:00:00Z", "asks": [], "updates": [{"component": "claude-code",
                "have": "2.1.300", "new": "2.1.320",
                "restart_requested": false}]})
        .to_string(),
    );
    let name = skein::util::Name::new("example").unwrap();
    let outbox = b.at("fleet/.skein/outbox/example");
    let told = |id: &str| -> Vec<String> {
        skein::inbox::keep(&name);
        fs::read_dir(state.join("inbox"))
            .unwrap()
            .flatten()
            .filter_map(|e| serde_json::from_str::<Value>(&fs::read_to_string(e.path()).ok()?).ok())
            .filter(|m| m["answers"]["request"] == id && m["answers"]["queue"] == "restart")
            .map(|m| {
                m["answers"]["state"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    };

    let (got, said) = said_in(
        &b,
        &state,
        "skein_resources",
        json!({"restart": "when-idle"}),
    );
    assert_eq!(got["restart"], "when-idle", "{got} {said}");
    let id = got["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{got}"))
        .to_string();
    let filed: Value =
        serde_json::from_str(&fs::read_to_string(outbox.join(format!("{id}.json"))).unwrap())
            .unwrap();
    assert_eq!(
        (filed["kind"].clone(), filed["body"].clone()),
        (json!("restart"), json!({"when": "idle"})),
        "{filed}"
    );
    assert!(!skein::fleet::versions::restart_requested("example"));
    skein::inbox::copy_box(&name).expect("copied");
    assert!(
        skein::fleet::versions::restart_requested("example"),
        "skein did not take the restart ask"
    );
    assert_eq!(told(&id), ["received"]);
    let (again, _) = said_in(
        &b,
        &state,
        "skein_resources",
        json!({"restart": "when-idle"}),
    );
    assert_eq!(
        again["id"],
        id.as_str(),
        "a second ask was filed beside the first: {again}"
    );

    let (got, said) = said_in(&b, &state, "skein_resources", json!({"restart": "cancel"}));
    assert_eq!(got["restart"], "not-asked", "{got} {said}");
    assert_eq!(got["withdrawn"], json!([id]), "{got}");
    assert!(
        outbox.join(format!("{id}.json")).exists(),
        "cancel deleted the ask"
    );
    skein::inbox::copy_box(&name).expect("copied");
    assert!(
        !skein::fleet::versions::restart_requested("example"),
        "the withdrawal did not end the restart ask"
    );
    assert_eq!(told(&id), ["withdrawn"]);

    let (got, _) = said_in(
        &b,
        &state,
        "skein_resources",
        json!({"restart": "when-idle"}),
    );
    let next = got["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{got}"))
        .to_string();
    assert_ne!(next, id, "a withdrawn ask was asked again under its id");
    skein::inbox::copy_box(&name).expect("copied");
    assert!(skein::fleet::versions::restart_requested("example"));
    skein::fleet::self_asks::restarted(&name);
    assert!(!skein::fleet::versions::restart_requested("example"));
    assert_eq!(told(&next), ["granted"]);
}

/// **A box asks for a bigger disk allowance, a new ask replaces the old, and the owner's approval
/// raises the allowance at once and reaches the box** — as a typed answer in its inbox, in
/// `skein_requests`, which reads that answer, and in its signal file, from the host's record
/// (SKEIN-1517, slice 6). **What the owner approves is skein's copy of the ask**: the box rewrites
/// its envelope to a bigger size after the owner's page drew it, and the size the page drew is the
/// one granted.
///
/// What would make it fail: the tool writing anywhere but a `disk` envelope in the box's outbox, or
/// keeping the old id on a new ask; `inbox::copy_box` not sending a disk envelope to `diskask`
/// (it is refused, and nothing is drawn); the old ask left waiting beside the new one; `diskask::decide`
/// reading the box's file instead of skein's copy (the rewrite is refused as a change, or granted);
/// `decide` not setting the allowance; the inbox answer without its fields; the `disk` queue
/// missing from `skein_requests`, or its state read from the envelope rather than the inbox;
/// `disk_ask` missing from the signal file.
#[test]
fn a_disk_ask_approved_raises_the_allowance_and_the_box_is_told() {
    let _lock = common::env_lock();
    let (b, state) = disk_box("skein-tools-it-diskask");
    let mut env = common::env_pins();
    env.set("SKEIN_HOME", b.at("home"));
    env.set("SKEIN_FLEET_ROOT", b.at("fleet"));

    let (first, _) = said_in(
        &b,
        &state,
        "skein_request_disk",
        json!({"size": "15g", "why": "the index is 14G"}),
    );
    let (got, said) = said_in(
        &b,
        &state,
        "skein_request_disk",
        json!({"size": "20g", "why": "the index is 14G"}),
    );
    let id = got["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{got} {said}"))
        .to_string();
    let first_id = first["id"].as_str().unwrap().to_string();
    assert_ne!(first_id, id, "a new ask kept the old id");
    assert_eq!(got["replaces"], first["id"], "{got}");
    assert_eq!(
        said,
        format!(
            "skein: asked the owner for a 20.0G disk allowance (ask {id}). The answer arrives in \
             your inbox, and skein_requests shows it. It replaces ask {first_id}."
        )
    );
    let outbox = b.at("fleet/.skein/outbox/example");
    let filed: Value =
        serde_json::from_str(&fs::read_to_string(outbox.join(format!("{id}.json"))).unwrap())
            .unwrap();
    assert_eq!(
        (
            filed["kind"].as_str(),
            filed["body"]["size"].as_str(),
            filed["supersedes"].as_str()
        ),
        (Some("disk"), Some("20g"), Some(first_id.as_str())),
        "{filed}"
    );

    // The outbox tick's pass, which judges every kind, copies both asks; the Inbox draws the one
    // that waits.
    skein::inbox::copy_box(&skein::util::Name::new("example").unwrap()).expect("copied");
    let drawn = skein::diskask::for_box("example").expect("the box's ask");
    assert_eq!(
        (drawn.id.as_str(), drawn.mb, drawn.state.as_str()),
        (id.as_str(), 20 * 1024, "waiting")
    );
    skein::inbox::keep(&skein::util::Name::new("example").unwrap());
    let (got, _) = said_in(&b, &state, "skein_requests", json!({}));
    let row = |got: &Value, rid: &str| {
        got["requests"]
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["id"] == rid).cloned())
            .unwrap_or_else(|| panic!("no row for {rid}: {got}"))
    };
    assert_eq!(row(&got, &first_id)["state"], "superseded", "{got}");
    assert_eq!(row(&got, &id)["queue"], "disk", "{got}");
    assert_eq!(row(&got, &id)["state"], "waiting", "{got}");
    assert_eq!(row(&got, &id)["received"], true, "{got}");

    // The box rewrites its envelope after the page drew it.
    let mut rewritten = filed.clone();
    rewritten["body"]["size"] = json!("200g");
    fs::write(outbox.join(format!("{id}.json")), rewritten.to_string()).unwrap();

    let done = skein::diskask::decide(&drawn, true).expect("approved");
    assert_eq!((done.state.as_str(), done.mb), ("approved", 20 * 1024));
    assert_eq!(
        skein::fleet::box_disk_limit(&skein::util::Name::new("example").unwrap()),
        Some(20 * 1024),
        "the allowance is not the size the owner was shown"
    );
    // The typed answer in the box's inbox: its fields name the ask and its state.
    let typed: Vec<Value> = fs::read_dir(state.join("inbox"))
        .unwrap()
        .flatten()
        .filter_map(|e| serde_json::from_str::<Value>(&fs::read_to_string(e.path()).ok()?).ok())
        .filter(|m| m["answers"]["request"] == id.as_str())
        .collect();
    assert_eq!(typed.len(), 1, "{typed:?}");
    assert_eq!(
        (
            typed[0]["kind"].as_str(),
            typed[0]["answers"]["queue"].as_str(),
            typed[0]["answers"]["state"].as_str()
        ),
        (Some("answer"), Some("disk"), Some("approved")),
        "{typed:?}"
    );
    let (got, _) = said_in(&b, &state, "skein_requests", json!({}));
    assert_eq!(row(&got, &id)["state"], "approved", "{got}");

    let reading = skein::resource_signal::Reading {
        at: chrono::Utc::now(),
        disk_mb: Some(12902),
        disk_at: None,
        disk_limit_mb: skein::fleet::box_disk_limit(&skein::util::Name::new("example").unwrap()),
        fleet: skein::resource_signal::FleetDisk::NotAsked { over_by: 0 },
        fleet_full: None,
        cgroup: None,
        clean: None,
    };
    skein::resource_signal::write_box_with(
        &state,
        &reading,
        Vec::new(),
        skein::diskask::for_box("example")
            .map(|a| skein::resource_signal::DiskAskView::of(a, reading.disk_limit_mb)),
    )
    .unwrap();
    let (got, _) = said_in(&b, &state, "skein_resources", json!({}));
    assert_eq!(got["disk"]["limit_mb"], 20 * 1024, "{got}");
    assert_eq!(got["disk_ask"]["id"], id.as_str(), "{got}");
    assert_eq!(got["disk_ask"]["state"], "approved", "{got}");
}

/// **An approved disk ask whose allowance is set lower afterwards is shown as lowered, not as
/// approved** (SKEIN-1516, the disk noun). The owner approves 20G, then puts the box back to 10G
/// in its settings. The answer on record and in the box's inbox still says `approved`; the
/// allowance skein measures the box against says 10G. The tick's signal file and `skein_requests`
/// both follow the allowance.
///
/// What would make it fail: the tick writing the record's answer into the signal file
/// (`DiskAskView::of` not deriving), or `skein_requests` showing the inbox's word for the ask the
/// signal file names (it says `approved`).
#[test]
fn an_approved_disk_ask_whose_allowance_was_lowered_is_not_shown_approved() {
    let _lock = common::env_lock();
    let (b, state) = disk_box("skein-tools-it-disklowered");
    let mut env = common::env_pins();
    env.set("SKEIN_HOME", b.at("home"));
    env.set("SKEIN_FLEET_ROOT", b.at("fleet"));
    env.set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    // The fleet's own reading answers for a roomy disk.
    let _seam = skein::place::seam::install(Box::new(|argv| {
        let fleet = argv.iter().any(|a| a.contains("/proc/meminfo"));
        let out = match fleet {
            true => {
                "printf 'mem_total 8192\\nmem_used 1024\\ncpus 4\\ndisk_dev /dev/x\\n\
                     disk_total 102400\\ndisk_used 1024\\ndisk_avail 101376\\n'"
            }
            false => return None,
        };
        Some(vec!["sh".to_string(), "-c".to_string(), out.to_string()])
    }));
    let name = skein::util::Name::new("example").unwrap();
    skein::fleet::set_box_disk_limit(&name, Some("10g")).unwrap();
    let (asked, said) = said_in(
        &b,
        &state,
        "skein_request_disk",
        json!({"size": "20g", "why": "the index is 14G"}),
    );
    let id = asked["id"].as_str().expect("an id").to_string();
    skein::diskask::copy_every_box();
    let ask = skein::diskask::for_box("example").expect("the box's ask");
    skein::diskask::decide(&ask, true).expect("approved");
    skein::inbox::keep(&name);
    let shown = |b: &Box_| -> (Value, Value) {
        skein::resource_signal::write_every_box().unwrap();
        let (resources, _) = said_in(b, &state, "skein_resources", json!({}));
        let (requests, _) = said_in(b, &state, "skein_requests", json!({}));
        let row = requests["requests"]
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["id"] == id.as_str()).cloned())
            .unwrap_or_else(|| panic!("no row for {id}: {requests} ({said})"));
        (resources["disk_ask"].clone(), row)
    };

    let (signal, row) = shown(&b);
    assert_eq!(
        (signal["state"].as_str(), row["state"].as_str()),
        (Some("approved"), Some("approved")),
        "an allowance that bears the answer out is not shown approved: {signal} {row}"
    );

    skein::fleet::set_box_disk_limit(&name, Some("10g")).unwrap();
    assert_eq!(
        skein::diskask::for_box("example").map(|a| a.state),
        Some("approved".to_string()),
        "the record no longer says approved, so nothing here disagrees with reality"
    );
    let (signal, row) = shown(&b);
    assert_eq!(
        (signal["state"].as_str(), row["state"].as_str()),
        (Some("lowered"), Some("lowered")),
        "{signal} {row}"
    );
    assert_eq!(
        row["says"],
        "The owner approved 20 GB, but the allowance has since been set to 10 GB. Ask again if \
         it still needs more.",
        "{row}"
    );
    assert_eq!(row["answer"]["answers"]["state"], "approved", "{row}");
}

/// **A denied ask changes nothing and the box is told.**
///
/// What would make it fail: a denial that sets the allowance, or one `skein_requests` does not
/// report as denied.
#[test]
fn a_disk_ask_denied_leaves_the_allowance_and_the_box_is_told() {
    let _lock = common::env_lock();
    let (b, state) = disk_box("skein-tools-it-diskdeny");
    let mut env = common::env_pins();
    env.set("SKEIN_HOME", b.at("home"));
    env.set("SKEIN_FLEET_ROOT", b.at("fleet"));
    let (got, said) = said_in(
        &b,
        &state,
        "skein_request_disk",
        json!({"size": "20g", "why": "the index is 14G"}),
    );
    assert_eq!(got["state"], "waiting", "{got} {said}");
    skein::diskask::copy_every_box();
    let ask = skein::diskask::for_box("example").expect("the box's ask");
    skein::diskask::decide(&ask, false).expect("denied");
    assert_eq!(
        skein::fleet::box_disk_limit(&skein::util::Name::new("example").unwrap()),
        Some(10 * 1024)
    );
    let (got, _) = said_in(&b, &state, "skein_requests", json!({}));
    assert_eq!(got["requests"][0]["state"], "denied", "{got}");
}

/// **A size that is not a size, an ask for no more than the box has, and a reason that is not one
/// short line are refused at the tool, and nothing is filed.**
///
/// What would make it fail: the tool not parsing the size (or reading a bare number as GiB),
/// not comparing it with the signal file's allowance, or not capping the reason.
#[test]
fn a_bad_disk_ask_is_refused_at_the_tool() {
    let (b, state) = disk_box("skein-tools-it-diskbad");
    let long = "x".repeat(301);
    for (args, error, says) in [
        (json!({"size": "plenty", "why": "w"}), "size-is-not-a-size", "skein: \"plenty\" is not a size. Ask with one such as 20g or 20480m."),
        (json!({"size": "20", "why": "w"}), "size-is-not-a-size", "skein: \"20\" is not a size. Ask with one such as 20g or 20480m."),
        (json!({"size": "8g", "why": "w"}), "not-more", "skein: this box's allowance is already 10.0G, so 8.0G would not raise it. Ask for more than 10.0G."),
        (json!({"size": "10g", "why": "w"}), "not-more", "skein: this box's allowance is already 10.0G, so 10.0G would not raise it. Ask for more than 10.0G."),
        (json!({"size": "20g", "why": long}), "why-must-be-one-line", "skein: say why in one line of at most 300 bytes."),
        (json!({"size": "20g", "why": "two\nlines"}), "why-must-be-one-line", "skein: say why in one line of at most 300 bytes."),
    ] {
        let (got, said) = said_in(&b, &state, "skein_request_disk", args.clone());
        assert_eq!(got["error"], error, "{args} {got}");
        assert_eq!(said, says, "{args}");
    }
    assert_eq!(
        fs::read_dir(b.at("fleet/.skein/outbox/example"))
            .unwrap()
            .count(),
        0,
        "a refused ask was filed"
    );
}

/// **A box's own `state` in its disk ask is never the answer**: `approved` or `denied` written
/// into its envelope, with nothing in the inbox, reads as waiting.
///
/// What would make it fail: `requests` reading the disk ask's state from its file rather than
/// from the answer over the inbox.
#[test]
fn a_disk_ask_the_box_says_is_decided_still_waits() {
    for claimed in ["approved", "denied"] {
        let (b, state) = disk_box("skein-tools-it-diskforged");
        let ask = json!({"id": "d-0000abab", "size": "20g", "why": "w", "state": claimed,
                         "asked": "2026-10-31T10:00:00Z"});
        b.file(
            "example",
            json!({"schema": 1, "id": "d-0000abab", "kind": "disk", "state": claimed,
                   "at": "2026-10-31T10:00:00Z", "body": ask}),
        );
        let (got, _) = said_in(&b, &state, "skein_requests", json!({}));
        assert_eq!(got["requests"][0]["queue"], "disk", "{got}");
        assert_eq!(got["requests"][0]["state"], "waiting", "{claimed}: {got}");
    }
}

/// **Five answers lost from a box's inbox do not hold it at the cap: one pass puts them back and a
/// sixth question goes through** (SKEIN-1517, the first case of SKEIN-1895).
///
/// The owner answers five questions, and every answer is deleted from the box's inbox. The box then
/// counts all five as waiting and is refused a sixth: the loss alone strands it, which is the
/// failure. One pass of `inbox::keep_every_box` writes the five answers back from skein's records,
/// and the sixth question is filed.
///
/// What would make it fail: the pass returning before it writes, or not reading the question
/// records (the sixth is refused after it); answers written back in a shape the tool does not read
/// as an answer (the same).
#[test]
fn five_lost_answers_come_back_and_a_sixth_question_goes_through() {
    let _lock = common::env_lock();
    let b = Box_::new("skein-tools-it-lostfive");
    let mut env = common::env_pins();
    env.set("SKEIN_HOME", b.at("home"));
    env.set("SKEIN_FLEET_ROOT", b.at("fleet"));
    b.put(
        "home/places/example.json",
        r#"{"sandbox":"example","ns_pid":0,"home":"","tree":""}"#,
    );
    for n in 0..5 {
        let id = format!("q-{n}");
        b.file(
            "example",
            json!({"schema": 1, "id": id, "kind": "question",
                   "at": format!("2026-09-24T10:0{n}:00Z"),
                   "body": {"question": format!("question {n}?"), "options": ["Keep it"]}}),
        );
        let ask = skein::asks::Ask {
            id,
            box_name: "example".into(),
            question: format!("question {n}?"),
            options: vec!["Keep it".into()],
            ..Default::default()
        };
        skein::asks::answer(&ask, &skein::asks::Reply::Answer("Keep it".into())).expect("answered");
    }
    let inbox = b.at("home/boxes/example/inbox");
    let delivered: Vec<_> = fs::read_dir(&inbox).unwrap().flatten().collect();
    assert_eq!(delivered.len(), 5, "the five answers were not delivered");
    for e in delivered {
        fs::remove_file(e.path()).unwrap();
    }
    let state = b.at("home/boxes/example");
    let ask_sixth = || {
        b.call_in(
            &state,
            "example",
            "skein_ask_person",
            json!({"question": "a sixth?", "options": ["Keep it"]}),
        )
    };
    let got = ask_sixth();
    assert_eq!(
        got["error"], "at-cap",
        "with five answers lost, the box should count five waiting: {got}"
    );

    assert_eq!(skein::inbox::keep_every_box(), Ok(5));
    let got = ask_sixth();
    assert_eq!(
        got["state"], "waiting",
        "the sixth question was refused after the answers came back: {got}"
    );
}

/// **A package answer lost from a box's inbox does not strand the ask: one pass puts it back, and
/// the same ask files again** (SKEIN-1517, §2.5 of `docs/designs/one-outbox.md`).
///
/// The box asks for a package through the shipped tool and the real verb, skein copies it, and
/// the owner denies it. Then the answer is deleted from the box's inbox, so the verb, which
/// reads only the inbox, takes the ask as still open and files nothing new: the loss alone has
/// stranded it, which is the failure. One pass of `inbox::keep_every_box` writes the denial back
/// from skein's record, and the same ask is filed again as a new request.
///
/// What would make it fail: the pass returning before it writes, or not reading the package
/// records (the third ask is swallowed as "already asked"); an answer written back in a shape the
/// verb does not read as closing the ask (the same).
#[test]
fn a_lost_package_answer_comes_back_and_the_same_ask_files_again() {
    let _lock = common::env_lock();
    let b = Box_::new("skein-tools-it-lostpkg");
    let mut env = common::env_pins();
    env.set("SKEIN_HOME", b.at("home"));
    env.set("SKEIN_FLEET_ROOT", b.at("fleet"));
    b.with_skein();
    fs::create_dir_all(b.at("fleet/.skein/outbox/example")).unwrap();
    fs::create_dir_all(b.at("home/boxes/example/inbox")).unwrap();
    let state = b.at("home/boxes/example");
    let ask = || {
        b.call_in(
            &state,
            "example",
            "skein_request_package",
            json!({"manager": "apt", "packages": ["libnss3"], "why": "chromium needs it"}),
        )
    };
    let first = ask();
    let id = first["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{first}"))
        .to_string();
    let name = skein::util::Name::new("example").unwrap();
    skein::inbox::copy_box(&name).expect("copied");
    let denied = skein::substrate::Request {
        id: id.clone(),
        box_name: "example".into(),
        kind: "apt".into(),
        packages: vec!["libnss3".into()],
        state: "pending".into(),
        ..Default::default()
    };
    skein::substrate::decide(&denied, false, false).expect("denied");
    let inbox = b.at("home/boxes/example/inbox");
    let answers = || -> Vec<std::path::PathBuf> {
        fs::read_dir(&inbox)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.to_string_lossy()
                    .contains(&format!("answer.package.{id}."))
            })
            .collect()
    };
    assert!(
        answers()
            .iter()
            .any(|p| p.to_string_lossy().ends_with(".denied.json")),
        "the denial was not delivered: {:?}",
        answers()
    );
    for a in answers() {
        fs::remove_file(a).unwrap();
    }

    let stranded = ask();
    assert_eq!(
        stranded["id"], id,
        "with its answer lost, the ask should read as still open: {stranded}"
    );

    skein::inbox::keep_every_box().expect("kept");
    let again = ask();
    let new = again["id"].as_str().unwrap_or_else(|| panic!("{again}"));
    assert_ne!(
        new, id,
        "after the pass the same ask was still swallowed as already asked: {again}"
    );
    assert_eq!(again["state"], "waiting", "{again}");
}

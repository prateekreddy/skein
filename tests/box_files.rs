//! **What skein and a box write for each other to read, held to one sample** (SKEIN-2132): a field
//! renamed, dropped or retyped on one side fails here with the file's name and the field's, instead
//! of reading as absent on the other.
//!
//! The sample is `src/plugin/tests/box-files.ts`, which says what is promised between the two. This
//! file holds skein's own types to it ([`skeins_types_are_the_samples`]) and runs the box's tools
//! over it ([`the_boxs_tools_ask_only_for_what_skein_writes`]); `box-files.test.tsx` beside the
//! sample does the same for the hooks.

mod common;

use common::{box_shell, have, skip, Scratch};
use serde::de::{DeserializeOwned, Deserializer, Visitor};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn sample() -> Value {
    let text = include_str!("../src/plugin/tests/box-files.ts");
    let (_, body) = text.split_once("const BOX_FILES = ").expect("no BOX_FILES");
    serde_json::from_str(body).expect("the sample is not JSON")
}

/// Every field of `v`, an array's elements taken together: `clean.items[].path`.
fn fields(v: &Value, at: &str, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            for (k, v) in o {
                let dot = if at.is_empty() { "" } else { "." };
                let path = format!("{at}{dot}{k}");
                fields(v, &path, out);
                out.insert(path);
            }
        }
        Value::Array(all) => all.iter().for_each(|v| fields(v, &format!("{at}[]"), out)),
        _ => {}
    }
}

/// Every `<file> <field>` of the sample.
fn sampled() -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (file, v) in sample().as_object().unwrap() {
        let mut of = BTreeSet::new();
        fields(v, "", &mut of);
        out.extend(of.iter().map(|f| format!("{file} {f}")));
    }
    out
}

// ---- skein's own types

/// The names `T` reads and writes, as serde has them.
fn names<T: DeserializeOwned>() -> &'static [&'static str] {
    struct Names<'a>(&'a mut &'static [&'static str]);
    impl<'de> Deserializer<'de> for Names<'_> {
        type Error = serde::de::value::Error;
        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            v: V,
        ) -> Result<V::Value, Self::Error> {
            *self.0 = fields;
            self.deserialize_any(v)
        }
        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(serde::de::Error::custom("only its names are wanted"))
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf option unit
            unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
        }
    }
    let mut got: &'static [&'static str] = &[];
    let _ = T::deserialize(Names(&mut got));
    assert!(!got.is_empty(), "not a struct with named fields");
    got
}

/// The sample's objects at `at`, a path as [`fields`] gives them, or the file itself for "".
fn objects(file: &str, at: &str) -> Vec<Value> {
    let mut here = vec![sample()[file].clone()];
    for step in at.split('.').filter(|s| !s.is_empty()) {
        let key = step.trim_end_matches("[]");
        here = here
            .into_iter()
            .filter_map(|v| v.get(key).cloned())
            .flat_map(|v| match v {
                Value::Array(all) if step.ends_with("[]") => all,
                v => vec![v],
            })
            .collect();
    }
    assert!(!here.is_empty(), "the sample's {file} has no {at}");
    here
}

/// What of `T` and the sample's objects at `at` in `file` disagree: a name only one of them has,
/// and a value `T` refuses.
fn read_by<T: DeserializeOwned>(file: &str, at: &str) -> Vec<String> {
    let there = objects(file, at);
    let have: BTreeSet<&str> = there
        .iter()
        .flat_map(|o| o.as_object().unwrap().keys().map(String::as_str))
        .collect();
    let mine: BTreeSet<&str> = names::<T>().iter().copied().collect();
    let dot = if at.is_empty() { "" } else { "." };
    let mut wrong: Vec<String> = mine
        .difference(&have)
        .map(|f| format!("{file} {at}{dot}{f}: skein has it and the sample does not"))
        .chain(
            have.difference(&mine)
                .map(|f| format!("{file} {at}{dot}{f}: the sample has it and skein does not")),
        )
        .collect();
    for o in &there {
        let text = serde_json::to_string_pretty(o).unwrap();
        if let Err(e) = serde_json::from_str::<T>(&text) {
            let line = text.lines().nth(e.line().saturating_sub(1)).unwrap_or("");
            wrong.push(format!("{file} {at}: {} ({e})", line.trim()));
        }
    }
    wrong
}

/// [`read_by`], and that what `T` writes of each object is the object.
fn written_by<T: DeserializeOwned + Serialize>(file: &str, at: &str) -> Vec<String> {
    let mut wrong = read_by::<T>(file, at);
    for o in objects(file, at) {
        let Ok(t) = serde_json::from_value::<T>(o.clone()) else {
            continue;
        };
        let back = serde_json::to_value(&t).unwrap();
        for (k, v) in o.as_object().unwrap() {
            // An object is held by its own type, where it is.
            let own = |v: &Value| v.is_object() || v.as_array().is_some_and(|a| a[0].is_object());
            let same = |b: &Value| b == v || (own(v) && own(b));
            if !back.get(k).is_some_and(same) {
                let got = back.get(k).cloned().unwrap_or(Value::Null);
                wrong.push(format!(
                    "{file} {at} {k}: {v} in the sample, {got} from skein"
                ));
            }
        }
    }
    wrong
}

/// **The server's types and the sample have the same fields, of the same types.**
///
/// What would make it fail: a field added to a type and not to the sample, or renamed, dropped or
/// retyped in either. An object of the sample no type here answers for fails too, so a new one is
/// not left out.
#[test]
fn skeins_types_are_the_samples() {
    use skein::jobs::{remote::Sent, Holder, Usage, View, ViewJob};
    use skein::remotejob::{End, Offer, Offers};
    use skein::resource_signal::repo_view::{BoxRow, JobRow, RepoView, Worktree};
    use skein::resource_signal::*;
    let mut wrong = Vec::new();
    let mut held = BTreeSet::new();
    macro_rules! hold {
        ($how:ident, $($file:literal $at:literal $t:ty,)*) => {$(
            wrong.extend($how::<$t>($file, $at));
            held.insert(format!("{} {}", $file, $at));
        )*};
    }
    hold! { written_by,
        "resources.json" "" Signals,
        "resources.json" "disk" DiskLevel,
        "resources.json" "cpu" CpuLevel,
        "resources.json" "memory" MemoryLevel,
        "resources.json" "pids" PidsLevel,
        "resources.json" "asks[]" Ask,
        "resources.json" "updates[]" Update,
        "resources.json" "clean" CleanList,
        "resources.json" "clean.items[]" CleanItem,
        "resources.json" "clean.repo_cache" RepoCacheList,
        "resources.json" "clean.repo_tools" RepoToolsList,
        "resources.json" "clean.repo_tools.versions[]" ToolVersionItem,
        "resources.json" "clean.terminals[]" skein::fleet::Terminal,
        "resources.json" "disk_ask" DiskAskView,
        "resources.json" "notes[]" Note,
        "resources.json" "slept" skein::jobs::pulse::Slept,
        "repo.json" "" RepoView,
        "repo.json" "boxes[]" BoxRow,
        "repo.json" "boxes[].worktrees[]" Worktree,
        "repo.json" "boxes[].jobs[]" JobRow,
        "jobs.json" "" View,
        "jobs.json" "jobs[]" ViewJob,
        "jobs.json" "jobs[].used" Usage,
        "jobs.json" "jobs[].sent" Sent,
        "jobs.json" "holders[]" Holder,
        "machines.json" "" Offers,
        "machines.json" "machines[]" Offer,
        "remote/<id>.end" "" End,
        "notice.json" "" skein::state::notice::Told,
    }
    hold! { read_by,
        "mod.json" "" skein::signals::EngineSignal,
        "mod.json" "turn" skein::signals::EngineTurn,
        "mod.json" "watchers[]" skein::signals::EngineWatcher,
        "mod.json" "mail" skein::signals::HeldMail,
        "mod.json" "mail.boxes[]" skein::signals::HeldFrom,
    }
    // For whoever looks at the file: the sample says so.
    wrong.retain(|w| w != "mod.json heart: the sample has it and skein does not");
    // `CleanItem` answers for these where the box's own items are.
    held.insert("resources.json clean.repo_cache.items[]".into());
    // Not structs: a line for each kind, and [`a_limit_is_read_by_the_samples_names`]'s.
    for at in ["resources.json cleared", "mod.json limit", "mod.json heart"] {
        held.insert(at.into());
    }
    let objects: BTreeSet<String> = sampled()
        .iter()
        .map(|f| {
            let (file, path) = f.split_once(' ').unwrap();
            let parent = path.rsplit_once('.').map_or("", |(p, _)| p);
            format!("{file} {parent}")
        })
        .collect();
    wrong.extend(
        objects
            .difference(&held)
            .map(|o| format!("{o}: nothing here says which of skein's types it is")),
    );
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// **`mod.json`'s `limit`, which the server keeps as the box wrote it, is read by the sample's
/// names.** What would make it fail: `engine_limit_line` asking for another name.
#[test]
fn a_limit_is_read_by_the_samples_names() {
    let line = |without: &str| {
        let mut v = sample()["mod.json"].clone();
        v["state"] = json!("error");
        v["limit"]["mark"] = json!(100);
        v["limit"].as_object_mut().unwrap().remove(without);
        let now = "2025-12-31T23:00:00Z".parse().unwrap();
        let read = skein::signals::EngineRead::Fresh(serde_json::from_value(v).unwrap());
        skein::signals::engine_limit_line(&read, now)
    };
    let whole = line("");
    assert!(
        whole.is_some(),
        "mod.json limit: skein reads its kind, mark or resetsAt by another name"
    );
    for f in ["kind", "mark", "resetsAt"] {
        assert_ne!(
            line(f),
            whole,
            "mod.json limit.{f}: skein says the same without it"
        );
    }
}

// ---- the box's tools

/// Runs one of the plugin's tools as it is, but for this: each name it asks a file of `signals/`
/// for is written down, as `<file> <field>`.
const ASKED: &str = r#"
import json, os, runpy, sys
def note(p):
    with open(os.environ["BOX_FILES_ASKED"], "a") as f:
        f.write(p + "\n")
class Asked(dict):
    def __init__(self, d, at):
        super().__init__((k, wrap(v, at + k)) for k, v in d.items())
        self.at = at
    def get(self, k, *d):
        note(self.at + k)
        return super().get(k, *d)
    def __getitem__(self, k):
        note(self.at + k)
        return super().__getitem__(k)
    def __contains__(self, k):
        note(self.at + k)
        return super().__contains__(k)
def wrap(v, at):
    if isinstance(v, dict):
        return Asked(v, at + ("" if at.endswith(" ") else "."))
    return [wrap(x, at + "[]") for x in v] if isinstance(v, list) else v
load = json.load
def asked(f, **k):
    v = load(f, **k)
    _, ours, file = str(getattr(f, "name", "")).partition("/signals/")
    return wrap(v, file + " ") if ours else v
json.load = asked
sys.argv = sys.argv[1:]
runpy.run_path(sys.argv[0], run_name="__main__")
"#;

const NOW: &str = "2026-01-01T00:00:00Z";
const SOON: &str = "2026-01-01T00:03:00.000Z";

/// A box whose `signals/` skein has filled from the sample.
struct Boxed {
    dir: Scratch,
    /// The plugin's `bin/`: this tree's, or the one named to ask an older plugin.
    bin: PathBuf,
}

impl Boxed {
    fn new(prefix: &str) -> Boxed {
        let bin = std::env::var_os("SKEIN_BOX_FILES_BIN").map_or(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/plugin/bin"),
            PathBuf::from,
        );
        let b = Boxed {
            dir: Scratch::temp(prefix),
            bin,
        };
        for at in [
            "state/signals/remote",
            "state/inbox",
            "fleet/.skein/outbox/web-main",
            "fleet/.skein/jobs/requests/web-main",
            "fixture/box/tree/target",
            "fixture/box/tree/queued",
            "fixture/box/tree/old/debug/deps",
            "fixture/box/home/.cache/pip",
            "fixture/box/home/.cache/pad",
            "fixture/cache/npm",
            "fixture/tools/rustup/1.92.0",
        ] {
            std::fs::create_dir_all(b.at(at)).unwrap();
        }
        for file in sample().as_object().unwrap().keys() {
            b.put(file, |_| ());
        }
        std::fs::write(b.at("state/signals/remote/j-1.out"), "").unwrap();
        b
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    /// The sample's `file` with `change` made to it, as skein would have written it just now.
    fn put(&self, file: &str, change: impl Fn(&mut Value)) {
        let mut v = sample()[file].clone();
        change(&mut v);
        let stamp = |ahead| {
            (chrono::Utc::now() + chrono::Duration::seconds(ahead))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        };
        let text = v
            .to_string()
            .replace(NOW, &stamp(0))
            .replace(SOON, &stamp(180))
            .replace("/fixture", &self.at("fixture").display().to_string());
        let to = self.at("state/signals").join(file.replace("<id>", "j-1"));
        let made = to.with_extension("new");
        std::fs::write(&made, text).unwrap();
        std::fs::rename(&made, &to).unwrap();
    }

    fn env(&self, c: &mut Command) {
        c.current_dir(self.at("fixture/box/tree"))
            .env("SKEIN_STATE", self.at("state"))
            .env("SKEIN_BOX", "web-main")
            .env("SKEIN_FLEET_ROOT", self.at("fleet"))
            .env("SKEIN_HOME", self.at("skein"))
            .env("HOME", self.at("fixture/box/home"))
            .env("XDG_STATE_HOME", self.at("told"))
            .env("BOX_FILES_ASKED", self.at("asked"))
            .env("SKEIN_JOB_LOCK", self.at("heavy.lock"))
            .env_remove("SKEIN_JOB_ID")
            .env_remove("SKEIN_BOX_PRIVILEGED")
            .env_remove("CLAUDE_CODE_SESSION_ID");
    }

    fn tool(&self, tool: &str, args: &[&str]) -> Command {
        let mut c = Command::new("python3");
        c.args(["-c", ASKED])
            .arg(self.bin.join(tool))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        self.env(&mut c);
        c
    }

    fn run(&self, tool: &str, args: &[&str], given: &str) -> String {
        said(self.tool(tool, args), given)
    }

    fn asked(&self) -> BTreeSet<String> {
        std::fs::read_to_string(self.at("asked"))
            .unwrap_or_default()
            .lines()
            .map(|l| l.replace("remote/j-1.end", "remote/<id>.end"))
            .collect()
    }

    /// Wait for `there`, which a tool started beside this brings about.
    fn until(&self, what: &str, there: impl Fn() -> bool) {
        let began = Instant::now();
        while !there() {
            assert!(
                began.elapsed() < Duration::from_secs(30),
                "never happened: {what}. Asked for: {:#?}",
                self.asked()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// What `c` prints, given `given` on its input.
fn said(mut c: Command, given: &str) -> String {
    use std::io::Write;
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // One that reads no input may be gone already.
    let _ = child.stdin.take().unwrap().write_all(given.as_bytes());
    let out = child.wait_with_output().unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The fields no Python tool asks for by name, and who reads each: the agent, to whom
/// `skein_resources` and `skein_repo` give their file whole; skein, which reads its last file back or
/// whose own record the object is; the shell scripts, held to the sample below; or a hook, held to it
/// by `box-files.test.tsx`.
const READ_ELSEWHERE: &[(&str, &str)] = &[
    (
        "jobs.json jobs[].sent.quiet_since",
        "skein: the queue's own record",
    ),
    (
        "jobs.json jobs[].sent.refused",
        "skein: the queue's own record",
    ),
    ("repo.json at", "the agent"),
    ("repo.json box", "the agent"),
    ("repo.json boxes", "mailbox.sh"),
    ("repo.json boxes[].cpu_cores", "the agent"),
    ("repo.json boxes[].destroyed", "mailbox.sh"),
    ("repo.json boxes[].disk_limit_mb", "the agent"),
    ("repo.json boxes[].disk_mb", "the agent"),
    ("repo.json boxes[].jobs", "the agent"),
    ("repo.json boxes[].jobs[].class", "the agent"),
    ("repo.json boxes[].jobs[].command", "the agent"),
    ("repo.json boxes[].jobs[].cores", "the agent"),
    ("repo.json boxes[].jobs[].granted_cores", "the agent"),
    ("repo.json boxes[].jobs[].id", "the agent"),
    ("repo.json boxes[].jobs[].position", "the agent"),
    ("repo.json boxes[].jobs[].reason", "the agent"),
    ("repo.json boxes[].jobs[].start_secs", "the agent"),
    ("repo.json boxes[].jobs[].state", "the agent"),
    ("repo.json boxes[].jobs[].worktree", "the agent"),
    ("repo.json boxes[].jobs_unread", "the agent"),
    ("repo.json boxes[].name", "mailbox.sh"),
    ("repo.json boxes[].running", "the agent"),
    ("repo.json boxes[].worktrees", "the agent"),
    ("repo.json boxes[].worktrees[].branch", "the agent"),
    ("repo.json boxes[].worktrees[].held_by", "the agent"),
    ("repo.json boxes[].worktrees[].item", "the agent"),
    ("repo.json boxes[].worktrees[].lane", "the agent"),
    ("repo.json boxes[].worktrees[].main", "the agent"),
    ("repo.json boxes[].worktrees[].path", "the agent"),
    ("repo.json boxes[].worktrees[].state", "the agent"),
    ("repo.json repo", "the agent"),
    ("resources.json asks[].amount", "band.tsx"),
    ("resources.json asks[].live_mb", "the agent"),
    ("resources.json asks[].since", "skein"),
    ("resources.json asks[].why", "the agent"),
    ("resources.json clean.repo_cache.items[].kind", "the agent"),
    ("resources.json clean.repo_cache.items[].live", "the agent"),
    ("resources.json clean.repo_cache.items[].shown", "the agent"),
    ("resources.json cpu", "the status line"),
    ("resources.json cpu.cores", "the status line"),
    ("resources.json cpu.usage_usec", "skein"),
    ("resources.json disk.fleet", "the agent"),
    ("resources.json disk.fleet_over_by_mb", "the agent"),
    ("resources.json disk.measured_at", "the agent"),
    ("resources.json disk_ask.decided", "the agent"),
    ("resources.json disk_ask.mb", "the agent"),
    ("resources.json housekeeping", "housekeeping.ts"),
    ("resources.json memory", "the status line"),
    ("resources.json memory.anon", "the status line"),
    ("resources.json memory.cache", "the agent"),
    ("resources.json memory.high", "the status line"),
    ("resources.json memory.max", "the agent"),
    ("resources.json memory.oom_kills", "skein"),
    ("resources.json memory.read_at", "skein"),
    ("resources.json memory.throttled", "skein"),
    ("resources.json memory.throttled_per_min", "skein"),
    ("resources.json notes[].count", "skein"),
    ("resources.json notes[].paths", "skein"),
    ("resources.json notes[].since", "skein"),
    ("resources.json pids", "the agent"),
    ("resources.json pids.current", "the agent"),
    ("resources.json pids.max", "the agent"),
    ("resources.json slept.from", "skein"),
    ("resources.json slept.secs", "skein"),
    ("resources.json updates[].component", "band.tsx"),
    ("resources.json updates[].have", "the agent"),
    ("resources.json updates[].new", "band.tsx"),
    ("resources.json updates[].restart_requested", "band.tsx"),
];

/// **The plugin's tools ask the files skein writes for nothing that is not in the sample, and every
/// field of the sample is read by someone.**
///
/// Each tool runs as a box runs it, over the sample and over what it takes to reach its other
/// readings. What would make it fail: a tool asking for a name skein does not write (a field renamed
/// in either), or a field that no tool asks for any more and [`READ_ELSEWHERE`] does not name.
#[cfg(target_os = "linux")]
#[test]
fn the_boxs_tools_ask_only_for_what_skein_writes() {
    if !have("python3") || !have("git") {
        return skip("the plugin's tools are python3's, and skein-job lists a checkout's files");
    }
    let b = Boxed::new("skein-box-files-tools");
    let session = |id: &str| json!({"session_id": id, "source": "startup"}).to_string();

    // skein-resources: what each hook and the monitor say.
    b.run("skein-resources", &["session-start"], &session("s1"));
    b.run("skein-resources", &["prompt"], &session("s2"));
    b.run("skein-resources", &["pre-tool-use"], &session("s3"));
    let look = b.at("look").display().to_string();
    let monitor = ["monitor", "--passes", "1", "--state", &look];
    b.run("skein-resources", &monitor, "");
    b.put("resources.json", |v| v["asks"] = json!([]));
    b.run("skein-resources", &monitor, "");
    b.put("resources.json", |v| v["asks"][0]["enter"] = Value::Null);
    b.run("skein-resources", &["prompt"], &session("s4"));
    b.put("notice.json", |v| {
        v["going"] = json!(false);
        v["calls_off"] = Value::Null;
    });
    b.run("skein-resources", &["prompt"], &session("s5"));
    b.put("resources.json", |_| ());

    // skein-more-time: given, so it says when the box restarts.
    if b.bin.join("skein-more-time").exists() {
        let child = b
            .tool("skein-more-time", &["5", "a build"])
            .spawn()
            .unwrap();
        let outbox = b.at("fleet/.skein/outbox/web-main");
        let ask = || {
            let mut there = std::fs::read_dir(&outbox).unwrap().flatten();
            there.find_map(|f| {
                let name = f.file_name().into_string().unwrap();
                Some(name.strip_suffix(".json")?.to_string()).filter(|n| n.starts_with("t-"))
            })
        };
        b.until("the ask for more time", || ask().is_some());
        let answer = json!({"answers": {"request": ask().unwrap(), "state": "granted"}});
        std::fs::write(b.at("state/inbox/1.json"), answer.to_string()).unwrap();
        child.wait_with_output().unwrap();
    }

    // skein-mcp: its command line, then its tools.
    b.run("skein-mcp", &["requests"], "");
    b.run("skein-mcp", &["clean"], "");
    b.put("resources.json", |v| {
        v["clean"]["items"][0]["kind"] = json!("repo CI output");
        v["clean"]["repo_tools"]["open_checked_at"] = Value::Null;
    });
    b.run("skein-mcp", &["clean"], "");
    b.put("resources.json", |_| ());
    let calls: String = [
        ("skein_repo", json!({})),
        ("skein_resources", json!({"by": "disk"})),
        ("skein_resources", json!({"restart": "when-idle"})),
        (
            "skein_request_disk",
            json!({"size": "60G", "why": "a build"}),
        ),
    ]
    .iter()
    .map(|(tool, args)| {
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                          "params": {"name": tool, "arguments": args}});
        format!("{call}\n")
    })
    .collect();
    b.run("skein-mcp", &[], &calls);

    // skein-job: its list, a job refused elsewhere and then run here to its end, and one sent.
    let git = Command::new("git")
        .args(["init", "-q"])
        .arg(b.at("fixture/box/tree"))
        .status();
    assert!(git.unwrap().success());
    b.put("jobs.json", |v| {
        v["unread"] = json!("");
        v["jobs"][0]["min"] = json!(0);
    });
    b.run("skein-job", &["bump"], "");
    let on = ["run", "--id", "j-1", "--on", "mini-01", "--", "true"];
    let child = b.tool("skein-job", &on).spawn().unwrap();
    b.until("a wait that names who holds the cores", || {
        b.asked().contains("jobs.json holders[].secs")
    });
    let state = |s: &str| {
        b.put("jobs.json", |v| {
            v["unread"] = json!("");
            v["jobs"][0]["state"] = json!(s);
        })
    };
    state("granted");
    let request = b.at("fleet/.skein/jobs/requests/web-main/j-1.json");
    b.until("the job's end", || {
        std::fs::read_to_string(&request).is_ok_and(|t| t.contains(r#""state": "done""#))
    });
    state("done");
    child.wait_with_output().unwrap();
    for sent in [json!({"unsure": false}), json!({"machine": ""})] {
        b.put("jobs.json", |v| {
            v["jobs"][0]["state"] = json!("sent");
            for (k, to) in sent.as_object().unwrap() {
                v["jobs"][0]["sent"][k] = to.clone();
            }
        });
        b.run("skein-job", &on, "");
    }

    let asked = b.asked();
    let sampled = sampled();
    // A line for each kind there is, so a kind with none is asked for too.
    let unknown: Vec<&String> = asked
        .difference(&sampled)
        .filter(|f| !f.starts_with("resources.json cleared."))
        // `skein-mcp` asks what it answers with whether it is an error, a file handed on whole too.
        .filter(|f| !f.ends_with(" error"))
        .collect();
    assert!(
        unknown.is_empty(),
        "the plugin's tools ask for fields the sample does not have: {unknown:#?}"
    );
    if std::env::var_os("SKEIN_BOX_FILES_BIN").is_some() {
        return;
    }
    let elsewhere: BTreeSet<String> = READ_ELSEWHERE.iter().map(|(f, _)| f.to_string()).collect();
    let gone: Vec<&String> = elsewhere.difference(&sampled).collect();
    assert!(
        gone.is_empty(),
        "named here and not in the sample: {gone:#?}"
    );
    let unread: Vec<&String> = sampled
        .iter()
        .filter(|f| !f.starts_with("mod.json") && !asked.contains(*f) && !elsewhere.contains(*f))
        .collect();
    assert!(
        unread.is_empty(),
        "the plugin's tools no longer ask for these, and nothing here says who does: {unread:#?}"
    );
    let named: Vec<&String> = elsewhere.intersection(&asked).collect();
    assert!(
        named.is_empty(),
        "a tool asks for these after all: {named:#?}"
    );
}

/// **The status line and the mailbox, which ask with `jq`, change what they say with each field they
/// read.** What would make it fail: either asking for a name skein does not write, which `jq` gives
/// as nothing.
#[cfg(target_os = "linux")]
#[test]
fn the_shell_scripts_read_the_samples_names() {
    if !have("jq") {
        return skip("the status line and the mailbox read these files with jq");
    }
    let b = Boxed::new("skein-box-files-shell");
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let shell = |script: PathBuf| {
        let mut c = box_shell(b.dir.path());
        c.arg(script)
            .env("SKEIN_STATE", b.at("state"))
            .env("SKEIN_BOX", "web-main");
        c
    };
    let status = || said(shell(src.join("store/statusline-command.sh")), "{}");
    let whole = status();
    for (of, f) in [
        ("disk", "mb"),
        ("disk", "limit_mb"),
        ("memory", "anon"),
        ("memory", "high"),
        ("cpu", "cores"),
    ] {
        b.put("resources.json", |v| {
            v[of].as_object_mut().unwrap().remove(f);
        });
        assert_ne!(
            status(),
            whole,
            "resources.json {of}.{f}: the status line says the same without it"
        );
    }

    // The mailbox refuses a box that is not one of the repo's, and lets all through when it cannot
    // read which those are.
    let bin = b.at("store/skein/bin");
    std::fs::create_dir_all(&bin).unwrap();
    for script in ["store/mailbox.sh", "probe/box-self.sh"] {
        let from = src.join(script);
        std::fs::copy(&from, bin.join(from.file_name().unwrap())).unwrap();
    }
    let sends = |to: &str, change: &dyn Fn(&mut Value)| {
        b.put("repo.json", change);
        let mut c = shell(bin.join("mailbox.sh"));
        c.args(["send", "--to", to, "--kind", "note", "--body", "hello"]);
        let said = said(c, "");
        assert!(said.contains("sent"), "neither sent nor refused: {said}");
        !said.contains("nothing was sent")
    };
    let up = |v: &mut Value| v["boxes"][0]["destroyed"] = json!(false);
    assert!(
        sends("web-main", &up),
        "repo.json boxes[].name: the mailbox does not know the box by it"
    );
    assert!(
        !sends("web-other", &up),
        "repo.json boxes: the mailbox does not read which boxes there are"
    );
    assert!(
        sends("web-other", &|_| ()),
        "repo.json boxes[].destroyed: the mailbox takes a destroyed box for one of the repo's"
    );
}

//! `skein send-repo` and `skein receive-repo` between two skein homes: one repo packed with its
//! boxes, rules and memories on one, imported archived into the other (`docs/designs/move-a-repo.md`
//! §3 and §5). The real binary and real git; every path is pinned to the fixture.
//!
//! Two machines share one fleet root path (the design requires it), so the fixture plays the second
//! machine by moving the first one's fleet directory aside and handing the import an empty one at
//! the same path. Each test names the change that fails it.

mod common;

use common::{have, roomy_disk, skip, Scratch};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// In every file of the second repo, so a byte of it in the bundle is found.
const OTHER: &str = "SECOND-REPO-MUST-NOT-TRAVEL";
/// In every credential, which never travels.
const SECRET: &str = "TOKEN-MUST-NOT-TRAVEL";

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

struct Fixture {
    _scratch: Scratch,
    base: PathBuf,
    /// The machine the repo leaves.
    from: PathBuf,
    /// The machine it arrives on.
    to: PathBuf,
    /// The one fleet root path both machines use.
    fleet: PathBuf,
}

impl Fixture {
    fn bundle(&self) -> PathBuf {
        self.base.join("out/web.bundle")
    }

    fn skein_at(&self, home: &Path, fleet: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_skein"))
            .args(args)
            .current_dir(&self.base)
            .env("SKEIN_HOME", home)
            .env("SKEIN_FLEET_ROOT", fleet)
            .env(roomy_disk().0, roomy_disk().1)
            // Archiving gives back each box's tokens, which asks a warden: none listens here.
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap()
    }

    fn send(&self) -> String {
        let out = self.skein_at(
            &self.from,
            &self.fleet,
            &["send-repo", "web", self.bundle().to_str().unwrap()],
        );
        assert!(out.status.success(), "send-repo failed: {out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// The first machine's fleet moves aside, and the second machine's, empty, takes its path.
    fn become_the_other_machine(&self) {
        fs::rename(&self.fleet, self.base.join("fleet-left-behind")).unwrap();
        fs::create_dir_all(&self.fleet).unwrap();
    }

    fn receive_from(&self, file: &Path) -> Output {
        self.skein_at(
            &self.to,
            &self.fleet,
            &["receive-repo", file.to_str().unwrap()],
        )
    }

    fn receive(&self) -> String {
        let out = self.receive_from(&self.bundle());
        assert!(out.status.success(), "receive-repo failed: {out:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// A command on the machine the repo left, once the other machine has taken the fleet path.
    fn at_source(&self, args: &[&str]) -> Output {
        self.skein_at(&self.from, &self.base.join("fleet-left-behind"), args)
    }

    fn at_target(&self, args: &[&str]) -> Output {
        self.skein_at(&self.to, &self.fleet, args)
    }

    fn rows(&self, home: &Path) -> Vec<serde_json::Value> {
        serde_json::from_str(&fs::read_to_string(home.join("repos.json")).unwrap()).unwrap()
    }
}

fn repo_row(home: &Path, id: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "source": format!("https://example.invalid/{id}.git"),
        "store": home.join("repos").join(id).join("store/data").to_string_lossy(),
    })
}

/// Repo `web` with one box, and repo `web-api` with one box whose key starts with `web-`: the
/// prefix a careless filter would take for `web`'s. Everything of `web-api` holds [`OTHER`].
fn fixture(tag: &str) -> Option<Fixture> {
    if !have("git") {
        skip("a box's checkout is a real git repository");
        return None;
    }
    let scratch = Scratch::temp(&format!("skein-move-repo-{tag}"));
    let base = scratch.path().to_path_buf();
    let from = base.join("from");
    let to = base.join("to");
    let fleet = base.join("fleet");
    for dir in [&from, &to, &fleet, &base.join("out")] {
        fs::create_dir_all(dir).unwrap();
    }
    for home in [&from, &to] {
        write(&home.join("VERSION"), "1\n");
    }
    write(&to.join("repos.json"), "[]\n");
    let rows = vec![repo_row(&from, "web"), repo_row(&from, "web-api")];
    write(
        &from.join("repos.json"),
        &serde_json::to_string_pretty(&rows).unwrap(),
    );

    // web: its directory, its rules and memory history, one box with real work.
    write(
        &from.join("repos/web/store/data/notes.md"),
        "shared folder\n",
    );
    write(&from.join("repos/web/store/memory/fact.md"), "remembered\n");
    write(
        &from.join("repos/web/store/cache/cargo/registry/blob"),
        "rebuilds\n",
    );
    write(&from.join("rules/web.jsonl"), "{\"rule\":\"web-wide\"}\n");
    write(
        &from.join("memory-history/web/HEAD"),
        "ref: refs/heads/main\n",
    );
    let tree = fleet.join("web-one/tree");
    fs::create_dir_all(&tree).unwrap();
    git_in(&tree, &["init", "-q", "-b", "main"]);
    write(&tree.join("src.txt"), "first\n");
    git_in(&tree, &["add", "src.txt"]);
    git_in(&tree, &["commit", "-qm", "first"]);
    git_in(
        &tree,
        &["worktree", "add", "-q", ".worktrees/lane", "-b", "lane"],
    );
    write(&tree.join(".worktrees/lane/unpushed.txt"), "lane work\n");
    // The repo's mirror, a real one, which the box cloned from: `local` names it by the path it has
    // under this home, as `fleet::checkout::clone_script` writes it.
    let mirror = from.join("repos/web/mirror");
    fs::create_dir_all(&mirror).unwrap();
    git_in(&mirror, &["init", "-q", "--bare", "-b", "main"]);
    git_in(&tree, &["push", "-q", mirror.to_str().unwrap(), "main"]);
    git_in(&tree, &["remote", "add", "local", mirror.to_str().unwrap()]);
    write(&tree.join("src.txt"), "uncommitted\n");
    write(&fleet.join("web-one/home/.cache/pip/blob"), "rebuilds\n");
    write(&fleet.join("web-one").join("home/.git-credentials"), SECRET);
    write(
        &fleet.join("web-one/home/.claude/.credentials.json"),
        SECRET,
    );
    write(&from.join("declared/web-one/repo"), "web");
    write(
        &from.join("boxes/web-one/claude-projects/-t/session.jsonl"),
        "{\"role\":\"user\"}\n",
    );
    write(
        &from.join("boxes/web-one/rules.jsonl"),
        "{\"rule\":\"own\"}\n",
    );
    write(&from.join("boxes/web-one/repo-id"), "web");
    write(&from.join("boxes/web-one/git-tokens/acct"), SECRET);
    write(&from.join("places/web-one.json"), "{}\n");
    write(
        &from.join("launch/web-one.json"),
        "{\"branch\":\"main\",\"agent\":\"claude\"}",
    );
    let reports = fleet.join(".skein/reports/web-one");
    write(&reports.join("journal.md"), "did the parser\n");
    write(&reports.join("session.json"), "{\"kind\":\"stop\"}\n");
    write(&reports.join("turn.json"), "{\"status\":\"working\"}\n");

    // web-api: the same shapes, each holding the marker.
    for rel in [
        "repos/web-api/store/data/notes.md",
        "repos/web-api/mirror/HEAD",
        "rules/web-api.jsonl",
        "memory-history/web-api/HEAD",
        "boxes/web-api-two/claude-projects/-t/session.jsonl",
        "boxes/web-api-two/rules.jsonl",
        "places/web-api-two.json",
    ] {
        write(&from.join(rel), OTHER);
    }
    write(&from.join("declared/web-api-two/repo"), "web-api");
    write(&fleet.join("web-api-two/tree/file.txt"), OTHER);
    write(
        &fleet.join(".skein/reports/web-api-two/session.json"),
        OTHER,
    );
    Some(Fixture {
        _scratch: scratch,
        base,
        from,
        to,
        fleet,
    })
}

/// **Nothing of a second repo reaches the bundle or the machine it arrives on**, not even its name.
///
/// What fails it: the box list taken by name prefix rather than by each box's recorded repo
/// (`web-api-two` starts with `web-`), or a unit that takes all of `rules/`, `memory-history/`,
/// `boxes/` or `declared/` instead of `web`'s own entries.
#[test]
fn a_second_repos_files_never_appear_in_the_bundle() {
    let Some(fx) = fixture("other") else { return };
    fx.send();
    let raw = fs::read(fx.bundle()).unwrap();
    assert!(
        !contains(&raw, OTHER.as_bytes()),
        "a file of web-api is in the bundle"
    );
    assert!(
        !contains(&raw, b"web-api"),
        "web-api is named in the bundle"
    );
    assert!(
        contains(&raw, b"lane work"),
        "the bundle does not hold web's own work"
    );

    fx.become_the_other_machine();
    fx.receive();
    assert!(!fx.fleet.join("web-api-two").exists());
    for rel in [
        "repos/web-api",
        "rules/web-api.jsonl",
        "memory-history/web-api",
    ] {
        assert!(!fx.to.join(rel).exists(), "{rel} arrived");
    }
    let ids: Vec<String> = fx
        .rows(&fx.to)
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, ["web"]);
}

/// **The repo arrives whole: its boxes' work, conversations and rules, its store, rules and memory
/// history, and its row last, archived, with the store rewritten for the home it lands in.**
///
/// What fails it: a unit missing (box state, declared files, the repo's rules or history); the row
/// written without `archived`; the store path left pointing at the home it left; the move record
/// carried over; what the box reports about itself left behind (drop `box_reports` from
/// `plan_repo_units`: its next turn counts its transcript's tokens again); or a credential, a
/// placement record, a download cache or a turn that is not running here travelling.
#[test]
fn a_repo_moves_with_its_boxes_rules_and_memories_and_arrives_archived() {
    let Some(fx) = fixture("whole") else { return };
    let said = fx.send();
    assert!(said.contains("web-one"), "{said}");
    assert!(
        said.contains("fleet/.skein/reports/web-one (turn.json)"),
        "what stays of its reports is not said: {said}"
    );
    let source = fx.rows(&fx.from);
    let web = source.iter().find(|r| r["id"] == "web").unwrap();
    assert_eq!(
        web["archived"], true,
        "the source was not archived for the move"
    );
    assert!(
        web["moving"]["to"]["file"]
            .as_str()
            .is_some_and(|f| f.ends_with("web.bundle")),
        "the move is not recorded beside the flag: {web}"
    );
    let other = source.iter().find(|r| r["id"] == "web-api").unwrap();
    assert!(other.get("archived").is_none() && other.get("moving").is_none());
    let raw = fs::read(fx.bundle()).unwrap();
    assert!(
        !contains(&raw, SECRET.as_bytes()),
        "a credential is in the bundle"
    );

    fx.become_the_other_machine();
    fx.receive();
    let tree = fx.fleet.join("web-one/tree");
    assert_eq!(
        fs::read_to_string(tree.join("src.txt")).unwrap(),
        "uncommitted\n"
    );
    assert_eq!(
        fs::read_to_string(tree.join(".worktrees/lane/unpushed.txt")).unwrap(),
        "lane work\n"
    );
    assert!(git_in(&tree, &["log", "--oneline"]).contains("first"));
    assert!(git_in(&tree, &["worktree", "list"]).contains("lane"));
    for (rel, body) in [
        ("repos/web/store/data/notes.md", "shared folder\n"),
        ("repos/web/store/memory/fact.md", "remembered\n"),
        ("rules/web.jsonl", "{\"rule\":\"web-wide\"}\n"),
        ("memory-history/web/HEAD", "ref: refs/heads/main\n"),
        (
            "boxes/web-one/claude-projects/-t/session.jsonl",
            "{\"role\":\"user\"}\n",
        ),
        ("boxes/web-one/rules.jsonl", "{\"rule\":\"own\"}\n"),
        ("declared/web-one/repo", "web"),
    ] {
        assert_eq!(
            fs::read_to_string(fx.to.join(rel)).ok().as_deref(),
            Some(body),
            "{rel} did not arrive"
        );
    }
    let reports = fx.fleet.join(".skein/reports/web-one");
    for (file, was) in [
        ("journal.md", "did the parser\n"),
        ("session.json", "{\"kind\":\"stop\"}\n"),
    ] {
        assert_eq!(
            fs::read_to_string(reports.join(file)).ok().as_deref(),
            Some(was),
            "the box's {file} did not arrive"
        );
    }
    for gone in [
        reports.join("turn.json"),
        fx.to.join("places/web-one.json"),
        fx.to.join("repos/web/store/cache"),
        fx.to.join("boxes/web-one/git-tokens"),
        fx.fleet.join("web-one/home/.cache/pip"),
        fx.fleet.join("web-one").join("home/.git-credentials"),
        fx.fleet.join("web-one/home/.claude/.credentials.json"),
    ] {
        assert!(!gone.exists(), "{} travelled", gone.display());
    }
    let rows = fx.rows(&fx.to);
    let row = &rows[0];
    assert_eq!(row["archived"], true, "the row arrived unarchived: {row}");
    assert!(
        row.get("moving").is_none(),
        "the source's move record arrived: {row}"
    );
    let store = row["store"].as_str().unwrap();
    let to = fx.to.canonicalize().unwrap();
    assert!(
        store.starts_with(&*to.to_string_lossy()) && store.ends_with("repos/web/store/data"),
        "the store was not rewritten for this home: {store}"
    );
    assert!(!fx.to.join(".skein-import/web/stage").exists());
    assert!(!fx.fleet.join(".skein-import/web").exists());
}

/// **A repo this machine already has is refused, and so is a box key it already has, with
/// nothing written.**
///
/// What fails it: the registered-id check gone (the import merges into the other copy), the
/// box-key check gone (the import lands over a box of the same key, or over the reports of one), or
/// either check made after a unit is placed.
#[test]
fn a_taken_repo_id_or_box_key_is_refused_before_anything_lands() {
    let Some(fx) = fixture("taken") else { return };
    fx.send();
    fx.become_the_other_machine();

    write(
        &fx.to.join("repos.json"),
        &serde_json::to_string(&[repo_row(&fx.to, "web")]).unwrap(),
    );
    let out = fx.receive_from(&fx.bundle());
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("already a repo on this machine") && said.contains("Remove it here first"),
        "{said}"
    );
    assert!(
        !fx.fleet.join("web-one").exists(),
        "a refused import placed a box"
    );
    assert!(!fx.to.join("repos/web").exists());

    write(&fx.to.join("repos.json"), "[]\n");
    write(&fx.fleet.join("web-one/tree/mine.txt"), "this machine's\n");
    let out = fx.receive_from(&fx.bundle());
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("already has files of web") && said.contains("web-one"),
        "{said}"
    );
    assert!(
        !fx.to.join("repos/web").exists(),
        "a refused import placed the repo"
    );
    assert_eq!(fx.rows(&fx.to).len(), 0);

    fs::remove_dir_all(fx.fleet.join("web-one")).unwrap();
    write(&fx.fleet.join(".skein/reports/web-one/session.json"), "{}");
    let out = fx.receive_from(&fx.bundle());
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("already has files of web") && said.contains(".skein/reports/web-one"),
        "{said}"
    );
    assert!(!fx.fleet.join("web-one").exists());
    fs::remove_dir_all(fx.fleet.join(".skein/reports/web-one")).unwrap();

    // What a repo removed here left, which is another's: said whose (SKEIN-2137).
    let mirror = fx.to.join("repos/web/mirror");
    fs::create_dir_all(&mirror).unwrap();
    git_in(&mirror, &["init", "-q", "--bare"]);
    let other = "https://git.example.test/other/web.git";
    git_in(&mirror, &["remote", "add", "origin", other]);
    let out = fx.receive_from(&fx.bundle());
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains(&format!("They are of {other}")) && said.contains("Remove those files here"),
        "{said}"
    );
    assert_eq!(fx.rows(&fx.to).len(), 0);
}

/// Every path under `dir`, relative to it, sorted: what a refusal must leave as it found it. Not
/// `written-at`, which any skein command writes on a home that lacks one, as it opens the volume.
fn every_path(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        for entry in fs::read_dir(&at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                todo.push(path.clone());
            }
            found.push(path.strip_prefix(dir).unwrap().to_path_buf());
        }
    }
    found.retain(|p| p != Path::new("written-at"));
    found.sort();
    found
}

/// **An import onto a machine set to hold no repos is refused with the switch's sentence and
/// leaves nothing behind** (SKEIN-1758).
///
/// What fails it: `receive_repo` not asking `config::holds_refusal` before it stages (the units
/// land, and only the row is refused), or asking it nowhere (the repo is imported).
#[test]
fn an_import_onto_a_machine_set_to_hold_no_repos_is_refused() {
    let Some(fx) = fixture("holds") else { return };
    fx.send();
    fx.become_the_other_machine();
    write(&fx.to.join("config.json"), r#"{"holds_repos":false}"#);
    let (home_before, fleet_before) = (every_path(&fx.to), every_path(&fx.fleet));

    let out = fx.receive_from(&fx.bundle());
    assert!(!out.status.success(), "imported with Holds off: {out:?}");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("is set to hold no repos; turn on Holds repos and boxes in its Fleet page"),
        "{said}"
    );
    assert_eq!(
        every_path(&fx.to),
        home_before,
        "the refusal left files in the home"
    );
    assert_eq!(
        every_path(&fx.fleet),
        fleet_before,
        "the refusal left files in the fleet"
    );
    assert_eq!(fx.rows(&fx.to).len(), 0);
}

/// **A machine whose boxes run under another fleet root is refused**: a box's checkout must land
/// at the path it had. What fails it: the comparison removed, or made on the unresolved strings.
#[test]
fn a_different_fleet_root_is_refused() {
    let Some(fx) = fixture("root") else { return };
    fx.send();
    let elsewhere = fx.base.join("other-fleet");
    fs::create_dir_all(&elsewhere).unwrap();
    let out = fx.skein_at(
        &fx.to,
        &elsewhere,
        &["receive-repo", fx.bundle().to_str().unwrap()],
    );
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("same fleet root"), "{said}");
    assert!(fs::read_dir(&elsewhere).unwrap().next().is_none());
    assert!(!fx.to.join("repos/web").exists());
}

/// A frame with its digest, as the bundle writes one.
fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut head = vec![kind];
    head.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    let mut child = Command::new("sha256sum")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(&head).unwrap();
        stdin.write_all(payload).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let hex = text.split_whitespace().next().unwrap();
    let digest: Vec<u8> = (0..32)
        .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap())
        .collect();
    [head, payload.to_vec(), digest].concat()
}

/// The bundle with its manifest changed by `edit`, re-sealed with a correct digest.
fn with_manifest(raw: &[u8], edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    assert_eq!(raw[12], b'M');
    let length = u64::from_be_bytes(raw[13..21].try_into().unwrap()) as usize;
    let mut manifest: serde_json::Value = serde_json::from_slice(&raw[21..21 + length]).unwrap();
    edit(&mut manifest);
    let rest = &raw[21 + length + 32..];
    [
        raw[..12].to_vec(),
        frame(b'M', &serde_json::to_vec(&manifest).unwrap()),
        rest.to_vec(),
    ]
    .concat()
}

/// **A bundle from another format or volume schema is refused with "update the older machine
/// first"; a whole skein's bundle is refused by the import, and a repo's by the whole restore.**
///
/// What fails it: the manifest's format or schema not compared, or either command reading the
/// other's kind of file.
#[test]
fn another_format_and_the_other_kind_of_bundle_are_refused() {
    let Some(fx) = fixture("format") else { return };
    fx.send();
    fx.become_the_other_machine();
    let raw = fs::read(fx.bundle()).unwrap();
    for (field, value) in [("format", 2), ("volume_schema", 2)] {
        let file = fx.base.join(format!("out/{field}.bundle"));
        fs::write(&file, with_manifest(&raw, |m| m[field] = value.into())).unwrap();
        let out = fx.receive_from(&file);
        assert!(!out.status.success(), "{field} {value} was imported");
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(said.contains("Update the older machine first"), "{said}");
        assert!(!fx.to.join("repos/web").exists());
    }
    let whole = fx.base.join("out/whole.bundle");
    fs::write(
        &whole,
        with_manifest(&raw, |m| {
            m.as_object_mut().unwrap().remove("repo");
        }),
    )
    .unwrap();
    let out = fx.receive_from(&whole);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && said.contains("holds a whole skein"),
        "{said}"
    );

    let into = fx.base.join("restored");
    let out = fx.skein_at(
        &fx.to,
        &fx.fleet,
        &[
            "migrate",
            "receive",
            fx.bundle().to_str().unwrap(),
            "--into",
            into.to_str().unwrap(),
        ],
    );
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && said.contains("holds one repo"),
        "{said}"
    );
    assert!(!into.exists(), "the whole restore wrote into its target");
}

/// **A bundle that says something of its repo or of a box that this skein does not know is refused,
/// naming it**, with nothing imported (SKEIN-2103); one whose unknown field says nothing is taken.
///
/// What fails it: the manifest read into the types with no look at what they left out, or the look
/// not reaching the repo's row or a box's note.
#[test]
fn a_bundle_saying_what_this_skein_does_not_know_is_refused() {
    let Some(fx) = fixture("unknown") else { return };
    fx.send();
    fx.become_the_other_machine();
    let raw = fs::read(fx.bundle()).unwrap();
    let file = fx.base.join("out/newer.bundle");
    for (at, named) in [
        ("/repo", "says later of its repo"),
        ("/repo/row", "says row.later of its repo"),
        ("/repo/told/web-one", "says told.web-one.later of its repo"),
    ] {
        let edit = |m: &mut serde_json::Value| {
            m.pointer_mut(at).unwrap()["later"] = "kept".into();
        };
        fs::write(&file, with_manifest(&raw, edit)).unwrap();
        let out = fx.receive_from(&file);
        assert!(!out.status.success(), "{at}: it was imported");
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(
            said.contains(named) && said.contains("Update the older of the two machines"),
            "{at}: {said}"
        );
        assert!(!fx.to.join("repos/web").exists(), "{at}");
    }
    let edit = |m: &mut serde_json::Value| m["repo"]["row"]["later"] = false.into();
    fs::write(&file, with_manifest(&raw, edit)).unwrap();
    let out = fx.receive_from(&file);
    assert!(out.status.success(), "{out:?}");
}

/// **A cut file places its whole units and no row; the complete file then finishes the import
/// from the receipt.**
///
/// What fails it: the row written before the last unit (a half-imported repo is registered), or
/// the receipt not read on a rerun (the second run refuses its own files as taken).
#[test]
fn a_cut_file_registers_nothing_and_the_whole_file_finishes_it() {
    let Some(fx) = fixture("cut") else { return };
    fx.send();
    fx.become_the_other_machine();
    let raw = fs::read(fx.bundle()).unwrap();
    let cut = fx.base.join("out/cut.bundle");
    fs::write(&cut, &raw[..raw.len() * 3 / 4]).unwrap();
    let out = fx.receive_from(&cut);
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("is incomplete") && said.contains("not registered"),
        "{said}"
    );
    assert!(
        fx.to.join("repos/web").exists(),
        "no whole unit was placed from the cut file"
    );
    assert_eq!(
        fx.rows(&fx.to).len(),
        0,
        "a half-imported repo was registered"
    );

    let said = fx.receive();
    assert!(said.contains("already in place"), "{said}");
    assert_eq!(fx.rows(&fx.to).len(), 1);
    assert!(fx.fleet.join("web-one/tree/src.txt").exists());
    let again = fx.receive_from(&fx.bundle());
    assert!(!again.status.success());
    assert!(String::from_utf8_lossy(&again.stderr).contains("already imported"));
}

/// **An import refused for a unit that fails its hash leaves this machine able to take the repo
/// from a new pack** (SKEIN-1833).
///
/// The damaged copy is another pack of the same repo (another `created`), so its receipt is not
/// the good file's, and the box's checkout comes last: the units before it are in place when it is
/// refused. What fails it: the refusal returning before the import takes back its receipt and the
/// units it placed, so the next import is refused as part of an earlier one.
#[test]
fn an_import_refused_for_a_bad_unit_leaves_room_for_the_next() {
    let Some(fx) = fixture("badunit") else { return };
    fx.send();
    fx.become_the_other_machine();
    let raw = fs::read(fx.bundle()).unwrap();
    let mut damaged = with_manifest(&raw, |m| m["created"] = "another pack".into());
    let at = damaged
        .windows(b"lane work".len())
        .position(|w| w == b"lane work")
        .unwrap();
    damaged[at] ^= 0x20;
    let file = fx.base.join("out/damaged.bundle");
    fs::write(&file, damaged).unwrap();

    let out = fx.receive_from(&file);
    assert!(
        !out.status.success() && said(&out).contains("refused:"),
        "the damaged unit was imported: {}",
        said(&out)
    );
    let out = fx.receive_from(&fx.bundle());
    assert!(
        out.status.success(),
        "the good pack was refused after a bad one: {}",
        said(&out)
    );
}

/// **One import of a repo runs at a time**: a second is refused, with nothing touched, while the
/// first holds the repo's import lock, and the repo is imported once it is free.
///
/// What fails it: `receive` not taking the lock. The import then runs, over the first one's receipt
/// and stage.
#[test]
fn an_import_is_refused_while_another_of_the_repo_runs() {
    let Some(fx) = fixture("two-imports") else {
        return;
    };
    fx.send();
    fx.become_the_other_machine();
    let lock = skein::state::locks::repo_import(&fx.to, "web");
    let first = skein::state::locks::take(&lock).unwrap();
    let out = fx.receive_from(&fx.bundle());
    assert!(!out.status.success(), "it ran: {}", said(&out));
    let why = said(&out);
    assert!(why.contains("web is being imported here already"), "{why}");
    assert!(!fx.to.join("repos/web").exists() && !fx.to.join(".skein-import").exists());
    drop(first);
    fx.receive();
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The code on the line of `text` that starts with `command`.
/// The code on the line under `heading`: the import's report puts the code to carry back on a line
/// of its own, under the sentence that says where it is typed (SKEIN-1939).
fn code_under(text: &str, heading: &str) -> String {
    let mut lines = text.lines();
    lines
        .by_ref()
        .find(|line| line.contains(heading))
        .unwrap_or_else(|| panic!("no `{heading}` in: {text}"));
    lines
        .next()
        .unwrap_or_else(|| panic!("nothing under `{heading}` in: {text}"))
        .trim()
        .to_string()
}

fn code_after(text: &str, command: &str) -> String {
    text.lines()
        .find_map(|line| line.trim().strip_prefix(command))
        .unwrap_or_else(|| panic!("no `{command}` in: {text}"))
        .trim()
        .to_string()
}

/// **The target checks the copy (its mirror's objects, branch heads) before it registers it, and the repo
/// starts there only after the machine it left has recorded the arrival, which that machine then
/// will not unarchive** (`docs/designs/move-a-repo.md` §6, "Never running on both").
///
/// What fails it: the import not running the check or not saying it; the row landing with no
/// arrival waiting (the target unarchives by hand, before the source knows); the source taking a
/// wrong code, or unarchiving after the arrival (the repo runs on both); the target starting on
/// the code it showed rather than the source's answer.
#[test]
fn the_target_checks_the_copy_and_starts_only_once_the_source_has_recorded_it() {
    let Some(fx) = fixture("check") else { return };
    fx.send();
    let packed = fx.rows(&fx.from);
    let bundle = packed[0]["moving"]["bundle"].as_str().unwrap_or_default();
    assert_eq!(
        bundle.len(),
        64,
        "the bundle's id is not beside the move: {packed:?}"
    );
    fx.become_the_other_machine();
    let report = fx.receive();
    assert!(
        report.contains("git read every object of its mirror and found nothing wrong")
            && report.contains("the 2 branch head(s) of its boxes are as they were packed"),
        "{report}"
    );
    let code = code_under(&report, "into Record the arrival, on web's page:");
    assert_eq!(code, bundle[..16]);
    let row = &fx.rows(&fx.to)[0];
    assert_eq!(row["archived"], true);
    assert_eq!(row["arrival"]["bundle"], bundle, "{row}");

    let by_hand = fx.at_target(&["unarchive", "web"]);
    assert!(
        !by_hand.status.success(),
        "unarchived before the source knew"
    );
    assert!(
        said(&by_hand).contains("has not recorded that yet"),
        "{}",
        said(&by_hand)
    );
    let early = fx.at_target(&["unarchive", "web", "--arrived", &code]);
    assert!(!early.status.success(), "started on its own code");
    assert_eq!(fx.rows(&fx.to)[0]["archived"], true);

    let wrong = fx.at_source(&["repo-arrived", "web", "0000000000000000"]);
    assert!(!wrong.status.success(), "a wrong code recorded the arrival");
    assert!(fx.rows(&fx.from)[0]["moving"].get("arrived").is_none());
    let recorded = fx.at_source(&["repo-arrived", "web", &code]);
    assert!(recorded.status.success(), "{}", said(&recorded));
    let answer = code_after(&said(&recorded), "skein unarchive web --arrived ");
    assert_eq!(fx.rows(&fx.from)[0]["moving"]["arrived"], true);
    let behind = fx.at_source(&["unarchive", "web"]);
    assert!(
        !behind.status.success(),
        "the copy left behind was unarchived"
    );
    assert!(said(&behind).contains("was moved to"), "{}", said(&behind));
    assert_eq!(fx.rows(&fx.from)[0]["archived"], true);

    let started = fx.at_target(&["unarchive", "web", "--arrived", &answer]);
    assert!(started.status.success(), "{}", said(&started));
    let row = &fx.rows(&fx.to)[0];
    assert!(
        row.get("archived").is_none() && row.get("arrival").is_none(),
        "{row}"
    );
}

/// **A copy whose branch heads are not what was packed, or whose mirror git finds damaged,
/// is not registered.**
///
/// What fails it: the heads not compared (a manifest that says otherwise is imported), or the
/// mirror not checked (a damaged mirror is registered and every box cloned from it fails).
#[test]
fn a_copy_that_does_not_check_out_is_not_registered() {
    let Some(fx) = fixture("heads") else { return };
    fx.send();
    fx.become_the_other_machine();
    let raw = fs::read(fx.bundle()).unwrap();
    let file = fx.base.join("out/heads.bundle");
    fs::write(
        &file,
        with_manifest(&raw, |m| {
            m["repo"]["heads"]["web-one"]["refs/heads/lane"] = "f".repeat(40).into();
        }),
    )
    .unwrap();
    let out = fx.receive_from(&file);
    assert!(
        !out.status.success(),
        "a copy with another head was imported"
    );
    assert!(
        said(&out).contains("did not check out here")
            && said(&out).contains("web-one's branch lane"),
        "{}",
        said(&out)
    );
    assert_eq!(fx.rows(&fx.to).len(), 0);

    let Some(fx) = fixture("fsck") else { return };
    let objects = fx.from.join("repos/web/mirror/objects");
    let loose = fs::read_dir(&objects)
        .unwrap()
        .flatten()
        .find(|d| d.file_name().len() == 2)
        .unwrap()
        .path();
    let object = fs::read_dir(&loose)
        .unwrap()
        .flatten()
        .next()
        .unwrap()
        .path();
    let mut perms = fs::metadata(&object).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(&object, perms).unwrap();
    fs::write(&object, b"not a git object").unwrap();
    fx.send();
    fx.become_the_other_machine();
    let out = fx.receive_from(&fx.bundle());
    assert!(!out.status.success(), "a damaged mirror was imported");
    assert!(
        said(&out).contains("git found its mirror damaged"),
        "{}",
        said(&out)
    );
    assert_eq!(fx.rows(&fx.to).len(), 0);
}

/// **An import's store is the one skein makes for that repo, and its address is not a path**: any
/// other is refused with nothing imported.
///
/// What fails it: the row taken as it was sent.
#[test]
fn an_import_with_another_store_or_a_path_for_its_address_is_refused() {
    let Some(fx) = fixture("row") else { return };
    fx.send();
    fx.become_the_other_machine();
    let raw = fs::read(fx.bundle()).unwrap();
    let file = fx.base.join("out/row.bundle");
    let there = |path: &str| fx.from.join(path).to_string_lossy().into_owned();
    for (field, value) in [
        (
            "store",
            fx.to.join("repos/other/store/data").display().to_string(),
        ),
        ("store", there("repos/web-two/store/data")),
        ("store", there("repos/web/mirror")),
        ("store", there("repos/web/store/..")),
        ("store", String::new()),
        ("source", there("repos/other/mirror")),
        ("source", "/srv/other.git".into()),
        ("source", "file:///srv/other".into()),
    ] {
        let edit = |m: &mut serde_json::Value| m["repo"]["row"][field] = value.clone().into();
        fs::write(&file, with_manifest(&raw, edit)).unwrap();
        let out = fx.receive_from(&file);
        assert!(!out.status.success(), "{field} {value}: it was imported");
        assert!(
            said(&out).contains("Nothing was imported"),
            "{field} {value}: {}",
            said(&out)
        );
        assert!(!fx.to.join("repos/web").exists(), "{field} {value}");
    }
}

/// **The mirror a repo arrives with is made the one skein makes for it**: its git config is written
/// here, with the repo's address for its origin, and nothing else beside its objects and refs is
/// kept; how it writes its objects is. One with a link in it is refused.
///
/// What fails it: the mirror used as it came; the config written with no word of how the objects are
/// written (the check then reads none of them).
#[test]
fn an_arrived_mirror_is_the_one_skein_makes() {
    for format in ["sha1", "sha256"] {
        let Some(fx) = fixture(&format!("mirror-{format}")) else {
            return;
        };
        let mirror = fx.from.join("repos/web/mirror");
        if format == "sha256" {
            fs::remove_dir_all(&mirror).unwrap();
            fs::create_dir_all(&mirror).unwrap();
            let init = [
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                "--object-format=sha256",
            ];
            git_in(&mirror, &init);
            let tree = git_in(&mirror, &["write-tree"]);
            let commit = git_in(&mirror, &["commit-tree", "-m", "first", tree.trim()]);
            git_in(&mirror, &["update-ref", "refs/heads/main", commit.trim()]);
        }
        let main = git_in(&mirror, &["rev-parse", "main"]);
        git_in(&mirror, &["config", "skein.came", "along"]);
        git_in(&mirror, &["config", "remote.origin.url", "/srv/other"]);
        write(&mirror.join("hooks/came"), "along\n");
        write(&mirror.join("objects/info/alternates"), "");
        fx.send();
        fx.become_the_other_machine();
        fx.receive();

        let mirror = fx.to.join("repos/web/mirror");
        let config = git_in(&mirror, &["config", "--local", "--list"]);
        let mut want = vec![
            "core.bare=true",
            "core.filemode=true",
            "remote.origin.fetch=+refs/*:refs/*",
            "remote.origin.mirror=true",
            "remote.origin.url=https://example.invalid/web.git",
        ];
        match format {
            "sha1" => want.push("core.repositoryformatversion=0"),
            _ => want.extend([
                "core.repositoryformatversion=1",
                "extensions.objectformat=sha256",
            ]),
        }
        want.sort();
        let mut got: Vec<&str> = config.lines().collect();
        got.sort();
        assert_eq!(got, want);
        for gone in ["hooks", "objects/info/alternates"] {
            assert!(!mirror.join(gone).exists(), "{format}: {gone} arrived");
        }
        assert_eq!(git_in(&mirror, &["rev-parse", "main"]), main);
    }

    for (tag, at) in [("link", "mirror"), ("link-inside", "mirror/refs/tags")] {
        let Some(fx) = fixture(tag) else { return };
        let at = fx.from.join("repos/web").join(at);
        let aside = fx.from.join("repos/web/aside");
        fs::rename(&at, &aside).unwrap();
        std::os::unix::fs::symlink(&aside, &at).unwrap();
        fx.send();
        fx.become_the_other_machine();
        let out = fx.receive_from(&fx.bundle());
        assert!(!out.status.success(), "{tag}: it was imported");
        assert!(
            said(&out).contains("did not check out here"),
            "{tag}: {}",
            said(&out)
        );
        assert_eq!(fx.rows(&fx.to).len(), 0, "{tag}");
    }
}

/// **A mirror with a commit that was written badly long ago is imported** (SKEIN-2159): git clones
/// and fetches it, and `git fsck` calls it an error.
///
/// What fails it: the check of the mirror made with plain `git fsck`.
#[test]
fn a_mirror_with_a_badly_written_old_commit_is_imported() {
    let Some(fx) = fixture("old-commit") else {
        return;
    };
    let mirror = fx.from.join("repos/web/mirror");
    let tree = git_in(&mirror, &["rev-parse", "main^{tree}"]);
    let old = fx.base.join("old-commit");
    let by = "A <a@example.invalid> 1 +051800";
    let text = format!("tree {}\nauthor {by}\ncommitter {by}\n\nold\n", tree.trim());
    write(&old, &text);
    let args = ["hash-object", "-t", "commit", "-w", "--literally"];
    let sha = git_in(&mirror, &[&args[..], &[old.to_str().unwrap()]].concat());
    git_in(&mirror, &["update-ref", "refs/heads/old", sha.trim()]);
    let fsck = Command::new("git")
        .arg("-C")
        .arg(&mirror)
        .arg("fsck")
        .output()
        .unwrap();
    assert!(
        !fsck.status.success(),
        "git fsck finds nothing wrong with it"
    );
    fx.send();
    fx.become_the_other_machine();
    fx.receive();
    assert_eq!(fx.rows(&fx.to).len(), 1);
}

/// **A checkout's work goes whatever it is called, its logins and private keys stay, and what
/// stayed is named: by the send, by the import, on the move's record, and before the copy here is
/// deleted** (SKEIN-2159), a move an earlier skein made included.
///
/// What fails it: a checkout packed by `never_moves` (`src/tokens` does not arrive); a private key
/// sent; `Move::left` not written, or not said by `delete-copy`; for the earlier skein's move, the
/// record's silence taken for nothing left.
#[test]
fn work_named_as_a_credential_goes_and_what_stays_is_named_before_the_copy_is_deleted() {
    let Some(fx) = fixture("named") else { return };
    let public = "-----BEGIN CERTIFICATE-----\nMA==\n-----END CERTIFICATE-----\n";
    let key = public.replace("CERTIFICATE", "PRIVATE KEY");
    let private = format!("{public}{key}{SECRET}\n");
    let goes = [
        ("tree/src/tokens/colors.json", "design tokens\n"),
        ("tree/.worktrees/lane/tokens/lexer.rs", "a lexer\n"),
        ("tree/api-token/component.ts", "a component\n"),
        ("tree/.venv/certifi/cacert.pem", public),
    ];
    let stays = [
        "tree/.skein/tokens/acct",
        "tree/.credentials.json",
        "tree/.netrc",
        "tree/certs/server.pem",
    ];
    let one = fx.fleet.join("web-one");
    for (path, text) in goes {
        write(&one.join(path), text);
    }
    for path in stays {
        write(&one.join(path), &private);
    }
    fs::hard_link(one.join("tree/certs/server.pem"), one.join("tree/copy")).unwrap();
    write(&one.join("home/tokens/acct"), SECRET);

    let sent = fx.send();
    let raw = fs::read(fx.bundle()).unwrap();
    assert!(
        !contains(&raw, SECRET.as_bytes()),
        "a secret is in the bundle"
    );
    let named = |text: &str, path: &str| text.contains(&format!("web-one/{path}"));
    assert!(named(&sent, "tree/certs/server.pem"), "{sent}");
    let left = fx.rows(&fx.from)[0]["moving"]["left"].to_string();
    assert!(!named(&left, "home"), "a login its home gets again: {left}");

    fx.become_the_other_machine();
    let report = fx.receive();
    for (path, text) in goes {
        let there = fs::read_to_string(fx.fleet.join("web-one").join(path));
        assert_eq!(there.ok().as_deref(), Some(text), "{path} did not arrive");
    }
    let code = code_under(&report, "into Record the arrival, on web's page:");
    assert!(fx
        .at_source(&["repo-arrived", "web", &code])
        .status
        .success());
    let asked = said(&fx.at_source(&["delete-copy", "web"]));
    let only_here = asked
        .split_once("the only copy of each is here:")
        .unwrap_or_default()
        .1;
    let kept = [&["tree/.skein/tokens", "tree/copy"], &stays[1..]].concat();
    for path in &kept {
        assert!(
            named(&sent, path) && named(&report, path),
            "{path}: {sent}\n{report}"
        );
        assert!(named(&left, path), "{path} is not on the record: {left}");
    }
    // The record names each where it was packed; this fleet has since been put aside.
    assert!(named(only_here, "tree/certs/server.pem"), "{asked}");
    assert!(!named(only_here, "tree/src/tokens"), "{asked}");

    // The same move as a skein before this one recorded it, which took no `tokens` along.
    let mut rows = fx.rows(&fx.from);
    rows[0]["moving"].as_object_mut().unwrap().remove("left");
    let list = serde_json::to_string(&rows).unwrap();
    fs::write(fx.from.join("repos.json"), list).unwrap();
    let asked = said(&fx.at_source(&["delete-copy", "web"]));
    let only_here = asked
        .split_once("the only copy of each is here:")
        .unwrap_or_default()
        .1;
    for path in ["tree/src/tokens", "tree/certs/server.pem"] {
        assert!(named(only_here, path), "{path} is not named: {asked}");
    }
}

/// The fixture moved, checked and recorded on both sides: what stands after the source's
/// `repo-arrived`.
fn moved_and_recorded(fx: &Fixture) {
    fx.send();
    fx.become_the_other_machine();
    let report = fx.receive();
    let code = code_under(&report, "into Record the arrival, on web's page:");
    let out = fx.at_source(&["repo-arrived", "web", &code]);
    assert!(out.status.success(), "{}", said(&out));
}

/// **The copy left behind comes back, or is deleted, only when its name is given again, and the
/// deletion lists what goes first and touches nothing of another repo.**
///
/// What fails it: `bring-back` or `delete-copy` acting with no `--confirm`; the deletion's list
/// leaving out the repo's directory or the box; a path of the copy left on disk, or its row; any
/// file of `web-api` removed.
#[test]
fn the_copy_left_behind_comes_back_or_goes_only_by_its_name() {
    let Some(fx) = fixture("back") else { return };
    moved_and_recorded(&fx);
    let asked = fx.at_source(&["bring-back", "web"]);
    assert!(!asked.status.success());
    assert!(
        said(&asked).contains("both machines will work on it"),
        "{}",
        said(&asked)
    );
    let back = fx.at_source(&["bring-back", "web", "--confirm", "web"]);
    assert!(back.status.success(), "{}", said(&back));
    let row = fx
        .rows(&fx.from)
        .into_iter()
        .find(|r| r["id"] == "web")
        .unwrap();
    assert!(
        row.get("archived").is_none() && row.get("moving").is_none(),
        "{row}"
    );

    let Some(fx) = fixture("delete") else { return };
    moved_and_recorded(&fx);
    let left = fx.base.join("fleet-left-behind");
    write(&fx.from.join("gitgate/web-one/r-1.json"), "{}\n");
    write(&left.join(".skein/outbox/web-one/q-1.json"), "{}\n");
    let listed = fx.at_source(&["delete-copy", "web"]);
    assert!(!listed.status.success());
    let text = said(&listed);
    assert!(
        text.contains(&fx.from.join("repos/web").display().to_string())
            && text.contains(&left.join("web-one").display().to_string())
            && text.contains("in all"),
        "{text}"
    );
    assert!(fx.from.join("repos/web").exists() && left.join("web-one").exists());

    let gone = fx.at_source(&["delete-copy", "web", "--confirm", "web"]);
    assert!(gone.status.success(), "{}", said(&gone));
    for path in [
        fx.from.join("repos/web"),
        fx.from.join("rules/web.jsonl"),
        fx.from.join("memory-history/web"),
        fx.from.join("boxes/web-one"),
        fx.from.join("declared/web-one"),
        fx.from.join("launch/web-one.json"),
        fx.from.join("gitgate/web-one"),
        left.join("web-one"),
        left.join(".skein/outbox/web-one"),
    ] {
        assert!(!path.exists(), "{} stayed", path.display());
    }
    let ids: Vec<String> = fx
        .rows(&fx.from)
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, ["web-api"]);
    for rel in [
        "repos/web-api/mirror/HEAD",
        "rules/web-api.jsonl",
        "boxes/web-api-two/rules.jsonl",
    ] {
        assert!(fx.from.join(rel).exists(), "{rel} of the other repo went");
    }
    assert!(left.join("web-api-two/tree/file.txt").exists());
    assert!(
        fx.fleet.join("web-one/tree/src.txt").exists(),
        "the moved copy was touched"
    );
}

/// Move `web` from `src` to `dst`, recorded on both sides, and delete the copy left behind. The
/// machine that does not have the fleet path has its fleet in `fleet-left-behind`.
fn carry(fx: &Fixture, n: u32, src: &Path, dst: &Path) {
    let other = fx.base.join("fleet-left-behind");
    fs::create_dir_all(&other).unwrap();
    let must = |home: &Path, fleet: &Path, args: &[&str]| {
        let out = fx.skein_at(home, fleet, args);
        assert!(out.status.success(), "move {n}: {args:?}: {}", said(&out));
        said(&out)
    };
    let file = fx.base.join(format!("out/web-{n}.bundle"));
    let file = file.to_str().unwrap();
    must(src, &fx.fleet, &["send-repo", "web", file]);
    let aside = fx.base.join("fleet-swapping");
    fs::rename(&fx.fleet, &aside).unwrap();
    fs::rename(&other, &fx.fleet).unwrap();
    fs::rename(&aside, &other).unwrap();
    let report = must(dst, &fx.fleet, &["receive-repo", file]);
    let code = code_under(&report, "into Record the arrival, on web's page:");
    let recorded = must(src, &other, &["repo-arrived", "web", &code]);
    let answer = code_after(&recorded, "skein unarchive web --arrived ");
    must(dst, &fx.fleet, &["unarchive", "web", "--arrived", &answer]);
    must(src, &other, &["delete-copy", "web", "--confirm", "web"]);
    assert_eq!(
        fs::read_to_string(fx.fleet.join("web-one/tree/src.txt")).unwrap(),
        "uncommitted\n",
        "move {n}: the box's work did not arrive"
    );
}

/// **A repo goes to a machine, back, and to it again** (SKEIN-2075), each move recorded on both
/// sides and the copy left behind deleted.
///
/// What fails it: the receipt of the first import answering for the third, which is of another
/// file (`receive` keeping a complete receipt of a repo that is no longer here); or the deletion
/// leaving the reports or the launch record of a box that never ran there (`copy_left_behind`),
/// which the second move refuses to land over.
#[test]
fn a_repo_moves_there_and_back_and_there_again() {
    let Some(fx) = fixture("again") else { return };
    carry(&fx, 1, &fx.from, &fx.to);
    carry(&fx, 2, &fx.to, &fx.from);
    carry(&fx, 3, &fx.from, &fx.to);
    let row = &fx.rows(&fx.to)[0];
    assert!(row["id"] == "web" && row.get("archived").is_none(), "{row}");
}

/// **An import that ended after it wrote the repo's row and before it marked its receipt does not
/// refuse the repo's later moves** (SKEIN-2094): the repo works there, leaves, and comes again.
///
/// What fails it: `Import::stands` answering for a receipt whose files are all gone. The third move
/// is then refused with "holds part of an import of web from another file".
#[test]
fn an_import_cut_off_after_the_repos_row_does_not_refuse_its_next_move() {
    let Some(fx) = fixture("cut-receipt") else {
        return;
    };
    carry(&fx, 1, &fx.from, &fx.to);
    let receipt = fx.to.join(".skein-import/web/receipt.json");
    let text = fs::read_to_string(&receipt).unwrap();
    let cut = text.replace("\"complete\":true", "\"complete\":false");
    assert_ne!(text, cut, "the receipt does not say it is complete: {text}");
    fs::write(&receipt, cut).unwrap();
    carry(&fx, 2, &fx.to, &fx.from);
    carry(&fx, 3, &fx.from, &fx.to);
}

/// **What was decided about a box goes with its repo's move, and what stays is named with why**
/// (SKEIN-2094): the answers to its permission prompts, its branch and agent, a first task its agent
/// has not begun, and its tracker, as the connection the other machine has for the same gateway. No
/// token does, nor where one was minted.
///
/// What fails it: `permission` out of the bundle; the manifest not telling the rest, or the import
/// not writing it; the connection's id carried as it was, which names nothing there or another
/// tracker; a box whose tracker has no connection there left to claim its repo's work instead; or a
/// row of `state::belongs` that stays and is not said; or a box here not known to hold no token.
#[test]
fn what_was_decided_about_a_box_goes_with_its_repo() {
    let Some(fx) = fixture("decided") else { return };
    let connection =
        |id: &str, url: &str| serde_json::json!({ "id": id, "label": id, "gateway_url": url });
    let there = serde_json::json!([
        connection("theirs", "https://plane.example"),
        connection("only-there", "https://elsewhere.example"),
    ]);
    write(&fx.from.join("connections.json"), &there.to_string());
    let here = serde_json::json!([connection("ours", "https://plane.example/")]);
    write(&fx.to.join("connections.json"), &here.to_string());
    for (name, chose) in [
        ("web-one", "theirs"),
        ("web-two", "only-there"),
        ("web-three", ""),
        ("web-four", "-"),
    ] {
        write(&fx.fleet.join(name).join("home/note"), "x\n");
        write(&fx.from.join("declared").join(name).join("repo"), "web");
        if chose != "-" {
            write(&fx.from.join("boxes").join(name).join("tracking"), chose);
        }
    }
    let state = fx.from.join("boxes/web-one");
    write(&state.join("permission/t-1.json"), "{\"allow\":true}\n");
    write(&state.join("tracking-minted"), "theirs");
    write(&fx.from.join("first-tasks/web-two"), "read the notes");
    write(&fx.from.join("gitgate/web-one/r-1.json"), "{}\n");
    let given = serde_json::json!([
        { "box": "web-one", "repo": "acme/lib", "granted": "", "expires": "" },
        { "box": "web-api-two", "repo": "acme/theirs", "granted": "", "expires": "" },
    ]);
    write(&fx.from.join("git-grants.json"), &given.to_string());
    write(&state.join("resize-1.tar"), "a copy\n");
    let gone = fx.from.join("boxes/web-gone");
    write(&gone.join("repo-id"), "web");
    write(&gone.join("claude-projects/p/s.jsonl"), "{}\n");

    let sent = fx.send();
    assert!(!sent.contains("acme/theirs"), "{sent}");
    for (path, why) in [
        ("home/boxes/web-one/git-tokens", "they never travel"),
        ("home/gitgate/web-one", "it can ask again there"),
        ("home/places/web-one.json", "its next start writes it"),
        (
            "access to other repos: web-one to acme/lib",
            "can ask again there",
        ),
        ("home/boxes/web-one/resize-1.tar", "fleet was rebuilt"),
        (
            "the conversations of its deleted boxes: web-gone",
            "they stay on this machine",
        ),
    ] {
        assert!(sent.contains(path) && sent.contains(why), "{path}: {sent}");
    }
    fx.become_the_other_machine();
    let arrived = fx.receive();
    let has = |rel: &str| fs::read_to_string(fx.to.join(rel)).ok();
    assert_eq!(
        has("boxes/web-one/permission/t-1.json").as_deref(),
        Some("{\"allow\":true}\n"),
        "the box's permission answers did not arrive"
    );
    for (name, tracker) in [
        ("web-one", Some("ours")),
        ("web-two", Some("")),
        ("web-three", Some("")),
        ("web-four", None),
    ] {
        assert_eq!(
            has(&format!("boxes/{name}/tracking")).as_deref(),
            tracker,
            "{name}'s tracker"
        );
    }
    assert!(
        arrived.contains("web-two claimed its work at https://elsewhere.example there"),
        "{arrived}"
    );
    let launch = has("launch/web-one.json").expect("the box's branch and agent did not arrive");
    assert!(
        launch.contains("main") && launch.contains("claude"),
        "{launch}"
    );
    assert_eq!(
        has("first-tasks/web-two").as_deref(),
        Some("read the notes")
    );
    // Not where that machine's token came from, but that none is held here: its name there is not
    // asked after when the box here is deleted.
    assert_eq!(has("boxes/web-one/tracking-minted").as_deref(), Some("\n"));
    for stays in [
        "gitgate/web-one",
        "git-grants.json",
        "boxes/web-one/resize-1.tar",
    ] {
        assert!(!fx.to.join(stays).exists(), "{stays} travelled");
    }
}

/// **A machine-only repo moved to a machine whose skein home is at another path pushes from its
/// boxes to the master copy there** (SKEIN-1755): the import rewrites each box's `origin` (the
/// master copy) and `local` (the mirror), and the mirror's own `origin`, for this home.
///
/// What fails it: the remotes left naming the home it left, which is gone here, so the push
/// fails; or rewritten only in the box and not the mirror, whose fetch then fails.
#[test]
fn a_machine_only_repos_boxes_push_to_the_master_copy_in_the_new_home() {
    let Some(fx) = fixture("local") else { return };
    let rows = vec![
        serde_json::json!({
            "id": "web",
            "source": "",
            "machine_only": true,
            "store": fx.from.join("repos/web/store/data").to_string_lossy(),
        }),
        repo_row(&fx.from, "web-api"),
    ];
    write(
        &fx.from.join("repos.json"),
        &serde_json::to_string(&rows).unwrap(),
    );
    let master = fx.from.join("repos/web/master");
    fs::create_dir_all(&master).unwrap();
    git_in(&master, &["init", "-q", "--bare", "-b", "main"]);
    let tree = fx.fleet.join("web-one/tree");
    git_in(
        &tree,
        &["remote", "add", "origin", master.to_str().unwrap()],
    );
    git_in(&tree, &["push", "-q", "origin", "main"]);
    let mirror = fx.from.join("repos/web/mirror");
    git_in(
        &mirror,
        &["remote", "add", "origin", master.to_str().unwrap()],
    );

    fx.send();
    fx.become_the_other_machine();
    // The home it left is not on this machine.
    fs::rename(&fx.from, fx.base.join("from-elsewhere")).unwrap();
    fx.receive();

    let here = |part: &str| {
        fx.to
            .join("repos/web")
            .join(part)
            .to_string_lossy()
            .into_owned()
    };
    assert_eq!(
        git_in(&tree, &["remote", "get-url", "origin"]).trim(),
        here("master")
    );
    assert_eq!(
        git_in(&tree, &["remote", "get-url", "local"]).trim(),
        here("mirror")
    );
    let mirror = fx.to.join("repos/web/mirror");
    assert_eq!(
        git_in(&mirror, &["remote", "get-url", "origin"]).trim(),
        here("master")
    );

    write(&tree.join("after.txt"), "made after the move\n");
    git_in(&tree, &["add", "after.txt"]);
    git_in(&tree, &["commit", "-qm", "after the move"]);
    git_in(&tree, &["push", "-q", "origin", "main"]);
    let master = fx.to.join("repos/web/master");
    assert!(git_in(&master, &["log", "--oneline", "main"]).contains("after the move"));
    git_in(
        &mirror,
        &["fetch", "-q", "origin", "+refs/heads/*:refs/heads/*"],
    );
    git_in(&tree, &["fetch", "-q", "local"]);
}

/// `skein` with `phrase` and a newline on its standard input, which `--passphrase-fd 0` reads.
fn skein_fed(fx: &Fixture, home: &Path, fleet: &Path, args: &[&str], phrase: &str) -> Output {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_skein"))
        .args(args)
        .current_dir(&fx.base)
        .env("SKEIN_HOME", home)
        .env("SKEIN_FLEET_ROOT", fleet)
        .env(roomy_disk().0, roomy_disk().1)
        .env("SKEIN_WARDEN", "127.0.0.1:1")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{phrase}").unwrap();
    child.wait_with_output().unwrap()
}

/// **A move by file is sealed with a passphrase, and only that passphrase imports it**
/// (`docs/designs/move-a-repo.md`, "By file", owner's answer 2).
///
/// What fails it: `--seal` leaving the plain bundle beside the sealed file, or writing the bundle
/// unsealed; a wrong passphrase importing anything, or said in other words than the design's; the
/// opened bundle left under the target's home.
#[test]
fn a_repo_moved_by_file_is_sealed_and_opens_only_with_its_passphrase() {
    let Some(fx) = fixture("sealed") else { return };
    let sealed = fx.base.join("out/web.sealed");
    let out = skein_fed(
        &fx,
        &fx.from,
        &fx.fleet,
        &[
            "send-repo",
            "web",
            sealed.to_str().unwrap(),
            "--seal",
            "--passphrase-fd",
            "0",
        ],
        "correct horse",
    );
    assert!(out.status.success(), "send-repo --seal failed: {out:?}");
    let raw = fs::read(&sealed).unwrap();
    assert!(raw.starts_with(b"age-encryption.org/v1\n"), "not sealed");
    assert!(!contains(&raw, SECRET.as_bytes()) && !contains(&raw, b"web-one"));
    let beside: Vec<_> = fs::read_dir(fx.base.join("out"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(beside, ["web.sealed"], "something else was left beside it");
    let web = fx
        .rows(&fx.from)
        .into_iter()
        .find(|r| r["id"] == "web")
        .unwrap();
    assert_eq!(web["moving"]["to"]["file"], sealed.to_str().unwrap());

    fx.become_the_other_machine();
    let receive = |phrase: &str| {
        skein_fed(
            &fx,
            &fx.to,
            &fx.fleet,
            &[
                "receive-repo",
                sealed.to_str().unwrap(),
                "--passphrase-fd",
                "0",
            ],
            phrase,
        )
    };
    let wrong = receive("wrong horse");
    assert!(!wrong.status.success());
    assert!(
        said(&wrong).contains("That passphrase does not open this file. Nothing was imported."),
        "{}",
        said(&wrong)
    );
    assert!(!fx.to.join("repos/web").exists() && !fx.fleet.join("web-one").exists());
    assert!(fx.rows(&fx.to).iter().all(|r| r["id"] != "web"));

    let right = receive("correct horse");
    assert!(right.status.success(), "{right:?}");
    let web = fx
        .rows(&fx.to)
        .into_iter()
        .find(|r| r["id"] == "web")
        .unwrap();
    assert_eq!(web["archived"], true);
    assert!(web["arrival"].is_object(), "{web}");
    assert!(fx.fleet.join("web-one/tree").is_dir());
    let left = fs::read_dir(fx.to.join(".skein-unsealed"))
        .map(|d| d.count())
        .unwrap_or(0);
    assert_eq!(left, 0, "the opened bundle was left under the home");
}

//! An sbx fleet moving onto a fleet of another kind — skein's own VM, or an Incus container —
//! with the real `skein` binary and real git, against fixture roots (SKEIN-2003).
//!
//! The source is laid out the sbx way: the volume at the host's own path, `/Users/<you>/.skein`,
//! as sbx mounts it, and the fleet root on the sandbox's disk. The destination is laid out the way
//! skein's own fleet image lays it out (`image/README.md` on the fleet-image work): the volume at
//! `/mnt/host/.skein` and a fleet root on its own disk, already holding the install bootstrap made
//! in receive mode and ext4's `lost+found`. Both live under one scratch directory, and every skein
//! run is pinned to its own two roots.
//!
//! The move is the verbs a person runs: `skein migrate send <file> --stop` on the old fleet,
//! `skein migrate receive <file> --here` on the new one, then `skein fleet-owner claim`, the
//! cutover. Each test names the change that fails it.

mod common;

use common::{box_shell, bwrap_works, env_lock, env_pins, have, roomy_disk, skip, Scratch};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Made up, and the only bytes of a token or login anywhere in the fixture.
const TOKEN: &str = "skein-test-fleetmove-github-token";
const LOGIN: &str = "{\"claudeAiOauth\":{\"accessToken\":\"skein-test-fleetmove-claude-login\"}}";
const SANDBOX: &str = "skein-fleet";
const ORIGIN: &str = "https://github.example/acme/web.git";
/// What the box reports about itself, under a fleet root: how far into one transcript its tokens
/// were counted, and the last thing it said.
const REPORTS: &str = ".skein/reports/web-main";
const COUNTED: &str = "telemetry.counted.2718";
const SESSION: &str = "session.json";
const LAST_WORDS: &str = "{\"kind\":\"stop\",\"lastMessage\":\"the parser is half done\"}\n";

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        // `git status` otherwise refreshes the index when it can, which rewrites the old fleet's
        // checkout the tests then assert is untouched.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} in {}: {out:?}",
        dir.display()
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

type Print = BTreeMap<PathBuf, (u32, u64, i64, Vec<u8>)>;

/// Relative path to (mode, length, mtime, content or link target).
fn print_of(dir: &Path) -> Print {
    fn go(top: &Path, at: &Path, into: &mut Print) {
        let meta = fs::symlink_metadata(at).unwrap();
        let body = if meta.is_file() {
            fs::read(at).unwrap()
        } else if meta.file_type().is_symlink() {
            fs::read_link(at)
                .unwrap()
                .into_os_string()
                .into_encoded_bytes()
        } else {
            Vec::new()
        };
        let length = if meta.is_dir() { 0 } else { meta.len() };
        into.insert(
            at.strip_prefix(top).unwrap().to_path_buf(),
            (meta.mode(), length, meta.mtime(), body),
        );
        if meta.is_dir() {
            for entry in fs::read_dir(at).unwrap() {
                go(top, &entry.unwrap().path(), into);
            }
        }
    }
    let mut print = BTreeMap::new();
    go(dir, dir, &mut print);
    print
}

/// The guard the other migrate suites use: `send --stop` reads the fleet the way a move does.
fn usable() -> bool {
    if !bwrap_works() || !have("git") {
        skip("a move needs git and a bwrap that can make a namespace");
        return false;
    }
    true
}

struct Move {
    _docker: common::DockerStandIn,
    _scratch: Scratch,
    base: PathBuf,
    /// The sbx fleet's volume, at the host's path as sbx mounts it.
    old_home: PathBuf,
    old_fleet: PathBuf,
    /// The new fleet's volume and root, laid out as skein's own fleet image lays them out.
    new_home: PathBuf,
    new_fleet: PathBuf,
    bin: PathBuf,
}

impl Move {
    fn new(tag: &str) -> Move {
        let scratch = Scratch::temp(&format!("migrate-fleetmove-{tag}"));
        // Canonical, so the paths the fixture's git records are the ones skein resolves.
        let base = scratch.path().canonicalize().unwrap();
        let bin = base.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let docker = common::docker_stand_in(
            bin.join("docker"),
            "case \"$1 $2\" in\n\"volume ls\") ;;\n\"image ls\") ;;\n\
             \"system df\") echo '{}' ;;\n\"ps -aq\") ;;\n*) not_told ;;\nesac",
        );
        let mv = Move {
            _docker: docker,
            old_home: base.join("Users/pro/.skein"),
            old_fleet: base.join("sbx/boxes"),
            new_home: base.join("vm/mnt/host/.skein"),
            new_fleet: base.join("vm/boxes"),
            bin,
            base,
            _scratch: scratch,
        };
        for dir in [
            &mv.old_home,
            &mv.old_fleet.join(".skein"),
            &mv.bin,
            &mv.base.join("out"),
            &mv.base.join("user-home"),
            &mv.new_fleet.join("lost+found"),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        // What bootstrap leaves in receive mode: its install and the marker, nothing on the volume.
        write(&mv.new_fleet.join(".skein/receive-mode"), "");
        mv.plant();
        mv
    }

    /// A repo with an identity, and a box of it with every kind of work a move must keep.
    fn plant(&self) {
        let home = &self.old_home;
        write(&home.join("VERSION"), "1\n");
        write(&home.join("config.json"), "{}\n");
        let repos = serde_json::json!([{
            "id": "web",
            "source": ORIGIN,
            "store": home.join("repos/web/store/data").display().to_string(),
            "identity": "acme",
        }]);
        write(&home.join("repos.json"), &format!("{repos:#}\n"));
        write(
            &home.join("identities.json"),
            "{\"identities\":[{\"id\":\"acme\",\"credentials\":[{\"id\":\"acme-bot\"}]}]}\n",
        );
        write(&home.join("private/github-pats/acme-bot"), TOKEN);
        write(
            &home.join("private/fleet-home/.claude/.credentials.json"),
            LOGIN,
        );
        write(
            &home.join("repos/web/store/data/memory/MEMORY.md"),
            "- the deploy key lives in the store\n",
        );
        write(
            &home.join("rules/web.jsonl"),
            "{\"rule\":\"run the gates\"}\n",
        );
        write(
            &home.join("boxes/web-main/rules.jsonl"),
            "{\"rule\":\"this box keeps to src/\"}\n",
        );
        write(
            &home.join("boxes/web-main/claude-projects/-boxes-web-main-tree/s1.jsonl"),
            "{\"role\":\"user\",\"text\":\"carry on with the parser\"}\n",
        );

        // The mirror on the volume, and a box cloned from it as `fleet::clone_script` clones one.
        let seed = self.base.join("seed");
        fs::create_dir_all(&seed).unwrap();
        git_in(&seed, &["init", "-q", "-b", "main"]);
        write(&seed.join("parser.rs"), "fn parse() {}\n");
        git_in(&seed, &["add", "parser.rs"]);
        git_in(&seed, &["commit", "-qm", "first"]);
        let mirror = self.old_mirror();
        fs::create_dir_all(mirror.parent().unwrap()).unwrap();
        git_in(
            &self.base,
            &[
                "clone",
                "-q",
                "--mirror",
                seed.to_str().unwrap(),
                mirror.to_str().unwrap(),
            ],
        );
        let tree = self.old_fleet.join("web-main/tree");
        fs::create_dir_all(tree.parent().unwrap()).unwrap();
        git_in(
            &self.base,
            &[
                "clone",
                "-q",
                mirror.to_str().unwrap(),
                tree.to_str().unwrap(),
            ],
        );
        git_in(&tree, &["remote", "add", "local", mirror.to_str().unwrap()]);
        git_in(&tree, &["remote", "set-url", "origin", ORIGIN]);
        git_in(&tree, &["checkout", "-q", "-b", "parser"]);
        write(&tree.join("parser.rs"), "fn parse() { todo!() }\n");
        git_in(&tree, &["commit", "-qam", "parser: start"]);
        write(&tree.join("parser.rs"), "fn parse() { stashed() }\n");
        git_in(&tree, &["stash", "push", "-q", "-m", "half an idea"]);
        write(&tree.join("parser.rs"), "fn parse() { uncommitted() }\n");
        write(&tree.join("notes.txt"), "untracked\n");
        write(
            &self
                .old_fleet
                .join("web-main/home/.claude/.credentials.json"),
            LOGIN,
        );
        write(
            &self.old_fleet.join("web-main/home/.config/notes"),
            "the box's own home\n",
        );
        let turn = "{\"status\":\"working\"}\n";
        for (file, text) in [(COUNTED, "41"), (SESSION, LAST_WORDS), ("turn.json", turn)] {
            write(&self.old_fleet.join(REPORTS).join(file), text);
        }
    }

    fn old_mirror(&self) -> PathBuf {
        self.old_home.join("repos/web/mirror")
    }

    fn bundle(&self) -> PathBuf {
        self.base.join("out/move.bundle")
    }

    fn skein(&self, home: &Path, fleet: &Path, sandbox: Option<&str>, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_skein"));
        // Nothing of the caller's, as in the move rehearsal: a `SKEIN_BOX` or `SANDBOX_NAME` set
        // around the suite (a box running it has both) would change what is tested.
        command
            .args(args)
            .current_dir(&self.base)
            .env_clear()
            .env(skein::util::TEST_MARKER, "1")
            .env("SKEIN_HOME", home)
            .env("SKEIN_FLEET_ROOT", fleet)
            .env("HOME", self.base.join("user-home"))
            // send's 10 GB floor and receive's room, weighed against a pinned disk (SKEIN-1632).
            .env(roomy_disk().0, roomy_disk().1)
            .env(
                "PATH",
                format!("{}:{}", self.bin.display(), std::env::var("PATH").unwrap()),
            )
            // The stub above, named: `fleet::docker_program` refuses a test that has not (SKEIN-1408).
            .env("SKEIN_TEST_DOCKER", self.bin.join("docker"))
            .env("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
            // Archiving gives back each box's tokens, which asks a warden: none listens here.
            .env("SKEIN_WARDEN", "127.0.0.1:1");
        // sbx names the sandbox in every process it starts; a fleet elsewhere has no such name.
        if let Some(name) = sandbox {
            command.env("SANDBOX_NAME", name);
        }
        command.output().unwrap()
    }

    fn old(&self, args: &[&str]) -> Output {
        self.skein(&self.old_home, &self.old_fleet, Some(SANDBOX), args)
    }

    fn new_fleet_runs(&self, args: &[&str]) -> Output {
        self.skein(&self.new_home, &self.new_fleet, None, args)
    }

    fn must(out: Output, what: &str) -> String {
        assert!(out.status.success(), "{what} failed: {}", said(&out));
        said(&out)
    }

    /// The old fleet adopts its volume, then stops for the move and writes the backup.
    fn send(&self) -> String {
        Move::must(
            self.old(&["fleet-owner", "check"]),
            "the old fleet's adoption",
        );
        Move::must(
            self.old(&["migrate", "send", self.bundle().to_str().unwrap(), "--stop"]),
            "send --stop",
        )
    }

    fn receive_here(&self) -> String {
        Move::must(
            self.new_fleet_runs(&[
                "migrate",
                "receive",
                self.bundle().to_str().unwrap(),
                "--here",
            ]),
            "receive --here",
        )
    }

    fn claim(&self, from: &str) -> String {
        Move::must(
            self.new_fleet_runs(&["fleet-owner", "claim", from]),
            "the cutover claim",
        )
    }

    fn claim_on_old(&self, from: &str) -> String {
        Move::must(self.old(&["fleet-owner", "claim", from]), "the claim back")
    }

    fn old_fleet_id(&self) -> String {
        fs::read_to_string(self.old_fleet.join(".skein/fleet-id"))
            .unwrap()
            .trim()
            .to_string()
    }

    /// What of the old fleet must be exactly as it was: its box and the volume's work and
    /// credentials. Ownership and the move's own record are expected to change.
    fn old_work(&self, home: &Path) -> Print {
        let mut print = print_of(&self.old_fleet.join("web-main"));
        for rel in [
            "identities.json",
            "private",
            "repos/web/store",
            "repos/web/mirror",
            "rules",
            "boxes",
        ] {
            for (path, entry) in print_of(&home.join(rel)) {
                print.insert(Path::new("volume").join(rel).join(path), entry);
            }
        }
        print
    }

    /// Fails if the box arrived any different: a byte, a mode or a date of its checkout or home,
    /// its branch, its stash, its uncommitted or untracked work, or a remote still naming the old
    /// volume's path. The box's git config is the one file expected to differ, and only by that.
    fn assert_box_arrived(&self) {
        let old_tree = self.old_fleet.join("web-main/tree");
        let new_tree = self.new_fleet.join("web-main/tree");
        let mut from = print_of(&self.old_fleet.join("web-main"));
        let mut to = print_of(&self.new_fleet.join("web-main"));
        assert!(from.len() > 30, "the fixture is not populated");
        let config = PathBuf::from("tree/.git/config");
        let (was, now) = (from.remove(&config).unwrap(), to.remove(&config).unwrap());
        let credential = PathBuf::from("home/.claude/.credentials.json");
        assert!(from.remove(&credential).is_some());
        assert!(
            to.remove(&credential).is_none(),
            "a box's Claude login travelled in the backup"
        );
        assert_eq!(
            from.keys().collect::<Vec<_>>(),
            to.keys().collect::<Vec<_>>(),
            "the box's paths differ"
        );
        for (path, entry) in &from {
            assert_eq!(Some(entry), to.get(path), "{} differs", path.display());
        }
        let expected = String::from_utf8(was.3).unwrap().replace(
            &self.old_mirror().display().to_string(),
            &self.new_home.join("repos/web/mirror").display().to_string(),
        );
        assert_eq!(
            String::from_utf8(now.3).unwrap(),
            expected,
            "the box's git config differs by more than the mirror's path"
        );

        for args in [
            &["rev-parse", "--abbrev-ref", "HEAD"][..],
            &["for-each-ref", "--format=%(refname) %(objectname)"][..],
            &["stash", "list", "--format=%H %gs"][..],
            &["status", "--porcelain=v1", "--untracked-files=all"][..],
        ] {
            let before = git_in(&old_tree, args);
            assert!(!before.trim().is_empty(), "{args:?} has nothing to compare");
            assert_eq!(before, git_in(&new_tree, args), "git {args:?} differs");
        }
        assert_eq!(
            git_in(&new_tree, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "parser\n"
        );
        assert_eq!(
            git_in(&new_tree, &["remote", "get-url", "local"]).trim(),
            self.new_home.join("repos/web/mirror").display().to_string(),
            "the box's `local` remote names the old volume's path"
        );
        assert_eq!(
            git_in(&new_tree, &["remote", "get-url", "origin"]).trim(),
            ORIGIN
        );
        git_in(&new_tree, &["fetch", "-q", "local"]);
    }

    /// Fails if the volume the new fleet runs on still names the old volume's paths, or opening it
    /// would be refused as a volume last used elsewhere.
    fn assert_volume_points_here(&self) {
        let repos: serde_json::Value =
            serde_json::from_slice(&fs::read(self.new_home.join("repos.json")).unwrap()).unwrap();
        assert_eq!(
            repos[0]["store"],
            self.new_home
                .join("repos/web/store/data")
                .display()
                .to_string(),
            "the repo's store still names the old volume"
        );
        assert_eq!(repos[0]["identity"], "acme", "the repo lost its identity");
        assert_eq!(
            fs::read_to_string(self.new_home.join("written-at"))
                .unwrap()
                .trim(),
            self.new_home.display().to_string()
        );
        let repoint = Move::must(self.new_fleet_runs(&["repoint"]), "repoint");
        assert!(repoint.contains("nothing to repoint"), "{repoint}");
        Move::must(
            self.new_fleet_runs(&["fleet-owner", "check"]),
            "the new fleet's door",
        );
    }

    /// Fails if the cutover does not offer the old sandbox's removal, or offers it without the
    /// cost and the safe step.
    fn assert_offered(&self, claimed: &str) {
        for line in [
            format!("sbx stop {SANDBOX}"),
            format!("sbx rm {SANDBOX}"),
            "cannot be undone".to_string(),
            "nothing of it was deleted".to_string(),
        ] {
            assert!(
                claimed.contains(&line),
                "the claim did not say {line:?}:\n{claimed}"
            );
        }
    }
}

/// **A move to another machine**: an empty volume on a fleet laid out the non-sbx way.
///
/// Fails if the volume's path does not travel (drop `written-at` from send's `SETTINGS` and the
/// store and remote stay on the old path), if a box's remote is not pointed at the new volume, if
/// a token or login travels, if any byte of the box, its conversation, its rules, what it reports
/// about itself (drop `reports` from send's `FLEET_STATE`) or the repo's memory differs, if what
/// stays of its reports is not said (list it with the rest of the allow-list's, which cuts it off
/// after five names), or if anything of the old fleet changes.
#[test]
fn an_sbx_fleet_moves_onto_an_empty_volume_with_every_box_repo_and_identity_intact() {
    if !usable() {
        return;
    }
    let mv = Move::new("machine");
    let before = mv.old_work(&mv.old_home);
    let sent = mv.send();
    assert!(!contains(&fs::read(mv.bundle()).unwrap(), TOKEN.as_bytes()));
    assert!(
        !contains(
            &fs::read(mv.bundle()).unwrap(),
            b"skein-test-fleetmove-claude-login"
        ),
        "{sent}"
    );
    let stays = "fleet/.skein/reports/web-main (turn.json)";
    assert!(sent.contains(stays), "{sent}");

    let received = mv.receive_here();
    assert!(received.contains(stays), "{received}");
    assert!(
        received.contains("fleet-owner claim restored-backup"),
        "{received}"
    );
    let claimed = mv.claim("restored-backup");

    mv.assert_box_arrived();
    mv.assert_volume_points_here();
    mv.assert_offered(&claimed);
    for rel in [
        "identities.json",
        "repos/web/store/data/memory/MEMORY.md",
        "rules/web.jsonl",
        "boxes/web-main/rules.jsonl",
        "boxes/web-main/claude-projects/-boxes-web-main-tree/s1.jsonl",
    ] {
        assert_eq!(
            fs::read(mv.old_home.join(rel)).unwrap(),
            fs::read(mv.new_home.join(rel)).unwrap(),
            "{rel} differs"
        );
    }
    for (file, was) in [(COUNTED, "41"), (SESSION, LAST_WORDS)] {
        assert_eq!(
            fs::read_to_string(mv.new_fleet.join(REPORTS).join(file)).ok(),
            Some(was.to_string()),
            "the box's {file} did not arrive"
        );
    }
    assert!(!mv.new_fleet.join(REPORTS).join("turn.json").exists());
    for root in [&mv.new_home, &mv.new_fleet] {
        for (path, entry) in print_of(root) {
            assert!(
                !contains(&entry.3, TOKEN.as_bytes()) && !contains(&entry.3, LOGIN.as_bytes()),
                "a credential arrived at {}",
                path.display()
            );
        }
    }
    assert_eq!(before, mv.old_work(&mv.old_home), "the old fleet changed");
}

/// **A move on one machine**: sbx gives way to skein's own VM, which sees the same volume at
/// another path.
///
/// Fails if the new fleet places skein's half of the backup over the volume it already shares
/// (make `Here::discards` answer false and the receive refuses on the first file both hold), if the
/// logins and tokens on the volume do not stay, if the store or a box's remote keeps the path sbx
/// mounted the volume at, or if the box differs.
#[test]
fn an_sbx_fleet_moves_onto_its_own_volume_seen_at_the_vms_path_and_keeps_its_logins() {
    if !usable() {
        return;
    }
    let mv = Move::new("same-mac");
    mv.send();
    let old_id = mv.old_fleet_id();
    // The same directory, now seen where skein's VM mounts it. Nothing else is copied.
    fs::create_dir_all(mv.new_home.parent().unwrap()).unwrap();
    fs::rename(&mv.old_home, &mv.new_home).unwrap();
    let before = mv.old_work(&mv.new_home);

    let received = mv.receive_here();
    assert!(received.contains("stayed where they are"), "{received}");
    assert!(
        received.contains(&format!("fleet-owner claim {old_id}")),
        "{received}"
    );
    let claimed = mv.claim(&old_id);

    mv.assert_box_arrived();
    mv.assert_volume_points_here();
    mv.assert_offered(&claimed);
    assert_eq!(
        fs::read_to_string(mv.new_home.join("private/github-pats/acme-bot")).unwrap(),
        TOKEN,
        "the identity's token did not stay on the volume"
    );
    assert_eq!(
        fs::read_to_string(
            mv.new_home
                .join("private/fleet-home/.claude/.credentials.json")
        )
        .unwrap(),
        LOGIN,
        "the fleet's Claude login did not stay on the volume"
    );
    assert_eq!(
        before,
        mv.old_work(&mv.new_home),
        "the old fleet's box or the volume's work changed"
    );
}

/// **A move back on one machine**: the fleet moves to skein's VM, work is done there, and the
/// move back to sbx brings it, through the same verbs.
///
/// Fails if the old fleet's copies from before the move stop the work done since from landing
/// (make `set_aside_before` set nothing aside and the receive refuses a fleet that holds
/// web-main), or are deleted rather than set aside, if the old fleet takes the volume before
/// its claim (drop `mark_receiving` and its `fleet-owner check` passes early), if the VM's send
/// reads its volume's `lost+found` (drop send's skip of it and the send refuses it as unreadable),
/// if a file or rule written on the VM does not come back, or if the box's token counts go on from
/// before the move away (leave `reports` out of what `set_aside_before` sets aside).
#[test]
fn a_move_back_brings_the_vms_work_and_sets_the_old_copies_aside() {
    if !usable() {
        return;
    }
    let mv = Move::new("back");
    mv.send();
    let old_id = mv.old_fleet_id();
    fs::create_dir_all(mv.new_home.parent().unwrap()).unwrap();
    fs::rename(&mv.old_home, &mv.new_home).unwrap();
    mv.receive_here();
    mv.claim(&old_id);
    let new_id = fs::read_to_string(mv.new_fleet.join(".skein/fleet-id"))
        .unwrap()
        .trim()
        .to_string();

    // Work done on the VM: a file in the checkout, a rule in the box's home, a rule on the volume.
    let vm_box = mv.new_fleet.join("web-main");
    write(
        &vm_box.join("tree/notes.txt"),
        "untracked\nwritten on the VM\n",
    );
    write(
        &vm_box.join("home/.local/state/skein/rules.jsonl"),
        "{\"rule\":\"set on the VM\"}\n",
    );
    write(
        &mv.new_home.join("rules/web.jsonl"),
        "{\"rule\":\"run the gates\"}\n{\"rule\":\"set on the VM too\"}\n",
    );
    write(&mv.new_fleet.join(REPORTS).join(COUNTED), "58");
    let vm_work = print_of(&vm_box);

    // As mkfs leaves it on the VM's skein-boxes volume: root's, and unreadable to skein.
    let lost = mv.new_fleet.join("lost+found");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&lost, fs::Permissions::from_mode(0o000)).unwrap();
    let back = mv.base.join("out/back.bundle");
    let sent = mv.new_fleet_runs(&["migrate", "send", back.to_str().unwrap(), "--stop"]);
    fs::set_permissions(&lost, fs::Permissions::from_mode(0o700)).unwrap();
    Move::must(sent, "the VM's send --stop");
    fs::rename(&mv.new_home, &mv.old_home).unwrap();
    let received = Move::must(
        mv.old(&["migrate", "receive", back.to_str().unwrap(), "--here"]),
        "the old fleet's receive --here",
    );
    assert!(received.contains("set aside in"), "{received}");
    assert!(
        received.contains(&format!("fleet-owner claim {new_id}")),
        "{received}"
    );
    assert!(
        !mv.old(&["fleet-owner", "check"]).status.success(),
        "the old fleet took the volume before its claim"
    );
    mv.claim_on_old(&new_id);

    let came_back = print_of(&mv.old_fleet.join("web-main"));
    for rel in ["tree/notes.txt", "home/.local/state/skein/rules.jsonl"] {
        assert_eq!(
            came_back.get(Path::new(rel)).map(|e| &e.3),
            vm_work.get(Path::new(rel)).map(|e| &e.3),
            "{rel} did not come back as the VM wrote it"
        );
    }
    let asides: Vec<_> = fs::read_dir(mv.old_fleet.join(".skein/set-aside"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(asides.len(), 1, "{asides:?}");
    assert_eq!(
        fs::read_to_string(asides[0].join("web-main/tree/notes.txt")).unwrap(),
        "untracked\n",
        "the old copy was not set aside whole"
    );
    for (fleet, count) in [(&mv.old_fleet, "58"), (&asides[0], "41")] {
        assert_eq!(
            fs::read_to_string(fleet.join(REPORTS).join(COUNTED)).ok(),
            Some(count.to_string()),
            "in {}",
            fleet.display()
        );
    }
    assert!(fs::read_to_string(mv.old_home.join("rules/web.jsonl"))
        .unwrap()
        .contains("set on the VM too"));
    let repos: serde_json::Value =
        serde_json::from_slice(&fs::read(mv.old_home.join("repos.json")).unwrap()).unwrap();
    assert_eq!(
        repos[0]["store"],
        mv.old_home
            .join("repos/web/store/data")
            .display()
            .to_string(),
        "the repo's store still names the VM's path"
    );
    Move::must(mv.old(&["fleet-owner", "check"]), "the old fleet's door");
    assert_eq!(
        git_in(
            &mv.old_fleet.join("web-main/tree"),
            &["rev-parse", "--abbrev-ref", "HEAD"]
        ),
        "parser\n"
    );
}

/// A box's one conversation, which every fleet knows by one path, and the script that counts its
/// turns, run as the box's own `Stop` hook runs it.
struct Talk {
    name: skein::util::Name,
    base: PathBuf,
}

impl Talk {
    fn new(mv: &Move) -> Talk {
        let talk = Talk {
            name: skein::util::Name::new("web-main").unwrap(),
            base: mv.base.clone(),
        };
        let probe = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/probe");
        for file in ["box-token-usage.sh", "box-self.sh"] {
            let body = fs::read_to_string(probe.join(file)).unwrap();
            write(&talk.bin().join(file), &body);
        }
        talk
    }

    fn bin(&self) -> PathBuf {
        self.base.join("probe-store/skein/bin")
    }

    /// The box takes a turn of `tokens` on `fleet`.
    fn turn(&self, fleet: &Path, tokens: u64) {
        let talk = self.base.join("conversation.jsonl");
        let line = serde_json::json!({"type": "assistant",
            "message": {"usage": {"output_tokens": tokens}, "content": []}});
        let so_far = fs::read_to_string(&talk).unwrap_or_default();
        write(&talk, &format!("{so_far}{line}\n"));
        let stopped = self.base.join("stop.json");
        write(
            &stopped,
            &serde_json::json!({"transcript_path": talk}).to_string(),
        );
        let out = box_shell(&self.base)
            .arg(self.bin().join("box-token-usage.sh"))
            .env("SKEIN_BOX", self.name.as_str())
            .env("SKEIN_FLEET_ROOT", fleet)
            // The script reads no home.
            .env_remove("SKEIN_HOME")
            .stdin(fs::File::open(&stopped).unwrap())
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", said(&out));
    }

    /// Each turn's tokens: those filed on the volume, then those still in the fleet's own reports.
    fn counted(&self, home: &Path, fleet: &Path) -> Vec<u64> {
        [
            home.join("repos/web/runs/telemetry/web-main.jsonl"),
            fleet.join(REPORTS).join("telemetry.jsonl"),
        ]
        .iter()
        .flat_map(|at| {
            let text = fs::read_to_string(at).unwrap_or_default();
            let of =
                |l: &str| serde_json::from_str::<serde_json::Value>(l).unwrap()["total"].as_u64();
            text.lines().map(|l| of(l).unwrap()).collect::<Vec<_>>()
        })
        .collect()
    }

    /// What a stop of the box on the fleet `env` is on does with its counts.
    fn stops(&self, env: &mut common::EnvPins, home: &Path, fleet: &Path) {
        env.set("SKEIN_HOME", home);
        env.set("SKEIN_FLEET_ROOT", fleet);
        skein::reports::file_run(home, "web", &self.name).unwrap();
    }

    /// The box's start on that fleet, which goes no further than the stand-in lets it.
    fn starts(&self, env: &mut common::EnvPins, home: &Path, fleet: &Path) {
        env.set("SKEIN_HOME", home);
        env.set("SKEIN_FLEET_ROOT", fleet);
        let _seam =
            skein::place::seam::install(Box::new(|_: &[String]| Some(vec!["false".into()])));
        let repo = skein::repos::repo_for_box(self.name.as_str()).expect("web-main's repo");
        let manual = skein::place::Purpose::Manual;
        let why = skein::fleet::start_box(&self.name, &repo, "main", "true", manual)
            .expect_err("the stand-in fails every command");
        assert!(
            !why.contains("does not own") && !why.contains("archived"),
            "{why}"
        );
    }
}

impl Move {
    /// The whole move, from the old fleet's stop to the new one's claim. Answers the old one's id.
    fn moves(&self) -> String {
        self.send();
        let old_id = self.old_fleet_id();
        fs::create_dir_all(self.new_home.parent().unwrap()).unwrap();
        fs::rename(&self.old_home, &self.new_home).unwrap();
        self.receive_here();
        self.claim(&old_id);
        old_id
    }

    /// `skein migrate rollback` on the new fleet, and the volume back at the old one's path.
    fn rolls_back(&self, old_id: &str) {
        let rolled = Move::must(
            self.new_fleet_runs(&["migrate", "rollback", old_id]),
            "the rollback",
        );
        assert!(!rolled.contains("twice"), "{rolled}");
        fs::rename(&self.new_home, &self.old_home).unwrap();
    }
}

fn counts_usable() -> bool {
    if usable() && !have("jq") {
        skip("a box's tokens are counted with jq");
        return false;
    }
    usable()
}

/// **Each token is counted once when a move is rolled back** (SKEIN-2053). A box takes a turn on
/// the old fleet, one on the new fleet, and, after `skein migrate rollback`, one on the old fleet
/// again, all in one conversation, which is on the volume both fleets see. The new fleet's turn is
/// one its box never filed, as when its machine went down.
///
/// Fails if the old fleet counts the new fleet's turn again (drop the start's `take_counts`, or
/// `file_run`'s `leave_counts`), if that turn is counted nowhere (drop the rollback's `file_runs`),
/// or if a fleet with no work to set aside cannot be rolled back (drop the `create_dir_all` before
/// the rollback records its reading).
#[test]
fn a_rollback_counts_each_token_once() {
    if !counts_usable() {
        return;
    }
    let _guard = env_lock();
    let mv = Move::new("rollback");
    let talk = Talk::new(&mv);
    let mut env = env_pins();

    talk.turn(&mv.old_fleet, 10);
    talk.stops(&mut env, &mv.old_home, &mv.old_fleet);
    assert_eq!(talk.counted(&mv.old_home, &mv.old_fleet), [10]);
    let old_id = mv.moves();
    talk.turn(&mv.new_fleet, 200);
    assert_eq!(talk.counted(&mv.new_home, &mv.new_fleet), [10, 200]);
    mv.rolls_back(&old_id);

    talk.starts(&mut env, &mv.old_home, &mv.old_fleet);
    talk.turn(&mv.old_fleet, 3000);
    assert_eq!(
        talk.counted(&mv.old_home, &mv.old_fleet),
        [10, 200, 3000],
        "a turn was counted twice, or not at all"
    );
}

/// **And when the old fleet takes the volume back with `skein fleet-owner claim`, with no rollback**
/// (SKEIN-2060): the new fleet's box stopped, and nothing else ran there.
///
/// Fails if the new fleet's turn is counted again: a stop that leaves no count on the volume (drop
/// `file_run`'s `leave_counts`), or a start that does not read it.
#[test]
fn a_claim_back_without_a_rollback_counts_each_token_once() {
    if !counts_usable() {
        return;
    }
    let _guard = env_lock();
    let mv = Move::new("claimback");
    let talk = Talk::new(&mv);
    let mut env = env_pins();

    talk.turn(&mv.old_fleet, 10);
    talk.stops(&mut env, &mv.old_home, &mv.old_fleet);
    mv.moves();
    talk.turn(&mv.new_fleet, 200);
    talk.stops(&mut env, &mv.new_home, &mv.new_fleet);
    let new_id = fs::read_to_string(mv.new_fleet.join(".skein/fleet-id")).unwrap();
    fs::rename(&mv.new_home, &mv.old_home).unwrap();
    mv.claim_on_old(new_id.trim());

    talk.starts(&mut env, &mv.old_home, &mv.old_fleet);
    talk.turn(&mv.old_fleet, 3000);
    assert_eq!(
        talk.counted(&mv.old_home, &mv.old_fleet),
        [10, 200, 3000],
        "a turn was counted twice, or not at all"
    );
}

/// **And when a repo is moved on to another machine after a rollback, before its box has started**
/// (SKEIN-2060).
///
/// Fails if the count the rollback left does not reach the machine the repo goes to.
#[test]
fn a_repo_moved_on_after_a_rollback_counts_each_token_once() {
    if !counts_usable() {
        return;
    }
    let _guard = env_lock();
    let mv = Move::new("sendrepo");
    let talk = Talk::new(&mv);
    let mut env = env_pins();

    talk.turn(&mv.old_fleet, 10);
    talk.stops(&mut env, &mv.old_home, &mv.old_fleet);
    let old_id = mv.moves();
    talk.turn(&mv.new_fleet, 200);
    mv.rolls_back(&old_id);

    // The volume went back to its first path, as one carried between two machines does.
    Move::must(mv.old(&["repoint"]), "repoint");
    let packed = mv.base.join("out/web.bundle");
    let packed = packed.to_str().unwrap();
    Move::must(mv.old(&["send-repo", "web", packed, "--now"]), "send-repo");
    // The other machine: another home, and the same fleet path, empty.
    fs::rename(&mv.old_fleet, mv.base.join("left-behind")).unwrap();
    fs::create_dir_all(mv.old_fleet.join(".skein")).unwrap();
    let third = mv.base.join("third/.skein");
    write(&third.join("VERSION"), "1\n");
    Move::must(
        mv.skein(&third, &mv.old_fleet, None, &["receive-repo", packed]),
        "receive-repo",
    );
    env.set("SKEIN_HOME", &third);
    env.set("SKEIN_FLEET_ROOT", &mv.old_fleet);
    // What recording the arrival does to the row.
    skein::repos::update_repos(|repos| {
        repos[0].archived = false;
        repos[0].moving = None;
        Ok(())
    })
    .unwrap();

    talk.starts(&mut env, &third, &mv.old_fleet);
    talk.turn(&mv.old_fleet, 3000);
    assert_eq!(
        talk.counted(&third, &mv.old_fleet),
        [10, 200, 3000],
        "a turn was counted twice, or not at all"
    );
}

/// **And when the old fleet's box ended with its machine, so its last turn was never filed**
/// (SKEIN-2060): the move takes that turn with it, and the old fleet, after a rollback, does not
/// have it as well.
///
/// Fails if the turn is filed by both fleets: drop `file_runs` from `send --stop`.
#[test]
fn a_turn_not_filed_before_a_move_is_counted_once_after_a_rollback() {
    if !counts_usable() {
        return;
    }
    let _guard = env_lock();
    let mv = Move::new("unfiled");
    let talk = Talk::new(&mv);
    let mut env = env_pins();

    talk.turn(&mv.old_fleet, 10);
    let old_id = mv.moves();
    talk.turn(&mv.new_fleet, 200);
    mv.rolls_back(&old_id);

    talk.starts(&mut env, &mv.old_home, &mv.old_fleet);
    talk.turn(&mv.old_fleet, 3000);
    assert_eq!(
        talk.counted(&mv.old_home, &mv.old_fleet),
        [10, 200, 3000],
        "a turn was counted twice, or not at all"
    );
}

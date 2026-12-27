//! What a removed repo leaves is its own (SKEIN-2137): the real `skein` adds a repo, removes it and
//! adds one again, over two repositories that share a last path segment. No server and no box.

mod common;

use common::{have, roomy_disk, skip, Scratch};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const A: &str = "https://git.example.test/a/tools.git";
const B: &str = "https://git.example.test/b/tools.git";

struct Home {
    dir: Scratch,
}

impl Home {
    /// A home whose git reaches `A` and `B` in two repositories on this disk, each with one commit
    /// that says which it is.
    fn new(prefix: &str) -> Home {
        let dir = Scratch::temp(prefix);
        let fx = Home { dir };
        for owner in ["a", "b"] {
            let work = fx.at(&format!("work/{owner}"));
            fs::create_dir_all(&work).unwrap();
            fx.git(&work, &["init", "-q", "-b", "main"]);
            fx.git(
                &work,
                &[
                    "commit",
                    "-q",
                    "--allow-empty",
                    "-m",
                    &format!("from {owner}"),
                ],
            );
            let bare = fx.at(&format!("up/{owner}/tools.git"));
            fx.git(
                &work,
                &["clone", "-q", "--bare", ".", &bare.to_string_lossy()],
            );
        }
        let to = format!(
            "[url \"file://{}/\"]\n\tinsteadOf = https://git.example.test/\n",
            fx.at("up").display()
        );
        fs::write(fx.at("gitconfig"), to).unwrap();
        fx
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn home(&self, rel: &str) -> PathBuf {
        self.at("home").join(rel)
    }

    fn env<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        let bin = self.at("no-gh-login");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(self.at("home")).unwrap();
        common::write_executable(bin.join("gh"), "#!/bin/sh\nexit 1\n");
        let (disk, figures) = roomy_disk();
        let path = std::env::var("PATH").unwrap_or_default();
        command
            .env("SKEIN_HOME", self.at("home"))
            .env("SKEIN_FLEET_ROOT", self.at("fleet"))
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_GITHUB_API", "http://127.0.0.1:1")
            .env(disk, figures)
            .env("PATH", format!("{}:{path}", bin.display()))
            .env("GIT_CONFIG_GLOBAL", self.at("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@e")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@e")
            .env_remove("SKEIN_BOX")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .current_dir(self.dir.path())
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        let out = self.env(&mut command).current_dir(dir).args(args).output();
        let out = out.unwrap();
        assert!(out.status.success(), "git {args:?}: {}", said(&out));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn skein(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_skein"));
        self.env(&mut command).args(args).output().unwrap()
    }

    fn done(&self, args: &[&str]) -> String {
        let out = self.skein(args);
        assert!(out.status.success(), "skein {args:?}: {}", said(&out));
        said(&out)
    }

    /// What `skein` says as it refuses `args`, having changed nothing under its home.
    fn refused(&self, args: &[&str]) -> String {
        let before = self.files();
        let out = self.skein(args);
        assert!(!out.status.success(), "skein {args:?} was not refused");
        assert_eq!(self.files(), before, "skein {args:?} changed something");
        said(&out)
    }

    /// Every file under skein's home but the locks, with what is in it.
    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, into: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                match path.is_dir() {
                    true => walk(&path, into),
                    false if path.extension().is_some_and(|e| e == "lock") => {}
                    false => drop(into.insert(path.clone(), fs::read(&path).unwrap())),
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(&self.at("home"), &mut files);
        files
    }

    /// `A` added as `tools`, with something of its own in each place skein keeps for a repo, and
    /// removed.
    fn a_was_here(&self) {
        self.done(&["add", A]);
        for (rel, text) in OF_A {
            let path = self.home(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        self.done(&["remove", "tools", "--confirm", "tools"]);
    }

    /// The subject of the last commit on `main` in repo `id`'s mirror.
    fn mirrors(&self, id: &str) -> String {
        let mirror = self.home(&format!("repos/{id}/mirror"));
        self.git(&mirror, &["log", "-1", "--format=%s", "main"])
    }
}

const OF_A: [(&str, &str); 4] = [
    ("repos/tools/store/data/memory/a.md", "a's memory\n"),
    ("repos/tools/store/shared-home/a.txt", "a's shared file\n"),
    ("rules/tools.jsonl", "{\"rule\":\"a's\"}\n"),
    ("memory-history/tools/HEAD", "ref: refs/heads/main\n"),
];

fn said(out: &Output) -> String {
    let (o, e) = (&out.stdout, &out.stderr);
    format!(
        "{}{}",
        String::from_utf8_lossy(o),
        String::from_utf8_lossy(e)
    )
}

/// The arguments of the `skein` command a refusal ends with, as a shell reads them.
fn command_in(said: &str) -> Vec<String> {
    let line = said.lines().find_map(|line| line.strip_prefix("    "));
    let line = line.unwrap_or_else(|| panic!("no command on its own line: {said}"));
    let (_, args) = line.split_once(" skein ").expect("a skein command");
    let words = format!("printf '%s\\n' {args}");
    let out = Command::new("sh").args(["-c", &words]).output().unwrap();
    let words = String::from_utf8(out.stdout).unwrap();
    words.lines().map(String::from).collect()
}

/// **Another repository under a removed one's id is refused, and the command the refusal gives adds
/// it with nothing of the other's.**
///
/// What fails it: `id_collision` asking only the registered repos. `b` is then added as `tools`,
/// with `a`'s mirror, memory, shared files and rules.
#[test]
fn another_repo_is_not_added_under_a_removed_ones_id() {
    if !have("git") {
        return skip("the repos added are git's");
    }
    let fx = Home::new("skein-removed-other");
    fx.a_was_here();

    let why = fx.refused(&["add", B]);
    for part in [A, B, "\"tools\"", "Nothing was changed"] {
        assert!(why.contains(part), "the refusal does not say {part}: {why}");
    }
    let command = command_in(&why);
    assert_eq!(command, ["add", B, "--id", "tools-2"], "{why}");
    fx.done(&command.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(fx.mirrors("tools-2"), "from b");
    let memory = fs::read_dir(fx.home("repos/tools-2/store/data/memory")).unwrap();
    assert_eq!(memory.count(), 0, "b starts with a memory");

    // An id one removed repo has is not suggested for another.
    fx.done(&["remove", "tools-2", "--confirm", "tools-2"]);
    let third = "https://git.example.test/c/tools.git";
    let command = command_in(&fx.refused(&["add", third]));
    assert_eq!(command, ["add", third, "--id", "tools-3"]);
}

/// **The same repository added again finds all it left, however its address is spelled.**
///
/// What fails it: `same_remote` comparing addresses as typed.
#[test]
fn the_same_repo_added_again_finds_its_files_however_it_is_spelled() {
    if !have("git") {
        return skip("the repos added are git's");
    }
    let fx = Home::new("skein-removed-same");
    fx.a_was_here();
    for spelled in [
        A,
        "https://git.example.test/a/tools",
        "https://git.example.test/a/tools/",
        "https://Git.Example.Test/a/tools.git",
        "https://git.example.test:443/a/tools.git",
        "http://git.example.test/a/tools.git",
        "https://someone@git.example.test/a/tools.git",
    ] {
        fx.done(&["add", spelled]);
        assert_eq!(fx.mirrors("tools"), "from a", "{spelled}");
        for (rel, text) in OF_A {
            let now = fs::read_to_string(fx.home(rel)).unwrap_or_default();
            assert_eq!(now, text, "{rel}, added again as {spelled}");
        }
        let origin = ["config", "remote.origin.url"];
        let origin = fx.git(&fx.home("repos/tools/mirror"), &origin);
        assert_eq!(origin, spelled, "the mirror fetches from another spelling");
        fx.done(&["remove", "tools", "--confirm", "tools"]);
    }
}

/// **Files that do not say whose they are are not taken silently, and the command in the refusal
/// says it.** The mirror is what says it, so it is the thing gone here.
///
/// What fails it: `holder` answering that the id is free when there is no mirror; or the command
/// making something the add does not read.
#[test]
fn files_of_nobody_knows_whose_are_refused_until_somebody_says() {
    if !have("git") {
        return skip("the repos added are git's");
    }
    let fx = Home::new("skein-removed-unsaid");
    fx.a_was_here();
    fs::remove_dir_all(fx.home("repos/tools/mirror")).unwrap();

    let why = fx.refused(&["add", A]);
    assert!(
        why.contains("nothing says which repository it was")
            && why.contains(&fx.home("repos/tools/store").display().to_string()),
        "{why}"
    );
    assert_eq!(command_in(&why), ["add", A, "--id", "tools-2"]);

    let says = why.split('`').nth(1).expect("the command that says whose");
    let mut sh = Command::new("sh");
    let out = fx.env(&mut sh).args(["-c", says]).output().unwrap();
    assert!(out.status.success(), "{says}: {}", said(&out));
    fx.refused(&["add", B]);
    fx.done(&["add", A]);
    fx.git(&fx.home("repos/tools/mirror"), &["fetch", "-q", "origin"]);
    assert_eq!(fx.mirrors("tools"), "from a");
    let memory = fs::read_to_string(fx.home(OF_A[0].0)).unwrap();
    assert_eq!(memory, OF_A[0].1);
}

/// **A repo with a remote and one that lives only on this machine do not take each other's files.**
///
/// What fails it: `holder` not looking for a master copy, or `name_collision` not looking at the
/// files of a removed repo.
#[test]
fn a_repo_of_this_machine_only_and_one_with_a_remote_are_told_apart() {
    if !have("git") {
        return skip("the repos added are git's");
    }
    let fx = Home::new("skein-removed-local");
    fx.a_was_here();
    let why = fx.refused(&["add", "--local", "tools"]);
    assert!(why.contains(A) && why.contains("such as tools-2"), "{why}");

    fx.done(&["add", "--local", "notes"]);
    fx.done(&["remove", "notes", "--confirm", "notes"]);
    let why = fx.refused(&["add", A, "--id", "notes"]);
    assert!(why.contains("lives only on this machine"), "{why}");
    fx.done(&["add", "--local", "notes"]);
    fx.done(&["remove", "notes", "--confirm", "notes"]);

    // The volume seen at another path, as after a move to another kind of fleet: the mirror names
    // the master copy where it was.
    let mirror = fx.home("repos/notes/mirror");
    let was = "/srv/skein-before/repos/notes/master";
    fx.git(&mirror, &["remote", "set-url", "origin", was]);
    fx.done(&["add", "--local", "notes"]);
    let now = fx.git(&mirror, &["config", "remote.origin.url"]);
    assert_eq!(Path::new(&now), fx.home("repos/notes/master"));
}

/// **An add that failed holds the id against nobody**: not one that fails now, nor one that failed
/// under an older skein, which made the store before it cloned.
///
/// What fails it: the store made before the clone; or `store_is_used` counting skein's own files.
#[test]
fn an_add_that_failed_leaves_the_id_free() {
    if !have("git") {
        return skip("the repos added are git's");
    }
    let fx = Home::new("skein-removed-failed");
    let gone = "https://git.example.test/gone/tools.git";
    let out = fx.skein(&["add", gone]);
    assert!(!out.status.success());
    assert!(!fx.home("repos/tools/store").exists(), "a store was left");
    fx.done(&["add", A, "--id", "made"]);
    fx.done(&["remove", "made", "--confirm", "made"]);
    fs::create_dir_all(fx.home("repos/tools")).unwrap();
    fs::rename(fx.home("repos/made/store"), fx.home("repos/tools/store")).unwrap();
    fx.done(&["add", B]);
    assert_eq!(fx.mirrors("tools"), "from b");
}

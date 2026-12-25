//! What makes cargo run `build.rs` again: it stamps the revision, so it must run for a new commit,
//! and nothing else is worth compiling the crate for (SKEIN-2080).

mod common;

use common::Scratch;
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// **In a linked worktree on a branch, a build with nothing changed compiles nothing, and a commit
/// is still stamped.**
///
/// The shipped `build.rs`, run by cargo over a crate of one line. What would make it fail: watching
/// the branch's file in the worktree's own git directory, where it is not (every build compiles);
/// the script writing the index it watches (the second one does); or no path a commit writes being
/// watched (the last one does not, and keeps the old revision). The packed branch is the same
/// question for a ref that has no file at all.
#[test]
fn a_build_in_a_linked_worktree_compiles_only_when_something_changed() {
    let scratch = Scratch::exec("skein-build-stamp");
    let main = scratch.join("main");
    std::fs::create_dir_all(main.join("src/web/vendor")).unwrap();
    let manifest = env!("CARGO_MANIFEST_DIR");
    std::fs::write(
        main.join("build.rs"),
        std::fs::read(Path::new(manifest).join("build.rs")).unwrap(),
    )
    .unwrap();
    for (file, body) in [
        (
            "Cargo.toml",
            "[package]\nname = \"stamped\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[workspace]\n",
        ),
        (
            "src/lib.rs",
            "pub const REVISION: &str = env!(\"SKEIN_BUILD_REVISION\");\n",
        ),
        ("src/web/vendor/a.js", "//\n"),
    ] {
        std::fs::write(main.join(file), body).unwrap();
    }
    git(&main, &["init", "-q"]);
    git(&main, &["add", "."]);
    git(&main, &["commit", "-qm", "one"]);
    let linked = scratch.join("linked");
    let at = linked.to_string_lossy().into_owned();
    git(&main, &["worktree", "add", "-q", "-b", "topic/x", &at]);

    let compiles = || {
        let out = Command::new(env!("CARGO"))
            .args(["build", "--offline"])
            .current_dir(&linked)
            .env("CARGO_TARGET_DIR", scratch.join("target"))
            // Its words are read below, and CI asks for them coloured.
            .env("CARGO_TERM_COLOR", "never")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("cargo runs");
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{said}");
        said.contains("Compiling stamped")
    };
    assert!(compiles(), "the first build compiled nothing");
    assert!(!compiles(), "a build with nothing changed compiled again");
    git(&linked, &["commit", "-q", "--allow-empty", "-m", "two"]);
    assert!(compiles(), "a new commit was not stamped");
    git(&linked, &["pack-refs", "--all"]);
    compiles();
    assert!(!compiles(), "a packed branch is compiled at every build");
    git(&linked, &["commit", "-q", "--allow-empty", "-m", "three"]);
    assert!(compiles(), "a commit on a packed branch was not stamped");
}

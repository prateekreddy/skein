//! `tools/own-test.sh`'s question "which checkouts was this binary compiled in?" (SKEIN-1976).
//!
//! Lanes share one target directory, so `own-test.sh` copies a lane's test binaries only if every
//! one was compiled in that lane's own worktree, read off the paths in its debug info. It once read
//! `…/.worktrees/rb-boxspec14` followed by an unrelated `src` literal as a second worktree,
//! `rb-boxspec14src`, and refused the lane's own binary as built over by another lane. These run the
//! script's `--whose` against a real git checkout with three real worktrees and a planted file.
//!
//! **What would make them fail**: the name's boundary dropped from `whose` (`rb-lane` then `src:`
//! reads as the real worktree `rb-lanesrc`); the worktree check dropped (`rb-lanesrcx`, glued but
//! ending at a NUL, is reported); the boundary or the check made so strict that a real second
//! worktree is no longer reported (the second test).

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

/// A main checkout with lane worktrees under `.worktrees/`: `rb-lane`, `rb-other`, and `rb-lanesrc`,
/// whose name is `rb-lane` with the literal glued on, so the worktree check alone cannot tell a
/// glued literal from it and only the name's boundary can.
///
/// Each test makes its own: a scratch directory is named by its prefix and the process, so the two
/// tests here, run at once in one process, would otherwise share one.
fn checkout(dir: Scratch) -> (Scratch, std::path::PathBuf) {
    let main = dir.join("tree");
    std::fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q", "-b", "master"]);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "first"]);
    for lane in ["rb-lane", "rb-other", "rb-lanesrc"] {
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                lane,
                &format!(".worktrees/{lane}"),
            ],
        );
    }
    // git may answer with the directory resolved, so the paths planted are the ones it lists.
    let main = main.canonicalize().unwrap();
    (dir, main)
}

/// What `own-test.sh --whose` says of a file holding `bytes`, run from the lane's worktree.
fn whose(main: &Path, bytes: &[u8]) -> Vec<String> {
    let file = main.join("binary");
    std::fs::write(&file, bytes).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/own-test.sh");
    let out = Command::new("bash")
        .arg(script)
        .arg("--whose")
        .arg(&file)
        .current_dir(main.join(".worktrees/rb-lane"))
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("own-test.sh runs");
    assert!(
        out.status.success(),
        "own-test.sh --whose: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn a_worktree_path_followed_by_a_literal_is_that_worktree_alone() {
    let (_dir, main) = checkout(Scratch::temp("skein-owntest-glued"));
    let lane = format!("{}/.worktrees/rb-lane", main.display());
    // rustc's working directory, NUL-terminated as debug info holds it; then the same path with an
    // unrelated literal laid down right after it: `src:` spells a real worktree's name up to a
    // character no name holds, which only the boundary refuses.
    let bytes = format!("\0{lane}\0junk{lane}src:12\0{lane}srcx\0{lane}");
    assert_eq!(
        whose(&main, bytes.as_bytes()),
        vec![lane.clone()],
        "a path glued to a literal was read as another worktree"
    );
}

#[test]
fn a_second_real_worktree_is_still_named() {
    let (_dir, main) = checkout(Scratch::temp("skein-owntest-second"));
    let lane = format!("{}/.worktrees/rb-lane", main.display());
    let other = format!("{}/.worktrees/rb-other", main.display());
    let bytes = format!("\0{lane}\0{other}/src/lib.rs\0");
    assert_eq!(
        whose(&main, bytes.as_bytes()),
        vec![lane, other],
        "a binary another worktree had a hand in was taken for this lane's alone"
    );
}

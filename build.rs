//! Turn `src/web/vendor/` into a table the binary can serve, so nothing has one route per file.
//!
//! Four vendored scripts became four `include_str!` constants and four handlers, and a build step
//! produces a directory whose file *names* carry content hashes — so neither the count nor the names
//! are known when the code is written. A table generated from the directory is the only shape that
//! serves both, and it keeps the property the hand-written constants had: skein is one binary that
//! cannot be half-upgraded.
//!
//! Bytes, not strings. A stylesheet is text and a font is not, and `include_str!` is a decision that
//! the asset layer is text-only — which it stops being the moment a build emits one image.

//! It also stamps the revision the binary was built from (`SKEIN_BUILD_REVISION`), because
//! `--version`, `/api/health` and `skein doctor` all need to answer "which build is this?" — a
//! question that cost real time twice while every surface could only say `0.1.0`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The abbreviated commit id, with `-dirty` when the tree has edits, or `None` when git (or the
/// checkout) is absent.
///
/// `--exclude=*` keeps every tag out of the answer. Without it, `git describe` names a tagged
/// commit by its tag, so a release built from `v0.2.0` called itself "v0.2.0", which names no
/// build and is not what `--version`'s readers and `tests/ui/restart.mjs` compare.
///
/// The `-dirty` marker matters as much as the sha: a binary built from an edited tree is the other
/// thing that looks like a clean deploy and is not.
///
/// Asked of `status` and not of `describe --dirty`, which writes the index as it reads it:
/// [`stamp_revision`] watches the index, so the build after it would build everything again.
fn git_revision() -> Option<String> {
    let rev = git(&["describe", "--always", "--exclude=*"]).filter(|rev| !rev.is_empty())?;
    let edits = git(&[
        "--no-optional-locks",
        "status",
        "--porcelain",
        "--untracked-files=no",
    ])?;
    Some(match edits.is_empty() {
        true => rev,
        false => format!("{rev}-dirty"),
    })
}

/// What git printed for `args`, or `None` when it could not answer.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
    out.status.success().then_some(said)
}

/// Where git keeps `name` for this checkout. Asked of git rather than joined onto its directory,
/// because a linked worktree has a HEAD and an index of its own and shares its branches with the
/// repository it came from (SKEIN-2080).
fn git_path(name: &str) -> Option<PathBuf> {
    git(&["rev-parse", "--git-path", name]).map(PathBuf::from)
}

/// Stamp `SKEIN_BUILD_REVISION`, and watch the things that change its answer.
///
/// Cargo only reruns a build script for paths it was told about, so without these lines the stamp
/// freezes at whatever was true the last time `src/web/vendor` changed: a new commit, a branch
/// switch, or an edit that makes the tree dirty would all ship under the old revision — which is
/// the exact lie this stamp exists to end.
fn stamp_revision() {
    // HEAD is usually one indirection away from the commit: follow it to the current ref, so a
    // commit on the same branch (which rewrites the ref, not HEAD) restamps too. HEAD's log is
    // written by every commit and switch, and `packed-refs` holds a ref that has no file. `index`
    // is one of the two inputs of `-dirty`; the tree it is compared against is `src`, a directory
    // watch, which cargo walks: cheap next to the compile this rerun sits beside.
    let head = git_path("HEAD");
    let on = head
        .as_deref()
        .and_then(|p| std::fs::read_to_string(p).ok());
    let reference = on.as_deref().and_then(|body| body.strip_prefix("ref: "));
    let watched = [
        head.clone(),
        git_path("logs/HEAD"),
        git_path("index"),
        git_path("packed-refs"),
        reference.and_then(|name| git_path(name.trim())),
    ];
    for path in watched.into_iter().flatten() {
        // Only one that is there: cargo reads a watched file it cannot find as changed, and builds
        // the crate again every time.
        if path.exists() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    if head.is_some() {
        println!("cargo:rerun-if-changed=src");
    }
    // "unknown" and never the package version: 0.1.0 masquerading as a revision is the state this
    // stamp exists to end, and an honest "unknown" at least says the question was not answered.
    let rev = git_revision().unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=SKEIN_BUILD_REVISION={rev}");
}

fn main() {
    stamp_revision();

    let dir = Path::new("src/web/vendor");
    // Without this, adding a file to the directory does not rebuild the table that lists it — the
    // asset would simply not exist, with nothing said.
    println!("cargo:rerun-if-changed={}", dir.display());

    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    // Sorted, so the generated file is the same for the same directory and a rebuild is not a diff.
    names.sort();

    let mut out = String::from(
        "// Generated by build.rs from src/web/vendor. Do not edit.\n\
         pub static EMBEDDED: &[(&str, &[u8])] = &[\n",
    );
    for name in &names {
        println!("cargo:rerun-if-changed={}", dir.join(name).display());
        let path = std::fs::canonicalize(dir.join(name)).expect("canonicalize an asset");
        writeln!(
            out,
            "    ({name:?}, include_bytes!({:?})),",
            path.to_string_lossy()
        )
        .unwrap();
    }
    out.push_str("];\n");

    let target = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("assets.rs");
    std::fs::write(&target, out).unwrap_or_else(|e| panic!("write {}: {e}", target.display()));
}

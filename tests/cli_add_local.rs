//! `skein add --local`: a repo that lives only on this machine, added from the command line by the
//! real binary, through the function the cockpit's add dialog calls (SKEIN-1674). Every path it
//! reads is pinned to a scratch directory.

mod common;

use common::{roomy_disk, Scratch};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

fn skein(home: &Path, args: &[&str]) -> Output {
    let bin = home.join("no-gh-login");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("gh"), "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(bin.join("gh"), fs::Permissions::from_mode(0o755)).unwrap();
    let (disk, figures) = roomy_disk();
    Command::new(env!("CARGO_BIN_EXE_skein"))
        .args(args)
        .env("SKEIN_HOME", home)
        .env("SKEIN_FLEET_ROOT", home.join("fleet"))
        .env(disk, figures)
        .env(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("SKEIN_BOX")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .current_dir(home)
        .output()
        .unwrap()
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The ids in the registry, and whether each lives only on this machine.
fn registered(home: &Path) -> Vec<(String, bool)> {
    let text = fs::read_to_string(home.join("repos.json")).unwrap_or_else(|_| "[]".into());
    let repos: Vec<serde_json::Value> = serde_json::from_str(&text).unwrap();
    repos
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap_or_default().to_string(),
                r["machine_only"].as_bool().unwrap_or(false),
            )
        })
        .collect()
}

/// What `git config --file` reads for `key` in the bare repository `at`.
fn config(at: &Path, key: &str) -> String {
    let out = Command::new("git")
        .arg("config")
        .arg("--file")
        .arg(at.join("config"))
        .arg(key)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// **`skein add --local <name>` adds a repo that lives only on this machine, with a master copy
/// that refuses a forced push, and refuses what such a repo cannot have** (SKEIN-1674).
///
/// The same refusals the cockpit's dialog gets come back here, because it is the same function: a
/// name already taken, and a "copy" of something that is not a git URL. A flag such a repo has no
/// use for is refused before anything is written, as the route refuses every field beside `local`.
///
/// # What was planted and watched to fail it
///
///   * The `--local` arm taken out of the dispatch: the add reads `--local` as a git URL, fails,
///     and nothing is registered.
///   * `guard_master_copy` not called when the master copy is made: the master copy's
///     `receive.denyNonFastForwards` and `receive.denyDeletes` are unset.
///   * The flag check dropped: `--store` is accepted and ignored, and `elsewhere` is added.
#[test]
fn skein_add_local_makes_a_guarded_master_copy_and_refuses_what_such_a_repo_cannot_have() {
    let scratch = Scratch::temp("skein-cli-add-local");
    let home = scratch.path().join("home");
    fs::create_dir_all(&home).unwrap();

    let out = skein(&home, &["add", "--local", "notes"]);
    assert!(out.status.success(), "skein add --local: {}", said(&out));
    assert!(
        said(&out).contains("lives only on this machine"),
        "{}",
        said(&out)
    );
    assert_eq!(registered(&home), [("notes".to_string(), true)]);
    let master = home.join("repos/notes/master");
    assert!(
        master.join("HEAD").is_file(),
        "no master copy at {master:?}"
    );
    assert_eq!(
        (
            config(&master, "receive.denyNonFastForwards"),
            config(&master, "receive.denyDeletes")
        ),
        ("true".to_string(), "true".to_string()),
        "the master copy made from the command line takes a forced push"
    );

    let again = skein(&home, &["add", "--local", "notes"]);
    assert!(!again.status.success());
    assert!(said(&again).contains("already"), "{}", said(&again));

    let store = skein(
        &home,
        &["add", "--local", "elsewhere", "--store", "/var/tmp/x"],
    );
    assert!(!store.status.success());
    assert!(said(&store).contains("\"--store\""), "{}", said(&store));

    let copy = skein(&home, &["add", "--local", "copied", "--copy", "/var/tmp/x"]);
    assert!(!copy.status.success());
    assert!(said(&copy).contains("is not a git URL"), "{}", said(&copy));

    let nameless = skein(&home, &["add", "--local"]);
    assert!(!nameless.status.success());
    assert!(
        said(&nameless).contains("skein add --local <name>"),
        "{}",
        said(&nameless)
    );

    assert_eq!(
        registered(&home),
        [("notes".to_string(), true)],
        "a refused add registered something"
    );
}

/// **`skein start --help`, and any argument that is not a box name, writes no start record**
/// (SKEIN-1919). The owner's `starts/` held a `--help.err`, from a skein that took `--help` for a
/// box, failed to start it, and kept the reason where a reconnect would read it. Here for the same
/// reason as the test above: the real binary, with every path it reads pinned.
///
/// What would make it fail: a box name check that lets a leading `-` (or a `/`, or a leading `.`)
/// through, so the start goes on to fail and `settle_start` records why under that name.
#[test]
fn skein_start_with_no_box_name_writes_no_start_record() {
    let scratch = Scratch::temp("skein-cli-start-args");
    let home = &scratch.path().join("home");
    fs::create_dir_all(home).unwrap();
    for verb in ["start", "restart"] {
        for arg in ["--help", "-h", "../x", ".hidden"] {
            let out = skein(home, &[verb, arg]);
            assert!(
                !out.status.success(),
                "`skein {verb} {arg}` succeeded: {}",
                said(&out)
            );
            let left: Vec<String> = fs::read_dir(home.join("starts"))
                .map(|dir| {
                    dir.flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            assert!(
                left.is_empty(),
                "`skein {verb} {arg}` left start records {left:?}: {}",
                said(&out)
            );
        }
    }
}

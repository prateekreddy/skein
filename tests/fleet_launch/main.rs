//! The whole shared-sandbox launch, end to end, on this machine.
//!
//! skein runs inside the fleet sandbox, and a fleet-scope command crosses into a box with `nsenter`
//! alone — there is no `sbx` hop (9545e959, b71e3404). A sandbox is a Linux machine with `bwrap`,
//! `tmux` and `git`, and so is the machine running this test, so with `$SKEIN_FLEET_ROOT` pinned at
//! a scratch tree the whole path is genuinely exercised: a real clone from a real remote, a real
//! bwrap namespace, a real tmux server, real `nsenter` re-entry.
//!
//! What this deliberately does NOT cover is `sbx` itself — whether the flags are spelled right, and
//! where a workspace mount lands. Only the warden runs `sbx`, and both were verified by hand against
//! a real sandbox instead (see `fleet::create_argv` and `fleet::fleet_workspace`), because no fake
//! can answer them.
//!
//! Skipped rather than failed where the substrate is absent: this suite is about skein's logic, and
//! a machine without `bwrap` cannot host a box at all.
//!
//! ## Layout
//!
//! This file is the crate root cargo builds as the `fleet_launch` test binary: the remote and fleet
//! names, and the `mod` of each file beside it. Each of those holds one question and its tests;
//! `use <file>::*` below lets a helper one file defines reach another.

#[path = "../common/mod.rs"]
mod common;

use common::{bwrap_works, env_lock, env_pins, have, landlock_scopes, skip, Scratch};
use skein::config::{load_config, save_config, Config};
use skein::fleet::{
    anchor_from_launch, box_root, box_session_path, box_sock, clone_script, ensure_box_session,
    fleet_liveness, forget_fleet_liveness, heal_fleet, install_launcher, provision_script,
    server_tmux_sock_in, session_script, start_box,
};
use skein::kit::ensure_store;
use skein::place::{
    forget_place, place_of, record_place, sandbox_itself, shared_record, PlaceRecord,
};
use skein::probes::ensure_probe_in;
use skein::repos::{branch_of, save_repos, Repo};
use skein::sandbox::{destroy_box, stop_box};
use std::fs;
use std::path::{Path, PathBuf};

/// **A box that has just been started has nothing to restart for, and what its record says it was
/// started with is what its session has** (SKEIN-1518). Asked after each way a box is started.
///
/// What would make it fail: that start not keeping its spec; a spec it keeps that is not the one it
/// ran, so a fresh box asks to be restarted; or `BoxSpec::environment` working a value out other
/// than the session does. The Rust toolchain's names are left out of that half: this fleet has
/// none, which the record cannot know.
fn starts_as_recorded(name: &str) {
    let record = skein::place::shared_record(name).expect("the box is placed");
    let born = record.born.as_ref().expect("the start kept its spec");
    assert_eq!(
        skein::fleet::why_cover_is_stale(name, &record),
        Vec::<&str>::new(),
        "a box that has just started asks to be restarted"
    );
    let session: std::collections::BTreeMap<String, String> =
        fs::read(format!("/proc/{}/environ", record.ns_pid))
            .expect("the session's environment")
            .split(|b| *b == 0)
            .filter_map(|e| {
                let (k, v) = std::str::from_utf8(e).ok()?.split_once('=')?;
                Some((k.to_string(), v.to_string()))
            })
            .collect();
    let toolchain = |k: &str| k.starts_with("RUSTUP_") || k.starts_with("CARGO_");
    let differs: Vec<_> = born
        .environment
        .iter()
        .filter(|(k, v)| !toolchain(k) && session.get(*k) != Some(*v))
        .map(|(k, v)| (k, v, session.get(k)))
        .collect();
    assert!(
        differs.is_empty(),
        "the record says the session was given what it has not: {differs:?}"
    );
}

/// Box `name`'s host state directory, as a string the way these tests compare and format it:
/// `state::boxes::of_box` under the pinned skein home.
fn box_state(name: &skein::util::Name) -> String {
    skein::state::boxes::of_box(&skein::config::skein_home(), name.as_str())
        .display()
        .to_string()
}
use std::process::Command;
use std::time::{Duration, Instant};

const FLEET: &str = "test-fleet";
const BOX: &str = "web-main";

fn sh(script: &str) -> String {
    let out = Command::new("bash")
        .arg("-lc")
        .arg(script)
        .output()
        .expect("bash");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// **A fleet that has Claude Code rolled out**, under the pinned `$SKEIN_HOME` and
/// `$SKEIN_FLEET_ROOT`, so a start goes past `versions::ensure_claude` without fetching anything
/// onto this machine (SKEIN-1382; the substrate's npm install it replaced did that once). The entry
/// is the fixture prefix `versions::stage_cli` publishes, laid out as npm lays one out, because a
/// start hands over only an entry a box can be given (`versions::cli_is_bindable`, SKEIN-1967): an
/// empty directory reads as no rollout, and the start would go and fetch one. The box runs the
/// fixture's agent, which is all a test about something else needs.
fn plant_claude_rollout() {
    plant_claude_that("");
}

/// [`plant_claude_rollout`], with an agent that goes on to run `then`.
fn plant_claude_that(then: &str) {
    use skein::fleet::versions;
    let home = skein::config::skein_home();
    fs::create_dir_all(&home).unwrap();
    let entry =
        self::versions::stage_cli_that(&home, "claude", versions::CLAUDE_CODE_PIN.trim(), then);
    let mut r = versions::rollouts();
    r.current.insert(
        "claude".into(),
        versions::Rolled {
            entry,
            previous: None,
            at: 0,
        },
    );
    fs::write(home.join("versions.json"), serde_json::to_vec(&r).unwrap()).unwrap();
}

/// A bare repo with one commit on `main`, standing in for the remote a box clones from.
fn write_remote(root: &Path) -> String {
    let remote = root.join("remote.git");
    let seed = root.join("seed");
    let git = "git -c user.email=t@example.com -c user.name=test -c init.defaultBranch=main";
    sh(&format!(
        "set -e; git init --bare -q -b main {r}; {git} init -q {s}; \
         cd {s}; echo hello > README.md; {git} add -A; {git} commit -qm seed; \
         {git} remote add origin {r}; {git} push -q origin main",
        r = remote.display(),
        s = seed.display(),
        git = git
    ));
    remote.to_string_lossy().into_owned()
}

mod anchor;
mod beforelaunch;
mod boxshims;
mod browsers;
mod carried;
mod crosscg;
mod crossprofile;
mod dockershim;
mod environment;
mod fixture;
mod ghbroker;
mod homes;
mod insession;
mod lifecycle;
mod onboarding;
mod oneceiling;
mod realbox;
mod repotools;
mod sessionpath;
mod shellenv;
mod sigscope;
mod sshagent;
mod start;
mod sudo;
mod swapped;
mod telemetry;
mod tokencover;
mod trust;
mod unscoped;
mod versions;
mod visiting;

use environment::with_launch_env;
use fixture::*;
use lifecycle::*;
use onboarding::*;
use trust::*;

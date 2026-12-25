//! A fixture Claude Code in a fixture fleet's depot, for a test that starts a real box: nothing is
//! downloaded (docs/decisions/tests-never-reach-a-live-fleet.md).

use skein::fleet::depot;
use skein::fleet::versions::{self, AGENT_CLI};
use std::fs;
use std::path::Path;

/// One package in an npm prefix laid out as npm lays one out: the package under
/// `lib/node_modules`, and its command in `bin` as a relative link into it.
pub fn npm_package(prefix: &Path, package: &str, file: &str, command: &str, says: &str) {
    let dir = prefix.join("lib/node_modules").join(package);
    let at = dir.join(file);
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    super::write_executable(&at, format!("#!/bin/sh\n{says}\n"));
    fs::create_dir_all(prefix.join("bin")).unwrap();
    std::os::unix::fs::symlink(
        format!("../lib/node_modules/{package}/{file}"),
        prefix.join("bin").join(command),
    )
    .unwrap();
}

/// Publish a fixture CLI version, as `fleet_launch`'s `publish_cli` does, without testing it.
pub fn stage_cli(root: &Path, runtime: &str, version: &str) -> String {
    stage_cli_that(root, runtime, version, "")
}

/// [`stage_cli`], for a CLI that goes on to run `then` once it has said its version.
pub fn stage_cli_that(root: &Path, runtime: &str, version: &str, then: &str) -> String {
    let entry = format!("{runtime}@{version}");
    let out = root.join(format!("staged-{entry}"));
    assert_eq!(runtime, "claude", "skein manages one CLI");
    let (package, file, says) = (
        "@anthropic-ai/claude-code",
        "bin/claude.exe",
        format!("{version} (Claude Code)"),
    );
    npm_package(
        &out.join(&entry),
        package,
        file,
        runtime,
        &format!("echo '{says}'\n{then}"),
    );
    let staged = depot::verify(&out, &AGENT_CLI).expect("a fixture prefix passes the check");
    depot::publish(&out, &depot::kind_dir(&AGENT_CLI), &staged).expect("published");
    entry
}

/// **A fleet that has Claude Code rolled out**, under the pinned `$SKEIN_HOME` and
/// `$SKEIN_FLEET_ROOT`, so a start goes past `versions::ensure_claude` without fetching anything
/// onto this machine (SKEIN-1382; the substrate's npm install it replaced did that once). The entry
/// is the fixture prefix [`stage_cli`] publishes, laid out as npm lays one out, because a
/// start hands over only an entry a box can be given (`versions::cli_is_bindable`, SKEIN-1967): an
/// empty directory reads as no rollout, and the start would go and fetch one. The box runs the
/// fixture's agent, which is all a test about something else needs.
pub fn plant_claude_rollout() {
    plant_claude_that("");
}

/// [`plant_claude_rollout`], with an agent that goes on to run `then`.
pub fn plant_claude_that(then: &str) {
    let home = skein::config::skein_home();
    fs::create_dir_all(&home).unwrap();
    let entry = stage_cli_that(&home, "claude", versions::CLAUDE_CODE_PIN.trim(), then);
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

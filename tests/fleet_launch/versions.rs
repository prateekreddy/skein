//! The agent CLIs and Rust toolchains a box runs: known versions from the fleet's depot, read-only
//! in every box, recorded at start, and moved onto a rollout only when the box is idle
//! (SKEIN-1372). Every CLI and toolchain here is a fixture tree; nothing is downloaded
//! (docs/decisions/tests-never-reach-a-live-fleet.md).

use super::*;
use skein::fleet::depot;
use skein::fleet::versions::{self, AGENT_CLI, RUST_TOOLCHAIN, TYPESCRIPT};

/// Pin a fixture fleet with the launcher installed, and a fixture npm prefix standing for the
/// sandbox's own: one package of its own (`other`), and a `claude` of the sandbox's.
fn versions_fleet(what: &str) -> (Scratch, PathBuf, common::EnvPins) {
    let root = scratch_named(what);
    let sandbox_home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh and the kit");
    plant_plugin_check(&root);
    let prefix = root.join("npm-prefix");
    npm_package(
        &prefix,
        "other",
        "run.sh",
        "other",
        "echo other-from-the-sandbox",
    );
    npm_package(
        &prefix,
        "@anthropic-ai/claude-code",
        "bin/claude.exe",
        "claude",
        "echo '0.0.1 (the sandbox own)'",
    );
    (root, prefix, pins)
}

/// One package in an npm prefix laid out as npm lays one out: the package under
/// `lib/node_modules`, and its command in `bin` as a relative link into it.
fn npm_package(prefix: &Path, package: &str, file: &str, command: &str, says: &str) {
    let dir = prefix.join("lib/node_modules").join(package);
    let at = dir.join(file);
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    crate::common::write_executable(&at, format!("#!/bin/sh\n{says}\n"));
    fs::create_dir_all(prefix.join("bin")).unwrap();
    std::os::unix::fs::symlink(
        format!("../lib/node_modules/{package}/{file}"),
        prefix.join("bin").join(command),
    )
    .unwrap();
}

/// Publish a fixture CLI version into the depot the way a fill does after its check, test it
/// through the real check namespace, and return its entry name. Its binary answers `--version` the
/// way the real one does: `<version> (Claude Code)`.
fn publish_cli(root: &Path, runtime: &str, version: &str) -> String {
    let entry = stage_cli(root, runtime, version);
    let tested = versions::test_cli(FLEET, &entry).expect("the entry is tested");
    assert!(
        tested.ok,
        "the fixture {entry} failed its own test: {tested:?}"
    );
    entry
}

/// Publish a fixture CLI version, as [`publish_cli`] does, without testing it.
pub(super) fn stage_cli(root: &Path, runtime: &str, version: &str) -> String {
    stage_cli_that(root, runtime, version, "")
}

/// [`stage_cli`], for a CLI that goes on to run `then` once it has said its version.
pub(super) fn stage_cli_that(root: &Path, runtime: &str, version: &str, then: &str) -> String {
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

/// Record `entry` as `component`'s rollout directly in skein's record. `versions::rollout` holds
/// claude to its pin and to a passed mod check, and what these fixtures exercise is what happens
/// when the rolled-out version MOVES, which needs two versions no pin would allow.
fn roll_out(component: &str, entry: &str) {
    let mut r = versions::rollouts();
    let previous = r
        .current
        .get(component)
        .map(|c| c.entry.clone())
        .filter(|was| was != entry);
    r.current.insert(
        component.to_string(),
        versions::Rolled {
            entry: entry.to_string(),
            previous,
            at: 0,
        },
    );
    fs::write(
        skein::config::skein_home().join("versions.json"),
        serde_json::to_vec(&r).unwrap(),
    )
    .unwrap();
}

/// Publish a fixture of the pinned TypeScript into the depot the way a fill does after its check:
/// an npm prefix whose `bin/tsc` answers `--version` as the real one does, `Version <pin>`.
fn publish_typescript(root: &Path) -> String {
    let entry = versions::typescript_entry();
    let pin = versions::TYPESCRIPT_PIN.trim();
    let out = root.join(format!("staged-{entry}"));
    npm_package(
        &out.join(&entry),
        "typescript",
        "bin/tsc",
        "tsc",
        &format!("echo 'Version {pin}'"),
    );
    let staged = depot::verify(&out, &TYPESCRIPT).expect("a fixture TypeScript passes the check");
    depot::publish(&out, &depot::kind_dir(&TYPESCRIPT), &staged).expect("published");
    entry
}

/// A stand-in for `tools/plugin-check.sh` in skein's source, as the mod's check (SKEIN-1359)
/// behaves at its door: it refuses a `claude` on `PATH` other than `$CLAUDE_CODE_VERSION`, exits 2
/// as the real one does when `$TSC` names no `tsc` it can run (SKEIN-1396), and says which `claude`
/// and which `tsc` it ran.
fn plant_plugin_check(root: &Path) {
    let tools = root.join("boxes/.skein/src/tools");
    fs::create_dir_all(&tools).unwrap();
    fs::write(
        tools.join("plugin-check.sh"),
        concat!(
            "#!/usr/bin/env bash\n",
            "have=$(claude --version | awk '{print $1}')\n",
            "[ -n \"$CLAUDE_CODE_VERSION\" ] && [ \"$have\" = \"$CLAUDE_CODE_VERSION\" ] || ",
            "{ echo \"claude is $have, asked for $CLAUDE_CODE_VERSION\"; exit 1; }\n",
            "ts=$(\"${TSC:-tsc}\" --version 2>/dev/null) || { echo \"no tsc at ${TSC:-tsc}\"; exit 2; }\n",
            "echo \"fixture plugin-check ran claude $have from $(command -v claude) with $ts\"\n",
        ),
    )
    .unwrap();
}

/// A fixture toolchain entry whose `rustc` says which one it is.
fn publish_toolchain(root: &Path, name: &str) {
    let out = root.join(format!("staged-{name}"));
    let bin = out.join(name).join("bin");
    fs::create_dir_all(&bin).unwrap();
    crate::common::write_executable(
        bin.join("rustc"),
        format!("#!/bin/sh\necho rustc-from-{name}\n"),
    );
    let staged = depot::verify(&out, &RUST_TOOLCHAIN).expect("a fixture toolchain passes");
    depot::publish(&out, &depot::kind_dir(&RUST_TOOLCHAIN), &staged).expect("published");
}

/// The rustup program on this machine's `PATH`, as a file that can be copied into a fixture.
///
/// Inside a box, `rustup` on `PATH` is the launcher's shim: a script that execs the fleet's rustup
/// by absolute path. A copy of it behind a `rustc` link loses the name a proxy dispatches on, since
/// a script's `$0` is its own path, so every proxy answered as `rustup` (SKEIN-1533). The program
/// is the one the shim names in `skein_rustup=`, and a script that names none is refused rather
/// than copied.
fn rustup_program() -> Option<String> {
    let found = Command::new("sh")
        .args(["-c", "command -v rustup"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|p| p.starts_with('/'))?;
    let is_program = |p: &str| {
        fs::read(p)
            .map(|b| b.starts_with(b"\x7fELF") || b.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]))
            .unwrap_or(false)
    };
    if is_program(&found) {
        return Some(found);
    }
    let named = Command::new("bash")
        .args([
            "-c",
            "eval \"$(grep -m1 '^skein_rustup=' \"$1\")\"; printf %s \"${skein_rustup-}\"",
            "bash",
            &found,
        ])
        .output()
        .expect("run bash to read the rustup shim");
    let named = String::from_utf8_lossy(&named.stdout).to_string();
    assert!(
        is_program(&named),
        "{found} is a script that names no rustup program ({named:?}), so a fixture cannot use it"
    );
    Some(named)
}

/// Start box `name` with `agent` as its agent, the npm prefix pointed at the fixture, and wait for
/// the agent's `/tmp/<report>.report`. Returns what the launcher said, the anchor, and the report.
fn start(
    name: &str,
    workshop: bool,
    prefix: &Path,
    agent: &str,
    report: &str,
) -> (String, u32, String) {
    let mut script = format!(
        "export SKEIN_NPM_PREFIX={}\n{}",
        prefix.display(),
        session_script(&skein::util::Name::new(name).unwrap(), "skein-agent", agent)
    );
    if workshop {
        script = with_launch_env(&script, "SKEIN_BOX_PRIVILEGED", "1");
    }
    let launched = sandbox_itself(FLEET)
        .exec(&script, Duration::from_secs(60))
        .unwrap_or_else(|e| panic!("start {name}: {e}"));
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
    let path = PathBuf::from(format!(
        "{}/tmp/{report}.report",
        box_root(&skein::util::Name::new(name).unwrap())
    ));
    let deadline = Instant::now() + Duration::from_secs(60);
    while !path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let said = fs::read_to_string(&path).unwrap_or_default();
    let _ = fs::remove_file(&path);
    (launched, anchor, said)
}

/// End box `name`: its tmux server, then its cgroup if the launcher made one.
fn end(name: &str, anchor: u32) {
    let limits = fs::read_to_string(format!(
        "{}/limits.state",
        box_state(&skein::util::Name::new(name).unwrap())
    ))
    .unwrap_or_default();
    let _ = Command::new("tmux")
        .args([
            "-S",
            &box_sock(&skein::util::Name::new(name).unwrap()),
            "kill-server",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    anchor_gone(anchor);
    if limits.starts_with("capped ") {
        let _ = Command::new("sudo")
            .args([
                "-n",
                "rmdir",
                &format!("/sys/fs/cgroup/skein/{name}/box"),
                &format!("/sys/fs/cgroup/skein/{name}"),
            ])
            .status();
    }
}

fn field(report: &str, key: &str) -> String {
    report
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key} ")))
        .unwrap_or("")
        .to_string()
}

/// The depot entries the spec for box `name` names, which the placement record of its start keeps
/// (SKEIN-1518 slice 4). Read right after a start, so it is the spec that start rendered.
fn given(name: &str) -> std::collections::BTreeMap<String, String> {
    skein::fleet::BoxSpec::for_box(&skein::util::Name::new(name).unwrap(), &mut |_| {}).versions
}

/// The record a start writes, with the entries its spec named.
fn record_start(name: &str, launched: &str, anchor: u32) {
    record_place(
        name,
        &PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: anchor,
            tree: format!("{}/tree", box_root(&skein::util::Name::new(name).unwrap())),
            sock: box_sock(&skein::util::Name::new(name).unwrap()),
            launcher: skein::fleet::launcher_from_launch(launched),
            versions: Some(given(name)),
            ..Default::default()
        },
    )
    .expect("record the box");
}

/// **The rolled-out CLI is what a box runs, at the path its PATH names, and nothing in an ordinary
/// box or the workshop box can change it: not the command, not the package, not the depot entry,
/// not the prefix around them. The sandbox's other packages are still there, read-only.**
///
/// The marks are looked for on the host afterwards, so an attempt the box was told failed and that
/// landed anyway still fails the test.
///
/// What would make each assertion fail:
///   * `cli`: dropping the entry's package bind (the box runs the sandbox's own `0.0.1`), or the
///     command link (no `claude` at all).
///   * `other`: a projection that drops the sandbox's own packages.
///   * every refusal: dropping the prefix's `--remount-ro` (the tmpfs is writable: `planted`,
///     `rm` and `mkdir` succeed), or binding the entry read-write (`append` and `entry` succeed).
///   * the spec's versions: naming no CLI for a rolled-out entry the box can be given.
///   * `nested`, and the start itself (SKEIN-1971): a prefix that already holds `.skein-sandbox`,
///     as the sandbox's own prefix does when the sandbox is itself a box, shared as one of its
///     items over the live view bound at the same name. bwrap then refuses with "Can't make
///     symlink at …/.skein-sandbox: destination exists" and the box does not start.
#[test]
fn a_rolled_out_cli_is_read_only_in_every_box() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so whether a box can \
             change its agent CLI was NOT exercised",
        );
    }
    let (root, prefix, _pins) = versions_fleet("clirod");
    let pin = versions::pinned("claude").expect("claude is pinned");
    let ts = publish_typescript(&root);
    let entry = publish_cli(&root, "claude", pin);
    // The mod's check ran, against this entry's `claude` and the version under test, with the
    // pinned `tsc` from the depot. What would make it fail: `checks_for` without the plugin-check
    // row, or without `CLAUDE_CODE_VERSION`; `check_script` not emitting the check's binds, or
    // `TSC` not set (the planted check finds no `tsc` and exits 2).
    let tested = &versions::rollouts().tested[&entry];
    assert_eq!(tested.typescript.as_ref(), Some(&ts), "{tested:?}");
    let plugin = tested
        .checks
        .iter()
        .find(|c| c.name == "plugin-check")
        .expect("the mod's check was not run");
    assert!(
        plugin.ok
            && plugin.said.contains(&format!(
                "ran claude {pin} from /cli/bin/claude with Version {}",
                versions::TYPESCRIPT_PIN.trim()
            )),
        "{plugin:?}"
    );
    versions::rollout("claude", &entry).expect("roll out the fixture");
    let depot_entry = depot::kind_dir(&AGENT_CLI).join(&entry);
    let exe = depot_entry.join("lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe");
    let before = fs::read(&exe).unwrap();
    // The live view a box of a box already has in its prefix (SKEIN-1971).
    fs::create_dir_all(prefix.join(".skein-sandbox")).unwrap();
    fs::write(prefix.join(".skein-sandbox/marker"), "nested-view\n").unwrap();

    let p = prefix.display().to_string();
    let e = depot_entry.display().to_string();
    let agent = format!(
        "p='{p}'; e='{e}'; pkg=\"$p/lib/node_modules/@anthropic-ai/claude-code\"; {{ \
           printf 'cli %s\\n' \"$(\"$p/bin/claude\" --version 2>&1)\"; \
           printf 'other %s\\n' \"$(\"$p/bin/other\" 2>&1)\"; \
           printf 'nested %s\\n' \"$(cat \"$p/.skein-sandbox/.skein-sandbox/marker\" 2>&1)\"; \
           echo x > \"$p/bin/planted\" 2>/dev/null && echo 'planted yes' || echo 'planted no'; \
           rm -f \"$p/bin/claude\" 2>/dev/null && echo 'rm yes' || echo 'rm no'; \
           mkdir \"$p/lib/node_modules/mine\" 2>/dev/null && echo 'mkdir yes' || echo 'mkdir no'; \
           echo x >> \"$pkg/bin/claude.exe\" 2>/dev/null && echo 'append yes' || echo 'append no'; \
           chmod u+w \"$pkg/bin/claude.exe\" 2>/dev/null && echo 'chmod yes' || echo 'chmod no'; \
           echo x > \"$e/planted\" 2>/dev/null && echo 'entry yes' || echo 'entry no'; \
         }} > /tmp/cli.tmp && mv /tmp/cli.tmp /tmp/cli.report; exec sleep 300"
    );
    for (case, name, workshop) in [
        ("ordinary", "clirod-main", false),
        ("workshop", "clishop-main", true),
    ] {
        let (launched, anchor, report) = start(name, workshop, &prefix, &agent, "cli");
        end(name, anchor);
        assert_eq!(
            field(&report, "cli"),
            format!("{pin} (Claude Code)"),
            "the {case} box does not run the rolled-out claude: {report:?}"
        );
        assert_eq!(
            field(&report, "other"),
            "other-from-the-sandbox",
            "the {case} box lost the sandbox's own packages: {report:?}"
        );
        assert_eq!(
            field(&report, "nested"),
            "nested-view",
            "the {case} box does not see the sandbox's own `.skein-sandbox` through its live view: \
             {report:?}"
        );
        for what in ["planted", "rm", "mkdir", "append", "chmod", "entry"] {
            assert_eq!(
                field(&report, what),
                "no",
                "the {case} box could {what} its agent CLI: {report:?}"
            );
        }
        assert_eq!(
            given(name),
            std::collections::BTreeMap::from([("claude".to_string(), entry.clone())]),
            "the {case} box's spec does not name the CLI its box runs: {launched}"
        );
    }
    let marks: Vec<PathBuf> = [
        prefix.join("bin/planted"),
        prefix.join("lib/node_modules/mine"),
        depot_entry.join("planted"),
    ]
    .into_iter()
    .filter(|p| p.exists())
    .collect();
    assert!(marks.is_empty(), "a box changed what boxes run: {marks:?}");
    assert!(
        prefix.join("bin/claude").exists(),
        "a box removed the sandbox's claude"
    );
    assert_eq!(
        fs::read(&exe).unwrap(),
        before,
        "a box changed the rolled-out claude"
    );
}

/// **A fleet with nothing rolled out gets its first Claude Code by the rollout, and a box runs that
/// and not the sandbox's own copy** (SKEIN-1382). `versions::ensure_claude` is what every start
/// runs last in `ensure_fleet_steps`: with no rollout it tests the floor through the real check
/// namespace, rolls it out, and the box binds it. Once there is one, it does nothing.
///
/// The fixture floor is already in the depot, so the fetch is the one step not run here: it is the
/// watch's own `fill_entry`, and this suite downloads nothing.
///
/// What would make each assertion fail:
///   * `rolled`: `ensure_claude` not testing (`test_pass` dropped: nothing passes, so nothing rolls
///     out) or not rolling out (`roll_forward` dropped).
///   * `cli`: the launcher not binding the rollout (the box runs the sandbox's own `0.0.1`).
///   * `quiet`: the fast path dropped, so every start of a fleet with a rollout tests again.
#[test]
fn a_fleet_with_nothing_rolled_out_gets_its_first_claude_by_the_rollout() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so a fleet's first Claude \
             Code was NOT exercised",
        );
    }
    let (root, prefix, _pins) = versions_fleet("firstcli");
    let pin = versions::pinned("claude").expect("claude is pinned");
    publish_typescript(&root);
    let entry = stage_cli(&root, "claude", pin);
    assert_eq!(
        versions::rolled_out_claude(),
        None,
        "the fixture rolled one out"
    );

    let steps = std::cell::RefCell::new(Vec::<String>::new());
    let got = versions::ensure_claude(FLEET, &|w| steps.borrow_mut().push(w.to_string()))
        .unwrap_or_else(|why| panic!("no Claude Code for the first box: {why}"));
    assert_eq!(got, entry, "rolled: {:?}", versions::rollouts());
    assert_eq!(versions::rolled_out_claude(), Some(entry.clone()));
    assert!(
        steps
            .borrow()
            .iter()
            .any(|s| s.contains("testing Claude Code")),
        "the start did not say it was testing: {:?}",
        steps.borrow()
    );

    let p = prefix.display().to_string();
    let agent = format!(
        "printf 'cli %s\\n' \"$('{p}/bin/claude' --version 2>&1)\" > /tmp/first.tmp \
         && mv /tmp/first.tmp /tmp/first.report; exec sleep 300"
    );
    let (launched, anchor, report) = start("firstcli-main", false, &prefix, &agent, "first");
    end("firstcli-main", anchor);
    assert_eq!(
        field(&report, "cli"),
        format!("{pin} (Claude Code)"),
        "the first box does not run the Claude Code its start rolled out: {report:?}"
    );
    assert_eq!(
        given("firstcli-main"),
        std::collections::BTreeMap::from([("claude".to_string(), entry.clone())]),
        "the first box's spec does not name the CLI its start rolled out: {launched}"
    );

    steps.borrow_mut().clear();
    let tested_at = versions::rollouts().tested[&entry].at;
    assert_eq!(
        versions::ensure_claude(FLEET, &|w| steps.borrow_mut().push(w.to_string())),
        Ok(entry.clone())
    );
    assert!(
        steps.borrow().is_empty() && versions::rollouts().tested[&entry].at == tested_at,
        "quiet: a fleet with a rollout fetched or tested again at a start: {:?}",
        steps.borrow()
    );
}

/// **A claude-code entry is not tested before the pinned TypeScript is in the depot, and a record
/// from before it, the stale failure an entry tested without `tsc` was left with, is tested again
/// once it is** (SKEIN-1396).
///
/// The entry is published with no TypeScript beside it, and its record is the one a test without
/// `tsc` left: failed, naming no TypeScript. Then the fixture TypeScript is published.
///
/// What would make each assertion fail:
///   * `waits`: dropping the guard in `test_cli` (the check runs, the planted check exits 2, and a
///     failed record is written over the old one).
///   * `retested`: keeping the plain `tested.contains_key` skip in `test_pass` (the stale failure is
///     never tested again, and the entry can never be rolled out).
///   * `once`: retesting a record that names the current TypeScript (a second pass tests again).
#[test]
fn a_claude_entry_waits_for_its_typescript_and_is_retested_when_it_arrives() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() {
        return skip(
            "this machine cannot make a bwrap namespace, so a claude entry's wait for its \
             TypeScript was NOT exercised",
        );
    }
    let (root, _prefix, _pins) = versions_fleet("tswait");
    let pin = versions::pinned("claude").expect("claude is pinned");
    let entry = stage_cli(&root, "claude", pin);
    let stale = serde_json::json!({
        "tested": { &entry: { "ok": false, "at": 1, "checks": [
            { "name": "plugin-check", "ok": false, "said": "plugin-check: tsc is not on PATH" }
        ] } }
    });
    let record = root.join("skein/versions.json");
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, stale.to_string()).unwrap();

    let why = versions::test_cli(FLEET, &entry).expect_err("tested with no TypeScript");
    assert!(why.contains("waits for typescript@"), "{why}");
    let said = versions::test_pass(FLEET);
    assert!(
        said.iter().any(|l| l.contains("waits for typescript@")),
        "{said:?}"
    );
    let waits = &versions::rollouts().tested[&entry];
    assert_eq!(
        (waits.at, waits.typescript.clone()),
        (1, None),
        "a test with no TypeScript wrote a record: {waits:?}"
    );

    let ts = publish_typescript(&root);
    let said = versions::test_pass(FLEET);
    let retested = versions::rollouts().tested[&entry].clone();
    assert!(
        retested.ok && retested.typescript.as_ref() == Some(&ts),
        "the stale failure was not tested again once {ts} arrived: {retested:?} {said:?}"
    );
    assert!(versions::rollout("claude", &entry).is_ok(), "{retested:?}");

    let once = versions::test_pass(FLEET);
    assert!(
        once.is_empty(),
        "an entry tested with the current TypeScript was tested again: {once:?}"
    );
}

/// Install `version` of a package skein does not manage into the fixture prefix the way the fleet
/// installs anything, with `src/npm-install.sh`'s `skein_npm_install`. A stub `npm` stands for the registry: it lays
/// the package into the prefix it is given, as `npm install -g --prefix` does, and its binary says
/// `version`.
fn install_sandbox_tool(root: &Path, prefix: &Path, version: &str) {
    let stubs = root.join("npm-stub");
    fs::create_dir_all(&stubs).unwrap();
    let pkg = "lib/node_modules/@fixture/tool";
    crate::common::write_executable(
        stubs.join("npm"),
        format!(
            r#"#!/bin/sh
case "$1 $2" in "config get") echo '{live}'; exit 0 ;; esac
prefix='{live}'
while [ $# -gt 0 ]; do case "$1" in --prefix) prefix=$2; shift ;; --globalconfig) shift ;; esac; shift; done
mkdir -p "$prefix/{pkg}/bin" "$prefix/bin"
printf '#!/bin/sh\necho %s\n' "$FAKE_VERSION" >"$prefix/{pkg}/bin/tool.exe"
chmod +x "$prefix/{pkg}/bin/tool.exe"
ln -sfn ../{pkg}/bin/tool.exe "$prefix/bin/tool"
"#,
            live = prefix.display()
        ),
    );
    let out = Command::new("bash")
        .arg("-c")
        .arg(format!(
            "{}\nskein_npm_install \"$TMPDIR/npm.log\" @fixture/tool",
            concat!(
                include_str!("../../src/package-install.sh"),
                include_str!("../../src/npm-install.sh")
            )
        ))
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", stubs.display()))
        .env("TMPDIR", root)
        .env("FAKE_VERSION", version)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "skein_npm_install of {version} failed: {}",
        fs::read_to_string(root.join("npm.log")).unwrap_or_default()
    );
}

/// **A box keeps finding the sandbox's own copy of a package when the sandbox installs a new one**
/// (SKEIN-1487, found on claude, when a rollout of another CLI made the launcher project the
/// prefix). A rolled-out claude is what makes it project the prefix here; the tool, which skein
/// does not manage, is the sandbox's.
///
/// The tool is put in place the way the fleet puts it, by `skein_npm_install`, which
/// leaves `bin/tool` a link into `lib/.skein-v.<id>`. A box starts and runs it. Then a second
/// install moves the link to a new prefix and removes the first, as the fleet's update of
/// 2026-11-13 did, and `tool` is run again inside the box that is still running: what a new agent
/// session in it would run.
///
/// What would make it fail: a projection that copies each of the sandbox's items as it was at the
/// box's start (the link text, or a bind of the one `.skein-v` directory): the box's `tool` then
/// names a removed directory, and `after` is "not found". Or an install that no longer removes the
/// old prefix would leave it passing for the wrong reason, so the removal is asserted first.
#[test]
fn a_box_keeps_the_sandboxs_own_package_across_an_install_into_the_sandbox() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so whether a running box \
             keeps the sandbox's own package across an install was NOT exercised",
        );
    }
    let (root, prefix, _pins) = versions_fleet("clilive");
    install_sandbox_tool(&root, &prefix, "first-install");
    let claude = stage_cli(&root, "claude", "1.0.0");
    roll_out("claude", &claude);
    let p = prefix.display().to_string();
    let agent = format!(
        "{{ printf 'cli %s\\n' \"$('{p}/bin/tool' 2>&1)\"; }} > /tmp/c.tmp \
         && mv /tmp/c.tmp /tmp/c.report; exec sleep 300"
    );
    let name = "clilive-main";
    let (launched, anchor, report) = start(name, false, &prefix, &agent, "c");
    let in_box = || {
        sandbox_itself(FLEET)
            .exec(
                &format!(
                    "nsenter -t {anchor} -U -m --preserve-credentials sh -c \"'{p}/bin/tool' 2>&1\""
                ),
                Duration::from_secs(30),
            )
            .unwrap_or_else(|e| e)
            .trim()
            .to_string()
    };
    let before = in_box();
    let first_prefixes = skein_prefixes(&prefix);

    install_sandbox_tool(&root, &prefix, "second-install");
    let after = in_box();
    let second_prefixes = skein_prefixes(&prefix);
    end(name, anchor);

    assert_eq!(
        given(name),
        std::collections::BTreeMap::from([("claude".to_string(), claude.clone())]),
        "the box was not started with the prefix projected, so this proves nothing: {launched}"
    );
    assert_eq!(field(&report, "cli"), "first-install", "{report:?}");
    assert_eq!(before, "first-install");
    assert!(
        first_prefixes.len() == 1
            && second_prefixes.len() == 1
            && first_prefixes != second_prefixes,
        "the second install did not replace and remove the first's prefix, so the box was never \
         left with a removed one: {first_prefixes:?} then {second_prefixes:?}"
    );
    assert_eq!(
        after, "second-install",
        "after the sandbox installed a new copy, the running box's copy no longer runs"
    );
}

/// The staged install prefixes under `prefix/lib`, by name.
fn skein_prefixes(prefix: &Path) -> Vec<String> {
    fs::read_dir(prefix.join("lib"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".skein-v."))
        .collect()
}

/// **A box records the versions it was started on; a rollout makes a running box "restart to
/// apply" without touching what it runs; an idle box is then restarted onto the new version, and a
/// working box is not** (the owner's decisions 1 and 2).
///
/// Two boxes start on `claude@1.0.0`. `1.0.1` is published, tested and rolled out. Both are then
/// stale, and both still run 1.0.0. Both ask to be restarted, through the `restart` envelope the
/// box's tool files in its outbox, and the restart pass runs with the board reading one `waiting` and the other
/// `working`. The
/// restart it is handed is the launcher's relaunch, so what the moved box runs afterwards is read
/// from inside it.
///
/// What would make each assertion fail:
///   * `versions` in the record: the record not keeping the spec's versions.
///   * the stale key: dropping the versions comparison from `why_cover_is_stale`.
///   * `still 1.0.0` after the rollout: a projection that follows the rollout live (a bind of the
///     depot rather than of the entry the box started with).
///   * the idle box on 1.0.1: `restart_onto_rollouts` not restarting an idle box that asked.
///   * the working box untouched: dropping both idle checks, the pass's and the one at the moment
///     of the restart (it is restarted, its anchor dies, its ask is spent).
#[test]
fn an_idle_box_moves_onto_a_rollout_and_a_working_box_does_not() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so restart-to-apply was \
             NOT exercised",
        );
    }
    let (root, prefix, _pins) = versions_fleet("cliroll");
    let first = stage_cli(&root, "claude", "1.0.0");
    roll_out("claude", &first);
    let p = prefix.display().to_string();
    let agent = format!(
        "{{ printf 'cli %s\\n' \"$('{p}/bin/claude' --version 2>&1)\"; }} > /tmp/v.tmp \
         && mv /tmp/v.tmp /tmp/v.report; exec sleep 300"
    );
    let mut anchors = std::collections::BTreeMap::new();
    for name in ["rollidle-main", "rollbusy-main"] {
        let (launched, anchor, report) = start(name, false, &prefix, &agent, "v");
        assert_eq!(
            field(&report, "cli"),
            "1.0.0 (Claude Code)",
            "{name}: {report:?}"
        );
        record_start(name, &launched, anchor);
        assert_eq!(
            shared_record(name).unwrap().versions,
            Some(std::collections::BTreeMap::from([(
                "claude".to_string(),
                first.clone()
            )])),
            "{name} did not record the version it started on"
        );
        anchors.insert(name, anchor);
    }
    let stale = |name: &str| skein::fleet::why_cover_is_stale(name, &shared_record(name).unwrap());
    assert!(
        !stale("rollidle-main").contains(&"agent-cli"),
        "a box on the current version reads stale"
    );

    let second = stage_cli(&root, "claude", "1.0.1");
    roll_out("claude", &second);
    for name in ["rollidle-main", "rollbusy-main"] {
        assert!(
            stale(name).contains(&"agent-cli"),
            "{name} is behind a rollout and the board would not say so: {:?}",
            stale(name)
        );
        let still = sandbox_itself(FLEET)
            .exec(
                &format!(
                    "nsenter -t {} -U -m --preserve-credentials '{p}/bin/claude' --version",
                    anchors[name]
                ),
                Duration::from_secs(30),
            )
            .unwrap_or_default();
        assert_eq!(
            still.trim(),
            "1.0.0 (Claude Code)",
            "a rollout changed what the running {name} runs"
        );
    }

    // Both asked, as a box does when it calls `skein_resources` with `restart: when-idle`: the
    // working one asked and then took up another task, which is the case the idle check is for.
    // Without its ask the ten-minute grace would hold it back on its own, and the idle check would
    // go untested.
    // The ask is a `restart` envelope in each box's outbox, which skein's outbox pass copies
    // (SKEIN-1517, slice 7).
    for name in ["rollidle-main", "rollbusy-main"] {
        let outbox = PathBuf::from(skein::outbox::box_outbox_dir(name));
        fs::create_dir_all(&outbox).unwrap();
        fs::write(
            outbox.join("r-asked.json"),
            r#"{"schema": 1, "id": "r-asked", "kind": "restart", "at": "2026-12-15T10:00:00Z",
                "body": {"when": "idle"}}"#,
        )
        .unwrap();
        skein::inbox::copy_box(&skein::util::Name::new(name).unwrap()).expect("copied");
        assert!(
            versions::restart_requested(name),
            "{name}'s ask was not taken"
        );
    }
    // The engine's own facts for both: at rest. What holds the working box back is its state.
    let at_rest = Some(skein::fleet::idle::ExactTurn {
        turn_complete: true,
        open_asks: 0,
        running_subagents: 0,
    });
    let boxes = vec![
        versions::BoxNow {
            name: "rollidle-main".into(),
            state: "waiting".into(),
            exact: at_rest,
        },
        versions::BoxNow {
            name: "rollbusy-main".into(),
            state: "working".into(),
            exact: at_rest,
        },
    ];
    let memory = versions::IdleMemory::default();
    // The board and the boxes: the state as written above, nothing waiting on the owner, no
    // other process, and the launcher's own relaunch as the restart.
    struct Fleet<'a> {
        boxes: &'a [versions::BoxNow],
        stale: &'a dyn Fn(&str) -> Vec<&'static str>,
        relaunch: &'a dyn Fn(&str),
    }
    impl versions::Boxes for Fleet<'_> {
        fn stale_of(&self, name: &str) -> Vec<&'static str> {
            (self.stale)(name)
        }
        fn now(&self, name: &str) -> versions::BoxNow {
            self.boxes.iter().find(|b| b.name == name).cloned().unwrap()
        }
        fn waits_on_owner(&self, _: &str) -> Result<bool, String> {
            Ok(false)
        }
        fn others(&self, _: &str) -> Result<Vec<String>, String> {
            Ok(vec![])
        }
        fn watchers(&self, _: &str) -> Vec<String> {
            vec![]
        }
        fn restart(&self, name: &str) -> Result<Option<String>, String> {
            (self.relaunch)(name);
            Ok(None)
        }
        fn tell(&self, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
    }
    let moved = std::cell::RefCell::new(String::new());
    let relaunch = |name: &str| {
        end(name, anchors[name]);
        let (launched, anchor, report) = start(name, false, &prefix, &agent, "v");
        record_start(name, &launched, anchor);
        *moved.borrow_mut() = report;
    };
    let said = versions::restart_onto_rollouts(
        &boxes,
        Instant::now(),
        &memory,
        &Fleet {
            boxes: &boxes,
            stale: &stale,
            relaunch: &relaunch,
        },
    );
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(
        field(&moved.borrow(), "cli"),
        "1.0.1 (Claude Code)",
        "the idle box was not moved onto the rollout"
    );
    assert_eq!(
        shared_record("rollidle-main").unwrap().versions,
        Some(std::collections::BTreeMap::from([(
            "claude".to_string(),
            second.clone()
        )]))
    );
    assert!(
        stale("rollidle-main").is_empty(),
        "{:?}",
        stale("rollidle-main")
    );
    assert!(
        !versions::restart_requested("rollidle-main"),
        "the box's ask outlived the restart it asked for"
    );
    assert!(
        versions::restart_requested("rollbusy-main"),
        "the working box's ask was spent without a restart"
    );
    assert!(
        Path::new(&format!("/proc/{}", anchors["rollbusy-main"])).exists(),
        "the working box was restarted"
    );
    assert!(stale("rollbusy-main").contains(&"agent-cli"));
    end("rollbusy-main", anchors["rollbusy-main"]);
    let idle_anchor = shared_record("rollidle-main").unwrap().ns_pid;
    end("rollidle-main", idle_anchor);
}

/// **A repo whose tree pins a toolchain in `rust-toolchain.toml` builds with that toolchain; a
/// repo that pins none gets the fleet's default; and neither, nor the workshop box, can write the
/// rustup home or the depot's own copy of a toolchain.** Through the real rustup, with the fleet's
/// `cargo/bin` laid out as bootstrap lays it out: every proxy a relative link to `rustup`.
///
/// What would make each assertion fail:
///   * `pinned`: the launcher not binding the repo's toolchain, `session_script` not passing
///     `rust-repo`, or `repo_toolchain` not reading the file.
///   * `default` in both boxes: a `settings.toml` that names another default, or no rustup home
///     at all (the proxies then find no toolchain).
///   * `cargo`'s and `rustc`'s answers at all: the rustup shim exec'ing rustup by its own name
///     (SKEIN-1379), which turns every proxy into `rustup`.
///   * `write no`: dropping `--remount-ro` of the composed home.
///   * `entry no`: `binds::shared_dir` binding the depot read-write. The box gives itself the write
///     bit first, which it can as the owner, so only the bind is left to refuse it.
///   * the reports: the launcher not reporting `rust` and `rust-repo`.
#[test]
fn a_repos_rust_toolchain_file_selects_its_toolchain() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so per-repo toolchains \
             were NOT exercised",
        );
    }
    let rustup = rustup_program();
    let Some(rustup) = rustup else {
        return skip("no rustup on this machine's PATH, so per-repo toolchains were NOT exercised");
    };
    let (root, prefix, _pins) = versions_fleet("rustrepo");
    let bin = root.join("boxes/.skein/toolchain/cargo/bin");
    fs::create_dir_all(&bin).unwrap();
    // A real file, as bootstrap leaves it: the start binds its shim over this name.
    crate::common::write_executable(
        bin.join("rustup"),
        fs::read(&rustup).expect("read rustup for the fixture toolchain"),
    );
    for proxy in ["rustc", "cargo"] {
        std::os::unix::fs::symlink("rustup", bin.join(proxy)).unwrap();
    }
    let triple = versions::host_triple();
    let (default, pinned) = (format!("1.98.0-{triple}"), format!("1.97.0-{triple}"));
    publish_toolchain(&root, &default);
    publish_toolchain(&root, &pinned);
    versions::rollout("rust", &default).expect("roll out the default toolchain");
    let pinned_tree =
        PathBuf::from(box_root(&skein::util::Name::new("rustpin-main").unwrap())).join("tree");
    fs::create_dir_all(&pinned_tree).unwrap();
    fs::write(
        pinned_tree.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.97.0\"\n",
    )
    .unwrap();

    let entry = depot::kind_dir(&RUST_TOOLCHAIN).join(&default);
    let rustc = entry.join("bin/rustc");
    let before = fs::read(&rustc).expect("the published toolchain has a rustc");
    let agent = format!(
        "e='{}'; {{ printf 'here %s\\n' \"$(rustc --version 2>&1)\"; \
           printf 'elsewhere %s\\n' \"$(cd /tmp && rustc --version 2>&1)\"; \
           touch \"$RUSTUP_HOME/planted\" 2>/dev/null && echo 'write yes' || echo 'write no'; \
           chmod -R u+w \"$e\" 2>/dev/null; \
           {{ echo x > \"$e/planted\" || echo x >> \"$e/bin/rustc\"; }} 2>/dev/null \
             && echo 'entry yes' || echo 'entry no'; \
         }} > /tmp/rs.tmp && mv /tmp/rs.tmp /tmp/rs.report; exec sleep 300",
        entry.display()
    );
    for (name, workshop, here) in [
        ("rustpin-main", false, &pinned),
        ("rustplain-main", false, &default),
        ("rustshop-main", true, &default),
    ] {
        let (launched, anchor, report) = start(name, workshop, &prefix, &agent, "rs");
        end(name, anchor);
        assert_eq!(
            field(&report, "here"),
            format!("rustc-from-{here}"),
            "{name} did not build with its repo's toolchain: {report:?}"
        );
        assert_eq!(
            field(&report, "elsewhere"),
            format!("rustc-from-{default}"),
            "{name}, outside its tree, is not on the fleet's default: {report:?}"
        );
        assert_eq!(
            field(&report, "write"),
            "no",
            "{name} wrote its rustup home: {report:?}"
        );
        assert_eq!(
            field(&report, "entry"),
            "no",
            "{name} wrote the depot's toolchain, which every box runs: {report:?}"
        );
        assert!(
            !entry.join("planted").exists() && fs::read(&rustc).unwrap() == before,
            "{name} changed the depot's toolchain"
        );
        let bound = given(name);
        assert_eq!(bound.get("rust"), Some(&default), "{launched}");
        assert_eq!(
            bound.get("rust-repo"),
            (name == "rustpin-main").then_some(&pinned),
            "{launched}"
        );
    }
}

/// **With no fleet default rolled out, a repo that pins a toolchain with a target builds with the
/// entry holding that target, and outside its tree keeps the bootstrap's toolchain; a repo that
/// pins one the fleet lacks is told its name by `cargo` and `rustc`** (SKEIN-1415). Through the
/// real rustup, with the fleet's `cargo/bin` laid out as bootstrap lays it out, and the bootstrap's
/// own rustup home holding a `stable-<triple>`.
///
/// What would make each assertion fail:
///   * `here` in the wasm box: `wanted_with` reading the repo's file only once a default is rolled
///     out (the box runs the bootstrap's toolchain), `repo_toolchain` dropping the targets (no entry
///     of that name is published, so nothing is bound), or the start binding the entry at its
///     own name rather than at the toolchain's (rustup finds no `1.98.1-<triple>`).
///   * `elsewhere` in the wasm box: a composed home that leaves out the bootstrap's toolchains or
///     names the repo's as the default.
///   * `write no`: dropping `--remount-ro` of the composed home.
///   * `here` and `deeper` in the lacking box: the shim not baking `rust-repo-missing`, not walking
///     up from a subdirectory, or its message not naming the entry; and `elsewhere` there: the shim
///     refusing outside the tree.
///   * `own` in both boxes: the shim speaking without asking whether the `RUSTUP_HOME` in force
///     holds the toolchain (a box whose own home holds it is refused a toolchain it has).
///   * the reports: the launcher not reporting `rust-repo` or `rust-repo-missing`, or reporting a
///     `rust` it never bound.
#[test]
fn a_repos_pinned_toolchain_is_bound_without_a_fleet_default_and_a_missing_one_is_named() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so a repo's pinned \
             toolchain without a default was NOT exercised",
        );
    }
    let rustup = rustup_program();
    let Some(rustup) = rustup else {
        return skip(
            "no rustup on this machine's PATH, so a repo's pinned toolchain without a default \
             was NOT exercised",
        );
    };
    let (root, prefix, _pins) = versions_fleet("rustnodefault");
    let toolchain = root.join("boxes/.skein/toolchain");
    let bin = toolchain.join("cargo/bin");
    fs::create_dir_all(&bin).unwrap();
    crate::common::write_executable(
        bin.join("rustup"),
        fs::read(&rustup).expect("read rustup for the fixture toolchain"),
    );
    for proxy in ["rustc", "cargo"] {
        std::os::unix::fs::symlink("rustup", bin.join(proxy)).unwrap();
    }
    let triple = versions::host_triple();
    let stable = toolchain.join(format!("rustup/toolchains/stable-{triple}/bin"));
    fs::create_dir_all(&stable).unwrap();
    crate::common::write_executable(
        stable.join("rustc"),
        "#!/bin/sh\necho rustc-from-bootstrap\n",
    );
    fs::create_dir_all(toolchain.join("rustup/update-hashes")).unwrap();
    fs::write(
        toolchain.join("rustup/settings.toml"),
        format!("version = \"12\"\ndefault_toolchain = \"stable-{triple}\"\nprofile = \"minimal\"\n\n[overrides]\n"),
    )
    .unwrap();
    let wasm = format!("1.98.1-{triple}@wasm32-unknown-unknown");
    let lacking = format!("1.97.3-{triple}@wasm32-unknown-unknown");
    publish_toolchain(&root, &wasm);
    assert!(
        versions::rollouts().current.is_empty(),
        "this test is about a fleet with nothing rolled out"
    );
    for (name, channel) in [("rustwasm-main", "1.98.1"), ("rustlack-main", "1.97.3")] {
        let tree = PathBuf::from(box_root(&skein::util::Name::new(name).unwrap())).join("tree");
        fs::create_dir_all(tree.join("src/deep")).unwrap();
        fs::write(
            tree.join("rust-toolchain.toml"),
            format!(
                "[toolchain]\nchannel = \"{channel}\"\ncomponents = [\"clippy\", \"rustfmt\"]\ntargets = [\"wasm32-unknown-unknown\"]\n"
            ),
        )
        .unwrap();
    }

    // `own`: a rustup home of the box's own, holding the toolchain its repo pins, as a box that
    // installed it itself has. Made in the box's `/tmp`, run from the tree. `RUSTUP_AUTO_INSTALL=0`
    // because the fixture toolchain has no component records: with it on, rustup would go to the
    // network to add the file's wasm32 target, which a real home holding that target would not.
    let own = |channel: &str| {
        format!(
            "o=/tmp/own-rh/toolchains/{channel}-{triple}/bin; mkdir -p \"$o\" /tmp/own-rh/update-hashes; \
             printf '#!/bin/sh\\necho cargo-from-own\\n' > \"$o/cargo\"; chmod +x \"$o/cargo\"; \
             printf 'own %s\\n' \"$(RUSTUP_AUTO_INSTALL=0 RUSTUP_HOME=/tmp/own-rh cargo --version 2>&1)\"; "
        )
    };
    let agent = |channel: &str| {
        format!(
            "{{ printf 'here %s\\n' \"$(rustc --version 2>&1)\"; \
                   printf 'deeper %s\\n' \"$(cd src/deep && cargo --version 2>&1)\"; {} \
                   printf 'elsewhere %s\\n' \"$(cd /tmp && rustc --version 2>&1)\"; \
                   touch \"$RUSTUP_HOME/planted\" 2>/dev/null && echo 'write yes' || echo 'write no'; \
                 }} > /tmp/rs.tmp && mv /tmp/rs.tmp /tmp/rs.report; exec sleep 300",
            own(channel)
        )
    };

    let (launched, anchor, report) = start("rustwasm-main", false, &prefix, &agent("1.98.1"), "rs");
    end("rustwasm-main", anchor);
    assert_eq!(
        field(&report, "here"),
        format!("rustc-from-{wasm}"),
        "the wasm box did not build with its repo's entry: {report:?}"
    );
    assert_eq!(
        field(&report, "elsewhere"),
        "rustc-from-bootstrap",
        "the wasm box, outside its tree, is not on the bootstrap's toolchain: {report:?}"
    );
    assert_eq!(field(&report, "write"), "no", "{report:?}");
    assert_eq!(field(&report, "own"), "cargo-from-own", "{report:?}");
    let bound = given("rustwasm-main");
    assert_eq!(bound.get("rust-repo"), Some(&wasm), "{launched}");
    assert_eq!(bound.get("rust"), None, "{launched}");

    let (launched, anchor, report) = start("rustlack-main", false, &prefix, &agent("1.97.3"), "rs");
    end("rustlack-main", anchor);
    assert_eq!(
        field(&report, "own"),
        "cargo-from-own",
        "the lacking box was refused the toolchain its own rustup home holds: {report:?}"
    );
    for key in ["here", "deeper"] {
        let said = field(&report, key);
        assert!(
            said.contains(&format!(
                "pins the Rust toolchain {lacking}, which the fleet does not have yet"
            )),
            "{key}: the lacking box was not told the toolchain's name: {report:?}"
        );
    }
    assert_eq!(
        field(&report, "elsewhere"),
        "rustc-from-bootstrap",
        "the lacking box, outside its tree, was refused or moved: {report:?}"
    );
    let bound = given("rustlack-main");
    assert_eq!(
        bound,
        std::collections::BTreeMap::from([("rust-repo-missing".to_string(), lacking.clone())]),
        "{launched}"
    );
}

/// **A version in use is never removed, nor the current one nor the one kept for rollback, and one
/// nothing keeps is removed whole.**
///
/// What would make it fail: `kept` not reading placement records (the in-use entry is removed),
/// not keeping `current` or `previous`, or `remove_unused` not re-checking at removal.
#[test]
fn the_clean_refuses_a_version_in_use() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    let (root, _prefix, _pins) = versions_fleet("cliclean");
    let used = stage_cli(&root, "claude", "1.0.0");
    let previous = stage_cli(&root, "claude", "1.0.1");
    let current = stage_cli(&root, "claude", "1.0.2");
    let unused = stage_cli(&root, "claude", "1.0.3");
    roll_out("claude", &previous);
    roll_out("claude", &current);
    record_place(
        "cleanuse-main",
        &PlaceRecord {
            sandbox: FLEET.into(),
            versions: Some(std::collections::BTreeMap::from([(
                "claude".to_string(),
                used.clone(),
            )])),
            ..Default::default()
        },
    )
    .unwrap();
    for keep in [&used, &previous, &current] {
        let why = versions::clean("agent-cli", &[keep.clone(), unused.clone()])
            .expect_err("a kept version was offered for removal");
        assert!(why.contains(keep.as_str()), "{why}");
        assert!(
            depot::is_published(&AGENT_CLI, &unused),
            "a refused clean removed something"
        );
    }
    let done =
        versions::clean("agent-cli", std::slice::from_ref(&unused)).expect("unused is removed");
    assert_eq!(done.removed, vec![unused.clone()]);
    assert!(!depot::is_published(&AGENT_CLI, &unused));
    for keep in [&used, &previous, &current] {
        assert!(depot::is_published(&AGENT_CLI, keep), "{keep} was removed");
    }
}

/// Start box `name` as [`start`] does, as a box of the repo whose managed store is `store`, so the
/// launcher gives it the repo's tools area (SKEIN-1431).
fn start_in_repo(
    name: &str,
    prefix: &Path,
    store: &Path,
    agent: &str,
    report: &str,
) -> (String, u32, String) {
    // The store and the tools area it names together, as the spec decides them from one store.
    let script = with_launch_env(
        &with_launch_env(
            &format!(
                "export SKEIN_NPM_PREFIX={}\n{}",
                prefix.display(),
                session_script(&skein::util::Name::new(name).unwrap(), "skein-agent", agent)
            ),
            "SKEIN_BOX_STORE",
            &skein::util::sh_quote(store.to_string_lossy().as_ref()),
        ),
        "SKEIN_BOX_TOOLS",
        &skein::util::sh_quote(&skein::fleet::tools_area_id(&store.to_string_lossy())),
    );
    let launched = sandbox_itself(FLEET)
        .exec(&script, Duration::from_secs(60))
        .unwrap_or_else(|e| panic!("start {name}: {e}"));
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
    let path = PathBuf::from(format!(
        "{}/tmp/{report}.report",
        box_root(&skein::util::Name::new(name).unwrap())
    ));
    let deadline = Instant::now() + Duration::from_secs(60);
    while !path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let said = fs::read_to_string(&path).unwrap_or_default();
    let _ = fs::remove_file(&path);
    (launched, anchor, said)
}

/// The bootstrap's toolchain in a fixture fleet, as `bootstrap.sh` lays it out: `rustup` in
/// `cargo/bin` (the file `rustup_bytes`), `cargo` and `rustc` as links to it, and a
/// `stable-<triple>` whose `rustc` says it is the bootstrap's.
fn bootstrap_toolchain(root: &Path, rustup_bytes: &[u8]) {
    let toolchain = root.join("boxes/.skein/toolchain");
    let bin = toolchain.join("cargo/bin");
    fs::create_dir_all(&bin).unwrap();
    crate::common::write_executable(bin.join("rustup"), rustup_bytes);
    for proxy in ["rustc", "cargo"] {
        std::os::unix::fs::symlink("rustup", bin.join(proxy)).unwrap();
    }
    let triple = versions::host_triple();
    let stable = toolchain.join(format!("rustup/toolchains/stable-{triple}/bin"));
    fs::create_dir_all(&stable).unwrap();
    for tool in ["rustc", "cargo"] {
        crate::common::write_executable(
            stable.join(tool),
            format!("#!/bin/sh\necho {tool}-from-bootstrap\n"),
        );
    }
}

/// **In a repo with a tools area and no toolchain file, `cargo` and `rustc` run the fleet's own
/// toolchain, linked as the area's default with no download; once a default is rolled out, the
/// link moves to it** (SKEIN-1431). Through the real rustup, which is what reads the link.
///
/// What would make it fail: the shim not making the `fleet` link, or not writing `settings.toml`
/// (rustup has no default and says so); the session leaving `RUSTUP_HOME` at the bootstrap's
/// home ("home"); a link made once and never remade (the second box still runs the bootstrap's);
/// the launcher not reporting the default it linked as bound.
#[test]
fn a_repo_with_no_toolchain_file_builds_with_the_linked_fleet_toolchain() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so the repo tools area's \
             default toolchain was NOT exercised",
        );
    }
    let rustup = rustup_program();
    let Some(rustup) = rustup else {
        return skip(
            "no rustup on this machine's PATH, so the repo tools area's default toolchain was \
             NOT exercised",
        );
    };
    let (root, prefix, _pins) = versions_fleet("rustarea");
    bootstrap_toolchain(&root, &fs::read(&rustup).expect("read rustup"));
    let store = root.join("skein/repos/rustarea/store/data");
    ensure_store(&store).expect("a managed store");
    let area = root.join("boxes/.repo-tools/rustarea");
    let agent = "{ printf 'home %s\\n' \"$RUSTUP_HOME\"; \
                   printf 'here %s\\n' \"$(rustc --version 2>&1)\"; \
                   printf 'cargo %s\\n' \"$(cargo --version 2>&1)\"; \
                   printf 'link %s\\n' \"$(readlink \"$RUSTUP_HOME/toolchains/fleet\")\"; \
                 } > /tmp/rs.tmp && mv /tmp/rs.tmp /tmp/rs.report; exec sleep 300";

    let (launched, anchor, report) = start_in_repo("rustarea-main", &prefix, &store, agent, "rs");
    end("rustarea-main", anchor);
    assert!(
        field(&report, "home").ends_with("/.repo-tools/rustup"),
        "the box's RUSTUP_HOME is not its repo's area: {report:?}"
    );
    assert_eq!(
        (field(&report, "here"), field(&report, "cargo")),
        ("rustc-from-bootstrap".into(), "cargo-from-bootstrap".into()),
        "a repo with no toolchain file did not build with the fleet's toolchain: {report:?}"
    );
    let triple = versions::host_triple();
    assert!(
        fs::read_link(area.join("rustup/toolchains/fleet"))
            .is_ok_and(|t| t.ends_with(format!("toolchains/stable-{triple}"))),
        "the area's `fleet` toolchain is not a link to the bootstrap's: {report:?}"
    );
    let bound = given("rustarea-main");
    assert_eq!(bound.get("rust"), None, "{launched}");

    let default = format!("1.98.0-{triple}");
    publish_toolchain(&root, &default);
    versions::rollout("rust", &default).expect("roll out the default toolchain");
    let (launched, anchor, report) = start_in_repo("rustarea-two", &prefix, &store, agent, "rs");
    end("rustarea-two", anchor);
    assert_eq!(
        field(&report, "here"),
        format!("rustc-from-{default}"),
        "after a rollout, the area's default is not the rolled-out toolchain: {report:?}"
    );
    let bound = given("rustarea-two");
    assert_eq!(bound.get("rust"), Some(&default), "{launched}");
}

/// A stand-in for rustup that decides by its arguments, since a script run by `exec -a` cannot see
/// the name it was run as. The toolchain a call wants is its `+name`, else `RUSTUP_TOOLCHAIN`, else
/// the nearest `rust-toolchain.toml`'s channel, else `settings.toml`'s default; it is there when
/// `$RUSTUP_HOME/toolchains/<name>` is. `show active-toolchain` answers that; `toolchain install`
/// takes two seconds and logs its start and end beside `RUSTUP_HOME`, and so does an agent's own
/// change (`toolchain install <name>`, `component add`, `target remove`, ...), in a log of its own;
/// anything else is a proxy or a read, which says what it ran. When its toolchain is missing it
/// does what rustup does: with `RUSTUP_AUTO_INSTALL=0` it says so and fails, and otherwise it
/// installs the toolchain itself, taking no lock, and logs that as `unlocked`.
const FAKE_RUSTUP: &str = r#"#!/bin/bash
log="$RUSTUP_HOME/../skein-test-installs.log"
plus=""
case "${1-}" in +?*) plus="${1#+}"; shift ;; esac
want() {
  [ -n "$plus" ] && { echo "$plus"; return; }
  [ -n "${RUSTUP_TOOLCHAIN-}" ] && { echo "$RUSTUP_TOOLCHAIN"; return; }
  d="$PWD"
  while [ -n "$d" ]; do
    [ -f "$d/rust-toolchain.toml" ] && { sed -n 's/^channel = "\(.*\)"$/\1/p' "$d/rust-toolchain.toml"; return; }
    d="${d%/*}"
  done
  sed -n 's/^default_toolchain = "\(.*\)"$/\1/p' "$RUSTUP_HOME/settings.toml" 2>/dev/null
}
tc="$(want)"
case "$*" in
  "show active-toolchain") [ -n "$tc" ] && [ -d "$RUSTUP_HOME/toolchains/$tc" ] ;;
  "toolchain install")
    echo "start $$" >>"$log"; sleep 2
    mkdir -p "$RUSTUP_HOME/toolchains/$tc"; echo "end $$" >>"$log" ;;
  "toolchain install "*|"toolchain uninstall "*|"component "*|"target "*)
    changes="$RUSTUP_HOME/../skein-test-changes.log"
    echo "start $$ $*" >>"$changes"; sleep 2; echo "end $$ $*" >>"$changes"; echo "changed" ;;
  *)
    if [ -d "$RUSTUP_HOME/toolchains/$tc" ]; then echo "ran $tc"
    elif [ "${RUSTUP_AUTO_INSTALL-1}" != 0 ]; then
      echo "unlocked $$" >>"$log"; mkdir -p "$RUSTUP_HOME/toolchains/$tc"; echo "ran $tc"
    else echo "missing $tc"; exit 1; fi ;;
esac
"#;

/// **Two `cargo` runs at once in a repo whose pinned toolchain is missing install it once, one
/// after the other, under the repo's lock; a build whose toolchain is there takes no lock**
/// (SKEIN-1431). rustup is not safe for two processes on one home (rust-lang/rustup#988), and the
/// area is one home for every box of the repo. The two runs are in one box; the lock is a file in
/// the area every box of the repo has, so two boxes take it the same way.
///
/// What would make it fail: the shim installing without the lock (two `start`s before an `end`,
/// and two installs); taking the lock but not asking again once it holds it (a second install
/// after the first); not installing at all and leaving it to rustup (the runs say `missing`, or
/// `unlocked` in the log). And a build that waits on the lock when nothing is missing: the third
/// run is made while another process holds the lock, and must not wait for it.
///
/// An agent's own changes take the same lock: a `rustup toolchain install` and a `rustup component
/// add` made at once run one after the other (else two `start`s before an `end` in the changes
/// log), and while another process holds the lock a `rustup show` and a `rustup which` still answer
/// at once (a read that took the lock would print `waited`) and a `rustup target add` does not (an
/// unlocked one would print `changed`), nor does a `rustup run --install`.
///
/// rustup never installs on its own, which only the shim's lock may do: the fleet toolchain's
/// own `cargo`, run by its path past the shim, says the toolchain is missing (with rustup's
/// auto-install on it would install it unlocked, and print `ran`). And a `cargo +toolchain` that a
/// rustup proxy started, which the shim otherwise leaves alone, still installs under the lock.
#[test]
fn two_concurrent_auto_installs_are_serialised_by_the_shim() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("flock") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux or flock, so the repo's \
             install lock was NOT exercised",
        );
    }
    let (root, prefix, _pins) = versions_fleet("rustlock");
    bootstrap_toolchain(&root, FAKE_RUSTUP.as_bytes());
    let store = root.join("skein/repos/rustlock/store/data");
    ensure_store(&store).expect("a managed store");
    let tree =
        PathBuf::from(box_root(&skein::util::Name::new("rustlock-main").unwrap())).join("tree");
    fs::create_dir_all(&tree).unwrap();
    fs::write(
        tree.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.90.0\"\n",
    )
    .unwrap();
    let direct = root.join("boxes/.skein/toolchain/cargo/bin/cargo");
    let direct = direct.display().to_string();
    let agent = &"{ cargo build > /tmp/a.out 2>/tmp/a.err & cargo build > /tmp/b.out 2>/tmp/b.err; wait; \
                   printf 'a %s\\n' \"$(cat /tmp/a.out)\"; printf 'b %s\\n' \"$(cat /tmp/b.out)\"; \
                   exec 9>>\"$SKEIN_REPO_TOOLS/.locks/tools\"; flock 9; \
                   printf 'held %s\\n' \"$(timeout 20 cargo build 2>&1 || echo waited)\"; \
                   printf 'show %s\\n' \"$(timeout 20 rustup show 2>&1 || echo waited)\"; \
                   printf 'which %s\\n' \"$(timeout 20 rustup which rustc 2>&1 || echo waited)\"; \
                   printf 'target %s\\n' \"$(timeout 5 rustup target add wasm32-unknown-unknown 2>/dev/null || echo waited)\"; \
                   printf 'runinstall %s\\n' \"$(timeout 5 rustup run --install 1.94.0 rustc 2>/dev/null || echo waited)\"; \
                   exec 9>&-; \
                   rustup toolchain install 1.91.0 > /tmp/c.out 2>&1 & rustup component add clippy > /tmp/d.out 2>&1; wait; \
                   printf 'direct %s\\n' \"$(@DIRECT@ +1.93.0 build 2>/dev/null)\"; \
                   printf 'nested %s\\n' \"$(RUSTUP_TOOLCHAIN_SOURCE=env RUSTUP_TOOLCHAIN=1.90.0 cargo +1.92.0 build 2>/dev/null)\"; \
                 } > /tmp/rs.tmp && mv /tmp/rs.tmp /tmp/rs.report; exec sleep 300"
        .replace("@DIRECT@", &direct);
    let (_launched, anchor, report) = start_in_repo("rustlock-main", &prefix, &store, agent, "rs");
    end("rustlock-main", anchor);
    let log = fs::read_to_string(root.join("boxes/.repo-tools/rustlock/skein-test-installs.log"))
        .unwrap_or_default();
    let shape: Vec<&str> = log
        .lines()
        .map(|l| l.split(' ').next().unwrap_or(""))
        .collect();
    assert_eq!(
        shape,
        ["start", "end", "start", "end"],
        "two cargo runs at once did not install the missing toolchain exactly once, under the \
         lock, or a cargo +toolchain a proxy started did not install its own under it, or rustup \
         installed one itself, unlocked:\n{log}\n{report:?}"
    );
    assert_eq!(
        field(&report, "direct"),
        "missing 1.93.0",
        "the fleet toolchain's own cargo, run past the shim, did not refuse a missing toolchain: \
         {report:?}"
    );
    assert_eq!(
        field(&report, "nested"),
        "ran 1.92.0",
        "a cargo +toolchain that a rustup proxy started did not get its toolchain: {report:?}"
    );
    assert_eq!(
        field(&report, "runinstall"),
        "waited",
        "rustup run --install ran while another process held the repo's lock: {report:?}"
    );
    for run in ["a", "b"] {
        assert_eq!(
            field(&report, run),
            "ran 1.90.0",
            "run {run} did not build with the toolchain the other installed: {report:?}"
        );
    }
    assert_eq!(
        field(&report, "held"),
        "ran 1.90.0",
        "a build whose toolchain is there waited on the install lock: {report:?}"
    );
    for read in ["show", "which"] {
        assert_eq!(
            field(&report, read),
            "ran 1.90.0",
            "rustup {read}, a read, waited on the lock or did not run: {report:?}"
        );
    }
    assert_eq!(
        field(&report, "target"),
        "waited",
        "rustup target add ran while another process held the repo's lock: {report:?}"
    );
    let changes =
        fs::read_to_string(root.join("boxes/.repo-tools/rustlock/skein-test-changes.log"))
            .unwrap_or_default();
    let shape: Vec<&str> = changes
        .lines()
        .map(|l| l.split(' ').next().unwrap_or(""))
        .collect();
    assert_eq!(
        shape,
        ["start", "end", "start", "end"],
        "an agent's rustup toolchain install and component add, made at once, were not run one \
         after the other under the repo's lock:\n{changes}\n{report:?}"
    );
}

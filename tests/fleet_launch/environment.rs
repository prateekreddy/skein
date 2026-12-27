//! What a box receives from the environment that started it or reached into it: the
//! session's allow-list, a crossing's, and the GitHub token a scoped box holds or does not.

use super::*;

/// **A box's session gets the launcher's allow-list of the environment, and nothing else from the
/// process that started it** (SKEIN-972).
///
/// The cockpit starts every box, so whatever the cockpit was started with used to be in every box:
/// `SKEIN_HOME`, and `SKEIN_LISTEN_INHERITED_ONLY`, which the doorway sets for the cockpit alone.
/// skein now removes everything not on `place::INHERITED_ENV`, each name with its reason, in front
/// of the launcher (`BoxSpec::render`).
///
/// Driven through the real mechanism: this process's environment stands for the cockpit's, because
/// `Place::exec` spawns the launcher exactly as `skein-server` does, and the answer is read from a
/// file the box's own agent wrote from inside its namespace. Asking the running box instead would
/// be wrong: a crossing enters through `nsenter` with an environment of its own and reports that.
///
/// What would make each assertion fail:
///   * the canary: putting `SKEIN_TEST_LEAK_CANARY` on the list, or deleting the filter. A name no
///     list would carry is what tells an allow-list from a deny-list of the names noticed so far.
///   * the cockpit's three: deleting the filter.
///   * `FOREIGN_TEST_LEAK_CANARY`: a filter that unsets only `SKEIN_*` names, which passes every
///     other canary here because they all carry that prefix.
///   * the exported function: dropping the `env "${skein_odd[@]}"` in front of the launcher
///     (`BoxSpec::render`), which removes the names bash cannot unset.
///   * `SANDBOX_NAME`: a filter that removes everything, which would also take the proxy and the
///     credential placeholders every box needs.
///   * `SKEIN_BOX`: running the filter after the spec's identity is set rather than before it.
///   * what `skein box-start` consumes: a name dropped from `place::BOX_START_REMOVES`, or not
///     removed by `fleet::boxstart::exec_bwrap`; and its notice said on stdout.
///   * `SKEIN_IN_BOX`: `BoxSpec::identity_env` no longer setting `SKEIN_IN_BOX=1` (SKEIN-1086).
///
/// Only names and two chosen values leave the box: the fixture is kept when a test fails, and the
/// environment of a developer's box carries real credentials.
#[test]
fn a_box_session_inherits_only_its_allow_list() {
    let _env = env_lock();
    // The real crossing is the subject, as in the test above.
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so it cannot host a box",
        );
    }
    // Its own name, so its cgroup cannot be another test's, in this binary or in another run.
    let name = "envlist-main";
    let root = scratch_named("env");
    let sandbox_home = sandbox_home_with_agent(&root);

    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        // What must not arrive: a name nobody would list, and the cockpit's own three.
        .set("SKEIN_TEST_LEAK_CANARY", "skein-test-canary")
        // And one with no `SKEIN_` prefix: a filter that strips only skein's own names would
        // pass every other canary here, and a cloud credential in the cockpit's environment is
        // exactly that shape.
        .set("FOREIGN_TEST_LEAK_CANARY", "foreign-test-canary")
        .set("SKEIN_LISTEN_INHERITED_ONLY", "1")
        .set("SKEIN_IN_FLEET", "1")
        .set("BASH_FUNC_skein_leak%%", "() {  echo leaked\n}")
        // A name that is not an identifier, which bash can neither hold nor unset.
        .set("SKEIN_TEST_ODD-NAME", "1")
        // What must: one of the sandbox's own, which is on the list.
        .set("SANDBOX_NAME", "skein-test-allowed");
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh");

    // Written to a temporary name and moved, so the poll below never reads half a report. The
    // canary's value is spelled in two pieces so this command line cannot be what matches it.
    let agent = "{ printf 'canary %s\\n' \"$(env | grep -c 'skein-test-cana''ry')\"; \
                 printf 'allowed %s\\n' \"${SANDBOX_NAME-}\"; \
                 printf 'inbox %s\\n' \"${SKEIN_IN_BOX-}\"; \
                 if type skein_leak >/dev/null 2>&1; then echo 'fn defined'; else echo 'fn absent'; fi; \
                 env | cut -d= -f1 | sed 's/^/name /'; } > /tmp/env.tmp && mv /tmp/env.tmp /tmp/env.report; \
                 exec sleep 300";
    let launched = sandbox_itself(FLEET)
        .exec(
            &session_script(&skein::util::Name::new(name).unwrap(), "skein-agent", agent),
            Duration::from_secs(60),
        )
        .expect("start the box");
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");

    let report_path = PathBuf::from(format!(
        "{}/tmp/env.report",
        box_root(&skein::util::Name::new(name).unwrap())
    ));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !report_path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let report = fs::read_to_string(&report_path).unwrap_or_default();
    // And the environment of the box's tmux server, which every window and pane in the box is made
    // from. Needed beside the pane's own report because this box is uncovered, so its pane starts
    // behind the launcher's `sh -c` banner wrapper — and dash drops a variable whose name is not an
    // identifier, which an exported function's `BASH_FUNC_<name>%%` is not. A covered box has no
    // wrapper, so the pane alone would be asking a question this fixture answers by accident.
    // Names only, for the reason the report is.
    let server_env: Vec<String> = Command::new("tmux")
        .args([
            "-S",
            &box_sock(&skein::util::Name::new(name).unwrap()),
            "show-environment",
            "-g",
        ])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.split_once('=').map(|(n, _)| n.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let limits = fs::read_to_string(format!(
        "{}/limits.state",
        box_state(&skein::util::Name::new(name).unwrap())
    ))
    .unwrap_or_default();
    // Ended before asserting, so a failure leaves no box running; `Scratch` would stop it too.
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

    assert!(
        !report.is_empty(),
        "the box's agent never wrote its environment, so nothing below would be about a box"
    );
    let field = |key: &str| {
        report
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{key} ")))
            .unwrap_or("")
            .to_string()
    };
    let names: Vec<&str> = report
        .lines()
        .filter_map(|l| l.strip_prefix("name "))
        .collect();
    let held: Vec<&&str> = skein::place::BOX_START_REMOVES
        .iter()
        .filter(|n| names.contains(*n) || server_env.iter().any(|s| s == *n))
        .collect();
    assert!(
        held.is_empty(),
        "the box holds what `skein box-start` was to consume: {held:?}"
    );
    // This box is uncovered, so its start has a notice to say; what the start prints is also where
    // the box's own login profile prints, so a notice there is one a box could forge (SKEIN-1498).
    assert!(
        !launched.contains("UNCOVERED"),
        "the start said its notice on stdout: {launched}"
    );
    assert!(
        !names.contains(&"SKEIN_TEST_LEAK_CANARY") && field("canary") == "0",
        "a variable on no list reached the box from the process that started it, so a box still \
         inherits the cockpit's environment rather than the launcher's allow-list: {names:?}"
    );
    assert!(
        !names.contains(&"FOREIGN_TEST_LEAK_CANARY"),
        "a variable with no SKEIN_ prefix and on no list reached the box, so the launcher's filter \
         strips skein's own names rather than everything off its list: {names:?}"
    );
    for cockpit in [
        "SKEIN_LISTEN_INHERITED_ONLY",
        "SKEIN_IN_FLEET",
        "SKEIN_HOME",
    ] {
        assert!(
            !names.contains(&cockpit),
            "{cockpit} is the cockpit's, and it reached the box: {names:?}"
        );
    }
    assert!(
        server_env.iter().any(|n| n == "HOME"),
        "the box's tmux server reported no environment, so the two checks below would be about \
         nothing: {server_env:?}"
    );
    assert!(
        !server_env.iter().any(|n| n == "SKEIN_TEST_LEAK_CANARY"
            || n == "FOREIGN_TEST_LEAK_CANARY"
            || n.contains(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))),
        "the box's tmux server, which every window in the box is made from, carries the canary, \
         an exported function or another name that is not an identifier from the cockpit's \
         environment: {server_env:?}"
    );
    assert_eq!(
        field("fn"),
        "absent",
        "an exported shell function from the cockpit's environment is defined in the box"
    );
    assert_eq!(
        field("allowed"),
        "skein-test-allowed",
        "SANDBOX_NAME is on the allow-list and did not arrive, so the filter is removing what a box \
         needs rather than what it was not given: {names:?}"
    );
    assert_eq!(
        field("inbox"),
        "1",
        "the launcher did not mark the session as a box, so a skein-server started in it would \
         honour $SKEIN_NO_API_AUTH on the fleet's shared network namespace (SKEIN-1086): {names:?}"
    );
    assert!(
        names.contains(&"SKEIN_BOX"),
        "the launcher exports SKEIN_BOX on purpose and the box does not have it, so the filter ran \
         over the launcher's own exports: {names:?}"
    );
}

/// **Two boxes in one sandbox each have their own `SANDBOX_VM_ID`, so a hook that shards by it
/// writes two shards** (SKEIN-329, the owner's option A of 2026-12-14).
///
/// Hooks skein did not write, a repo's own in its store, name the box as
/// `vmid="${SANDBOX_VM_ID:-$(hostname 2>/dev/null || echo unknown)}"` and append to `<vmid>.tsv`
/// so that boxes sharing a folder each keep a shard. Measured in a real fleet: with the sandbox's
/// value in every box, one fused file held 157 sessions. The launcher now
/// sets `SANDBOX_VM_ID` to the box's name beside `SKEIN_BOX`, and keeps the sandbox's value off its
/// list.
///
/// Driven through the real mechanism: this process's environment stands for skein-server's, with
/// `SANDBOX_VM_ID` set to the sandbox's name as sbx sets it; two real boxes are started by the
/// real launcher; each box's agent runs a hook shaped exactly like the measured one, writing into
/// one folder both can reach. The hostname is not changed, and is the same in both, so the
/// fallback cannot be what splits them.
///
/// What would make it fail: putting `SANDBOX_VM_ID` back on `place::INHERITED_ENV` and
/// dropping it from `BoxSpec::identity_env`, which passes the sandbox's value through and leaves
/// one shard named after the sandbox with both sessions in it; or dropping it from the spec alone,
/// which leaves the sandbox's value off the list and every box falling back to the one hostname.
#[test]
fn a_hook_sharding_by_sandbox_vm_id_writes_one_shard_per_box() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so it cannot host a box",
        );
    }
    // Their own names, so their cgroups cannot be another test's.
    let boxes = ["vmid-one", "vmid-two"];
    let root = scratch_named("vmid");
    let sandbox_home = sandbox_home_with_agent(&root);
    let journal = root.join("journal");
    fs::create_dir_all(&journal).unwrap();
    // The measured hook's identity line, verbatim, and the shard-per-box append it feeds.
    let hook = root.join("wf-journal.sh");
    fs::write(
        &hook,
        "#!/bin/sh\n\
         vmid=\"${SANDBOX_VM_ID:-$(hostname 2>/dev/null || echo unknown)}\"\n\
         printf '%s\\t%s\\n' \"$2\" \"${SKEIN_BOX-}\" >> \"$1/$vmid.tsv\"\n",
    )
    .unwrap();

    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        // The sandbox's own, as sbx sets it for everything in the sandbox: the same in both boxes.
        .set("SANDBOX_VM_ID", "skein-fleet");
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh");

    let mut anchors = Vec::new();
    for name in boxes {
        let agent = format!(
            "sh '{}' '{}' 'session-{name}'; : > /tmp/hook.done; exec sleep 300",
            hook.display(),
            journal.display()
        );
        let launched = sandbox_itself(FLEET)
            .exec(
                &session_script(
                    &skein::util::Name::new(name).unwrap(),
                    "skein-agent",
                    &agent,
                ),
                Duration::from_secs(60),
            )
            .expect("start the box");
        anchors.push((
            name,
            anchor_from_launch(&launched).expect("the launcher reports its anchor pid"),
        ));
    }
    let done = |name: &str| {
        PathBuf::from(format!(
            "{}/tmp/hook.done",
            box_root(&skein::util::Name::new(name).unwrap())
        ))
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while !boxes.iter().all(|n| done(n).exists()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut shards: Vec<(String, String)> = fs::read_dir(&journal)
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| {
                    (
                        e.file_name().to_string_lossy().into_owned(),
                        fs::read_to_string(e.path()).unwrap_or_default(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    shards.sort();
    let ran: Vec<bool> = boxes.iter().map(|n| done(n).exists()).collect();
    // Ended before asserting, so a failure leaves no box running; `Scratch` would stop them too.
    for (name, anchor) in &anchors {
        let _ = Command::new("tmux")
            .args([
                "-S",
                &box_sock(&skein::util::Name::new(name).unwrap()),
                "kill-server",
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        anchor_gone(*anchor);
        let limits = fs::read_to_string(format!(
            "{}/limits.state",
            box_state(&skein::util::Name::new(name).unwrap())
        ))
        .unwrap_or_default();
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

    assert_eq!(
        ran,
        [true, true],
        "a box's agent never ran the hook, so nothing below would be about two boxes: {shards:?}"
    );
    assert_eq!(
        shards,
        [
            (
                "vmid-one.tsv".to_string(),
                "session-vmid-one\tvmid-one\n".to_string()
            ),
            (
                "vmid-two.tsv".to_string(),
                "session-vmid-two\tvmid-two\n".to_string()
            ),
        ],
        "two boxes in one sandbox did not each write a shard named after themselves, so a hook \
         that names the box by $SANDBOX_VM_ID still gets the sandbox's value (or the one hostname) \
         and fuses every box's sessions into one file; each line is the session, then $SKEIN_BOX, \
         which $SANDBOX_VM_ID must equal"
    );
}

/// **A crossing into a box gets the same allow-list its session did, and is marked as in a box**
/// (SKEIN-1085).
///
/// The test above is about the session, which the launcher starts. This is the other way in: a
/// `Place` crossing, which `nsenter`s from skein-server with the server's environment — the path
/// provisioning, the attach shell, the pane observer and a model call all take. Driven the same
/// way: this process's environment stands for the cockpit's, a real box is started, placed, and
/// crossed into with `Place::exec`, and the crossing reports its own environment from inside the
/// namespace.
///
/// What would make each assertion fail:
///   * the canary and the cockpit's three: deleting the filter in `Place::enter`
///     (`keep_only_listed`), or putting the canary on the launcher's list.
///   * `FOREIGN_TEST_LEAK_CANARY`: a filter that unsets only `SKEIN_*` names.
///   * the exported function and the odd name: dropping `"${skein_odd[@]}"` from the `exec env`.
///   * `SANDBOX_NAME`: a filter that keeps nothing, or one reading an empty list.
///   * `TERM`: dropping it from `CROSSING_ALSO`, which leaves an attach with no terminal to draw on.
///   * `SKEIN_IN_BOX`: deleting `SKEIN_IN_BOX=1` from the crossing's `exec`.
///   * `SANDBOX_VM_ID`: dropping it from `Place::wrap`, which leaves a crossing with none, or
///     putting it back on the launcher's list without that, which leaves it the sandbox's.
///   * that the report is from inside the box at all: the mount namespace it read equals the
///     anchor's, which fails if the crossing ever stopped entering.
///
/// Names and three chosen values only leave the box, for the reason the test above gives.
#[test]
fn a_crossing_into_a_box_carries_only_its_allow_list() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so it cannot host a box",
        );
    }
    let name = "crossenv-main";
    let root = scratch_named("crossenv");
    let sandbox_home = sandbox_home_with_agent(&root);

    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        .set("SKEIN_TEST_LEAK_CANARY", "skein-test-canary")
        // And one with no `SKEIN_` prefix: a filter that strips only skein's own names would
        // pass every other canary here, and a cloud credential in the cockpit's environment is
        // exactly that shape.
        .set("FOREIGN_TEST_LEAK_CANARY", "foreign-test-canary")
        .set("SKEIN_LISTEN_INHERITED_ONLY", "1")
        .set("SKEIN_IN_FLEET", "1")
        .set("BASH_FUNC_skein_leak%%", "() {  echo leaked\n}")
        .set("SKEIN_TEST_ODD-NAME", "1")
        .set("SANDBOX_NAME", "skein-test-allowed")
        .set("TERM", "skein-test-term")
        // Set here so that it arriving says the crossing set it, not that it was inherited.
        .set("SKEIN_IN_BOX", "0")
        // The sandbox's own, which a crossing must replace with the box's name (SKEIN-329).
        .set("SANDBOX_VM_ID", "skein-fleet");
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh");

    let launched = sandbox_itself(FLEET)
        .exec(
            &session_script(
                &skein::util::Name::new(name).unwrap(),
                "skein-agent",
                "exec sleep 300",
            ),
            Duration::from_secs(60),
        )
        .expect("start the box");
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
    let ns_start = sh(&format!(
        "sed -n 's/.*) //p' /proc/{anchor}/stat | cut -d' ' -f20"
    ))
    .trim()
    .parse::<u64>()
    .expect("the anchor's start time");
    record_place(
        name,
        &PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: anchor,
            home: sandbox_home.display().to_string(),
            tree: "/".into(),
            sock: box_sock(&skein::util::Name::new(name).unwrap()),
            generation: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .expect("a boot id")
                .trim()
                .to_string(),
            ns_start,
            ..Default::default()
        },
    )
    .expect("place the box");

    // The canary's value is spelled in two pieces so this command line cannot be what matches it.
    let crossed = place_of(&skein::util::Name::new(name).unwrap())
        .expect("placed")
        .exec(
            "printf 'canary %s\\n' \"$(env | grep -c 'skein-test-cana''ry')\"; \
         printf 'allowed %s\\n' \"${SANDBOX_NAME-}\"; \
         printf 'term %s\\n' \"${TERM-}\"; \
         printf 'inbox %s\\n' \"${SKEIN_IN_BOX-}\"; \
         printf 'vmid %s\\n' \"${SANDBOX_VM_ID-}\"; \
         printf 'mnt %s\\n' \"$(readlink /proc/self/ns/mnt)\"; \
         if type skein_leak >/dev/null 2>&1; then echo 'fn defined'; else echo 'fn absent'; fi; \
         env | cut -d= -f1 | sed 's/^/name /'",
            Duration::from_secs(30),
        );
    let anchor_mnt = fs::read_link(format!("/proc/{anchor}/ns/mnt"))
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let limits = fs::read_to_string(format!(
        "{}/limits.state",
        box_state(&skein::util::Name::new(name).unwrap())
    ))
    .unwrap_or_default();
    forget_place(name);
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

    let report = crossed.expect("the crossing into the box did not run");
    let field = |key: &str| {
        report
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{key} ")))
            .unwrap_or("")
            .to_string()
    };
    let names: Vec<&str> = report
        .lines()
        .filter_map(|l| l.strip_prefix("name "))
        .collect();
    assert!(
        !anchor_mnt.is_empty() && field("mnt") == anchor_mnt,
        "the crossing did not run in the box's mount namespace, so nothing below is about a box: \
         {:?} against the anchor's {anchor_mnt:?}",
        field("mnt")
    );
    assert!(
        !names.contains(&"SKEIN_TEST_LEAK_CANARY") && field("canary") == "0",
        "a variable on no list crossed into the box, so a crossing still carries the cockpit's \
         whole environment rather than the launcher's allow-list: {names:?}"
    );
    assert!(
        !names.contains(&"FOREIGN_TEST_LEAK_CANARY"),
        "a variable with no SKEIN_ prefix and on no list crossed into the box, so the crossing's \
         filter strips skein's own names rather than everything off its list: {names:?}"
    );
    for cockpit in [
        "SKEIN_LISTEN_INHERITED_ONLY",
        "SKEIN_IN_FLEET",
        "SKEIN_HOME",
    ] {
        assert!(
            !names.contains(&cockpit),
            "{cockpit} is the cockpit's, and it crossed into the box: {names:?}"
        );
    }
    assert!(
        !names
            .iter()
            .any(|n| n.contains(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))),
        "a name that is not an identifier — an exported function or an odd name — crossed into \
         the box: {names:?}"
    );
    assert_eq!(
        field("fn"),
        "absent",
        "an exported shell function from the cockpit's environment is defined in the crossing"
    );
    assert_eq!(
        field("allowed"),
        "skein-test-allowed",
        "SANDBOX_NAME is on the allow-list and did not cross, so the filter removes what a box \
         needs rather than what it was not given: {names:?}"
    );
    assert_eq!(
        field("term"),
        "skein-test-term",
        "TERM did not cross, so `tmux attach-session` in an attach crossing has no terminal to \
         draw on: {names:?}"
    );
    assert_eq!(
        field("inbox"),
        "1",
        "the crossing did not mark what it runs as in a box, so a skein-server started from it \
         would honour $SKEIN_NO_API_AUTH on the fleet's shared network namespace: {names:?}"
    );
    assert_eq!(
        field("vmid"),
        name,
        "a crossing into a box does not have the box's name as $SANDBOX_VM_ID, so a hook that \
         names the box by it files a crossing's work under another name than the session's \
         (SKEIN-329): {names:?}"
    );
}

/// `session_script`'s `KEY='value'` assignment for `key`, replaced by `KEY=value`.
///
/// Asserted to have found it, so a renamed or re-quoted assignment fails here, by name, rather than
/// leaving the launch on whatever the fixture's config chose and every assertion after it about a
/// box of the other kind.
pub(super) fn with_launch_env(script: &str, key: &str, value: &str) -> String {
    let at = script
        .find(&format!("{key}="))
        .unwrap_or_else(|| panic!("session_script no longer sets {key}: {script}"));
    let end = at
        + script[at..]
            .find(' ')
            .expect("an assignment followed by more");
    format!("{}{key}={value}{}", &script[..at], &script[end..])
}

/// **A crossing into a box carries no `GH_TOKEN`, never the fleet's** (SKEIN-1095, SKEIN-1332,
/// SKEIN-1643).
///
/// The launcher removes `GH_TOKEN` for every box, whether or not an own-repo token is placed
/// (git and `gh` read that file on every call instead), and drops the sandbox's placeholder
/// `ANTHROPIC_API_KEY` from every box (SKEIN-1813). A crossing is
/// spawned by skein-server, whose environment has the fleet's token; this is that crossing, for
/// real, into three real boxes started from this process's environment:
///
///   * `scoped`: an own-repo token planted where the launcher reads it, and a Claude login in the
///     box's private home.
///   * `bare`: with no own-repo token placed.
///   * `unserved`: what the fixture's config gives — it can issue no write token, and the box has
///     no repository. Before SKEIN-1643 that gave it the `fleet` scope and the fleet's token.
///
/// What would make each assertion fail:
///   * the session's `gh`: the launcher no longer dropping the fleet's token, or exporting the
///     placed own-repo token again (SKEIN-1332: a forgotten key would then go on working from
///     `$GH_TOKEN`). It is the baseline the crossing's `gh` is held to.
///   * the crossing's `gh` for `scoped` and `bare`: deleting `as_the_session_holds` from
///     `Place::enter`, which carries skein-server's `skein-test-fleet-token` in.
///   * the API keys against the session, and `anthropic` being `none` in every box: `GH_TOKEN`
///     alone taken from the session, the API keys left as skein-server's.
///   * `openai` kept: the API keys unset unconditionally rather than as the session holds them.
///   * the session's `gh` for `unserved`: the `fleet` scope coming back for a fleet that can issue
///     no token, which is what it was given until the owner removed that scope on 2026-12-10.
///
/// Only `skein-test-` values exist in this environment, so the reports carry values.
#[test]
fn a_crossing_into_a_scoped_box_carries_its_own_github_token_or_none() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so it cannot host a box",
        );
    }
    let root = scratch_named("ghscope");
    let sandbox_home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        .set("GH_TOKEN", "skein-test-fleet-token")
        // The sandbox's own placeholder, the one value the launcher removes from every box.
        .set("ANTHROPIC_API_KEY", "proxy-managed")
        .set("OPENAI_API_KEY", "skein-test-proxy-key");
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh");

    let report = "printf 'gh %s\\nanthropic %s\\nopenai %s\\n' \"${GH_TOKEN-none}\" \
                  \"${ANTHROPIC_API_KEY-none}\" \"${OPENAI_API_KEY-none}\"";
    let mut seen = Vec::new();
    for (case, name) in [
        ("scoped", "ghscope-main"),
        ("bare", "ghbare-main"),
        ("unserved", "ghfleet-main"),
    ] {
        let mut script = session_script(
            &skein::util::Name::new(name).unwrap(),
            "skein-agent",
            &format!(
                "{{ {report}; }} > /tmp/s.tmp && mv /tmp/s.tmp /tmp/session.report; exec sleep 300"
            ),
        );
        assert!(
            !script.contains("SKEIN_GIT_SCOPE"),
            "skein still tells the launcher a GitHub scope, so a box can be started unscoped: \
             {script}"
        );
        if case != "unserved" {
            script = with_launch_env(&script, "SKEIN_BOX_REPO", "example/thing");
        }
        if case == "scoped" {
            let tokens =
                PathBuf::from(box_state(&skein::util::Name::new(name).unwrap())).join("git-tokens");
            fs::create_dir_all(&tokens).unwrap();
            fs::write(tokens.join("example%2Fthing"), "skein-test-box-token").unwrap();
            let claude = PathBuf::from(box_root(&skein::util::Name::new(name).unwrap()))
                .join("home/.claude");
            fs::create_dir_all(&claude).unwrap();
            fs::write(
                claude.join(".credentials.json"),
                r#"{"claudeAiOauth":{"accessToken":"skein-test-access","refreshToken":"skein-test-refresh"}}"#,
            )
            .unwrap();
        }
        let launched = sandbox_itself(FLEET)
            .exec(&script, Duration::from_secs(60))
            .unwrap_or_else(|e| panic!("start the {case} box: {e}"));
        // What the box is born as, which the placement record keeps and the board compares with
        // the configuration (SKEIN-1331), decided by its spec since SKEIN-1518: the cover an
        // unmatched name gets, and no telemetry plugin. What would
        // make these fail: the spec reading the switch's input rather than deciding.
        let born =
            skein::fleet::BoxSpec::for_box(&skein::util::Name::new(name).unwrap(), &mut |_| {})
                .unwrap()
                .born(name);
        assert_eq!(
            (born.spec.exposure().spelled(), born.spec.telemetry),
            ("uncovered", false),
            "the {case} box's spec did not decide what it was born as"
        );
        let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
        let ns_start = sh(&format!(
            "sed -n 's/.*) //p' /proc/{anchor}/stat | cut -d' ' -f20"
        ))
        .parse::<u64>()
        .expect("the anchor's start time");
        record_place(
            name,
            &PlaceRecord {
                sandbox: FLEET.into(),
                ns_pid: anchor,
                home: sandbox_home.display().to_string(),
                tree: "/".into(),
                sock: box_sock(&skein::util::Name::new(name).unwrap()),
                generation: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                    .expect("a boot id")
                    .trim()
                    .to_string(),
                ns_start,
                ..Default::default()
            },
        )
        .expect("place the box");
        let crossed = place_of(&skein::util::Name::new(name).unwrap())
            .expect("placed")
            .exec(report, Duration::from_secs(30));
        let session_path = PathBuf::from(format!(
            "{}/tmp/session.report",
            box_root(&skein::util::Name::new(name).unwrap())
        ));
        let deadline = Instant::now() + Duration::from_secs(30);
        while !session_path.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let session = fs::read_to_string(&session_path).unwrap_or_default();
        let limits = fs::read_to_string(format!(
            "{}/limits.state",
            box_state(&skein::util::Name::new(name).unwrap())
        ))
        .unwrap_or_default();
        forget_place(name);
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
        seen.push((case, session, crossed.map_err(|e| e.to_string())));
    }

    let field = |text: &str, key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{key} ")))
            .unwrap_or("")
            .to_string()
    };
    for (case, session, crossed) in &seen {
        let crossed = crossed
            .as_ref()
            .unwrap_or_else(|e| panic!("the crossing into the {case} box did not run: {e}"));
        // The GitHub token every box is given, pinned: this is the property itself. None, in
        // every case — the launcher's environment holds the fleet's token, and no box keeps it.
        let gh = "none";
        assert_eq!(
            field(session, "gh"),
            gh,
            "the {case} box's own session does not hold the GH_TOKEN the launcher gives that kind \
             of box, so the crossing assertions below have no baseline: {session:?}"
        );
        assert_eq!(
            field(crossed, "gh"),
            gh,
            "a crossing into the {case} box carries a GH_TOKEN other than the one its session \
             holds: skein-test-fleet-token into a box is SKEIN-1095: {crossed:?}"
        );
        // The API keys follow the session, whatever it was given.
        for (key, name) in [
            ("anthropic", "ANTHROPIC_API_KEY"),
            ("openai", "OPENAI_API_KEY"),
        ] {
            assert_eq!(
                field(crossed, key),
                field(session, key),
                "a crossing into the {case} box carries a {name} other than the one its session \
                 holds: crossing {crossed:?}, session {session:?}"
            );
        }
        // And one of each, pinned, so the comparison above cannot pass with both sides the same
        // for the wrong reason: the placeholder dropped from every box, login or none, and a key
        // that is not the placeholder kept.
        assert_eq!(
            field(crossed, "anthropic"),
            "none",
            "a crossing into the {case} box carries the sandbox's placeholder ANTHROPIC_API_KEY, \
             which no box is given (SKEIN-1813): {crossed:?}"
        );
        assert_eq!(
            field(crossed, "openai"),
            "skein-test-proxy-key",
            "a crossing into the {case} box lost the \
             OPENAI_API_KEY its session was given: {crossed:?}"
        );
    }
}

/// **`gh` in a running scoped box uses the token placed for it now, not the one the box started
/// with, and a forgotten token is nowhere in the box's environment** (SKEIN-1240, SKEIN-1332).
///
/// Replacing a key in Settings rewrites the box's placed token file at once, and forgetting one
/// removes it. An exported `GH_TOKEN` would be a snapshot taken when the launcher ran, held by
/// every process in the box (and every crossing, which copies it from the box's tmux server) until
/// the box is restarted, so the launcher exports none. The `gh` shim the launcher binds over the
/// real `gh` reads the file on every call instead. Driven for
/// real: a real box, the real `gh` behind the shim, and `gh auth token`, which prints the
/// credential `gh` resolved without reaching GitHub. Only `skein-test-` values are placed here.
///
/// The box's own session shell is the long-lived process the owner reported: it asks once, waits
/// while the test replaces the file, then asks again, all with one environment.
///
/// What would make each assertion fail:
///   * `before`'s `gh`: the shim not reading the placed own-repo token. It is the baseline.
///   * every `env`: the launcher exporting the placed token as `GH_TOKEN` again (SKEIN-1332), which
///     leaves `removed`'s environment holding a key that was forgotten.
///   * `after` in the session, and the crossing's `gh`: the shim gone, so `gh` has nothing, or a
///     shim that reads the file once — the SKEIN-1240 bug.
///   * the chosen token: a shim that replaces every `GH_TOKEN` unconditionally, which would take
///     the owner's own token away from a review crossing.
///   * `removed`: a shim that leaves the old exported value in place when no file is placed, so a
///     revoked key would go on being presented.
///
/// **Hermetic against the machine's own GitHub login** (SKEIN-1342). On a fleet box the `gh` the
/// launcher finds is that box's own shim, which supplies that box's real token whenever it is
/// handed none; the launcher wraps the binary behind it instead, and `removed` fails if it does
/// not. Every failure message goes through `redacted`, so a credential that is not one of this
/// test's own `skein-test-` values is never printed, and the comparisons are `assert!` rather than
/// `assert_eq!`, whose `left`/`right` would print the raw value.
#[test]
fn gh_in_a_running_box_uses_the_token_placed_now() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("gh") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux or gh, so it cannot host a \
             box with gh in it",
        );
    }
    let name = "ghlive-main";
    let root = scratch_named("ghlive");
    let sandbox_home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    // Everything `gh` reads a credential from, pinned to nothing of the machine's (SKEIN-1342):
    // its config directory and the XDG one it falls back to, the session bus its keyring is
    // reached through, and every token variable it honours. `GH_TOKEN` is set rather than unset,
    // to the fleet's stand-in, because a scoped box dropping it is part of what is tested. The box
    // itself inherits only the launcher's allow-list, which carries none of the rest; pinning them
    // here keeps the host side of this test from depending on that.
    let gh_config = root.join("gh-config");
    fs::create_dir_all(&gh_config).unwrap();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        .set("GH_TOKEN", "skein-test-fleet-token")
        .set("GH_CONFIG_DIR", &gh_config)
        .set("XDG_CONFIG_HOME", root.join("xdg-config"))
        .unset("GITHUB_TOKEN")
        .unset("GH_ENTERPRISE_TOKEN")
        .unset("GITHUB_ENTERPRISE_TOKEN")
        .unset("DBUS_SESSION_BUS_ADDRESS");
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh");

    // `gh auth token` exits non-zero with nothing on stdout when it has no credential.
    let report = "t=$(gh auth token 2>/dev/null); printf 'gh %s\\nenv %s\\n' \"${t:-none}\" \
                  \"${GH_TOKEN-none}\"";
    let mut script = session_script(
        &skein::util::Name::new(name).unwrap(),
        "skein-agent",
        &format!(
            "{{ {report}; }} > /tmp/b.tmp && mv /tmp/b.tmp /tmp/before; \
             while [ ! -e /tmp/go ]; do sleep 0.1; done; \
             {{ {report}; }} > /tmp/a.tmp && mv /tmp/a.tmp /tmp/after; exec sleep 300"
        ),
    );
    script = with_launch_env(&script, "SKEIN_BOX_REPO", "example/thing");
    let tokens =
        PathBuf::from(box_state(&skein::util::Name::new(name).unwrap())).join("git-tokens");
    fs::create_dir_all(&tokens).unwrap();
    let placed = tokens.join("example%2Fthing");
    fs::write(&placed, "skein-test-box-token-old").unwrap();

    let launched = sandbox_itself(FLEET)
        .exec(&script, Duration::from_secs(60))
        .unwrap_or_else(|e| panic!("start the box: {e}"));
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
    let ns_start = sh(&format!(
        "sed -n 's/.*) //p' /proc/{anchor}/stat | cut -d' ' -f20"
    ))
    .parse::<u64>()
    .expect("the anchor's start time");
    record_place(
        name,
        &PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: anchor,
            home: sandbox_home.display().to_string(),
            tree: "/".into(),
            sock: box_sock(&skein::util::Name::new(name).unwrap()),
            generation: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .expect("a boot id")
                .trim()
                .to_string(),
            ns_start,
            ..Default::default()
        },
    )
    .expect("place the box");

    let box_tmp = PathBuf::from(format!(
        "{}/tmp",
        box_root(&skein::util::Name::new(name).unwrap())
    ));
    let wait_for = |file: &str| {
        let path = box_tmp.join(file);
        let deadline = Instant::now() + Duration::from_secs(30);
        while !path.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        fs::read_to_string(&path).unwrap_or_default()
    };
    let before = wait_for("before");
    // The key is replaced the way `gitgate::refresh_tokens` replaces it: the file is rewritten
    // under a running box. Then the session's shell, still running with its first environment,
    // is let go to ask again.
    fs::write(&placed, "skein-test-box-token-new").unwrap();
    fs::write(box_tmp.join("go"), "").unwrap();
    let after = wait_for("after");
    let place = place_of(&skein::util::Name::new(name).unwrap()).expect("placed");
    let crossed = place.exec(report, Duration::from_secs(30));
    let chosen = place.exec(
        "t=$(GH_TOKEN=skein-test-chosen gh auth token 2>/dev/null); printf 'gh %s\\n' \"${t:-none}\"",
        Duration::from_secs(30),
    );
    fs::remove_file(&placed).unwrap();
    let removed = place.exec(report, Duration::from_secs(30));

    let limits = fs::read_to_string(format!(
        "{}/limits.state",
        box_state(&skein::util::Name::new(name).unwrap())
    ))
    .unwrap_or_default();
    forget_place(name);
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

    let field = |text: &str, key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{key} ")))
            .unwrap_or("")
            .to_string()
    };
    let crossed = crossed.unwrap_or_else(|e| panic!("the crossing did not run: {e}"));
    let chosen = chosen.unwrap_or_else(|e| panic!("the crossing did not run: {e}"));
    let removed = removed.unwrap_or_else(|e| panic!("the crossing did not run: {e}"));

    assert!(
        field(&before, "gh") == "skein-test-box-token-old",
        "gh in the box did not use its own placed token, so nothing below has a baseline: {}",
        redacted(&before)
    );
    for (when, report) in [
        ("at start", &before),
        ("after the key was replaced", &after),
        ("in a crossing", &crossed),
        ("after the key was forgotten", &removed),
    ] {
        assert!(
            field(report, "env") == "none",
            "the box's environment holds a GH_TOKEN {when}, which keeps working after the key is \
             forgotten or replaced (SKEIN-1332): {}",
            redacted(report)
        );
    }
    assert!(
        field(&after, "gh") == "skein-test-box-token-new",
        "gh in a session started before the key was replaced still uses the old one (SKEIN-1240): \
         {}",
        redacted(&after)
    );
    assert!(
        field(&crossed, "gh") == "skein-test-box-token-new",
        "gh in a crossing still uses the old key: {}",
        redacted(&crossed)
    );
    assert!(
        field(&chosen, "gh") == "skein-test-chosen",
        "a GH_TOKEN set on purpose for one call was replaced by the placed token, which would take \
         a review crossing's own credential away: {}",
        redacted(&chosen)
    );
    assert!(
        field(&removed, "gh") == "none",
        "with no token placed for this box any more, gh still presented one: {}",
        redacted(&removed)
    );
}

/// **git in a crossing into a scoped box presents the token placed for it, and reaches GitHub the
/// way the box's session does** (SKEIN-1644).
///
/// The launcher sets `SKEIN_GIT_TOKENS` and adds the GitHub hosts to `NO_PROXY` for every box,
/// each of which is scoped since SKEIN-1643, and a crossing takes from the box's session only the
/// names `place::session_exports` and `place::session_decides` list. Exported outside the session, the two never reached a
/// crossing: the credential helper exits with nothing when `SKEIN_GIT_TOKENS` is unset, so git run
/// through a crossing (per-box resume ran the agent headless that way until SKEIN-1735) had no
/// token, and
/// with skein-server's `NO_PROXY` it would have gone through the sandbox proxy, which never sees
/// this box's token, even if it had one. Driven for real: a real box, and `git credential fill`,
/// which runs the helper the launcher wired into the box's gitconfig without reaching GitHub. Only
/// `skein-test-` values are placed.
///
/// What would make each assertion fail:
///   * the session's `git`: the helper not wired, or not reading the placed file. It is the
///     baseline the crossing is held to.
///   * the crossing's `git`: dropping `SKEIN_GIT_TOKENS` from the session's export, which is
///     the bug.
///   * the crossing's `no_proxy`: dropping `NO_PROXY` from it, which leaves the crossing this
///     process's `skein-test-server.invalid`.
#[test]
fn git_in_a_crossing_into_a_scoped_box_presents_its_placed_token() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux or git, so it cannot host a \
             box with git in it",
        );
    }
    let name = "gitcross-main";
    let root = scratch_named("gitcross");
    let sandbox_home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    // skein-server's own route, which a crossing must not keep: no GitHub host in it.
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        .set("GH_TOKEN", "skein-test-fleet-token")
        .set("NO_PROXY", "skein-test-server.invalid")
        .set("no_proxy", "skein-test-server.invalid")
        .unset("GIT_ASKPASS")
        .unset("SSH_ASKPASS");
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh");

    // `git credential fill` exits non-zero with nothing on stdout when no helper answers and it
    // may not prompt.
    let report = "p=$(printf 'protocol=https\\nhost=github.com\\npath=example/thing.git\\n\\n' \
                  | GIT_TERMINAL_PROMPT=0 git credential fill 2>/dev/null \
                  | sed -n 's/^password=//p'); \
                  printf 'git %s\\nno_proxy %s\\n' \"${p:-none}\" \"${NO_PROXY-none}\"";
    let mut script = session_script(
        &skein::util::Name::new(name).unwrap(),
        "skein-agent",
        &format!("{{ {report}; }} > /tmp/s.tmp && mv /tmp/s.tmp /tmp/session; exec sleep 300"),
    );
    script = with_launch_env(&script, "SKEIN_BOX_REPO", "example/thing");
    let tokens =
        PathBuf::from(box_state(&skein::util::Name::new(name).unwrap())).join("git-tokens");
    fs::create_dir_all(&tokens).unwrap();
    fs::write(tokens.join("example%2Fthing"), "skein-test-box-token").unwrap();

    let launched = sandbox_itself(FLEET)
        .exec(&script, Duration::from_secs(60))
        .unwrap_or_else(|e| panic!("start the box: {e}"));
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
    let ns_start = sh(&format!(
        "sed -n 's/.*) //p' /proc/{anchor}/stat | cut -d' ' -f20"
    ))
    .parse::<u64>()
    .expect("the anchor's start time");
    record_place(
        name,
        &PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: anchor,
            home: sandbox_home.display().to_string(),
            tree: "/".into(),
            sock: box_sock(&skein::util::Name::new(name).unwrap()),
            generation: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .expect("a boot id")
                .trim()
                .to_string(),
            ns_start,
            ..Default::default()
        },
    )
    .expect("place the box");

    let session_path = PathBuf::from(format!(
        "{}/tmp/session",
        box_root(&skein::util::Name::new(name).unwrap())
    ));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !session_path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let session = fs::read_to_string(&session_path).unwrap_or_default();
    let crossed = place_of(&skein::util::Name::new(name).unwrap())
        .expect("placed")
        .exec(report, Duration::from_secs(30));

    let limits = fs::read_to_string(format!(
        "{}/limits.state",
        box_state(&skein::util::Name::new(name).unwrap())
    ))
    .unwrap_or_default();
    forget_place(name);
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

    let field = |text: &str, key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{key} ")))
            .unwrap_or("")
            .to_string()
    };
    let crossed = crossed.unwrap_or_else(|e| panic!("the crossing did not run: {e}"));
    assert!(
        field(&session, "git") == "skein-test-box-token",
        "git in the box's own session did not present its placed token, so nothing below has a \
         baseline: {}",
        redacted(&session)
    );
    assert!(
        field(&crossed, "git") == "skein-test-box-token",
        "git in a crossing into a scoped box did not present the token placed for it, which git \
         in the box's session does (SKEIN-1644): {}",
        redacted(&crossed)
    );
    let no_proxy = field(&crossed, "no_proxy");
    assert!(
        no_proxy == field(&session, "no_proxy") && no_proxy.split(',').any(|h| h == "github.com"),
        "a crossing into a scoped box does not reach GitHub direct as its session does: crossing \
         NO_PROXY {no_proxy:?}, session {:?}",
        field(&session, "no_proxy")
    );
}

/// What a plain box's session and a crossing into it each reported of the two names the launcher
/// exports beside `SKEIN_BOX`, and the two paths the box was started with.
struct StateAndScratch {
    /// `state <SKEIN_STATE or none>`, `statedir <yes|no>` (whether that names a directory from
    /// inside the box) and `scratch <CLAUDE_CODE_TMPDIR or none>`, written by the box's own agent.
    session: String,
    /// The same lines from a `Place::exec` crossing into that box.
    crossed: String,
    /// The state directory the launcher was handed for the box.
    state: String,
    /// The sandbox's home, which the box's `HOME` names.
    home: String,
}

/// Start a box named `<tag>-main`, have its agent report `SKEIN_STATE` and `CLAUDE_CODE_TMPDIR`,
/// cross into it with `Place::exec`, and have the crossing report the same.
///
/// This process stands for skein-server, and holds a value of its own for each name, which a
/// crossing must not carry. `no_scratch` starts it from a spec with no scratch path, which is the
/// spec of a box with no home to put scratch under.
fn session_and_crossing_report_state_and_scratch(
    tag: &str,
    no_scratch: bool,
) -> Option<StateAndScratch> {
    if !bwrap_works() || !have("tmux") {
        skip("this machine cannot make a bwrap namespace, or lacks tmux, so it cannot host a box");
        return None;
    }
    let name = format!("{tag}-main");
    let name = name.as_str();
    let root = scratch_named(tag);
    let sandbox_home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        .set("SKEIN_STATE", "skein-test-server-state")
        .set("CLAUDE_CODE_TMPDIR", "skein-test-server-scratch");
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh");

    let report = "printf 'state %s\\nstatedir %s\\nscratch %s\\n' \"${SKEIN_STATE-none}\" \
                  \"$([ -d \"${SKEIN_STATE-}\" ] && echo yes || echo no)\" \
                  \"${CLAUDE_CODE_TMPDIR-none}\"";
    let box_name = skein::util::Name::new(name).unwrap();
    let mut spec = skein::fleet::BoxSpec::for_box(&box_name, &mut |_| {}).unwrap();
    if no_scratch {
        spec.model_scratch.clear();
    }
    let script = spec.render(
        &box_name,
        "skein-agent",
        &format!("{{ {report}; }} > /tmp/s.tmp && mv /tmp/s.tmp /tmp/session; exec sleep 300"),
    );
    let state = box_state(&skein::util::Name::new(name).unwrap());
    fs::create_dir_all(&state).unwrap();

    let launched = sandbox_itself(FLEET)
        .exec(&script, Duration::from_secs(60))
        .unwrap_or_else(|e| panic!("start the box: {e}"));
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
    let ns_start = sh(&format!(
        "sed -n 's/.*) //p' /proc/{anchor}/stat | cut -d' ' -f20"
    ))
    .parse::<u64>()
    .expect("the anchor's start time");
    record_place(
        name,
        &PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: anchor,
            home: sandbox_home.display().to_string(),
            tree: "/".into(),
            sock: box_sock(&skein::util::Name::new(name).unwrap()),
            generation: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .expect("a boot id")
                .trim()
                .to_string(),
            ns_start,
            ..Default::default()
        },
    )
    .expect("place the box");

    let session_path = PathBuf::from(format!(
        "{}/tmp/session",
        box_root(&skein::util::Name::new(name).unwrap())
    ));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !session_path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let session = fs::read_to_string(&session_path).unwrap_or_default();
    let crossed = place_of(&skein::util::Name::new(name).unwrap())
        .expect("placed")
        .exec(report, Duration::from_secs(30));

    let limits = fs::read_to_string(format!(
        "{}/limits.state",
        box_state(&skein::util::Name::new(name).unwrap())
    ))
    .unwrap_or_default();
    forget_place(name);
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
    Some(StateAndScratch {
        session,
        crossed: crossed.unwrap_or_else(|e| panic!("the crossing into the box did not run: {e}")),
        state,
        home: sandbox_home.display().to_string(),
    })
}

/// **A crossing into a box has the state directory its session has** (SKEIN-1663).
///
/// The box's session holds `SKEIN_STATE` (`BoxSpec::identity_env` sets it on the launcher), the directory only the host writes, beside `SKEIN_BOX` and
/// outside the session, and a crossing takes from the session only the names
/// `place::session_exports` and `place::session_decides` list. So a crossing had none:
/// `skein-job` run through one answered "SKEIN_STATE is not set", and the hooks, the mailbox and
/// the status line of an agent run through one (per-box resume's, until SKEIN-1735) found no inbox
/// and no
/// signals. Driven for real: a real box, whose agent and a `Place::exec` crossing each report it.
///
/// What would make each assertion fail:
///   * the session's: the launcher no longer exporting the state directory it was handed. It is
///     the baseline the crossing is held to.
///   * the crossing's value: dropping `SKEIN_STATE` from the session's export, which is the
///     bug (the crossing then reports `none`); or putting it on `place::INHERITED_ENV` instead,
///     the obvious other way to carry it, which hands the crossing this process's
///     `skein-test-server-state`.
///   * the crossing's directory: a value that names nothing from inside the box.
#[test]
fn a_crossing_into_a_box_has_its_sessions_state_directory() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    let Some(got) = session_and_crossing_report_state_and_scratch("crossstate", false) else {
        return;
    };
    assert_eq!(
        field_of(&got.session, "state"),
        got.state,
        "the box's own session does not hold the state directory the launcher was handed, so \
         nothing below has a baseline: {:?}",
        got.session
    );
    assert_eq!(
        field_of(&got.crossed, "state"),
        got.state,
        "a crossing into the box does not carry the SKEIN_STATE its session holds (SKEIN-1663): \
         {:?}",
        got.crossed
    );
    assert_eq!(
        field_of(&got.crossed, "statedir"),
        "yes",
        "the SKEIN_STATE a crossing carries is not a directory from inside the box: {:?}",
        got.crossed
    );
}

/// **A crossing into a box keeps model scratch where its session does** (SKEIN-1663).
///
/// The box's session holds `CLAUDE_CODE_TMPDIR`, the box's home joined to the scratch path, set by
/// skein on the launcher outside the session, so a crossing had none and an agent run through one
/// (per-box resume ran it headless that way until SKEIN-1735) put its scratch at the `/tmp` path
/// the CLI
/// derives, the path the launcher moved the session off. Driven as the test above is.
///
/// What would make each assertion fail:
///   * the session's: the spec no longer joining `MODEL_SCRATCH` to the box's home, or `render`
///     no longer handing the launcher what it joined (`BoxSpec::identity_env`).
///   * the crossing's: dropping `CLAUDE_CODE_TMPDIR` from the session's export, which is the
///     bug (the crossing then reports `none`); or putting it on `place::INHERITED_ENV`, which hands
///     the crossing this process's `skein-test-server-scratch`.
#[test]
fn a_crossing_into_a_box_keeps_model_scratch_where_its_session_does() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    let Some(got) = session_and_crossing_report_state_and_scratch("crossscratch", false) else {
        return;
    };
    let want = format!("{}/{}", got.home, skein::fleet::MODEL_SCRATCH);
    assert_eq!(
        field_of(&got.session, "scratch"),
        want,
        "the box's own session does not keep model scratch under its home, so nothing below has \
         a baseline: {:?}",
        got.session
    );
    assert_eq!(
        field_of(&got.crossed, "scratch"),
        want,
        "a crossing into the box does not carry the CLAUDE_CODE_TMPDIR its session holds \
         (SKEIN-1663): {:?}",
        got.crossed
    );
}

/// **A crossing into a box whose session has no model scratch set has none either**
/// (SKEIN-1663).
///
/// A box whose spec had no home to put scratch under gets no `CLAUDE_CODE_TMPDIR`: the spec sets
/// none rather than an empty one, which would name the box's whole home. The
/// session names the variable for a crossing whether or not it is set, and a crossing takes
/// the session's value or none, so it must have none here.
///
/// What would make each assertion fail:
///   * the session's: the launcher exporting a scratch path skein did not hand it.
///   * the crossing's: the session's list giving the name a value (`export
///     CLAUDE_CODE_TMPDIR="$CLAUDE_CODE_TMPDIR"` puts an empty one in the anchor's environment, and
///     the crossing reports that and not `none`); or the name on `place::INHERITED_ENV`, which
///     hands the crossing this process's `skein-test-server-scratch`.
#[test]
fn a_crossing_into_a_box_with_no_model_scratch_set_has_none() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    let Some(got) = session_and_crossing_report_state_and_scratch("crossnoscratch", true) else {
        return;
    };
    assert_eq!(
        field_of(&got.session, "scratch"),
        "none",
        "the box's own session has a CLAUDE_CODE_TMPDIR though skein passed the launcher no \
         scratch path, so nothing below has a baseline: {:?}",
        got.session
    );
    assert_eq!(
        field_of(&got.crossed, "scratch"),
        "none",
        "a crossing into a box whose session has no CLAUDE_CODE_TMPDIR carries one: {:?}",
        got.crossed
    );
}

/// **`gh` chooses its token by the same lookup as git, for the repository the call is about**
/// (SKEIN-1601).
///
/// The shim the launcher binds over `gh`, lifted out of `box-session.sh` (so a change there is a
/// change here) and run over the real credential helper and a token directory laid out as
/// `gitgate::refresh_tokens` lays it out: a write token for the box's own repository and for one
/// grant, a read token for one owner, and later the read-only token. A stand-in for the real `gh`
/// prints the `GH_TOKEN` it was handed. Only `skein-test-` values are placed.
///
/// What would make each assertion fail:
///   * the own-repo rows: a shim that no longer falls back to the box's own repository.
///   * the grant and read rows: the shim's old shape, the own-repo token for every call, or a
///     shim with a lookup of its own that skips `read/<owner>` or the grant's write file.
///   * each spelling (`-R x`, `-Rx`, `--repo=x`, `GH_REPO`, a `gh api` path, `origin`): dropping
///     that branch of the shim, which then answers with the box's own token.
///   * the words: the shim reading only options, which hands `gh` the checkout's token for another
///     repository; the value of an option (`--branch`, `--body`), or a word after `--`, taken for
///     the repository; a link not cut to its repository; or `GH_REPO` put before the word.
///   * `upstream` over `origin`, and `gh repo set-default` over `upstream`: a shim that reads only
///     `origin`, or skips the remote `gh-resolved` marks; either hands gh the read token of the
///     remote gh itself would not choose.
///   * `{owner}/{repo}`: taking gh's placeholder for a repository, which no file matches.
///   * the stranger and the other host: handing out the box's own token, or the read token of
///     another owner, for a repository nothing was placed for.
///   * `_any`: a shim that does not reach the read-only token after the owner's read file.
///   * the chosen token: a shim that replaces a `GH_TOKEN` set on purpose.
///   * the machine-only rows (SKEIN-1737): the shim without its no-repository fallback (every row
///     but the two `none`s gets nothing); the fallback taken when a repository was named (another
///     host gets the read token); a fallback with a token of its own to hand out when the box holds
///     none (no identity); taking one of two owners' read tokens; or the App's read token before
///     the read-only one.
#[test]
fn gh_chooses_its_token_by_the_git_helpers_lookup_for_the_repo_it_is_about() {
    // Every `git` below reads `$HOME/.gitconfig` and `$XDG_CONFIG_HOME/git/config`, which twenty
    // tests in this binary pin for as long as they hold this lock (SKEIN-1868).
    let _env = env_lock();
    // The body the launcher writes after each box's own values (SKEIN-1518, slice 7).
    let shim_body =
        fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/gh-shim.sh"))
            .unwrap();
    let root = Scratch::temp("skein-ghshim");
    let tokens = root.join("git-tokens");
    fs::create_dir_all(tokens.join("read")).unwrap();
    fs::write(tokens.join("example%2Fthing"), "skein-test-pat-own").unwrap();
    fs::write(tokens.join("other%2Fwrite"), "skein-test-pat-grant").unwrap();
    fs::write(tokens.join("read/other"), "skein-test-pat-read-other").unwrap();
    // A grant to read one repository alone: for a call about it, and never for one that names no
    // repository, which would otherwise find two read tokens and be given neither (SKEIN-2153).
    fs::write(tokens.join("read/other%2Fsub"), "skein-test-pat-read-sub").unwrap();
    let helper = root.join("git-credential-skein");
    crate::common::write_executable(
        &helper,
        fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/git-credential-skein.sh"),
        )
        .unwrap(),
    );
    let real = root.join("gh.real");
    crate::common::write_executable(&real, "#!/bin/sh\nprintf '%s\\n' \"${GH_TOKEN-none}\"\n");
    let shim = root.join("gh");
    crate::common::write_executable(
        &shim,
        format!(
            "#!/bin/sh\nskein_gh={}\nskein_gh_helper={}\nskein_gh_own=example/thing\n{shim_body}\n",
            skein::util::sh_quote(&real.to_string_lossy()),
            skein::util::sh_quote(&helper.to_string_lossy()),
        ),
    );
    // A machine-only repository's box: the launcher is given no owner/name of its own.
    let local_shim = root.join("gh-local");
    crate::common::write_executable(
        &local_shim,
        format!(
            "#!/bin/sh\nskein_gh={}\nskein_gh_helper={}\nskein_gh_own=''\n{shim_body}\n",
            skein::util::sh_quote(&real.to_string_lossy()),
            skein::util::sh_quote(&helper.to_string_lossy()),
        ),
    );
    let plain = root.join("plain");
    fs::create_dir_all(&plain).unwrap();
    let checkout = |name: &str, origin: &str| {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        let ok = Command::new("sh")
            .arg("-c")
            .arg(format!(
                "git init -q && git remote add origin {}",
                skein::util::sh_quote(origin)
            ))
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(ok.success(), "git init in {}", dir.display());
        dir
    };
    let lib = checkout("lib", "git@github.com:other/lib.git");
    let granted = checkout("granted", "https://github.com/other/write.git");
    // More than one remote: gh's own order is the remote `gh repo set-default` marked, then
    // `upstream`, then `origin`, and each of these is set up so the next one in that order would
    // hand gh a different token.
    let more = |dir: &Path, script: &str| {
        let ok = Command::new("sh")
            .arg("-c")
            .arg(script)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(ok.success(), "{script} in {}", dir.display());
    };
    let upstreamed = checkout("upstreamed", "git@github.com:other/lib.git");
    more(
        &upstreamed,
        "git remote add upstream https://github.com/other/write.git",
    );
    let defaulted = checkout("defaulted", "https://github.com/other/write.git");
    more(
        &defaulted,
        "git remote add upstream git@github.com:other/lib.git && \
         git config remote.origin.gh-resolved base",
    );
    let run = |shim: &Path, dir: &Path, env: &[(&str, &str)], args: &[&str]| -> String {
        let mut cmd = Command::new(shim);
        cmd.args(args)
            .current_dir(dir)
            .env("SKEIN_GIT_TOKENS", &tokens)
            .env("GIT_CEILING_DIRECTORIES", root.as_ref() as &Path)
            .env_remove("GH_TOKEN")
            .env_remove("GH_REPO");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let gh = |dir: &Path, env: &[(&str, &str)], args: &[&str]| run(&shim, dir, env, args);
    let local = |dir: &Path, env: &[(&str, &str)], args: &[&str]| run(&local_shim, dir, env, args);
    // What each row is: a label, where gh runs, its extra environment, its arguments, and the
    // token it must be handed.
    type Case<'a> = (
        &'a str,
        &'a Path,
        &'a [(&'a str, &'a str)],
        &'a [&'a str],
        &'a str,
    );
    let cases: &[Case] = &[
        (
            "no repository named",
            &plain,
            &[],
            &["auth", "status"],
            "skein-test-pat-own",
        ),
        (
            "its own by -R",
            &plain,
            &[],
            &["pr", "view", "-R", "example/thing"],
            "skein-test-pat-own",
        ),
        (
            "a grant by -R",
            &plain,
            &[],
            &["pr", "view", "-R", "other/write"],
            "skein-test-pat-grant",
        ),
        (
            "a read by -Rx",
            &plain,
            &[],
            &["pr", "list", "-Rother/lib"],
            "skein-test-pat-read-other",
        ),
        (
            "a read by --repo=",
            &plain,
            &[],
            &["pr", "view", "--repo=other/lib"],
            "skein-test-pat-read-other",
        ),
        (
            "one granted for reading alone",
            &plain,
            &[],
            &["pr", "view", "-R", "other/sub"],
            "skein-test-pat-read-sub",
        ),
        (
            "a read by a URL",
            &plain,
            &[],
            &["pr", "view", "-R", "https://github.com/other/lib"],
            "skein-test-pat-read-other",
        ),
        (
            "a read by GH_REPO",
            &plain,
            &[("GH_REPO", "other/lib")],
            &["issue", "list"],
            "skein-test-pat-read-other",
        ),
        (
            "a read by gh api",
            &plain,
            &[],
            &["api", "repos/other/lib/pulls?state=all"],
            "skein-test-pat-read-other",
        ),
        (
            "a grant by gh api",
            &plain,
            &[],
            &["api", "/repos/other/write"],
            "skein-test-pat-grant",
        ),
        (
            "a read by origin",
            &lib,
            &[],
            &["pr", "list"],
            "skein-test-pat-read-other",
        ),
        (
            "a grant by upstream, over origin",
            &upstreamed,
            &[],
            &["pr", "list"],
            "skein-test-pat-grant",
        ),
        (
            "a grant by set-default, over upstream",
            &defaulted,
            &[],
            &["pr", "list"],
            "skein-test-pat-grant",
        ),
        (
            "{owner}/{repo} by origin",
            &granted,
            &[],
            &["api", "repos/{owner}/{repo}/pulls"],
            "skein-test-pat-grant",
        ),
        (
            "a repo to clone, in another's checkout",
            &granted,
            &[],
            &["repo", "clone", "other/sub"],
            "skein-test-pat-read-sub",
        ),
        (
            "a repo to view, after an option and its value",
            &granted,
            &[],
            &["repo", "view", "--branch", "fix/x", "other/sub"],
            "skein-test-pat-read-sub",
        ),
        (
            "a repo to view, over GH_REPO",
            &granted,
            &[("GH_REPO", "other/lib")],
            &["repo", "view", "other/sub"],
            "skein-test-pat-read-sub",
        ),
        (
            "a repo to view by its link",
            &granted,
            &[],
            &["repo", "view", "https://github.com/other/sub.git"],
            "skein-test-pat-read-sub",
        ),
        (
            "a stranger to clone",
            &granted,
            &[],
            &["repo", "clone", "stranger/x", "--", "--branch", "a/b"],
            "none",
        ),
        (
            "a word after --",
            &granted,
            &[],
            &["repo", "view", "--", "other/sub"],
            "skein-test-pat-grant",
        ),
        (
            "a pull request by its link",
            &granted,
            &[],
            &[
                "pr",
                "view",
                "--comments",
                "https://github.com/other/sub/pull/3#issuecomment-1",
            ],
            "skein-test-pat-read-sub",
        ),
        (
            "an issue by its link, over -R",
            &granted,
            &[],
            &[
                "issue",
                "view",
                "https://github.com/other/sub/issues/3",
                "-R",
                "other/lib",
            ],
            "skein-test-pat-read-sub",
        ),
        (
            "a link that is what a comment says",
            &granted,
            &[],
            &[
                "pr",
                "comment",
                "3",
                "--body",
                "https://github.com/other/sub/pull/3",
            ],
            "skein-test-pat-grant",
        ),
        (
            "a link that closes with a comment",
            &granted,
            &[],
            &[
                "issue",
                "close",
                "3",
                "-c",
                "https://github.com/other/sub/pull/3",
            ],
            "skein-test-pat-grant",
        ),
        (
            "a link in a new pull request",
            &granted,
            &[],
            &[
                "pr",
                "create",
                "--body-file",
                "-",
                "https://github.com/other/sub/pull/3",
            ],
            "skein-test-pat-grant",
        ),
        (
            "a stranger",
            &plain,
            &[],
            &["api", "repos/stranger/x"],
            "none",
        ),
        (
            "another host",
            &plain,
            &[],
            &["pr", "view", "-R", "ghe.example/other/lib"],
            "none",
        ),
        (
            "a token set on purpose",
            &plain,
            &[("GH_TOKEN", "skein-test-chosen")],
            &["pr", "view", "-R", "stranger/x"],
            "skein-test-chosen",
        ),
    ];
    for (what, dir, env, args, want) in cases {
        let got = gh(dir, env, args);
        assert!(
            got == *want,
            "gh for {what} ({args:?}) was handed {}, not {want}",
            redacted(&format!("token {got}"))
        );
    }
    // A machine-only repository's box (SKEIN-1737), in its checkout, whose origin is a path on
    // this machine. A call naming no repository is handed what the box's identity reads with: here
    // the App's read token, installed for one owner.
    let notes = checkout("notes", "/home/agent/notes");
    // A label, where gh runs, its extra environment, its arguments, and the token it must be handed.
    type LocalCase<'a> = (
        &'a str,
        &'a Path,
        Vec<(&'a str, &'a str)>,
        &'a [&'a str],
        &'a str,
    );
    let mut local_cases: Vec<LocalCase> = vec![
        (
            "no repository named",
            &notes,
            vec![],
            &["api", "user"],
            "skein-test-pat-read-other",
        ),
        (
            "no repository, no checkout",
            &plain,
            vec![],
            &["auth", "status"],
            "skein-test-pat-read-other",
        ),
        (
            "its read by -R",
            &notes,
            vec![],
            &["pr", "view", "-R", "other/lib"],
            "skein-test-pat-read-other",
        ),
        (
            "another host named",
            &notes,
            vec![],
            &["pr", "view", "-R", "ghe.example/other/lib"],
            "none",
        ),
    ];
    // With no identity the box holds no read token, so it still has none.
    let bare = root.join("bare-tokens");
    fs::create_dir_all(bare.join("read")).unwrap();
    let bare_env = bare.to_string_lossy().to_string();
    local_cases.push((
        "no identity",
        &notes,
        vec![("SKEIN_GIT_TOKENS", bare_env.as_str())],
        &["api", "user"],
        "none",
    ));
    for (what, dir, env, args, want) in &local_cases {
        let got = local(dir, env, args);
        assert!(
            got == *want,
            "gh in a machine-only repo's box, for {what} ({args:?}), was handed {}, not {want}",
            redacted(&format!("token {got}"))
        );
    }
    // Two owners' App read tokens: which one a call about no repository means is not knowable.
    fs::write(tokens.join("read/third"), "skein-test-pat-read-third").unwrap();
    let got = local(&notes, &[], &["api", "user"]);
    assert!(
        got == "none",
        "gh in a machine-only repo's box picked one of two owners' read tokens: {}",
        redacted(&format!("token {got}"))
    );
    fs::remove_file(tokens.join("read/third")).unwrap();

    fs::write(tokens.join("read/_any"), "skein-test-pat-read-any").unwrap();
    let got = gh(&plain, &[], &["api", "repos/stranger/x"]);
    assert!(
        got == "skein-test-pat-read-any",
        "gh for a stranger did not reach the read-only token: {}",
        redacted(&format!("token {got}"))
    );
    // The read-only token comes before an App's read token for a call about no repository.
    let got = local(&notes, &[], &["api", "user"]);
    assert!(
        got == "skein-test-pat-read-any",
        "gh in a machine-only repo's box, for no repository, did not use the read-only token: {}",
        redacted(&format!("token {got}"))
    );
}

/// **Every box finds the fleet's shared Rust toolchain on its PATH, and no box can change it**
/// (SKEIN-1337).
///
/// A real box over a fixture toolchain under the fleet root, laid out as `bootstrap.sh` lays out
/// the real one: `cargo/bin` with a `cargo` and a `rustup` in it, and a `rustup` home. Two boxes:
/// an ordinary one, and the workshop box, which is the one that matters for the marks — every
/// other box sees `.skein` read-only already, and the workshop box saw the fleet root as the
/// sandbox does. The marks are looked for on the HOST afterwards, so a write that a box was told
/// failed and that landed anyway still fails the test.
///
/// What would make each assertion fail:
///   * `cargo`: dropping `$HOME/.cargo/bin` from `box_path`, or the bind over it.
///   * `rustup_home`: dropping the session's `RUSTUP_HOME` export.
///   * `cargo_home`: pointing `CARGO_HOME` at the shared toolchain, whose registry would then be
///     one every box writes, or leaving it unset.
///   * the marks: dropping the `--ro-bind` of the toolchain (the workshop box writes them).
///   * `show`: a shim that refuses everything.
///   * `default`: dropping the shim, which hands a mutation to the real `rustup`; and the refusal
///     not naming `skein_ask_person`, the tool to ask with (SKEIN-1620).
#[test]
fn every_box_finds_the_shared_toolchain_and_none_can_change_it() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so it cannot host a box",
        );
    }
    let root = scratch_named("rusttool");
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
    install_launcher(FLEET).expect("install box-session.sh");

    let toolchain = root.join("boxes/.skein/toolchain");
    let bin = toolchain.join("cargo/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(toolchain.join("rustup")).unwrap();
    fs::write(toolchain.join("rustup/settings.toml"), "version = \"12\"\n").unwrap();
    for (tool, says) in [
        ("cargo", "echo skein-test-cargo"),
        ("rustup", "echo skein-test-rustup \"$@\""),
    ] {
        crate::common::write_executable(bin.join(tool), format!("#!/bin/sh\n{says}\n"));
    }

    let shared_bin = bin.display().to_string();
    let agent = format!(
        "{{ printf 'cargo %s\\n' \"$(cargo 2>&1)\"; \
           printf 'rustup_home %s\\n' \"${{RUSTUP_HOME-none}}\"; \
           printf 'cargo_home %s\\n' \"${{CARGO_HOME-none}}\"; \
           touch \"${{RUSTUP_HOME:-/nowhere}}/skein-test-mark\" 2>/dev/null; \
           touch \"$HOME/.cargo/bin/skein-test-mark\" 2>/dev/null; \
           touch '{shared_bin}/skein-test-mark2' 2>/dev/null; \
           printf 'show %s\\n' \"$(rustup show 2>&1)\"; \
           printf 'default %s\\n' \"$(rustup default nightly 2>&1)\"; \
         }} > /tmp/tc.tmp && mv /tmp/tc.tmp /tmp/tc.report; exec sleep 300"
    );
    for (case, name) in [("ordinary", "rusttool-main"), ("workshop", "rustshop-main")] {
        let mut script = session_script(
            &skein::util::Name::new(name).unwrap(),
            "skein-agent",
            &agent,
        );
        if case == "workshop" {
            script = with_launch_env(&script, "SKEIN_BOX_PRIVILEGED", "1");
        }
        let launched = sandbox_itself(FLEET)
            .exec(&script, Duration::from_secs(60))
            .unwrap_or_else(|e| panic!("start the {case} box: {e}"));
        let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
        let report_path = PathBuf::from(format!(
            "{}/tmp/tc.report",
            box_root(&skein::util::Name::new(name).unwrap())
        ));
        let deadline = Instant::now() + Duration::from_secs(30);
        while !report_path.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let report = fs::read_to_string(&report_path).unwrap_or_default();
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

        let field = |key: &str| {
            report
                .lines()
                .find_map(|l| l.strip_prefix(&format!("{key} ")))
                .unwrap_or("")
                .to_string()
        };
        assert_eq!(
            field("cargo"),
            "skein-test-cargo",
            "a box does not find the fleet's cargo on its PATH: {case} box: {report:?}"
        );
        assert_eq!(
            field("rustup_home"),
            toolchain.join("rustup").display().to_string(),
            "a box's RUSTUP_HOME is not the fleet's shared one: {case} box: {report:?}"
        );
        assert_eq!(
            field("cargo_home"),
            sandbox_home.join(".cargo").display().to_string(),
            "a box's CARGO_HOME is not its own: {case} box: {report:?}"
        );
        let marks: Vec<PathBuf> = [
            toolchain.join("rustup/skein-test-mark"),
            bin.join("skein-test-mark"),
            bin.join("skein-test-mark2"),
        ]
        .into_iter()
        .filter(|p| p.exists())
        .collect();
        assert!(
        marks.is_empty(),
        "the {case} box wrote into the fleet's shared toolchain, which every box runs: {marks:?}"
    );
        assert_eq!(
            field("show"),
            "skein-test-rustup show",
            "`rustup show` in a box does not reach the real rustup: {case} box: {report:?}"
        );
        assert!(
        field("default").contains("read-only") && !field("default").contains("skein-test-rustup"),
        "`rustup default nightly` in a box was not refused in skein's words: {case} box: {report:?}"
    );
        // The wall names what to ask with (SKEIN-1620), not only that it is one.
        assert!(
            field("default").contains("skein_ask_person"),
            "`rustup default nightly` in a box does not say what to ask with: {case} box: {report:?}"
        );
    }
}

/// **`cargo install` works in a box, and what it installs is on the box's PATH** (SKEIN-1349).
///
/// SKEIN-1337 bound the fleet's toolchain `bin` read-only over every box's `~/.cargo/bin`, which is
/// where `cargo install` puts a program by default, so every install failed. The session now
/// points `CARGO_INSTALL_ROOT` at `~/.local`. This runs the real `cargo` that is running this test,
/// reached through a fixture toolchain laid out as `bootstrap.sh` lays out the fleet's, and installs
/// a one-file crate offline in an ordinary box: once with the fleet's rustup home, and once in a
/// fleet with none, where the session's `RUSTUP_HOME` branches all miss and the toolchain's
/// `bin` is still bound read-only over `~/.cargo/bin` (SKEIN-1897).
///
/// What would make it fail: dropping `CARGO_INSTALL_ROOT` from the session's export (cargo
/// then writes into the read-only `~/.cargo/bin` and the install fails), or from its `else`, which
/// fails the second box alone; or pointing it anywhere that is not on `box_path`. And the last assertion: an install that reached the SANDBOX's own
/// `~/.local/bin`, which every box runs, rather than the box's copy-on-write view of it.
#[test]
fn cargo_install_in_a_box_lands_on_its_path() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    let real_cargo = PathBuf::from(env!("CARGO"));
    let real_rustc = real_cargo.with_file_name("rustc");
    if !bwrap_works() || !have("tmux") || !real_rustc.is_file() {
        return skip(
            "this machine cannot make a bwrap namespace, lacks tmux, or has no rustc beside the \
             cargo running this test, so it cannot install a crate in a box",
        );
    }
    for (tag, fleet_rustup) in [("cargoinst", true), ("cargoinstnr", false)] {
        let root = scratch_named(tag);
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
        install_launcher(FLEET).expect("install box-session.sh");

        let toolchain = root.join("boxes/.skein/toolchain");
        let bin = toolchain.join("cargo/bin");
        fs::create_dir_all(&bin).unwrap();
        if fleet_rustup {
            fs::create_dir_all(toolchain.join("rustup")).unwrap();
        }
        crate::common::write_executable(
            bin.join("cargo"),
            format!(
                "#!/bin/sh\nRUSTC='{}' exec '{}' \"$@\"\n",
                real_rustc.display(),
                real_cargo.display()
            ),
        );

        let krate = root.join("hello");
        fs::create_dir_all(krate.join("src")).unwrap();
        fs::write(
            krate.join("Cargo.toml"),
            "[package]\nname = \"skein-test-hello\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [workspace]\n",
        )
        .unwrap();
        fs::write(
            krate.join("src/main.rs"),
            "fn main() { println!(\"skein-test-installed\"); }\n",
        )
        .unwrap();

        let name = &format!("{tag}-main");
        let agent = format!(
            "{{ cargo install --path '{}' --offline --target-dir /tmp/hello-target > /tmp/ci.log 2>&1; \
               printf 'rc %s\\n' \"$?\"; \
               printf 'found %s\\n' \"$(command -v skein-test-hello)\"; \
               printf 'runs %s\\n' \"$(skein-test-hello 2>&1)\"; \
               printf 'log %s\\n' \"$(tail -3 /tmp/ci.log | tr '\\n' ' ')\"; \
             }} > /tmp/ci.tmp && mv /tmp/ci.tmp /tmp/ci.report; exec sleep 300",
            krate.display()
        );
        let script = session_script(
            &skein::util::Name::new(name).unwrap(),
            "skein-agent",
            &agent,
        );
        let launched = sandbox_itself(FLEET)
            .exec(&script, Duration::from_secs(60))
            .unwrap_or_else(|e| panic!("start the box: {e}"));
        let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
        let report_path = PathBuf::from(format!(
            "{}/tmp/ci.report",
            box_root(&skein::util::Name::new(name).unwrap())
        ));
        let deadline = Instant::now() + Duration::from_secs(180);
        while !report_path.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        let report = fs::read_to_string(&report_path).unwrap_or_default();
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

        let field = |key: &str| {
            report
                .lines()
                .find_map(|l| l.strip_prefix(&format!("{key} ")))
                .unwrap_or("")
                .to_string()
        };
        assert_eq!(
            field("rc"),
            "0",
            "`cargo install` failed in a box: {report:?} ({tag})"
        );
        assert_eq!(
            field("found"),
            sandbox_home
                .join(".local/bin/skein-test-hello")
                .display()
                .to_string(),
            "what `cargo install` put in a box is not on its PATH from ~/.local/bin: {report:?} ({tag})"
        );
        assert_eq!(
            field("runs"),
            "skein-test-installed",
            "the installed program does not run in the box: {report:?} ({tag})"
        );
        assert!(
            !sandbox_home.join(".local/bin/skein-test-hello").exists(),
            "a box's `cargo install` landed in the sandbox's own ~/.local/bin, which every box runs"
        );
    }
}

/// What one box of a managed-store repo reported, through its session and through a crossing.
struct CacheCrossing {
    /// `var <NAME> <value or none>` for each name the session points at the repo cache,
    /// written by the box's own agent from inside its session.
    session: String,
    /// The same lines from a `Place::exec` crossing into that box, then `cargo <rc>` and
    /// `npm <rc or absent>` for a cache write by each tool, run through the same crossing.
    crossed: String,
    /// The repo's tools area on this side of the box, `<fleet root>/.repo-tools/<id>`.
    cache: PathBuf,
    /// Where the box sees the area, `~/.repo-tools` of the sandbox's home.
    seen_at: String,
    /// Where `cache` links to when the case makes it a link, and otherwise nothing.
    elsewhere: PathBuf,
    /// The fixture both paths are in, kept until the assertions on them are done.
    _root: Scratch,
}

/// Start box `<tag>-main` of a repo whose store has the managed shape, `repos/<tag>/store/data`,
/// cross into it with `Place::exec`, and run a cargo and an npm cache write through that crossing.
/// With `linked`, the repo's tools area is a link to another directory, which the launcher
/// refuses, so the box has no area and no repo cache (SKEIN-1431).
///
/// This process's environment stands for skein-server's, as in the tests above, and it carries a
/// `CARGO_HOME`, `npm_config_cache` and `PIP_CACHE_DIR` of its own: skein-server runs with them on
/// a real fleet (`bootstrap.sh` exports `CARGO_HOME`), and none of them is this box's.
fn cross_into_a_box_of_a_managed_store(tag: &str, linked: bool) -> CacheCrossing {
    let real_cargo = PathBuf::from(env!("CARGO"));
    let real_rustc = real_cargo.with_file_name("rustc");
    let name = format!("{tag}-main");
    let root = scratch_named(tag);
    let sandbox_home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        .set("CARGO_HOME", root.join("skein-test-server-cargo"))
        .set("npm_config_cache", root.join("skein-test-server-npm"))
        .set("PIP_CACHE_DIR", root.join("skein-test-server-pip"))
        // The sandbox's own prefix, which the launcher keeps. Inherited, a suite run inside a box
        // hands this fixture that box's prefix, which is in that box's repo area (SKEIN-1533).
        .set("NPM_CONFIG_PREFIX", root.join("sandbox-npm-prefix"));
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh");

    let store = root.join(format!("skein/repos/{tag}/store/data"));
    ensure_store(&store).expect("a managed store, with its repo cache");
    let cache = root.join(format!("boxes/.repo-tools/{tag}"));
    let elsewhere = root.join("elsewhere-cache");
    if linked {
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &cache).unwrap();
    }

    let report: String = skein::place::session_cache_names()
        .map(|n| format!("printf 'var {n} %s\\n' \"${{{n}-none}}\"; "))
        .collect();
    // The store and the tools area it names together, as the spec decides them from one store.
    let script = with_launch_env(
        &with_launch_env(
            &session_script(
                &skein::util::Name::new(&name).unwrap(),
                "skein-agent",
                &format!(
                    "{{ {report} }} > /tmp/s.tmp && mv /tmp/s.tmp /tmp/session.report; exec sleep 300"
                ),
            ),
            "SKEIN_BOX_STORE",
            &skein::util::sh_quote(store.to_string_lossy().as_ref()),
        ),
        "SKEIN_BOX_TOOLS",
        &skein::util::sh_quote(&skein::fleet::tools_area_id(&store.to_string_lossy())),
    );
    let launched = sandbox_itself(FLEET)
        .exec(&script, Duration::from_secs(60))
        .unwrap_or_else(|e| panic!("start the box: {e}"));
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
    let ns_start = sh(&format!(
        "sed -n 's/.*) //p' /proc/{anchor}/stat | cut -d' ' -f20"
    ))
    .parse::<u64>()
    .expect("the anchor's start time");
    record_place(
        &name,
        &PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: anchor,
            home: sandbox_home.display().to_string(),
            tree: "/".into(),
            sock: box_sock(&skein::util::Name::new(&name).unwrap()),
            generation: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .expect("a boot id")
                .trim()
                .to_string(),
            ns_start,
            ..Default::default()
        },
    )
    .expect("place the box");

    // A crate with no dependencies, in the box's private /tmp: resolving it offline still takes
    // cargo's download lock, the file `.package-cache` at the top of `CARGO_HOME`. `npm cache
    // verify` makes `_cacache` in npm's cache. Each is a write into the cache the tool was pointed
    // at, and neither needs the network.
    let krate = PathBuf::from(format!(
        "{}/tmp/k",
        box_root(&skein::util::Name::new(&name).unwrap())
    ));
    fs::create_dir_all(krate.join("src")).unwrap();
    fs::write(
        krate.join("Cargo.toml"),
        "[package]\nname = \"skein-test-k\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
         [workspace]\n",
    )
    .unwrap();
    fs::write(krate.join("src/main.rs"), "fn main() {}\n").unwrap();
    let crossed = place_of(&skein::util::Name::new(&name).unwrap())
        .expect("placed")
        .exec(
            &format!(
                "{report}\
             RUSTC={rustc} {cargo} generate-lockfile --offline --manifest-path /tmp/k/Cargo.toml \
               > /tmp/k/cargo.log 2>&1; printf 'cargo %s\\n' \"$?\"; \
             if command -v npm >/dev/null 2>&1; then npm cache verify > /tmp/k/npm.log 2>&1; \
               printf 'npm %s\\n' \"$?\"; else echo 'npm absent'; fi",
                rustc = skein::util::sh_quote(real_rustc.to_string_lossy().as_ref()),
                cargo = skein::util::sh_quote(real_cargo.to_string_lossy().as_ref()),
            ),
            Duration::from_secs(120),
        );
    let session_path = PathBuf::from(format!(
        "{}/tmp/session.report",
        box_root(&skein::util::Name::new(&name).unwrap())
    ));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !session_path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let session = fs::read_to_string(&session_path).unwrap_or_default();
    let limits = fs::read_to_string(format!(
        "{}/limits.state",
        box_state(&skein::util::Name::new(&name).unwrap())
    ))
    .unwrap_or_default();
    forget_place(&name);
    let _ = Command::new("tmux")
        .args([
            "-S",
            &box_sock(&skein::util::Name::new(&name).unwrap()),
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
    CacheCrossing {
        session,
        crossed: crossed.unwrap_or_else(|e| panic!("the crossing into the box did not run: {e}")),
        cache,
        seen_at: format!("{}/.repo-tools", sandbox_home.display()),
        elsewhere,
        _root: root,
    }
}

/// The value a `<key> <value>` report gives `key`, or the empty string.
fn field_of(report: &str, key: &str) -> String {
    report
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key} ")))
        .unwrap_or("")
        .to_string()
}

/// **A crossing into a box of a managed-store repo points cargo, npm, pip, uv and pnpm at the
/// repo's tools area, with its session's values, and a cache write through it lands there**
/// (SKEIN-1354, SKEIN-1431).
///
/// The cache was `repos/<id>/store/cache` on the host when this was written; it is the repo's
/// tools area on the fleet's disk now, which the box sees at `~/.repo-tools`, and pnpm's store is
/// the box's own beside its checkout. SKEIN-1350 pointed each tool at it in the box's session only. A command
/// skein runs into the box through a crossing (provisioning, a model call, the attach shell) fell
/// back to the box's own `~/.cargo` and `~/.npm`. This is that crossing, for real, into a real box:
/// every name the session exports for the cache is compared between the box's own agent and
/// the crossing, and a real `cargo` and `npm` run through the crossing must write into the repo
/// cache.
///
/// What would make it fail: dropping `session_cache_names` from `as_the_session_holds` (the
/// crossing then carries none of the names, and cargo writes into the box's own home); a crossing
/// that kept the names from skein-server's environment rather than taking the session's, which
/// carries `skein-test-server-cargo`. Each was run and failed this test. The launcher no longer
/// binding the cache back or exporting the names fails the session line, before the crossing's.
#[test]
fn a_crossing_into_a_box_uses_its_repos_download_cache() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !PathBuf::from(env!("CARGO")).is_file() {
        return skip(
            "this machine cannot make a bwrap namespace, lacks tmux, or has no cargo binary at \
             the path that built this test, so it cannot run a cache write in a box",
        );
    }
    let got = cross_into_a_box_of_a_managed_store("crosscache", false);
    let area = &got.seen_at;
    let pnpm_store = "/crosscache-main/pnpm-store";
    for name in skein::place::session_cache_names() {
        let key = format!("var {name}");
        let session = field_of(&got.session, &key);
        assert!(
            session == "copy"
                || session == *area
                || session.starts_with(&format!("{area}/"))
                || session.ends_with(pnpm_store),
            "the box's session does not point {name} at its repo's tools area {area}, so the \
             crossing below has nothing to agree with: {:?}",
            got.session
        );
        assert_eq!(
            field_of(&got.crossed, &key),
            session,
            "a crossing into the box does not carry the session's {name}: {:?}",
            got.crossed
        );
    }
    assert_eq!(
        field_of(&got.crossed, "cargo"),
        "0",
        "cargo failed through the crossing: {:?}",
        got.crossed
    );
    assert!(
        got.cache.join("cache/cargo/.package-cache").is_file(),
        "cargo run through a crossing did not take its download lock in the repo's cache, so it \
         used a CARGO_HOME of its own: {:?}",
        got.crossed
    );
    if field_of(&got.crossed, "npm") != "absent" {
        assert!(
            got.cache.join("cache/npm/_cacache").is_dir(),
            "npm run through a crossing did not write into the repo's cache: {:?}",
            got.crossed
        );
    }
}

/// **A crossing into a box the launcher gave no repo cache carries none of the cache names, so the
/// box keeps its own `~/.cargo` and `~/.npm`** (SKEIN-1354). `CARGO_INSTALL_ROOT` is the one name
/// it does hold, at its own `~/.local`, the launcher's root for a box with no area (SKEIN-1897).
///
/// The store has the managed shape and the repo's tools area is there, but as a link, which the
/// launcher refuses (it binds only a descriptor that leads to the area's own path, SKEIN-1431).
/// That stands for every box with no area: a store kept elsewhere with the old `skein add --store` names no
/// repo, and leaves `$repo_tools` empty by the same block, before anything is exported. skein-server's own `CARGO_HOME`, `npm_config_cache`
/// and `PIP_CACHE_DIR` are set in this environment, so a crossing that let them through is seen.
///
/// What would make it fail: a crossing that keeps the cache names from skein-server's environment
/// (on `keep_only_listed`'s list) rather than taking them from the session, which carries
/// `skein-test-server-cargo`; and the cache names put on `place::INHERITED_ENV`, the
/// obvious way to carry them, which hands the session and every crossing skein-server's own
/// caches. Each was run and failed this test. (Dropping the launcher's link check fails it too:
/// the box is then given the area through the link, and its names point into `elsewhere`.)
#[test]
fn a_crossing_into_a_box_with_no_repo_cache_carries_none_of_its_names() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !PathBuf::from(env!("CARGO")).is_file() {
        return skip(
            "this machine cannot make a bwrap namespace, lacks tmux, or has no cargo binary at \
             the path that built this test, so it cannot run a cache write in a box",
        );
    }
    let got = cross_into_a_box_of_a_managed_store("crossnocache", true);
    for name in skein::place::session_cache_names() {
        let key = format!("var {name}");
        if name == "NPM_CONFIG_PREFIX" {
            // The sandbox's own, which every box inherits (`place::INHERITED_ENV`) and a box with
            // no area keeps: the prefix the agent CLIs are in. Never one in an area.
            let (session, crossed) = (field_of(&got.session, &key), field_of(&got.crossed, &key));
            assert!(
                session == crossed && !session.contains("/.repo-tools"),
                "a box with no area has npm's global prefix in an area, or its crossing disagrees: \
                 session {session:?}, crossing {crossed:?}"
            );
            continue;
        }
        if name == "CARGO_INSTALL_ROOT" {
            // The box's own `~/.local`, as in a box of no repo (SKEIN-1897): the toolchain's bin is
            // bound read-only over `~/.cargo/bin`, so `cargo install` needs a root, and one outside
            // any area is not a cache name leaking in.
            let local = format!(
                "{}/.local",
                got.seen_at
                    .strip_suffix("/.repo-tools")
                    .expect("seen_at is the sandbox home's .repo-tools")
            );
            assert_eq!(
                (
                    field_of(&got.session, &key).as_str(),
                    field_of(&got.crossed, &key).as_str()
                ),
                (local.as_str(), local.as_str()),
                "a box with no area does not install cargo tools into its own ~/.local, or its \
                 crossing disagrees: session {:?}, crossing {:?}",
                got.session,
                got.crossed
            );
            continue;
        }
        assert_eq!(
            (
                field_of(&got.session, &key).as_str(),
                field_of(&got.crossed, &key).as_str()
            ),
            ("none", "none"),
            "a box with no repo cache has {name} set in its session or in a crossing into it: \
             session {:?}, crossing {:?}",
            got.session,
            got.crossed
        );
    }
    assert_eq!(
        field_of(&got.crossed, "cargo"),
        "0",
        "cargo failed through the crossing, so the empty cache below says nothing: {:?}",
        got.crossed
    );
    assert_eq!(
        fs::read_dir(&got.elsewhere).unwrap().count(),
        0,
        "a cache write through a crossing went through the refused link into {}",
        got.elsewhere.display()
    );
}

/// **A crossing into a box carries every tool variable its session holds, so its `cargo` reaches
/// the fleet's toolchain** (SKEIN-1371).
///
/// The session exports `RUSTUP_HOME`, `CARGO_INSTALL_ROOT`, the Playwright and auto-update
/// names and the repo cache's, and a crossing used to carry only the cache's (SKEIN-1354). So a
/// crossing's `cargo` reached the rustup proxy in `~/.cargo/bin` with no `RUSTUP_HOME`, and a box
/// has no `~/.rustup`. This is a real box over a fixture toolchain laid out as `bootstrap.sh` lays
/// out the fleet's, its `cargo` a stand-in for rustup's proxy: it refuses without a `RUSTUP_HOME`
/// that is a directory, and otherwise runs the real `cargo` building this test. Every name
/// `place::session_exports` reads is compared between the box's own agent and a crossing made with
/// `Place::exec`. `PATH` the crossing builds itself rather than carrying, so it is compared with the
/// PATH the session exported, which the agent's login profile may add to.
///
/// This process stands for skein-server and carries a `RUSTUP_HOME`, `CARGO_INSTALL_ROOT` and
/// `PLAYWRIGHT_BROWSERS_PATH` of its own, none of them this box's, so a crossing that kept the
/// server's is seen.
///
/// What would make it fail: dropping `session_exports` from `as_the_session_holds` (the crossing
/// then carries none of the tool names, and its `cargo` refuses); a `session_exports` that reads only
/// the repo-cache `if`, which is SKEIN-1354's; `place::box_path` drifting from the launcher's
/// `box_path` (the PATH line). The launcher no longer exporting a name fails the session line,
/// before the crossing's.
#[test]
fn a_crossing_into_a_box_carries_its_sessions_tool_variables() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    let real_cargo = PathBuf::from(env!("CARGO"));
    let real_rustc = real_cargo.with_file_name("rustc");
    if !bwrap_works() || !have("tmux") || !real_rustc.is_file() {
        return skip(
            "this machine cannot make a bwrap namespace, lacks tmux, or has no rustc beside the \
             cargo running this test, so it cannot run cargo in a box",
        );
    }
    let name = "crosstool-main";
    let root = scratch_named("crosstool");
    let sandbox_home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        .set("RUSTUP_HOME", root.join("skein-test-server-rustup"))
        .set("CARGO_INSTALL_ROOT", root.join("skein-test-server-install"))
        .set(
            "PLAYWRIGHT_BROWSERS_PATH",
            root.join("skein-test-server-browsers"),
        );
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh");

    let toolchain = root.join("boxes/.skein/toolchain");
    let bin = toolchain.join("cargo/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(toolchain.join("rustup")).unwrap();
    crate::common::write_executable(
        bin.join("cargo"),
        format!(
            "#!/bin/sh\n[ -d \"${{RUSTUP_HOME-}}\" ] || \
             {{ echo 'skein-test-proxy: no RUSTUP_HOME' >&2; exit 1; }}\n\
             RUSTC='{}' exec '{}' \"$@\"\n",
            real_rustc.display(),
            real_cargo.display()
        ),
    );

    let report: String = skein::place::session_exports()
        .map(|n| format!("printf 'var {n} %s\\n' \"${{{n}-none}}\"; "))
        .chain(["printf 'path %s\\n' \"$PATH\"; ".to_string()])
        .collect();
    let script = session_script(
        &skein::util::Name::new(name).unwrap(),
        "skein-agent",
        &format!(
            "{{ {report} }} > /tmp/s.tmp && mv /tmp/s.tmp /tmp/session.report; exec sleep 300"
        ),
    );
    let launched = sandbox_itself(FLEET)
        .exec(&script, Duration::from_secs(60))
        .unwrap_or_else(|e| panic!("start the box: {e}"));
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
    let ns_start = sh(&format!(
        "sed -n 's/.*) //p' /proc/{anchor}/stat | cut -d' ' -f20"
    ))
    .parse::<u64>()
    .expect("the anchor's start time");
    record_place(
        name,
        &PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: anchor,
            home: sandbox_home.display().to_string(),
            tree: "/".into(),
            sock: box_sock(&skein::util::Name::new(name).unwrap()),
            generation: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                .expect("a boot id")
                .trim()
                .to_string(),
            ns_start,
            ..Default::default()
        },
    )
    .expect("place the box");
    let crossed = place_of(&skein::util::Name::new(name).unwrap())
        .expect("placed")
        .exec(
            &format!(
                "{report}\
             v=$(cargo --version 2>&1); printf 'cargo %s\\n' \"$?\"; printf 'says %s\\n' \"$v\""
            ),
            Duration::from_secs(60),
        );
    let session_path = PathBuf::from(format!(
        "{}/tmp/session.report",
        box_root(&skein::util::Name::new(name).unwrap())
    ));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !session_path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let session = fs::read_to_string(&session_path).unwrap_or_default();
    // The PATH the session exported, read from the tmux server it started: that
    // process inherits it before anything in the box sources a profile.
    let launched_path = fs::read(format!("/proc/{anchor}/environ"))
        .unwrap_or_default()
        .split(|b| *b == 0)
        .find_map(|kv| {
            kv.strip_prefix(b"PATH=")
                .map(|v| String::from_utf8_lossy(v).into_owned())
        })
        .unwrap_or_default();
    let limits = fs::read_to_string(format!(
        "{}/limits.state",
        box_state(&skein::util::Name::new(name).unwrap())
    ))
    .unwrap_or_default();
    forget_place(name);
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
    let crossed = crossed.unwrap_or_else(|e| panic!("the crossing into the box did not run: {e}"));

    assert_eq!(
        field_of(&session, "var RUSTUP_HOME"),
        toolchain.join("rustup").display().to_string(),
        "the box's session does not hold the fleet's RUSTUP_HOME, so the crossing below has \
         nothing to agree with: {session:?}"
    );
    // The ones this box's session must hold, so the comparison below is about values and not
    // only about `none` on both sides. `RUSTUP_AUTO_INSTALL` is the depot's toolchain's, and the
    // cache's names are a managed store's, and this box has neither.
    for tool in [
        "CARGO_INSTALL_ROOT",
        "DISABLE_AUTOUPDATER",
        "DISABLE_UPDATES",
        "PLAYWRIGHT_BROWSERS_PATH",
        "PLAYWRIGHT_SKIP_BROWSER_GC",
    ] {
        // Empty when the name is not on the list at all, so nothing asked for it.
        let held = field_of(&session, &format!("var {tool}"));
        assert!(
            !["", "none"].contains(&held.as_str()),
            "the box's session does not hold {tool}: {session:?}"
        );
    }
    for tool in skein::place::session_exports() {
        let key = format!("var {tool}");
        assert_eq!(
            field_of(&crossed, &key),
            field_of(&session, &key),
            "a crossing into the box does not carry the session's {tool}: {crossed:?}"
        );
    }
    // Compared with the PATH the launcher exported, not the agent's: the agent's `bash -lc` sources
    // the profile again, and a substrate's profile may add to it (Ubuntu's appends `/snap/bin`). A
    // crossing never takes PATH from the session, so the launcher's export is what it must match.
    assert!(
        field_of(&session, "path").contains(&launched_path) && !launched_path.is_empty(),
        "the box's tmux server holds no PATH, or one its agent does not run on: \
         {launched_path:?} against {session:?}"
    );
    assert_eq!(
        field_of(&crossed, "path"),
        launched_path,
        "a crossing into the box runs on a PATH other than the one its session exported"
    );
    assert_eq!(
        (
            field_of(&crossed, "cargo"),
            field_of(&crossed, "says").starts_with("cargo ")
        ),
        ("0".to_string(), true),
        "`cargo --version` failed through a crossing into the box: {crossed:?}"
    );
}

/// A report of `<key> <value>` lines fit to print in a failure message: a value that is one of
/// this file's own `skein-test-` sentinels, or `none`, is shown; anything else is a credential the
/// machine supplied, and only its length is (SKEIN-1342).
fn redacted(report: &str) -> String {
    report
        .lines()
        .map(|line| {
            let (key, value) = line.split_once(' ').unwrap_or((line, ""));
            if value.is_empty() || value == "none" || value.starts_with("skein-test-") {
                line.to_string()
            } else {
                format!("{key} <some other credential, {} chars>", value.len())
            }
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

/// **No box holds the sandbox's placeholder Anthropic key, and a key that is not the placeholder
/// survives, login or no login** (SKEIN-1813, after SKEIN-543 and SKEIN-1334).
///
/// sbx hands every box `ANTHROPIC_API_KEY=proxy-managed`. The launcher used to drop it only from a
/// box that had a login when it started, and the box's tmux server kept that answer for its whole
/// life: a login that landed later left the skein-shell pane, every new window, every crossing and
/// any agent already running on the placeholder, failing with "Invalid API key". The owner chose
/// never to hand it out. So the launcher removes that one value from every box, and nothing else.
///
/// Driven for real: the real launcher starts two boxes from an environment holding a key.
///   * `placeholder`: the sandbox's own `proxy-managed`, and no login anywhere
///     (`sandbox_home_with_agent` makes the fleet's `.claude` with no credential in it).
///   * `own`: a key that is not the placeholder, and a Claude login in the box's private home, the
///     case the old rule dropped the key for.
///
/// In each, the key is read back from every way a process comes to be in a box: the skein-shell
/// pane the launcher starts, a window opened in it afterwards, an agent session made the way
/// `sandbox::agent_session_shell` makes one (`tmux new-session` round the guarded command,
/// single-quoted), and a crossing (`Place::exec`). Each writes into the box's `/tmp`.
///
/// What would make each assertion fail:
///   * `placeholder`, every reader: the launcher's unset deleted, or put back behind the login
///     test, which this box has not got. The crossing alone: `Place::enter` carrying skein-server's
///     value rather than the session's.
///   * `own`, every reader: the launcher unsetting whatever the name holds, or unsetting it when
///     the box has a login, which is the rule this replaced.
///   * `own`, the agent session alone: `runtime::guarded_agent_command` dropping the key when a
///     login exists, as it did until SKEIN-1813.
#[test]
fn no_box_holds_the_placeholder_key_and_a_key_of_its_own_survives() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so it cannot host a box",
        );
    }
    let root = scratch_named("nokey");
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
    install_launcher(FLEET).expect("install box-session.sh");
    assert!(
        !sandbox_home.join(".claude/.credentials.json").exists(),
        "the fixture's fleet holds a login, so the placeholder box would start with one"
    );

    // Written to a temporary name and moved, so the poll below never reads half a report.
    let report = |file: &str| {
        format!(
            "printf 'anthropic %s\\n' \"${{ANTHROPIC_API_KEY-none}}\" > /tmp/{file}.tmp && \
             mv /tmp/{file}.tmp /tmp/{file}"
        )
    };
    let mut seen = Vec::new();
    for (case, name, key) in [
        ("placeholder", "nokey-main", "proxy-managed"),
        ("own", "ownkey-main", "skein-test-own-key"),
    ] {
        pins.set("ANTHROPIC_API_KEY", key);
        if case == "own" {
            let claude = PathBuf::from(box_root(&skein::util::Name::new(name).unwrap()))
                .join("home/.claude");
            fs::create_dir_all(&claude).unwrap();
            fs::write(
                claude.join(".credentials.json"),
                r#"{"claudeAiOauth":{"accessToken":"skein-test-access","refreshToken":"skein-test-refresh"}}"#,
            )
            .unwrap();
        }
        let script = session_script(
            &skein::util::Name::new(name).unwrap(),
            "skein-shell",
            &format!("{}; exec sleep 300", report("pane")),
        );
        let launched = sandbox_itself(FLEET)
            .exec(&script, Duration::from_secs(60))
            .unwrap_or_else(|e| panic!("start the {case} box: {e}"));
        let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
        let ns_start = sh(&format!(
            "sed -n 's/.*) //p' /proc/{anchor}/stat | cut -d' ' -f20"
        ))
        .parse::<u64>()
        .expect("the anchor's start time");
        record_place(
            name,
            &PlaceRecord {
                sandbox: FLEET.into(),
                ns_pid: anchor,
                home: sandbox_home.display().to_string(),
                tree: "/".into(),
                sock: box_sock(&skein::util::Name::new(name).unwrap()),
                generation: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                    .expect("a boot id")
                    .trim()
                    .to_string(),
                ns_start,
                ..Default::default()
            },
        )
        .expect("place the box");

        let box_tmp = PathBuf::from(format!(
            "{}/tmp",
            box_root(&skein::util::Name::new(name).unwrap())
        ));
        let wait_for = |file: &str| {
            let path = box_tmp.join(file);
            let deadline = Instant::now() + Duration::from_secs(30);
            while !path.exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
            fs::read_to_string(&path).unwrap_or_default()
        };
        let place = place_of(&skein::util::Name::new(name).unwrap()).expect("placed");
        let tmux = place.tmux();
        let pane = wait_for("pane");
        let windowed = place.exec(
            &format!(
                "{tmux} new-window -d -t skein-shell {}",
                skein::util::sh_quote(&format!("{}; exec sleep 300", report("window")))
            ),
            Duration::from_secs(30),
        );
        let window = wait_for("window");
        let agent_command = skein::runtime::guarded_agent_command(
            "claude",
            &format!("{}; exec sleep 300", report("agent")),
        );
        let made = place.exec(
            &format!(
                "{tmux} new-session -d -s skein-agent {}",
                skein::util::sh_quote(&agent_command)
            ),
            Duration::from_secs(30),
        );
        let agent = wait_for("agent");
        let crossed = place.exec(
            "printf 'anthropic %s\\n' \"${ANTHROPIC_API_KEY-none}\"",
            Duration::from_secs(30),
        );

        let limits = fs::read_to_string(format!(
            "{}/limits.state",
            box_state(&skein::util::Name::new(name).unwrap())
        ))
        .unwrap_or_default();
        forget_place(name);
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
        windowed.unwrap_or_else(|e| panic!("the {case} box's window was not opened: {e}"));
        made.unwrap_or_else(|e| panic!("the {case} box's agent session was not made: {e}"));
        let crossed =
            crossed.unwrap_or_else(|e| panic!("the crossing into the {case} box did not run: {e}"));
        seen.push((
            case,
            key,
            [
                ("the skein-shell pane", pane),
                ("a new window", window),
                ("an agent session", agent),
                ("a crossing", crossed),
            ],
        ));
    }

    let field = |text: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix("anthropic "))
            .unwrap_or("")
            .to_string()
    };
    for (case, key, readers) in &seen {
        for (reader, text) in readers {
            if *case == "placeholder" {
                assert_eq!(
                    field(text),
                    "none",
                    "{reader} in a box with no login holds the sandbox's placeholder key, so an \
                     agent started there fails with \"Invalid API key\" (SKEIN-1813): {text:?}"
                );
            } else {
                assert_eq!(
                    field(text),
                    *key,
                    "{reader} in a box with a login lost a key that is not the placeholder: the \
                     launcher must remove the placeholder value and never a key of somebody's \
                     own (SKEIN-1813): {text:?}"
                );
            }
        }
    }
}

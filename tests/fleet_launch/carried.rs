//! A box started before skein was updated goes on working after it (SKEIN-1518): it is entered, its
//! agent restarted alone, and it is stopped and started again, by a skein whose own starts no longer
//! have the launcher that made it.
//!
//! The old launcher is `tests/data/box-session-c522555b.sh`, whole. What that launcher ran on either
//! side of itself is stood in for: its directories are made and handed over by the wrapper below, and
//! bwrap is given the two mounts that make the box's `/tmp` and home its own.

use super::realbox::said_for;
use super::*;

/// What `skein box-start` was to the old launcher, in front of it and behind it. `@REAL@` is this
/// build's skein, for every other thing a start asks of it, and `@OLD@` the launcher.
const OLD_START: &str = r#"#!/bin/bash
if [ "$1 $2" = "box-start --launch" ]; then
  shift 3
  root="$2"
  mkdir -p "$root/home/.local/state" "$root/home/.claude" "$root/tmp" "$root/bin" "$root/tree" "$5"
  touch "$root/started-by-the-old-launcher"
  exec 10<"$root/home" 11<"$root/tmp" 12<"$root/home/.local/state" 13<"$root/bin"
  export SKEIN_BOX_HELD="home=10 tmp=11 state=12 bin=13" SKEIN_BOX_EXEC="$0"
  exec bash '@OLD@' "$@"
fi
if [ "$1 $2" = "box-start --bwrap" ]; then
  state="$5" tmp="$6" home="$7"
  shift 12
  words=()
  while [ "$1" != --pane ]; do words+=("$1"); shift; done
  shift
  export SKEIN_GIT_TOKENS="$state/git-tokens"
  exec env -u GH_TOKEN -u SSH_AUTH_SOCK -u SKEIN_BOX_WALLS bwrap --dev-bind / / \
    --bind-fd "$tmp" /tmp --bind-fd "$home" "$HOME" "${words[@]}" "rust node" "$@"
fi
exec '@REAL@' "$@"
"#;

/// The names of the tmux sessions a box's server has.
fn sessions(sock: &str) -> Vec<String> {
    let out = Command::new("tmux")
        .args(["-S", sock, "ls", "-F", "#{session_name}"])
        .output()
        .expect("tmux");
    let mut names: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect();
    names.sort();
    names
}

/// Enter the box at `name`, hold what a crossing is given against what its server holds, and restart
/// its agent alone: the box and its other session go on.
fn enter_and_restart_the_agent(name: &skein::util::Name, what: &str) {
    let placed = shared_record(name.as_str()).expect("the box is placed");
    let server = fs::read(format!("/proc/{}/environ", placed.ns_pid)).expect("the box is up");
    let held: Vec<String> = server
        .split(|b| *b == 0)
        .map(|v| String::from_utf8_lossy(v).to_string())
        .collect();
    let boxed = place_of(name).expect("placed");
    let names: Vec<&str> = skein::place::session_exports().collect();
    let ask: String = names
        .iter()
        .map(|n| format!("printf 'var {n} %s\\n' \"${{{n}-none}}\"\n"))
        .collect();
    let crossed = boxed
        .exec(&ask, Duration::from_secs(30))
        .unwrap_or_else(|e| panic!("{what} cannot be entered: {e}"));
    for n in &names {
        let own = held
            .iter()
            .find_map(|v| v.strip_prefix(&format!("{n}=")))
            .unwrap_or("none");
        assert_eq!(
            said_for(&crossed, &format!("var {n}")),
            own,
            "{what}: a crossing's {n} is not the box's own"
        );
    }
    assert_ne!(said_for(&crossed, "var SKEIN_STATE"), "none", "{what}");
    assert_eq!(said_for(&crossed, "var DISABLE_UPDATES"), "1", "{what}");

    let sock = box_sock(name);
    boxed
        .exec(
            &format!("tmux -S {sock} new-session -d -s other 'sleep 300'"),
            Duration::from_secs(30),
        )
        .unwrap_or_else(|e| panic!("{what} takes no second session: {e}"));
    let before = sessions(&sock);
    assert!(before.len() == 2, "{what}: {before:?}");
    skein::sandbox::restart_agent_session(name, None)
        .unwrap_or_else(|e| panic!("{what}: its agent was not restarted: {e}"));
    assert_eq!(
        sessions(&sock),
        ["other"],
        "{what}: more, or less, than the agent ended"
    );
    assert!(
        Path::new(&format!("/proc/{}", placed.ns_pid)).exists(),
        "{what} ended with its agent"
    );
}

/// **A box the old launcher started is entered, has its agent restarted alone, and is restarted
/// whole, by this skein** (SKEIN-1518), and the box that restart makes is this skein's own.
///
/// What makes it fail: a name the old session exports and `place::SESSION_NAMES` lacks, or one a
/// crossing gives another value; a restart that starts a second box beside the old one, or cannot
/// end it; a start that refuses what the old launcher left in the box's root.
#[test]
fn a_box_the_old_launcher_started_is_entered_restarted_and_stopped() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") || !have("python3") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux/git/python3");
    }
    let root = scratch_named("carried");
    let remote = write_remote(&root);
    let mut pins = env_pins();
    pins.set("SKEIN_WARDEN", "127.0.0.1:1");
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    let sandbox_home = sandbox_home_with_agent(&root);
    pins.set("HOME", &sandbox_home);
    let store = root.join("store");
    fs::create_dir_all(&store).unwrap();
    ensure_store(&store).expect("seed the store");
    ensure_probe_in(&store).expect("seed the store's scripts");
    let repo = Repo {
        id: "carried".into(),
        source: remote,
        store: store.to_string_lossy().into_owned(),
        ..Default::default()
    };
    save_repos(std::slice::from_ref(&repo)).expect("register the repo");
    let mut config = load_config();
    config.fleet_sandbox = FLEET.into();
    save_config(&config).expect("turn the fleet on");
    plant_claude_rollout();

    let old = root.join("old-start.sh");
    let script = OLD_START
        .replace(
            "@OLD@",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/data/box-session-c522555b.sh"
            ),
        )
        .replace("@REAL@", env!("CARGO_BIN_EXE_skein"));
    crate::common::write_executable(&old, &script);
    let name = skein::util::Name::new("carried-main").unwrap();
    let mark = Path::new(&box_root(&name)).join("started-by-the-old-launcher");
    pins.set("SKEIN_BOX_START_BIN", &old);
    start_box(
        &name,
        &repo,
        "feat/carried",
        "exec sleep 300",
        skein::place::Purpose::Manual,
    )
    .expect("start the box with the old launcher");
    let first = shared_record(name.as_str()).expect("the box is placed");
    assert!(mark.exists(), "the box is not the old launcher's");
    let block = fs::read_to_string(format!("/proc/{}/environ", first.ns_pid)).unwrap_or_default();
    assert!(
        block.contains("OLDPWD="),
        "the box's server was not started by the old launcher's shell"
    );

    // ---- skein is updated ----
    pins.set("SKEIN_BOX_START_BIN", env!("CARGO_BIN_EXE_skein"));
    fs::remove_file(&mark).unwrap();
    ensure_box_session(&name).expect("the box is up");
    assert_eq!(
        shared_record(name.as_str()).unwrap().ns_pid,
        first.ns_pid,
        "the update restarted a running box"
    );
    enter_and_restart_the_agent(&name, "the old launcher's box");

    skein::sandbox::restart_box(&name, None, skein::reports::StopReason::Restart)
        .expect("restart the whole box");
    anchor_gone(first.ns_pid);
    let second = shared_record(name.as_str()).expect("the restarted box is placed");
    assert_ne!(second.ns_pid, first.ns_pid);
    assert!(!mark.exists(), "the old launcher ran again");
    enter_and_restart_the_agent(&name, "the restarted box");

    stop_box(&name, skein::reports::StopReason::Cockpit).expect("stop the box");
    anchor_gone(second.ns_pid);
    destroy_box(&name).expect("destroy the box");
}

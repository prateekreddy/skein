//! The signal wall on a real box (SKEIN-1898): the launcher's own `exec bwrap` puts the session in
//! a Landlock domain that scopes signals, every crossing puts itself in one after `nsenter`, and
//! the box's tmux still works, from inside and through a crossing.
//!
//! The isolation suite proves the wall's shape on the launcher's lifted lines
//! (`tests/isolation_bwrap/pids.rs`); this is the whole path, which is the only place the two
//! restriction points themselves are exercised: the word in front of the session's `bash` on the
//! launcher's last line, and the word after `nsenter` in `Place::enter`.

use super::*;
use std::process::Stdio;

/// What the box's agent runs, standing in for it: whether the session may signal skein's stand-in
/// (`$1`), what skein's plugin reads to tell it is behind the wall (its state directory, the word in
/// it and its mounts), then a process skein will signal, which says so when `SIGUSR1` reaches it;
/// then it waits.
/// Everything it learns goes to the box's own `/tmp`, which the fleet reads at `<root>/tmp`.
const SESSION: &str = r#"kill -0 "$1" 2>/dev/null && w="may signal skein" || w="may not signal skein"
echo "$w" > /tmp/wall.session
{ echo "state $SKEIN_STATE"; echo "signals $(cat "$SKEIN_STATE/signals.state")"
  cat /proc/self/mountinfo; } > /tmp/wall.facts.new
mv /tmp/wall.facts.new /tmp/wall.facts
sh -c 'trap "echo caught USR1 > /tmp/wall.inbox; exit 0" USR1; echo $$ > /tmp/wall.inbox.pid.new; mv /tmp/wall.inbox.pid.new /tmp/wall.inbox.pid; while :; do sleep 0.1; done' &
exec sleep 400"#;

/// What a crossing runs: its user namespace, whether it may signal skein's stand-in (`$1`) and the
/// session's process (`$2`), what came of sending skein's stand-in `SIGUSR1`, and whether it may
/// gain privileges (`NoNewPrivs`).
const CROSSING: &str = r#"readlink /proc/self/ns/user
kill -0 "$1" 2>/dev/null && echo "may signal skein" || echo "may not signal skein"
kill -0 "$2" 2>/dev/null && echo "may signal the session" || echo "may not signal the session"
if err=$(kill -USR1 "$1" 2>&1); then echo "sent"; else echo "refused: $err"; fi
grep '^NoNewPrivs:' /proc/self/status"#;

/// Wait up to `secs` for `path` to hold something, and return it trimmed.
fn read_when_written(path: &Path, secs: u64) -> String {
    let until = Instant::now() + Duration::from_secs(secs);
    loop {
        let got = fs::read_to_string(path).unwrap_or_default();
        if !got.trim().is_empty() || Instant::now() > until {
            return got.trim().to_string();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The options of the mount `path` is on, from a `/proc/<pid>/mountinfo`: the longest mount point at
/// or above it, the later of two at one point. What the plugin's `mountOptionsOf` reads
/// (`src/plugin/hooks/allow.ts`); no path here has a character mountinfo escapes.
fn mount_options<'a>(mountinfo: &'a str, path: &str) -> &'a str {
    mountinfo
        .lines()
        .filter_map(|l| {
            let mut fields = l.split(' ').skip(4);
            Some((fields.next()?, fields.next()?))
        })
        .filter(|(at, _)| Path::new(path).starts_with(at))
        .max_by_key(|(at, _)| at.len())
        .map(|(_, options)| options)
        .unwrap_or_default()
}

/// Field 22 of `/proc/<pid>/stat`, the process's start time: with the pid, what identifies it.
fn start_time(pid: i32) -> Option<String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = &stat[stat.rfind(')')? + 2..];
    after.split(' ').nth(19).map(str::to_string)
}

/// Is `pid` `ancestor` or below it, by the parent chain in `/proc`?
fn descends_from(pid: i32, ancestor: i32) -> bool {
    let mut at = pid;
    while at > 1 {
        if at == ancestor {
            return true;
        }
        let Ok(status) = fs::read_to_string(format!("/proc/{at}/status")) else {
            return false;
        };
        at = status
            .lines()
            .find_map(|l| l.strip_prefix("PPid:"))
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0);
    }
    false
}

/// **A real box's session and its crossings are walled in, skein still signals in, and its tmux
/// still works through a crossing** (SKEIN-1898).
///
/// One box, started by the real launcher with this build's skein installed where the launcher looks
/// for it, and one stand-in for skein, spawned by this test with no namespace. In order:
///
/// * **the session** may not signal skein's stand-in — the launcher's `exec bwrap … --
///   "${scope_cmd[@]}" bash …`;
/// * **a crossing** may not signal skein's stand-in, nor the session's process, and its `SIGUSR1`
///   to skein is refused — `Place::enter`'s `nsenter … -- "${skein_scope[@]}" "$@"`;
/// * **the facts skein's plugin allows a shell command on** (SKEIN-2027,
///   `src/plugin/hooks/allow.ts`): in the session, `signals.state` says `scoped` and the state it is
///   in is mounted read-only. The third, `NoNewPrivs`, bwrap sets for the session; a crossing gets it
///   from the wall, so nothing skein runs in a box gains root through a setuid program such as sudo;
/// * **skein** signals the session's process, and it lands;
/// * **tmux**: an attach through a crossing, the path `skein attach` takes, reaches the session's
///   server, runs a command in it and detaches cleanly.
///
/// **What would make this fail**: the scope word taken out of the launcher's `exec bwrap` line (the
/// session line), or out of `Place::enter` (the crossing lines, `NoNewPrivs` first); the box's state
/// bound writable in `fleet::walls` (the mount's options); and a wall that broke tmux between a
/// crossing's client and the session's server.
#[test]
fn a_scoped_box_keeps_its_signals_in_and_its_tmux_working() {
    let _env = env_lock();
    // The real crossing is this test's subject, as it is the suite's (see `lifecycle.rs`).
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") || !have("script") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux/git/script, so the signal \
             wall on a real box was NOT measured",
        );
    }
    let support = skein::scope::support();
    assert_eq!(
        landlock_scopes(),
        support.is_ok(),
        "the suite's landlock-scope probe and skein::scope::support disagree about this kernel \
         ({support:?}), so the no-skip gate is asking a different question from the launcher"
    );
    if let Err(why) = support {
        return skip(&format!(
            "{why}, so a box here starts unscoped and the signal wall on a real box was NOT \
             measured"
        ));
    }
    let root = scratch_named("sigscope");
    let remote = write_remote(&root);
    let sandbox_home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    let name = skein::util::Name::new(BOX).unwrap();
    // Uncovered, as `lifecycle.rs`'s box is and for its reason; an uncovered box is still walled
    // in, since only the workshop box is not.
    skein::fleet::allow_uncovered(&name, true).expect("this fixture's box is uncovered on purpose");
    install_launcher(FLEET).expect("install box-session.sh");
    // skein, where the launcher and every crossing look for it: this build's.
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_skein"), root.join("boxes/.skein/skein"))
        .expect("install skein in the fixture's fleet");

    let place = sandbox_itself(FLEET);
    place
        .exec(
            &clone_script(&name, &remote, "main", "feat/wall", ""),
            Duration::from_secs(120),
        )
        .expect("clone");

    // skein's stand-in, which nothing in the box may signal.
    let mut skein = Command::new("sh")
        .args([
            "-c",
            "trap 'echo caught USR1; exit 0' USR1; while :; do sleep 0.1; done",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("sh");
    let skein_pid = skein.id() as i32;
    let skein_started = start_time(skein_pid).expect("the stand-in is running");

    let agent = format!(
        "bash -c {} wall {skein_pid}",
        skein::util::sh_quote(SESSION)
    );
    let launched = place
        .exec(
            &session_script(&name, "skein-agent", &agent),
            Duration::from_secs(60),
        )
        .expect("start the box");
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
    // And says so where skein reads it (SKEIN-1901; SKEIN-1518, slice 5): `signals.state` in the
    // box's host state, from the helper's answer to `--check`, since only the helper knows what
    // the kernel offers.
    assert_eq!(
        skein::fleet::signals_said(&name).as_deref(),
        Some("scoped"),
        "the start of a box behind the signal wall did not say so in its host state: {launched}"
    );
    let box_tmp = Path::new(&box_root(&name)).join("tmp");

    // ---- the session ----
    assert_eq!(
        read_when_written(&box_tmp.join("wall.session"), 20),
        "may not signal skein",
        "the box's session may signal skein's process, so the launcher did not put it behind the \
         signal wall"
    );

    // ---- the facts the plugin reads ----
    let facts = read_when_written(&box_tmp.join("wall.facts"), 20);
    let fact = |key: &str| {
        facts
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .unwrap_or_default()
            .trim()
    };
    assert_eq!(fact("signals "), "scoped", "{facts}");
    let state = fact("state ");
    assert!(
        state.starts_with('/') && mount_options(&facts, state).split(',').any(|o| o == "ro"),
        "the session's state directory {state:?} is not mounted read-only, so the box could write \
         the word its plugin allows shell commands on:\n{facts}"
    );

    // ---- a crossing ----
    let inbox: i32 = read_when_written(&box_tmp.join("wall.inbox.pid"), 20)
        .parse()
        .expect("the session's process said its pid");
    assert!(
        descends_from(inbox, anchor as i32),
        "the pid the session reported, {inbox}, is not under the box's tmux server, so nothing \
         may signal it"
    );
    let inbox_started = start_time(inbox).expect("the session's process is running");
    let generation = fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .unwrap()
        .trim()
        .to_string();
    let ns_start = start_time(anchor as i32)
        .and_then(|s| s.parse::<u64>().ok())
        .expect("the anchor's start time");
    record_place(
        BOX,
        &PlaceRecord {
            sandbox: FLEET.into(),
            ns_pid: anchor,
            home: sandbox_home.to_string_lossy().into_owned(),
            tree: format!("{}/tree", box_root(&name)),
            sock: box_sock(&name),
            generation,
            ns_start,
            ..Default::default()
        },
    )
    .unwrap();
    let boxed = place_of(&name).expect("placed");
    let crossed = boxed
        .exec(
            &format!(
                "bash -c {} crossing {skein_pid} {inbox}",
                skein::util::sh_quote(CROSSING)
            ),
            Duration::from_secs(30),
        )
        .expect("a crossing runs in the box");
    let said: Vec<&str> = crossed.lines().collect();
    let own_ns = fs::read_link("/proc/self/ns/user").unwrap();
    assert_ne!(
        said.first().copied(),
        Some(own_ns.to_string_lossy().as_ref()),
        "the crossing ran in the test's own user namespace, so it says nothing about a box"
    );
    assert_eq!(
        said.get(4).copied(),
        Some("NoNewPrivs:\t1"),
        "a crossing may gain privileges through a setuid program: {crossed}"
    );
    assert_eq!(
        said.get(1..3),
        Some(&["may not signal skein", "may not signal the session"][..]),
        "a crossing may signal skein's process or the session's, so `Place::enter` did not put it \
         behind the signal wall: {crossed}"
    );
    assert!(
        said.get(3).is_some_and(|l| l.starts_with("refused:")),
        "a crossing's SIGUSR1 to skein's process was not refused: {crossed}"
    );
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        skein.try_wait().unwrap().is_none()
            && start_time(skein_pid).as_deref() == Some(skein_started.as_str()),
        "skein's stand-in ended, though every signal from the box was refused"
    );

    // ---- skein signals in ----
    assert_eq!(
        start_time(inbox).as_deref(),
        Some(inbox_started.as_str()),
        "the session's process is no longer the one that reported its pid"
    );
    // SAFETY: a plain kill(2) of a pid under this test's own box's tmux server, re-identified by
    // its start time just above.
    let sent = unsafe { libc::kill(inbox, libc::SIGUSR1) };
    assert_eq!(
        sent,
        0,
        "skein's SIGUSR1 to the box's process was refused: {}",
        std::io::Error::last_os_error()
    );
    assert_eq!(
        read_when_written(&box_tmp.join("wall.inbox"), 10),
        "caught USR1",
        "skein's SIGUSR1 did not reach the box's process"
    );

    // ---- tmux, through a crossing ----
    // `skein attach`'s shape: a crossing whose shell ends in `tmux attach-session`. The client is
    // in the crossing's domain and the server in the session's; the attach runs a command in the
    // server, which writes into the box, and then detaches, which ends the client cleanly.
    let attach = format!(
        r"exec {} -u attach-session -t skein-agent \; run-shell 'echo attached > /tmp/wall.attach' \; detach-client",
        boxed.tmux()
    );
    let argv = boxed.interactive_argv(&attach);
    let line = argv
        .iter()
        .map(|a| skein::util::sh_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    let attached = Command::new("timeout")
        .args(["30", "script", "-qec", &line, "/dev/null"])
        .env("TERM", "xterm")
        .stdin(Stdio::null())
        .output()
        .expect("script");
    let shown = String::from_utf8_lossy(&attached.stdout);
    assert!(
        attached.status.success() && shown.contains("detached"),
        "an attach through a crossing did not attach to the session and detach cleanly ({}): \
         {shown}",
        attached.status
    );
    assert_eq!(
        read_when_written(&box_tmp.join("wall.attach"), 10),
        "attached",
        "the attach through a crossing did not run its command in the session's tmux server"
    );
    // And the server is still up: a session that a crossing's client could reach and the wall then
    // ended would leave the box down.
    assert!(
        Path::new(&format!("/proc/{anchor}")).exists(),
        "the box's tmux server ended during the attach"
    );

    // ---- teardown through skein's own lifecycle ----
    stop_box(&name, skein::reports::StopReason::Cockpit).expect("stop the box");
    anchor_gone(anchor);
    forget_place(BOX);
    if start_time(skein_pid).as_deref() == Some(skein_started.as_str()) {
        skein.kill().ok();
    }
    skein.wait().ok();
}

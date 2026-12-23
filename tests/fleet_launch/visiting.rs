//! A visiting box (SKEIN-1742): started for another machine's job with no agent, no login, no
//! credential-proxy keys, no gateways, no peer network, no Docker and no store, with a tools area
//! of its own, and a job window opened in it from outside lands in the box's own cgroup.

use super::*;

/// What a window in the box writes about itself, read back on the host.
fn window_report(tree: &str) -> Option<String> {
    fs::read_to_string(format!("{tree}/.skein-test-report"))
        .ok()
        .filter(|t| t.contains("\nend\n"))
}

/// Whether `pid` has `ancestor` above it in the process tree.
fn descends_from(mut pid: u32, ancestor: u32) -> bool {
    for _ in 0..64 {
        if pid == ancestor {
            return true;
        }
        let Some(parent) = fs::read_to_string(format!("/proc/{pid}/status"))
            .ok()
            .and_then(|s| {
                s.lines()
                    .find_map(|l| l.strip_prefix("PPid:"))
                    .and_then(|v| v.trim().parse::<u32>().ok())
            })
        else {
            return false;
        };
        if parent <= 1 {
            return false;
        }
        pid = parent;
    }
    false
}

/// **A visiting box comes up with nothing of this machine's but its namespace, its cgroup and its
/// own tools area, and a job window opened in it from outside is a child of the box's own tmux
/// server, in the box's cgroup and mount namespace.**
///
/// What would make each part fail:
/// - the job window opened by a crossing (`nsenter`) rather than through the box's tmux server:
///   the window's process would not descend from the anchor, and its cgroup would be the caller's;
/// - the launcher ignoring `SKEIN_BOX_VISITING`: the sandbox's login would be merged into the box,
///   `oauthAccount` seeded, the placeholder keys and gateways inherited, the peer registry bound
///   and the Docker socket reachable;
/// - no tools area named for a box with no store: `~/.repo-tools` would not be the repo's
///   directory on the fleet's disk;
/// - an agent session started with it: the box's server would hold more than `skein-shell`;
/// - skein's home left out of the mounts a box is covered from (`fleet_serve_mounts`) and the cover
///   over its `private/` dropped too (`fleet::walls::private_covers`), since each holds alone: the
///   window reads the cockpit's token.
#[test]
fn a_visiting_box_is_given_nothing_and_its_job_window_lands_in_its_cgroup() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("python3") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux/python3");
    }
    let root = scratch_named("visiting");
    let mut pins = env_pins();
    pins.set("SKEIN_WARDEN", "127.0.0.1:1");
    pins.set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        // The destroy at the end runs the box's docker teardown (SKEIN-1408).
        .set("SKEIN_TEST_DOCKER", common::NO_DOCKER)
        // And skein's own cgroup paths where nothing is (SKEIN-1840).
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        // What the sandbox hands every other box, each of which a visiting box must not inherit.
        .set("ANTHROPIC_API_KEY", "skein-test-proxy-placeholder")
        .set("MCP_GATEWAY_URL", "http://127.0.0.1:1/skein-test-gateway")
        .set("SSH_AUTH_SOCK_GATEWAY", "/nonexistent/skein-test-agent")
        .set("GH_TOKEN", "skein-test-gh");
    let sandbox_home = root.join("sandbox-home");
    fs::create_dir_all(sandbox_home.join(".claude")).unwrap();
    fs::write(
        sandbox_home.join(".claude/.credentials.json"),
        br#"{"claudeAiOauth":{"accessToken":"SEEDED","refreshToken":"r"}}"#,
    )
    .unwrap();
    fs::write(
        sandbox_home.join(".claude.json"),
        r#"{"oauthAccount":{"emailAddress":"skein-test@example.invalid"}}"#,
    )
    .unwrap();
    // A peer's registration, which every other box sees through the peer network's bind.
    fs::create_dir_all(sandbox_home.join(".claude/sessions")).unwrap();
    fs::write(sandbox_home.join(".claude/sessions/4242.json"), "{}").unwrap();
    pins.set("HOME", &sandbox_home);
    let mut config = load_config();
    config.fleet_sandbox = FLEET.into();
    // A machine that holds no repos still takes a visiting box: it is skein's own.
    config.holds_repos = false;
    save_config(&config).expect("turn the fleet on");

    // The two tokens a visiting box must never hold (SKEIN-1797): the cockpit's, which is all its
    // API asks of a caller on `host.docker.internal:7878` or loopback, and the fleet agent's, which
    // runs commands as the sandbox. Each is planted where skein keeps it, with a value to look for.
    let agent_token = root.join("boxes/.skein/private/fleet-agent.token");
    fs::create_dir_all(agent_token.parent().unwrap()).unwrap();
    fs::write(&agent_token, "skein-test-agent-token-canary").unwrap();
    let api_token = skein::apiauth::token_path_in(&root.join("skein"));
    fs::create_dir_all(api_token.parent().unwrap()).unwrap();
    fs::write(&api_token, "skein-test-api-token-canary").unwrap();
    let v = skein::repos::visiting::ensure(
        &root.join("skein"),
        "f1ee7abc-0000",
        "m3-max",
        "synapse",
        "synapse-amber",
    )
    .expect("a visiting record");
    plant_claude_rollout();
    skein::fleet::start_visiting_box(&v).expect("start the visiting box");
    let name = v.box_name.as_str();
    let placed = shared_record(name).expect("the visiting box is placed");
    assert_eq!(placed.purpose, skein::place::Purpose::Visiting);
    // The whole mount cover, the one every box of a person's repo gets: the volume's `api-token`,
    // `credentials/` and `github-pats/`, and `.skein/private/`, are out of its reach. An uncovered
    // box reads the first three, and the workshop box all four (`tests/isolation_bwrap/cover.rs`),
    // so "covered" is what keeps both tokens out of a visiting box.
    assert_eq!(
        placed.exposure.as_deref(),
        Some("covered"),
        "a visiting box did not get the full mount cover"
    );
    let anchor = placed.ns_pid;
    starts_as_recorded(name);

    // Its own session and nothing else: no agent's.
    let sessions = sh(&format!(
        "tmux -S {} ls -F '#{{session_name}}'",
        box_sock(&skein::util::Name::new(name).unwrap())
    ));
    assert_eq!(
        sessions, "skein-shell",
        "a visiting box runs no agent session"
    );

    let tree = format!("{}/tree", box_root(&skein::util::Name::new(name).unwrap()));
    let script = format!(
        "r={tree}/.skein-test-report; {{ \
           echo \"pid $$\"; \
           echo \"cgroup $(cat /proc/self/cgroup)\"; \
           echo \"mnt $(readlink /proc/self/ns/mnt)\"; \
           for v in ANTHROPIC_API_KEY MCP_GATEWAY_URL SSH_AUTH_SOCK_GATEWAY GH_TOKEN; do \
             [ -n \"${{!v-}}\" ] && echo \"leaked $v\"; done; \
           [ -e \"$HOME/.claude/.credentials.json\" ] && echo 'leaked login'; \
           grep -q oauthAccount \"$HOME/.claude.json\" 2>/dev/null && echo 'leaked account'; \
           [ -n \"$(ls -A \"$HOME/.claude/sessions\" 2>/dev/null)\" ] && echo 'leaked peers'; \
           [ -e \"$HOME/shared\" ] && echo 'leaked shared'; \
           if [ -e /run/docker.sock ]; then \
             python3 -c 'import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(\"/run/docker.sock\")' \
               2>/dev/null && echo 'leaked docker'; fi; \
           cat {agent_token} 2>/dev/null | grep -q canary && echo 'leaked agent token'; \
           cat {api_token} 2>/dev/null | grep -q canary && echo 'leaked api token'; \
           env | grep -q -e api-token-canary -e agent-token-canary && echo 'leaked token in env'; \
           echo visiting-tools > \"$HOME/.repo-tools/marker\" || echo 'no tools'; \
           echo end; \
         }} > $r.tmp; mv $r.tmp $r; sleep 60",
        agent_token = agent_token.display(),
        api_token = api_token.display()
    );
    let window = skein::fleet::open_window(
        &skein::util::Name::new(name).unwrap(),
        "job-j-test",
        &tree,
        &["bash".to_string(), "-c".to_string(), script],
    )
    .expect("open a job window");
    assert!(window.starts_with('@'), "tmux names the window: {window:?}");
    let deadline = Instant::now() + Duration::from_secs(20);
    let report = loop {
        if let Some(r) = window_report(&tree) {
            break r;
        }
        assert!(Instant::now() < deadline, "the job window never reported");
        std::thread::sleep(Duration::from_millis(100));
    };
    let field = |key: &str| -> String {
        report
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{key} ")))
            .unwrap_or_default()
            .to_string()
    };
    let pid: u32 = field("pid").parse().expect("the window said its pid");

    // ---- the cgroup: the window is the box server's child, so it is where the box is ----
    assert!(
        descends_from(pid, anchor),
        "the job window ({pid}) is not a child of the box's tmux server ({anchor}): a process \
         started from outside is in the caller's cgroup, not the box's"
    );
    let anchor_cgroup = sh(&format!("cat /proc/{anchor}/cgroup"));
    assert_eq!(
        field("cgroup"),
        anchor_cgroup,
        "the job window is not in the box's cgroup"
    );
    if skein::fleet::is_capped(&placed.ceiling) {
        assert!(
            anchor_cgroup.contains(&format!("/skein/{name}")),
            "{anchor_cgroup}"
        );
    }
    assert_eq!(
        field("mnt"),
        sh(&format!("readlink /proc/{anchor}/ns/mnt")),
        "the job window is not in the box's mount namespace"
    );
    assert_ne!(
        field("mnt"),
        sh("readlink /proc/self/ns/mnt"),
        "the job window ran outside any box"
    );

    // ---- nothing of this machine's was handed to it ----
    let leaks: Vec<&str> = report
        .lines()
        .filter(|l| l.starts_with("leaked") || *l == "no tools")
        .collect();
    assert!(leaks.is_empty(), "a visiting box was given: {leaks:?}");
    // Both tokens are still where the box looked, so not reading them is the cover's doing.
    for (at, canary) in [
        (&agent_token, "skein-test-agent-token-canary"),
        (&api_token, "skein-test-api-token-canary"),
    ] {
        assert_eq!(
            fs::read_to_string(at).unwrap_or_default(),
            canary,
            "{} is not the token this test planted, so the box could not have read it either",
            at.display()
        );
    }

    // ---- and its tools area is its repo's own, on the fleet's disk ----
    let tools = root
        .join("boxes/.repo-tools")
        .join(&v.repo_id)
        .join("marker");
    assert_eq!(
        fs::read_to_string(&tools).unwrap_or_default().trim(),
        "visiting-tools",
        "~/.repo-tools in the visiting box is not {}",
        tools.display()
    );

    let _ = destroy_box(&skein::util::Name::new(name).unwrap());
}

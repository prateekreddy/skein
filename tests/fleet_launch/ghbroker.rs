//! A started box with the GitHub broker answering (SKEIN-2002): what its start gives it, and a
//! `gh api` from inside it that succeeds through the broker holding only a placeholder.

use super::*;

#[path = "../common/tls_github.rs"]
mod tls_github;

/// The made-up token the fake GitHub accepts for `o/r`.
const REAL: &str = "skein-test-token-for-o-r-1111";

/// What the box's agent runs, once. Leaves its findings in `/tmp/broker` in the box.
const PROBE: &str = r#"
set -u
w=/tmp/broker; rm -rf "$w"; mkdir -p "$w"
case "${HTTPS_PROXY-}" in "http://$SKEIN_BOX:"*"@127.0.0.1:"*) echo yes ;; *) echo no ;; esac > "$w/proxy"
printf '%s' "${NO_PROXY-}" > "$w/no_proxy"
printf '%s' "${GIT_SSL_CAINFO-}" > "$w/cainfo"
printf '%s' "${SSH_AUTH_SOCK_GATEWAY-}" > "$w/gateway"
git config --get-all url.https://github.com/.insteadof > "$w/insteadof" 2>&1
cat "$SKEIN_STATE/git-tokens/o%2Fr" > "$w/token" 2>&1
export GH_CONFIG_DIR="$w/gh" GH_NO_UPDATE_NOTIFIER=1 GH_PROMPT_DISABLED=1
gh api repos/o/r > "$w/api.out" 2> "$w/api.err"; echo $? > "$w/api.rc"
"#;

/// **A box started while the broker answers holds a placeholder, goes through the broker, and
/// `gh api` from inside it reaches GitHub with the real token the broker swaps in.**
///
/// One box, started through `fleet::session_script` and the installed launcher under real bwrap,
/// with the broker running in this process for the fixture's home and a made-up GitHub behind it.
///
/// What would make it fail:
///   * `BoxSpec::gh_broker` not naming the broker, or the start not reading the box's key —
///     `proxy` reads `no`, and `gh` goes direct with a placeholder GitHub refuses;
///   * the start leaving the GitHub hosts in `NO_PROXY` — `no_proxy`, and `gh` skips the broker;
///   * the CA bundle not given — `gh` refuses the broker's certificate;
///   * the box's file holding the token rather than a placeholder — `token`;
///   * the start not saying it took the broker's route (SKEIN-2024) — `ghbroker.route`, and the
///     box's next refresh would place its tokens;
///   * the start not reading the broker for what the box inherits (`BoxSpec::for_box`), so the
///     sandbox's routes to GitHub are handed over: the ssh-agent gateway's address arrives —
///     `gateway`. (`GH_TOKEN` is removed from every box, and its one holder, the launcher's
///     starting environment, has exited before an agent runs; the spec's render test is where the
///     launcher is shown not to be handed it.) A GitHub ssh address goes over HTTPS through the
///     broker, by the box's `insteadOf` pair — `insteadof`.
#[test]
fn a_box_started_with_the_broker_reaches_github_holding_only_a_placeholder() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") || !have("gh") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, git or gh, so a box going \
             to GitHub through the broker was NOT checked",
        );
    }
    let name = "broker-main";
    let root = scratch_named("ghbroker");
    let sandbox_home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        .set("SSH_AUTH_SOCK_GATEWAY", "skein-test-gateway.invalid:3129");
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh");
    let home = skein::config::skein_home();

    // The made-up GitHub, and the broker in front of it.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let ca = tls_github::FakeCa::new();
    let seen: tls_github::Seen = Default::default();
    let saw = seen.clone();
    let github = tls_github::serve_tls(&rt, ca.server(&["api.github.com"]), move |req| {
        let saw = saw.clone();
        async move {
            let auth = req
                .headers()
                .get("authorization")
                .and_then(|h| h.to_str().ok())
                .unwrap_or("")
                .to_string();
            saw.lock()
                .unwrap()
                .push(format!("{} {auth}", req.uri().path()));
            match (req.uri().path(), auth == format!("token {REAL}")) {
                ("/repos/o/r", true) => tls_github::reply(200, r#"{"full_name":"o/r"}"#),
                _ => tls_github::reply(401, r#"{"message":"Bad credentials"}"#),
            }
        }
    });
    rt.block_on(skein::ghbroker::start(
        skein::ghbroker::proxy::Config {
            home: home.clone(),
            github_at: Some(github),
            extra_roots: vec![ca.der()],
            upstream_proxy: None,
            limits: Default::default(),
        },
        None,
    ))
    .expect("the broker starts");

    let box_name = skein::util::Name::new(name).unwrap();
    // The box's own "GitHub through the broker" switch, which is what sends it there.
    skein::ghbroker::set_for(&home, &box_name, true).unwrap();
    fs::create_dir_all(box_root(&box_name)).unwrap();
    let tokens = PathBuf::from(box_state(&box_name)).join("git-tokens");
    fs::create_dir_all(&tokens).unwrap();
    skein::ghbroker::book::place(
        &home,
        &box_name,
        &tokens.join("o%2Fr"),
        &skein::secret::Secret::new(REAL),
    )
    .unwrap();

    fs::write(root.join("probe.sh"), PROBE).unwrap();
    let agent = format!(
        "bash {} > /tmp/broker.log 2>&1; : > /tmp/broker.done; exec sleep 300",
        skein::util::sh_quote(root.join("probe.sh").to_string_lossy().as_ref())
    );
    let script = session_script(&box_name, "skein-agent", &agent);
    let at = super::boxshims::start_and_end(name, script, "broker.done").join("tmp/broker");
    let read = |f: &str| fs::read_to_string(at.join(f)).unwrap_or_default();
    let log = fs::read_to_string(at.parent().unwrap().join("broker.log")).unwrap_or_default();

    assert_eq!(
        read("proxy").trim(),
        "yes",
        "the box's HTTPS_PROXY is not the broker: {log}"
    );
    assert!(
        !read("no_proxy").contains("github.com"),
        "GitHub is still direct for a brokered box: {}",
        read("no_proxy")
    );
    assert!(
        read("cainfo").ends_with("ghbroker-bundle.pem"),
        "the box was not given the broker's CA bundle: {:?}",
        read("cainfo")
    );
    // And the start said which route it took, where skein reads it before placing a placeholder
    // (SKEIN-2024): without the word, the box's next refresh would place its tokens.
    let route = fs::read_to_string(PathBuf::from(box_state(&box_name)).join("ghbroker.route"))
        .unwrap_or_default();
    assert_eq!(route.trim(), "broker", "the start left no route: {log}");
    assert!(skein::ghbroker::places_placeholders(&home, name));
    let held = read("token");
    assert!(
        skein::ghbroker::book::is_placeholder(held.trim()) && !held.contains(REAL),
        "the box holds {held:?}, not a placeholder"
    );
    assert_eq!(
        read("api.rc").trim(),
        "0",
        "gh api failed from inside the box: {} {}",
        read("api.out"),
        read("api.err")
    );
    assert!(read("api.out").contains("\"full_name\":\"o/r\""));
    assert_eq!(
        read("gateway"),
        "",
        "a brokered box was told where the ssh-agent gateway is"
    );
    let insteadof = read("insteadof");
    assert!(
        insteadof.contains("git@github.com:") && insteadof.contains("ssh://git@github.com/"),
        "a GitHub ssh address is not rewritten onto HTTPS in the box: {insteadof:?}"
    );
    let saw = seen.lock().unwrap().join("\n");
    assert!(
        !saw.contains(held.trim()),
        "the placeholder reached GitHub: {saw}"
    );
    drop(rt);
}

/// What the direct box's agent runs, once. Leaves its findings in `/tmp/direct` in the box: whether
/// a name is there, never what a credential's holds.
const DIRECT_PROBE: &str = r#"
set -u
w=/tmp/direct; rm -rf "$w"; mkdir -p "$w"
printf '%s' "${HTTPS_PROXY-}" > "$w/proxy"
printf '%s' "${NO_PROXY-}" > "$w/no_proxy"
printf '%s' "${GIT_SSL_CAINFO-}" > "$w/cainfo"
for n in GH_TOKEN SSH_AUTH_SOCK SKEIN_GH_BROKER_AT SKEIN_GH_BROKER_DIR; do
  [ -z "${!n+x}" ] || echo "$n"
done > "$w/held"
printf '%s' "${SKEIN_GIT_TOKENS-}" > "$w/tokens"
"#;

/// **A box whose switch is off, or whose switch is on with no broker running, is started direct,
/// says so, and holds nothing of the sandbox's** (SKEIN-2024, SKEIN-1518). The other three of the
/// four starts there are; the fourth, switch on and broker running, is the test above. What an
/// agent-only restart leaves each of them holding is
/// `fleet::boxgithub`'s `a_box_holds_a_placeholder_only_on_a_route_through_the_broker`.
///
/// Each start comes after one that left `broker` in the box's route, with the broker's CA in place,
/// and with a `GH_TOKEN` and an agent's socket named in the environment it starts from.
///
/// What would make it fail: the switch not read, or a listen file whose server is gone taken for a
/// broker (`proxy`); GitHub's hosts not in `NO_PROXY`; the last start's word left standing
/// (`ghbroker.route`), which would have placeholders placed on a direct route; `GH_TOKEN`,
/// `SSH_AUTH_SOCK` or skein's own two names reaching the box (`held`).
#[test]
fn a_box_not_sent_through_the_broker_goes_direct_and_says_so() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux or git, so a box going to \
             GitHub direct was NOT checked",
        );
    }
    let root = scratch_named("ghdirect");
    let sandbox_home = sandbox_home_with_agent(&root);
    let mut pins = env_pins();
    pins.set("HOME", &sandbox_home)
        .set("SKEIN_HOME", root.join("skein"))
        .set("SKEIN_FLEET_ROOT", root.join("boxes"))
        .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
        .set("HTTPS_PROXY", "http://sandbox.invalid:3128")
        .set("GH_TOKEN", "skein-test-the-fleets-token")
        .set("SSH_AUTH_SOCK", root.join("agent.sock"));
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh");
    let home = skein::config::skein_home();
    skein::ghbroker::ca::Ca::in_dir(&skein::ghbroker::book::dir(&home)).unwrap();
    fs::write(root.join("probe.sh"), DIRECT_PROBE).unwrap();
    let agent = format!(
        "bash {} > /tmp/direct.log 2>&1; : > /tmp/direct.done; exec sleep 300",
        skein::util::sh_quote(root.join("probe.sh").to_string_lossy().as_ref())
    );
    for (n, (switch, running)) in [(true, false), (false, true), (false, false)]
        .into_iter()
        .enumerate()
    {
        let name = format!("direct{n}-main");
        let what = format!("switch {switch}, broker running {running}");
        let box_name = skein::util::Name::new(&name).unwrap();
        skein::ghbroker::set_for(&home, &box_name, switch).unwrap();
        // A server that is gone leaves its listen file, naming a pid no process can have.
        let pid = if running {
            std::process::id()
        } else {
            2147483647
        };
        fs::write(skein::ghbroker::listen_path(&home), format!("4321 {pid}\n")).unwrap();
        fs::create_dir_all(box_root(&box_name)).unwrap();
        let state = PathBuf::from(box_state(&box_name));
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join("ghbroker.route"), "broker\n").unwrap();

        let script = session_script(&box_name, "skein-agent", &agent);
        let at = super::boxshims::start_and_end(&name, script, "direct.done").join("tmp/direct");
        let read = |f: &str| fs::read_to_string(at.join(f)).unwrap_or_default();

        assert_eq!(
            fs::read_to_string(state.join("ghbroker.route")).unwrap_or_default(),
            "direct\n",
            "{what}: the route the start left"
        );
        assert!(!skein::ghbroker::places_placeholders(&home, &name));
        assert_eq!(read("proxy"), "http://sandbox.invalid:3128", "{what}");
        assert!(
            read("no_proxy").split(',').any(|h| h == "github.com"),
            "{what}: GitHub goes through the sandbox's proxy: {}",
            read("no_proxy")
        );
        assert_eq!(read("cainfo"), "", "{what}: told to trust the broker");
        assert_eq!(read("held"), "", "{what}: names the box must not hold");
        assert_eq!(
            read("tokens"),
            state.join("git-tokens").to_string_lossy(),
            "{what}"
        );
    }
}

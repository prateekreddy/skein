//! A started box with the GitHub broker answering (SKEIN-2002): what the launcher gives it, and a
//! `gh api` from inside it that succeeds through the broker holding only a placeholder.

use super::*;

#[path = "../common/tls_github.rs"]
mod tls_github;

/// The made-up token the fake GitHub accepts for `o/r`.
const REAL: &str = "skein-test-token-for-o-r-1111";

/// A made-up stand-in for the sandbox's `github` secret, which reaches skein as `GH_TOKEN`.
const SANDBOX_SECRET: &str = "skein-test-sandbox-github-secret-2222";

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
# Every process environment this box can read, for the sandbox's secret: by the file that holds it
# ($1), so the value is in no argv and no environment of this probe's own.
: > "$w/holders"
for e in /proc/[0-9]*/environ; do
  grep -qaF -f "$1" "$e" 2>/dev/null && echo "${e%/environ} $(cat "${e%/environ}/comm" 2>/dev/null)" >> "$w/holders"
done
"#;

/// **A box started while the broker answers holds a placeholder, goes through the broker, and
/// `gh api` from inside it reaches GitHub with the real token the broker swaps in.**
///
/// One box, started through `fleet::session_script` and the installed launcher under real bwrap,
/// with the broker running in this process for the fixture's home and a made-up GitHub behind it.
///
/// What would make it fail:
///   * `BoxSpec::gh_broker` not naming the broker, or the launcher not reading the box's key —
///     `proxy` reads `no`, and `gh` goes direct with a placeholder GitHub refuses;
///   * the launcher leaving the GitHub hosts in `NO_PROXY` — `no_proxy`, and `gh` skips the broker;
///   * the CA bundle not given — `gh` refuses the broker's certificate;
///   * the box's file holding the token rather than a placeholder — `token`;
///   * the sandbox's `GH_TOKEN` handed to the launcher of a brokered box (`BROKERED_REMOVES` not
///     applied): the launcher unsets it, but its starting environment, which every process in the
///     box can read at `/proc/<pid>/environ`, still holds it — `holders`; and the same for the
///     ssh-agent gateway's address — `gateway`. A GitHub ssh address goes over HTTPS through the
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
        .set("GH_TOKEN", SANDBOX_SECRET)
        .set("SSH_AUTH_SOCK_GATEWAY", "skein-test-gateway.invalid:3129");
    save_config(&Config {
        fleet_sandbox: FLEET.into(),
        ..Config::default()
    })
    .expect("configure the fleet this test is standing in");
    install_launcher(FLEET).expect("install box-session.sh and the shims beside it");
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
        },
        None,
    ))
    .expect("the broker starts");

    let box_name = skein::util::Name::new(name).unwrap();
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
    fs::write(root.join("sandbox-secret"), SANDBOX_SECRET).unwrap();
    let agent = format!(
        "bash {} {} > /tmp/broker.log 2>&1; : > /tmp/broker.done; exec sleep 300",
        skein::util::sh_quote(root.join("probe.sh").to_string_lossy().as_ref()),
        skein::util::sh_quote(root.join("sandbox-secret").to_string_lossy().as_ref())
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
    assert_eq!(
        read("holders"),
        "",
        "processes the box can read started with the sandbox's GH_TOKEN: {}",
        read("holders")
    );
    let saw = seen.lock().unwrap().join("\n");
    assert!(
        !saw.contains(held.trim()),
        "the placeholder reached GitHub: {saw}"
    );
    drop(rt);
}

//! The `git` and `sudo` a box runs, as a real box start writes and binds them: a push and a `sudo`
//! from inside a started box, and what each files in the box's outbox or refuses.

use super::*;

/// What the box's agent runs, once, inside its namespace. Every case leaves `<case>.err`,
/// `<case>.rc` and, for a push, `<case>.landed` in `$w`, the box's `/tmp/shims`, which is
/// `<box root>/tmp/shims` outside; the test reads them there after the box has ended.
///
/// `@FLEET@` is the fixture fleet root, exported again here so that nothing a shim runs can file
/// into another fleet's outbox if the box were ever started without it.
const PROBE: &str = r#"
set -u
export SKEIN_FLEET_ROOT=@FLEET@
w=/tmp/shims; rm -rf "$w"; mkdir -p "$w"
outbox="$SKEIN_FLEET_ROOT/.skein/outbox/$SKEIN_BOX"
# No configuration of the machine's or the box's own, no prompt and no ssh: every push below goes
# into a bare repository on this disk through `pushurl`, while the fetch URL is what the shim reads.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null GIT_TERMINAL_PROMPT=0 \
  GIT_ASKPASS=/bin/false GIT_SSH_COMMAND=false GIT_AUTHOR_NAME=shims \
  GIT_AUTHOR_EMAIL=shims@example.invalid GIT_COMMITTER_NAME=shims \
  GIT_COMMITTER_EMAIL=shims@example.invalid
# The real git, where the launcher bound it behind the shim and baked its path into it.
real="$(sed -n "s/^skein_git=//p" "$(command -v git)" | tr -d "'")"

# Whether the `git` and `sudo` on this box's PATH are the shims the launcher wrote.
grep -c '^skein_box=' "$(command -v git)" > "$w/git.shim" 2>&1
grep -c '^skein_box=' "$(command -v sudo)" > "$w/sudo.shim" 2>&1
printf '%s' "${NO_PROXY-}" > "$w/no_proxy"

# Anything that is not a push is git: the same output and the same exit code.
git --version > "$w/version.shim" 2>&1
"$real" --version > "$w/version.real" 2>&1
(cd "$w" && git rev-parse --is-inside-work-tree; echo "rc $?") > "$w/revparse.shim" 2>&1
(cd "$w" && "$real" rev-parse --is-inside-work-tree; echo "rc $?") > "$w/revparse.real" 2>&1

push_case() {
  c="$1"; url="$2"; shift 2
  d="$w/$c"; mkdir -p "$d"
  "$real" init -q --bare "$d/remote.git"
  "$real" init -q "$d/work"
  echo one > "$d/work/a.txt"
  "$real" -C "$d/work" add a.txt
  "$real" -C "$d/work" commit -qm "something to push"
  "$real" -C "$d/work" remote add origin "$url"
  "$real" -C "$d/work" remote set-url --push origin "$d/remote.git"
  (cd "$d/work" && "$@" push origin HEAD) > /dev/null 2> "$w/$c.err"
  echo $? > "$w/$c.rc"
  head="$("$real" -C "$d/work" rev-parse HEAD)"
  if "$real" --git-dir "$d/remote.git" for-each-ref --format='%(objectname)' refs/heads/ \
      | grep -qx "$head"; then echo yes; else echo no; fi > "$w/$c.landed"
}

push_case foreign git@github.com:someone-else/private.git git
push_case own https://github.com/acme/thing.git git
push_case gitlab git@gitlab.com:a/b.git git
push_case unscoped git@github.com:someone-else/unscoped.git env -u SKEIN_GIT_TOKENS git
# A shim in front of this box's shim, as a box started from a box has: the bytes the launcher wrote,
# with the git they run pointed at the shim on this PATH.
mkdir -p "$w/outer"
sed "s|^skein_git=.*|skein_git=$(command -v git)|" "$(command -v git)" > "$w/outer/git"
chmod 755 "$w/outer/git"
push_case nested git@github.com:someone-else/nested.git "$w/outer/git"
# An outbox the box cannot write, which is what a box whose outbox bind is missing meets.
chmod 555 "$outbox"
push_case unfiled git@github.com:someone-else/unfiled.git git
chmod 755 "$outbox"

# A GitHub call that cannot connect: blocked (nothing listens), then answered (a listener that
# says 401, which is GitHub answering and not a wall).
(cd "$w" && SKEIN_GITHUB_REACH_URL=http://127.0.0.1:1/ git ls-remote https://127.0.0.1:1/nope.git) \
  > /dev/null 2> "$w/blocked.err"
echo $? > "$w/blocked.rc"
python3 -c '
import socket, sys
s = socket.socket(); s.bind(("127.0.0.1", 0)); s.listen(4)
print(s.getsockname()[1], flush=True)
for _ in range(4):
    c, _ = s.accept(); c.recv(1024)
    c.sendall(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    c.close(); open(sys.argv[1], "a").write("answered\n")
' "$w/answers" > "$w/port" 2>/dev/null &
srv=$!
for _ in $(seq 100); do [ -s "$w/port" ] && break; sleep 0.1; done
(cd "$w" && SKEIN_GITHUB_REACH_URL="http://127.0.0.1:$(cat "$w/port")/" \
  git ls-remote https://127.0.0.1:1/nope.git) > /dev/null 2> "$w/answered.err"
kill "$srv" 2>/dev/null

# sudo: an install is filed, anything else is explained, and an install that cannot be filed says
# so, including when the jq the launcher finds will not run.
sudo apt-get install -y libnss3 2> "$w/sudo-install.err"; echo $? > "$w/sudo-install.rc"
sudo systemctl restart nginx 2> "$w/sudo-other.err"; echo $? > "$w/sudo-other.rc"
chmod 555 "$outbox"
sudo apt-get install -y ripgrep 2> "$w/sudo-unfiled.err"; echo $? > "$w/sudo-unfiled.rc"
chmod 755 "$outbox"
printf '#!/bin/sh\nexit 0\n' > "$w/jq-without-an-execute-bit"
printf "jq() { '%s' \"\$@\"; }\n" "$w/jq-without-an-execute-bit" > "$w/bash-env"
BASH_ENV="$w/bash-env" sudo apt-get install -y zlib1g 2> "$w/sudo-jq.err"; echo $? > "$w/sudo-jq.rc"
"#;

/// Start box `name` with `agent` as its agent, wait for `/tmp/<done>` in it, and end the box.
/// Returns the box's root, where what the agent wrote is read.
fn start_and_end(name: &str, script: String, done: &str) -> PathBuf {
    let box_name = skein::util::Name::new(name).unwrap();
    let launched = own_sandbox(FLEET)
        .exec(&script, Duration::from_secs(60))
        .unwrap_or_else(|e| panic!("start {name}: {e}"));
    let anchor = anchor_from_launch(&launched).expect("the launcher reports its anchor pid");
    let root = PathBuf::from(box_root(&box_name));
    let marker = root.join("tmp").join(done);
    let deadline = Instant::now() + Duration::from_secs(120);
    while !marker.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let limits =
        fs::read_to_string(format!("{}/limits.state", box_state(&box_name))).unwrap_or_default();
    // Ended before asserting, so a failure leaves no box running.
    let _ = Command::new("tmux")
        .args(["-S", &box_sock(&box_name), "kill-server"])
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
        marker.exists(),
        "{name}'s agent never finished, so nothing below would be about a box"
    );
    root
}

/// The envelopes in box `name`'s outbox, each with its kind and body.
fn filed(name: &str) -> Vec<serde_json::Value> {
    let dir = PathBuf::from(skein::fleet::fleet_root()).join(format!(".skein/outbox/{name}"));
    let mut out: Vec<serde_json::Value> = fs::read_dir(&dir)
        .map(|d| {
            d.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .filter_map(|e| serde_json::from_str(&fs::read_to_string(e.path()).ok()?).ok())
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|e| e["id"].as_str().unwrap_or_default().to_string());
    out
}

/// **The `git` and `sudo` a started box runs are the shims its launcher wrote, and what a push or a
/// `sudo` inside it files, says and still does is read from the box** (SKEIN-1529).
///
/// One box, started through `fleet::session_script` and the installed launcher, under real bwrap,
/// with a write token placed for `acme/thing` and none for anything else. Its agent pushes and runs
/// `sudo` from inside the namespace ([`PROBE`]); every push goes into a bare repository on this
/// disk, so "it still ran git" is read as the commit arriving there. The asks land in the box's own
/// outbox, which the test reads afterwards. Exactly three envelopes are expected, one for each
/// case that should file: a write for `someone-else/private`, a write for `someone-else/nested`,
/// and a package for `libnss3`.
///
/// What would make it fail, case by case:
///   * the git shim not bound over git, or `sudo`'s over sudo — the `.shim` reads, then everything;
///   * the shim doing anything but exec for a verb that is not a push — `version`, `revparse`;
///   * the `--request-write` filing gone, or the push refused instead of run — `foreign`;
///   * a token for the repository not silencing the shim — `own`;
///   * a host other than github.com read as one, or `SKEIN_GIT_TOKENS` unset not passing through
///     — `gitlab`, `unscoped`;
///   * the `SKEIN_GIT_ASKED` guard removed — `nested` files twice and says so twice;
///   * the could-not-file branch pointing at a request that was never written — `unfiled`;
///   * `skein_reach_hint` printing always, never, or without the sandbox's name — `blocked`,
///     `answered`;
///   * the GitHub hosts no longer put in `NO_PROXY` — `no_proxy`;
///   * the sudo shim not reaching `--request-package`, explaining an install as if it were not
///     one, sending an unfiled install round the loop, or hiding why jq would not run — the four
///     `sudo-*` cases.
#[test]
fn a_push_or_a_sudo_inside_a_started_box_files_or_refuses_through_its_own_shims() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux or git, so it cannot host a \
             box with git in it",
        );
    }
    for tool in ["jq", "sudo", "curl", "python3"] {
        if !have(tool) {
            return skip(&format!(
                "this machine has no `{tool}`, which the shims or this test's probe run, so what \
                 a box's git and sudo file was NOT checked"
            ));
        }
    }
    let name = "shims-main";
    let root = scratch_named("boxshims");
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
    install_launcher(FLEET).expect("install box-session.sh and the shims beside it");
    let box_name = skein::util::Name::new(name).unwrap();
    fs::create_dir_all(box_root(&box_name)).unwrap();
    let tokens = PathBuf::from(box_state(&box_name)).join("git-tokens");
    fs::create_dir_all(&tokens).unwrap();
    fs::write(tokens.join("acme%2Fthing"), "skein-test-write-thing").unwrap();

    let probe = PROBE.replace(
        "@FLEET@",
        &skein::util::sh_quote(root.join("boxes").to_string_lossy().as_ref()),
    );
    fs::write(root.join("probe.sh"), probe).unwrap();
    let agent = format!(
        "bash {} > /tmp/probe.log 2>&1; : > /tmp/shims.done; exec sleep 300",
        skein::util::sh_quote(root.join("probe.sh").to_string_lossy().as_ref())
    );
    let script = session_script(&box_name, "skein-agent", &agent);
    let at = start_and_end(name, script, "shims.done").join("tmp/shims");
    let read = |f: &str| fs::read_to_string(at.join(f)).unwrap_or_default();
    let log = fs::read_to_string(at.parent().unwrap().join("probe.log")).unwrap_or_default();
    let envelopes = filed(name);

    assert_eq!(
        read("git.shim").trim(),
        "1",
        "the git on the box's PATH is not the shim its launcher wrote: {log}"
    );
    assert_eq!(
        read("sudo.shim").trim(),
        "1",
        "the sudo on the box's PATH is not the shim its launcher wrote: {log}"
    );

    // Not a push: git, unchanged.
    assert!(
        read("version.real").starts_with("git version"),
        "the real git behind the shim did not run: {log}"
    );
    for what in ["version", "revparse"] {
        assert_eq!(
            read(&format!("{what}.shim")),
            read(&format!("{what}.real")),
            "the shim changed what `git {what}` prints or how it exits"
        );
    }

    // A push for a repository this box holds no token for: one ask, told where it went, and run.
    let said = read("foreign.err");
    assert_eq!(
        read("foreign.landed").trim(),
        "yes",
        "the shim swallowed the push: {said}"
    );
    assert!(
        said.contains("pending approval") && said.contains("will not change it"),
        "the agent was not told where the ask went, or that retrying is pointless: {said}"
    );
    assert!(
        said.contains("this box's GitHub helper hands its token only to this box's own repository"),
        "the refusal must describe where the helper hands the token: {said}"
    );

    // Its own repository, another host, and a box with no token directory: silence, and the push.
    for case in ["own", "gitlab", "unscoped"] {
        let said = read(&format!("{case}.err"));
        assert!(!said.contains("skein:"), "{case}: the shim spoke: {said}");
        assert_eq!(
            read(&format!("{case}.landed")).trim(),
            "yes",
            "{case}: the push never ran: {said}"
        );
    }

    // A shim in front of a shim: one ask, said once, and the push.
    let said = read("nested.err");
    assert_eq!(
        said.matches("nothing here grants you").count(),
        1,
        "one push through two shims was refused other than once: {said}"
    );
    assert_eq!(read("nested.landed").trim(), "yes", "{said}");

    // An outbox the box cannot write: no request claimed, and the tool that still reaches the owner.
    let said = read("unfiled.err");
    assert!(
        said.contains("could not file the request from here")
            && said.contains(
                "ask the owner for write access to someone-else/unfiled with skein_ask_person"
            ),
        "a push whose ask could not be filed must say so and name the tool to ask with: {said}"
    );
    assert!(
        !said.contains("Approve the request above"),
        "the could-not-file line points at a request that does not exist: {said}"
    );
    assert_eq!(read("unfiled.landed").trim(), "yes", "{said}");

    // Blocked: the policy hint, with this box's sandbox in it. Answered: no hint.
    let blocked = read("blocked.err");
    assert_ne!(read("blocked.rc").trim(), "0", "{blocked}");
    assert!(
        blocked.contains("GitHub is blocked by the sandbox's network policy")
            && blocked.contains(&format!(
                "sbx policy allow network --sandbox {FLEET} github.com,api.github.com"
            ))
            && blocked.contains("ask the owner with skein_ask_person"),
        "a blocked box must get the policy command with its sandbox's name: {blocked}"
    );
    assert!(
        !read("answers").is_empty(),
        "the 401 listener was never reached, so `answered` says nothing: {log}"
    );
    let answered = read("answered.err");
    assert!(
        !answered.contains("blocked by the sandbox's network policy"),
        "a 401 is GitHub answering, and was called a block: {answered}"
    );

    let no_proxy = read("no_proxy");
    for host in [
        "github.com",
        "api.github.com",
        "raw.githubusercontent.com",
        "gist.github.com",
        "copilot.github.com",
    ] {
        assert!(
            no_proxy.split(',').any(|h| h == host),
            "the box does not reach {host} direct: NO_PROXY is {no_proxy}"
        );
    }

    // sudo.
    let said = read("sudo-install.err");
    assert_eq!(
        read("sudo-install.rc").trim(),
        "1",
        "nothing was installed: {said}"
    );
    assert!(
        said.contains("pending approval"),
        "the install was not filed: {said}"
    );
    let said = read("sudo-other.err");
    assert!(
        said.contains("does not work inside a box"),
        "a sudo that is not an install lost its explanation: {said}"
    );
    let said = read("sudo-unfiled.err");
    assert_eq!(read("sudo-unfiled.rc").trim(), "1", "{said}");
    assert!(
        said.contains("could NOT file")
            && said.contains("will not file one either")
            && said.contains("ask the owner for the package with skein_ask_person"),
        "an install that could not be filed must say so and name the tool to ask with: {said}"
    );
    assert!(
        !said.contains("Ask for it by running the install you wanted")
            && !said.contains("whoever runs this fleet"),
        "an install that could not be filed sends the agent round the loop, or to nobody: {said}"
    );
    let said = read("sudo-jq.err");
    assert!(
        said.contains("could NOT file")
            && said.contains("jq is found here")
            && said.contains("but will not run")
            && said.contains("Permission denied"),
        "the shim says it could not file and not why: {said}"
    );

    // What was filed, all of it: one envelope for each case that should file, and nothing else.
    let mut got: Vec<String> = envelopes
        .iter()
        .map(|e| match e["kind"].as_str() {
            Some("write") => format!("write {}", e["body"]["repo"].as_str().unwrap_or("?")),
            Some("package") => format!("package {}", e["body"]["packages"]),
            other => format!("{other:?} {e}"),
        })
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            "package [\"libnss3\"]",
            "write someone-else/nested",
            "write someone-else/private",
        ],
        "what the box filed in its own outbox: {envelopes:?}"
    );
}

/// **A box started with no sandbox name says so, rather than print half a command** (SKEIN-1529).
///
/// `fleet::session_script` hands the launcher `SKEIN_FLEET_NAME`; started with it empty, the shim
/// the launcher writes has no name to put in the network-policy command, and an empty
/// `--sandbox ` reads as a finished command that fails on the host. A second box, because the
/// name is baked in at the start.
///
/// What would make it fail: the shim substituting an empty name, or keeping a placeholder.
#[test]
fn a_box_started_with_no_sandbox_name_says_so_instead_of_writing_half_a_command() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("git") || !have("curl") {
        return skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, git or curl, so it cannot \
             host a box whose git probes GitHub",
        );
    }
    let name = "shimsnoname-main";
    let root = scratch_named("boxshims-noname");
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
    install_launcher(FLEET).expect("install box-session.sh and the shims beside it");
    let box_name = skein::util::Name::new(name).unwrap();
    fs::create_dir_all(box_root(&box_name)).unwrap();

    let agent =
        "cd /tmp && SKEIN_GITHUB_REACH_URL=http://127.0.0.1:1/ GIT_CONFIG_GLOBAL=/dev/null \
                 git ls-remote https://127.0.0.1:1/nope.git > /dev/null 2> /tmp/noname.err; \
                 : > /tmp/noname.done; exec sleep 300";
    let script = with_launch_env(
        &session_script(&box_name, "skein-agent", agent),
        "SKEIN_FLEET_NAME",
        "''",
    );
    let said =
        fs::read_to_string(start_and_end(name, script, "noname.done").join("tmp/noname.err"))
            .unwrap_or_default();
    assert!(
        said.contains("never told its sandbox's name")
            && said.contains("ask the owner with skein_ask_person"),
        "a box with no sandbox name must say that plainly, and name the tool to ask with: {said}"
    );
    assert!(
        !said.contains("--sandbox  ")
            && !said.contains("--sandbox <fleet>")
            && !said.contains(&format!("--sandbox {FLEET}")),
        "a half-written or wrongly filled command reached the person: {said}"
    );
}

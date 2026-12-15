//! The forwarded ssh-agent is out of reach of every box.

use super::*;

/// The launcher's GitHub block, lifted out of `box-session.sh`: the group from its opening
/// `{ # the GitHub block` to its closing `} # the GitHub block`, which every box runs. After the
/// `launcher_dir` the top of the launcher sets, where the block reads the shims' bodies from.
fn github_block() -> String {
    let src = fs::read_to_string(script("box-session.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let from = lines
        .iter()
        .position(|l| *l == "{ # the GitHub block")
        .expect("the launcher's GitHub block moved");
    let to = lines
        .iter()
        .position(|l| *l == "} # the GitHub block")
        .expect("the GitHub block has no end");
    assert!(from < to, "the GitHub block closes before it opens");
    format!(
        "launcher_dir={}\n{}",
        skein::util::sh_quote(script("").to_string_lossy().trim_end_matches('/')),
        lines[from..=to].join("\n")
    )
}

/// **No box can reach the forwarded ssh-agent** (plan 2.4, SKEIN-1601, SKEIN-1643).
///
/// The agent forwarded into the sandbox signs for every repository the host's key reaches, so a
/// box that could connect to it would undo the per-repository tokens. The launcher binds a
/// regular file over the socket and unsets `SSH_AUTH_SOCK` for every box: there was a `fleet` scope
/// that skipped this, and the owner removed it on 2026-12-10. This runs the launcher's whole GitHub
/// block against a listening socket, then bwrap with the binds it made, and asks the kernel to
/// `connect()` from inside — a read-only bind would not refuse that, so a `stat` is not the
/// question. It runs with `SKEIN_GIT_SCOPE=fleet` set, which an older host still passes, so the
/// opt-out coming back is caught too.
///
/// **The control is the same box before the cover is applied**: the same shell, environment and
/// bwrap with the block left out, whose connect succeeds — which is what makes the covered box's
/// refusal a property of the cover rather than of a probe that could not have connected to
/// anything. (It used to be a `fleet` box, which no longer exists.)
///
/// **What would make this fail**: dropping the `--ro-bind-fd` of `no-ssh-agent` over
/// `$SSH_AUTH_SOCK` (the box then connects), the `unset SSH_AUTH_SOCK` (its environment still
/// names the socket), or the block becoming conditional on `SKEIN_GIT_SCOPE` again.
#[test]
fn no_box_can_reach_the_forwarded_ssh_agent() {
    if !bwrap_works() || !have_python() {
        return skip(
            "bwrap cannot create a user namespace here, or python3 is missing, so the ssh-agent \
             cover was NOT exercised",
        );
    }
    // A short path: a unix socket's cannot exceed 108 bytes.
    let dir = Scratch::temp("skein-ssh");
    let sock = dir.join("agent.sock");
    let _agent = std::os::unix::net::UnixListener::bind(&sock).expect("listen on the agent socket");
    let probe = "import os,socket,sys\n\
                 print('env', os.environ.get('SSH_AUTH_SOCK', 'unset'))\n\
                 s=socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)\n\
                 try:\n\
                 \x20   s.connect(sys.argv[1]); print('connected')\n\
                 except OSError as e:\n\
                 \x20   print('refused', e.__class__.__name__)\n";
    for stage in ["before", "covered"] {
        let root = dir.join(format!("{stage}-main"));
        for d in ["home", "bin", "state", "fleet/.skein"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let q = |p: &Path| skein::util::sh_quote(p.to_string_lossy().as_ref());
        let runner = format!(
            "set -uo pipefail\n\
             binds=()\n\
             box=web-main\n\
             root={root}\n\
             state={state}\n\
             home={home}\n\
             {helpers}\n\
             pin_dir home_at \"$home\"\n\
             pin_dir bin_at \"$root/bin\"\n\
             export SKEIN_FLEET_ROOT={fleet} SKEIN_GIT_SCOPE=fleet SSH_AUTH_SOCK={sock}\n\
             unset SKEIN_BOX_REPO\n\
             {block}\n\
             exec bwrap --dev-bind / / ${{binds[@]+\"${{binds[@]}}\"}} -- python3 -c {probe} {sock}\n",
            root = q(&root),
            state = q(&root.join("state")),
            home = q(&root.join("home")),
            fleet = q(&root.join("fleet")),
            sock = q(&sock),
            helpers = launcher_helpers(),
            block = match stage {
                "before" => String::new(),
                _ => github_block(),
            },
            probe = skein::util::sh_quote(probe),
        );
        let out = box_runner("bash")
            .arg("-c")
            .arg(&runner)
            .env("HOME", root.join("home"))
            .output()
            .expect("bash");
        assert!(
            out.status.success(),
            "the {stage} box could not be built: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let sock_shown = sock.to_string_lossy();
        match stage {
            "before" => assert_eq!(
                said,
                format!("env {sock_shown}\nconnected"),
                "the box could not reach the agent before the cover, so the covered box's refusal \
                 proves nothing"
            ),
            _ => assert_eq!(
                said, "env unset\nrefused ConnectionRefusedError",
                "a box can reach the forwarded ssh-agent, which signs for every repository the \
                 host's key reaches"
            ),
        }
    }
}

fn have_python() -> bool {
    Command::new("python3")
        .arg("-c")
        .arg("")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

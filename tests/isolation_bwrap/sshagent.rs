//! The forwarded ssh-agent is out of reach of a scoped box, and only of a scoped box.

use super::*;

/// The launcher's GitHub block, lifted out of `box-session.sh`: from the `if` that decides a box
/// is scoped to the first `fi` at column 0 outside a here-document, which is the block's own. The
/// shims it writes are here-documents with `fi`s of their own at column 0.
fn github_block() -> String {
    let src = fs::read_to_string(script("box-session.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let from = lines
        .iter()
        .position(|l| *l == r#"if [ "${SKEIN_GIT_SCOPE-repo}" != "fleet" ]; then"#)
        .expect("the launcher's GitHub block moved");
    let mut heredoc: Option<String> = None;
    let mut to = None;
    for (i, line) in lines.iter().enumerate().skip(from + 1) {
        match &heredoc {
            Some(end) if line.trim() == end => heredoc = None,
            Some(_) => {}
            None if *line == "fi" => {
                to = Some(i);
                break;
            }
            None => {
                if let Some((_, rest)) = line.split_once("<<'") {
                    heredoc = rest.split('\'').next().map(str::to_string);
                }
            }
        }
    }
    lines[from..=to.expect("the GitHub block has no end")].join("\n")
}

/// **A scoped box cannot reach the forwarded ssh-agent; a `fleet`-scoped one still can** (plan
/// 2.4, SKEIN-1601).
///
/// The agent forwarded into the sandbox signs for every repository the host's key reaches, so a
/// box that could connect to it would undo the per-repository tokens. The launcher binds a
/// regular file over the socket and unsets `SSH_AUTH_SOCK` for a scoped box. This runs the
/// launcher's whole GitHub block against a listening socket, then bwrap with the binds it made,
/// and asks the kernel to `connect()` from inside — a read-only bind would not refuse that, so a
/// `stat` is not the question.
///
/// **The `fleet` box is the control**: it skips the block, so its connect succeeds, which is what
/// makes the scoped box's refusal a property of the cover rather than of a probe that could not
/// have connected to anything.
///
/// **What would make this fail**: dropping the `--ro-bind-fd` of `no-ssh-agent` over
/// `$SSH_AUTH_SOCK` (the scoped box then connects), or the `unset SSH_AUTH_SOCK` (its
/// environment still names the socket).
#[test]
fn a_scoped_box_cannot_reach_the_forwarded_ssh_agent() {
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
    for scope in ["repo", "fleet"] {
        let root = dir.join(format!("{scope}-main"));
        for d in ["home", "bin", "state", "fleet/.skein"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let q = |p: &Path| skein::util::sh_quote(p.to_string_lossy().as_ref());
        let runner = format!(
            "set -uo pipefail\n\
             binds=()\n\
             box={scope}-main\n\
             root={root}\n\
             state={state}\n\
             home={home}\n\
             {helpers}\n\
             pin_dir home_at \"$home\"\n\
             pin_dir bin_at \"$root/bin\"\n\
             export SKEIN_FLEET_ROOT={fleet} SKEIN_GIT_SCOPE={scope} SSH_AUTH_SOCK={sock}\n\
             unset SKEIN_BOX_REPO\n\
             {block}\n\
             exec bwrap --dev-bind / / ${{binds[@]+\"${{binds[@]}}\"}} -- python3 -c {probe} {sock}\n",
            root = q(&root),
            state = q(&root.join("state")),
            home = q(&root.join("home")),
            fleet = q(&root.join("fleet")),
            sock = q(&sock),
            helpers = launcher_helpers(),
            block = github_block(),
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
            "the {scope} box could not be built: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let sock_shown = sock.to_string_lossy();
        match scope {
            "repo" => assert_eq!(
                said, "env unset\nrefused ConnectionRefusedError",
                "a scoped box can reach the forwarded ssh-agent, which signs for every repository \
                 the host's key reaches"
            ),
            _ => assert_eq!(
                said,
                format!("env {sock_shown}\nconnected"),
                "the fleet box could not reach the agent, so the scoped box's refusal proves nothing"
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

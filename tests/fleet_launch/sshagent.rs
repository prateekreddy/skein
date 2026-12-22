//! The forwarded ssh-agent is out of reach of a started box (plan 2.4, SKEIN-1601, SKEIN-1643).

use super::*;
use realbox::{said_for, RealFleet};

/// **No box can reach the forwarded ssh-agent.**
///
/// The agent forwarded into the sandbox signs for every repository the host's key reaches, so a
/// box that could connect to it would undo the per-repository tokens. `skein box-start` binds a
/// regular file over the socket and removes `SSH_AUTH_SOCK` for every box. `SSH_AUTH_SOCK` is one of the
/// names a crossing carries into the launcher (`place::INHERITED_ENV`); here the launch script
/// exports it, at a socket this test listens on, and the box asks the kernel to `connect()` to it
/// by path, because a read-only bind would not refuse that and a `stat` is not the question.
///
/// **The control is a second socket beside it** that the box is not told about: the box connects
/// to that one, so the agent's refusal is the cover over its path and not a directory the box
/// cannot see (that would be `FileNotFoundError`, and is asserted against too).
///
/// **What would make this fail**: dropping the `--ro-bind-fd` of `no-ssh-agent` over
/// `$SSH_AUTH_SOCK` (the box connects), or `SSH_AUTH_SOCK` from `place::BOX_START_REMOVES` (its environment
/// still names the socket).
#[test]
fn no_box_can_reach_the_forwarded_ssh_agent() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") || !have("python3") {
        skip(
            "this machine cannot make a bwrap namespace, or lacks tmux or python3, so the ssh-agent \
             cover was NOT exercised in a started box",
        );
        return;
    }
    let f = RealFleet::realbox("sshagent");
    // Beside the box roots rather than under `/tmp`, which a box replaces with its own; and short,
    // because a unix socket's path cannot exceed 108 bytes.
    let agent = f.root.join("agent.sock");
    let other = f.root.join("other.sock");
    let _agent = std::os::unix::net::UnixListener::bind(&agent).expect("listen as the agent");
    let _other = std::os::unix::net::UnixListener::bind(&other).expect("listen as the control");
    let probe = format!(
        "python3 - {agent} {other} <<'EOF'\n\
         import os,socket,sys\n\
         print('env', os.environ.get('SSH_AUTH_SOCK', 'unset'))\n\
         for key, path in (('agent', sys.argv[1]), ('other', sys.argv[2])):\n\
         \x20   s=socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)\n\
         \x20   try:\n\
         \x20       s.connect(path); print(key, 'connected')\n\
         \x20   except OSError as e:\n\
         \x20       print(key, e.__class__.__name__)\n\
         EOF\n",
        agent = skein::util::sh_quote(agent.to_string_lossy().as_ref()),
        other = skein::util::sh_quote(other.to_string_lossy().as_ref()),
    );
    let said = f.run(
        "web-main",
        None,
        &[("SSH_AUTH_SOCK", agent.to_string_lossy().as_ref())],
        &probe,
    );
    assert_eq!(
        said_for(&said, "other"),
        "connected",
        "the box could not connect to a socket beside the agent's that it was not told about, so \
         its refusal below would prove nothing:\n{said}"
    );
    assert_eq!(
        said_for(&said, "env"),
        "unset",
        "a started box's environment still names the forwarded ssh-agent:\n{said}"
    );
    assert_eq!(
        said_for(&said, "agent"),
        "ConnectionRefusedError",
        "a started box can reach the forwarded ssh-agent, which signs for every repository the \
         host's key reaches (connected), or the cover is not a file over it:\n{said}"
    );
}

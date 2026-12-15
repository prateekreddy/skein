//! The one doer left: keeping an SSH tunnel open to another of the person's machines, and ending
//! it (SKEIN-1752, SKEIN-1794), and the person who has to say yes before either runs (docs/decisions/the-warden-is-a-separate-host-service.md §8.1).
//!
//! **Every other doer is gone** (SKEIN-1515, checkpoint 6.10: the warden audits and observes, with
//! `sbx` as the one backend). Fleet create, destroy and the cockpit port's publish are each one
//! command skein shows the person, and skein sees the result for itself. The tunnel stays, pending
//! the owner's answer on SKEIN-1515, because a tunnel the warden keeps is reopened when it drops
//! and one a person runs by hand is not.
//!
//! **Nothing here runs without an [`Approver`] saying so, and the default one always refuses.** The
//! warden renders and confirms its own approvals on the host, outside the fleet (docs/decisions/the-warden-is-a-separate-host-service.md §8.1).

/// What the warden was asked to do, after its own parse.
///
/// **Its own parse** is the load-bearing part (docs/decisions/the-approving-side-keeps-the-bytes.md §8.4): the approval text is built from this, never
/// from display text the requester supplied. An operation id is correlation, not content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The operation id, echoed into the approval so that what a person types is what they read.
    pub operation: String,
    /// The fleet sandbox this concerns.
    pub sandbox: String,
    /// The `ssh` arguments, checked by [`argv_tunnel`] before anything is shown or run.
    pub args: Vec<String>,
}

/// Whoever decides whether a privileged thing may happen.
///
/// A trait rather than a function so that the answer can come from a person at a terminal or, in a
/// test, from nothing at all. What it must never be is a field on the request: **approval is a fact
/// the approving side writes, never one the requester supplies** (docs/decisions/the-warden-is-a-separate-host-service.md §8.1).
pub trait Approver: Send + Sync {
    /// `Ok(())` if a human at the host said yes to *this* operation.
    fn approve(&self, request: &Request, what: &str) -> Result<(), String>;
}

/// The approver a warden has when nobody is at its terminal. Refuses everything, and there is no
/// way to configure it into saying yes.
pub struct Unattended;

impl Approver for Unattended {
    fn approve(&self, request: &Request, what: &str) -> Result<(), String> {
        Err(format!(
            "{what} for {} was not run: this warden has no approval surface, and a privileged host \
             command needs a human at the host to confirm it (architecture §6). Operation {}. \
             Start skein-warden again from a terminal a person can answer at.",
            request.sandbox, request.operation
        ))
    }
}

/// The two acts this warden does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Tunnel,
    Untunnel,
}

impl Verb {
    pub fn name(self) -> &'static str {
        match self {
            Verb::Tunnel => "tunnel",
            Verb::Untunnel => "untunnel",
        }
    }
}

/// The `will run` line a person approves. One renderer, because `serve::vetted` measures this
/// text before a person sees it, and a bound is only honest if it is the length of *that* string.
pub fn described(request: &Request, which: Verb) -> Result<String, String> {
    Ok(match which {
        Verb::Tunnel => format!(
            "`ssh {}` — keeps a tunnel open to another of your machines with this Mac's own SSH \
             keys, and reopens it whenever it drops",
            argv_tunnel(request)?.join(" ")
        ),
        Verb::Untunnel => format!(
            "ends `ssh {}` — closes the tunnel to another of your machines that this warden \
             keeps open, or that a warden before it left running; nothing is started",
            argv_untunnel(request)?.join(" ")
        ),
    })
}

/// Keep an SSH tunnel open to another of the person's machines (SKEIN-1752).
///
/// Approved, and then kept: [`crate::tunnel::keep`] starts `ssh` and starts it again whenever it
/// ends, for as long as this process runs. A tunnel already kept as this line is answered without
/// asking anybody, because nothing would run.
pub fn tunnel(approver: &dyn Approver, request: &Request) -> Result<String, String> {
    let argv = argv_tunnel(request)?;
    let port = tunnel_port(&argv)?;
    if crate::tunnel::kept_line(port).is_some_and(|kept| kept == argv) {
        return Ok(format!(
            "127.0.0.1:{port} is already kept open by this warden"
        ));
    }
    let what = described(request, Verb::Tunnel)?;
    approver.approve(request, &what)?;
    crate::tunnel::keep(port, argv)
}

/// End a tunnel this warden keeps, or one a warden before it left running (SKEIN-1794).
///
/// The doer whose whole purpose is to CLOSE a tunnel, and the mirror of [`tunnel`]: approved, and
/// then [`crate::tunnel::close`] ends the `ssh` running exactly the line approved. A port this
/// warden holds for another line is refused before anyone is asked.
pub fn untunnel(approver: &dyn Approver, request: &Request) -> Result<String, String> {
    let argv = argv_untunnel(request)?;
    let port = tunnel_port(&argv)?;
    if let Some(other) = crate::tunnel::kept_line(port).filter(|other| *other != argv) {
        return Err(format!(
            "127.0.0.1:{port} is the near end of another tunnel this warden keeps (`ssh {}`), \
             not `ssh {}`, so there is nothing of this request's to end",
            other.join(" "),
            argv.join(" ")
        ));
    }
    // Nothing of this line's on the port: the state asked for already holds, so nobody is asked.
    if !crate::tunnel::holds(port, &argv) {
        return Ok(format!(
            "this warden holds no `ssh {}` on 127.0.0.1:{port}, so there was nothing to end",
            argv.join(" ")
        ));
    }
    let what = described(request, Verb::Untunnel)?;
    approver.approve(request, &what)?;
    crate::tunnel::close(port, &argv)
}

/// The argv of the tunnel to end: **the same line the tunnel was opened with**, checked by the
/// same rules ([`argv_tunnel`]), with `-o BatchMode=yes` in front as the warden ran it. The line
/// and not a port, so a request names the one `ssh` it ends and [`crate::tunnel::close`] can
/// refuse a port held for anything else; and nothing here can open one, because the doer that
/// reads this never starts a process.
pub fn argv_untunnel(request: &Request) -> Result<Vec<String>, String> {
    argv_tunnel(request).map_err(|why| format!("ending {why}"))
}

/// The options every tunnel line carries, in this order, after `-N -L <forward> -p <port>`.
///
/// `ExitOnForwardFailure` is what makes "still running" mean "holding the port"
/// ([`crate::tunnel::SETTLE`]); the two `ServerAlive` options make a link that died quietly end
/// `ssh` within 45 s, so the warden reopens it instead of holding a tunnel to nowhere.
pub const TUNNEL_OPTIONS: [&str; 6] = [
    "-o",
    "ExitOnForwardFailure=yes",
    "-o",
    "ServerAliveInterval=15",
    "-o",
    "ServerAliveCountMax=3",
];

/// The argv for a tunnel, **validated rather than trusted**, and what the warden runs: the line
/// skein sent, with `-o BatchMode=yes` in front (`crate::tunnel` says why).
///
/// Exactly `-N -L 127.0.0.1:LOCAL:127.0.0.1:REMOTE -p PORT <TUNNEL_OPTIONS> -- DESTINATION`, and
/// each part is load-bearing:
///
/// * **`-N`**: no command runs on the other machine. A line without it would be a remote shell.
/// * **Both ends loopback.** The near end on `127.0.0.1` only, so the opened port answers this
///   host and not its network; the far end `127.0.0.1` on the other machine, so the forward reaches
///   its machine port and cannot be aimed at anything else on its network.
/// * **No other option.** `-o ProxyCommand=…` or `-o LocalCommand=…` would run a command on this
///   host, `-R` would open this host to the other machine, `-D` would make a proxy. The shape is
///   fixed, so none of them can be added.
/// * **`--` before a plain destination**, `[user@]host` of letters, digits, `.`, `_`, `-` and the
///   colons of an IPv6 address, so it cannot be read as an option either.
pub fn argv_tunnel(request: &Request) -> Result<Vec<String>, String> {
    let args = request.args.clone();
    let refuse = |why: &str| {
        Err(format!(
            "the tunnel for {} {why}, so it is not a tunnel to another machine's port: `ssh {}`",
            request.sandbox,
            args.join(" ")
        ))
    };
    if args.len() != 13 {
        return refuse("is not exactly `-N -L <forward> -p <port> <options> -- <destination>`");
    }
    if args[0] != "-N" || args[1] != "-L" || args[3] != "-p" || args[11] != "--" {
        return refuse("is not exactly `-N -L <forward> -p <port> <options> -- <destination>`");
    }
    let forward: Vec<&str> = args[2].split(':').collect();
    let port = |p: &str| {
        !p.is_empty()
            && p.len() <= 5
            && p.bytes().all(|b| b.is_ascii_digit())
            && p.parse::<u16>().is_ok_and(|n| n != 0)
    };
    match forward.as_slice() {
        ["127.0.0.1", near, "127.0.0.1", far] if port(near) && port(far) => {}
        _ => {
            return refuse(
                "forwards something other than a loopback port to the other machine's loopback",
            )
        }
    }
    if !port(&args[4]) {
        return refuse("names an SSH port that is not a port number");
    }
    if args[5..11] != TUNNEL_OPTIONS {
        return refuse("carries options other than the three every tunnel carries");
    }
    if !plain_destination(&args[12]) {
        return refuse("names a destination that is not `[user@]host`");
    }
    let mut argv = vec!["-o".to_string(), "BatchMode=yes".to_string()];
    argv.extend(args);
    Ok(argv)
}

/// The host port a tunnel's near end listens on, read off the argv [`argv_tunnel`] made.
pub fn tunnel_port(argv: &[String]) -> Result<u16, String> {
    argv.iter()
        .position(|a| a == "-L")
        .and_then(|at| argv.get(at + 1))
        .and_then(|f| f.split(':').nth(1))
        .and_then(|p| p.parse().ok())
        .ok_or_else(|| format!("`ssh {}` forwards no port", argv.join(" ")))
}

/// `[user@]host`: a user of letters, digits, `.`, `_` and `-`, and a host name or address, and
/// neither beginning with `-`.
fn plain_destination(dest: &str) -> bool {
    let (user, host) = match dest.split_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, dest),
    };
    let user_ok = user.is_none_or(|u| {
        !u.is_empty()
            && !u.starts_with('-')
            && u.len() <= 64
            && u.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    });
    let host_ok = !host.is_empty()
        && !host.starts_with('-')
        && host.len() <= 253
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'));
    user_ok && host_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> Request {
        Request {
            operation: "op-1".into(),
            sandbox: "skein-fleet".into(),
            args: Vec::new(),
        }
    }

    /// **A tunnel is one loopback port forwarded to the other machine's loopback, and nothing
    /// else `ssh` could be talked into.** What makes this fail: dropping any one check in
    /// `argv_tunnel`, so the case that names it comes back `Ok`; or the `BatchMode` the warden
    /// adds left off the front.
    #[test]
    fn a_tunnel_that_is_anything_but_loopback_to_loopback_is_refused() {
        let good = [
            "-N",
            "-L",
            "127.0.0.1:41900:127.0.0.1:7879",
            "-p",
            "22",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "--",
            "agent@mini-01.example.net",
        ];
        let with = |at: usize, to: &str| Request {
            args: good
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    if i == at {
                        to.to_string()
                    } else {
                        a.to_string()
                    }
                })
                .collect(),
            ..asked()
        };
        let ran = argv_tunnel(&with(99, "")).expect("the one shape this doer runs");
        assert_eq!(&ran[..2], ["-o", "BatchMode=yes"]);
        assert_eq!(ran[2..], good);
        assert_eq!(tunnel_port(&ran), Ok(41900));
        assert!(
            argv_tunnel(&with(12, "fd00::2")).is_ok(),
            "an IPv6 host is a host"
        );
        for (at, to, why) in [
            (0, "-f", "is not exactly"),
            (2, "0.0.0.0:41900:127.0.0.1:7879", "loopback"),
            (2, "127.0.0.1:41900:192.168.1.9:22", "loopback"),
            (2, "41900:127.0.0.1:7879", "loopback"),
            (4, "22x", "SSH port"),
            (6, "ProxyCommand=sh -c id", "options other than"),
            (8, "LocalCommand=id", "options other than"),
            (11, "-R", "is not exactly"),
            (12, "-oProxyCommand=id", "destination"),
            (12, "agent@mini 01", "destination"),
            (12, "a;b@mini-01", "destination"),
        ] {
            let said = argv_tunnel(&with(at, to)).unwrap_err();
            assert!(said.contains(why), "{to:?} at {at} was refused as: {said}");
        }
        let mut longer = with(99, "");
        longer.args.push("-D1080".into());
        assert!(argv_tunnel(&longer).unwrap_err().contains("is not exactly"));
    }
}

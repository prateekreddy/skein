//! Reaching a paired machine through SSH (SKEIN-1752, `docs/designs/jobs-on-another-machine.md`,
//! "SSH as a second way to reach a machine").
//!
//! # SSH is the road, never the trust
//!
//! When the other Mac answers SSH but its machine port is not published, the person types an SSH
//! destination where an address goes: `ssh://agent@mini-01.example.net`, or `agent@mini-01.example.net`. This
//! Mac then needs `ssh -N -L 127.0.0.1:LOCAL:127.0.0.1:7879` open, and skein reaches the other
//! machine's port at LOCAL on this Mac. Everything that crosses is what crosses a direct address:
//! TLS with the pinned certificate ([`super::pair`]), so the tunnel adds a
//! road and takes no part in deciding who is at the other end. The far Mac opens nothing beyond
//! its loopback and Remote Login.
//!
//! # Who opens it: the warden if one can, or the person
//!
//! skein has no SSH keys in the sandbox and must not have any, so it never runs `ssh`. It asks the
//! warden for [`Act::Tunnel`], which keeps the tunnel open with this Mac's own keys and reopens it
//! when it drops (`warden/src/tunnel.rs`). With no warden, or one that will not, the person is
//! given the same line to run in a terminal on this Mac, filled in; the page then looks for the
//! tunnel ([`up`]) and carries on when it answers. Which route is taken is detected, never set
//! (`docs/decisions/warden-audits-and-observes.md`: the tunnel is the one act the warden still
//! does, pending the owner's answer on SKEIN-1515). Either way, whether it is open is seen by
//! looking through it, and ending it is seen the same way.
//!
//! # Where the tunnel is, seen from the sandbox
//!
//! On this Mac's loopback, which the sandbox reaches as the warden's host
//! ([`crate::warden_client::Warden::host`]): Docker Desktop carries `host.docker.internal` to the
//! host's loopback, measured for the warden itself (`warden/src/serve.rs`, the module note). That
//! a loopback port the warden opens is reached the same way is the design's **[U]** for build item
//! 1, and on a Linux host, where loopback is not carried, it is not.
//!
//! # Where it listens on this Mac
//!
//! A port from [`FIRST_LOCAL`] up, picked from the destination so the same peer asks for the same
//! port every time, and moved along past any port another SSH peer already uses. A port some
//! other program holds is safe, if not useful: what answers there has to present the pinned
//! certificate, and nothing is sent to anything else.

use super::pair::{self, Address};
use crate::warden_client::{Act, Performed, Prompt};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, Instant};

/// SSH's own port when a destination names none.
pub const DEFAULT_SSH_PORT: u16 = 22;

/// The first port a tunnel may listen on here, and how many there are to pick from. Chosen, above
/// the cockpit's 7878 and the machine port's 7879 and below the ephemeral range, and not measured
/// against anything.
pub const FIRST_LOCAL: u16 = 41000;
pub const LOCALS: u16 = 2000;

/// The options every tunnel line carries, after `-N -L <forward> -p <port>`. The warden accepts a
/// line with exactly these (`warden/src/doer.rs`, `TUNNEL_OPTIONS`); the two crates agree by a
/// constant each, as they do for the warden's port, and each pins its own against the same literal.
pub const OPTIONS: [&str; 6] = [
    "-o",
    "ExitOnForwardFailure=yes",
    "-o",
    "ServerAliveInterval=15",
    "-o",
    "ServerAliveCountMax=3",
];

/// How long [`wait_up`] looks for a tunnel the warden has just opened.
pub const OPENING: Duration = Duration::from_secs(20);

/// A paired machine reached through SSH, as its [`pair::Peer`] records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    /// `[user@]host`, as `ssh` takes it.
    pub destination: String,
    pub ssh_port: u16,
    /// The other machine's machine port, on its own loopback.
    pub machine_port: u16,
    /// Where the tunnel listens on this Mac.
    pub local_port: u16,
}

const SSH_HELP: &str = "Give the other machine as SSH reaches it: ssh://user@host, with :port if \
                        SSH is not on 22, and /port if its machine port is not 7879.";

/// Read what the person typed as an SSH destination, or `None` when it is not one: neither
/// `ssh://` in front nor an `@` in it, so it is an address ([`pair::parse_address`]).
///
/// `ssh://[user@]host[:ssh port][/machine port]` or `[user@]host` with the same tail. A host is an
/// IP address or a name; an IPv6 address with a port is written in brackets. No path beyond the
/// machine port, no query, no option.
pub fn parse(typed: &str) -> Option<Result<Route, String>> {
    let typed = typed.trim();
    let rest = match typed.strip_prefix("ssh://") {
        Some(rest) => rest,
        None if typed.contains('@') && !typed.contains("://") => typed,
        None => return None,
    };
    Some(parse_rest(rest))
}

fn parse_rest(rest: &str) -> Result<Route, String> {
    if rest.is_empty() || rest.contains(' ') || rest.contains('?') || rest.contains('#') {
        return Err(SSH_HELP.to_string());
    }
    let port_of = |p: &str| -> Result<u16, String> {
        p.parse::<u16>()
            .ok()
            .filter(|n| *n != 0)
            .ok_or_else(|| format!("{p} is not a port number. {SSH_HELP}"))
    };
    let (authority, machine_port) = match rest.split_once('/') {
        None | Some((_, "")) => (rest.trim_end_matches('/'), pair::DEFAULT_PORT),
        Some((a, p)) => (a, port_of(p)?),
    };
    let (user, hostport) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    if let Some(u) = user {
        let fine = !u.is_empty()
            && u.len() <= 64
            && !u.starts_with('-')
            && u.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        if !fine {
            return Err(format!("{u} is not a user name SSH takes. {SSH_HELP}"));
        }
    }
    let (host, ssh_port) = if let Some(inside) = hostport.strip_prefix('[') {
        let (h, after) = inside.split_once(']').ok_or_else(|| SSH_HELP.to_string())?;
        match after {
            "" => (h.to_string(), DEFAULT_SSH_PORT),
            p => (
                h.to_string(),
                port_of(p.strip_prefix(':').ok_or_else(|| SSH_HELP.to_string())?)?,
            ),
        }
    } else if hostport.parse::<std::net::Ipv6Addr>().is_ok() {
        (hostport.to_string(), DEFAULT_SSH_PORT)
    } else if let Some((h, p)) = hostport.rsplit_once(':') {
        (h.to_string(), port_of(p)?)
    } else {
        (hostport.to_string(), DEFAULT_SSH_PORT)
    };
    // An SSH host is what a machine port's address is, so the same check: an IP, or a name.
    let checked = pair::parse_address(&match host.contains(':') {
        true => format!("[{host}]"),
        false => host.clone(),
    })
    .map_err(|_| format!("{host} is not an IP address or a name. {SSH_HELP}"))?;
    let host = checked.host;
    let destination = match user {
        Some(u) => format!("{u}@{host}"),
        None => host,
    };
    Ok(Route {
        destination,
        ssh_port,
        machine_port,
        local_port: 0,
    })
}

impl Route {
    /// The route as the person would type it again, and as the peer's line shows it.
    pub fn shown(&self) -> String {
        let (user, host) = match self.destination.rsplit_once('@') {
            Some((u, h)) => (format!("{u}@"), h.to_string()),
            None => (String::new(), self.destination.clone()),
        };
        let host = match host.contains(':') {
            true => format!("[{host}]"),
            false => host,
        };
        let port = match self.ssh_port {
            DEFAULT_SSH_PORT => String::new(),
            p => format!(":{p}"),
        };
        let machine = match self.machine_port {
            pair::DEFAULT_PORT => String::new(),
            p => format!("/{p}"),
        };
        format!("ssh://{user}{host}{port}{machine}")
    }

    /// The `ssh` line, without the program: what the warden is asked to keep, and what the person
    /// is given to type.
    pub fn argv(&self) -> Vec<String> {
        let mut argv = vec![
            "-N".to_string(),
            "-L".to_string(),
            format!(
                "127.0.0.1:{}:127.0.0.1:{}",
                self.local_port, self.machine_port
            ),
            "-p".to_string(),
            self.ssh_port.to_string(),
        ];
        argv.extend(OPTIONS.iter().map(|o| o.to_string()));
        argv.push("--".to_string());
        argv.push(self.destination.clone());
        argv
    }

    /// The privileged act this route needs: the tunnel, for the machine the person calls `peer`.
    pub fn act(&self, peer: &str) -> Act {
        Act::Tunnel {
            sandbox: crate::place::fleet_sandbox(),
            argv: self.argv(),
            peer: peer.to_string(),
            local_port: self.local_port,
        }
    }

    /// The act that ends this route's tunnel, once `peer` is forgotten: the same line, sent to
    /// the warden's `untunnel` doer, or a `pkill` for the person.
    pub fn close_act(&self, peer: &str) -> Act {
        Act::Untunnel {
            sandbox: crate::place::fleet_sandbox(),
            argv: self.argv(),
            peer: peer.to_string(),
            local_port: self.local_port,
            machine_port: self.machine_port,
        }
    }

    /// Where skein reaches the other machine's port through the tunnel: the near end, on this Mac,
    /// as the sandbox reaches it.
    pub fn reach(&self) -> Address {
        Address {
            host: crate::warden_client::Warden::configured()
                .host()
                .to_string(),
            port: self.local_port,
        }
    }

    /// The same machine, whatever port the tunnel listens on.
    fn same_road(&self, other: &Route) -> bool {
        self.destination == other.destination
            && self.ssh_port == other.ssh_port
            && self.machine_port == other.machine_port
    }
}

/// `route` with its near end chosen: the port a peer already paired over this road uses, or one
/// picked from the destination and moved past every port another SSH peer here uses.
pub fn with_near_end(home: &Path, mut route: Route) -> Route {
    let peers = pair::peers(home);
    let routes: Vec<&Route> = peers.iter().filter_map(|p| p.ssh.as_ref()).collect();
    if let Some(same) = routes.iter().find(|r| r.same_road(&route)) {
        route.local_port = same.local_port;
        return route;
    }
    let taken: Vec<u16> = routes.iter().map(|r| r.local_port).collect();
    route.local_port = pick(&route, &taken);
    route
}

fn pick(route: &Route, taken: &[u16]) -> u16 {
    // FNV-1a: stable across builds and runs, which `DefaultHasher` does not promise.
    let mut h: u32 = 0x811c_9dc5;
    for b in format!(
        "{}:{}:{}",
        route.destination, route.ssh_port, route.machine_port
    )
    .bytes()
    {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    let start = (h % u32::from(LOCALS)) as u16;
    (0..LOCALS)
        .map(|i| FIRST_LOCAL + (start + i) % LOCALS)
        .find(|p| !taken.contains(p))
        .unwrap_or(FIRST_LOCAL + start)
}

/// Is the tunnel up: does a skein machine port finish a TLS handshake at its near end, presenting
/// `pin` when one is given? `Err` says what was found instead.
///
/// A TLS handshake and not a TCP connect, because an `ssh -L` accepts on its port whether or not
/// anything answers at the far end, and only a machine port can finish the handshake.
pub fn up(home: &Path, route: &Route, pin: Option<String>) -> Result<(), String> {
    pair::answers_at(home, &route.reach(), pin)
}

/// Does anything still hold the tunnel's near end? A connection accepted there, and nothing sent.
///
/// This, not [`up`], is how an ending is seen (SKEIN-1515). [`up`] asks whether the *paired
/// machine* answers through it, which an `ssh` still running can fail: its far end down, or
/// forwarding to something with another certificate. That `ssh` is not ended, and saying so would
/// leave it running with nobody told.
pub fn held(route: &Route) -> bool {
    use std::net::ToSocketAddrs;
    let at = route.reach();
    (at.host.as_str(), at.port)
        .to_socket_addrs()
        .map(|mut addrs| {
            addrs.any(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_secs(2)).is_ok())
        })
        .unwrap_or(false)
}

/// Look for the tunnel for up to `within`, as it comes up after the warden opened it.
pub fn wait_up(home: &Path, route: &Route, pin: Option<String>, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if up(home, route, pin.clone()).is_ok() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// What came of asking for the tunnel, as a cockpit route answers it.
#[derive(Debug)]
pub enum Opened {
    /// The warden keeps it, and it answers.
    Up,
    /// Nobody opened it, and this is the line for the person: `docs/decisions/warden-audits-and-observes.md`.
    Prompt(Prompt),
    /// The warden opened it and nothing answers through it yet; said in words. Never a prompt,
    /// which would offer a second `ssh` for a tunnel the warden is keeping.
    Unsure(String),
}

/// Ask for the tunnel `route` needs, to the machine the person calls `peer`: the warden keeps it if
/// it can, and otherwise the person is given the line. Asked only when [`up`] said it is not up.
pub fn open(home: &Path, route: &Route, peer: &str, pin: Option<String>) -> Opened {
    match crate::warden_client::perform(&route.act(peer)) {
        Performed::Prompt(prompt) => Opened::Prompt(prompt),
        Performed::Warden(_) => match wait_up(home, route, pin.clone(), OPENING) {
            true => Opened::Up,
            false => Opened::Unsure(format!(
                "the warden is keeping the tunnel to {peer} open, and nothing has answered through \
                 it in {} s: {}. Check that skein is running on {peer}.",
                OPENING.as_secs(),
                up(home, route, pin).err().unwrap_or_default()
            )),
        },
    }
}

/// What came of ending the tunnel to a machine just forgotten (SKEIN-1794).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closed {
    /// The warden ended the `ssh` it kept, and nothing holds the near end any more.
    Ended(String),
    /// Another machine still paired here rides the same road, so the tunnel is left as it is.
    Shared(String),
    /// Something still holds its near end: the line for the person, and where to look to see it
    /// end (the route's near end, which [`up`] asks).
    Prompt(Prompt, Route),
}

/// End the tunnel `route` names, for `peer`, which has just been forgotten here: the warden ends
/// its `ssh` if it can, and otherwise the person is told how to end their own. Asked after the
/// other machine was told it is forgotten, since the notice travels through this tunnel
/// ([`super::pair::forget`]).
///
/// **Ended is seen, never taken on anybody's word.** Whatever the warden said, skein looks at the
/// tunnel's near end ([`held`]): nothing holding it is ended, whoever ended it, and something
/// holding it is the line for the person, whose ending the page then watches for the same way.
pub fn close(home: &Path, route: &Route, peer: &str) -> Closed {
    close_through(
        &crate::warden_client::Warden::configured(),
        home,
        route,
        peer,
        &|| held(route),
    )
}

/// [`close`], against a named warden, with `answers` the look at the tunnel: `true` when
/// something still holds its near end.
pub fn close_through(
    warden: &crate::warden_client::Warden,
    home: &Path,
    route: &Route,
    peer: &str,
    answers: &dyn Fn() -> bool,
) -> Closed {
    // A machine paired again over the same road was given this same near end
    // ([`with_near_end`]), so its tunnel is this one, and ending it would cut that machine off.
    if let Some(other) = pair::peers(home)
        .into_iter()
        .find(|p| p.ssh.as_ref().is_some_and(|r| r.same_road(route)))
    {
        return Closed::Shared(format!(
            "the tunnel to {peer} stays open, because {} is paired here over the same road and \
             reached through it",
            other.name
        ));
    }
    let act = route.close_act(peer);
    let (prompt, said) = match crate::warden_client::perform_through(warden, &act) {
        Performed::Prompt(prompt) => (prompt, None),
        Performed::Warden(said) => (act.prompt(None), Some(said)),
    };
    // The warden ends only the `ssh` it kept or a warden before it left; one the person ran by
    // hand still holds the port. Only a look through it can tell, with the pin, so what answers is
    // that machine's port and not something else on the number.
    match (answers(), said) {
        (false, Some(said)) => Closed::Ended(said),
        (false, None) => Closed::Ended(format!(
            "nothing holds 127.0.0.1:{} for the tunnel to {peer} any more",
            route.local_port
        )),
        (true, Some(said)) => Closed::Prompt(
            Prompt {
                warden_said: Some(format!(
                    "{said}, and something still holds 127.0.0.1:{}, so another ssh holds the \
                     tunnel",
                    route.local_port
                )),
                ..prompt
            },
            route.clone(),
        ),
        (true, None) => Closed::Prompt(prompt, route.clone()),
    }
}

/// A [`Closed`] as the forget route sends it.
pub fn closed_json(closed: &Closed) -> serde_json::Value {
    match closed {
        Closed::Ended(said) => serde_json::json!({ "ended": true, "said": said }),
        Closed::Shared(said) => serde_json::json!({ "ended": false, "said": said }),
        // `address` and `local_port` are where the page looks to see the person's `ssh` end: the
        // route as it was, since the machine is no longer paired to look it up by.
        Closed::Prompt(prompt, route) => serde_json::json!({
            "ended": false,
            "prompt": prompt_json(prompt),
            "address": route.shown(),
            "local_port": route.local_port,
        }),
    }
}

/// A prompt as a cockpit route sends it, for the page to show with a copy button.
pub fn prompt_json(prompt: &Prompt) -> serde_json::Value {
    serde_json::json!({
        "command": prompt.command,
        "why": prompt.why,
        "if_declined": prompt.if_declined,
        "warden_said": prompt.warden_said,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    /// **An SSH destination is read as one, and an address stays an address.** What would make it
    /// fail: `parse` taking a bare address (`192.168.1.20`) as SSH, the ssh port and the machine
    /// port swapped or not defaulted, or an option smuggled in as a user (`-oProxyCommand`).
    #[test]
    fn an_ssh_destination_is_read_and_an_address_is_left_alone() {
        assert!(parse("192.168.1.20").is_none());
        assert!(parse("mini-01.example.net:7880").is_none());
        let r = parse("ssh://agent@mini-01.example.net").unwrap().unwrap();
        assert_eq!(
            (r.destination.as_str(), r.ssh_port, r.machine_port),
            ("agent@mini-01.example.net", 22, 7879)
        );
        let r = parse("agent@127.0.0.1:2222/7880").unwrap().unwrap();
        assert_eq!(
            (r.destination.as_str(), r.ssh_port, r.machine_port),
            ("agent@127.0.0.1", 2222, 7880)
        );
        assert_eq!(r.shown(), "ssh://agent@127.0.0.1:2222/7880");
        let r = parse("ssh://[fd00::2]:22").unwrap().unwrap();
        assert_eq!(r.destination, "fd00::2");
        assert_eq!(r.shown(), "ssh://[fd00::2]");
        for bad in [
            "ssh://-oProxyCommand=id@host",
            "ssh://agent@host:0",
            "ssh://agent@host/x",
            "ssh://agent@127.0.0.1 x",
            "a;b@host",
        ] {
            assert!(parse(bad).unwrap().is_err(), "{bad} was taken");
        }
    }

    /// **The line is the warden's shape exactly, and the person's copy is that line.** The warden
    /// pins the same literal (`warden/src/doer.rs`, its tunnel test). What would make it fail: an
    /// option added or moved on one side only, the forward bound beyond loopback, or the command a
    /// person copies built from something other than [`Route::argv`].
    #[test]
    fn the_tunnel_line_is_the_one_the_warden_accepts() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let r = Route {
            destination: "agent@mini-01.example.net".into(),
            ssh_port: 22,
            machine_port: 7879,
            local_port: 41900,
        };
        assert_eq!(
            r.argv().join(" "),
            "-N -L 127.0.0.1:41900:127.0.0.1:7879 -p 22 -o ExitOnForwardFailure=yes -o \
             ServerAliveInterval=15 -o ServerAliveCountMax=3 -- agent@mini-01.example.net"
        );
        let prompt = r.act("mini-01").prompt(None);
        assert_eq!(
            prompt.command,
            "ssh '-N' '-L' '127.0.0.1:41900:127.0.0.1:7879' '-p' '22' '-o' \
             'ExitOnForwardFailure=yes' '-o' 'ServerAliveInterval=15' '-o' \
             'ServerAliveCountMax=3' '--' 'agent@mini-01.example.net'"
        );
        assert!(prompt.why.contains("mini-01") && prompt.if_declined.contains("mini-01"));
    }

    /// **The line a person is given to end a forgotten machine's tunnel ends every `ssh` holding
    /// that forward, theirs and the warden's alike, and no other** (SKEIN-1794). Run for real:
    /// `pkill` against stand-ins whose command lines are what `ps` shows of an `ssh` (a shell
    /// started under the name `ssh`), one the person's line and one the warden's, `/usr/bin/ssh`
    /// and `-o BatchMode=yes` in front; a third forwarding a port one digit longer; and a fourth, a
    /// shell whose command line merely mentions the person's line (SKEIN-1202). What would make it
    /// fail: a pattern that does not match the person's line or the warden's (one survives), one
    /// without the space after the far port (the `:78790` stand-in is ended too), one not anchored
    /// at the command (the shell is ended too), the prompt without why or the cost of declining,
    /// or the command built from anything but [`Route::close_act`].
    #[test]
    fn the_line_that_ends_a_forgotten_tunnel_ends_its_ssh_and_no_other() {
        use std::os::unix::process::CommandExt;
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let local = 43000 + (std::process::id() % 1000) as u16;
        let r = Route {
            destination: "agent@mini-01.example.net".into(),
            ssh_port: 22,
            machine_port: 7879,
            local_port: local,
        };
        let prompt = r.close_act("mini-01").prompt(None);
        assert_eq!(
            prompt.command,
            format!("pkill -f '^([^ ]*/)?ssh .*-L 127\\.0\\.0\\.1:{local}:127\\.0\\.0\\.1:7879 '")
        );
        assert!(
            prompt.why.contains("mini-01") && prompt.if_declined.contains(&format!(":{local}"))
        );

        // `sh -c <wait> <$0> <args>` started under the name `name`: its command line reads
        // `<name> -c <wait> <$0> <args>`, which is the shape `ps` shows of an `ssh`. It waits by
        // reading a pipe this test holds, so it starts no program that would outlive it.
        let spawn = |name: &str, zero: &str, argv: &[String]| {
            std::process::Command::new("/bin/sh")
                .arg0(name)
                .args(["-c", "read -r never", zero])
                .args(argv)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        };
        let mut warden_line = vec!["-o".to_string(), "BatchMode=yes".to_string()];
        warden_line.extend(r.argv());
        let mut other_line = r.argv();
        other_line[2] = format!("127.0.0.1:{local}:127.0.0.1:78790");
        let mut theirs = spawn("ssh", "ssh", &r.argv());
        let mut wardens = spawn("/usr/bin/ssh", "ssh", &warden_line);
        let mut other = spawn("ssh", "ssh", &other_line);
        // A shell, not an `ssh`, whose command line carries the person's line whole.
        let mut mentions = spawn("sh", "ssh", &r.argv());
        std::thread::sleep(Duration::from_millis(300));
        for c in [&mut theirs, &mut wardens, &mut other, &mut mentions] {
            assert!(
                c.try_wait().unwrap().is_none(),
                "a stand-in ended before the line ran"
            );
            let started = std::process::Command::new("pgrep")
                .args(["-P", &c.id().to_string()])
                .output()
                .unwrap();
            assert!(
                started.stdout.is_empty(),
                "a stand-in runs a program that ending it leaves behind"
            );
        }

        let ran = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("exec {}", prompt.command))
            .status()
            .unwrap();
        let ended = |c: &mut std::process::Child| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if c.try_wait().unwrap().is_some() {
                    return true;
                }
                if Instant::now() > deadline {
                    let _ = c.kill();
                    let _ = c.wait();
                    return false;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let (t, w) = (ended(&mut theirs), ended(&mut wardens));
        let o = other.try_wait().unwrap().is_some();
        let m = mentions.try_wait().unwrap().is_some();
        for c in [&mut other, &mut mentions] {
            let _ = c.kill();
            let _ = c.wait();
        }
        assert!(ran.success(), "the line matched nothing");
        assert!(t, "the person's own ssh survived the line");
        assert!(w, "the warden's ssh survived the line");
        assert!(!o, "an ssh forwarding another far port was ended");
        assert!(
            !m,
            "a shell that only mentions the forward was ended with it"
        );
    }

    /// **A forgotten machine's tunnel is left open while another machine here rides the same
    /// road; otherwise ending it is asked of the warden first and falls to the person, and whether
    /// it ended is seen by looking through it** (SKEIN-1515). What would make it fail:
    /// [`close_through`] not looking at the peers left (the shared tunnel is put to the warden), a
    /// refusal from the warden not turned into the person's line, the line given for a tunnel
    /// nothing holds any more, or the answer carrying no near end for the page to watch.
    #[test]
    fn a_tunnel_another_machine_rides_is_left_and_a_lone_one_is_asked_to_end() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let r = Route {
            destination: "agent@mini-01.example.net".into(),
            ssh_port: 22,
            machine_port: 7879,
            local_port: 41950,
        };
        let nowhere = crate::warden_client::Warden::at("127.0.0.1", 1);
        match close_through(&nowhere, &home, &r, "mini-01", &|| true) {
            Closed::Prompt(p, near) => {
                assert!(p.command.starts_with("pkill -f "), "{p:?}");
                assert!(
                    p.warden_said
                        .as_deref()
                        .unwrap_or("")
                        .contains("127.0.0.1:1"),
                    "{p:?}"
                );
                let sent = closed_json(&Closed::Prompt(p, near));
                assert_eq!(sent["local_port"], 41950, "{sent}");
                assert_eq!(sent["address"], r.shown(), "{sent}");
            }
            other => panic!("a lone tunnel with no warden was not put to the person: {other:?}"),
        }
        // The person ran the line, or the `ssh` ended on its own: nothing holds the port, so it is ended,
        // and nobody is handed a line for a tunnel that is gone.
        match close_through(&nowhere, &home, &r, "mini-01", &|| false) {
            Closed::Ended(said) => assert!(said.contains("nothing holds"), "{said}"),
            other => panic!("a tunnel nothing holds was put to the person: {other:?}"),
        }

        let rider = pair::Peer {
            fleet_id: "fleet-cccc".into(),
            name: "mini-01-again".into(),
            earlier_names: Vec::new(),
            address: Some(r.shown()),
            first_address: None,
            paired_at: 1,
            fingerprint: "ab".repeat(32),
            ssh: Some(r.clone()),
        };
        let dir = crate::state::home::machine(&home);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("peers.json"),
            serde_json::to_string(&vec![rider]).unwrap(),
        )
        .unwrap();
        assert_eq!(pair::peers(&home).len(), 1, "the rider was not read back");
        match close_through(&nowhere, &home, &r, "mini-01", &|| true) {
            Closed::Shared(said) => assert!(said.contains("mini-01-again"), "{said}"),
            other => panic!("a tunnel another machine rides was asked to end: {other:?}"),
        }
    }

    /// **The same road gets the same port, and another road gets another.** What would make it
    /// fail: `pick` reading anything that changes between runs, `with_near_end` ignoring the port a peer
    /// over the same road already has, or two peers given one port.
    #[test]
    fn the_same_road_asks_for_the_same_port_and_another_gets_its_own() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let a = parse("agent@mini-01.example.net").unwrap().unwrap();
        let placed_a = with_near_end(&home, a.clone());
        assert!((FIRST_LOCAL..FIRST_LOCAL + LOCALS).contains(&placed_a.local_port));
        assert_eq!(
            with_near_end(&home, a.clone()).local_port,
            placed_a.local_port
        );
        assert_ne!(
            pick(&a, &[placed_a.local_port]),
            placed_a.local_port,
            "a taken port was handed out again"
        );
    }
}

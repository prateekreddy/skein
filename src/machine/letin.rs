//! "Let my other machines reach this skein": the one switch that opens the machine port
//! (SKEIN-2087, `docs/designs/jobs-on-another-machine.md`, "As built: the switch and the line").
//!
//! # The switch is a file
//!
//! `private/machine/let-in` is there while the switch is on. It is beside the pairings it is about,
//! so a restart keeps it, a box cannot see it, and a whole-skein move leaves it behind with them:
//! a skein moved to another computer does not open a port there that nobody asked for.
//!
//! # Where the port has to be opened
//!
//! skein is inside a machine of its own in every way a fleet runs, so binding the port is half of
//! it; the computer around that machine has to pass it in ([`Place`]):
//!
//! - **skein's own VM**: its launcher (`krunboot/src/letin.rs`) listens on [`PORT`] while the
//!   request file [`ASK`] is there, passes each connection in, and says in [`HOST`] whether it does
//!   and at which addresses the computer is reached. Nothing is restarted. The server asks only
//!   while it holds the port itself, so nothing else in the VM is ever what answers.
//! - **an sbx sandbox or an Incus container**: skein cannot reach the host from inside, so the page
//!   gives the person the one command, and the one that undoes it.

use super::pair;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The machine port, on the fleet's side and on the computer's.
pub const PORT: u16 = pair::DEFAULT_PORT;

const SWITCH: &str = "let-in";
/// The request the VM's launcher reads: open the port while this file is there.
const ASK: &str = "open-port";
/// What the launcher answers with.
const HOST: &str = "host.json";

fn at(home: &Path, name: &str) -> PathBuf {
    crate::state::home::machine(home).join(name)
}

/// Is the switch on?
pub fn is_on(home: &Path) -> bool {
    at(home, SWITCH).exists()
}

/// Turn the switch. Off withdraws a line still open too: it would name a port that is shut.
pub fn set(home: &Path, on: bool) -> Result<(), String> {
    if on {
        let dir = pair::ensure_dir(home)?;
        crate::util::write_atomic(&dir.join(SWITCH), &dir, b"")
    } else {
        gone(&at(home, SWITCH))?;
        pair::withdraw_offer(home)
    }
}

fn gone(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("removing {}: {e}", path.display()))
        }
        _ => Ok(()),
    }
}

/// What is around the fleet, as far as opening a port goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    /// skein's own VM, whose launcher opens the port when asked.
    Vm,
    Sbx,
    Incus,
    /// None of them, a server run by hand: the port it binds is the computer's own.
    Host,
}

impl Place {
    pub fn here() -> Place {
        let root = crate::place::lxc_probe_root();
        // The fleet image's own start script, which no other place has.
        if root.join("usr/lib/skein/skein-cockpit").is_file() {
            Place::Vm
        } else if crate::place::is_lxc_container(&root) {
            Place::Incus
        } else if !crate::place::fleet_sandbox().is_empty() {
            Place::Sbx
        } else {
            Place::Host
        }
    }

    /// The command that has the host pass the port in, and the one that undoes it.
    fn commands(self) -> Option<(String, String)> {
        match self {
            Place::Vm | Place::Host => None,
            Place::Sbx => {
                let fleet = crate::place::fleet_sandbox();
                let spec = format!("0.0.0.0:{PORT}:{PORT}");
                Some((
                    format!("sbx ports {fleet} --publish {spec}"),
                    format!("sbx ports {fleet} --unpublish {spec}"),
                ))
            }
            Place::Incus => {
                let c = crate::place::incus_container();
                Some((
                    format!(
                        "incus config device add {c} skein-machines proxy \
                         listen=tcp:0.0.0.0:{PORT} connect=tcp:127.0.0.1:{PORT}"
                    ),
                    format!("incus config device remove {c} skein-machines"),
                ))
            }
        }
    }
}

/// Ask the VM's launcher for the port. Called once the server holds it, and never before.
pub fn ask_host(home: &Path) -> Result<(), String> {
    let dir = pair::ensure_dir(home)?;
    crate::util::write_atomic(&dir.join(ASK), &dir, b"")
}

/// Take the request back: the launcher closes the port and every connection through it.
pub fn withdraw_ask(home: &Path) -> Result<(), String> {
    gone(&at(home, ASK))
}

/// What the VM's launcher said last.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct HostSays {
    #[serde(default)]
    pub open: bool,
    /// Why it could not open the port.
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub addresses: Vec<HostAddress>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HostAddress {
    pub interface: String,
    pub ip: std::net::Ipv4Addr,
}

/// `None` while there is no answer: no launcher that knows this request has run.
pub fn host_says(home: &Path) -> Option<HostSays> {
    crate::util::read_json_or_why(&at(home, HOST))
        .ok()
        .flatten()
}

/// One address other machines may reach this one at, for the page to offer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reach {
    /// With the port, as the line carries it.
    pub address: String,
    /// Which network it is on, in the person's words.
    pub label: String,
}

/// Tailscale's range, and other carriers' of the same kind: 100.64.0.0/10.
fn is_tailnet(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..128).contains(&b)
}

/// The computer's addresses in the order they are offered: the local network's, a private
/// network's such as Tailscale, then public ones.
fn reaches(host: &HostSays) -> Vec<Reach> {
    let mut ranked: Vec<(u8, Reach)> = host
        .addresses
        .iter()
        .map(|a| {
            let (rank, network) = if a.ip.is_private() {
                (0, "your local network")
            } else if is_tailnet(a.ip) {
                (1, "Tailscale")
            } else {
                (2, "a public address")
            };
            let label = format!("{network} ({})", a.interface);
            let address = format!("{}:{PORT}", a.ip);
            (rank, Reach { address, label })
        })
        .collect();
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked.into_iter().map(|(_, reach)| reach).collect()
}

/// The switch and the port, as the page draws them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct State {
    pub on: bool,
    /// Whether the port is open as far as skein can see: it is bound here and, in skein's own VM,
    /// the launcher passes it in. Under sbx and Incus the host's half cannot be seen from inside.
    pub open: bool,
    /// Why it is not open while the switch is on.
    pub problem: Option<String>,
    pub place: Place,
    /// What the person runs on the computer so that other machines get through, and what undoes it.
    pub command: Option<String>,
    pub undo: Option<String>,
    /// The addresses skein knows the computer by. Empty where it can only be typed.
    pub addresses: Vec<Reach>,
    /// The one the line carries unless another is picked: the last one used, or the first.
    pub address: Option<String>,
}

/// Where this process answers other machines, and why it does not, as the server holds them.
#[derive(Debug, Clone, Default)]
pub struct Listening {
    pub at: Option<std::net::SocketAddr>,
    pub problem: Option<String>,
}

/// The switch and the port now.
pub fn state(home: &Path, listening: &Listening) -> State {
    let on = is_on(home);
    let place = Place::here();
    let bound = listening.at.filter(|_| on);
    let mut open = bound.is_some();
    let mut problem = listening.problem.clone().filter(|_| on);
    // An address bound by name is the one other machines use, and no host has to pass it in.
    let named = bound.filter(|a| !a.ip().is_unspecified());
    let mut addresses = Vec::new();
    if let Some(a) = named {
        addresses.push(Reach {
            address: a.to_string(),
            label: "the address skein is set to answer at".into(),
        });
    } else if place == Place::Vm {
        let host = host_says(home);
        if bound.is_some() {
            open = host.as_ref().is_some_and(|h| h.open);
            problem = match &host {
                None => Some(
                    "The program that starts skein's VM on this computer is older than this skein \
                     and cannot open the port. Run skein-fleet update on this computer; it \
                     restarts the VM, so running boxes stop until it is back."
                        .into(),
                ),
                Some(h) if !h.open => Some(match &h.why {
                    Some(why) => format!("This computer could not open port {PORT}: {why}."),
                    None => format!("This computer has not opened port {PORT} yet."),
                }),
                _ => None,
            };
        }
        addresses = host.map(|h| reaches(&h)).unwrap_or_default();
    }
    let last = pair::own_address(home);
    let address = match addresses.first() {
        None => last,
        Some(first) => last
            .filter(|l| addresses.iter().any(|r| r.address == *l))
            .or_else(|| Some(first.address.clone())),
    };
    let (command, undo) = named.is_none().then(|| place.commands()).flatten().unzip();
    State {
        on,
        open,
        problem,
        place,
        command,
        undo,
        addresses,
        address,
    }
}

/// The addresses a paired machine is told this one is reached at ([`pair::Hello::reached_at`]):
/// the one the person picked first, then the rest. None while the port is not open.
pub fn reached_at(state: &State) -> Vec<String> {
    if !state.open {
        return Vec::new();
    }
    let mut all: Vec<String> = state.address.iter().cloned().collect();
    for r in &state.addresses {
        if !all.contains(&r.address) {
            all.push(r.address.clone());
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn listening(at: &str) -> Listening {
        Listening {
            at: Some(at.parse().unwrap()),
            problem: None,
        }
    }

    /// A home, and a machine around it that looks like `files` say.
    fn rig(files: &[(&str, &str)]) -> (TempDir, TempDir, EnvPins) {
        let (home, root) = (tempdir(), tempdir());
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        env.set("SKEIN_LXC_PROBE_ROOT", &root);
        (home, root, env)
    }

    const VM: &[(&str, &str)] = &[("usr/lib/skein/skein-cockpit", "")];

    fn host_answers(home: &Path, text: &str) {
        std::fs::write(pair::ensure_dir(home).unwrap().join(HOST), text).unwrap();
    }

    /// **In skein's own VM the port is open when the launcher says so, and its addresses are
    /// offered local network first; the one used last stays picked.** What would make it fail: `open` read from the
    /// bind alone, an address offered in the launcher's order, a launcher's reason dropped, or a
    /// missing answer read as open.
    #[test]
    fn in_the_vm_the_launcher_says_whether_the_port_is_open_and_where() {
        let _g = env_lock();
        let (home, _root, _env) = rig(VM);
        set(&home, true).unwrap();
        let bound = listening("0.0.0.0:7879");
        let none = state(&home, &bound);
        assert!(!none.open);
        assert!(none.problem.unwrap().contains("skein-fleet update"));

        host_answers(&home, r#"{"open":false,"why":"Address already in use"}"#);
        let shut = state(&home, &bound);
        assert!(!shut.open && reached_at(&shut).is_empty());
        assert_eq!(
            shut.problem.as_deref(),
            Some("This computer could not open port 7879: Address already in use.")
        );

        host_answers(
            &home,
            r#"{"open":true,"addresses":[{"interface":"en5","ip":"203.0.113.9"},
                {"interface":"utun4","ip":"100.101.1.2"},{"interface":"en0","ip":"192.168.1.20"}]}"#,
        );
        let open = state(&home, &bound);
        assert!(open.open && open.problem.is_none() && open.command.is_none());
        let shown: Vec<&str> = open.addresses.iter().map(|r| r.address.as_str()).collect();
        assert_eq!(
            shown,
            ["192.168.1.20:7879", "100.101.1.2:7879", "203.0.113.9:7879"]
        );
        assert_eq!(open.addresses[1].label, "Tailscale (utun4)");
        assert_eq!(open.address.as_deref(), Some("192.168.1.20:7879"));

        std::fs::write(at(&home, "address"), "100.101.1.2:7879").unwrap();
        assert_eq!(
            reached_at(&state(&home, &bound)),
            ["100.101.1.2:7879", "192.168.1.20:7879", "203.0.113.9:7879"]
        );
    }

    /// **Under sbx and Incus the page gives the host's one command and its undo, naming this fleet
    /// and this port only.** What would make it fail: another port or a loopback address in either
    /// line, or a line given in skein's own VM.
    #[test]
    fn sbx_and_incus_get_the_one_command_for_the_host() {
        let _g = env_lock();
        let (home, root, _env) = rig(&[]);
        std::fs::write(
            crate::state::home::config(&home),
            r#"{"fleet_sandbox":"skein-fleet"}"#,
        )
        .unwrap();
        set(&home, true).unwrap();
        let sbx = state(&home, &listening("0.0.0.0:7879"));
        assert_eq!(sbx.place, Place::Sbx);
        assert_eq!(
            sbx.command.as_deref(),
            Some("sbx ports skein-fleet --publish 0.0.0.0:7879:7879")
        );
        assert_eq!(
            sbx.undo.as_deref(),
            Some("sbx ports skein-fleet --unpublish 0.0.0.0:7879:7879")
        );
        assert!(sbx.addresses.is_empty() && sbx.address.is_none());

        std::fs::create_dir_all(root.join("dev/.lxc")).unwrap();
        let incus = state(&home, &listening("0.0.0.0:7879"));
        assert_eq!(incus.place, Place::Incus);
        let c = crate::place::incus_container();
        assert_eq!(
            incus.command.unwrap(),
            format!(
                "incus config device add {c} skein-machines proxy listen=tcp:0.0.0.0:7879 \
                 connect=tcp:127.0.0.1:7879"
            )
        );
        assert_eq!(
            incus.undo.unwrap(),
            format!("incus config device remove {c} skein-machines")
        );
    }

    /// **Off is off whatever is bound, and it withdraws the line that is open.** What would make it
    /// fail: `state` reading the listener without the switch, or `set` leaving the code, which
    /// would pair a machine the moment the switch came back.
    #[test]
    fn off_says_nothing_is_open_and_withdraws_the_line() {
        let _g = env_lock();
        let (home, _root, _env) = rig(&[]);
        let here = pair::Here {
            home: home.to_path_buf(),
            fleet_id: "fleet-aaaa".into(),
            machine: "mini-01".into(),
        };
        assert!(!is_on(&home), "on before anybody turned it on");
        set(&home, true).unwrap();
        pair::offer(&here, "127.0.0.1", 1_000).unwrap();
        assert!(at(&home, "offer.code").exists());
        let on = state(&home, &listening("127.0.0.1:7879"));
        assert_eq!(reached_at(&on), ["127.0.0.1:7879"]);
        set(&home, false).unwrap();
        assert!(!at(&home, "offer.code").exists(), "the line is still open");
        let off = state(&home, &listening("127.0.0.1:7879"));
        assert!(!off.on && !off.open && reached_at(&off).is_empty());
        set(&home, false).expect("off twice is off");
    }
}

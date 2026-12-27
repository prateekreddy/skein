//! Pairing two machines, once, with a code typed in both cockpits (SKEIN-1740,
//! `docs/designs/jobs-on-another-machine.md`, "Finding and trusting each other without a hub").
//!
//! # What crosses, and what never does
//!
//! The machine that offers (mini-01) makes a **pairing code**: twenty letters and digits, 100 bits
//! from the kernel, good for [`CODE_GOOD_FOR`] and for one pairing. The person reads it off that
//! cockpit and types it, with mini-01's address, into the other one (m3-max). The code never
//! crosses the network. m3-max sends a *proof* that it holds the code, an HMAC over its own fleet
//! id, name and a fresh nonce; mini-01 checks it, answers with a proof of its own over both sides'
//! nonces. The code is never on the wire, so somebody reading every byte between the two machines
//! does not learn it, and a forged answer is refused because it cannot carry mini-01's proof.
//!
//! A wrong proof counts against the code; [`WRONG_TRIES`] of them withdraw it, so the 100 bits are
//! not something a caller gets to search.
//!
//! # What the proofs bind: both certificates (SKEIN-1766)
//!
//! The machine port speaks TLS 1.3 only, each machine with a self-signed certificate of its own
//! ([`super::tls`]), and pairing is where each learns the other's. The joiner connects trusting
//! whatever certificate mini-01 presents and presents its own; both proofs then cover **both
//! fingerprints**, the joiner's as the joiner says it and mini-01's as the joiner saw it, and
//! mini-01 checks the join proof against the fingerprints *it* saw. So a machine in between, which
//! has to present its own certificate to each side, makes the two sides see different fingerprints,
//! and its relayed proof is refused as a wrong code; it cannot make a right one without the code.
//! Each side then pins the other's fingerprint in its [`Peer`], and every later request is mutual
//! TLS with both pins: m3-max trusts no certificate at mini-01's address but the pinned one, and
//! mini-01 serves its pinned routes only to a certificate one of its peers was pinned with.
//!
//! The design put mini-01's fingerprint in the code. Binding it into the proofs instead keeps the
//! code at 20 characters (a SHA-256 fingerprint is 52 more in this alphabet) and protects the same
//! thing: a fingerprint in the code stops a substituted certificate because the substitute cannot
//! match it, and a fingerprint under the proof stops it because the substitute cannot make the
//! proof. Both rest on the code being unguessable, and the code is 100 bits with five tries.
//!
//! # Where the records live
//!
//! Under `$SKEIN_HOME/private/machine`, beside every other credential skein keeps: a box has
//! `~/.skein/repos` and `~/.skein/boxes` bound into it and not `~/.skein` itself
//! (`src/apiauth.rs`), so no box reads one. A pairing keeps no secret of its own: what a peer is
//! known by afterwards is the certificate it paired with. The open code is written by
//! [`crate::secret::write`], the one credential writer. A whole-skein move leaves the directory
//! behind (`crate::volume`'s plan counts all of `private/` out): a pairing is between two
//! installations, and the peer pairs again.

use super::call::{Link, Open, Route, Who};
use super::tls::Pin;
use crate::secret::Secret;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a pairing code may be used for, from when it is shown.
pub const CODE_GOOD_FOR: Duration = Duration::from_secs(10 * 60);

/// Wrong proofs a code survives. The next one withdraws it, and a new code has to be made.
pub const WRONG_TRIES: u32 = 5;

/// The machine port's number when an address names none. Chosen, beside the cockpit's 7878, and
/// not measured against anything: SKEIN-1741 publishes the port and may move it.
pub const DEFAULT_PORT: u16 = 7879;

/// The machine port's pairing route, the one a certificate nobody has pinned yet may call.
pub const PAIR_PATH: &str = "/machine/pair";

/// The machine port's first pinned route: a paired machine tells the other its status and is
/// answered with the other's, over both pins (SKEIN-1741). Every later machine route is served
/// beside it.
pub const HELLO_PATH: &str = "/machine/hello";

/// Crockford's base 32: no I, L, O or U, so a code read aloud or off a screen cannot be mistyped
/// into another valid one by those letters.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LEN: usize = 20;

/// Every HMAC input starts with this, so a proof made for one purpose is never valid for another.
const DOMAIN: &[u8] = b"skein-pair-v1";

/// A route that asks one small thing of the machine port and is answered at once.
const fn small(path: &'static str, who: Who) -> Route {
    Route {
        path,
        who,
        asks: Some(64 << 10),
        wait: Duration::from_secs(15),
        answers: 64 << 10,
    }
}
pub static PAIR: Route = small(PAIR_PATH, Who::Anyone);
pub static HELLO: Route = small(HELLO_PATH, Who::Paired);
pub static FORGET: Route = small(FORGET_PATH, Who::Paired);

/// This machine, as a pairing names it.
#[derive(Debug, Clone)]
pub struct Here {
    pub home: PathBuf,
    pub fleet_id: String,
    pub machine: String,
}

impl Here {
    /// This machine now: its home, its fleet's id (minted if it has none, since that id is what a
    /// paired machine knows it by) and the name the take-over page shows.
    pub fn now() -> Result<Here, String> {
        Ok(Here {
            home: crate::config::skein_home(),
            fleet_id: crate::fence::fleet_id_minted()?,
            machine: crate::fence::machine_name(),
        })
    }
}

/// A paired machine, as recorded. No secret is in it, so this can be served and logged as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    pub fleet_id: String,
    /// The name it gives itself: the one it paired with, or the one it has said since ([`now_called`]).
    pub name: String,
    /// The names it had here before that, the latest last: a job or a move sent under one goes on
    /// finding it ([`super::call::peer_named`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier_names: Vec<String>,
    /// Where this machine reaches it, when it is known. The machine that offered is known by the
    /// line that was pasted; the one that joined, by the first of the addresses it says it is
    /// reached at that answered with its certificate ([`find_way`]).
    pub address: Option<String>,
    /// The first address it was reached at, once [`find_way`] has put another in its place: the one
    /// a person gave may be a name or a forwarded port that the machine itself does not know of, so
    /// it is tried again beside those the machine says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_address: Option<String>,
    /// Unix seconds.
    pub paired_at: u64,
    /// SHA-256 of the certificate it paired with, hex: the only certificate this machine trusts
    /// from it (SKEIN-1766).
    pub fingerprint: String,
    /// How it is reached when that is through SSH (SKEIN-1752, [`super::tunnel`]): then
    /// [`Peer::address`] is the route as the person typed it, for the page, and this is what is
    /// used. Absent for a machine reached at its address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<super::tunnel::Route>,
}

/// Where this machine connects to reach `peer`: the near end of its tunnel when it is reached
/// through SSH, or its address. Every route to a peer goes through this, so a peer reached through
/// SSH is never dialled at the `ssh://` text its record shows.
pub fn reach_of(peer: &Peer) -> Result<Address, String> {
    if let Some(route) = &peer.ssh {
        return Ok(route.reach());
    }
    let address = peer.address.as_deref().ok_or_else(|| {
        format!(
            "this machine cannot reach {}, which only reaches this one: turn on \"Let my other \
             machines reach this skein\" there, in Settings, Other machines",
            peer.name
        )
    })?;
    parse_address(address)
}

/// How the person said to reach the machine they are pairing with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Way {
    /// At its address.
    Direct(Address),
    /// Through SSH, with the tunnel's near end already placed ([`super::tunnel::with_near_end`]).
    Ssh(super::tunnel::Route),
}

impl Way {
    /// Read what was typed in the address field: an SSH destination, or an address.
    pub fn typed(home: &Path, typed: &str) -> Result<Way, String> {
        match super::tunnel::parse(typed) {
            Some(route) => Ok(Way::Ssh(super::tunnel::with_near_end(home, route?))),
            None => Ok(Way::Direct(parse_address(typed)?)),
        }
    }

    /// Where this machine connects.
    pub fn reach(&self) -> Address {
        match self {
            Way::Direct(at) => at.clone(),
            Way::Ssh(route) => route.reach(),
        }
    }
}

/// Does a skein machine port finish a TLS handshake at `at`, presenting `pin` when one is given?
/// Nothing is sent; the connection is dropped once the handshake is done. What a tunnel's
/// up-detection asks ([`super::tunnel::up`]), since only a machine port can finish it.
pub fn answers_at(home: &Path, at: &Address, pin: Option<String>) -> Result<(), String> {
    let pin = pin.map_or(Pin::Learn, Pin::Exactly);
    Open::to(&identity(home)?, at, pin).map(|_| ())
}

/// The two certificates a pairing binds, by fingerprint: the offering machine's, as the joiner saw
/// it, and the joining machine's, as the offerer saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprints {
    pub offerer: String,
    pub joiner: String,
}

/// What a machine says about itself on [`HELLO_PATH`], both ways (SKEIN-1741): the caller sends
/// its own in the request and the answer is the other's, so a machine that has no address for its
/// peer still hears from it whenever the peer asks. The design's status: who it is, the protocol it
/// speaks, its architecture, its cores and those free now, and its two switches.
///
/// Every field past the first two has a default, so an answer from a skein that sends fewer reads
/// as protocol 0, which is not [`PROTOCOL`], and the page says that machine runs a different skein
/// rather than drawing zeros as its status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub fleet_id: String,
    pub machine: String,
    #[serde(default)]
    pub protocol: u32,
    /// `std::env::consts::ARCH`.
    #[serde(default)]
    pub arch: String,
    /// The cores its heavy-work queue grants from (`jobs::limits`).
    #[serde(default)]
    pub cores: u32,
    /// What a waiting job could start with there now, from its queue's last tick; `None` when its
    /// queue has not ticked recently, which is not the same as none free.
    #[serde(default)]
    pub cores_free: Option<u32>,
    #[serde(default)]
    pub holds_repos: bool,
    #[serde(default)]
    pub takes_jobs: bool,
    /// Whether its own switch lets other machines reach it ([`super::letin`]).
    #[serde(default)]
    pub lets_in: bool,
    /// Where it says it is reached while they can. The machine it says this to tries each, trusting
    /// only the certificate it paired with ([`find_way`]).
    #[serde(default)]
    pub reached_at: Vec<String>,
}

/// The machine routes' protocol. One number, and no older one is spoken: two machines on different
/// numbers see each other's rows and can forget each other, and no job or repo crosses between
/// them ([`Who::SameSkein`]). Each request and each answer says it in [`PROTOCOL_HEADER`].
pub const PROTOCOL: u32 = 5;

/// The header that carries [`PROTOCOL`].
pub const PROTOCOL_HEADER: &str = "x-skein-protocol";

/// What is said when the machine `named` was asked by one that speaks another [`PROTOCOL`]:
/// `asked` and `asking` are what each speaks, 0 when it does not say.
pub fn other_protocol(named: &str, asked: u32, asking: u32) -> String {
    let older = match asked < asking {
        true => named,
        false => "the machine asking it",
    };
    format!(
        "{named} runs a different skein from the machine asking it, so no job or repo goes between \
         them until skein is updated on {older} too"
    )
}

/// The machine port's route a paired machine calls when it forgets this one (SKEIN-1777), pinned
/// like [`HELLO_PATH`]: the certificate that calls is the peer that forgot.
pub const FORGET_PATH: &str = "/machine/forget";

/// A code just made.
pub struct Offered {
    pub code: Secret,
    /// Unix seconds.
    pub expires_at: u64,
    /// The address the person said other machines reach this one at, as it will be typed there.
    pub address: String,
}

impl Offered {
    /// The line the person pastes into the other cockpit: where this machine is reached, and the
    /// code. No certificate is in it, because the proofs bind both ([the module's text](self)).
    pub fn line_for_the_page(&self) -> String {
        format!("{LINE}{}/{}", self.address, self.code_for_the_page())
    }

    /// The code in groups of four, for the page. The person carries it to the other cockpit, in the
    /// line or by hand; this is the one place it leaves the type.
    pub fn code_for_the_page(&self) -> String {
        grouped(self.code.expose())
    }
}

/// What the joining machine sends to the machine port.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asked {
    pub fleet_id: String,
    pub machine: String,
    /// 32 bytes, hex.
    pub nonce: String,
    /// HMAC-SHA256 under the code, hex.
    pub proof: String,
}

/// What the offering machine answers when the proof is right.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Answer {
    pub fleet_id: String,
    pub machine: String,
    pub nonce: String,
    pub proof: String,
}

/// Why the machine port refused a pairing.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The request is not one this protocol sends.
    Malformed(String),
    /// No code is open here, it expired, it was withdrawn, or the proof is not for it. One answer
    /// for all of them: which one it was is worth something to a guesser and nothing to a person.
    NotThisCode,
    /// The caller is this machine's own fleet.
    Itself,
    /// Another machine paired here has the caller's name; in words, for the page there.
    NameTaken(String),
    /// This machine could not read or write its own records.
    Failed(String),
}

impl Refusal {
    pub fn status(&self) -> u16 {
        match self {
            Refusal::Malformed(_) => 400,
            Refusal::NotThisCode => 403,
            Refusal::Itself => 409,
            Refusal::NameTaken(_) => 422,
            Refusal::Failed(_) => 500,
        }
    }

    pub fn said(&self) -> String {
        match self {
            Refusal::Malformed(why) => why.clone(),
            Refusal::NotThisCode => "that pairing code is not open on this machine".to_string(),
            Refusal::Itself => "a machine cannot pair with its own fleet".to_string(),
            Refusal::NameTaken(why) | Refusal::Failed(why) => why.clone(),
        }
    }
}

/// Where a peer is reached: a host (an IP address or a name) and the machine port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub host: String,
    pub port: u16,
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

const ADDRESS_HELP: &str = "Give the address other machines reach it at: an IP address such as \
                            192.168.1.20, or a name your network resolves, with :port if it is not \
                            7879.";

/// Read an address as a person types it: `192.168.1.20`, `mini-01.lan`, `fd00::2`, any of them
/// with `:port` (`[fd00::2]:7879` for IPv6). No scheme and no path: this is a machine, not a URL.
pub fn parse_address(typed: &str) -> Result<Address, String> {
    let typed = typed.trim();
    if typed.is_empty() || typed.contains("://") || typed.contains('/') || typed.contains(' ') {
        return Err(ADDRESS_HELP.to_string());
    }
    let port_of = |p: &str| -> Result<u16, String> {
        p.parse::<u16>()
            .ok()
            .filter(|n| *n != 0)
            .ok_or_else(|| format!("{p} is not a port number. {ADDRESS_HELP}"))
    };
    let (host, port) = if let Some(rest) = typed.strip_prefix('[') {
        let (inside, after) = rest
            .split_once(']')
            .ok_or_else(|| ADDRESS_HELP.to_string())?;
        let port = match after {
            "" => DEFAULT_PORT,
            p => port_of(
                p.strip_prefix(':')
                    .ok_or_else(|| ADDRESS_HELP.to_string())?,
            )?,
        };
        (inside.to_string(), port)
    } else if typed.parse::<std::net::Ipv6Addr>().is_ok() {
        (typed.to_string(), DEFAULT_PORT)
    } else if let Some((h, p)) = typed.rsplit_once(':') {
        (h.to_string(), port_of(p)?)
    } else {
        (typed.to_string(), DEFAULT_PORT)
    };
    let ip = host.parse::<std::net::IpAddr>().is_ok();
    if !ip && !is_name(&host) {
        return Err(format!(
            "{host} is not an IP address or a name. {ADDRESS_HELP}"
        ));
    }
    if host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err() {
        return Err(ADDRESS_HELP.to_string());
    }
    Ok(Address {
        host: host.to_ascii_lowercase(),
        port,
    })
}

fn is_name(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// What a line made by [`Offered::line_for_the_page`] starts with.
pub const LINE: &str = "skein-pair://";

/// Read a pasted line: the other machine's address and its code.
pub fn parse_line(pasted: &str) -> Result<(String, String), String> {
    let not = || {
        "That is not a line from another skein. On the other machine, open Settings, Other \
         machines, and copy the whole line it shows; it starts with skein-pair://."
            .to_string()
    };
    let rest = pasted.trim().strip_prefix(LINE).ok_or_else(not)?;
    let (address, code) = rest.split_once('/').ok_or_else(not)?;
    let address = parse_address(address).map_err(|_| not())?;
    normalise_code(code).map_err(|_| not())?;
    Ok((address.to_string(), code.trim().to_string()))
}

/// A code as typed, made comparable: case and dashes and spaces ignored, and the letters Crockford
/// reads as digits read as them.
pub fn normalise_code(typed: &str) -> Result<Secret, String> {
    let mut code = String::with_capacity(CODE_LEN);
    for c in typed.chars() {
        let c = match c.to_ascii_uppercase() {
            '-' | ' ' => continue,
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        if !ALPHABET.contains(&(c as u8)) || !c.is_ascii() {
            return Err(bad_code());
        }
        code.push(c);
    }
    if code.len() != CODE_LEN {
        return Err(bad_code());
    }
    Ok(Secret::new(code))
}

fn bad_code() -> String {
    "A pairing code is 20 letters and digits in groups of four, as the other machine shows it under \
     Settings, Other machines."
        .to_string()
}

fn grouped(code: &str) -> String {
    code.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

// ------------------------------------------------------------------------------------------------
// The records.
// ------------------------------------------------------------------------------------------------

fn dir(home: &Path) -> PathBuf {
    crate::state::home::machine(home)
}

pub(super) fn ensure_dir(home: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = dir(home);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("making {}: {e}", dir.display()))?;
    Ok(dir)
}

fn locked<T>(home: &Path, f: impl FnOnce(&Path) -> Result<T, String>) -> Result<T, String> {
    let dir = ensure_dir(home)?;
    crate::state::locks::hold(&crate::state::locks::machine(home), || f(&dir))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OfferRecord {
    expires_at: u64,
    address: String,
    #[serde(default)]
    wrong: u32,
}

fn offer_code_path(dir: &Path) -> PathBuf {
    dir.join("offer.code")
}

fn offer_path(dir: &Path) -> PathBuf {
    dir.join("offer.json")
}

fn peers_path(dir: &Path) -> PathBuf {
    dir.join("peers.json")
}

/// Where this machine said it is reached, the last time it offered a code.
fn own_address_path(dir: &Path) -> PathBuf {
    dir.join("address")
}

fn withdraw(dir: &Path) {
    let _ = std::fs::remove_file(offer_code_path(dir));
    let _ = std::fs::remove_file(offer_path(dir));
}

/// Close the code this machine has open, if any.
pub fn withdraw_offer(home: &Path) -> Result<(), String> {
    if !offer_code_path(&dir(home)).exists() {
        return Ok(());
    }
    locked(home, |dir| {
        withdraw(dir);
        Ok(())
    })
}

/// Where the person last said this machine is reached, if they have.
pub fn own_address(home: &Path) -> Option<String> {
    let said = std::fs::read_to_string(own_address_path(&dir(home))).ok()?;
    parse_address(&said).ok().map(|a| a.to_string())
}

fn read_offer(dir: &Path) -> Option<(OfferRecord, Secret)> {
    let record: OfferRecord =
        serde_json::from_str(&std::fs::read_to_string(offer_path(dir)).ok()?).ok()?;
    let code = std::fs::read_to_string(offer_code_path(dir)).ok()?;
    Some((record, Secret::new(code)))
}

fn write_json<T: Serialize>(dir: &Path, path: &Path, value: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    crate::util::write_atomic(path, dir, text.as_bytes())
}

/// The pairings, for a reader: none while the record cannot be read, so nobody is let in by it.
/// What changes them goes through `state::locks::update_json`, which refuses such a file.
fn read_peers(dir: &Path) -> Vec<Peer> {
    crate::util::read_json_or_why(&peers_path(dir))
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// The most [`Peer::earlier_names`] keeps.
const EARLIER_NAMES: usize = 8;

impl Peer {
    /// Take `name` for its own, and keep the one it had.
    fn rename(&mut self, name: &str) {
        if self.name == name {
            return;
        }
        let had = std::mem::replace(&mut self.name, name.to_string());
        self.earlier_names.retain(|n| *n != had && n != name);
        self.earlier_names.push(had);
        let over = self.earlier_names.len().saturating_sub(EARLIER_NAMES);
        self.earlier_names.drain(..over);
    }
}

/// The machine paired as `fleet_id` says it is called `name`: it is, from now on, here too. It keeps
/// the name it has while another paired machine has that one, since a job or a repo is sent to a
/// machine by its name, and while `name` is not one a machine can have.
pub fn now_called(home: &Path, fleet_id: &str, name: &str) -> Result<(), String> {
    let news = |peers: &[Peer]| {
        peers
            .iter()
            .any(|p| p.fleet_id == fleet_id && p.name != name)
    };
    if !news(&read_peers(&dir(home))) || crate::fence::machine_name_problem(name).is_some() {
        return Ok(());
    }
    locked(home, |dir| {
        if name_taken(dir, fleet_id, name) {
            return Ok(());
        }
        crate::state::locks::update_json(&peers_path(dir), |peers: &mut Vec<Peer>| {
            if let Some(peer) = peers.iter_mut().find(|p| p.fleet_id == fleet_id) {
                peer.rename(name);
            }
            Ok(())
        })
    })
}

/// Refuse while the pairings on record cannot be read: a new one could not be added to them. Asked
/// before a code is made or an address called, so neither machine records half a pairing.
fn may_record(dir: &Path) -> Result<(), String> {
    crate::state::locks::read_to_change::<Vec<Peer>>(&peers_path(dir)).map(drop)
}

/// Record `peer`, replacing any earlier pairing with the same fleet. Refuses, changing nothing,
/// while the pairings on record cannot be read.
fn record(dir: &Path, peer: Peer) -> Result<(), String> {
    let fleet_id = peer.fleet_id.clone();
    crate::state::locks::update_json(&peers_path(dir), |peers: &mut Vec<Peer>| {
        // In its place, since of two machines of one name the first is the one the bare name means
        // ([`told_apart`]).
        match peers.iter_mut().find(|p| p.fleet_id == peer.fleet_id) {
            Some(before) => {
                before.rename(&peer.name);
                let earlier_names = std::mem::take(&mut before.earlier_names);
                *before = Peer {
                    earlier_names,
                    ..peer
                };
            }
            None => peers.push(peer),
        }
        Ok(())
    })?;
    // Paired again: a note that this fleet forgot this machine is over. The pairing is made by now,
    // so notes that cannot be read are said and left, and it stands.
    let noted = crate::state::locks::read_to_change::<Vec<ForgottenBy>>(&notes_path(dir))
        .map(|notes| notes.iter().any(|n| n.fleet_id == fleet_id));
    let dropped = match noted {
        Ok(true) => change_notes(dir, |notes| notes.retain(|n| n.fleet_id != fleet_id)),
        said => said.map(drop),
    };
    if let Err(why) = dropped {
        eprintln!("skein: {fleet_id} is paired again, but the note that it forgot this machine may still be shown: {why}");
    }
    Ok(())
}

/// The machines this one is paired with, each under a name of its own ([`told_apart`]).
pub fn peers(home: &Path) -> Vec<Peer> {
    peers_or_why(home).unwrap_or_default()
}

/// [`peers`], or why they cannot be read: for a caller that would take a machine it does not find
/// for one that is not paired.
pub fn peers_or_why(home: &Path) -> Result<Vec<Peer>, String> {
    let read = crate::util::read_json_or_why(&peers_path(&dir(home)))?;
    Ok(told_apart(read.unwrap_or_default()))
}

/// `peers` with a name each: two paired under one name before that was refused ([`name_taken`]) are
/// told apart, the first by the name it paired with, which goes on meaning it, and any other by
/// [`with_its_fleet`] (SKEIN-2142).
fn told_apart(mut peers: Vec<Peer>) -> Vec<Peer> {
    for i in 1..peers.len() {
        let (before, rest) = peers.split_at_mut(i);
        if before
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&rest[0].name))
        {
            rest[0].name = with_its_fleet(&rest[0].name, &rest[0].fleet_id);
        }
    }
    peers
}

/// The name of a machine whose own another paired machine has: with the start of its fleet's id.
pub(super) fn with_its_fleet(name: &str, fleet_id: &str) -> String {
    let short: String = fleet_id.chars().take(8).collect();
    format!("{name}-{short}")
}

/// Whether a machine already paired, other than `fleet_id` itself, is called `name`: asked before a
/// pairing is recorded, since a job or a repo is sent to a machine by its name.
fn name_taken(dir: &Path, fleet_id: &str, name: &str) -> bool {
    let all = read_peers(dir);
    // Paired already under this very name, before that was refused: pairing again changes nothing.
    !all.iter().any(|p| p.fleet_id == fleet_id && p.name == name)
        && all
            .iter()
            .any(|p| p.fleet_id != fleet_id && p.name.eq_ignore_ascii_case(name))
}

/// Why [`peers`] cannot be read, and `None` when they can, none at all included: the page says
/// it where they are listed, since [`peers`] reads as none.
pub fn peers_unread(home: &Path) -> Option<crate::state::locks::Unread> {
    let why = peers_or_why(home).err()?;
    Some(crate::state::locks::Unread {
        says: format!(
            "skein cannot read which machines are paired with this one ({why}). Until it can, \
             none of them is let in, and nothing is sent to one from here"
        ),
        fix: "make that file readable by the user skein runs as, or if its contents are damaged, \
              repair them or put back a copy. skein reads it again by itself, with no restart. \
              Deleting it ends every pairing here, and each would have to be made again"
            .into(),
    })
}

/// Remove the secrets skein used to keep beside each pairing, `private/machine/pair/` with a file
/// per peer (SKEIN-2096), and answer what to tell the log. Nothing ever read them, so the pairings
/// stand, also with a machine that still keeps its half. `None` once there are none.
pub fn remove_old_secrets(home: &Path) -> Option<String> {
    let old = dir(home).join("pair");
    match std::fs::remove_dir_all(&old) {
        Ok(()) => Some(format!(
            "{} held secrets nothing used, and was removed; the machines paired with this one stay \
             paired",
            old.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(format!(
            "{} holds secrets nothing uses and could not be removed ({e}); it is tried again at the \
             next start",
            old.display()
        )),
    }
}

/// Whether the other machine was told it was forgotten (SKEIN-1777), as [`forget`] found out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "told", content = "why", rename_all = "snake_case")]
pub enum Told {
    /// It answered the notice, and has removed its record of this machine.
    Yes,
    /// It answered that it had no record of this machine already: it forgot this one first.
    Already,
    /// This machine does not know where it is reached (`Peer::address` is `None`: it joined with
    /// a code made here and has never made one itself), so nothing could be sent. It still finds
    /// out: it has this machine's address, since it typed it to pair, and the next time it looks
    /// for this one ([`super::look`]) this machine refuses its certificate, and it forgets this one
    /// then and says so on its own Settings, Other machines.
    NoAddress,
    /// It could not be reached, or did not answer as a machine port does; the sentence says which.
    /// It keeps its record until it next reaches this machine, when it is refused and forgets this
    /// one as [`Told::NoAddress`] says, or until it is forgotten there by hand.
    Unreachable(String),
}

/// A machine forgotten here, and whether it was told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forgot {
    pub peer: Peer,
    pub told: Told,
    /// For a machine reached through SSH, what came of ending its tunnel (SKEIN-1794).
    pub tunnel: Option<super::tunnel::Closed>,
}

/// Forget the machine paired as `fleet_id` (SKEIN-1767), and tell it (SKEIN-1777). `Ok(None)` when
/// no record here names that fleet.
///
/// **Forgotten here first, then told, best-effort.** The notice is sent from the record as it was,
/// after the record is gone, so whatever it meets, unreachable included, the pairing is already
/// forgotten here and Forget works with the other machine switched off. The other order has a
/// window in which the other machine has forgotten this one and this one still lists it, and a
/// look at it then ([`super::look::look_once`]) is refused and would note that *it* forgot *this*
/// machine. The notice crosses the machine port like every other machine request: mutual TLS, this machine's
/// key against the certificate the other pinned, so it is acted on only from the machine that
/// paired, and no secret is on the wire. What happens when it cannot be sent is [`Told`]'s.
///
/// **A machine reached through SSH has its tunnel ended after the notice**, which travels through
/// it: the warden ends the `ssh` if it can, and otherwise the answer carries the line for the
/// person (`super::tunnel::close`). Before that, the `ssh` went on running with nothing to carry.
///
/// What a pairing's going does to the work that rides on it is the design's (`docs/designs/
/// jobs-on-another-machine.md`): the visiting box "is removed with its pairing". `machine` does not
/// reach those, so nothing calls this but the server's one end of a pairing (`end_pairing` in
/// `src/bin/skein-server/pairing.rs`), which removes them too.
pub fn forget(home: &Path, fleet_id: &str) -> Result<Option<Forgot>, String> {
    if !fleet_id_ok(fleet_id) {
        return Ok(None);
    }
    let called = peers(home).into_iter().find(|p| p.fleet_id == fleet_id);
    let Some(mut peer) = forget_here(home, fleet_id)? else {
        return Ok(None);
    };
    peer.name = called.map_or(peer.name, |p| p.name);
    let told = tell_forgotten(home, &peer);
    // Then the tunnel, which the notice above travelled through: closed first, the other machine
    // would only ever hear it was forgotten when it next looked (SKEIN-1794).
    let tunnel = peer
        .ssh
        .as_ref()
        .map(|route| super::tunnel::close(home, route, &peer.name));
    Ok(Some(Forgot { peer, told, tunnel }))
}

/// This side's half of a forget: the record goes, under the pairing lock, and the machine it names
/// is answered as unpaired from then on.
fn forget_here(home: &Path, fleet_id: &str) -> Result<Option<Peer>, String> {
    if !fleet_id_ok(fleet_id) {
        return Ok(None);
    }
    locked(home, |dir| forget_in(dir, fleet_id))
}

fn forget_in(dir: &Path, fleet_id: &str) -> Result<Option<Peer>, String> {
    // A record that cannot be read is an error, never "not paired", and the person can forget it
    // again once it is mended.
    crate::state::locks::update_json(&peers_path(dir), |peers: &mut Vec<Peer>| {
        let at = peers.iter().position(|p| p.fleet_id == fleet_id);
        Ok(at.map(|at| peers.remove(at)))
    })
}

/// Send `peer` the notice that this machine forgets it, over both pins.
fn tell_forgotten(home: &Path, peer: &Peer) -> Told {
    if peer.ssh.is_none() && peer.address.is_none() {
        return Told::NoAddress;
    }
    match Link::to(home, peer).ask(&FORGET, &serde_json::json!({})) {
        Ok(r) if r.status == 200 => Told::Yes,
        Ok(r) if r.status == 403 => Told::Already,
        Ok(r) => Told::Unreachable(format!(
            "{} refused the notice ({}): {}",
            peer.address.as_deref().unwrap_or_default(),
            r.status,
            r.said()
        )),
        Err(why) => Told::Unreachable(why),
    }
}

/// A machine that forgot this one, as this one was told or found out (SKEIN-1777): what the Fleet
/// page says in place of its row, until the two pair again or the person dismisses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgottenBy {
    pub fleet_id: String,
    /// The name it paired under.
    pub name: String,
    /// Unix seconds: when this machine learned it.
    pub at: u64,
}

fn notes_path(dir: &Path) -> PathBuf {
    dir.join("forgotten-by.json")
}

fn read_notes(dir: &Path) -> Vec<ForgottenBy> {
    crate::util::read_json_or_why(&notes_path(dir))
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Change the notes, refusing over a file that cannot be read.
fn change_notes<T>(dir: &Path, f: impl FnOnce(&mut Vec<ForgottenBy>) -> T) -> Result<T, String> {
    crate::state::locks::update_json(&notes_path(dir), |notes| Ok(f(notes)))
}

/// The machines that forgot this one, oldest first.
pub fn forgotten_by(home: &Path) -> Vec<ForgottenBy> {
    read_notes(&dir(home))
}

/// `peer` forgot this machine: its record goes here too, and a note says so. Under one
/// hold of the pairing lock, so the page never shows the peer both paired and gone. `Ok(None)` when
/// no record here names it any more (forgotten here already, or paired again since).
pub fn was_forgotten_by(home: &Path, peer: &Peer, now: u64) -> Result<Option<ForgottenBy>, String> {
    if !fleet_id_ok(&peer.fleet_id) {
        return Ok(None);
    }
    locked(home, |dir| {
        // Only the record the caller was judged by: a pairing made again since has another
        // certificate, and is not what forgot this machine.
        let still = read_peers(dir)
            .into_iter()
            .any(|p| p.fleet_id == peer.fleet_id && p.fingerprint == peer.fingerprint);
        if !still {
            return Ok(None);
        }
        let Some(gone) = forget_in(dir, &peer.fleet_id)? else {
            return Ok(None);
        };
        let note = ForgottenBy {
            fleet_id: gone.fleet_id,
            name: peer.name.clone(),
            at: now,
        };
        // The pairing is over by now, so a note that cannot be kept is said and that stands.
        if let Err(why) = change_notes(dir, |notes| {
            notes.retain(|n| n.fleet_id != note.fleet_id);
            notes.push(note.clone());
        }) {
            eprintln!(
                "skein: {} forgot this machine, and its page will not say so: {why}",
                note.name
            );
        }
        Ok(Some(note))
    })
}

/// The person has read that `fleet_id` forgot this machine: the note goes. `Ok(None)` when there
/// is none.
pub fn dismiss(home: &Path, fleet_id: &str) -> Result<Option<ForgottenBy>, String> {
    if !fleet_id_ok(fleet_id) {
        return Ok(None);
    }
    locked(home, |dir| {
        change_notes(dir, |notes| {
            let at = notes.iter().position(|n| n.fleet_id == fleet_id);
            at.map(|at| notes.remove(at))
        })
    })
}

// ------------------------------------------------------------------------------------------------
// The two halves.
// ------------------------------------------------------------------------------------------------

/// Open a pairing code on this machine, replacing any code still open. `address` is where the
/// person says other machines reach this one, kept so the page can say exactly what to type there.
pub fn offer(here: &Here, address: &str, now: u64) -> Result<Offered, String> {
    let address = parse_address(address)?.to_string();
    let code = Secret::new(random_code()?);
    let expires_at = now + CODE_GOOD_FOR.as_secs();
    locked(&here.home, |dir| {
        may_record(dir)?;
        withdraw(dir);
        crate::secret::write(&offer_code_path(dir), &code)?;
        write_json(
            dir,
            &offer_path(dir),
            &OfferRecord {
                expires_at,
                address: address.clone(),
                wrong: 0,
            },
        )?;
        crate::util::write_atomic(&own_address_path(dir), dir, address.as_bytes())
    })?;
    Ok(Offered {
        code,
        expires_at,
        address,
    })
}

/// The machine port's half: check a joining machine's proof against the open code and, when it
/// holds, record the pairing and answer with this machine's proof.
///
/// `seen` is what the TLS handshake showed: this machine's own certificate and the caller's. The
/// proof is checked against those, never against anything the caller says about them.
pub fn answer(
    here: &Here,
    asked: &Asked,
    seen: &Fingerprints,
    now: u64,
) -> Result<Answer, Refusal> {
    if !fleet_id_ok(&asked.fleet_id) {
        return Err(Refusal::Malformed("fleet_id is not a fleet id".into()));
    }
    if let Some(why) = crate::fence::machine_name_problem(&asked.machine) {
        return Err(Refusal::Malformed(why));
    }
    if !is_hex32(&asked.nonce) || !is_hex32(&asked.proof) {
        return Err(Refusal::Malformed(
            "nonce and proof are 32 bytes of hex".into(),
        ));
    }
    if asked.fleet_id == here.fleet_id {
        return Err(Refusal::Itself);
    }
    let outcome = locked(&here.home, |dir| {
        let Some((mut offer, code)) = read_offer(dir) else {
            return Ok(Err(Refusal::NotThisCode));
        };
        if now >= offer.expires_at {
            withdraw(dir);
            return Ok(Err(Refusal::NotThisCode));
        }
        let expected = Secret::new(join_proof(
            &code,
            &asked.fleet_id,
            &asked.machine,
            &asked.nonce,
            seen,
        ));
        if !expected.same(&asked.proof.to_ascii_lowercase()) {
            offer.wrong += 1;
            if offer.wrong >= WRONG_TRIES {
                withdraw(dir);
            } else {
                write_json(dir, &offer_path(dir), &offer)?;
            }
            return Ok(Err(Refusal::NotThisCode));
        }
        may_record(dir)?;
        // The code stays open, so the same line works once that machine has another name.
        if name_taken(dir, &asked.fleet_id, &asked.machine) {
            return Ok(Err(Refusal::NameTaken(format!(
                "{} is already paired with another machine called {}, and could not tell the two \
                 apart. Nothing was paired. Give this machine another name on its Fleet page, or \
                 forget that one there if it is gone, then pair again; the same line works until \
                 it runs out",
                here.machine, asked.machine
            ))));
        }
        // One pairing per code: it is gone before anything is recorded, so a second caller with the
        // same proof finds nothing open.
        withdraw(dir);
        let ours = random_hex32()?;
        let theirs = asked.nonce.to_ascii_lowercase();
        let proof = accept_proof(&code, here, &asked.fleet_id, &theirs, &ours, seen);
        // Pairing again says nothing about how that machine is reached, so what is known stays.
        let before = read_peers(dir)
            .into_iter()
            .find(|p| p.fleet_id == asked.fleet_id);
        let (address, first_address, ssh) = before
            .map(|p| (p.address, p.first_address, p.ssh))
            .unwrap_or_default();
        record(
            dir,
            Peer {
                fleet_id: asked.fleet_id.clone(),
                name: asked.machine.clone(),
                earlier_names: Vec::new(),
                address,
                first_address,
                paired_at: now,
                fingerprint: seen.joiner.clone(),
                ssh,
            },
        )?;
        Ok(Ok(Answer {
            fleet_id: here.fleet_id.clone(),
            machine: here.machine.clone(),
            nonce: ours,
            proof,
        }))
    });
    match outcome {
        Ok(answered) => answered,
        Err(why) => Err(Refusal::Failed(why)),
    }
}

/// The cockpit's half on the joining machine: connect to the machine at `address` over TLS,
/// send a proof of `typed` bound to both certificates, check its answer, and record the pairing
/// with its certificate pinned.
pub fn join(here: &Here, address: &str, typed: &str, now: u64) -> Result<Peer, String> {
    let way = Way::typed(&here.home, address)?;
    let code = normalise_code(typed)?;
    may_record(&dir(&here.home))?;
    let at = way.reach();
    let id = identity(&here.home)?;
    let mut open = Open::to(&id, &at, Pin::Learn)?;
    let seen = Fingerprints {
        offerer: open.theirs.clone(),
        joiner: id.fingerprint.clone(),
    };
    let nonce = random_hex32()?;
    let asked = Asked {
        fleet_id: here.fleet_id.clone(),
        machine: here.machine.clone(),
        proof: join_proof(&code, &here.fleet_id, &here.machine, &nonce, &seen),
        nonce: nonce.clone(),
    };
    let body = serde_json::to_vec(&asked).map_err(|e| e.to_string())?;
    let (reply, _) = open.send(
        &PAIR,
        body.len() as u64,
        &mut |w| w.write_all(&body),
        &mut || Ok(()),
    )?;
    match reply.status {
        200 => {}
        403 => {
            return Err(format!(
            "{at} did not take that line: it was used already, it is more than ten minutes old, \
                 or a newer one was made. Make a new line on that machine and paste it here."
        ))
        }
        409 => {
            return Err(format!(
                "{at} is this machine's own fleet; pair with another machine"
            ))
        }
        422 => return Err(reply.said()),
        n => return Err(format!("{at} refused the pairing ({n}): {}", reply.said())),
    }
    let answer: Answer = reply
        .read()
        .ok_or_else(|| format!("{at} answered, but not as a skein machine port does"))?;
    accepted(here, &code, &nonce, &seen, &answer).map_err(|why| match why {
        Accepted::Itself => format!("{at} is this machine's own fleet; pair with another machine"),
        Accepted::Forged => format!(
            "{at} answered, but not as the machine that made this code; nothing was recorded. \
             Check the address."
        ),
    })?;
    let (address, ssh) = match way {
        Way::Direct(at) => (at.to_string(), None),
        Way::Ssh(route) => (route.shown(), Some(route)),
    };
    let peer = Peer {
        fleet_id: answer.fleet_id,
        name: answer.machine,
        earlier_names: Vec::new(),
        address: Some(address),
        first_address: None,
        paired_at: now,
        fingerprint: seen.offerer,
        ssh,
    };
    let taken = locked(&here.home, |dir| {
        let taken = name_taken(dir, &peer.fleet_id, &peer.name);
        if !taken {
            record(dir, peer.clone())?;
        }
        Ok(taken)
    })?;
    if taken {
        // It has recorded this machine by now, so it is told to forget it.
        let left = match tell_forgotten(&here.home, &peer) {
            Told::Yes | Told::Already => String::new(),
            _ => format!(
                " {at} could not be told, and still lists this machine: forget it there first."
            ),
        };
        return Err(format!(
            "This machine is already paired with another machine called {}, and could not tell the \
             two apart. Nothing was paired. Give that machine another name on its Fleet page, or \
             forget the one paired here if it is gone, then make a new line there and paste it \
             here.{left}",
            peer.name
        ));
    }
    Ok(peer)
}

/// Why the joiner refuses an answer.
#[derive(Debug, PartialEq, Eq)]
enum Accepted {
    Itself,
    Forged,
}

/// The joiner's check of the offerer's answer. `seen` is what the joiner's own handshake showed, so
/// an answer proved over another certificate is refused.
fn accepted(
    here: &Here,
    code: &Secret,
    nonce: &str,
    seen: &Fingerprints,
    answer: &Answer,
) -> Result<(), Accepted> {
    if !fleet_id_ok(&answer.fleet_id)
        || crate::fence::machine_name_problem(&answer.machine).is_some()
        || !is_hex32(&answer.nonce)
        || !is_hex32(&answer.proof)
    {
        return Err(Accepted::Forged);
    }
    if answer.fleet_id == here.fleet_id {
        return Err(Accepted::Itself);
    }
    let theirs = answer.nonce.to_ascii_lowercase();
    let offerer = Here {
        home: here.home.clone(),
        fleet_id: answer.fleet_id.clone(),
        machine: answer.machine.clone(),
    };
    let expected = Secret::new(accept_proof(
        code,
        &offerer,
        &here.fleet_id,
        nonce,
        &theirs,
        seen,
    ));
    if !expected.same(&answer.proof.to_ascii_lowercase()) {
        return Err(Accepted::Forged);
    }
    Ok(())
}

/// The joiner's proof that it holds the code, over who it is, its nonce and both certificates.
fn join_proof(
    code: &Secret,
    fleet_id: &str,
    machine: &str,
    nonce: &str,
    seen: &Fingerprints,
) -> String {
    mac(
        code,
        &[
            b"join",
            fleet_id.as_bytes(),
            machine.as_bytes(),
            nonce.as_bytes(),
            seen.offerer.as_bytes(),
            seen.joiner.as_bytes(),
        ],
    )
}

/// The offerer's proof back, over who it is, whom it answers, both nonces and both certificates.
fn accept_proof(
    code: &Secret,
    offerer: &Here,
    joiner_fleet: &str,
    joiner_nonce: &str,
    offerer_nonce: &str,
    seen: &Fingerprints,
) -> String {
    mac(
        code,
        &[
            b"accept",
            offerer.fleet_id.as_bytes(),
            offerer.machine.as_bytes(),
            joiner_fleet.as_bytes(),
            joiner_nonce.as_bytes(),
            offerer_nonce.as_bytes(),
            seen.offerer.as_bytes(),
            seen.joiner.as_bytes(),
        ],
    )
}

/// This machine's certificate and key, made at first need under `private/machine`.
pub fn identity(home: &Path) -> Result<super::tls::Identity, String> {
    locked(home, super::tls::identity_in)
}

/// The peer that paired with the certificate `fingerprint`, if any: whom the machine port's pinned
/// routes serve. `Err` while the pairings cannot be read, which is not the same as not being paired:
/// a machine told that it is not forgets this one for good ([`Unheard::Forgot`]).
pub fn peer_with_fingerprint(home: &Path, fingerprint: &str) -> Result<Option<Peer>, String> {
    let peers = peers_or_why(home)?;
    Ok(peers.into_iter().find(|p| p.fingerprint == fingerprint))
}

/// Why a look at a paired machine heard nothing from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unheard {
    /// The machine at its address showed the certificate it paired with, and refused this one's:
    /// it has no record of this machine. Only the paired machine itself can say this, since the
    /// pin is checked before anything is sent, so it is believed: it forgot this machine.
    Forgot(String),
    /// Nothing answered, something else answered, or this machine cannot reach it; in words.
    Missed(String),
}

impl Unheard {
    pub fn said(&self) -> &str {
        match self {
            Unheard::Forgot(s) | Unheard::Missed(s) => s,
        }
    }
}

/// Tell the paired machine `fleet_id` this one's status `ours`, and hear its own, over both pins:
/// the machine at its recorded address must present the certificate it paired with, and this
/// machine presents its own.
pub fn hello(home: &Path, fleet_id: &str, ours: &Hello) -> Result<Hello, Unheard> {
    let missed = Unheard::Missed;
    let peer = peers(home)
        .into_iter()
        .find(|p| p.fleet_id == fleet_id)
        .ok_or_else(|| missed("this machine is not paired with that fleet".to_string()))?;
    // Whichever of its addresses answers, it is this machine that did.
    let at = &peer.name;
    let reply = Link::to(home, &peer).ask(&HELLO, ours).map_err(missed)?;
    match reply.status {
        200 => {}
        403 => {
            return Err(Unheard::Forgot(format!(
                "{at} does not know this machine's certificate any more: it forgot this machine"
            )))
        }
        n => return Err(missed(format!("{at} refused ({n}): {}", reply.said()))),
    }
    let hello: Hello = reply.read().ok_or_else(|| {
        missed(format!(
            "{at} answered, but not as a skein machine port does"
        ))
    })?;
    if hello.fleet_id != peer.fleet_id {
        return Err(missed(format!(
            "{at} answered as fleet {}, not as {}, which it paired as",
            hello.fleet_id, peer.fleet_id
        )));
    }
    Ok(hello)
}

/// How many of the addresses a machine says it is reached at are tried.
const WAYS_TRIED: usize = 8;

/// Find a way to `peer` among [`Peer::first_address`] and `candidates`, the addresses it said it is
/// reached at, and record the first where a machine port answers with the certificate it paired
/// with. Anything else at one of them is not that machine, and is told nothing. A machine reached
/// through SSH keeps that way: it is what the person chose.
pub fn find_way(home: &Path, peer: &Peer, candidates: &[String]) -> Result<Option<String>, String> {
    if peer.ssh.is_some() {
        return Ok(None);
    }
    // At once, so that addresses nothing answers at cost one connect timeout between them.
    let answers = &|c: &String| {
        let at = parse_address(c).ok()?;
        answers_at(home, &at, Some(peer.fingerprint.clone())).ok()?;
        Some(at.to_string())
    };
    let found = std::thread::scope(|all| {
        let tries: Vec<_> = peer
            .first_address
            .iter()
            .chain(candidates.iter().take(WAYS_TRIED))
            .map(|c| all.spawn(move || answers(c)))
            .collect();
        tries.into_iter().find_map(|t| t.join().ok().flatten())
    });
    let Some(found) = found else { return Ok(None) };
    locked(home, |dir| {
        crate::state::locks::update_json(&peers_path(dir), |peers: &mut Vec<Peer>| {
            // Only the pairing it was found for: it may have been forgotten or made again since.
            let same = peers.iter_mut().find(|p| {
                p.fleet_id == peer.fleet_id && p.fingerprint == peer.fingerprint && p.ssh.is_none()
            });
            Ok(same.map(|p| {
                let before = p.address.replace(found.clone());
                if p.first_address.is_none() {
                    p.first_address = before;
                }
                found.clone()
            }))
        })
    })
}

// ------------------------------------------------------------------------------------------------
// The machine port's address, once the server has bound it.
// ------------------------------------------------------------------------------------------------

/// Called by the server once it answers other machines on `addr`: `private/machine/port`, so a
/// person (or a test) on this machine can read which port it took.
pub fn now_answering_at(home: &Path, addr: &std::net::SocketAddr) -> Result<(), String> {
    let dir = ensure_dir(home)?;
    crate::util::write_atomic(&dir.join("port"), &dir, addr.port().to_string().as_bytes())
}

/// Take that number back: this machine answers no other machine now.
pub fn not_answering(home: &Path) {
    let _ = std::fs::remove_file(dir(home).join("port"));
}

// ------------------------------------------------------------------------------------------------
// The arithmetic.
// ------------------------------------------------------------------------------------------------

fn fleet_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn is_hex32(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn random(n: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut raw = vec![0u8; n];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut raw))
        .map_err(|e| format!("no randomness available for a pairing: {e}"))?;
    Ok(raw)
}

fn random_hex32() -> Result<String, String> {
    Ok(hex(&random(32)?))
}

/// Twenty characters, each from one random byte: 256 is a multiple of 32, so `& 31` is uniform.
fn random_code() -> Result<String, String> {
    let mut raw = random(CODE_LEN)?;
    let code = raw
        .iter()
        .map(|b| ALPHABET[(*b & 31) as usize] as char)
        .collect();
    raw.fill(0);
    Ok(code)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// HMAC-SHA256 under `key` of the parts, each length-prefixed after [`DOMAIN`], as hex. The length
/// prefixes are what keep `("ab", "c")` and `("a", "bc")` from being the same message.
fn mac(key: &Secret, parts: &[&[u8]]) -> String {
    let mut message = Vec::new();
    for part in std::iter::once(DOMAIN).chain(parts.iter().copied()) {
        message.extend_from_slice(&(part.len() as u32).to_be_bytes());
        message.extend_from_slice(part);
    }
    let out = hmac_sha256(key.expose().as_bytes(), &message);
    hex(&out)
}

/// RFC 2104 over [`crate::util::Sha256`], which skein already carries rather than a crate.
pub(crate) fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        let mut h = crate::util::Sha256::new();
        h.update(key);
        block[..32].copy_from_slice(&h.finish());
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = crate::util::Sha256::new();
    inner.update(&block.map(|b| b ^ 0x36));
    inner.update(message);
    let inner = inner.finish();
    let mut outer = crate::util::Sha256::new();
    outer.update(&block.map(|b| b ^ 0x5c));
    outer.update(&inner);
    block.fill(0);
    outer.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn here(home: &Path, fleet: &str, machine: &str) -> Here {
        Here {
            home: home.to_path_buf(),
            fleet_id: fleet.into(),
            machine: machine.into(),
        }
    }

    /// Two certificates' fingerprints, as a handshake would show them.
    fn seen() -> Fingerprints {
        Fingerprints {
            offerer: "aa".repeat(32),
            joiner: "bb".repeat(32),
        }
    }

    /// What the joining machine would send for `typed` over a handshake that showed `seen`, built
    /// the way [`join`] builds it.
    fn asked_over(joiner: &Here, typed: &str, seen: &Fingerprints) -> (Asked, String) {
        let code = normalise_code(typed).unwrap();
        let nonce = random_hex32().unwrap();
        let proof = join_proof(&code, &joiner.fleet_id, &joiner.machine, &nonce, seen);
        (
            Asked {
                fleet_id: joiner.fleet_id.clone(),
                machine: joiner.machine.clone(),
                nonce: nonce.clone(),
                proof,
            },
            nonce,
        )
    }

    fn asked_for(joiner: &Here, typed: &str) -> (Asked, String) {
        asked_over(joiner, typed, &seen())
    }

    /// **RFC 4231's vectors**, cases 1, 2 and 6 (a key longer than a block). What would make it
    /// fail: a wrong pad byte, the key not hashed when it is longer than 64, or the inner and
    /// outer hashes swapped.
    #[test]
    fn hmac_sha256_matches_rfc_4231() {
        assert_eq!(
            hex(&hmac_sha256(&[0x0b; 20], b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hex(&hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    /// **The length prefix keeps two splits of the same bytes apart.** What would make it fail:
    /// `mac` concatenating its parts bare.
    #[test]
    fn two_splits_of_the_same_bytes_are_different_messages() {
        let key = Secret::new("skein-test-k");
        assert_ne!(mac(&key, &[b"ab", b"c"]), mac(&key, &[b"a", b"bc"]));
    }

    /// **A code reads back as typed, whatever the case, dashes or Crockford's look-alikes**, and
    /// nothing else is a code. What would make it fail: `O`/`I`/`L` not folded, the length not
    /// checked, or a letter outside the alphabet let through.
    #[test]
    fn a_typed_code_is_read_as_the_page_showed_it() {
        let shown = grouped("7KQ2M0P1ABCDEFGH9XYZ");
        assert_eq!(shown, "7KQ2-M0P1-ABCD-EFGH-9XYZ");
        let typed = normalise_code(" 7kq2-mOpl abcd-efgh-9xyz ").unwrap();
        assert!(typed.same("7KQ2M0P1ABCDEFGH9XYZ"));
        assert!(normalise_code("7KQ2-M0P1-ABCD-EFGH-9XY").is_err(), "short");
        assert!(normalise_code("7KQ2-M0P1-ABCD-EFGH-9XYU").is_err(), "U");
        let made = random_code().unwrap();
        assert_eq!(made.len(), CODE_LEN);
        assert!(normalise_code(&grouped(&made)).unwrap().same(&made));
    }

    /// **An address is an IP or a name, with an optional port, and nothing else.** What would make
    /// it fail: a URL accepted, a bare IPv6 address split at its last colon, or the default port
    /// not applied.
    #[test]
    fn an_address_is_an_ip_or_a_name_with_an_optional_port() {
        let at = |s: &str| parse_address(s).map(|a| a.to_string());
        assert_eq!(at("192.168.1.20").unwrap(), "192.168.1.20:7879");
        assert_eq!(at(" Mini-01.lan:9000 ").unwrap(), "mini-01.lan:9000");
        assert_eq!(at("fd00::2").unwrap(), "[fd00::2]:7879");
        assert_eq!(at("[fd00::2]:9000").unwrap(), "[fd00::2]:9000");
        for bad in [
            "",
            "http://mini-01.example",
            "192.168.1.20/x",
            "mini 01",
            "host:0",
            "host:http",
            "-bad.lan",
            "[fd00::2",
        ] {
            assert!(at(bad).is_err(), "{bad:?} was accepted");
        }
    }

    /// **The offerer records the joiner, the joiner takes its answer, and the code is spent.**
    /// Run through [`answer`] directly, so the property is the protocol's and not the transport's; the two-server test in `tests/server/pair.rs` crosses a real socket. What
    /// would make it fail: the two sides making the answer's proof from different inputs, the answer
    /// not recording the joiner, or the code still open after one pairing.
    #[test]
    fn a_right_proof_pairs_and_spends_the_code() {
        let _g = env_lock();
        let (a, b) = (tempdir(), tempdir());
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let max = here(&b, "fleet-bbbb", "m3-max");
        let offered = offer(&mini, "127.0.0.1", 1_000).unwrap();
        assert_eq!(offered.expires_at, 1_000 + 600);

        let (asked, nonce) = asked_for(&max, &offered.code_for_the_page());
        let answered = answer(&mini, &asked, &seen(), 1_001).expect("the right proof is taken");
        assert_eq!(answered.fleet_id, "fleet-aaaa");

        let recorded = peers(&a);
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            (recorded[0].fleet_id.as_str(), recorded[0].name.as_str()),
            ("fleet-bbbb", "m3-max")
        );
        assert_eq!(
            recorded[0].fingerprint,
            seen().joiner,
            "the offerer did not pin the joiner's certificate"
        );
        // m3-max's side, as `join` checks the answer.
        accepted(&max, &offered.code, &nonce, &seen(), &answered)
            .expect("the joiner refused a right answer");

        assert_eq!(
            answer(&mini, &asked, &seen(), 1_002).unwrap_err(),
            Refusal::NotThisCode,
            "one code paired twice"
        );
    }

    /// **A wrong proof is refused, counted, and the fifth withdraws the code; an expired code
    /// pairs nobody.** What would make it fail: `same` replaced by a check that ignores the proof,
    /// the count not kept between tries, or the expiry compared the wrong way round.
    #[test]
    fn wrong_proofs_withdraw_the_code_and_an_expired_one_pairs_nobody() {
        let _g = env_lock();
        let (a, b) = (tempdir(), tempdir());
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let max = here(&b, "fleet-bbbb", "m3-max");

        let offered = offer(&mini, "127.0.0.1", 1_000).unwrap();
        let (wrong, _) = asked_for(&max, "0000-0000-0000-0000-0000");
        for _ in 0..WRONG_TRIES - 1 {
            assert_eq!(
                answer(&mini, &wrong, &seen(), 1_001).unwrap_err(),
                Refusal::NotThisCode
            );
        }
        let (right, _) = asked_for(&max, &offered.code_for_the_page());
        assert!(
            answer(&mini, &right, &seen(), 1_001).is_ok(),
            "the code was withdrawn before its fifth wrong try"
        );

        let offered = offer(&mini, "127.0.0.1", 2_000).unwrap();
        for _ in 0..WRONG_TRIES {
            let _ = answer(&mini, &wrong, &seen(), 2_001);
        }
        let (right, _) = asked_for(&max, &offered.code_for_the_page());
        assert_eq!(
            answer(&mini, &right, &seen(), 2_001).unwrap_err(),
            Refusal::NotThisCode,
            "five wrong tries left the code open"
        );

        let offered = offer(&mini, "127.0.0.1", 3_000).unwrap();
        let (right, _) = asked_for(&max, &offered.code_for_the_page());
        assert_eq!(
            answer(&mini, &right, &seen(), 3_000 + 600).unwrap_err(),
            Refusal::NotThisCode,
            "an expired code paired"
        );
    }

    /// **Pairing again keeps how the other machine is reached**, through SSH or at an address.
    /// What would make it fail: `answer` recording a peer with neither (jobs to it would stop until
    /// somebody typed the route in again), or taking either from another peer's record.
    #[test]
    fn pairing_again_keeps_how_the_other_machine_is_reached() {
        let _g = env_lock();
        let a = tempdir();
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let max = here(&a, "fleet-bbbb", "m3-max");
        let route = super::super::tunnel::parse("ssh://pat@mini-01.example.net")
            .unwrap()
            .unwrap();
        let known = Peer {
            fleet_id: "fleet-bbbb".into(),
            name: "m3-max".into(),
            address: Some(route.shown()),
            first_address: None,
            paired_at: 1,
            fingerprint: "ee".repeat(32),
            ssh: Some(route.clone()),
            earlier_names: Vec::new(),
        };
        let dir = ensure_dir(&a).unwrap();
        record(&dir, known).unwrap();
        let offered = offer(&mini, "127.0.0.1", 1_000).unwrap();
        let (asked, _) = asked_for(&max, &offered.code_for_the_page());
        answer(&mini, &asked, &seen(), 1_001).unwrap();
        let again = peers(&a).remove(0);
        assert_eq!(again.fingerprint, seen().joiner, "the old pin was kept");
        assert_eq!(
            again.address.as_deref(),
            Some("ssh://pat@mini-01.example.net")
        );
        assert_eq!(again.ssh, Some(route));

        let offered = offer(&mini, "127.0.0.1", 2_000).unwrap();
        let (asked, _) = asked_for(&here(&a, "fleet-cccc", "air"), &offered.code_for_the_page());
        answer(&mini, &asked, &seen(), 2_001).unwrap();
        let air = peers(&a).into_iter().find(|p| p.name == "air").unwrap();
        assert_eq!((air.address, air.ssh), (None, None));
    }

    /// **The line reads back as the address and the code it was made of, and nothing else is one.**
    /// What would make it fail: the address and the code split at the wrong slash, a line cut short
    /// taken (its code would only be refused by the other machine, as a wrong try against it), or a
    /// web address taken.
    #[test]
    fn a_pasted_line_is_the_address_and_the_code() {
        let _g = env_lock();
        let a = tempdir();
        let mini = here(&a, "fleet-aaaa", "mini-01");
        for address in ["192.168.1.20:7879", "[fd00::2]:9000", "mini-01.lan:7879"] {
            let offered = offer(&mini, address, 1_000).unwrap();
            let line = offered.line_for_the_page();
            assert!(line.starts_with("skein-pair://"), "{line}");
            let (at, code) = parse_line(&format!("  {line}\n")).unwrap();
            assert_eq!(at, address);
            assert!(normalise_code(&code).unwrap().same(offered.code.expose()));
            assert!(parse_line(&line[..line.len() - 1]).is_err(), "cut short");
        }
        for bad in ["", "7KQ2-M0P1-ABCD-EFGH-9XYZ", "https://mini-01.example/x"] {
            assert!(parse_line(bad).unwrap_err().contains("skein-pair://"));
        }
    }

    /// **A proof made over another certificate is refused, by either side.** A machine in between
    /// presents its own certificate to each, so each sees a different fingerprint from the one the
    /// other proved over. What would make it fail: the fingerprints left out of `join_proof` (the
    /// offerer takes a proof over the joiner's real certificate while it was shown another), or out
    /// of `accept_proof` (the joiner takes an answer proved over a certificate it was not shown).
    #[test]
    fn a_proof_over_another_certificate_is_refused_by_either_side() {
        let _g = env_lock();
        let (a, b) = (tempdir(), tempdir());
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let max = here(&b, "fleet-bbbb", "m3-max");
        let between = Fingerprints {
            offerer: seen().offerer,
            joiner: "cc".repeat(32),
        };

        let offered = offer(&mini, "127.0.0.1", 1_000).unwrap();
        let (asked, _) = asked_over(&max, &offered.code_for_the_page(), &seen());
        assert_eq!(
            answer(&mini, &asked, &between, 1_001).unwrap_err(),
            Refusal::NotThisCode,
            "a proof over the joiner's certificate was taken from another certificate"
        );
        assert!(peers(&a).is_empty());

        let offered = offer(&mini, "127.0.0.1", 2_000).unwrap();
        let (asked, nonce) = asked_over(&max, &offered.code_for_the_page(), &seen());
        let answered = answer(&mini, &asked, &seen(), 2_001).unwrap();
        let shown_other = Fingerprints {
            offerer: "dd".repeat(32),
            joiner: seen().joiner,
        };
        assert_eq!(
            accepted(&max, &offered.code, &nonce, &shown_other, &answered).err(),
            Some(Accepted::Forged),
            "the joiner took an answer proved over a certificate it was not shown"
        );
    }

    /// **The machine port's pinned routes know a caller only by a certificate a peer paired with.**
    /// What would make it fail: `peer_with_fingerprint` matching any peer.
    #[test]
    fn a_caller_is_known_only_by_a_pinned_certificate() {
        let _g = env_lock();
        let (a, b) = (tempdir(), tempdir());
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let max = here(&b, "fleet-bbbb", "m3-max");
        let offered = offer(&mini, "127.0.0.1", 1_000).unwrap();
        let (asked, _) = asked_for(&max, &offered.code_for_the_page());
        answer(&mini, &asked, &seen(), 1_001).unwrap();
        assert_eq!(
            peer_with_fingerprint(&a, &seen().joiner).map(|p| p.map(|p| p.fleet_id)),
            Ok(Some("fleet-bbbb".to_string()))
        );
        assert_eq!(peer_with_fingerprint(&a, &"cc".repeat(32)), Ok(None));
        assert_eq!(peer_with_fingerprint(&a, &seen().offerer), Ok(None));
    }

    /// **A machine does not pair with its own fleet.** What would make it fail: the check removed,
    /// so a code typed into the cockpit that made it records the machine as its own peer.
    #[test]
    fn a_machine_does_not_pair_with_itself() {
        let _g = env_lock();
        let a = tempdir();
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let offered = offer(&mini, "127.0.0.1", 1_000).unwrap();
        let (asked, _) = asked_for(&mini, &offered.code_for_the_page());
        assert_eq!(
            answer(&mini, &asked, &seen(), 1_001).unwrap_err(),
            Refusal::Itself
        );
        assert!(peers(&a).is_empty());
    }

    /// **Forgetting a peer removes its record and nothing else.** What would make it fail: the
    /// record left in `peers.json`, or another peer's record taken with it.
    #[test]
    fn forgetting_a_peer_removes_its_record_and_nothing_else() {
        let _g = env_lock();
        let a = tempdir();
        let mini = here(&a, "fleet-aaaa", "mini-01");
        for (fleet, name, at) in [
            ("fleet-bbbb", "m3-max", 1_000),
            ("fleet-cccc", "air", 2_000),
        ] {
            let offered = offer(&mini, "127.0.0.1", at).unwrap();
            let joiner = here(&a, fleet, name);
            let (asked, _) = asked_for(&joiner, &offered.code_for_the_page());
            answer(&mini, &asked, &seen(), at + 1).unwrap();
        }
        let gone = forget(&a, "fleet-bbbb")
            .unwrap()
            .expect("m3-max was paired");
        assert_eq!(gone.peer.name, "m3-max");
        // It joined with a code made here, so this machine has no address to tell it at.
        assert_eq!(gone.told, Told::NoAddress);
        let left: Vec<String> = peers(&a).into_iter().map(|p| p.fleet_id).collect();
        assert_eq!(left, ["fleet-cccc"], "the wrong records are left");
        assert_eq!(forget(&a, "fleet-bbbb").unwrap(), None, "forgotten twice");
    }

    /// **A machine is not paired under a name another paired machine has, and two paired so before
    /// both stay reachable, each under a name of its own** (SKEIN-2142). The one that paired first
    /// keeps the bare name, also after it pairs again. The code outlives the refusal.
    ///
    /// What would make it fail: `answer` not asking `name_taken` (both are recorded, and a job for
    /// the second goes to the first), the code spent by the refusal, `peers` handing out one name
    /// twice, or `record` moving a machine paired again to the end (the names change hands).
    #[test]
    fn two_machines_of_one_name_are_told_apart_and_a_third_is_refused() {
        let _g = env_lock();
        let a = tempdir();
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let pair = |fleet: &str, name: &str, code: &str, at: u64| {
            let (asked, _) = asked_for(&here(&a, fleet, name), code);
            answer(&mini, &asked, &seen(), at)
        };
        let code = |at: u64| {
            let offered = offer(&mini, "127.0.0.1", at).unwrap();
            offered.code_for_the_page()
        };
        pair("bbbb1111-x", "air", &code(1_000), 1_001).unwrap();
        let open = code(1_100);
        let refused = pair("cccc2222-x", "Air", &open, 1_101).unwrap_err();
        assert_eq!(refused.status(), 422);
        assert!(
            refused
                .said()
                .starts_with("mini-01 is already paired with another machine called Air"),
            "{}",
            refused.said()
        );
        assert_eq!(peers(&a).len(), 1);
        pair("cccc2222-x", "studio", &open, 1_102).expect("the same line, under another name");

        // As a skein that did not refuse it left them.
        let dir = dir(&a);
        let mut both = read_peers(&dir);
        both[1].name = "air".into();
        write_json(&dir, &peers_path(&dir), &both).unwrap();
        let called =
            |name: &str| super::super::call::peer_named(&a, name).map(|p| (p.fleet_id, p.name));
        let first = Some(("bbbb1111-x".to_string(), "air".to_string()));
        let second = Some(("cccc2222-x".to_string(), "air-cccc2222".to_string()));
        for _ in 0..2 {
            assert_eq!(called("air"), first);
            assert_eq!(called("air-cccc2222"), second);
            assert_eq!(called("cccc2222-x"), second);
            pair("bbbb1111-x", "air", &code(1_200), 1_201).expect("paired again");
        }
        let gone = forget(&a, "bbbb1111-x").unwrap().unwrap();
        assert_eq!(gone.peer.name, "air");
        let left = Some(("cccc2222-x".to_string(), "air".to_string()));
        assert_eq!(called("air"), left);
        assert_eq!(
            called("air-cccc2222"),
            left,
            "a job sent under that name is lost"
        );
    }

    /// **A machine that says another name is called that here, and is still found by the one it had**,
    /// also after it pairs again; one that says the name of another paired machine keeps its own.
    ///
    /// What would make it fail: `now_called` not writing the name (`--on` the new one is "not a machine
    /// this one is paired with"), the earlier one dropped (a job on its way there is lost), or
    /// `name_taken` not asked (two machines of one name).
    #[test]
    fn a_machine_renamed_is_found_by_its_new_name_and_its_old_one() {
        let _g = env_lock();
        let a = tempdir();
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let pair = |fleet: &str, name: &str, at: u64| {
            let offered = offer(&mini, "127.0.0.1", at).unwrap();
            let (asked, _) = asked_for(&here(&a, fleet, name), &offered.code_for_the_page());
            answer(&mini, &asked, &seen(), at + 1).unwrap();
        };
        pair("fleet-bbbb", "air", 1_000);
        pair("fleet-cccc", "studio", 1_100);
        let called =
            |name: &str| super::super::call::peer_named(&a, name).map(|p| (p.fleet_id, p.name));
        let air = |name: &str| Some(("fleet-bbbb".to_string(), name.to_string()));
        now_called(&a, "fleet-bbbb", "laptop").unwrap();
        assert_eq!(called("laptop"), air("laptop"));
        assert_eq!(called("air"), air("laptop"), "a job sent to it is lost");
        for refused in ["Studio", "../x", ""] {
            now_called(&a, "fleet-bbbb", refused).unwrap();
            assert_eq!(called("fleet-bbbb"), air("laptop"), "{refused:?}");
        }
        pair("fleet-bbbb", "book", 1_200);
        for name in ["book", "laptop", "air"] {
            assert_eq!(called(name), air("book"), "{name}");
        }
        // The name it had is another machine's now.
        now_called(&a, "fleet-cccc", "air").unwrap();
        assert_eq!(called("air").unwrap().0, "fleet-cccc");
    }

    /// **A machine paired before pairs again under its own name** (SKEIN-2142), whether this one still
    /// has its record, lost it, or could not read it and had it removed. What would make it fail:
    /// `name_taken` counting the machine's own record as another's.
    #[test]
    fn a_machine_paired_before_pairs_again_under_its_own_name() {
        let _g = env_lock();
        let a = tempdir();
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let pair = |at: u64| {
            let offered = offer(&mini, "127.0.0.1", at).unwrap();
            let max = here(&a, "fleet-bbbb", "m3-max");
            let (asked, _) = asked_for(&max, &offered.code_for_the_page());
            answer(&mini, &asked, &seen(), at + 1).expect("its own name was refused");
            assert_eq!(peers(&a).len(), 1);
        };
        pair(1_000);
        pair(1_100);
        let file = peers_path(&dir(&a));
        std::fs::remove_file(&file).unwrap();
        pair(1_200);
        std::fs::write(&file, "[{").unwrap();
        assert!(offer(&mini, "127.0.0.1", 1_300).is_err());
        std::fs::remove_file(&file).unwrap();
        pair(1_400);
    }

    /// **A peer that forgot this machine is forgotten here too, with a note, and only the pairing
    /// it was judged by; the note goes when the two pair again or the person dismisses it**
    /// (SKEIN-1777). What would make it fail: `was_forgotten_by` leaving the record
    /// (the page would list a machine that refuses this one), writing no note (the page could not
    /// say why it went), matching the record by fleet alone (a pairing made again since, with
    /// another certificate, would be forgotten for the old one's refusal), `record` not clearing
    /// the note (a machine paired again still read as having forgotten this one), or `dismiss`
    /// leaving it.
    #[test]
    fn a_peer_that_forgot_this_machine_is_forgotten_here_with_a_note() {
        let _g = env_lock();
        let a = tempdir();
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let pair_with = |fleet: &str, name: &str, at: u64| {
            let offered = offer(&mini, "127.0.0.1", at).unwrap();
            let joiner = here(&a, fleet, name);
            let (asked, _) = asked_for(&joiner, &offered.code_for_the_page());
            answer(&mini, &asked, &seen(), at + 1).unwrap();
        };
        pair_with("fleet-bbbb", "m3-max", 1_000);
        pair_with("fleet-cccc", "air", 1_100);
        let max = peers(&a)
            .into_iter()
            .find(|p| p.fleet_id == "fleet-bbbb")
            .unwrap();

        let stale = Peer {
            fingerprint: "ee".repeat(32),
            ..max.clone()
        };
        assert_eq!(was_forgotten_by(&a, &stale, 1_500).unwrap(), None);
        assert_eq!(peers(&a).len(), 2, "a pairing it was not judged by went");

        let note = was_forgotten_by(&a, &max, 2_000)
            .unwrap()
            .expect("m3-max was paired");
        assert_eq!((note.name.as_str(), note.at), ("m3-max", 2_000));
        let left: Vec<String> = peers(&a).into_iter().map(|p| p.fleet_id).collect();
        assert_eq!(left, ["fleet-cccc"]);
        assert_eq!(forgotten_by(&a), vec![note.clone()]);

        pair_with("fleet-bbbb", "m3-max", 3_000);
        assert!(
            forgotten_by(&a).is_empty(),
            "paired again, and still noted as forgotten"
        );

        let max = peers(&a)
            .into_iter()
            .find(|p| p.fleet_id == "fleet-bbbb")
            .unwrap();
        was_forgotten_by(&a, &max, 4_000).unwrap().unwrap();
        assert_eq!(
            dismiss(&a, "fleet-bbbb").unwrap().map(|n| n.at),
            Some(4_000)
        );
        assert!(
            forgotten_by(&a).is_empty(),
            "a dismissed note is still there"
        );
        assert_eq!(dismiss(&a, "fleet-bbbb").unwrap(), None);
    }

    /// **Pairings skein cannot read are never written over, and nothing half-happens beside them**:
    /// no code is made, a right proof pairs nobody and leaves its code open, joining is refused
    /// before the other machine is called, and forgetting says so rather than "not paired".
    ///
    /// What would make it fail: the pairings changed from an unreadable file read as none (the
    /// machine paired before is then gone), or `may_record` dropped from any of the three (the
    /// other machine would record a pairing this one could not).
    #[test]
    fn pairings_skein_cannot_read_are_never_written_over() {
        let _g = env_lock();
        let a = tempdir();
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let pair_with = |fleet: &str, name: &str, at: u64| {
            let offered = offer(&mini, "127.0.0.1", at)?;
            let (asked, _) = asked_for(&here(&a, fleet, name), &offered.code_for_the_page());
            Ok::<_, String>((asked, at + 1))
        };
        let (asked, at) = pair_with("fleet-bbbb", "m3-max", 1_000).unwrap();
        answer(&mini, &asked, &seen(), at).unwrap();
        let (asked, at) = pair_with("fleet-cccc", "air", 1_100).unwrap();

        let file = peers_path(&dir(&a));
        let whole = std::fs::read_to_string(&file).unwrap();
        let torn = whole.replace(']', "");
        std::fs::write(&file, &torn).unwrap();
        let named = |why: String| assert!(why.contains("peers.json"), "{why}");

        match answer(&mini, &asked, &seen(), at) {
            Err(Refusal::Failed(why)) => named(why),
            other => panic!("{other:?}"),
        }
        named(offer(&mini, "127.0.0.1", 1_200).map(drop).unwrap_err());
        // Nothing listens there: a refusal that names the file came before the call.
        named(join(&mini, "127.0.0.1:9", "7KQ2-M0P1-ABCD-EFGH-9XYZ", 1_200).unwrap_err());
        named(forget(&a, "fleet-dddd").unwrap_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), torn);

        // Mended, the pairing made before is still there and the code still open.
        std::fs::write(&file, &whole).unwrap();
        answer(&mini, &asked, &seen(), at).expect("the code was spent on a refused pairing");
        let paired: Vec<String> = peers(&a).into_iter().map(|p| p.fleet_id).collect();
        assert_eq!(paired, ["fleet-bbbb", "fleet-cccc"]);
    }

    /// **Notes skein cannot read never stop a pairing or the end of one, and are left alone.** What
    /// would make it fail: `record` or `was_forgotten_by` failing on them after the pairing has
    /// changed, or writing one note over all of them.
    #[test]
    fn notes_skein_cannot_read_are_left_and_the_pairing_still_changes() {
        let _g = env_lock();
        let a = tempdir();
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let file = notes_path(&ensure_dir(&a).unwrap());
        std::fs::write(&file, "[{").unwrap();
        let offered = offer(&mini, "127.0.0.1", 1_000).unwrap();
        let max = here(&a, "fleet-bbbb", "m3-max");
        let (asked, _) = asked_for(&max, &offered.code_for_the_page());
        answer(&mini, &asked, &seen(), 1_001).expect("notes stopped a pairing");
        let peer = peers(&a).remove(0);
        assert!(was_forgotten_by(&a, &peer, 2_000).unwrap().is_some());
        assert!(peers(&a).is_empty());
        assert!(dismiss(&a, "fleet-bbbb").is_err(), "it read as no notes");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "[{");
    }

    /// **The code is in no record, and is private.** The records are what a route serves; the open
    /// code is a file of its own at 0600 under `private/`. What would make it fail: the code written
    /// into `peers.json` or `offer.json`, or written at a readable mode.
    #[test]
    fn the_records_carry_no_code_and_the_code_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let _g = env_lock();
        let (a, b) = (tempdir(), tempdir());
        let mini = here(&a, "fleet-aaaa", "mini-01");
        let max = here(&b, "fleet-bbbb", "m3-max");
        let offered = offer(&mini, "127.0.0.1", 1_000).unwrap();
        let code = offered.code.expose().to_string();
        let offer_json = std::fs::read_to_string(dir(&a).join("offer.json")).unwrap();
        assert!(!offer_json.contains(&code), "the code is in offer.json");
        let mode = std::fs::metadata(offer_code_path(&dir(&a)))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "the code is readable by others: {mode:o}");
        let (asked, _) = asked_for(&max, &offered.code_for_the_page());
        answer(&mini, &asked, &seen(), 1_001).unwrap();
        let peers_json = std::fs::read_to_string(dir(&a).join("peers.json")).unwrap();
        assert!(!peers_json.contains(&code), "the code is in peers.json");
        assert!(dir(&a).starts_with(crate::state::home::private(&a)));
    }
}

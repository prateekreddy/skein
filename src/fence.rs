//! Which fleet may run the boxes on this volume.
//!
//! Each fleet has a VM-local id at `<fleet root>/.skein/fleet-id`. The volume names its owner in
//! `fleet-owner`, a JSON record of `fleet_id`, `epoch` and `machine`.
//!
//! **The commit point is one `symlink(2)`**, at `fleet-owner.d/<epoch>`. It is exclusive, and it
//! carries its whole content, so two claimants of one epoch have one winner and no claim can be
//! torn. The highest epoch is the owner. `fleet-owner` is replaced by rename after the claim and
//! is healed from it, so a kill between the two steps still leaves one answer.
//!
//! Adoption and a move are the same act: a claim of the next epoch, from no owner or from the one
//! the caller expects.

use crate::util::{fleet_root, in_test, write_atomic};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const OWNER_FILE: &str = "fleet-owner";
const CLAIMS_DIR: &str = "fleet-owner.d";
const FLEET_ID_FILE: &str = "fleet-id";
/// Beside `fleet-id`: the name the person gave this machine at first run (SKEIN-1714).
const MACHINE_FILE: &str = "machine-name";
/// The longest machine name kept: a hostname's label limit, which is longer than any Mac's name.
const MACHINE_NAME_MAX: usize = 63;
/// Written by `bootstrap.sh` in receive mode. While it is here this fleet never adopts a volume.
const RECEIVE_MARKER: &str = "receive-mode";
/// How `skein fleet-owner check` reports a fence, so `bootstrap.sh` can tell it from anything else.
pub const FENCED_EXIT: i32 = 3;

/// Inside `.skein/private`, while this fleet's server may not write its log to the volume.
const LOG_HOLD: &str = "fenced";
/// On the volume, beside `fleet-owner`: when the owner's running server last said it was there.
const SEEN_FILE: &str = "fleet-owner.seen";
/// Inside `.skein/private`, VM-local: when this fleet's running server found it had been taken over.
const STEPPED_BACK: &str = "stepped-back";
/// How often a running owner checks it still owns the volume, and says it is there.
pub const BEAT_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// The fleet a volume belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    pub fleet_id: String,
    pub epoch: u64,
    pub machine: String,
}

/// The points of a flip a process can die between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    BeforeClaim,
    Claimed,
    Recorded,
}

impl Step {
    pub const ALL: [Step; 3] = [Step::BeforeClaim, Step::Claimed, Step::Recorded];
}

/// Why a flip did not happen.
#[derive(Debug, PartialEq, Eq)]
pub enum FlipError {
    /// The volume is not held by the owner the caller expected.
    Lost(Option<Owner>),
    /// The volume could not be read or written.
    Failed(String),
}

fn token_ok(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn claim_text(owner: &Owner) -> String {
    format!("v1:{}:{}", owner.fleet_id, owner.machine)
}

fn parse_claim(epoch: u64, text: &str) -> Option<Owner> {
    let mut parts = text.strip_prefix("v1:")?.split(':');
    let (fleet_id, machine) = (parts.next()?, parts.next()?);
    (parts.next().is_none() && token_ok(fleet_id) && token_ok(machine)).then(|| Owner {
        fleet_id: fleet_id.to_string(),
        epoch,
        machine: machine.to_string(),
    })
}

fn highest_claim(home: &Path) -> Result<Option<Owner>, String> {
    let dir = home.join(CLAIMS_DIR);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("reading {}: {e}", dir.display())),
    };
    let mut best: Option<Owner> = None;
    for entry in entries {
        let entry = entry.map_err(|e| format!("reading {}: {e}", dir.display()))?;
        let Some(epoch) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        if best.as_ref().is_some_and(|b| b.epoch >= epoch) {
            continue;
        }
        let path = entry.path();
        let target =
            fs::read_link(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        best = Some(
            target
                .to_str()
                .and_then(|text| parse_claim(epoch, text))
                .ok_or_else(|| format!("{} is not an owner claim", path.display()))?,
        );
    }
    Ok(best)
}

/// Every claim on the volume, oldest first: who held it, in order. A move's rollback reads the
/// claim before the move's to know which fleet it gives the volume back to.
pub fn claims(home: &Path) -> Result<Vec<Owner>, String> {
    let dir = home.join(CLAIMS_DIR);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("reading {}: {e}", dir.display())),
    };
    let mut all = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("reading {}: {e}", dir.display()))?;
        let Some(epoch) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        let path = entry.path();
        let target =
            fs::read_link(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        all.push(
            target
                .to_str()
                .and_then(|text| parse_claim(epoch, text))
                .ok_or_else(|| format!("{} is not an owner claim", path.display()))?,
        );
    }
    all.sort_by_key(|owner| owner.epoch);
    Ok(all)
}

/// The volume's owner, or `None` on a volume nothing has adopted.
pub fn read_owner(home: &Path) -> Result<Option<Owner>, String> {
    let claimed = highest_claim(home)?;
    let path = home.join(OWNER_FILE);
    let recorded = match fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Owner>(&text) {
            Ok(owner) => Some(owner),
            // A claim outranks a record, so a damaged record is only fatal when it is all there is.
            Err(_) if claimed.is_some() => None,
            Err(e) => return Err(format!("{} is not an owner record: {e}", path.display())),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(format!("reading {}: {e}", path.display())),
    };
    Ok(match (claimed, recorded) {
        (Some(c), Some(r)) => Some(if r.epoch > c.epoch { r } else { c }),
        (c, r) => c.or(r),
    })
}

fn write_record(home: &Path, owner: &Owner) -> Result<(), String> {
    let json = serde_json::to_vec(owner).map_err(|e| format!("encoding the owner: {e}"))?;
    write_atomic(&home.join(OWNER_FILE), home, &json)
}

/// Bring `fleet-owner` into line with the claim that decided it.
fn heal_record(home: &Path, owner: &Owner) {
    let current = fs::read_to_string(home.join(OWNER_FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<Owner>(&text).ok());
    if current.as_ref() != Some(owner) {
        let _ = write_record(home, owner);
    }
}

/// Take the epoch for `owner`. `false` means another claimant already holds it.
fn claim_epoch(home: &Path, owner: &Owner) -> Result<bool, String> {
    let dir = home.join(CLAIMS_DIR);
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let path = dir.join(owner.epoch.to_string());
    match std::os::unix::fs::symlink(claim_text(owner), &path) {
        Ok(()) => {
            if let Ok(handle) = fs::File::open(&dir) {
                let _ = handle.sync_all();
            }
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(format!("claiming {}: {e}", path.display())),
    }
}

/// Make `to` the owner, if the volume is still held by `expected`.
///
/// A fleet that already owns the volume gets `Ok`, which is what makes a killed flip resumable.
pub fn flip(
    home: &Path,
    expected: Option<&Owner>,
    to: &str,
    machine: &str,
) -> Result<Owner, FlipError> {
    flip_observed(home, expected, to, machine, &mut |_| {})
}

/// [`flip`], calling `step` at each point a process can die.
pub fn flip_observed(
    home: &Path,
    expected: Option<&Owner>,
    to: &str,
    machine: &str,
    step: &mut dyn FnMut(Step),
) -> Result<Owner, FlipError> {
    if !token_ok(to) || !token_ok(machine) {
        return Err(FlipError::Failed(format!(
            "{to:?} on {machine:?} cannot be recorded as an owner"
        )));
    }
    let current = read_owner(home).map_err(FlipError::Failed)?;
    if let Some(held) = current.as_ref().filter(|held| held.fleet_id == to) {
        heal_record(home, held);
        return Ok(held.clone());
    }
    if current.as_ref() != expected {
        return Err(FlipError::Lost(current));
    }
    let next = Owner {
        fleet_id: to.to_string(),
        epoch: current.as_ref().map_or(0, |held| held.epoch) + 1,
        machine: machine.to_string(),
    };
    step(Step::BeforeClaim);
    if !claim_epoch(home, &next).map_err(FlipError::Failed)? {
        return match read_owner(home).map_err(FlipError::Failed)? {
            Some(held) if held.fleet_id == to => Ok(held),
            other => Err(FlipError::Lost(other)),
        };
    }
    step(Step::Claimed);
    // The claim has decided it. A record that cannot be written is healed by the next reader.
    let _ = write_record(home, &next);
    step(Step::Recorded);
    Ok(next)
}

/// This process's `<fleet root>/.skein`. `None` in a test that has not pinned a fleet root.
fn fleet_dir() -> Option<PathBuf> {
    let pinned = std::env::var_os("SKEIN_FLEET_ROOT").is_some_and(|root| !root.is_empty());
    (pinned || !in_test()).then(|| PathBuf::from(fleet_root()).join(".skein"))
}

/// The id kept in `dot`, `None` when there is none yet. One that is there and cannot be read is an
/// `Err`: this fleet has an id, and may be the volume's owner by it.
fn fleet_id_in(dot: &Path) -> Result<Option<String>, String> {
    let path = dot.join(FLEET_ID_FILE);
    let why = match fs::read_to_string(&path) {
        Ok(text) if token_ok(text.trim()) => return Ok(Some(text.trim().to_string())),
        Ok(_) => "it holds no id".to_string(),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => e.to_string(),
    };
    Err(format!(
        "this fleet's own id at {} cannot be read: {why}",
        path.display()
    ))
}

/// Whether the fleet of `dot` is `owner`.
fn is_ours(dot: &Path, owner: &Owner) -> Result<bool, String> {
    Ok(fleet_id_in(dot)?.as_deref() == Some(owner.fleet_id.as_str()))
}

/// This fleet's id, minted once. Linked into place, so two first starts agree on one.
fn ensure_fleet_id(dot: &Path) -> Result<String, String> {
    if let Some(id) = fleet_id_in(dot)? {
        return Ok(id);
    }
    let id = format!("fleet-{:016x}", crate::util::unguessable());
    let temp = dot.join(format!(".fleet-id.{id}"));
    fs::write(&temp, format!("{id}\n")).map_err(|e| format!("writing {}: {e}", temp.display()))?;
    let linked = fs::hard_link(&temp, dot.join(FLEET_ID_FILE));
    let _ = fs::remove_file(&temp);
    match linked {
        Ok(()) => Ok(id),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => fleet_id_in(dot)?
            .ok_or_else(|| format!("{} is unreadable", dot.join(FLEET_ID_FILE).display())),
        Err(e) => Err(format!("recording this fleet's id: {e}")),
    }
}

/// A label for the owner record. Identity is the fleet id; this is what a person reads, and the
/// name the take-over page and the two switches' refusals call this machine by.
///
/// The name the person gave this machine when there is one. The sandbox's hostname otherwise,
/// which is the sandbox's own name and not the Mac's: the Mac's is not visible from in here.
pub fn machine_name() -> String {
    fleet_dir()
        .and_then(|dot| named_machine(&dot))
        .unwrap_or_else(sandbox_hostname)
}

/// The sandbox's hostname, kept to what an owner record can hold.
fn sandbox_hostname() -> String {
    let name: String = fs::read_to_string("/proc/sys/kernel/hostname")
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    if name.is_empty() {
        "unknown".to_string()
    } else {
        name
    }
}

fn named_machine(dot: &Path) -> Option<String> {
    let text = fs::read_to_string(dot.join(MACHINE_FILE)).ok()?;
    let name = text.trim();
    machine_name_problem(name)
        .is_none()
        .then(|| name.to_string())
}

/// What is wrong with `name` as this machine's name, said for the person who typed it, or `None`.
/// The owner claim carries it between `:` separators, so it is held to the claim's own alphabet.
pub fn machine_name_problem(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("Give this machine a name, such as mac-studio.".to_string());
    }
    if name.len() > MACHINE_NAME_MAX {
        return Some(format!(
            "A machine name is at most {MACHINE_NAME_MAX} characters."
        ));
    }
    (!token_ok(name)).then(|| {
        "Use letters, digits, '.', '-' and '_' in a machine name, with no spaces: mac-studio, not \
         Mac Studio."
            .to_string()
    })
}

/// What this machine is called: the name the person gave it, if they have, and the sandbox's
/// hostname, which is what another machine is shown until they do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Machine {
    pub name: Option<String>,
    pub hostname: String,
}

/// This machine's name, read without writing anything.
pub fn machine_here() -> Machine {
    Machine {
        name: fleet_dir().and_then(|dot| named_machine(&dot)),
        hostname: sandbox_hostname(),
    }
}

/// **Name this machine** (SKEIN-1714): keep the name VM-local, beside `fleet-id`, so every claim
/// this fleet makes from now on carries it, and when this fleet owns the volume now, claim it again
/// under the new name, so a take-over page on another machine names this one as the person does.
///
/// The second claim is the next epoch, from the owner this fleet is, by the same exclusive link as
/// any claim: a take-over racing it has one winner, and when the take-over wins the name is kept
/// here and the volume is left to its new owner. Returns the volume's owner afterwards.
pub fn name_machine(home: &Path, name: &str) -> Result<Option<Owner>, String> {
    let name = name.trim();
    if let Some(why) = machine_name_problem(name) {
        return Err(why);
    }
    let dot = fleet_dir().ok_or("no fleet root is set")?;
    fs::create_dir_all(&dot).map_err(|e| format!("mkdir {}: {e}", dot.display()))?;
    write_atomic(
        &dot.join(MACHINE_FILE),
        &dot,
        format!("{name}\n").as_bytes(),
    )?;
    let Standing::Owner(owner) = standing(home) else {
        return Ok(read_owner(home).ok().flatten());
    };
    if owner.machine == name {
        return Ok(Some(owner));
    }
    let next = Owner {
        fleet_id: owner.fleet_id.clone(),
        epoch: owner.epoch + 1,
        machine: name.to_string(),
    };
    // A move this fleet stopped its boxes for goes on under the new epoch: its starts stay held and
    // the cutover still finds its backup.
    let held =
        moving_out(home).filter(|out| out.fleet_id == owner.fleet_id && out.epoch == owner.epoch);
    if claim_epoch(home, &next)? {
        if let Some(out) = held {
            let epoch = next.epoch;
            write_moving_out(home, &MovingOut { epoch, ..out })?;
        }
        let _ = write_record(home, &next);
        return Ok(Some(next));
    }
    Ok(read_owner(home).ok().flatten())
}

/// `mine` is this fleet's id, `None` when it has none yet.
fn fenced(home: &Path, dot: &Path, owner: &Owner, mine: Option<String>) -> String {
    format!(
        "this fleet does not own the volume at {home}.\n\
         It belongs to fleet {id} on {machine} (epoch {epoch}); this fleet is {mine}. Two fleets \
         on one volume would run the same boxes, so nothing was started.\n\
         If that fleet is still running, use it, or stop it first.\n\
         If it is gone, for example because this sandbox was rebuilt and lost its id, press Take \
         over this fleet in the cockpit, or run this inside this sandbox and start skein again:\n  \
         {skein} fleet-owner claim {id}",
        home = home.display(),
        id = owner.fleet_id,
        machine = owner.machine,
        epoch = owner.epoch,
        mine = mine.unwrap_or_else(|| "new and has no id yet".to_string()),
        skein = dot.join("skein").display(),
    )
}

fn receiving(home: &Path, dot: &Path) -> String {
    format!(
        "this sandbox was installed in receive mode, so it does not use the volume at {} until a \
         move makes it the owner.\n\
         If you meant it to be a normal install, remove {} and run bootstrap.sh again.",
        home.display(),
        dot.join(RECEIVE_MARKER).display()
    )
}

/// A refusal for this fleet's id, `why` it cannot be read ([`fleet_id_in`]).
fn id_unreadable(home: &Path, why: &str) -> String {
    format!(
        "cannot tell whether this fleet owns the volume at {}: {why}.\n\
         Nothing was started and nothing was changed. Make that file readable by the user skein \
         runs as, then start skein again. The volume's own record, {OWNER_FILE}, names the fleet \
         that owns it.",
        home.display()
    )
}

fn unreadable(home: &Path, why: &str) -> String {
    format!(
        "cannot tell which fleet owns the volume at {}: {why}.\n\
         Nothing was started. If no other fleet is using this volume, remove that file and start \
         skein again; the first fleet to start adopts it.",
        home.display()
    )
}

/// Refuse if this fleet is not the volume's owner.
///
/// With `adopt`, a volume nothing owns becomes this fleet's. A failure to adopt is a warning: a
/// volume with no owner keeps working as it did before fences existed. A box never adopts, because
/// what it sees at `$SKEIN_HOME` is its own cover.
pub fn ensure_owner(home: &Path, adopt: bool) -> Result<(), String> {
    let Some(dot) = fleet_dir() else {
        return Ok(());
    };
    if !home.is_dir() {
        return Ok(());
    }
    check(home, &dot, adopt)
}

fn check(home: &Path, dot: &Path, adopt: bool) -> Result<(), String> {
    let in_receive_mode = dot.join(RECEIVE_MARKER).exists();
    match read_owner(home).map_err(|why| unreadable(home, &why))? {
        None if in_receive_mode => Err(receiving(home, dot)),
        None => {
            let box_process = std::env::var_os("SKEIN_BOX").is_some_and(|b| !b.is_empty());
            if adopt && dot.is_dir() && !box_process {
                return adopt_volume(home, dot);
            }
            Ok(())
        }
        Some(owner) => {
            let mine = fleet_id_in(dot).map_err(|why| id_unreadable(home, &why))?;
            if mine.as_deref() != Some(owner.fleet_id.as_str()) {
                return Err(fenced(home, dot, &owner, mine));
            }
            heal_record(home, &owner);
            let _ = fs::remove_file(dot.join(RECEIVE_MARKER));
            Ok(())
        }
    }
}

fn adopt_volume(home: &Path, dot: &Path) -> Result<(), String> {
    let id = match ensure_fleet_id(dot) {
        Ok(id) => id,
        Err(why) => {
            eprintln!("skein: this fleet did not adopt its volume yet ({why})");
            return Ok(());
        }
    };
    match flip(home, None, &id, &machine_name()) {
        Ok(_) => Ok(()),
        Err(FlipError::Lost(Some(owner))) => Err(fenced(home, dot, &owner, Some(id))),
        Err(FlipError::Lost(None)) => Ok(()),
        Err(FlipError::Failed(why)) => {
            eprintln!("skein: this fleet did not adopt its volume yet ({why})");
            Ok(())
        }
    }
}

/// `skein fleet-owner claim <id>`: take the volume from the fleet named, which must be its owner.
///
/// The id is what makes this deliberate. A line copied from an old refusal cannot take the volume
/// from a fleet that has claimed it since.
///
/// On a fleet in receive mode this is a move's cutover, and the fleet named must have stopped its
/// boxes and written the backup this fleet was restored from ([`ensure_moved_out`]), unless
/// `source_gone`: the person says that fleet will never run again.
///
/// Answers what changed, and for a cutover from an sbx sandbox the offer to remove it
/// ([`removal_offer`]), which the caller shows last.
pub fn claim(
    home: &Path,
    from: &str,
    source_gone: bool,
) -> Result<(String, Option<String>), String> {
    let dot = fleet_dir().ok_or("no fleet root is set")?;
    // Read before the claim removes the marker: only a move's cutover offers anything.
    let offer = dot
        .join(RECEIVE_MARKER)
        .exists()
        .then(|| removal_offer(&dot))
        .flatten();
    let owner = read_owner(home)
        .map_err(|why| unreadable(home, &why))?
        .ok_or_else(|| {
            format!(
                "the volume at {} has no owner, so there is nothing to claim. The next fleet to \
                 start adopts it.",
                home.display()
            )
        })?;
    // A claim killed after its commit point left this fleet the owner, so running it again finds
    // the job done. It takes nothing from anyone, which is why the id named no longer matters.
    if is_ours(&dot, &owner)? {
        heal_record(home, &owner);
        let _ = fs::remove_file(dot.join(RECEIVE_MARKER));
        return Ok((
            format!(
                "this fleet ({}) already owns {} at epoch {}, so nothing changed.",
                owner.fleet_id,
                home.display(),
                owner.epoch
            ),
            offer,
        ));
    }
    if owner.fleet_id != from {
        return Err(format!(
            "the volume at {} belongs to {}, not {from}, so nothing changed. Check that fleet is \
             gone before claiming it.",
            home.display(),
            owner.fleet_id
        ));
    }
    if !source_gone {
        ensure_moved_out(home, &dot, &owner)?;
    }
    fs::create_dir_all(&dot).map_err(|e| format!("mkdir {}: {e}", dot.display()))?;
    let mine = ensure_fleet_id(&dot)?;
    let now = flip(home, Some(&owner), &mine, &machine_name()).map_err(|e| match e {
        FlipError::Lost(Some(held)) => format!(
            "fleet {} claimed the volume first, so this fleet did not",
            held.fleet_id
        ),
        FlipError::Lost(None) => "the volume no longer has an owner".to_string(),
        FlipError::Failed(why) => why,
    })?;
    let _ = fs::remove_file(dot.join(RECEIVE_MARKER));
    Ok((
        format!(
            "this fleet ({}) now owns {} at epoch {}. Fleet {from} is refused from here on.",
            now.fleet_id,
            home.display(),
            now.epoch
        ),
        offer,
    ))
}

/// VM-local, in a restored fleet's `.skein`: the sbx sandbox the backup it was restored from was
/// written in, by sbx's name for it (the bundle's manifest carries `$SANDBOX_NAME`). Absent when
/// that fleet was not in sbx.
pub const ARRIVED_SANDBOX: &str = "arrived-from-sandbox";

/// **The old sbx sandbox, offered for removal and never removed** (SKEIN-2003, "inform and offer,
/// never perform"). Once a move's cutover has taken the volume, the sandbox the fleet came from
/// holds nothing this fleet needs, but it still holds its host's disk, memory and CPUs, and it is
/// the way back while it exists. So the cost is said, the safe step (stop it, which frees memory
/// and CPUs and keeps it) is given, and the removal is a command for the person to copy and run on
/// the host, where sbx is. `None` when this fleet did not arrive from an sbx sandbox.
fn removal_offer(dot: &Path) -> Option<String> {
    let name = fs::read_to_string(dot.join(ARRIVED_SANDBOX)).ok()?;
    let name = name.trim();
    if !token_ok(name) {
        return None;
    }
    Some(format!(
        "The fleet this moved from ran in the sbx sandbox {name}. Its boxes are stopped and nothing \
         of it was deleted; everything it held is here, checked against the backup it wrote once \
         they stopped. Keeping it costs the disk it holds on its host, and memory and CPUs too \
         while it runs, and while it exists it is the way back.\n  \
         To free its memory and CPUs and keep it, run on that host, if it is still running:  \
         sbx stop {name}\n  \
         To free its disk as well, which cannot be undone:  sbx rm {name}"
    ))
}

/// What this fleet is to the volume, read without writing anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    /// No owner yet, or no fleet here to compare.
    Free,
    Owner(Owner),
    /// Another fleet owns the volume.
    Fenced(Owner),
    /// In receive mode, and not the owner.
    Receiving,
    Unreadable(String),
}

/// This process's standing on the volume at `home`.
pub fn standing(home: &Path) -> Standing {
    let Some(dot) = fleet_dir() else {
        return Standing::Free;
    };
    if !home.is_dir() {
        return Standing::Free;
    }
    let receiving = || dot.join(RECEIVE_MARKER).exists();
    match read_owner(home) {
        Err(why) => Standing::Unreadable(why),
        Ok(None) if receiving() => Standing::Receiving,
        Ok(None) => Standing::Free,
        Ok(Some(owner)) => match is_ours(&dot, &owner) {
            Err(why) => Standing::Unreadable(why),
            Ok(true) => Standing::Owner(owner),
            Ok(false) if receiving() => Standing::Receiving,
            Ok(false) => Standing::Fenced(owner),
        },
    }
}

/// This fleet's id, minting it if it has none: what a paired machine knows this one by
/// (SKEIN-1740). The same id a take-over or an adopted volume would mint, so pairing first and
/// adopting later agree on one.
pub fn fleet_id_minted() -> Result<String, String> {
    let dot = fleet_dir().ok_or_else(|| {
        "this test has not pinned $SKEIN_FLEET_ROOT, so it has no fleet to name".to_string()
    })?;
    fs::create_dir_all(&dot).map_err(|e| format!("making {}: {e}", dot.display()))?;
    ensure_fleet_id(&dot)
}

/// This fleet's id, if it has one. Never mints. An `Err` when it has one that cannot be read.
pub fn fleet_id_here() -> Result<Option<String>, String> {
    fleet_dir().map_or(Ok(None), |dot| fleet_id_in(&dot))
}

/// Refuse a box start: on a fleet that is not the volume's owner ([`ensure_owner`]), on one that
/// is giving the volume back ([`hold_starts`]), so a box started during a rollback cannot write
/// after its work was set aside, and on one that stopped its boxes for a move
/// ([`hold_for_move`]), so a box started after the backup cannot write work the move leaves
/// behind.
pub fn ensure_may_start(home: &Path) -> Result<(), String> {
    ensure_owner(home, false)?;
    let Some(dot) = fleet_dir() else {
        return Ok(());
    };
    if let (Some(out), Ok(Some(owner))) = (moving_out(home), read_owner(home)) {
        let mine = fleet_id_in(&dot)?;
        if mine.as_deref() == Some(out.fleet_id.as_str()) && out.epoch == owner.epoch {
            return Err(format!(
                "this fleet stopped its boxes for a move (`skein migrate send --stop`), so no box \
                 starts here until the fleet it moves to takes the volume over. To call the move \
                 off and start boxes here again, delete {}.",
                moving_out_path(home).display()
            ));
        }
    }
    let path = dot.join(ROLLING_BACK);
    match fs::read_to_string(&path) {
        Ok(to) => Err(format!(
            "this fleet is giving its volume back to fleet {to}, so no box starts here. Run \
             `skein migrate rollback {to}` again to finish that, or delete {} to call it off.",
            path.display(),
            to = to.trim()
        )),
        Err(_) => Ok(()),
    }
}

/// Put this fleet in receive mode for a move landing on it (`skein migrate receive --here`), as
/// `bootstrap.sh` does for a fleet installed to receive one: it does not use the volume until the
/// move's cutover makes it the owner, and that cutover checks the fleet the move came from stopped
/// its boxes for the backup this fleet was restored from ([`ensure_moved_out`]). Refused on the
/// volume's owner, which has nothing to take over.
pub fn mark_receiving(home: &Path) -> Result<(), String> {
    let dot = fleet_dir().ok_or("no fleet root is set")?;
    let mine = fleet_id_in(&dot)?;
    if let Some(owner) = read_owner(home)? {
        if mine.as_deref() == Some(owner.fleet_id.as_str()) {
            return Err(format!(
                "this fleet ({}) owns {}, so a move has nothing to land on here. Nothing changed. \
                 Receive the backup on the fleet the move goes to.",
                owner.fleet_id,
                home.display()
            ));
        }
    }
    fs::create_dir_all(&dot).map_err(|e| format!("creating {}: {e}", dot.display()))?;
    write_atomic(&dot.join(RECEIVE_MARKER), &dot, b"")
}

/// VM-local, in `.skein`: this fleet is giving the volume back to the fleet it names, so no box
/// starts here (`skein migrate rollback`).
const ROLLING_BACK: &str = "rolling-back";

/// Refuse box starts on this fleet from now on, because the volume is going back to `to`.
pub fn hold_starts(to: &str) -> Result<(), String> {
    let dot = fleet_dir().ok_or("this fleet has no root, so its starts cannot be held")?;
    fs::create_dir_all(&dot).map_err(|e| format!("creating {}: {e}", dot.display()))?;
    write_atomic(&dot.join(ROLLING_BACK), &dot, to.as_bytes())
}

/// Let box starts through again: the volume has gone back, so the fence refuses them now.
pub fn release_starts() {
    if let Some(dot) = fleet_dir() {
        let _ = fs::remove_file(dot.join(ROLLING_BACK));
    }
}

/// On the volume, beside `fleet-owner`: the fleet that stopped its boxes for a move, at the epoch
/// it owned the volume, and the backup it wrote once they were stopped (`skein migrate send
/// --stop`, SKEIN-1946). It holds that fleet's starts while it owns the volume at that epoch, and
/// it is what a move's cutover reads to know the source's work is all in the backup. Once the
/// volume moves on, a later epoch makes it stale, so a rollback lets the old fleet start again.
const MOVING_OUT: &str = "moving-out.json";

/// VM-local, in a restored fleet's `.skein`: the `created` stamp of the backup it was restored
/// from, which [`ensure_moved_out`] matches against the source's [`MovingOut`].
pub const ARRIVED_FROM: &str = "arrived-from";

/// What [`MOVING_OUT`] holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovingOut {
    pub fleet_id: String,
    pub epoch: u64,
    /// The `created` stamp of the backup written after the stop; `None` until it is whole.
    #[serde(default)]
    pub backup: Option<String>,
}

fn moving_out(home: &Path) -> Option<MovingOut> {
    serde_json::from_slice(&fs::read(home.join(MOVING_OUT)).ok()?).ok()
}

/// Where [`MOVING_OUT`] is: deleting it calls a move off.
pub fn moving_out_path(home: &Path) -> PathBuf {
    home.join(MOVING_OUT)
}

/// This fleet's id, when it owns the volume and so has something to move.
pub fn may_move_out(home: &Path) -> Result<(String, Owner), String> {
    let mine = fleet_id_here()?.ok_or(
        "this fleet has no id, so it has not run a box on this volume and has nothing to move. \
         Nothing changed.",
    )?;
    let owner = read_owner(home)?.ok_or(
        "the volume has no owner yet, so no fleet can take it over. Start skein once, which \
         adopts it, then run this again. Nothing changed.",
    )?;
    if owner.fleet_id != mine {
        return Err(format!(
            "the volume belongs to fleet {}, not this fleet ({mine}), so there is nothing here to \
             move. Nothing changed.",
            owner.fleet_id
        ));
    }
    Ok((mine, owner))
}

/// Hold this fleet's starts for a move: it must own the volume, and from now on no box starts
/// here while it does at this epoch. A record this fleet already holds at this epoch is kept,
/// backup and all, because its boxes have been stopped since that backup was written.
pub fn hold_for_move(home: &Path) -> Result<(), String> {
    let (mine, owner) = may_move_out(home)?;
    if moving_out(home).is_some_and(|out| out.fleet_id == mine && out.epoch == owner.epoch) {
        return Ok(());
    }
    write_moving_out(
        home,
        &MovingOut {
            fleet_id: mine,
            epoch: owner.epoch,
            backup: None,
        },
    )
}

/// Record the backup a move's source wrote once its boxes were stopped ([`hold_for_move`]).
pub fn record_move_backup(home: &Path, created: &str) -> Result<(), String> {
    let mut out = moving_out(home).ok_or_else(|| {
        format!(
            "{} is gone, so this fleet's starts are no longer held for the move. Run this again.",
            home.join(MOVING_OUT).display()
        )
    })?;
    out.backup = Some(created.to_string());
    write_moving_out(home, &out)
}

fn write_moving_out(home: &Path, out: &MovingOut) -> Result<(), String> {
    let json = serde_json::to_vec(out).map_err(|e| e.to_string())?;
    write_atomic(&home.join(MOVING_OUT), home, &json)
}

/// **A move's cutover takes only stopped work** (SKEIN-1946). On a fleet in receive mode, taking
/// the volume from `owner` is a move's cutover, and the source's boxes run on its own machine,
/// where this fleet cannot see or stop them. So the source stops them first and records it
/// ([`hold_for_move`]), and this refuses unless that record names `owner` at its epoch and the
/// backup it wrote after the stop is the one this fleet was restored from. Anything else would
/// leave behind whatever the source's boxes wrote after this fleet's backup, without a word.
///
/// A volume restored from a backup is owned by [`RESTORED_FLEET`], which runs no box anywhere, so
/// taking it needs no such record; nor does a fleet not in receive mode, which is taking back a
/// volume of its own.
fn ensure_moved_out(home: &Path, dot: &Path, owner: &Owner) -> Result<(), String> {
    if !dot.join(RECEIVE_MARKER).exists() || owner.fleet_id == RESTORED_FLEET {
        return Ok(());
    }
    let from = &owner.fleet_id;
    let out = moving_out(home).filter(|out| out.fleet_id == *from && out.epoch == owner.epoch);
    let Some(out) = out else {
        return Err(format!(
            "fleet {from} did not stop its boxes for this move, so anything they write after the \
             backup this fleet was restored from would stay behind on it. Nothing changed. On \
             fleet {from}, run `skein migrate send <file> --stop`, restore that file here with \
             `skein migrate receive`, then run this again. If fleet {from} is gone and will never \
             run again, run `skein fleet-owner claim {from} --source-gone`."
        ));
    };
    let Some(backup) = out.backup else {
        return Err(format!(
            "fleet {from} stopped its boxes for this move but did not finish the backup it writes \
             after the stop. Nothing changed. Run `skein migrate send <file> --stop` on fleet \
             {from} again, restore that file here, then run this again."
        ));
    };
    let arrived = fs::read_to_string(dot.join(ARRIVED_FROM)).unwrap_or_default();
    if arrived.trim() != backup {
        return Err(format!(
            "this fleet was not restored from the backup fleet {from} wrote after stopping its \
             boxes (made {backup}), so what they wrote before that stop would stay behind. \
             Nothing changed. Restore that backup here in place of this one, then run this again."
        ));
    }
    Ok(())
}

/// The CLI line that does what the cockpit's button does.
pub fn claim_command(owner: &Owner) -> Option<String> {
    Some(format!(
        "{} fleet-owner claim {}",
        fleet_dir()?.join("skein").display(),
        owner.fleet_id
    ))
}

/// Stop the log reader writing to the volume. VM-local, and written before the server prints.
pub fn hold_log() {
    if let Some(dot) = fleet_dir() {
        // state-paths: the fleet's own `.skein/private`, under the fleet root, not the home
        let private = dot.join("private");
        if fs::create_dir_all(&private).is_ok() {
            let _ = fs::write(private.join(LOG_HOLD), "");
        }
    }
}

/// Let the log reader write to the volume again. Said when this fleet owns the volume, so it also
/// forgets that it was once taken over.
pub fn release_log() {
    if let Some(dot) = fleet_dir() {
        // state-paths: the fleet's own `.skein/private`, under the fleet root, not the home
        let _ = fs::remove_file(dot.join("private").join(LOG_HOLD));
        // state-paths: the fleet's own `.skein/private`, under the fleet root, not the home
        let _ = fs::remove_file(dot.join("private").join(STEPPED_BACK));
    }
}

/// A running owner's last word, as `fleet-owner.seen` holds it.
///
/// It names the fleet and epoch that wrote it, so a beat written by an owner in the moment after it
/// was taken over is never read as the new owner's.
#[derive(Debug, Serialize, Deserialize)]
struct Seen {
    fleet_id: String,
    epoch: u64,
    /// Unix seconds, on the writer's clock.
    at: u64,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What one beat of a running server found.
#[derive(Debug, PartialEq, Eq)]
pub enum Beat {
    /// Still the owner, and `fleet-owner.seen` now says so.
    Owner,
    /// Another fleet holds the volume now. Nothing was written to it.
    Lost(Owner),
    /// Neither: no owner, no fleet here, or a volume that could not be read. Not a take-over, so
    /// a server carries on rather than stopping over a read that failed once.
    Unsure,
}

/// The running server's check, every [`BEAT_EVERY`] (SKEIN-1624).
///
/// Ownership used to be asked only at server start, box start and in the CLI, so a server that was
/// taken over kept running and writing until somebody restarted it. The check comes **before** the
/// write: a server that has lost the volume writes nothing to it, not even this.
///
/// It takes nothing. A take-over is only ever pressed by a person on the other machine; this is the
/// old owner noticing, and stepping back.
pub fn beat(home: &Path) -> Beat {
    match standing(home) {
        Standing::Owner(owner) => {
            let seen = Seen {
                fleet_id: owner.fleet_id,
                epoch: owner.epoch,
                at: unix_now(),
            };
            if let Ok(json) = serde_json::to_vec(&seen) {
                let _ = write_atomic(&home.join(SEEN_FILE), home, &json);
            }
            Beat::Owner
        }
        Standing::Fenced(owner) => {
            if let Some(dot) = fleet_dir() {
                // state-paths: the fleet's own `.skein/private`, under the fleet root, not the home
                let private = dot.join("private");
                if fs::create_dir_all(&private).is_ok() {
                    let _ = fs::write(private.join(STEPPED_BACK), unix_now().to_string());
                }
            }
            Beat::Lost(owner)
        }
        _ => Beat::Unsure,
    }
}

/// How many seconds ago `owner`'s running server last said it was there, or `None` when it never
/// has (an owner that has not run since it took the volume, or a skein older than the beat).
///
/// Measured against this machine's clock, so a skew between the two machines shows in it; a beat
/// from the future reads as now.
pub fn last_heard(home: &Path, owner: &Owner) -> Option<u64> {
    let text = fs::read(home.join(SEEN_FILE)).ok()?;
    let seen: Seen = serde_json::from_slice(&text).ok()?;
    (seen.fleet_id == owner.fleet_id && seen.epoch == owner.epoch)
        .then(|| unix_now().saturating_sub(seen.at))
}

/// When this fleet's running server found it had been taken over and stopped (Unix seconds), if it
/// has since. Cleared when this fleet owns the volume again.
pub fn stepped_back_at() -> Option<u64> {
    // state-paths: the fleet's own `.skein/private`, under the fleet root, not the home
    let text = fs::read_to_string(fleet_dir()?.join("private").join(STEPPED_BACK)).ok()?;
    text.trim().parse().ok()
}

/// What a take-over did.
#[derive(Debug, PartialEq, Eq)]
pub enum Took {
    /// This fleet is now the owner.
    Now(Owner),
    /// It already was, so nothing changed.
    Already(Owner),
}

/// Why a take-over was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum TakeOverError {
    /// The volume is no longer held by the owner the person was shown.
    Stale(Option<Owner>),
    Failed(String),
}

/// Take the volume from the owner the person was shown, and only from that owner.
pub fn take_over(home: &Path, fleet_id: &str, epoch: u64) -> Result<Took, TakeOverError> {
    let dot = fleet_dir().ok_or_else(|| TakeOverError::Failed("no fleet root is set".into()))?;
    let current = read_owner(home).map_err(TakeOverError::Failed)?;
    let Some(owner) = current else {
        return Err(TakeOverError::Stale(None));
    };
    if is_ours(&dot, &owner).map_err(TakeOverError::Failed)? {
        return Ok(Took::Already(owner));
    }
    if owner.fleet_id != fleet_id || owner.epoch != epoch {
        return Err(TakeOverError::Stale(Some(owner)));
    }
    ensure_moved_out(home, &dot, &owner).map_err(TakeOverError::Failed)?;
    fs::create_dir_all(&dot).map_err(|e| TakeOverError::Failed(format!("{e}")))?;
    let mine = ensure_fleet_id(&dot).map_err(TakeOverError::Failed)?;
    let now = flip(home, Some(&owner), &mine, &machine_name()).map_err(|e| match e {
        FlipError::Lost(held) => TakeOverError::Stale(held),
        FlipError::Failed(why) => TakeOverError::Failed(why),
    })?;
    let _ = fs::remove_file(dot.join(RECEIVE_MARKER));
    Ok(Took::Now(now))
}

/// The owner a restored volume names until a person takes it over. No fleet has this id, so every
/// fleet is fenced from it, and the fleet the backup came from may still be running.
pub const RESTORED_FLEET: &str = "restored-backup";
const RESTORED_MACHINE: &str = "a-backup";

/// Make a restored volume wait for a take-over. Safe to repeat on an interrupted restore.
pub fn mark_restored(home: &Path) -> Result<(), String> {
    // `flip` answers Ok when the volume already names this owner, which is the repeat.
    match flip(home, None, RESTORED_FLEET, RESTORED_MACHINE) {
        Ok(_) => Ok(()),
        Err(FlipError::Lost(_)) => Err("this restore already has another owner".to_string()),
        Err(FlipError::Failed(why)) => Err(why),
    }
}

/// One line for `skein doctor` and `skein fleet-owner`.
pub fn describe(home: &Path) -> String {
    let mine = match fleet_id_here() {
        Ok(mine) => mine,
        Err(why) => return format!("unreadable: {why}"),
    };
    match read_owner(home) {
        Err(why) => format!("unreadable: {why}"),
        Ok(None) => "no owner yet; the next fleet to start adopts this volume".to_string(),
        Ok(Some(owner)) if mine.as_deref() == Some(owner.fleet_id.as_str()) => {
            format!("this fleet ({}, epoch {})", owner.fleet_id, owner.epoch)
        }
        Ok(Some(owner)) => format!(
            "FENCED: owned by {} on {} (epoch {}); this fleet is {}. To take it over once that \
             fleet is gone: skein fleet-owner claim {}",
            owner.fleet_id,
            owner.machine,
            owner.epoch,
            mine.as_deref().unwrap_or("new and has no id yet"),
            owner.fleet_id
        ),
    }
}

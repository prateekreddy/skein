//! Each paired machine's status, with its age (SKEIN-1741, `docs/designs/jobs-on-another-machine.md`,
//! "Finding and trusting each other without a hub"): the design's Signal, a level per peer at a
//! declared cadence of [`LOOK_EVERY`].
//!
//! # Heard from two ways
//!
//! A look ([`look_once`]) tells every peer this machine has an address for its status and hears
//! theirs, over [`super::pair::hello`]. A peer this machine has no address for (it joined with a
//! code made here and never made one of its own) cannot be asked, but it asks this one on its own
//! looks, and the machine port's hello route records what it said ([`heard_from`]). So both rows
//! of a pairing have a status whenever either side can reach the other.
//!
//! # Kept in this process, not on the volume
//!
//! A status is a reading, not a record: it is worth something only with its age, and it is
//! replaced every few seconds. Writing it to the volume every look would be a write a minute per
//! peer for a value nobody reads after a restart, and a restart reads "not heard from yet" until
//! the first look, ten seconds later. What a peer *said* that outlives a look, that it forgot this
//! machine, is a record and is on the volume (`super::pair::was_forgotten_by`).
//!
//! # Never "dead"
//!
//! A peer that does not answer keeps the last status it gave and its time, and the page says "not
//! heard from since 14:02". skein cannot tell a sleeping Mac from a lost one, and does nothing
//! about either (DECISIONS.md: no building for lost machines).

use super::pair::{Hello, Peer, Unheard};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

/// How often each peer is asked. A chosen figure, not a measured one (the design's 10 s).
pub const LOOK_EVERY: Duration = Duration::from_secs(10);

/// How old a status may be and still be the peer's status now: three looks. Past it the page says
/// when the peer was last heard from instead, which is the design's 30 s, the age past which a job
/// is not sent.
pub const FRESH_FOR: Duration = Duration::from_secs(30);

/// [`LOOK_EVERY`], or `$SKEIN_MACHINE_LOOK` whole seconds, which exists so the two-server tests
/// see a look in a second rather than ten.
pub fn look_every() -> Duration {
    std::env::var("SKEIN_MACHINE_LOOK")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| *s > 0)
        .map(Duration::from_secs)
        .unwrap_or(LOOK_EVERY)
}

/// What this machine last heard from one peer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Heard {
    /// Unix seconds: the last time it answered a look or asked this machine itself.
    pub at: Option<u64>,
    /// What it said then.
    pub status: Option<Hello>,
    /// Unix seconds: the last look that did not reach it, when that is later than `at`.
    pub missed_at: Option<u64>,
    /// Why that look did not reach it.
    pub missed: Option<String>,
}

fn heard_map() -> std::sync::MutexGuard<'static, BTreeMap<String, Heard>> {
    static HEARD: Mutex<BTreeMap<String, Heard>> = Mutex::new(BTreeMap::new());
    HEARD.lock().unwrap_or_else(|e| e.into_inner())
}

/// What this machine has heard from `fleet_id` since it started, if anything.
pub fn heard(fleet_id: &str) -> Option<Heard> {
    heard_map().get(fleet_id).cloned()
}

/// `fleet_id` said `status` at `now`, answering a look or asking this machine. A status that names
/// another fleet is not taken.
pub fn heard_from(fleet_id: &str, status: Hello, now: u64) {
    if status.fleet_id != fleet_id {
        return;
    }
    let mut map = heard_map();
    let h = map.entry(fleet_id.to_string()).or_default();
    h.at = Some(now);
    h.status = Some(status);
    h.missed_at = None;
    h.missed = None;
}

/// A look at `fleet_id` reached nothing at `now`, for `why`. What it said last is kept.
pub fn missed(fleet_id: &str, why: &str, now: u64) {
    let mut map = heard_map();
    let h = map.entry(fleet_id.to_string()).or_default();
    h.missed_at = Some(now);
    h.missed = Some(why.to_string());
}

/// Forget what was heard from `fleet_id`: it is not paired any more.
pub fn drop_heard(fleet_id: &str) {
    heard_map().remove(fleet_id);
}

/// One look at every peer this machine has an address for: tell each `ours`, and record what it
/// answers. A peer that answers that it does not know this machine forgot it, and is forgotten here
/// too, with a note for the Fleet page ([`super::pair::was_forgotten_by`]). Each peer in turn, so a
/// look takes as long as its slowest unreachable peer's connect timeout; with the handful of
/// machines a person pairs that is the trade for one thread.
pub fn look_once(home: &Path, ours: &Hello, now: impl Fn() -> u64) {
    let peers: Vec<Peer> = super::pair::peers(home);
    // A peer forgotten since its last look leaves nothing behind in the readings.
    {
        let mut map = heard_map();
        map.retain(|id, _| peers.iter().any(|p| &p.fleet_id == id));
    }
    for peer in peers.into_iter().filter(|p| p.address.is_some()) {
        match super::pair::hello(home, &peer.fleet_id, ours) {
            Ok(status) => heard_from(&peer.fleet_id, status, now()),
            Err(Unheard::Forgot(why)) => match super::pair::was_forgotten_by(home, &peer, now()) {
                Ok(_) => drop_heard(&peer.fleet_id),
                Err(e) => missed(&peer.fleet_id, &format!("{why}; and {e}"), now()),
            },
            Err(Unheard::Missed(why)) => missed(&peer.fleet_id, &why, now()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(fleet: &str) -> Hello {
        Hello {
            fleet_id: fleet.into(),
            machine: "mini-01".into(),
            protocol: super::super::pair::PROTOCOL,
            arch: "aarch64".into(),
            cores: 8,
            cores_free: Some(6),
            holds_repos: true,
            takes_jobs: false,
        }
    }

    /// **A missed look keeps what the peer said last, with its time, and a status naming another
    /// fleet is not taken.** What would make it fail: `missed` clearing `at` or `status` (the page
    /// would say "not heard from yet" of a machine heard from a minute ago), `heard_from` leaving
    /// an earlier miss in place (a peer that answered would still read as missed), or the fleet
    /// check removed (one peer's answer drawn on another's row).
    #[test]
    fn a_missed_look_keeps_the_last_status_and_its_time() {
        let id = "fleet-look-kept";
        drop_heard(id);
        heard_from(id, status(id), 100);
        missed(id, "nothing answered", 110);
        let h = heard(id).unwrap();
        assert_eq!(h.at, Some(100), "the time it was last heard from went");
        assert_eq!(h.status, Some(status(id)), "what it said last went");
        assert_eq!(
            (h.missed_at, h.missed.as_deref()),
            (Some(110), Some("nothing answered"))
        );
        heard_from(id, status(id), 120);
        let h = heard(id).unwrap();
        assert_eq!((h.at, h.missed_at, h.missed), (Some(120), None, None));
        heard_from(id, status("fleet-someone-else"), 130);
        assert_eq!(
            heard(id).unwrap().at,
            Some(120),
            "another fleet's status was taken"
        );
        drop_heard(id);
        assert_eq!(heard(id), None);
    }
}

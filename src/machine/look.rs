//! Each paired machine's status, with its age (SKEIN-1741, `docs/designs/jobs-on-another-machine.md`,
//! "Finding and trusting each other without a hub"): the design's Signal, a level per peer at a
//! declared cadence of [`LOOK_EVERY`].
//!
//! # Heard from two ways
//!
//! A look ([`look_once`]) tells every peer this machine has an address for its status and hears
//! theirs, over [`super::pair::hello`]. A peer this machine has no way to cannot be asked, but it
//! asks this one on its own looks, and the machine port's hello route records what it said
//! ([`heard_from`]). So both rows of a pairing have a status whenever either side can reach the
//! other, and [`Heard`] keeps the two apart, so the page can say which way works.
//!
//! # Finding the way back
//!
//! A status says where its machine is reached ([`super::pair::Hello::reached_at`]). Whatever asks a
//! peer it has no address for, or whose address did not answer, tries those
//! ([`super::call::Link`]), and a look asks every peer: that is how pairing once, on one machine, ends with both reaching each other where they can.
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
use std::collections::{BTreeMap, BTreeSet};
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
    /// Unix seconds: the last time it answered this machine, so this machine reaches it.
    pub answered_at: Option<u64>,
    /// Unix seconds: the last time it asked this machine, so it reaches this machine.
    pub asked_at: Option<u64>,
}

/// Which of the two ways a status came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Came {
    /// It answered this machine.
    Answered,
    /// It asked this machine.
    Asked,
}

fn heard_map() -> std::sync::MutexGuard<'static, BTreeMap<String, Heard>> {
    static HEARD: Mutex<BTreeMap<String, Heard>> = Mutex::new(BTreeMap::new());
    HEARD.lock().unwrap_or_else(|e| e.into_inner())
}

/// What this machine has heard from `fleet_id` since it started, if anything.
pub fn heard(fleet_id: &str) -> Option<Heard> {
    heard_map().get(fleet_id).cloned()
}

/// `fleet_id` said `status` at `now`, and it `came` one way or the other. A status that names
/// another fleet is not taken. Only an answer ends a miss: a peer that asks this machine is no
/// nearer to being reached from it. A name it did not have before is its name here from now on.
pub fn heard_from(home: &Path, fleet_id: &str, status: Hello, came: Came, now: u64) {
    if status.fleet_id != fleet_id {
        return;
    }
    // One that could not be written is written at the next.
    let _ = super::pair::now_called(home, fleet_id, &status.machine);
    let mut map = heard_map();
    let h = map.entry(fleet_id.to_string()).or_default();
    h.at = Some(now);
    h.status = Some(status);
    match came {
        Came::Answered => {
            h.answered_at = Some(now);
            h.missed_at = None;
            h.missed = None;
        }
        Came::Asked => h.asked_at = Some(now),
    }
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

/// One look at every peer: tell each `ours`, and record what it answers. A peer that answers that it
/// does not know this machine forgot it, and is forgotten here too, with a note for the page
/// (`ended`, which ends the pairing here as well). Each peer is asked on a thread of its own, and
/// one that has not answered [`WAIT`] after is left to its thread: it holds up neither this look nor
/// the next, in which it is not asked a second time.
pub fn look_once(home: &Path, ours: &Hello, now: fn() -> u64, ended: Ended) {
    look_for(WAIT, home, ours, now, ended)
}

/// What ends the pairing with a machine that forgot this one, for whoever looks.
pub type Ended = fn(&Path, &Peer) -> Result<(), String>;

/// How long a look waits for the peers that have not answered: a look and [`LOOK_EVERY`] after it
/// together are well within [`FRESH_FOR`].
const WAIT: Duration = Duration::from_secs(5);

/// A peer being asked, until this goes.
struct Asking(String);

static ASKING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

impl Asking {
    /// `None` while it is being asked already.
    fn of(fleet_id: &str) -> Option<Asking> {
        let mut all = ASKING.lock().unwrap_or_else(|e| e.into_inner());
        all.insert(fleet_id.into()).then(|| Asking(fleet_id.into()))
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        let mut all = ASKING.lock().unwrap_or_else(|e| e.into_inner());
        all.remove(&self.0);
    }
}

fn look_for(wait: Duration, home: &Path, ours: &Hello, now: fn() -> u64, ended: Ended) {
    let peers: Vec<Peer> = super::pair::peers(home);
    // A peer forgotten since its last look leaves nothing behind in the readings.
    {
        let mut map = heard_map();
        map.retain(|id, _| peers.iter().any(|p| &p.fleet_id == id));
    }
    // Each thread holds an end of this until it is done, so it closes once all of them are.
    let (asking, all) = std::sync::mpsc::channel::<()>();
    for peer in peers {
        let Some(one) = Asking::of(&peer.fleet_id) else {
            continue;
        };
        let (home, ours, asking) = (home.to_path_buf(), ours.clone(), asking.clone());
        std::thread::spawn(move || {
            look_at(&home, &peer, &ours, now, ended);
            drop(one);
            drop(asking);
        });
    }
    drop(asking);
    let _ = all.recv_timeout(wait);
}

fn look_at(home: &Path, peer: &Peer, ours: &Hello, now: fn() -> u64, ended: Ended) {
    let id = &peer.fleet_id;
    // Asked at the address on record, or wherever else it answers (`Link`).
    let asked = super::pair::hello(home, id, ours);
    match asked {
        Ok(status) => heard_from(home, id, status, Came::Answered, now()),
        Err(Unheard::Forgot(why)) => {
            if let Err(e) = ended(home, peer) {
                missed(id, &format!("{why}; and {e}"), now());
            }
        }
        // It has no address to have missed it at: it is the one that asks.
        Err(Unheard::Missed(_)) if peer.address.is_none() => {}
        Err(Unheard::Missed(why)) => missed(id, &why, now()),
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
            ..Hello::default()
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
        let home = &crate::testutil::tempdir();
        drop_heard(id);
        heard_from(home, id, status(id), Came::Answered, 100);
        missed(id, "nothing answered", 110);
        let h = heard(id).unwrap();
        assert_eq!(h.at, Some(100), "the time it was last heard from went");
        assert_eq!(h.status, Some(status(id)), "what it said last went");
        assert_eq!(
            (h.missed_at, h.missed.as_deref()),
            (Some(110), Some("nothing answered"))
        );
        heard_from(home, id, status(id), Came::Answered, 120);
        let h = heard(id).unwrap();
        assert_eq!((h.at, h.missed_at, h.missed), (Some(120), None, None));
        heard_from(home, id, status("fleet-someone-else"), Came::Answered, 130);
        assert_eq!(
            heard(id).unwrap().at,
            Some(120),
            "another fleet's status was taken"
        );
        // Fails if an ask is taken for an answer: this machine still does not reach that one.
        missed(id, "nothing answered", 140);
        heard_from(home, id, status(id), Came::Asked, 150);
        let h = heard(id).unwrap();
        assert_eq!(
            (h.at, h.asked_at, h.answered_at),
            (Some(150), Some(150), Some(120))
        );
        assert_eq!(h.missed.as_deref(), Some("nothing answered"));
        drop_heard(id);
        assert_eq!(heard(id), None);
    }

    /// **A machine that takes the connection and says nothing holds up neither the look nor the next
    /// one, and is asked by one thread at a time**; the others are heard from meanwhile.
    ///
    /// What would make it fail: `look_for` waiting for every peer (15 s for the handshake, so the
    /// others' status is past [`FRESH_FOR`] at the look after), or asking a silent one again at each
    /// look (a second connection).
    #[test]
    fn a_silent_machine_does_not_make_the_others_stale() {
        use crate::machine::pair::{Peer, PROTOCOL};
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let said = serde_json::to_vec(&status("f1ee7mini")).unwrap();
        let answers = Box::new(move |_: &str, _: &[u8]| Some((200, said.clone())));
        let well = crate::machine::call::tests::stand_in(&home, Some(PROTOCOL), answers);
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ill = Peer {
            fleet_id: "fleet-silent".into(),
            name: "studio".into(),
            address: Some(silent.local_addr().unwrap().to_string()),
            ..well.clone()
        };
        let record = crate::state::home::machine(&home).join("peers.json");
        crate::jobs::write_json(&record, &[&ill, &well]).unwrap();
        drop_heard(&well.fleet_id);

        let wait = Duration::from_secs(2);
        let look = || {
            let began = std::time::Instant::now();
            look_for(wait, &home, &status("fleet-ours"), || 100, |_, _| Ok(()));
            assert_eq!(heard(&well.fleet_id).unwrap().at, Some(100));
            drop_heard(&well.fleet_id);
            began.elapsed()
        };
        let first = look();
        assert!(first < wait * 3, "the look waited {first:?}");
        let second = look();
        assert!(second < wait, "the next look waited for it too: {second:?}");
        silent.set_nonblocking(true).unwrap();
        assert!(silent.accept().is_ok(), "it was not asked");
        assert!(silent.accept().is_err(), "it was asked twice at once");
    }
}

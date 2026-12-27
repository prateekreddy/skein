//! A repo moved straight to a paired machine (SKEIN-1805, `docs/designs/move-a-repo.md` §1, §4
//! and §6): the pinned routes of the machine port that carry it, and the source's half of
//! each, sent through [`crate::machine::call`] as a job's files are.
//!
//! 1. **Room** ([`ROOM_PATH`]). Before anything stops here, the target is asked whether it would
//!    take the repo: its Holds repos and boxes switch, the repo or its boxes already there, and its
//!    free room ([`crate::volume::import_refusal`]). A refusal is said in the dialog and nothing is
//!    touched.
//! 2. **Send** ([`SEND_PATH`]). The bundle, packed here as a move by file packs it, streamed as it
//!    is read. The target writes it to its own disk as it arrives and, once it is whole, imports it
//!    as `skein receive-repo` does ([`crate::volume::receive_repo_once`]): archived, checked, and answering the
//!    code its import ends with ([`crate::repos::arrival_code`]). Whether the move still goes on is
//!    asked of its record before every chunk ([`Sending`]): called off, the stream stops short,
//!    which the target discards. While the target imports, Cancel ends the wait, and so does a
//!    target that no longer says it is importing ([`IMPORTING_PATH`]). A source that restarted asks
//!    there what became of what it sent ([`ask_became`]).
//! 3. **Start** ([`START_PATH`]). The source records the arrival with that code
//!    ([`crate::repos::confirm_arrival`]) and carries its answer back, and the target starts the
//!    repo and the boxes that were running when the move began
//!    ([`crate::sandbox::start_arrived_repo`]). The same two codes a move by file has the person
//!    carry, carried by the link.

use crate::machine::call::{Link, Reply, Route, Who};
use crate::machine::pair::Peer;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The machine port's route a source asks whether this machine would take a repo.
pub const ROOM_PATH: &str = "/machine/repos/room";
/// The route a repo's bundle is streamed to.
pub const SEND_PATH: &str = "/machine/repos/send";
/// The route that carries the source's answer back, which starts the repo there.
pub const START_PATH: &str = "/machine/repos/start";

pub static ROOM: Route = Route {
    path: ROOM_PATH,
    who: Who::SameSkein,
    asks: Some(2 << 20),
    // Past this the machine is not answering now.
    wait: Duration::from_secs(30),
    answers: 1 << 20,
};
/// The target may take long to import a whole repo once its stream is in: it checks every unit's
/// hash, reads every object of the mirror and asks GitHub which identity reaches it.
pub static SEND: Route = Route {
    path: SEND_PATH,
    asks: None,
    wait: Duration::from_secs(3 * 3600),
    ..ROOM
};
pub static IMPORTING: Route = Route {
    path: IMPORTING_PATH,
    ..ROOM
};
/// It starts the boxes that were running before it answers.
pub static START: Route = Route {
    path: START_PATH,
    wait: Duration::from_secs(600),
    ..ROOM
};

/// The route a source asks whether this machine is taking a repo in now ([`still_importing`]), and
/// whether the one it sent has landed ([`ask_became`]).
pub const IMPORTING_PATH: &str = "/machine/repos/importing";
/// How often a source that waits for an import asks whether it still runs there, and for how long
/// that may go without a yes before the wait ends. The answer of an import that ended crosses the
/// link in that time if it can, and a link that was down can come back.
const PATIENCE: Patience = Patience {
    ask: Duration::from_secs(30),
    without_a_yes: Duration::from_secs(300),
};

/// What the source asks before anything stops: the repo, its boxes, and the bytes that land under
/// the target's home (the bundle while it is imported, then the repo's directory and its rules)
/// and under its fleet root (the boxes).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomAsk {
    pub id: String,
    pub boxes: Vec<String>,
    /// The fleet root its boxes run under. Empty from a skein that did not say it.
    #[serde(default)]
    pub fleet_root: String,
    pub home_bytes: u64,
    pub fleet_bytes: u64,
}

/// What the target answers once a repo's stream is in and imported.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Landed {
    pub repo: String,
    /// The code its import ended with, which only the machine that packed the bundle accepts.
    pub code: String,
    pub said: String,
}

/// Which copy a source asks after: the repo, and the code an import of its bundle ends with.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BecameAsk {
    pub id: String,
    pub code: String,
}

/// What became of it: whether the target is taking a repo in now, and whether that copy is there,
/// checked, and waiting to be started.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Became {
    pub importing: bool,
    pub waiting: bool,
}

/// The source's answer, carried back to start the repo there.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartAsk {
    pub id: String,
    pub answer: String,
}

/// What the target answers once it has started the repo.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Started {
    #[serde(default)]
    pub started: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// One JSON request to `peer` and its JSON answer, or the sentence to say: the far side's own
/// when it refused, or that it did not answer.
fn ask<T: serde::de::DeserializeOwned>(
    home: &Path,
    peer: &Peer,
    route: &Route,
    body: &impl Serialize,
) -> Result<T, String> {
    read(peer, reply_of(home, peer, route, body)?)
}

fn reply_of(
    home: &Path,
    peer: &Peer,
    route: &Route,
    body: &impl Serialize,
) -> Result<Reply, String> {
    Link::to(home, peer)
        .ask(route, body)
        .map_err(|why| format!("{} did not answer: {why}", peer.name))
}

fn read<T: serde::de::DeserializeOwned>(peer: &Peer, reply: Reply) -> Result<T, String> {
    reply.done()?.read().ok_or_else(|| {
        format!(
            "{} answered, but not as this skein does: it runs a different skein. Update both \
             machines, then move it again.",
            peer.name
        )
    })
}

/// **Ask `peer` whether it would take the repo**, before anything stops here. `Err` is its reason,
/// in the dialog's words, or that it did not answer.
pub fn ask_room(home: &Path, peer: &Peer, room: &RoomAsk) -> Result<(), String> {
    ask::<serde_json::Value>(home, peer, &ROOM, room).map(|_| ())
}

/// A stream to another machine, as whoever sends it follows it.
pub struct Sending {
    /// The bytes written so far.
    pub sent: Arc<AtomicU64>,
    /// Whether the move goes on: asked before each chunk and while the target imports, and with
    /// `true` before the last chunk, which goes only once that is written down, since from then on
    /// the target may have the whole copy.
    pub goes_on: Box<dyn Fn(bool) -> bool + Send + Sync>,
}

impl Default for Sending {
    fn default() -> Self {
        Sending {
            sent: Arc::default(),
            goes_on: Box::new(|_| true),
        }
    }
}

/// How long to wait for an import nobody hears of ([`PATIENCE`]).
#[derive(Clone, Copy)]
struct Patience {
    ask: Duration,
    without_a_yes: Duration,
}

/// Whether `peer` is taking a repo in now. A skein that does not know the question is taken to be:
/// it answered, and cannot say otherwise. One that is only starting takes nothing in, and has not
/// said yes.
pub fn still_importing(home: &Path, peer: &Peer) -> Result<bool, String> {
    let reply = Link::to(home, peer).ask(&IMPORTING, &serde_json::json!({}))?;
    if reply.status == 503 {
        return Err(reply.said());
    }
    let said = reply
        .done()
        .ok()
        .and_then(|r| r.read::<serde_json::Value>());
    Ok(said.and_then(|v| v["importing"].as_bool()).unwrap_or(true))
}

/// The wait for `peer`'s import, asked about on a thread of its own so that Cancel is not kept
/// waiting for a machine that does not answer. Each call says whether to go on.
fn while_it_imports(
    peer: String,
    patience: Patience,
    ask: impl Fn() -> Result<bool, String> + Send + 'static,
) -> impl FnMut() -> Result<(), String> {
    let (say, hear) = std::sync::mpsc::channel();
    let mut asker = Some(move || loop {
        std::thread::sleep(patience.ask);
        // Nobody hears once the wait is over.
        if say.send(ask()).is_err() {
            return;
        }
    });
    let mut yes = Instant::now();
    let mut last = Ok(true);
    move || {
        if let Some(asker) = asker.take() {
            std::thread::spawn(asker);
            yes = Instant::now();
        }
        for said in hear.try_iter() {
            if said == Ok(true) {
                yes = Instant::now();
            }
            last = said;
        }
        if yes.elapsed() < patience.without_a_yes {
            return Ok(());
        }
        Err(match &last {
            Ok(_) => format!(
                "{peer} is not importing it any more, and how the import ended did not reach here."
            ),
            Err(why) => format!("{peer} stopped answering: {why}"),
        })
    }
}

/// **Stream the bundle at `file` to `peer` and wait for its import**: the bytes read and written a
/// megabyte at a time, counted in `sending`. Cancel stops it short, or ends the wait; so does a
/// machine that takes no more of it, or that no longer says it is importing ([`PATIENCE`]), as on a
/// link that died without a word.
/// Answers what the target said once the copy is imported and checked there.
pub fn send_bundle(
    home: &Path,
    peer: &Peer,
    file: &Path,
    sending: &Sending,
) -> Result<Landed, String> {
    let (home_, peer_) = (home.to_path_buf(), peer.clone());
    let ask = move || still_importing(&home_, &peer_);
    send_while(home, peer, file, sending, PATIENCE, ask)
}

fn send_while(
    home: &Path,
    peer: &Peer,
    file: &Path,
    sending: &Sending,
    patience: Patience,
    ask: impl Fn() -> Result<bool, String> + Send + 'static,
) -> Result<Landed, String> {
    let mut importing = while_it_imports(peer.name.clone(), patience, ask);
    let mut over = None;
    let whole = std::cell::Cell::new(false);
    let mut bundle =
        std::fs::File::open(file).map_err(|e| format!("opening {}: {e}", file.display()))?;
    let len = bundle
        .metadata()
        .map_err(|e| format!("reading {}: {e}", file.display()))?
        .len();
    let stopped = || std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled");
    let mut write = |w: &mut dyn std::io::Write| {
        let mut buf = vec![0u8; 1 << 20];
        let mut left = len;
        while left > 0 {
            let want = buf.len().min(left as usize);
            bundle.read_exact(&mut buf[..want])?;
            // The last chunk goes only once Cancel has not stopped it: a target that has the
            // whole bundle imports it.
            let last = want as u64 == left;
            if !(sending.goes_on)(last) {
                return Err(stopped());
            }
            w.write_all(&buf[..want])?;
            left -= want as u64;
            sending.sent.fetch_add(want as u64, Ordering::Relaxed);
        }
        whole.set(true);
        Ok(())
    };
    let mut go_on = || {
        if !(sending.goes_on)(false) {
            return Err("cancelled".into());
        }
        // Nothing is imported before all of it is there, however long a slow link takes to it.
        if !whole.get() {
            return Ok(());
        }
        importing().inspect_err(|why| over = Some(why.clone()))
    };
    let reply = Link::to(home, peer).send_while(&SEND, len, &mut write, &mut go_on);
    let reply = match reply {
        Ok(r) => r,
        Err(why) => {
            return Err(over.unwrap_or_else(|| format!("{} stopped answering: {why}", peer.name)))
        }
    };
    reply
        .done()?
        .read()
        .ok_or_else(|| format!("{} answered the import unreadably", peer.name))
}

/// **Ask `peer` what became of the copy it was sent.** `Err` is why it cannot be known now.
pub fn ask_became(home: &Path, peer: &Peer, copy: &BecameAsk) -> Result<Became, String> {
    ask(home, peer, &IMPORTING, copy)
}

/// **Carry the source's answer back to `peer`**, which starts the repo there. `None` when that
/// machine is itself still starting: it did nothing with the answer, and is to be asked again.
pub fn ask_start(home: &Path, peer: &Peer, start: &StartAsk) -> Result<Option<Started>, String> {
    let reply = reply_of(home, peer, &START, start)?;
    match reply.starting() {
        true => Ok(None),
        false => read(peer, reply).map(Some),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The wait for an import ends when that machine no longer says it is importing**, whether it
    /// says no or says nothing, and goes on while it says yes (SKEIN-2104). The connection the
    /// repo went over stays open and silent throughout, as one whose link died does.
    ///
    /// What would make it fail: the silent connection waited on for [`SEND`]'s own wait (the test's own
    /// limit ends it); a yes not starting the count again.
    #[test]
    fn a_wait_nobody_answers_for_ends() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let file = home.join("bundle");
        std::fs::write(&file, b"the whole repo").unwrap();
        type Says = fn(usize) -> Result<bool, String>;
        let cases: [(Says, usize, &str); 3] = [
            (|_| Ok(false), 0, "is not importing it any more"),
            (|_| Err("no route".into()), 0, "stopped answering: no route"),
            (|n| Ok(n < 12), 12, "is not importing it any more"),
        ];
        for (says, at_least, words) in cases {
            let peer = crate::machine::call::tests::stand_in(
                &home,
                Some(crate::machine::pair::PROTOCOL),
                Box::new(|_, _| {
                    std::thread::sleep(Duration::from_secs(120));
                    None
                }),
            );
            let asked = std::sync::Arc::new(AtomicU64::new(0));
            let patience = Patience {
                ask: Duration::from_millis(200),
                without_a_yes: Duration::from_millis(1500),
            };
            let (tx, rx) = std::sync::mpsc::channel();
            let (home, file, count) = (home.to_path_buf(), file.clone(), asked.clone());
            std::thread::spawn(move || {
                let ask = move || says(count.fetch_add(1, Ordering::SeqCst) as usize);
                let sending = Sending::default();
                let _ = tx.send(send_while(&home, &peer, &file, &sending, patience, ask));
            });
            let why = rx
                .recv_timeout(Duration::from_secs(30))
                .expect("it still waits")
                .unwrap_err();
            assert!(why.contains(words), "{why}");
            let asked = asked.load(Ordering::SeqCst) as usize;
            assert!(asked >= at_least, "it gave up on a yes, after {asked}");
        }
    }

    /// **A send ends in seconds when that machine takes no more of it** (SKEIN-2150): it hung up, or
    /// the move is cancelled, or it takes nothing and says nothing. Its window is shut while bytes
    /// are still to go, which is where a link cut part way left one move in eighty.
    ///
    /// What would make it fail: the write's timeout lost on the way (each case then ends after a
    /// minute or more, with "failed to write whole buffer" or not in the words below), the hang-up
    /// not looked for, or the move not asked about while a write waits (each ends at 15 s); the wait for an import begun
    /// before all of it is there ("is not importing it any more").
    #[test]
    fn a_send_nothing_is_taken_of_ends() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let file = home.join("bundle");
        // More than the two ends of a connection hold.
        std::fs::File::create(&file)
            .and_then(|f| f.set_len(64 << 20))
            .unwrap();
        // Whether it hangs up, whether the move is cancelled, within how long, and the reason.
        for (hangs_up, cancelled, within, words) in [
            (true, false, 8, "stopped answering: it hung up"),
            (false, true, 8, "cancelled"),
            (false, false, 25, "it took nothing for 15 seconds"),
        ] {
            let peer = crate::machine::call::tests::takes_no_more(&home, hangs_up);
            let (home, file) = (home.to_path_buf(), file.clone());
            let (tx, rx) = std::sync::mpsc::channel();
            let began = Instant::now();
            let sending = Sending {
                goes_on: Box::new(move |_| !cancelled || began.elapsed() < Duration::from_secs(3)),
                ..Sending::default()
            };
            let sent = sending.sent.clone();
            std::thread::spawn(move || {
                // It is not asked about an import: nothing is imported yet.
                let patience = Patience {
                    ask: Duration::from_millis(200),
                    without_a_yes: Duration::from_millis(1500),
                };
                let ask = || Ok(false);
                let _ = tx.send(send_while(&home, &peer, &file, &sending, patience, ask));
            });
            let why = rx
                .recv_timeout(Duration::from_secs(within))
                .unwrap_or_else(|_| panic!("the send still waits, for {words:?}"))
                .unwrap_err();
            assert!(why.contains(words), "{why}");
            assert!(
                sent.load(Ordering::Relaxed) < 64 << 20,
                "all of it was taken"
            );
        }
    }

    /// **A machine that is only starting has not said it is taking a repo in** (SKEIN-2120): it
    /// restarted, and what it was taking in ended with it. What would make it fail: its 503 read as
    /// the answer of a skein that does not know the question, which is waited on.
    #[test]
    fn a_machine_that_is_starting_is_not_importing() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let said = |status: u16, body: &'static str| {
            let answers = Box::new(move |_: &str, _: &[u8]| Some((status, body.into())));
            let protocol = Some(crate::machine::pair::PROTOCOL);
            let peer = crate::machine::call::tests::stand_in(&home, protocol, answers);
            still_importing(&home, &peer)
        };
        let starting = said(503, r#"{"error":"skein is starting.","starting":true}"#);
        assert!(starting.unwrap_err().contains("skein is starting"));
        assert_eq!(said(404, "{}"), Ok(true));
    }
}

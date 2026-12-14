//! A repo moved straight to a paired machine (SKEIN-1805, `docs/designs/move-a-repo.md` §1, §4
//! and §6): the three pinned routes of the machine port that carry it, and the source's half of
//! each, sent through [`crate::machine::call`] as a job's files are.
//!
//! 1. **Room** ([`ROOM_PATH`]). Before anything stops here, the target is asked whether it would
//!    take the repo: its Holds repos and boxes switch, the repo or its boxes already there, and its
//!    free room ([`crate::volume::import_refusal`]). A refusal is said in the dialog and nothing is
//!    touched.
//! 2. **Send** ([`SEND_PATH`]). The bundle, packed here as a move by file packs it, streamed as it
//!    is read. The target writes it to its own disk as it arrives and, once it is whole, imports it
//!    as `skein receive-repo` does ([`crate::volume::receive_repo_once`]): archived, checked, and answering the
//!    code its import ends with ([`crate::repos::arrival_code`]). Until the last chunk is written,
//!    [`Sending`] may be cancelled, and the stream stops short, which the target discards.
//! 3. **Start** ([`START_PATH`]). The source records the arrival with that code
//!    ([`crate::repos::confirm_arrival`]) and carries its answer back, and the target starts the
//!    repo and the boxes that were running when the move began
//!    ([`crate::sandbox::start_arrived_repo`]). The same two codes a move by file has the person
//!    carry, carried by the link.

use crate::machine::call::{call, Body, Wait};
use crate::machine::pair::Peer;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::time::Duration;

/// The machine port's route a source asks whether this machine would take a repo.
pub const ROOM_PATH: &str = "/machine/repos/room";
/// The route a repo's bundle is streamed to.
pub const SEND_PATH: &str = "/machine/repos/send";
/// The route that carries the source's answer back, which starts the repo there.
pub const START_PATH: &str = "/machine/repos/start";

/// How long the room may take to be answered: past this the machine is not answering now.
const ROOM_WAIT: Duration = Duration::from_secs(30);
/// How long the target may take to import a whole repo once its stream is in: it checks every
/// unit's hash, runs `git fsck` on the mirror and asks GitHub which identity reaches it.
const IMPORT_WAIT: Duration = Duration::from_secs(3 * 3600);
/// How long starting the boxes that were running may take there.
const START_WAIT: Duration = Duration::from_secs(600);

/// What the source asks before anything stops: the repo, its boxes, and the bytes that land under
/// the target's home (the bundle while it is imported, then the repo's directory and its rules)
/// and under its fleet root (the boxes).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomAsk {
    pub id: String,
    pub boxes: Vec<String>,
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
fn ask<T: for<'de> Deserialize<'de>>(
    home: &Path,
    peer: &Peer,
    path: &str,
    body: &impl Serialize,
    for_answer: Duration,
) -> Result<T, String> {
    let body = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    let reply = call(
        home,
        peer,
        "POST",
        path,
        Body {
            content_type: "application/json",
            len: body.len() as u64,
            write: &mut |w| w.write_all(&body),
        },
        Wait {
            for_answer,
            max_reply: 1 << 20,
        },
    )
    .map_err(|why| format!("{} did not answer: {why}", peer.name))?;
    if reply.status != 200 {
        return Err(reply.said());
    }
    serde_json::from_slice(&reply.body).map_err(|_| {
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
    ask::<serde_json::Value>(home, peer, ROOM_PATH, room, ROOM_WAIT).map(|_| ())
}

/// Where a stream to another machine stands: [`SENDING`] until its last chunk, which only goes once
/// it reads [`WHOLE`]; [`CANCELLED`] stops it short. One atomic, so Cancel and the last chunk
/// cannot both win.
pub struct Sending {
    state: AtomicU8,
    /// The bytes written so far.
    pub sent: AtomicU64,
}

pub const SENDING: u8 = 0;
pub const WHOLE: u8 = 1;
pub const CANCELLED: u8 = 2;

impl Default for Sending {
    fn default() -> Self {
        Sending {
            state: AtomicU8::new(SENDING),
            sent: AtomicU64::new(0),
        }
    }
}

impl Sending {
    /// **Cancel the stream**, unless its last chunk has gone: `true` when it is cancelled now, so
    /// the target never has the whole bundle.
    pub fn cancel(&self) -> bool {
        self.state
            .compare_exchange(SENDING, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            || self.state.load(Ordering::Acquire) == CANCELLED
    }
    pub fn state(&self) -> u8 {
        self.state.load(Ordering::Acquire)
    }
    fn whole(&self) -> bool {
        self.state
            .compare_exchange(SENDING, WHOLE, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

/// **Stream the bundle at `file` to `peer` and wait for its import**: the bytes read and written a
/// megabyte at a time, counted in `sending`, which Cancel stops short of the last chunk. Answers
/// what the target said once the copy is imported and checked there.
pub fn send_bundle(
    home: &Path,
    peer: &Peer,
    file: &Path,
    sending: &Sending,
) -> Result<Landed, String> {
    let mut bundle =
        std::fs::File::open(file).map_err(|e| format!("opening {}: {e}", file.display()))?;
    let len = bundle
        .metadata()
        .map_err(|e| format!("reading {}: {e}", file.display()))?
        .len();
    let stopped = || std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled");
    let reply = call(
        home,
        peer,
        "POST",
        SEND_PATH,
        Body {
            content_type: "application/octet-stream",
            len,
            write: &mut |w| {
                let mut buf = vec![0u8; 1 << 20];
                let mut left = len;
                while left > 0 {
                    let want = buf.len().min(left as usize);
                    bundle.read_exact(&mut buf[..want])?;
                    // The last chunk goes only once nothing can cancel it: a target that has the
                    // whole bundle imports it.
                    let last = want as u64 == left;
                    if (last && !sending.whole()) || sending.state() == CANCELLED {
                        return Err(stopped());
                    }
                    w.write_all(&buf[..want])?;
                    left -= want as u64;
                    sending.sent.fetch_add(want as u64, Ordering::Relaxed);
                }
                if len == 0 && !sending.whole() {
                    return Err(stopped());
                }
                Ok(())
            },
        },
        Wait {
            for_answer: IMPORT_WAIT,
            max_reply: 1 << 20,
        },
    );
    let reply = match reply {
        Ok(r) => r,
        Err(_) if sending.state() == CANCELLED => return Err("cancelled".into()),
        Err(why) => return Err(format!("{} stopped answering: {why}", peer.name)),
    };
    if reply.status != 200 {
        return Err(reply.said());
    }
    serde_json::from_slice(&reply.body)
        .map_err(|_| format!("{} answered the import unreadably", peer.name))
}

/// **Carry the source's answer back to `peer`**, which starts the repo there.
pub fn ask_start(home: &Path, peer: &Peer, start: &StartAsk) -> Result<Started, String> {
    ask(home, peer, START_PATH, start, START_WAIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Broken by: Cancel winning after the last chunk was let go, or the last chunk going after a
    /// Cancel, either of which leaves the two sides disagreeing about whether the move happened.
    #[test]
    fn cancel_and_the_last_chunk_cannot_both_win() {
        let s = Sending::default();
        assert!(s.cancel(), "a stream in flight is cancelled");
        assert!(!s.whole(), "the last chunk went after a Cancel");
        let s = Sending::default();
        assert!(s.whole());
        assert!(!s.cancel(), "a Cancel won after the last chunk went");
        assert_eq!(s.state(), WHOLE);
    }
}

//! One producer, fanned out — and transitions rather than snapshots (§10.1).
//!
//! # What this replaces
//!
//! Every SSE client built its own interval and ran the whole fleet snapshot on the blocking pool
//! every two seconds. Five browser tabs were five snapshots a tick, each shelling out; and the
//! snapshot is the most expensive thing skein computes. **The lesson was already paid for in this
//! codebase**: check-then-act once gave every browser tab its own subprocess every tick, which is
//! why `util::Gate` exists at all. This is the same bug one layer up, and a gate cannot fix it —
//! the work was per client by construction.
//!
//! So: one producer, started when the first client arrives and stopped when the last one leaves. A
//! server nobody is watching does no work at all, which is a property the old shape could not have.
//!
//! # Transitions, not snapshots
//!
//! A full snapshot on connect, and after that only what changed. That is §10.1's design.
//!
//! # A slow client is told, never silently skipped
//!
//! The channel is bounded, so a client that stops reading eventually falls behind. It is **told how
//! many ticks it missed** and handed a fresh snapshot, rather than being quietly given a stream with
//! a hole in it. A hole is worse than a gap you can see: the board would look current and be wrong.

use crate::board::BoxView;
use serde::Serialize;
use std::sync::{Mutex, OnceLock};

/// How many ticks a client may fall behind before it is told it has.
///
/// Small on purpose. A client that is eight ticks behind is not reading, and holding more for it
/// costs the producer memory to serve a board that is already sixteen seconds stale — the honest
/// answer at that point is a fresh snapshot, not a backlog.
pub const BEHIND: usize = 8;

/// Send the whole picture every this many ticks, whatever changed.
///
/// **Not for ages any more.** It was fifteen ticks — thirty seconds — because change detection
/// ignores the clock-derived fields, so a row's displayed age would otherwise freeze until something
/// real happened to it. The client ages its own rows now, from `age_secs` and the moment it received
/// them, so that reason is gone.
///
/// What is left is a re-sync floor, and it is far rarer: a client whose applied deltas have drifted
/// from the producer — a dropped event the browser never surfaced, a bug in applying one — has no
/// way to notice on its own, and a quiet fleet gives it nothing to correct against. Ten minutes is
/// long enough to be nearly free and short enough that nobody stares at a wrong board for an
/// afternoon.
pub const FULL_EVERY: u64 = 300;

/// How often the producer turns. Here rather than at the `tokio::interval` that spends it, because
/// [`ALIVE_EVERY`] is a count of ticks and a count is meaningless without the length of one.
pub const TICK: std::time::Duration = std::time::Duration::from_secs(2);

/// Say "still here" every this many quiet ticks — ten seconds at the cadence above.
///
/// **A different question from "what changed", and it needed its own answer.** The stream says
/// nothing when nothing moved, on purpose, and the re-sync floor above is ten minutes. So a calm
/// fleet was ten minutes of silence, and the board — which had nothing else to go on — read that as
/// a server that had died and put up "board is Ns stale — reconnecting…". A banner whose own comment
/// says it "is worth reading only when it means the server is actually gone" was firing on every
/// quiet afternoon, which is how a warning stops being read.
///
/// It was not only cosmetic. Ten minutes of a connection carrying zero bytes is a connection that
/// browsers, the OS and anything in between are entitled to drop — and each real reconnect costs a
/// fresh `load_views`, the most expensive thing skein computes.
///
/// Deliberately an EVENT and not an SSE keep-alive comment: `EventSource` does not surface comments
/// to JavaScript, so a keep-alive would have fixed the dropped connections and left the banner
/// firing. And it says more than a comment can — that the producer LOOP is still turning, where an
/// open socket only says the process has not exited.
pub const ALIVE_EVERY: u64 = 5;

/// What the stream carries.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Tick {
    /// Everything, as it is now. Sent on connect, and whenever a client has fallen behind.
    Snapshot { boxes: Vec<BoxView> },
    /// Only what moved since the last tick.
    ///
    /// `gone` is a separate list rather than an absence, because "this box is not in the update" and
    /// "this box is no longer there" are different facts and a delta that conflates them can only be
    /// applied by re-sending everything.
    Changed {
        boxes: Vec<BoxView>,
        gone: Vec<String>,
    },
    /// Nothing moved, and the producer is still turning.
    ///
    /// Carries no data because it answers no question about the fleet — only about the stream. A
    /// client that gets these knows its board is current; one that stops getting them knows the
    /// thing feeding it has stopped, which is the only reading of a stale board worth acting on.
    Alive,
    /// A terminal slot came free.
    ///
    /// **This is the recovery signal for a pane that was refused one** (SKEIN-702). A cockpit
    /// terminal refused because every PTY permit was held is told to close another terminal — and a
    /// person who then does exactly that must not have to find a button as well. The refused pane's
    /// own socket is gone, which is the whole premise of the refusal, so the news cannot travel on
    /// it; this stream is the live channel the page still holds, so it travels here.
    ///
    /// **Sent by the release itself, not by a poll.** The server is the thing that releases the
    /// permit, so it knows the exact moment — see `PtySlot` in `src/bin/skein-server/terminal.rs`, which
    /// publishes this from its `Drop` *after* the permit has gone back, so a pane that reconnects on
    /// hearing it finds the slot actually free rather than racing the release that announced it.
    ///
    /// Carries no data for the same reason [`Tick::Alive`] does not: it says nothing about the
    /// fleet, and which waiting pane gets the slot is settled by whichever asks for it first.
    PtyFreed,
}

/// What changed between two snapshots.
///
/// Compared by serialised form rather than field by field: a `BoxView` gains fields regularly, and a
/// hand-written comparison is one that stops noticing the newest one — silently, and in the
/// direction of showing a stale row. Serialising twice per tick is nothing beside computing the
/// snapshot that produced it.
///
/// **Except the fields derived from the clock**, and leaving them in made every box change on every
/// tick — transitions costing exactly what snapshots did, plus the machinery. A box's `age` is "how
/// long since it was last seen", so it moves every second whether or not anything happened to the
/// box. "Changed" has to mean *something happened*, not *time passed*, or a quiet fleet never goes
/// quiet. Found by a test that hung: the stream never stopped sending.
///
/// The cost is that a row's displayed age stops advancing between real changes, which is what
/// [`FULL_EVERY`] holds the line on. The better fix — a client ageing its own rows from `age_secs`
/// and the moment it received them — is written down rather than half-built here.
pub fn transition(before: &[BoxView], after: &[BoxView]) -> Tick {
    let substantive = |b: &BoxView| {
        serde_json::to_string(&BoxView {
            age: String::new(),
            age_secs: None,
            ..b.clone()
        })
        .unwrap_or_default()
    };
    let was: std::collections::HashMap<&str, String> = before
        .iter()
        .map(|b| (b.name.as_str(), substantive(b)))
        .collect();
    let boxes: Vec<BoxView> = after
        .iter()
        .filter(|b| was.get(b.name.as_str()) != Some(&substantive(b)))
        .cloned()
        .collect();
    let still: std::collections::HashSet<&str> = after.iter().map(|b| b.name.as_str()).collect();
    let gone: Vec<String> = before
        .iter()
        .map(|b| b.name.clone())
        .filter(|name| !still.contains(name.as_str()))
        .collect();
    Tick::Changed { boxes, gone }
}

struct Producer {
    say: tokio::sync::broadcast::Sender<Tick>,
    /// How many ticks have been published, for [`FULL_EVERY`].
    ticks: std::sync::atomic::AtomicU64,
    /// The last full picture, so a client arriving mid-stream gets one without waiting a tick and
    /// without computing its own.
    latest: Mutex<Vec<BoxView>>,
}

fn producer() -> &'static Producer {
    static IT: OnceLock<Producer> = OnceLock::new();
    IT.get_or_init(|| Producer {
        say: tokio::sync::broadcast::channel(BEHIND).0,
        ticks: std::sync::atomic::AtomicU64::new(1),
        latest: Mutex::new(Vec::new()),
    })
}

/// Publish one tick to every client. Called by the producer loop; separate so the loop's *policy*
/// (how often, where the snapshot comes from) lives in the server and the fan-out lives here.
pub fn publish(views: Vec<BoxView>) {
    let producer = producer();
    let ticks = producer
        .ticks
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tick = {
        let mut latest = producer.latest.lock().unwrap_or_else(|e| e.into_inner());
        let tick = match ticks.is_multiple_of(FULL_EVERY) {
            true => Tick::Snapshot {
                boxes: views.clone(),
            },
            false => transition(&latest, &views),
        };
        *latest = views;
        tick
    };
    // Nothing moved: say nothing. A stream that emits an empty update every two seconds is a stream
    // whose silence means nothing, and "nothing needs you" is a state the board has to be able to
    // render calmly.
    if matches!(&tick, Tick::Changed { boxes, gone } if boxes.is_empty() && gone.is_empty()) {
        // Still not box data — but not silence either. `Alive` is the stream saying it is turning,
        // which is a different fact from anything about the fleet and is the one a board needs to
        // tell "calm" from "gone". See [`ALIVE_EVERY`].
        if ticks.is_multiple_of(ALIVE_EVERY) {
            let _ = producer.say.send(Tick::Alive);
        }
        return;
    }
    let _ = producer.say.send(tick);
}

/// Say that a terminal slot was released, to every client watching the board.
///
/// **Off the producer's clock on purpose.** Every other [`Tick`] is the two-second loop's; this one
/// is an event, and delaying it by up to a tick would put a visible pause between the person closing
/// a terminal and the pane they are looking at coming back. It also means this works with the
/// producer stopped, which it is until the first client arrives.
///
/// Nothing is sent if nobody is listening — `broadcast::Sender::send` errs on an empty room, and
/// there is nothing to do about that: a page that is not watching the board reconnects nothing.
pub fn pty_freed() {
    let _ = producer().say.send(Tick::PtyFreed);
}

/// Everything as the producer last saw it.
pub fn latest() -> Vec<BoxView> {
    producer()
        .latest
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Subscribe: the snapshot to start from, and the transitions after it.
///
/// Both from one call and under one lock, because taking them separately drops whatever changed in
/// between — and the row that changed in that window is exactly the one somebody was waiting for.
pub fn subscribe() -> (Tick, tokio::sync::broadcast::Receiver<Tick>) {
    let producer = producer();
    let latest = producer.latest.lock().unwrap_or_else(|e| e.into_inner());
    let rest = producer.say.subscribe();
    (
        Tick::Snapshot {
            boxes: latest.clone(),
        },
        rest,
    )
}

/// How many clients are listening. The producer loop stops when this reaches zero.
pub fn listeners() -> usize {
    producer().say.receiver_count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(name: &str, state: &str) -> BoxView {
        BoxView {
            name: name.into(),
            state: state.into(),
            ..Default::default()
        }
    }

    /// A transition carries what moved, and nothing else.
    #[test]
    fn only_what_changed_is_sent() {
        let before = vec![view("a", "live"), view("b", "waiting")];
        let after = vec![view("a", "live"), view("b", "done")];
        match transition(&before, &after) {
            Tick::Changed { boxes, gone } => {
                assert_eq!(boxes.len(), 1, "an unchanged row was re-sent");
                assert_eq!(boxes[0].name, "b");
                assert!(gone.is_empty());
            }
            other => panic!("{other:?}"),
        }
    }

    /// "Not in the update" and "no longer there" are different facts.
    ///
    /// A delta that conflated them could only be applied by re-sending everything, which is the
    /// thing this exists to stop doing.
    #[test]
    fn a_box_that_went_away_is_named_rather_than_merely_absent() {
        let before = vec![view("a", "live"), view("b", "live")];
        let after = vec![view("a", "live")];
        match transition(&before, &after) {
            Tick::Changed { boxes, gone } => {
                assert!(
                    boxes.is_empty(),
                    "nothing changed about the box that stayed"
                );
                assert_eq!(gone, vec!["b".to_string()]);
            }
            other => panic!("{other:?}"),
        }
        // And a new one is a change rather than a special case.
        match transition(&after, &before) {
            Tick::Changed { boxes, gone } => {
                assert_eq!(boxes.len(), 1);
                assert_eq!(boxes[0].name, "b");
                assert!(gone.is_empty());
            }
            other => panic!("{other:?}"),
        }
    }

    /// **Time passing is not a change**, and this is the bug that made the first version useless.
    ///
    /// A box's `age` moves every second whether or not anything happened to it, so leaving it in the
    /// comparison made every box change on every tick — transitions costing exactly what snapshots
    /// did, plus the machinery. It surfaced as a test that hung, because the stream never stopped
    /// sending.
    #[test]
    fn a_box_that_only_got_older_did_not_change() {
        let before = vec![BoxView {
            name: "a".into(),
            state: "live".into(),
            age: "2m".into(),
            age_secs: Some(120),
            ..Default::default()
        }];
        let older = vec![BoxView {
            age: "4m".into(),
            age_secs: Some(240),
            ..before[0].clone()
        }];
        match transition(&before, &older) {
            Tick::Changed { boxes, gone } => {
                assert!(
                    boxes.is_empty() && gone.is_empty(),
                    "a quiet fleet never goes quiet: {boxes:?}"
                );
            }
            other => panic!("{other:?}"),
        }
        // And something real alongside the clock is still a change.
        let moved = vec![BoxView {
            state: "waiting".into(),
            age: "9m".into(),
            age_secs: Some(540),
            ..before[0].clone()
        }];
        match transition(&before, &moved) {
            Tick::Changed { boxes, .. } => assert_eq!(boxes.len(), 1),
            other => panic!("{other:?}"),
        }
    }

    /// A terminal slot coming free reaches a board that is watching.
    ///
    /// **The pane that needs this news cannot be told directly**, which is the whole point: it was
    /// refused a slot, its socket was closed, and it is watching the board because the board is the
    /// only live channel it still has (SKEIN-702). So the assertion is that the release publishes
    /// here, not that anything acts on it.
    ///
    /// Made to fail by making [`pty_freed`] a no-op — the body is one `send` — which leaves the
    /// heard list empty and this check red while every other test in this module stays green.
    #[test]
    fn a_released_terminal_slot_reaches_a_board_that_is_watching() {
        let (_snapshot, mut rest) = subscribe();
        // Whatever a parallel test has already published is not what this is about.
        while rest.try_recv().is_ok() {}
        pty_freed();
        let mut heard = Vec::new();
        while let Ok(tick) = rest.try_recv() {
            heard.push(tick);
        }
        assert!(
            heard.iter().any(|t| matches!(t, Tick::PtyFreed)),
            "a terminal slot was released and the board heard nothing, so a pane waiting for one \
             waits for ever: {heard:?}"
        );
    }

    /// A fleet where nothing happens still tells the board the producer is turning.
    ///
    /// The board had no way to tell a calm fleet from a dead server: `lastTickAt` advanced only on
    /// box data, the stream sends none when nothing moves, and the re-sync floor is ten minutes. So
    /// "board is Ns stale — reconnecting…" was the ordinary state of a quiet afternoon, and the
    /// reconnects behind it were real — ten minutes of zero bytes is a connection anything in the
    /// path may drop.
    #[test]
    fn a_quiet_fleet_still_says_it_is_there_and_says_nothing_about_the_fleet() {
        let (_snapshot, mut rest) = subscribe();
        let same = vec![view("a", "live")];
        // The first publish is a real change — the box was not there a moment ago — so it is the
        // baseline, not the case under test. Drained rather than tolerated, so "no box data" below
        // means exactly that.
        publish(same.clone());
        while rest.try_recv().is_ok() {}
        // Enough ticks to cross the cadence whatever the global counter started at, and few enough
        // that the channel (BEHIND) cannot lag this reader.
        for _ in 0..ALIVE_EVERY + 1 {
            publish(same.clone());
        }
        let mut heard = Vec::new();
        while let Ok(tick) = rest.try_recv() {
            heard.push(tick);
        }
        assert!(
            heard.iter().any(|t| matches!(t, Tick::Alive)),
            "a quiet fleet sent nothing at all, so a board watching it cannot tell it from a dead \
             server: {heard:?}"
        );
        // And still no box data — the silence about the FLEET is the property that made transitions
        // worth having, and a heartbeat must not quietly undo it.
        assert!(
            !heard.iter().any(
                |t| matches!(t, Tick::Changed { boxes, gone } if !boxes.is_empty() || !gone.is_empty())
            ),
            "a quiet fleet sent box data: {heard:?}"
        );
    }

    /// A field added to `BoxView` is noticed without anyone remembering to compare it.
    ///
    /// The reason the comparison is over the serialised form: a hand-written one stops noticing the
    /// newest field silently, and in the direction of showing a stale row.
    #[test]
    fn a_change_in_any_field_counts_as_a_change() {
        let before = vec![view("a", "live")];
        let mut moved = view("a", "live");
        moved.headline = Some("it said something".into());
        match transition(&before, &[moved]) {
            Tick::Changed { boxes, .. } => assert_eq!(boxes.len(), 1),
            other => panic!("{other:?}"),
        }
        // And an identical picture is no transition at all.
        match transition(&before, &before.clone()) {
            Tick::Changed { boxes, gone } => {
                assert!(boxes.is_empty() && gone.is_empty());
            }
            other => panic!("{other:?}"),
        }
    }
}

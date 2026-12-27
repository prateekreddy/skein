//! The live board: `/api/events`, the SSE stream it answers with, the producer it starts, and
//! the cap on live boards.

use super::*;

/// Cap live boards for the same reason as the PTY cap: a client that connects and never reads still
/// holds a channel, and a producer serving a hundred of them is a producer nobody is watching.
static EVENT_LIMIT: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(64)));

/// Live fleet stream: an opening snapshot, then only what moved.
///
/// One producer feeds every client — see `start_producing` — and the transitions come from
/// `skein::stream`.
pub(super) async fn api_events() -> Response {
    // Post-accept and post-auth, like the PTY cap beside it. **Not the whole story**: the auth gate
    // runs after accept, so a cap here bounds authenticated clients and leaves connection exhaustion
    // before auth to the accept loop. Written down rather than implied — a box getting a free denial
    // of the control plane, and therefore of the approval surface, with no credential at all is a
    // different hazard at a different layer.
    let Ok(permit) = EVENT_LIMIT.clone().try_acquire_owned() else {
        let why = "too many live boards open — close one and retry";
        return Refused::new(StatusCode::SERVICE_UNAVAILABLE, why).into_response();
    };
    // **Subscribe first, then start.** The producer stops when nobody is listening, and a tokio
    // interval fires immediately — so starting before subscribing means the first tick counts zero
    // listeners and the producer exits, leaving this client with an opening snapshot and silence
    // for ever. Found by reading; a test with one client would not have shown it as a race.
    let (opening, rest) = skein::stream::subscribe();
    start_producing();
    let following = tokio_stream::wrappers::BroadcastStream::new(rest).map(move |item| {
        // Held for the life of the stream, so the cap counts open boards rather than requests.
        let _permit = &permit;
        match item {
            Ok(tick) => sse(&tick),
            // **Told, never silently skipped.** A hole in the stream is worse than a gap you can
            // see: the board would look current and be wrong. So the client is told how many it
            // missed, and asks for a fresh snapshot to re-sync from.
            Err(tokio_stream::wrappers::errors::BroadcastStreamRecvError::Lagged(missed)) => {
                Ok(Event::default().event("behind").data(missed.to_string()))
            }
        }
    });
    let opening: Vec<_> = opening.iter().map(sse).collect();
    Sse::new(tokio_stream::iter(opening).chain(following)).into_response()
}

/// One tick, as the wire carries it.
///
/// The event name is the tag inside the payload, so a client switches on one thing rather than two
/// that can disagree.
fn sse(tick: &skein::stream::Tick) -> Result<Event, Infallible> {
    let name = match tick {
        skein::stream::Tick::Snapshot { .. } => "snapshot",
        skein::stream::Tick::Changed { .. } => "changed",
        skein::stream::Tick::Queue { .. } => "queue",
        skein::stream::Tick::Gauges(_) => "gauges",
        skein::stream::Tick::Reconcilers { .. } => "reconcilers",
        skein::stream::Tick::Stale { .. } => "stale",
        skein::stream::Tick::Alive => "alive",
        // Not a fleet fact and not on the producer's clock: a terminal slot was released, and a pane
        // that was refused one is watching this stream for exactly that (SKEIN-702).
        skein::stream::Tick::PtyFreed => "pty-freed",
    };
    Ok(Event::default()
        .event(name)
        .data(serde_json::to_string(tick).unwrap_or_else(|_| "{}".into())))
}

/// The one producer. Started by the first client, stopped when the last one leaves.
///
/// **One for every client**: run per client, five tabs would be five fleet snapshots a tick, and a
/// gate cannot fix work that is per client by construction. And one producer can notice when
/// nobody is listening, and stop.
fn start_producing() {
    static GAUGING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some(running) = skein::util::Held::take(&RUNNING) else {
        return;
    };
    // The first turn asks which boxes run rather than being served what was so when last asked,
    // which with nobody watching may be a minute ago.
    skein::fleet::forget_fleet_liveness();
    tokio::spawn(async move {
        let mut inbox = skein::stream::InboxBuild::default();
        // Held by this task, so one that dies is replaced when the next page opens.
        let mut running = Some(running);
        let mut every = tokio::time::interval(skein::stream::TICK);
        // A tick that is late does not become two ticks in a row. The default policy bursts to catch
        // up, which for a snapshot means running the most expensive thing skein computes twice with
        // no gap — at a client that was already slow.
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                _ = every.tick() => {}
                _ = inbox.checks_moved(skein::health::moved()) => {
                    inbox.follow_checks(skein::queue::who_needs_you_from);
                    continue;
                }
            }
            if skein::stream::listeners() == 0 {
                // An Inbox still being built would be published after the board and the Inbox are
                // forgotten below: stop at the turn that finds it done.
                if inbox.is_out() {
                    continue;
                }
                // Before saying so, while this is still the only producer: a client arriving in
                // between hears the next turn's snapshot.
                skein::stream::forget();
                drop(running.take());
                // Double-checked, because the gap between deciding to stop and saying so is a gap a
                // client can arrive in: it would subscribe, find `RUNNING` still true, start
                // nothing, and then be left with a producer that had already gone. So look again —
                // and if somebody else has taken the flag in the meantime, they are producing now
                // and this one may leave.
                if skein::stream::listeners() == 0 {
                    return;
                }
                running = skein::util::Held::take(&RUNNING);
                if running.is_none() {
                    return;
                }
            }
            // On the blocking pool: reading the board is 1-2s of synchronous work for a busy fleet,
            // and running it on an async worker starves every terminal socket scheduled there. That
            // was the "typing lags only when the box is idle" freeze.
            let Ok(board) = tokio::task::spawn_blocking(|| {
                let _name = skein::util::thread_named("board");
                // The repos, which another tab or the command line may have changed: a page is told to
                // ask for them again.
                skein::stream::stale_when_moved("/api/repos", skein::repos::list_mark());
                skein::board::read()
            })
            .await
            else {
                continue;
            };
            // What is due this turn, decided before the board is published, which moves the count
            // each of these reads, and the board the Inbox is due on having moved from.
            let views = board.views.clone();
            let moved = skein::stream::board_moved(&views);
            if moved {
                skein::health::board_moved(board);
            }
            let inbox_due = skein::stream::queue_due(moved);
            let gauges = skein::stream::gauges_due();
            // The boxes' mailbox, which the boxes write themselves: a fingerprint of its files,
            // stat only, and `stale /api/mailbox` when it moved, for a page whose reader is open.
            let mailbox = skein::stream::mailbox_due().then_some(skein::mailbox::mark);
            // The reconcilers' last runs, read from the registry in memory (SKEIN-1523).
            let reconcilers =
                skein::stream::reconcilers_due().then_some(|| skein::reconcile::registry().view());
            // The board, then the Inbox from the same read (`who_needs_you_from`), which is not
            // waited for, then the mailbox look and the reconcilers: nothing slow goes ahead of the
            // picture a page is waiting for.
            let build = skein::queue::who_needs_you_from;
            skein::stream::finish_turn(views, &mut inbox, inbox_due, build, mailbox, reconcilers)
                .await;
            // The rail's gauges, off this turn rather than in it: the machine's figures are an
            // `sbx exec` behind a gate, and the first, cold one waits on it (up to twenty seconds
            // on an unwell sandbox), which the board must not. One reading at a time; a turn that
            // finds one still out skips its own. Started after the board, so a reading that comes
            // back at once is never heard before it.
            if let Some(held) = gauges.then(|| skein::util::Held::take(&GAUGING)).flatten() {
                tokio::task::spawn_blocking(move || {
                    let _held = held;
                    let gauges = skein::stream::Gauges {
                        resources: skein::fleet::fleet_resources(),
                        limits: skein::fleet::claude_limits(),
                    };
                    // A reading the last page did not wait for is not kept for the next one.
                    if skein::stream::listeners() > 0 {
                        skein::stream::publish_gauges(gauges);
                    }
                });
            }
        }
    });
}

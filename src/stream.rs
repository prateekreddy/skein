//! One producer, fanned out — and transitions rather than snapshots (docs/decisions/a-signal-says-where-it-came-from.md).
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
//! A full snapshot on connect, and after that only what changed. That is docs/decisions/a-signal-says-where-it-came-from.md's design.
//!
//! # A slow client is told, never silently skipped
//!
//! The channel is bounded, so a client that stops reading eventually falls behind. It is **told how
//! many ticks it missed** and handed a fresh snapshot, rather than being quietly given a stream with
//! a hole in it. A hole is worse than a gap you can see: the board would look current and be wrong.
//!
//! # The page's one channel (SKEIN-1523)
//!
//! The page used to treat every tick as "something moved" and ask `/api/boxes` and `/api/queue`
//! again, and to poll the routes the stream did not cover. Now a tick carries the new value where
//! the producer already has it — the board rows, and the Inbox computed from those same rows — and
//! says [`Tick::Stale`] with the route's path where it does not, so the page asks that one route
//! again and nothing else. Each `Stale` is sent by the loop that already noticed the change, never
//! by a watcher added for the purpose.

use crate::board::BoxView;
use crate::fleet::{ClaudeLimits, FleetResources};
use crate::queue::{Row, Standing};
use crate::reconcile::Status;
use serde::Serialize;
use std::sync::{Mutex, OnceLock};

/// How many events a client may fall behind before it is told it has: eight turns of the producer,
/// sixteen seconds, of a busy fleet.
///
/// Small on purpose. A client that is eight ticks behind is not reading, and holding more for it
/// costs the producer memory to serve a board that is already sixteen seconds stale — the honest
/// answer at that point is a fresh snapshot, not a backlog.
///
/// **Counted in events, not ticks, and it was 8 while the board was all the channel carried.**
/// Since SKEIN-1523 one turn can carry more than one, so 8 was about five seconds of a busy fleet,
/// and a page that paused for a garbage collection was told `behind` and asked everything again.
/// Derived from the emitters, since the live fleet is not to be measured (SKEIN-1938). On a busy
/// fleet, per two-second turn, at most:
///
/// - one board event, `changed` (or `snapshot`), however many boxes moved: one tick carries them
///   all, so the count does not grow with the fleet, only the event's size does;
/// - one `queue`, when the Inbox's substance changed, which one built since the last turn may do;
/// - one `stale /api/fleet/jobs`, from `jobs::watch_jobs`, on its own two-second tick, when a job
///   started, ended, moved up or was granted (never for a reading);
/// - one `gauges` every fifth turn ([`GAUGES_EVERY`]), when the machine's figures or the Claude
///   limits changed, which the cores in use nearly always have;
/// - one `reconcilers` on the same turns, when a pass ended since the last look;
/// - one `stale /api/mailbox` every second turn ([`MAILBOX_EVERY`]), when a box wrote mail.
///
/// And less often: `stale /api/machine/peers` once per look at the paired machines (ten seconds)
/// and once per hello from a peer this machine has no address for (each on its own ten seconds);
/// `stale /api/acts/<id>` when a box create ends and `pty-freed` when a terminal closes, each a
/// person's doing; `stale /api/update` at most every ten minutes; `alive` only on a turn
/// with no board event. So a busy minute is at most 30 + 30 + 30 + 6 + 6 + 6 + 6 + 15 + a
/// person's few ≈ 132 events, a busy-but-ordinary one (the board every turn, the Inbox and the jobs
/// every third, one paired machine, the gauges, a reconciler's pass every ten seconds, mail every
/// twenty) about 30 + 10 + 10 + 6 + 6 + 6 + 3 = 71; eight turns of the first is
/// 24 + 2 + 2 + 2 + 2 + 2 + 4 = 38, and forty leaves a person's two acts room.
/// `a_busy_fleet_s_sixteen_seconds_fit_in_what_a_client_may_fall_behind` drives the emitters through
/// that minute and holds the figure to it. The cost is memory: forty held events, at most forty
/// copies of the board for a reader that is not reading.
pub const BEHIND: usize = 40;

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
    /// The Inbox, whole: what `/api/queue` answers, sent when it changed and on connect.
    ///
    /// Whole rather than as a delta, because the Inbox is short and ranked: a row moving up is a
    /// change to every row between, and a delta for that is the list again.
    Queue {
        standing: Standing,
        waiting: Vec<Row>,
    },
    /// The rail's gauges, whole: the machine's figures and the Claude limits, sent when they
    /// changed and on connect ([`publish_gauges`]).
    Gauges(Gauges),
    /// Every reconciler's last run and result, whole: what `/api/reconcilers` answers, sent when a
    /// pass ended or a reconciler was added, and on connect ([`publish_reconcilers`]).
    Reconcilers { reconcilers: Vec<Status> },
    /// This route's answer changed, and the stream does not carry it: ask the route again.
    ///
    /// For state the producer does not read — the jobs list, the update check — and whose loop
    /// noticed the change. `route` is the path exactly as the page fetches it.
    Stale { route: String },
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
    /// How many ticks have been published, for [`FULL_EVERY`], counted from [`FIRST_TICK`].
    ticks: std::sync::atomic::AtomicU64,
    /// The last full picture, so a client arriving mid-stream gets one without waiting a tick and
    /// without computing its own. `None` until the first publish: an empty board sent before the
    /// producer has looked would close every tab the page has open.
    latest: Mutex<Option<Vec<BoxView>>>,
    /// The last Inbox sent, for the same reason; `None` until the producer has computed one.
    queue: Mutex<Option<Vec<Row>>>,
    /// The last gauges sent, for the same reason; `None` until the producer has read them.
    gauges: Mutex<Option<Gauges>>,
    /// The last reconcilers sent, for the same reason; `None` until the producer has read them.
    reconcilers: Mutex<Option<Vec<Status>>>,
    /// Each route's last mark, for [`stale_when_moved`].
    marks: Mutex<std::collections::HashMap<&'static str, u64>>,
}

/// What the producer's tick count reads on its first turn, before its first [`publish`].
const FIRST_TICK: u64 = 1;

fn producer() -> &'static Producer {
    static IT: OnceLock<Producer> = OnceLock::new();
    IT.get_or_init(|| Producer {
        say: tokio::sync::broadcast::channel(BEHIND).0,
        ticks: std::sync::atomic::AtomicU64::new(FIRST_TICK),
        latest: Mutex::new(None),
        queue: Mutex::new(None),
        gauges: Mutex::new(None),
        reconcilers: Mutex::new(None),
        marks: Mutex::new(std::collections::HashMap::new()),
    })
}

/// Recompute the Inbox every this many ticks even when nothing said it moved — a minute at
/// [`TICK`].
///
/// The board changing, an answer recorded ([`crate::queue::forget_decisions`]), or a box's ask
/// copied ([`crate::outbox::copies`]), or a health check finding something else
/// ([`crate::health::moves`]), is what usually says so. A CI alert the GitHub tick kept reaches the
/// Inbox without any; this bounds how late that can be.
pub const QUEUE_EVERY: u64 = 30;

/// Whether the Inbox may have moved since it was last asked for: the board did, the request lists
/// did ([`crate::queue::take_moved`], which this clears), or the floor in [`QUEUE_EVERY`] came
/// round. The first is [`InboxBuild`]'s to notice.
pub fn queue_due(board_moved: bool) -> bool {
    let said = crate::queue::take_moved();
    let ticks = producer().ticks.load(std::sync::atomic::Ordering::Relaxed);
    board_moved || said || ticks.is_multiple_of(QUEUE_EVERY)
}

/// Whether `views` differs from the board last published, by the rule [`transition`] applies.
pub fn board_moved(views: &[BoxView]) -> bool {
    let latest = producer().latest.lock().unwrap_or_else(|e| e.into_inner());
    match latest.as_deref() {
        None => true,
        Some(was) => {
            !matches!(transition(was, views), Tick::Changed { boxes, gone } if boxes.is_empty() && gone.is_empty())
        }
    }
}

/// The Inbox as the stream compares it: without the waits, which move every second whether or not
/// anything happened, as a box's age does in [`transition`].
fn queue_substance(rows: &[Row]) -> String {
    let still: Vec<Row> = rows
        .iter()
        .map(|r| Row {
            waiting_secs: None,
            ..r.clone()
        })
        .collect();
    serde_json::to_string(&still).unwrap_or_default()
}

/// Publish the Inbox when it changed. `rows` is [`crate::queue::who_needs_you_from`]'s answer.
/// Returns whether anything was sent.
pub fn publish_queue(rows: Vec<Row>) -> bool {
    let producer = producer();
    let mut held = producer.queue.lock().unwrap_or_else(|e| e.into_inner());
    if !queue_differs(held.as_deref(), &rows) {
        return false;
    }
    let tick = Tick::Queue {
        standing: crate::queue::standing(&rows),
        waiting: rows.clone(),
    };
    *held = Some(rows);
    let _ = producer.say.send(tick);
    true
}

/// Whether `rows` would be sent: nothing held yet, or rows that differ in substance.
fn queue_differs(held: Option<&[Row]>, rows: &[Row]) -> bool {
    held.is_none_or(|was| queue_substance(was) != queue_substance(rows))
}

/// **The Inbox, built off the producer's turn** (SKEIN-2070): built inside it, a slow Inbox held
/// back a moved row exactly when a row moved, and every turn after it.
///
/// One is built at a time. A turn that finds one still out owes another, built from the board of
/// the turn that finds it done, so the Inbox always ends at a board no older than what made it due.
///
/// Between turns, one is built when a health check has found something else ([`Self::checks_moved`]),
/// from the board last published: a changed row has the boxes looked at, and what that finds would
/// otherwise wait for the next turn (SKEIN-2146).
#[derive(Default)]
pub struct InboxBuild {
    out: Option<tokio::task::JoinHandle<()>>,
    owed: bool,
    /// A check found something else since the last build began.
    found: bool,
}

impl InboxBuild {
    /// Whether one is still being built. The producer does not stop while it is ([`forget`] would
    /// run first, and the next page be sent this one's rows as today's).
    pub fn is_out(&self) -> bool {
        self.out.as_ref().is_some_and(|out| !out.is_finished())
    }

    /// Wait until a health check has found something else than before, which `moved` waits for, and
    /// no Inbox is being built. Dropped before then, it forgets nothing.
    pub async fn checks_moved(&mut self, moved: impl std::future::Future<Output = ()>) {
        if !self.found {
            moved.await;
            self.found = true;
        }
        if let Some(out) = &mut self.out {
            let _ = out.await;
            self.out = None;
        }
    }

    /// Build the Inbox between turns, from the board last published. Nothing before the first.
    pub fn follow_checks(&mut self, build: impl FnOnce(&[BoxView]) -> Vec<Row> + Send + 'static) {
        self.found = false;
        let latest = producer().latest.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(views) = latest.clone() {
            drop(latest);
            // What is asked here is answered here, not again at the next turn.
            crate::queue::take_moved();
            self.follow(true, move || build(&views));
        }
    }

    /// Build the Inbox with `build` and publish it when it comes, if this turn is `due` one, an
    /// earlier turn is still owed one, or none has been published yet.
    fn follow(&mut self, due: bool, build: impl FnOnce() -> Vec<Row> + Send + 'static) {
        self.owed |= due;
        if self.is_out() {
            return;
        }
        let held = producer()
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some();
        if !self.owed && held {
            return;
        }
        self.owed = false;
        self.found = false;
        self.out = Some(tokio::task::spawn_blocking(move || {
            let _name = crate::util::thread_named("inbox");
            publish_queue(build());
        }));
    }
}

/// **The rest of one producer turn once the board is read, in the order a page must hear it**
/// (SKEIN-1523): the board first, then what can be slow: the Inbox, which this starts and does not
/// wait for ([`InboxBuild`]), the mailbox look and the reconcilers' read. A page that has just
/// subscribed is waiting for the picture, and nothing slow is allowed ahead of it: with the board
/// published last, a cold producer's first turn spent the mailbox's walk of every box's files
/// before the page heard anything, and `routes::server_serves_ui_vendor_and_guards_routes` saw no
/// snapshot in its six seconds under coverage.
///
/// `build` makes the Inbox from this turn's board, when `inbox_due` ([`queue_due`]). `mailbox` and
/// `reconcilers` are `None` on a turn they are not due. The caller decides all three before this
/// publishes, because [`publish`] moves the board and the count they read: decided after, the
/// first turn would never look at the mailbox.
///
/// The mailbox look is before the reconcilers, so a page that has heard this turn's reconcilers
/// has its baseline too (`tests/ui/next-mailbox.mjs` waits on them before a box writes).
pub async fn finish_turn<Q, M, R>(
    views: Vec<BoxView>,
    inbox: &mut InboxBuild,
    inbox_due: bool,
    build: Q,
    mailbox: Option<M>,
    reconcilers: Option<R>,
) where
    Q: FnOnce(&[BoxView]) -> Vec<Row> + Send + 'static,
    M: FnOnce() -> u64 + Send + 'static,
    R: FnOnce() -> Vec<Status> + Send + 'static,
{
    publish(views.clone());
    inbox.follow(inbox_due, move || build(&views));
    if let Some(mark) = mailbox {
        if let Ok(mark) = tokio::task::spawn_blocking(mark).await {
            stale_when_moved("/api/mailbox", mark);
        }
    }
    if let Some(read) = reconcilers {
        if let Ok(view) = tokio::task::spawn_blocking(read).await {
            publish_reconcilers(view);
        }
    }
}

/// What the rail draws beside the board (SKEIN-1523): the fleet sandbox's memory, disk and cores
/// in use ([`crate::fleet::fleet_resources`]) and the account's Claude limits
/// ([`crate::fleet::claude_limits`]). Each `None` when nothing has answered, which the rail says as
/// "no reading".
///
/// **On the stream because the page asked for it on a clock**, every ten seconds for the machine
/// and every thirty for both, from every tab, whether or not anything had moved. Now the one
/// producer reads them at [`GAUGES_EVERY`] while somebody is watching, and the page is told only
/// when they changed.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Gauges {
    pub resources: Option<FleetResources>,
    pub limits: Option<ClaudeLimits>,
}

/// Read the gauges every this many ticks — ten seconds at [`TICK`], the rail's own poll before it
/// went.
///
/// Not every tick: the cores in use move on nearly every reading, so the gauges would be an event
/// every two seconds that no person reads that fast. And the machine's memory and disk are behind a
/// thirty-second gate ([`crate::fleet::fleet_resources`]), so reading them more often would send
/// nothing new.
pub const GAUGES_EVERY: u64 = 5;

/// Whether the producer should read the gauges this turn: none read yet, or [`GAUGES_EVERY`] came
/// round.
pub fn gauges_due() -> bool {
    let producer = producer();
    let never = producer
        .gauges
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_none();
    never
        || producer
            .ticks
            .load(std::sync::atomic::Ordering::Relaxed)
            .is_multiple_of(GAUGES_EVERY)
}

/// Publish the gauges when they changed. Returns whether anything was sent.
pub fn publish_gauges(gauges: Gauges) -> bool {
    let producer = producer();
    let mut held = producer.gauges.lock().unwrap_or_else(|e| e.into_inner());
    if held.as_ref() == Some(&gauges) {
        return false;
    }
    *held = Some(gauges.clone());
    let _ = producer.say.send(Tick::Gauges(gauges));
    true
}

/// Look at the boxes' mailbox every this many ticks — four seconds at [`TICK`], about the five the
/// mailbox reader asked on before it went (SKEIN-1523). A look is a `stat` of each message file,
/// no read; the read is the page's, and only when the look says something moved.
pub const MAILBOX_EVERY: u64 = 2;

/// Whether the producer should look at the mailbox this turn: its first turn, and every
/// [`MAILBOX_EVERY`] after. **The first**, because the first look is the baseline the next is
/// compared with ([`stale_when_moved`]), and one taken a turn late takes in whatever a box wrote
/// meanwhile as already seen: found by `tests/ui/next-mailbox.mjs`, whose box wrote while a cold
/// producer was on its first, slow turn.
pub fn mailbox_due() -> bool {
    mailbox_due_at(producer().ticks.load(std::sync::atomic::Ordering::Relaxed))
}

/// [`mailbox_due`] on the turn whose tick count is `ticks`.
fn mailbox_due_at(ticks: u64) -> bool {
    ticks
        .saturating_sub(FIRST_TICK)
        .is_multiple_of(MAILBOX_EVERY)
}

/// Whether the producer should read the reconcilers this turn: none read yet, or the gauges'
/// cadence ([`GAUGES_EVERY`]) came round. A reconciler passes every thirty seconds at the most
/// often, so ten seconds is soon enough to say one ended, and one event carries all of them.
pub fn reconcilers_due() -> bool {
    let producer = producer();
    let never = producer
        .reconcilers
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_none();
    never
        || producer
            .ticks
            .load(std::sync::atomic::Ordering::Relaxed)
            .is_multiple_of(GAUGES_EVERY)
}

/// The reconcilers as the stream compares them: without what moves while a pass runs and says
/// nothing of how it went — its count, its start, that it is running — so a pass that starts is
/// not news and one that ends is ([`Status::last_ended`] moves).
fn reconcilers_substance(view: &[Status]) -> Vec<Status> {
    view.iter()
        .map(|s| Status {
            runs: 0,
            running: false,
            last_started: None,
            ..s.clone()
        })
        .collect()
}

/// Publish the reconcilers when a pass ended since they were last sent (SKEIN-1523), so the Fleet
/// page lists each unattended job's last run and result without asking. `view` is
/// [`crate::reconcile::Registry::view`]. Returns whether anything was sent.
pub fn publish_reconcilers(view: Vec<Status>) -> bool {
    let producer = producer();
    let mut held = producer
        .reconcilers
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if held
        .as_deref()
        .is_some_and(|was| reconcilers_substance(was) == reconcilers_substance(&view))
    {
        return false;
    }
    *held = Some(view.clone());
    let _ = producer.say.send(Tick::Reconcilers { reconcilers: view });
    true
}

/// Say `route` is stale when `mark` differs from the last one given for it, and nothing the first
/// time: a page that opens asks the route anyway. Returns whether it was said.
///
/// **For state that nothing of skein's writes**, where no write site exists to call [`stale`] from:
/// the boxes' mailbox, which each box's `mailbox.sh` writes into the store itself. `mark` is a
/// cheap fingerprint the producer takes while a page is watching (`mailbox::mark`), so the one
/// look replaces every open reader's own read of every message on a clock.
pub fn stale_when_moved(route: &'static str, mark: u64) -> bool {
    let moved = {
        let mut marks = producer().marks.lock().unwrap_or_else(|e| e.into_inner());
        marks.insert(route, mark).is_some_and(|was| was != mark)
    };
    if moved {
        stale(route);
    }
    moved
}

/// Say that `route`'s answer changed, to every page watching. Off the producer's clock, like
/// [`pty_freed`], and sent whether or not the producer is running; nobody listening is nothing to
/// do.
pub fn stale(route: &str) {
    let _ = producer().say.send(Tick::Stale {
        route: route.to_string(),
    });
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
        // The first publish is the whole board: a page that subscribed before it was told nothing
        // on connect (see `subscribe`) and has no board to apply a change to.
        let tick = match (latest.as_deref(), ticks.is_multiple_of(FULL_EVERY)) {
            (Some(was), false) => transition(was, &views),
            _ => Tick::Snapshot {
                boxes: views.clone(),
            },
        };
        *latest = Some(views);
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
        .unwrap_or_default()
}

/// Subscribe: what to start from — the board, the Inbox, the gauges and the reconcilers, each once
/// the producer has one — and the ticks after it.
///
/// Taken under the board's lock, because taking them separately drops whatever changed in between
/// — and the row that changed in that window is exactly the one somebody was waiting for. Before
/// the first publish there is no board to send; the producer's first publish is a snapshot, and
/// this subscriber hears it.
pub fn subscribe() -> (Vec<Tick>, tokio::sync::broadcast::Receiver<Tick>) {
    let producer = producer();
    let latest = producer.latest.lock().unwrap_or_else(|e| e.into_inner());
    let queue = producer.queue.lock().unwrap_or_else(|e| e.into_inner());
    let gauges = producer.gauges.lock().unwrap_or_else(|e| e.into_inner());
    let reconcilers = producer
        .reconcilers
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let rest = producer.say.subscribe();
    let mut opening = Vec::new();
    if let Some(boxes) = latest.as_ref() {
        opening.push(Tick::Snapshot {
            boxes: boxes.clone(),
        });
    }
    if let Some(rows) = queue.as_ref() {
        opening.push(Tick::Queue {
            standing: crate::queue::standing(rows),
            waiting: rows.clone(),
        });
    }
    if let Some(gauges) = gauges.as_ref() {
        opening.push(Tick::Gauges(gauges.clone()));
    }
    if let Some(view) = reconcilers.as_ref() {
        opening.push(Tick::Reconcilers {
            reconcilers: view.clone(),
        });
    }
    (opening, rest)
}

/// Forget all that a page is sent as it opens, as the producer stops: nothing keeps it current from
/// here, and a page that opened hours later was sent it as the fleet of that moment. It hears the
/// producer's first turn instead ([`subscribe`]).
pub fn forget() {
    let producer = producer();
    *producer.latest.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *producer.queue.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *producer.gauges.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *producer
        .reconcilers
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
}

/// How many clients are listening. The producer loop stops when this reaches zero.
pub fn listeners() -> usize {
    producer().say.receiver_count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Held by each test that publishes a board or an Inbox. What was last published is the
    /// process's, so one such test's publishing between another's turns is a change in the other's:
    /// the quiet fleet stops being quiet, and a row that only waited longer reads as news.
    fn board_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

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
        let after = vec![view("a", "live"), view("b", "ended")];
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

    /// **A turn's board is the first thing a page hears from it, however slow the mailbox look and
    /// the reconcilers' read are** (SKEIN-1523). Held as a cold producer's is, with no board yet,
    /// so the board goes as a snapshot; the two slow parts are fakes that do not return until the
    /// test lets them, and the snapshot must arrive while they are still held. Only this turn's own
    /// events are counted (its box, its Inbox row, its loop, the mailbox route), because tests that
    /// send on the shared channel without [`board_lock`] can be heard in between.
    ///
    /// What would make it fail: [`finish_turn`] publishing the board after the mailbox look or the
    /// reconcilers' read (no snapshot while they are held).
    #[test]
    fn a_turn_says_its_board_first_however_slow_the_mailbox_and_the_reconcilers_are() {
        let _board = board_lock();
        *producer().latest.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let (_opening, mut rest) = subscribe();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (let_mailbox, mailbox_held) = std::sync::mpsc::channel::<()>();
        let (let_loops, loops_held) = std::sync::mpsc::channel::<()>();
        let row = crate::queue::box_row(&view("first-turn-inbox", "waiting"));
        let inbox: &'static mut InboxBuild = Box::leak(Box::default());
        let turn = rt.spawn(finish_turn(
            vec![view("first-turn", "working")],
            inbox,
            true,
            move |_: &[BoxView]| vec![row],
            Some(move || {
                let _ = mailbox_held.recv();
                7
            }),
            Some(move || {
                let _ = loops_held.recv();
                vec![loop_status("first-turn-loop", 1)]
            }),
        ));
        let ours = |tick: &Tick| match tick {
            Tick::Snapshot { boxes } | Tick::Changed { boxes, .. } => {
                boxes.iter().any(|b| b.name == "first-turn")
            }
            Tick::Queue { waiting, .. } => waiting.iter().any(|r| r.name == "first-turn-inbox"),
            Tick::Reconcilers { reconcilers } => {
                reconcilers.iter().any(|r| r.name == "first-turn-loop")
            }
            Tick::Stale { route } => route == "/api/mailbox",
            _ => false,
        };
        let first = rt.block_on(async {
            loop {
                match tokio::time::timeout(std::time::Duration::from_secs(5), rest.recv()).await {
                    Ok(Ok(tick)) if ours(&tick) => return Some(tick),
                    Ok(Ok(_)) => continue,
                    _ => return None,
                }
            }
        });
        let _ = let_mailbox.send(());
        let _ = let_loops.send(());
        rt.block_on(turn).unwrap();
        assert!(
            matches!(&first, Some(Tick::Snapshot { boxes }) if boxes.iter().any(|b| b.name == "first-turn")),
            "the first thing this turn said, with the mailbox look and the reconcilers' read held, \
             was not its board's snapshot: {first:?}"
        );
    }

    /// **A row that moved is heard while the Inbox is still being built, and so is the next turn's**
    /// (SKEIN-2070). Here its building is held, two turns are published, and a page hears both rows
    /// and no Inbox. Then the Inbox comes, and the turn that came due meanwhile gets its own, from a
    /// board as new as its own.
    ///
    /// What would make it fail: the Inbox built or waited for before [`publish`] (the first
    /// assertion hears nothing in five seconds), waited for at a turn's end (the second), or a turn
    /// due while one is out forgotten (the last: no Inbox ever holds the second board's row).
    #[test]
    fn a_moved_row_is_heard_while_the_inbox_is_still_being_built() {
        let _board = board_lock();
        let (_opening, mut rest) = subscribe();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (let_inbox, inbox_held) = std::sync::mpsc::channel::<()>();
        let rows = |views: &[BoxView]| views.iter().map(crate::queue::box_row).collect::<Vec<_>>();
        let state_of = |tick: &Tick| match tick {
            Tick::Snapshot { boxes } | Tick::Changed { boxes, .. } => boxes
                .iter()
                .find(|b| b.name == "slow-inbox")
                .map(|b| format!("board {}", b.state)),
            Tick::Queue { waiting, .. } => waiting
                .iter()
                .find(|r| r.name == "slow-inbox")
                .map(|r| format!("inbox {}", r.state)),
            _ => None,
        };
        let mut hear = || {
            rt.block_on(async {
                loop {
                    let five = std::time::Duration::from_secs(5);
                    match tokio::time::timeout(five, rest.recv()).await {
                        Ok(Ok(tick)) => match state_of(&tick) {
                            Some(said) => return Some(said),
                            None => continue,
                        },
                        _ => return None,
                    }
                }
            })
        };
        let none = || (None::<fn() -> u64>, None::<fn() -> Vec<Status>>);
        let mut inbox = InboxBuild::default();
        let (mail, loops) = none();
        let held = move |views: &[BoxView]| {
            let _ = inbox_held.recv_timeout(std::time::Duration::from_secs(60));
            rows(views)
        };
        let first = vec![view("slow-inbox", "working")];
        // On a thread of its own, so an Inbox waited for in the turn is a failed assertion below
        // and not a test that hangs.
        let turn = rt.spawn(async move {
            finish_turn(first, &mut inbox, true, held, mail, loops).await;
            inbox
        });
        assert_eq!(
            hear().as_deref(),
            Some("board working"),
            "the row was not heard while the Inbox was being built"
        );
        let second = vec![view("slow-inbox", "waiting")];
        let (mail, loops) = none();
        let turn = rt.spawn(async move {
            let mut inbox = turn.await.unwrap();
            finish_turn(second, &mut inbox, true, rows, mail, loops).await;
            inbox
        });
        assert_eq!(
            hear().as_deref(),
            Some("board waiting"),
            "the next turn's row waited for the Inbox of the turn before"
        );
        let mut inbox = rt.block_on(turn).unwrap();
        assert!(inbox.is_out(), "the premise: the first Inbox is still held");
        let_inbox.send(()).unwrap();
        assert_eq!(hear().as_deref(), Some("inbox working"));
        while inbox.is_out() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // Not due itself: the turn before it was, and found one out.
        let (mail, loops) = none();
        let third = vec![view("slow-inbox", "waiting")];
        rt.block_on(finish_turn(third, &mut inbox, false, rows, mail, loops));
        assert_eq!(
            hear().as_deref(),
            Some("inbox waiting"),
            "the Inbox of a turn that found one out was never built"
        );
        while inbox.is_out() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        // A check that finds something else while an Inbox is being built: that one may have read
        // the checks already, so another follows it, with no turn between (SKEIN-2146).
        let (let_inbox, inbox_held) = std::sync::mpsc::channel::<()>();
        let held = move |views: &[BoxView]| {
            let _ = inbox_held.recv_timeout(std::time::Duration::from_secs(60));
            rows(views)
        };
        let (mail, loops) = none();
        let fourth = vec![view("slow-inbox", "working")];
        rt.block_on(finish_turn(fourth, &mut inbox, true, held, mail, loops));
        assert_eq!(hear().as_deref(), Some("board working"));
        let (let_checks, checks_held) = std::sync::mpsc::channel::<()>();
        rt.spawn(async move {
            inbox.checks_moved(std::future::ready(())).await;
            let _ = let_checks.send(());
            inbox.follow_checks(move |views| {
                let mut found = rows(views);
                found[0].state = "with what it found".into();
                found
            });
        });
        let early = checks_held.recv_timeout(std::time::Duration::from_millis(200));
        assert!(early.is_err(), "two Inboxes were being built at once");
        let_inbox.send(()).unwrap();
        assert_eq!(hear().as_deref(), Some("inbox working"));
        assert_eq!(
            hear().as_deref(),
            Some("inbox with what it found"),
            "what a check found waited for the next turn"
        );
    }

    /// **The producer looks at the mailbox on its first turn, then every [`MAILBOX_EVERY`]
    /// turns** (SKEIN-1523). The first look is the baseline ([`stale_when_moved`] is silent on it),
    /// so a look taken a turn late counts whatever a box wrote in between as already seen, and the
    /// page never asks for it: `tests/ui/next-mailbox.mjs` found that, with a box that wrote while
    /// a cold producer was on its first, slow turn. The turns are counted from [`FIRST_TICK`], the
    /// count the producer starts at.
    ///
    /// What would make it fail: the look gated on `ticks.is_multiple_of(MAILBOX_EVERY)`, as it
    /// first was (the first turn, tick 1, is skipped), or a cadence other than [`MAILBOX_EVERY`].
    #[test]
    fn the_mailbox_is_looked_at_on_the_producer_s_first_turn_and_every_second_after() {
        let turns: Vec<bool> = (0..3 * MAILBOX_EVERY)
            .map(|turn| mailbox_due_at(FIRST_TICK + turn))
            .collect();
        let want: Vec<bool> = (0..3 * MAILBOX_EVERY)
            .map(|turn| turn % MAILBOX_EVERY == 0)
            .collect();
        assert_eq!(
            turns, want,
            "the producer's turns from its first, and whether each looks at the mailbox"
        );
        assert!(
            turns[0],
            "the first turn takes no look, so its baseline is late"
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
        let _board = board_lock();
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

    /// **The Inbox reaches the page when it changes, carrying the new list** (SKEIN-1523), and not
    /// when its rows only waited longer.
    ///
    /// The page used to ask `/api/queue` on every board tick; now this is the only way a box's
    /// question reaches an Inbox that is open. Made to fail by: `publish_queue` returning before it
    /// sends (no queue heard, the first assertion), or comparing the waits too (two heard, the
    /// same assertion), or sending the list as it was rather than as it is (the second).
    #[test]
    fn the_inbox_is_sent_when_it_changes_and_not_when_its_rows_only_waited_longer() {
        // The Inbox last published is the process's too: another test's published between these
        // three is a change in this one's.
        let _board = board_lock();
        let (_opening, mut rest) = subscribe();
        let row = |state: &str, waited: i64| {
            crate::queue::box_row(&BoxView {
                name: "inbox-row".into(),
                state: state.into(),
                age_secs: Some(waited),
                ..Default::default()
            })
        };
        // The baseline: whatever Inbox was held before, this one differs from it.
        publish_queue(vec![row("live", 10)]);
        let drain = |rest: &mut tokio::sync::broadcast::Receiver<Tick>| {
            let mut heard = Vec::new();
            loop {
                match rest.try_recv() {
                    Ok(tick) => heard.push(tick),
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                    Err(_) => return heard,
                }
            }
        };
        drain(&mut rest);
        publish_queue(vec![row("live", 70)]);
        publish_queue(vec![row("waiting", 75)]);
        // Ticks from parallel tests that publish no Inbox are not about it.
        let queues: Vec<Vec<Row>> = drain(&mut rest)
            .into_iter()
            .filter_map(|t| match t {
                Tick::Queue { waiting, .. } => Some(waiting),
                _ => None,
            })
            .collect();
        assert_eq!(
            queues.len(),
            1,
            "one change, one Inbox: a row that only waited longer is not news, and a row that \
             changed state is: {queues:?}"
        );
        assert_eq!(
            queues[0][0].state, "waiting",
            "the Inbox sent is the new one: {queues:?}"
        );
    }

    /// **Sixteen seconds of a busy fleet fit in what a client may fall behind** (SKEIN-1938).
    ///
    /// The minute in [`BEHIND`]'s comment, driven through the real emitters: forty boxes, one of
    /// which says something new every turn; an Inbox row that changes every turn; the jobs list
    /// moving every turn; a look at the paired machines every fifth turn and a hello from one with
    /// no address every fifth, offset; the gauges changing at every reading, a reconciler's pass
    /// ending at every look and mail at every look; and two box creates ending. Every eight turns of that must
    /// fit, or a reader that paused for sixteen seconds is told it fell behind on an ordinary
    /// afternoon. Only this test's events are counted, by their box and route names, since the
    /// channel is the process's and the tests beside this one publish on it too.
    ///
    /// Made to fail by: `BEHIND` back at 32 (the busiest window is thirty-eight); `publish` sending a
    /// whole snapshot per box rather than one change for all of them (forty a turn).
    #[test]
    fn a_busy_fleet_s_sixteen_seconds_fit_in_what_a_client_may_fall_behind() {
        let _board = board_lock();
        let (_opening, mut rest) = subscribe();
        let ours = |tick: &Tick| match tick {
            Tick::Changed { boxes, .. } | Tick::Snapshot { boxes } => {
                boxes.iter().any(|b| b.name.starts_with("busy-"))
            }
            Tick::Queue { waiting, .. } => waiting.iter().any(|r| r.name.starts_with("busy-")),
            Tick::Stale { route } => {
                route == "/api/fleet/jobs"
                    || route == "/api/busy-mailbox"
                    || route == "/api/machine/peers"
                    || route.starts_with("/api/acts/create-busy-")
            }
            Tick::Gauges(g) => limits_from(g, "busy-gauges"),
            Tick::Reconcilers { reconcilers } => reconcilers.iter().any(|r| r.name == "busy-loop"),
            _ => false,
        };
        let mut board: Vec<BoxView> = (0..40)
            .map(|n| view(&format!("busy-{n}"), "working"))
            .collect();
        let mut per_turn = Vec::new();
        for turn in 0..30usize {
            board[turn % 40].headline = Some(format!("step {turn}"));
            let state = if turn % 2 == 0 { "waiting" } else { "working" };
            publish(board.clone());
            publish_queue(vec![crate::queue::box_row(&view("busy-q", state))]);
            stale("/api/fleet/jobs");
            if turn % 5 == 0 {
                stale("/api/machine/peers");
            }
            if turn % 5 == 2 {
                stale("/api/machine/peers");
            }
            if turn == 3 || turn == 7 {
                stale(&format!("/api/acts/create-busy-{turn}"));
            }
            if turn % GAUGES_EVERY as usize == 0 {
                publish_gauges(gauges_reading("busy-gauges", turn as i64));
                publish_reconcilers(vec![loop_status("busy-loop", turn)]);
            }
            if turn % MAILBOX_EVERY as usize == 0 {
                stale_when_moved("/api/busy-mailbox", turn as u64);
            }
            let mut heard = 0;
            loop {
                match rest.try_recv() {
                    Ok(tick) => heard += usize::from(ours(&tick)),
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
            per_turn.push(heard);
        }
        let busiest = per_turn.windows(8).map(|w| w.iter().sum::<usize>()).max();
        assert!(
            busiest.is_some_and(|n| n <= BEHIND),
            "sixteen seconds of a busy fleet were {busiest:?} events and a client may fall {BEHIND} \
             behind, so a page that pauses that long is told it fell behind: {per_turn:?}, {} in \
             the minute",
            per_turn.iter().sum::<usize>()
        );
    }

    /// Gauges whose limits name `from_box`, read at `at`.
    fn gauges_reading(from_box: &str, at: i64) -> Gauges {
        Gauges {
            resources: Some(crate::fleet::FleetResources {
                cpus: 8,
                cpu_busy: Some(at as f64 / 10.0),
                ..Default::default()
            }),
            limits: Some(crate::fleet::ClaudeLimits {
                five_hour: None,
                seven_day: Some(crate::fleet::LimitWindow {
                    used_percentage: 50.0,
                    resets_at: at + 86400,
                    from_box: from_box.into(),
                    read_at: at,
                }),
            }),
        }
    }

    /// Whether these gauges' weekly limit was read from `from_box`.
    fn limits_from(g: &Gauges, from_box: &str) -> bool {
        g.limits
            .as_ref()
            .and_then(|l| l.seven_day.as_ref())
            .is_some_and(|w| w.from_box == from_box)
    }

    /// **The rail's gauges reach the page when they change, and a page that opens is handed the
    /// last ones** (SKEIN-1523): the page no longer asks `/api/fleet/resources` every ten seconds
    /// or the Claude limits every thirty, so this is the only way a gauge moves.
    ///
    /// Made to fail by: `publish_gauges` returning before it sends (none heard); comparing nothing,
    /// so a reading that did not change is sent again (two heard); `subscribe` leaving the held
    /// gauges out of the opening (a new page draws "no reading" until the next change).
    #[test]
    fn the_gauges_are_sent_when_they_change_and_handed_to_a_page_that_opens() {
        let _board = board_lock();
        let (_opening, mut rest) = subscribe();
        let ours = |rest: &mut tokio::sync::broadcast::Receiver<Tick>| {
            let mut heard = Vec::new();
            loop {
                match rest.try_recv() {
                    Ok(Tick::Gauges(g)) if limits_from(&g, "gauge-box") => heard.push(g),
                    Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                    Err(_) => return heard,
                }
            }
        };
        let first = gauges_reading("gauge-box", 1);
        let moved = gauges_reading("gauge-box", 2);
        publish_gauges(first.clone());
        publish_gauges(first.clone());
        publish_gauges(moved.clone());
        assert_eq!(
            ours(&mut rest),
            vec![first, moved.clone()],
            "each change once, and a reading that did not change is not news"
        );
        let (opening, _later) = subscribe();
        assert!(
            opening.contains(&Tick::Gauges(moved)),
            "a page that opens is handed the gauges last sent: {opening:?}"
        );
    }

    /// **A page that opens after the producer stopped is handed nothing of that moment**, gauges and
    /// reconcilers included, and the producer's first turn reads both.
    ///
    /// Made to fail by: `forget` leaving either, which is then sent as current and not due.
    #[test]
    fn what_was_last_sent_is_forgotten_when_the_producer_stops() {
        let _board = board_lock();
        publish(vec![view("forgotten", "live")]);
        publish_gauges(gauges_reading("forgotten", 1));
        publish_reconcilers(vec![loop_status("forgotten", 1)]);
        let held = subscribe().0;
        assert!(
            held.iter().any(|t| matches!(t, Tick::Gauges(_)))
                && held.iter().any(|t| matches!(t, Tick::Reconcilers { .. })),
            "{held:?}"
        );
        forget();
        assert_eq!(subscribe().0, []);
        assert!(gauges_due() && reconcilers_due());
    }

    /// A reconciler whose last pass ended at `turn`.
    fn loop_status(name: &'static str, turn: usize) -> Status {
        Status {
            name,
            keeps: "a test's loop",
            every_secs: 30,
            runs: turn as u64 + 1,
            last_started: Some(format!("start {turn}")),
            last_ended: Some(format!("end {turn}")),
            last: Some("ok"),
            ..Default::default()
        }
    }

    /// **Each unattended job's last run reaches the Fleet page when a pass ends, and a page that
    /// opens is handed them** (SKEIN-1523), so the page lists them without asking
    /// `/api/reconcilers`; a pass that has only started is not news.
    ///
    /// Made to fail by: `publish_reconcilers` returning before it sends (none heard); comparing
    /// the whole status, so a pass starting is sent (three heard); comparing nothing, so a look
    /// that found nothing new is sent (three heard); `subscribe` leaving them out of the opening.
    #[test]
    fn a_reconciler_s_ended_pass_is_sent_and_one_only_started_is_not() {
        let _board = board_lock();
        let (_opening, mut rest) = subscribe();
        let ours = |rest: &mut tokio::sync::broadcast::Receiver<Tick>| {
            let mut heard = Vec::new();
            loop {
                match rest.try_recv() {
                    Ok(Tick::Reconcilers { reconcilers })
                        if reconcilers.iter().any(|r| r.name == "stream-loop") =>
                    {
                        heard.push(reconcilers)
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                    Err(_) => return heard,
                }
            }
        };
        let ended = loop_status("stream-loop", 1);
        publish_reconcilers(vec![ended.clone()]);
        // The next pass starts: counted, stamped and running, and nothing of how it went is new.
        let started = Status {
            runs: 3,
            running: true,
            last_started: Some("start 2".into()),
            ..ended.clone()
        };
        publish_reconcilers(vec![started.clone()]);
        publish_reconcilers(vec![started]);
        let failed = Status {
            last_ended: Some("end 2".into()),
            last: Some("failed"),
            error: Some("the fleet did not answer".into()),
            failures: 1,
            ..ended.clone()
        };
        publish_reconcilers(vec![failed.clone()]);
        let heard = ours(&mut rest);
        assert_eq!(
            heard,
            vec![vec![ended], vec![failed.clone()]],
            "a pass that ended is sent, and one that only started is not"
        );
        let (opening, _later) = subscribe();
        assert!(
            opening.contains(&Tick::Reconcilers {
                reconcilers: vec![failed]
            }),
            "a page that opens is handed the reconcilers last sent: {opening:?}"
        );
    }

    /// **A route nothing of skein's writes is named on the stream when its mark moves, and only
    /// then** (SKEIN-1523): the mailbox reader's five-second read is gone, so this is how an open
    /// reader learns a box wrote. Made to fail by: the first mark said (a page that just opened is
    /// told to read again what it is reading); a mark compared with nothing (every look said); a
    /// moved mark not said.
    #[test]
    fn a_route_is_named_when_its_mark_moves_and_not_the_first_time_or_when_it_did_not() {
        let (_opening, mut rest) = subscribe();
        let route = "/api/test-marked";
        let said = [
            stale_when_moved(route, 7),
            stale_when_moved(route, 7),
            stale_when_moved(route, 8),
            stale_when_moved(route, 8),
        ];
        let mut heard = 0;
        loop {
            match rest.try_recv() {
                Ok(Tick::Stale { route: r }) if r == route => heard += 1,
                Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
        assert_eq!(said, [false, false, true, false]);
        assert_eq!(heard, 1, "the one move is named once");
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

//! The reconcilers this server runs on `skein::reconcile`'s registry, and `/api/reconcilers`, which
//! lists each with its last run and result (SKEIN-1516, SKEIN-1523).
//!
//! Every unattended loop is listed there. Three run by themselves rather than on the registry's
//! clock, each for a reason the trait cannot carry, and record each pass on it with
//! `reconcile::begin` and `reconcile::end`; [`OUTSIDE`] names them and why, and the row says why
//! beside its last run. `fence::beat` must stop the process the moment the volume is taken over, on
//! a thread of its own so a busy runtime cannot delay it; `dockerd::look_once` blocks for the grace
//! period and keeps its own backoff, on its own OS thread; and `jobs::watch_jobs` times its look
//! while it runs (`jobs::pulse::timed`), so a sandbox that stops answering is said mid-pass, which
//! a pass that only reports when it ends cannot do.

use super::*;
use skein::reconcile::Reconciler;

/// **One login anywhere, everywhere.**
///
/// Claude invalidates sessions often, and without this every invalidation would cost one
/// interactive login PER BOX — six or seven a day on a fleet of a dozen. The launcher lets a box's
/// login heal the fleet's only when the fleet holds no login or one whose refresh token has expired,
/// and a credential invalidated before that still counts as holding one.
///
/// A reconciler rather than a hook at box session start: a login typed inside a running box has to
/// reach the others without restarting them.
///
/// A minute: it is a repair, not a probe. The common case is a single script in the sandbox that
/// reads a dozen small files and writes none. The first pass runs at start.
struct Logins;

impl Reconciler for Logins {
    fn name(&self) -> &'static str {
        "logins"
    }
    fn keeps(&self) -> &'static str {
        "a working agent login in every place that has none"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(60)
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        // A line only when a credential actually moved, which is a thing somebody may want to know
        // happened without having asked for it.
        let healed = skein::fleet::heal_logins()?;
        if !healed.is_empty() {
            skein::reconcile::happened(skein::reconcile::Happened::Logins);
        }
        Ok(match healed.len() {
            0 => Vec::new(),
            n => vec![format!(
                "a working login reached {n} place(s) that had none"
            )],
        })
    }
}

/// **A box's browser request, answered without the owner** (SKEIN-1341, the owner's decision of
/// 2026-10-29). A request names a browser and a Playwright version; skein fetches it into the
/// fleet's read-only store from Playwright's own download, or refuses it with the reason. A pass
/// waits for the fill it starts, minutes for a browser, and the next pass starts thirty seconds
/// after it ends.
struct Browsers;

impl Reconciler for Browsers {
    fn name(&self) -> &'static str {
        "browsers"
    }
    fn keeps(&self) -> &'static str {
        "each box's browser request fetched or refused"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(30)
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        Ok(skein::fleet::browsers::serve(&skein::place::fleet_sandbox()))
    }
}

/// **A write request a standing pair grant covers, answered without the owner** (SKEIN-1634): the
/// owner said "always for this pair of repos" once, and a box of that repository asking for the
/// same one is granted it, told so, and given its token at once rather than at the next
/// twenty-minute refresh. Thirty seconds, as the browser requests: a box that asked is waiting on
/// it, and a pass with no pairs on record reads one small file.
struct Pairs;

impl Reconciler for Pairs {
    fn name(&self) -> &'static str {
        "pairs"
    }
    fn keeps(&self) -> &'static str {
        "each write request that access you gave already answers, granted, each that can only be denied, closed, and each revoke cut short, finished"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(30)
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        let mut said = skein::gitgate::close_unanswerable();
        said.extend(skein::gitgate::finish_revokes());
        let mut granted = skein::gitgate::answer_from_grants();
        granted.extend(skein::gitgate::answer_by_pairs());
        if !granted.is_empty() || !said.is_empty() {
            skein::queue::forget_decisions();
        }
        for (box_name, what) in granted {
            said.push(what);
            let problems = skein::gitgate::refresh_tokens(&box_name);
            for problem in skein::gitgate::unchosen_said_once(&box_name, problems) {
                said.push(format!("git token for {box_name}: {problem}"));
            }
        }
        Ok(said)
    }
}

/// **A token a tracking change or a destroy could not revoke, tried again** (SKEIN-1333, the owner's
/// decision of 2026-10-26: save and warn; SKEIN-1351). The person was told at the time; this is the
/// "skein will try again" half. Five minutes: nothing is waiting on it, and a tracker that was down
/// is usually back by then.
struct Revocations;

impl Reconciler for Revocations {
    fn name(&self) -> &'static str {
        "revocations"
    }
    fn keeps(&self) -> &'static str {
        "each token a tracking change or a deleted box left unrevoked, revoked"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(300)
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        skein::tracking::retry_pending_revocations()
    }
}

/// Each move of a repo taken on by whichever skein runs ([`drive_moves`], SKEIN-2115), and a sealed
/// file of a move that is over, from a command run beside this server or a repo removed since
/// (SKEIN-1806).
struct Moves;

impl Reconciler for Moves {
    fn name(&self) -> &'static str {
        "moves"
    }
    fn keeps(&self) -> &'static str {
        "every move of a repo going on or called off, and no file of one that is over"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(30)
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        drive_moves()?;
        Ok(skein::volume::sweep_moves()
            .into_iter()
            .map(|name| format!("removed {name} from the moves folder: its move is over"))
            .collect())
    }
}

/// A folder uploaded for a repo that was never added, removed a day after its last file
/// (SKEIN-1673), and a file sent to be imported and never imported ([`sweep_imports`]). It says what
/// it removed.
struct Uploads;

impl Reconciler for Uploads {
    fn name(&self) -> &'static str {
        "uploads"
    }
    fn keeps(&self) -> &'static str {
        "no uploaded folder or file a day past its arrival for a repo never added"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(300)
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        sweep_uploads()
    }
}

/// One pass of [`Uploads`].
pub(super) fn sweep_uploads() -> Result<Vec<String>, String> {
    let mut said = skein::repos::sweep_folder_uploads();
    said.extend(sweep_imports());
    Ok(said)
}

/// Each box's resource signal file, which the box plugin's hooks read (SKEIN-1054). Its own
/// reconciler, for the reason `announce::watch_fleet_disk` gives: an ask that only exists while
/// somebody has the cockpit open is not an ask.
struct BoxResources;

impl Reconciler for BoxResources {
    fn name(&self) -> &'static str {
        "box-resources"
    }
    fn keeps(&self) -> &'static str {
        "each box's resource signal file current"
    }
    fn every(&self) -> Duration {
        skein::resource_signal::LOOK_EVERY
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        skein::resource_signal::write_every_box().map(|_| Vec::new())
    }
}

/// Each granted package that nothing has installed, installed: one granted just before this server
/// last stopped is otherwise never installed (SKEIN-1894).
struct Grants;

impl Reconciler for Grants {
    fn name(&self) -> &'static str {
        "grants"
    }
    fn keeps(&self) -> &'static str {
        "every granted package installed"
    }
    fn every(&self) -> Duration {
        skein::substrate::INSTALL_GRANTED_EVERY
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        Ok(skein::substrate::install_granted(
            &skein::place::fleet_sandbox(),
        ))
    }
}

/// Each running box's tools prune their own caches once a day: pnpm's store, uv's (SKEIN-1432).
/// A pass every hour, so a box is pruned within an hour of the server starting; when each box was
/// last pruned is kept between passes.
#[derive(Default)]
struct ToolCaches(std::sync::Mutex<HashMap<String, std::time::Instant>>);

impl Reconciler for ToolCaches {
    fn name(&self) -> &'static str {
        "tool-caches"
    }
    fn keeps(&self) -> &'static str {
        "each running box's tool caches pruned once a day"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(60 * 60)
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        skein::fleet::prune_tool_caches(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()));
        Ok(Vec::new())
    }
}

/// What each box's own git and gh say about its clean items (a branch, merged or not, work not
/// committed or pushed), asked off the resource tick (SKEIN-1814).
struct TidyFacts;

impl Reconciler for TidyFacts {
    fn name(&self) -> &'static str {
        "tidy-facts"
    }
    fn keeps(&self) -> &'static str {
        "what each box's git says about its clean items, asked again"
    }
    fn every(&self) -> Duration {
        skein::fleet::tidy::ASK_EVERY
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        skein::fleet::tidy::ask_wanted(&skein::fleet::fleet_liveness());
        Ok(Vec::new())
    }
}

/// What no box owns: report the containers and the processes, and remove the cgroups left empty.
struct Unowned;

impl Reconciler for Unowned {
    fn name(&self) -> &'static str {
        "unowned"
    }
    fn keeps(&self) -> &'static str {
        "what still runs and belongs to no box, reported on this page"
    }
    fn every(&self) -> Duration {
        skein::fleet::RECONCILE_EVERY
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        skein::fleet::reconcile_unowned().map(|()| Vec::new())
    }
}

/// **Every running box's GitHub write token kept ahead of its expiry.**
///
/// An App installation token lives one hour, so this refreshes on a wide margin rather than close
/// to the edge: a token that lapses does not fail loudly, it silently demotes the box to the
/// read-only credential and the next push comes back 403 with nothing to explain it. Twenty
/// minutes gives two clear misses before that happens.
///
/// It is also the only thing that *withdraws* a token — expiry and revocation both take effect
/// here — so it runs whether or not a browser has the cockpit open, and does nothing at all until a
/// GitHub App is configured. The first pass runs at start.
struct Tokens;

impl Reconciler for Tokens {
    fn name(&self) -> &'static str {
        "tokens"
    }
    fn keeps(&self) -> &'static str {
        "each running box's GitHub write token ahead of its expiry, and each stored token's reach \
         and expiry"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(20 * 60)
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        // First, so the tokens below are for each repository by the name it has now.
        let mut said = skein::gitgate::follow_names();
        // The board's own list, so a destroyed box is not minted for and a box skein cannot
        // currently see is simply skipped this round rather than losing its token. Skein's boxes
        // only: a sandbox skein did not place has none of this mounted, so a token minted for it is
        // written to a host directory nothing will ever read. The same loop a stored or forgotten
        // token runs (SKEIN-1278).
        said.extend(
            refresh_every_box_for_the_log()
                .into_iter()
                .map(|problem| format!("git token for {problem}")),
        );
        // A token saved while GitHub could not be asked is asked about here, and its card cleared
        // or told what GitHub said (SKEIN-1239). Nothing is asked when none is.
        said.extend(skein::gitgate::recheck_unchecked());
        // And one GitHub turned down is asked again, one request each and less often the longer
        // it goes on refusing, so authorising it for an organisation's single sign-on on GitHub
        // clears its line without the token being pasted again (SKEIN-1688). After the check
        // above, so a token it has just turned down waits a pass.
        said.extend(skein::gitgate::recheck_turned_down());
        // And every stored token is asked what else it can push to, so a token made for "All
        // repositories", or widened on GitHub since, is shown on its card as one.
        said.extend(skein::gitgate::recheck_reach());
        // And when it expires, kept on its entry as GitHub said it, so its line on the identities
        // page counts the days down without asking (SKEIN-1669).
        said.extend(skein::gitgate::recheck_expiry());
        // And CI on each repository's default branch: a red commit becomes one Inbox row naming
        // its jobs, and a later passing one clears it (SKEIN-1554). This pass rather than a timer
        // of its own, because it is the one that already asks GitHub.
        said.extend(skein::ci::watch_pass().unwrap_or_else(|why| vec![why]));
        Ok(said)
    }
}

/// **The disk noun's reconciler** (SKEIN-1516): a box's ask for more disk that its allowance now
/// covers, because the owner raised it in the box's settings or the fleet's default rather than
/// pressing the ask's button, is closed `covered` and the box told (`diskask::settle_covered`).
/// A minute: the box is waiting on the answer, and a pass with no ask waiting reads its copies.
struct DiskAsks;

impl Reconciler for DiskAsks {
    fn name(&self) -> &'static str {
        "disk-asks"
    }
    fn keeps(&self) -> &'static str {
        "no disk ask left waiting once the allowance covers it"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(60)
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        skein::diskask::settle_covered(&skein::place::fleet_sandbox())
    }
}

/// Start every reconciler on the server's registry.
pub(super) fn start_reconcilers() {
    let registry = skein::reconcile::registry();
    // The loops on clocks of their own, listed now rather than at their first pass, so that each
    // row is there from the start, whether or not its loop has run.
    for o in OUTSIDE {
        outside(o.name);
    }
    for watch in skein::health::watches() {
        if let Err(why) = skein::reconcile::start(registry, watch) {
            eprintln!("skein: {why}");
        }
    }
    let home = skein::config::skein_home();
    for started in [
        skein::reconcile::start(registry, Logins),
        skein::reconcile::start(registry, Browsers),
        skein::reconcile::start(registry, Pairs),
        skein::reconcile::start(registry, Revocations),
        skein::reconcile::start(registry, Moves),
        skein::reconcile::start(registry, Uploads),
        // The fleet's disk, said out loud rather than waited to be asked about (SKEIN-728,
        // SKEIN-734); its pass and its period are `announce`'s own, where a test drives them.
        skein::reconcile::start(registry, skein::announce::watch_fleet_disk()),
        skein::reconcile::start(registry, BoxResources),
        skein::reconcile::start(registry, Grants),
        skein::reconcile::start(registry, ToolCaches::default()),
        skein::reconcile::start(registry, TidyFacts),
        // The fleet's usage once an hour.
        skein::reconcile::start(registry, health::Usage),
        // The fleet's agent CLI and Rust toolchain versions (SKEIN-1372): new ones fetched and
        // tested on skein's own clock, and boxes behind a rollout restarted onto it once idle.
        skein::reconcile::start(registry, versions::Versions::default()),
        skein::reconcile::start(registry, versions::Rollouts),
        skein::reconcile::start(registry, restarts::Restarts),
        // Each repo's memory files, committed to their history as boxes change them, whether or
        // not a cockpit is open (SKEIN-1672).
        skein::reconcile::start(registry, memories::Memories::default()),
        skein::reconcile::start(registry, Unowned),
        skein::reconcile::start(registry, Tokens),
        skein::reconcile::start(registry, DiskAsks),
        // Which release of skein is the latest, for the page's line (SKEIN-2187).
        skein::reconcile::start(registry, skein::update::released::watch()),
        // Each box's inbox, given back any answer skein's records hold and it lacks, and each
        // box's outbox, copied as it is filed, each new request answered `received` or `refused`
        // (SKEIN-1517).
        skein::reconcile::start(registry, Inboxes),
        skein::reconcile::start(registry, Outboxes),
        // Each paired machine's status, with or without a machine port of this machine's own
        // (SKEIN-1741).
        skein::reconcile::start(registry, pairing::MachineLook(home.clone())),
        skein::reconcile::start(registry, pairing::VisitingBoxes(home)),
    ] {
        if let Err(why) = started {
            eprintln!("skein: {why}");
        }
    }
}

/// Every reconciler this server runs, with its last run and result: `skein::reconcile::Status`.
pub(super) async fn api_reconcilers() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "reconcilers": skein::reconcile::registry().view() }))
}

/// **Each box's inbox holding every answer skein recorded for it** (SKEIN-1517):
/// `inbox::keep_every_box`, every `inbox::KEEP_EVERY`.
struct Inboxes;

impl Reconciler for Inboxes {
    fn name(&self) -> &'static str {
        "inboxes"
    }
    fn keeps(&self) -> &'static str {
        "each box's inbox holding every answer skein recorded for it"
    }
    fn every(&self) -> Duration {
        skein::inbox::KEEP_EVERY
    }
    /// At once: an answer recorded while the server was down is in the box's inbox when it starts,
    /// not one period later.
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        let put = skein::inbox::keep_every_box()
            .map_err(|e| format!("answers not put back in the boxes' inboxes: {e}"))?;
        Ok(match put {
            0 => Vec::new(),
            n => vec![format!("{n} answer(s) put back in the boxes' inboxes")],
        })
    }
}

/// **Each box's outbox copied as it is filed** (SKEIN-1517): `inbox::read_outboxes`, every
/// `outbox::COPY_EVERY`.
struct Outboxes;

impl Reconciler for Outboxes {
    fn name(&self) -> &'static str {
        "outboxes"
    }
    fn keeps(&self) -> &'static str {
        "each box's outbox copied, and each new request answered received or refused"
    }
    fn every(&self) -> Duration {
        skein::outbox::COPY_EVERY
    }
    /// At once: a request filed while the server was down is answered when it starts, not one
    /// period later.
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        match skein::inbox::read_outboxes() {
            failed if failed.is_empty() => Ok(Vec::new()),
            failed => Err(format!(
                "the boxes' outboxes were not all read: {}",
                failed.join("; ")
            )),
        }
    }
}

/// One loop the server runs by itself and records on the registry: what it keeps, how often, and
/// why it runs by itself.
pub(super) struct Outside {
    pub name: &'static str,
    pub keeps: &'static str,
    pub every: Duration,
    pub why: &'static str,
}

/// **Every unattended loop `serve` starts besides the registry's own** (SKEIN-1523), each listed on
/// the registry by [`outside`] with why it runs by itself. What a person starts (a repo move, a
/// terminal, an upload) is not here: it follows that person's request and ends with it. The event
/// stream is not either: it runs only while a page listens.
pub(super) const OUTSIDE: &[Outside] = &[
    Outside {
        name: "fleet-owner",
        keeps: "this machine the owner of the fleet's volume",
        every: skein::fence::BEAT_EVERY,
        why: "it stops this server the moment another machine takes the volume over, on a thread \
              of its own so that nothing busy can delay it",
    },
    Outside {
        name: "docker",
        keeps: "dockerd running for the boxes that use it",
        every: skein::dockerd::POLL,
        why: "a look waits out dockerd's grace period, up to five minutes, and keeps its own \
              backoff, where the registry waits a fixed time between passes",
    },
    Outside {
        name: "heavy-jobs",
        keeps: "the heavy-work queue: each job granted, started and ended",
        every: Duration::from_secs(2),
        why:
            "its look is timed while it runs, so a sandbox that stops answering is said before the \
              pass ends, and a pass on the registry says nothing until it ends",
    },
];

/// One look at the Docker daemon, by a server whose daemon it is. A server a test started keeps none:
/// the machine's, which on a fleet is the live one, would have its OOM score written and be started
/// again (`docs/decisions/tests-never-reach-a-live-fleet.md`).
pub(super) fn look_after_docker() -> Result<Vec<String>, String> {
    skein::dockerd::look_once(
        skein::place::may_change_this_machine(),
        skein::fleet::docker_rootless(),
    )
}

/// The registry's row for the loop named `name` in [`OUTSIDE`], listed on first asking. `None` for a
/// name [`OUTSIDE`] does not hold, or a row that could not be listed; the loop then runs unrecorded,
/// and the reason is in the server's log.
pub(super) fn outside(name: &str) -> Option<std::sync::Arc<skein::reconcile::Entry>> {
    static LISTED: std::sync::Mutex<Vec<(&str, std::sync::Arc<skein::reconcile::Entry>)>> =
        std::sync::Mutex::new(Vec::new());
    let o = OUTSIDE.iter().find(|o| o.name == name)?;
    let mut listed = LISTED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, entry)) = listed.iter().find(|(n, _)| *n == o.name) {
        return Some(entry.clone());
    }
    match skein::reconcile::registry().outside(o.name, o.keeps, o.every, o.why) {
        Ok(entry) => {
            listed.push((o.name, entry.clone()));
            Some(entry)
        }
        Err(why) => {
            eprintln!("skein: {why}");
            None
        }
    }
}

/// Run one pass of the loop named `name` in [`OUTSIDE`], recorded on its row: what it closed, or
/// why it failed.
pub(super) fn record(
    name: &str,
    pass: impl FnOnce() -> Result<Vec<String>, String>,
) -> Result<Vec<String>, String> {
    let entry = outside(name);
    if let Some(entry) = &entry {
        skein::reconcile::begin(entry);
    }
    let got = pass();
    if let Some(entry) = &entry {
        skein::reconcile::end(entry, &got);
    }
    got
}

#[cfg(test)]
mod tests {
    /// **A server a test started never looks after the machine's own Docker daemon.** What makes it
    /// fail: a look taken all the same; the watchdog then has a state to show.
    #[test]
    fn a_test_never_looks_after_the_machines_own_docker_daemon() {
        assert_eq!(super::look_after_docker(), Ok(Vec::new()));
        assert_eq!(skein::dockerd::snapshot(), serde_json::Value::Null);
    }
}

//! The reconcilers this server runs on `skein::reconcile`'s registry, and `/api/reconcilers`, which
//! lists each with its last run and result (SKEIN-1516, SKEIN-1523).
//!
//! Six loops are not on it, and `main` starts them; each is named in [`OUTSIDE`] with why, and the
//! Fleet page lists them under the registry's. Three for a reason the trait cannot carry:
//! `fence::beat`, which must stop the process the moment the volume is taken over, on a thread of
//! its own so a busy runtime cannot delay it; `dockerd::watch_forever`, whose look blocks for the
//! grace period and keeps its own backoff, on its own OS thread; and `jobs::watch_jobs`, whose look
//! is timed while it runs (`jobs::pulse::timed`), so a sandbox that stops answering is said
//! mid-pass, which a pass that only reports when it ends cannot do. The inbox and outbox watchers
//! and the look at the paired machines are one pass on a timer, and are not moved yet.

use super::*;
use skein::reconcile::Reconciler;

/// **One login anywhere, everywhere.**
///
/// Claude invalidates sessions often, and every invalidation used to cost one interactive login
/// PER BOX — reported as six or seven a day on a fleet of a dozen. The launcher's rule only lets a
/// box's login heal the fleet's when the fleet "holds no login at all", and an invalidated
/// credential still counted as holding one, so nothing could ever heal anything.
///
/// It also only ran at box session start, which is why this is a reconciler rather than a hook: a
/// login typed inside a running box has to reach the others without restarting them.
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
        "each write request a standing pair grant covers, granted"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(30)
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        let granted = skein::gitgate::answer_by_pairs();
        if !granted.is_empty() {
            skein::queue::forget_decisions();
        }
        let mut said = Vec::new();
        for (box_name, what) in granted {
            said.push(what);
            for problem in skein::gitgate::refresh_tokens(&box_name) {
                said.push(format!("git token for {box_name}: {problem}"));
            }
        }
        Ok(said)
    }
}

/// **A token a tracking change could not revoke, tried again** (SKEIN-1333, the owner's decision
/// of 2026-10-26: save and warn). The person was told when they made the change; this is the
/// "skein will try again" half. Five minutes: nothing is waiting on it, and a tracker that was down
/// is usually back by then.
struct Revocations;

impl Reconciler for Revocations {
    fn name(&self) -> &'static str {
        "revocations"
    }
    fn keeps(&self) -> &'static str {
        "each token a tracking change could not revoke, revoked"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(300)
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        Ok(skein::tracking::retry_pending_revocations())
    }
}

/// A sealed file of a move that arrived, or was called off, from a command run beside this server
/// or a repo removed since (SKEIN-1806).
struct Moves;

impl Reconciler for Moves {
    fn name(&self) -> &'static str {
        "moves"
    }
    fn keeps(&self) -> &'static str {
        "no sealed file of a move that is over"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(300)
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        Ok(skein::volume::sweep_moves()
            .into_iter()
            .map(|name| format!("removed {name} from the moves folder: its move is over"))
            .collect())
    }
}

/// A folder uploaded for a repo that was never added, removed a day after its last file
/// (SKEIN-1673). It says what it removed.
struct Uploads;

impl Reconciler for Uploads {
    fn name(&self) -> &'static str {
        "uploads"
    }
    fn keeps(&self) -> &'static str {
        "no uploaded folder a day past its last file for a repo never added"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(300)
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        Ok(skein::repos::sweep_folder_uploads())
    }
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

/// Containers and cgroups no box owns: report the containers, remove the empty cgroups.
struct Unowned;

impl Reconciler for Unowned {
    fn name(&self) -> &'static str {
        "unowned"
    }
    fn keeps(&self) -> &'static str {
        "containers no box owns reported, empty cgroups removed"
    }
    fn every(&self) -> Duration {
        skein::fleet::RECONCILE_EVERY
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        skein::fleet::reconcile_unowned();
        Ok(Vec::new())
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
        // The board's own list, so a destroyed box is not minted for and a box skein cannot
        // currently see is simply skipped this round rather than losing its token. Skein's boxes
        // only: a sandbox skein did not place has none of this mounted, so a token minted for it is
        // written to a host directory nothing will ever read. The same loop a stored or forgotten
        // token runs (SKEIN-1278).
        let mut said: Vec<String> = refresh_every_box()
            .into_iter()
            .map(|problem| format!("git token for {problem}"))
            .collect();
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
        said.extend(skein::ci::watch_pass());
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
        // The fleet's usage once an hour, and each box's own spend from it (SKEIN-1384).
        skein::reconcile::start(registry, health::Usage),
        // The fleet's agent CLI and Rust toolchain versions (SKEIN-1372): new ones fetched and
        // tested on skein's own clock, and boxes behind a rollout restarted onto it once idle.
        skein::reconcile::start(registry, versions::Versions::default()),
        skein::reconcile::start(registry, versions::Rollouts),
        // Each repo's memory files, committed to their history as boxes change them, whether or
        // not a cockpit is open (SKEIN-1672).
        skein::reconcile::start(registry, memories::Memories::default()),
        skein::reconcile::start(registry, Unowned),
        skein::reconcile::start(registry, Tokens),
        skein::reconcile::start(registry, DiskAsks),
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

/// One loop the server runs by itself that is not on the registry: what it keeps, why it is kept
/// outside, and the text in `main` that starts it.
#[derive(serde::Serialize)]
pub(super) struct Outside {
    pub name: &'static str,
    pub keeps: &'static str,
    pub why: &'static str,
    /// Text that occurs once in `serve`, where the loop is started: how the test below finds it,
    /// and read by nothing else.
    #[serde(skip)]
    #[cfg_attr(not(test), allow(dead_code))]
    site: &'static str,
}

/// A loop that is a plain tick and one blocking pass, which the registry could run as it is.
const NOT_MOVED: &str = "not moved onto it yet: one pass on a timer, which the registry could run";

/// **Every unattended loop `serve` starts besides the registry's**, for the Fleet page (SKEIN-1523):
/// so that what runs with nobody watching is listed in one place, the registry's with its last run
/// and these with why they have none. What a person starts (a repo move, a terminal, an upload) is
/// not here: it follows that person's request and ends with it. The event stream is not either: it
/// runs only while a page listens.
pub(super) const OUTSIDE: &[Outside] = &[
    Outside {
        name: "fleet owner",
        keeps: "this machine the owner of the fleet's volume",
        why: "it stops this server the moment another machine takes the volume over, on a thread \
              of its own so that nothing busy can delay it",
        site: ".name(\"fleet-owner\".into())",
    },
    Outside {
        name: "docker",
        keeps: "dockerd running for the boxes that use it",
        why: "a look waits out dockerd's grace period, up to five minutes, and keeps its own \
              backoff, where the registry waits a fixed time between passes",
        site: ".name(\"docker-watchdog\".into())",
    },
    Outside {
        name: "heavy jobs",
        keeps: "the heavy-work queue: each job granted, started and ended",
        why:
            "its look is timed while it runs, so a sandbox that stops answering is said before the \
              pass ends, and a pass on the registry says nothing until it ends",
        site: "skein::jobs::watch_jobs(",
    },
    Outside {
        name: "inboxes",
        keeps: "each box's inbox holding every answer skein recorded for it",
        why: NOT_MOVED,
        site: "skein::inbox::watch_inboxes()",
    },
    Outside {
        name: "outboxes",
        keeps: "each box's outbox copied, and each new request answered received or refused",
        why: NOT_MOVED,
        site: "skein::inbox::watch_outboxes()",
    },
    Outside {
        name: "paired machines",
        keeps: "each paired machine told this one's status, and its own heard",
        why: NOT_MOVED,
        site: "start_machine_look(skein::config::skein_home())",
    },
];

/// [`OUTSIDE`], for the Fleet page: it does not change while the server runs, so the page asks once.
pub(super) async fn api_reconcilers_outside() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "outside": OUTSIDE }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Every loop `serve` starts is on the registry or in [`OUTSIDE`]** (SKEIN-1523). Read from
    /// the source, from `serve` to the router: each statement that starts a loop (`tokio::spawn(`,
    /// a `std::thread::Builder`) and the one call that starts one elsewhere
    /// (`start_machine_look`, in `pairing.rs`). Each entry's site is there once, and there are as
    /// many entries as starts.
    ///
    /// What would make it fail: a loop started in `serve` and not listed (one more start than
    /// entries); an entry for a loop no longer started there (its site gone); two entries naming
    /// one start (a site twice); or two entries with one name.
    #[test]
    fn every_loop_the_server_starts_is_on_the_registry_or_listed_outside_it() {
        let main = include_str!("main.rs");
        let from = main.find("async fn serve(").expect("main.rs has serve");
        let to = main
            .find("let app = Router::new()")
            .expect("serve builds the router");
        let serve = &main[from..to];
        let starts = serve
            .lines()
            .map(str::trim_start)
            .filter(|l| !l.starts_with("//"))
            .filter(|l| {
                l.starts_with("tokio::spawn(")
                    || l.contains("std::thread::Builder::new()")
                    || l.starts_with("start_machine_look(")
            })
            .count();
        for o in OUTSIDE {
            assert_eq!(
                serve.matches(o.site).count(),
                1,
                "{}: its site {:?} is not started once in serve",
                o.name,
                o.site
            );
        }
        assert_eq!(
            starts,
            OUTSIDE.len(),
            "serve starts {starts} loops besides the registry's and OUTSIDE lists {}",
            OUTSIDE.len()
        );
        let mut names: Vec<&str> = OUTSIDE.iter().map(|o| o.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), OUTSIDE.len(), "two entries share a name");
    }
}

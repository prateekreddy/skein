//! The reconcilers this server runs on `skein::reconcile`'s registry, and `/api/reconcilers`, which
//! lists each with its last run and result (SKEIN-1516, SKEIN-1523). The loops not yet moved onto
//! it are still started one by one in `main`.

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

/// Start every reconciler on the server's registry.
pub(super) fn start_reconcilers() {
    let registry = skein::reconcile::registry();
    for started in [
        skein::reconcile::start(registry, Logins),
        skein::reconcile::start(registry, Browsers),
        skein::reconcile::start(registry, Pairs),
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

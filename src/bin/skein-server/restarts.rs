//! "Restart them all" on Settings, Update (SKEIN-1428): what it would restart, the run while it
//! goes, "Restart now", "Cancel", and the loop that carries it out (`skein::fleet::restarts`).

use super::*;
use skein::state::notice;

/// The route the event stream names when the run changed.
const ROUTE: &str = "/api/restarts";

/// One box on the old build, as the page lists it before the person confirms.
#[derive(serde::Serialize)]
struct Old {
    name: String,
    /// What a restart would end, in words; empty for an idle box.
    work: Vec<String>,
    /// Whether its agent can be told and wake for it: its plugin reports its turns itself. One from
    /// before that did may only stop.
    hears: bool,
}

/// The running boxes the Update page calls old: behind on what an update moves, the launcher or the
/// kit, and not one whose only difference is a setting somebody changed.
fn old_boxes() -> Vec<String> {
    load_views()
        .into_iter()
        .filter(|v| v.cover == "older" && on_old_build(&v.stale))
        .map(|v| v.name)
        .collect()
}

fn on_old_build(stale: &[String]) -> bool {
    stale.is_empty() || stale.iter().any(|k| k == "launcher" || k == "kit")
}

/// The run, or null when none stands and none ended lately.
pub(super) async fn api_restarts() -> Response {
    answer(|| {
        let run = skein::state::notice::read(&skein::config::skein_home())?;
        let shown = notice::shown(run, chrono::Utc::now());
        Ok(serde_json::json!({ "run": shown }))
    })
    .await
}

/// The boxes on the old build with what each has running, read now.
pub(super) async fn api_restarts_old() -> Response {
    answer(|| {
        let boxes: Vec<Old> = old_boxes()
            .into_iter()
            .map(|name| Old {
                work: skein::board::work_now(&name),
                hears: skein::board::engine_exact(&name).is_some(),
                name,
            })
            .collect();
        Ok(serde_json::json!({ "boxes": boxes }))
    })
    .await
}

#[derive(serde::Deserialize)]
pub(super) struct RestartAllReq {
    /// The boxes the person was shown and confirmed.
    names: Vec<String>,
}

/// Begin the run over the boxes the person confirmed that are still running on the old build.
pub(super) async fn api_restarts_begin(Json(req): Json<RestartAllReq>) -> Response {
    answer(move || {
        let boxes = old_boxes()
            .into_iter()
            .filter(|name| req.names.contains(name))
            .filter_map(|name| Some((name.clone(), Live.start_of(&name)?)))
            .collect();
        let now = chrono::Utc::now();
        let id = now.format("%Y%m%d%H%M%S").to_string();
        skein::state::notice::begin(&skein::config::skein_home(), &id, boxes, now)?;
        carry_out(now)
    })
    .await
}

/// "Restart now".
pub(super) async fn api_restarts_now() -> Response {
    answer(|| {
        let now = chrono::Utc::now();
        match skein::state::notice::hurry(&skein::config::skein_home(), now)? {
            true => carry_out(now),
            false => Err("nothing is waiting to be restarted".into()),
        }
    })
    .await
}

/// "Cancel".
pub(super) async fn api_restarts_cancel() -> Response {
    answer(|| {
        let now = chrono::Utc::now();
        match skein::state::notice::cancel(&skein::config::skein_home(), now)? {
            true => carry_out(now),
            false => Err("nothing is waiting to be restarted".into()),
        }
    })
    .await
}

/// A pass at once after a press, so the page is answered with what the press did.
fn carry_out(now: chrono::DateTime<chrono::Utc>) -> Result<serde_json::Value, String> {
    one_pass(now)?;
    skein::stream::stale(ROUTE);
    let run = skein::state::notice::read(&skein::config::skein_home())?;
    Ok(serde_json::json!({ "run": notice::shown(run, now) }))
}

/// `f`'s answer, off the async threads; what it refuses is a 409 in its own words.
async fn answer(
    f: impl FnOnce() -> Result<serde_json::Value, String> + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(body)) => Json(body).into_response(),
        Ok(Err(why)) => (StatusCode::CONFLICT, why).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// One pass at a time: a press runs one beside the loop's.
fn one_pass(now: chrono::DateTime<chrono::Utc>) -> Result<Vec<String>, String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    skein::fleet::restarts::pass(now, &Live)
}

/// The boxes of this fleet, under this server's one hold per box's restart.
struct Live;

impl Live {
    fn start_of(&self, name: &str) -> Option<notice::Start> {
        skein::place::shared_record(name).map(|r| notice::Start::from(&r))
    }
}

impl skein::fleet::restarts::Fleet for Live {
    type Hold = Restarting;
    fn up(&self, name: &str) -> Option<bool> {
        skein::fleet::fleet_liveness().get(name).copied()
    }
    fn start(&self, name: &str) -> Option<notice::Start> {
        self.start_of(name)
    }
    fn work(&self, name: &str) -> bool {
        !skein::board::work_now(name).is_empty()
    }
    fn hold(&self, name: &str) -> Option<Restarting> {
        Restarting::take(name)
    }
    fn restart(&self, hold: Restarting, name: &skein::util::Name, cut_off: bool) {
        let name = name.clone();
        std::thread::spawn(move || {
            // Before the restart: the new session's signal starts with none.
            let background = skein::board::engine_watchers(&name);
            let result = restart_one(&name);
            match &result {
                Ok(()) => {
                    skein::fleet::self_asks::restarted(&name);
                    if let Some(note) = skein::fleet::restarts::back_note(cut_off, &background) {
                        let kind = skein::fleet::versions::RESTARTED_KIND;
                        if let Err(e) = skein::mailbox::send_message(&name, kind, &note) {
                            eprintln!("skein: {name} was not told it was restarted: {e}");
                        }
                    }
                }
                Err(why) => eprintln!("skein: restarting {name} failed: {why}"),
            }
            // Recorded before the hold is let go, so no pass reads the box in between.
            let now = chrono::Utc::now();
            if let Err(e) = skein::fleet::restarts::finished(&name, result, now) {
                eprintln!("skein: how {name}'s restart ended was not recorded: {e}");
            }
            drop(hold);
            skein::stream::stale(ROUTE);
        });
    }
}

/// The whole box, as its own Restart does it, then its agent reopened on its conversation. A failed
/// start is remembered for the board by `restart_box` itself.
fn restart_one(name: &skein::util::Name) -> Result<(), String> {
    let restarted = skein::sandbox::restart_box(name, None, skein::reports::StopReason::Restart)?;
    for warning in restarted.warnings {
        eprintln!("{warning}");
    }
    skein::sandbox::reopen_agent_session(name)
}

/// The run carried out: `fleet::restarts::pass`, every two seconds, as often as a box's outbox is
/// read. With no run it reads one small file.
pub(super) struct Restarts;

impl skein::reconcile::Reconciler for Restarts {
    fn name(&self) -> &'static str {
        "restarts"
    }
    fn keeps(&self) -> &'static str {
        "each box of \"Restart them all\" told, and restarted once it is idle or due"
    }
    fn every(&self) -> Duration {
        skein::outbox::COPY_EVERY
    }
    /// At once: a wait that stood when the last server stopped goes on.
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        let said = one_pass(chrono::Utc::now())?;
        if !said.is_empty() {
            skein::stream::stale(ROUTE);
        }
        Ok(said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A box is on the old build by what an update moves**, as the page's `updBoxesOld` reads it.
    ///
    /// What would make it fail: a box restarted for a setting its person changed, which the page
    /// does not list, or one behind on both left out.
    #[test]
    fn only_what_an_update_moves_makes_a_box_old() {
        let old =
            |keys: &[&str]| on_old_build(&keys.iter().map(|k| k.to_string()).collect::<Vec<_>>());
        assert!(old(&[]) && old(&["launcher"]) && old(&["ceiling", "kit"]));
        assert!(!old(&["ceiling"]));
    }
}

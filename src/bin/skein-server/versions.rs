//! The fleet's agent CLI and Rust toolchain versions: the view, the owner's "Roll out" and
//! "Remove", and the two loops that fetch new versions and move idle boxes onto a rollout
//! (SKEIN-1372, `skein::fleet::versions`).

use super::*;

/// Each component's current and previous version, every version the depot holds with its size,
/// tests and users, and the running boxes still waiting to restart onto the current one, each with
/// what holds it back as the restart pass reads it now (`Live`, SKEIN-1680). Beside them,
/// the TypeScript the mod is checked with, which is shown and never rolled out.
pub(super) async fn api_versions() -> Json<serde_json::Value> {
    let found = tokio::task::spawn_blocking(|| {
        (
            skein::fleet::versions::view(&Live),
            skein::fleet::versions::typescript_view(),
        )
    })
    .await;
    Json(match found {
        Ok((components, typescript)) => {
            serde_json::json!({ "components": components, "typescript": typescript })
        }
        Err(e) => serde_json::json!({ "error": e.to_string() }),
    })
}

#[derive(serde::Deserialize)]
pub(super) struct RolloutReq {
    component: String,
    entry: String,
}

/// "Roll out", for a Rust toolchain: the entry becomes what every box of the component starts on.
/// Running boxes are not touched; each moves when it is idle.
///
/// **Refused for Claude Code** (SKEIN-1655): it rolls out on its own, to the newest version that
/// passes skein's test of its mod (`fleet::versions::roll_forward`), and a press of another one
/// would be undone at the next watch pass.
pub(super) async fn api_versions_rollout(Json(r): Json<RolloutReq>) -> Response {
    if let Some(why) = refuse_press(&r.component) {
        return (StatusCode::CONFLICT, why).into_response();
    }
    match tokio::task::spawn_blocking(move || {
        skein::fleet::versions::rollout(&r.component, &r.entry)
    })
    .await
    {
        Ok(Ok(rolled)) => Json(rolled).into_response(),
        Ok(Err(e)) => (StatusCode::CONFLICT, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Why a "Roll out" press of `component` is refused before it reaches the rollout, or `None`.
pub(super) fn refuse_press(component: &str) -> Option<String> {
    skein::fleet::versions::rolls_out_by_itself(component).then(|| {
        format!(
            "{component} rolls out by itself: the newest version that passes skein's test of its \
             mod becomes current, and each box moves when it is idle. Its floor is \
             src/claude-code.version, moved by a reviewed commit."
        )
    })
}

#[derive(serde::Deserialize)]
pub(super) struct VersionsCleanReq {
    kind: String,
    /// The entries the person confirmed, exactly as the view showed them.
    #[serde(default)]
    names: Vec<String>,
}

/// Remove the versions the person confirmed, each only if nothing keeps it at that moment.
pub(super) async fn api_versions_clean(Json(r): Json<VersionsCleanReq>) -> Response {
    match tokio::task::spawn_blocking(move || skein::fleet::versions::clean(&r.kind, &r.names))
        .await
    {
        Ok(Ok(done)) => Json(done).into_response(),
        Ok(Err(e)) => (StatusCode::CONFLICT, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// How long after the server starts the first fetch pass runs, and then how often. Six hours: an
/// agent CLI ships a few times a week, and this is a network call per fleet. Not at boot, so
/// starting the cockpit is not a network call.
const FETCH_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const FIRST_FETCH_AFTER: Duration = Duration::from_secs(10 * 60);

/// **New versions, fetched, tested and rolled out on skein's own clock** (the owner's decisions 1
/// and A9): the npm registry is asked for each CLI's newest version, a missing one is filled and
/// tested, the newest Claude Code that passes is rolled out, and a repo toolchain a box needs is
/// fetched. A Rust toolchain is still rolled out only by a press. A reconciler on the server's
/// registry (SKEIN-1516): a pass every five minutes serves the repo toolchains, and one at most
/// every [`FETCH_EVERY`] also fetches.
#[derive(Default)]
pub(super) struct Versions {
    last_fetch: std::sync::Mutex<Option<std::time::Instant>>,
}

impl skein::reconcile::Reconciler for Versions {
    fn name(&self) -> &'static str {
        "versions"
    }
    fn keeps(&self) -> &'static str {
        "new agent CLI and toolchain versions fetched, tested and rolled out"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(5 * 60)
    }
    fn first(&self) -> Duration {
        FIRST_FETCH_AFTER
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        let due = {
            let mut last = self.last_fetch.lock().unwrap_or_else(|e| e.into_inner());
            let due = last.is_none_or(|t| t.elapsed() >= FETCH_EVERY);
            if due {
                *last = Some(std::time::Instant::now());
            }
            due
        };
        let sandbox = skein::place::fleet_sandbox();
        let mut said = Vec::new();
        if due {
            said.extend(skein::fleet::versions::watch_pass(&sandbox));
        }
        said.extend(skein::fleet::versions::serve_repo_toolchains(&sandbox));
        Ok(said)
    }
}

static IDLE: std::sync::OnceLock<skein::fleet::versions::IdleMemory> = std::sync::OnceLock::new();

/// The board and the boxes, as the restart pass reads and moves them (`versions::Boxes`).
struct Live;

impl skein::fleet::versions::Boxes for Live {
    fn stale_of(&self, name: &str) -> Vec<&'static str> {
        skein::fleet::running_record(name)
            .map(|r| skein::fleet::why_cover_is_stale(name, &r))
            .unwrap_or_default()
    }
    fn now(&self, name: &str) -> skein::fleet::versions::BoxNow {
        skein::fleet::versions::BoxNow {
            state: skein::board::engine_state(name),
            exact: skein::board::engine_exact(name),
            name: name.to_string(),
        }
    }
    fn waits_on_owner(&self, name: &str) -> Result<bool, String> {
        skein::queue::waits_on_owner(name)
    }
    fn others(&self, name: &str) -> Result<Vec<String>, String> {
        skein::fleet::idle::others_now(name)
    }
    fn watchers(&self, name: &str) -> Vec<String> {
        skein::board::engine_watchers(name)
    }
    fn restart(&self, name: &str) -> Result<(), String> {
        let _held =
            Restarting::take(name).ok_or_else(|| format!("{name} is already being restarted"))?;
        // The whole box, through `skein restart`'s own path (SKEIN-1326), so it starts on what a
        // start binds now; then its agent reopened on its conversation with nothing sent to it
        // (SKEIN-1071's reopen), so it is waiting where it was.
        let name = &skein::util::Name::checked(name)?;
        // Nobody pressed anything, so the log is where a start's warning goes (SKEIN-1937); the
        // Inbox names an uncapped box meanwhile.
        for warning in
            skein::sandbox::restart_box(name, None, skein::reports::StopReason::Rollout)?.warnings
        {
            eprintln!("{warning}");
        }
        skein::sandbox::reopen_agent_session(name)
    }
    fn tell(&self, name: &str, note: &str) -> Result<(), String> {
        skein::mailbox::send_message(name, skein::fleet::versions::RESTARTED_KIND, note)
    }
}

/// **Boxes behind a rollout move when they are truly idle** (the owner's decisions 2 and A9), once
/// a minute, by `fleet::versions::restart_onto_rollouts`: the box's engine state, its process and
/// its engine's own turn facts (`board::engine_state`, `board::engine_exact`), whether anything it
/// asked of the owner waits (`queue::waits_on_owner`) and whether anything runs in it that is not
/// its agent's (`fleet::idle::others_now`), each read again at the restart, and the cockpit's own
/// whole-box restart hold, so a person's press and this never restart one box twice at once. A box
/// whose engine held shells or monitors in the background is left a note naming them. A
/// reconciler on the server's registry (SKEIN-1516) whose first pass runs at start.
pub(super) struct Rollouts;

impl skein::reconcile::Reconciler for Rollouts {
    fn name(&self) -> &'static str {
        "rollout-restarts"
    }
    fn keeps(&self) -> &'static str {
        "each idle box behind a rollout restarted onto it"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(60)
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        use skein::fleet::versions::Boxes;
        let boxes: Vec<skein::fleet::versions::BoxNow> = load_views()
            .into_iter()
            .map(|v| Live.now(&v.name))
            .collect();
        Ok(skein::fleet::versions::restart_onto_rollouts(
            &boxes,
            std::time::Instant::now(),
            IDLE.get_or_init(Default::default),
            &Live,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A "Roll out" press of Claude Code is refused; a Rust toolchain's is let through**
    /// (SKEIN-1655).
    ///
    /// What makes it fail: dropping the refusal (claude's press would reach `rollout` and be
    /// undone at the next watch pass), or refusing every component (the toolchain's only press
    /// is gone).
    #[test]
    fn a_press_is_refused_for_claude_and_kept_for_rust() {
        let why = refuse_press("claude").expect("claude's press is refused");
        assert!(why.contains("rolls out by itself"), "{why}");
        assert_eq!(refuse_press(skein::fleet::versions::RUST), None);
    }
}

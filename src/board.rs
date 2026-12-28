//! The fleet, enriched and sorted so the first row is the one that needs you.
//!
//! One projection, rendered by both surfaces: the CLI table and the cockpit board are the same
//! `BoxView` list, which is why they cannot disagree about what a box is doing.
//!
//! **The placements are the source of record, and the registry only enriches.** A box exists
//! because skein placed it in the fleet sandbox; the registry carries the one datum the placement
//! cannot — the agent's turn state. Getting that the wrong way round is how a board shows boxes
//! that were destroyed, and keeps showing them.
//!
//! `sbx ls` is asked nowhere here (SKEIN-484). A box is not a sandbox — `sbx ls` has never heard of
//! one — so the listing served only the per-VM model, at one subprocess every two seconds for every
//! open browser tab, which was the most expensive thing a board tick did. It reached the board only
//! when `fleet_sandbox` was blank, and since SKEIN-484 `load_config` will not hand anybody a blank
//! one: a fleet always has a name, so the placements always have a register to be.
//!
//! The order is "who needs me first" rather than alphabetical or newest-first, because a board that
//! is read at a glance answers exactly one question and the answer has to be the top row.

use crate::diff::DiffStat;
use crate::fleet::{box_disk_limit, idle::ExactTurn};
use crate::place::{fleet_sandbox, placed_boxes, shared_record};
use crate::registry::{store_for_box, AGENT_STARTING, NOT_STARTED};
use crate::repos::{launch_spec_agent, launch_spec_branch, repo_for_box};
use crate::runtime::valid_runtime;
use crate::sbx::{box_liveness, git_branch_for, Liveness};
use crate::signals::{
    classify_message, engine_agents_line, engine_limit_line, engine_stop_line, engine_task,
    engine_turn_state, hook_health, is_generic_wait, launch_line, mod_load, trust_prompt_of,
    turn_state, EngineRead, Pause, Reports, SessionSignal, StatusFrom, TurnState,
};
use crate::state::box_status;
use crate::util::{first_line, shorten, Name};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, SystemTime};

/// The fleet as one look found it: the rows, and what each box reported that its row was worked out
/// from, by the box's name.
pub struct Board {
    /// When the look began.
    pub began: std::time::Instant,
    /// The same by the clock that files are stamped with.
    began_at: SystemTime,
    pub said: HashMap<String, Reports>,
    pub views: Vec<BoxView>,
}

/// How far a file's stamp may be behind the clock: the kernel stamps with the time of its last
/// timer tick.
const STAMP_BEHIND: Duration = Duration::from_millis(20);

impl Board {
    /// This board with what has been written since it was begun: the rows of the boxes that have
    /// reported since are read again, and every row where a box was placed, started or removed.
    pub fn caught_up(mut self) -> Board {
        let since = self.began_at - STAMP_BEHIND;
        if crate::fleet::placed_or_started_since(since) {
            return read();
        }
        let moved: BTreeSet<String> = self
            .views
            .iter()
            .map(|view| view.name.clone())
            .filter(|name| Reports::written_since(name, since))
            .collect();
        if !moved.is_empty() {
            let now = read_rows(Some(&moved));
            self.views.retain(|view| !moved.contains(&view.name));
            self.said.retain(|name, _| !moved.contains(name));
            self.views.extend(now.views);
            self.said.extend(now.said);
            sort(&mut self.views);
        }
        self
    }
}

/// The fleet, enriched and sorted "who needs me first" (tier asc, then name).
///
/// Not a `Result`: no path through the body returned `Err`, and a `Result` that is never `Err` had
/// its callers writing `unwrap_or_default()` for a case that does not exist (SKEIN-1285).
pub fn load_views() -> Vec<BoxView> {
    read().views
}

/// [`load_views`], with the reports the rows were worked out from.
pub fn read() -> Board {
    read_rows(None)
}

/// [`read`], or only the rows of the boxes `only` names.
fn read_rows(only: Option<&BTreeSet<String>>) -> Board {
    let (began, began_at) = (std::time::Instant::now(), SystemTime::now());
    // **Which boxes exist is a question the placements answer, and `sbx ls` cannot** — see the
    // module note. `fleet` is never empty: `load_config` repairs a blank name, which is what makes
    // `placed_boxes` unconditional here rather than one arm of a fork.
    let fleet = fleet_sandbox();

    // Whichever register applies. In the fleet the placement records ARE it — a box exists because
    // skein placed it — and a registry entry for a destroyed box must not resurrect one, which is
    // why the registry is not consulted for existence here at all.
    let mut names: BTreeSet<String> = BTreeSet::new();
    // **A box skein cannot read the placement of is a row that says so, not a missing row**
    // (SKEIN-360). A record that will not parse still names its box. A `places` that cannot be
    // listed names none, so the checkouts on disk stand in for it, each saying why; if those
    // cannot be listed either there is nothing left to name a row after.
    let mut unreadable: std::collections::BTreeMap<String, String> = Default::default();
    match placed_boxes(&fleet) {
        Ok(placed) => {
            names.extend(placed.boxes.into_iter().map(|(name, _)| name.to_string()));
            for u in placed.unreadable {
                unreadable.insert(
                    u.name.to_string(),
                    format!(
                        "skein cannot read this box's placement record ({}), so it cannot reach \
                         the box until that file reads",
                        u.why
                    ),
                );
            }
        }
        Err(why) => {
            for name in crate::fleet::checkouts_on_disk().unwrap_or_default() {
                unreadable.insert(
                    name,
                    format!(
                        "skein cannot list its placement records ({why}), so it cannot tell \
                         where this box runs; it is shown because its checkout is on disk"
                    ),
                );
            }
        }
    }
    names.extend(unreadable.keys().cloned());
    // And every box with a start record: one being started has no placement until late in its
    // start, and one whose create failed never gets one, so without these the board said nothing
    // about either — a box that was asked for and is not there (SKEIN-1580).
    names.extend(crate::fleet::boxes_with_start_records());
    // Last: the sandbox that hosts the boxes is not one of them, and it would otherwise appear as a
    // box that is permanently stale with no repo and no branch.
    names.remove(&fleet);
    if let Some(only) = only {
        names.retain(|name| only.contains(name));
    }
    // One measurement for the whole board, not one per row: it is a single `du` in the sandbox, and
    // asking per box would be one round trip each for a number they all read from the same walk.
    let usage = crate::fleet::fleet_disk_shown().unwrap_or_default();
    // The heavy-work queue, read once for the board as the disk is: each row says the jobs that run
    // with no turn watching them (SKEIN-1523), or that skein cannot read it.
    let queue = crate::jobs::read_queue(&crate::jobs::queue_path());
    let queue_unread = queue.is_err();
    let running_jobs = crate::jobs::running_by_box(&queue.unwrap_or_default());

    let (said, mut views): (HashMap<String, Reports>, Vec<BoxView>) = names
        .into_iter()
        .map(|name| {
            // Everything the box says of itself, read once: what the row says of it is worked out
            // from this, so no two parts of the row are from different moments (SKEIN-2109).
            let said = Reports::read(&name);
            // The box's checkout as its placement record names it, which skein writes. Not its
            // registry entry's `dir`, which the box writes (SKEIN-1954, `sbx::lookup_dir`). The
            // `sbx ls` row used to stand in behind it and no longer can: a placed box has no
            // sandbox of its own for sbx to have a workspace for.
            let dir = crate::place::shared_record(&name)
                .map(|p| p.tree)
                .unwrap_or_default();
            // The repo this box belongs to (if any), used for grouping + branch fallback. While the
            // repo list cannot be read, the one the box's own record names, so that the box stays
            // under its repo.
            let repo = match repo_for_box(&name) {
                Ok(repo) => repo.map(|repo| repo.id),
                Err(_) => crate::fleet::made_in_repo(&name),
            };
            // Runtime resolution mirrors branch resolution: the launch spec records the per-box
            // pick, and the fleet's default is the rest. sbx used to lead this list with the agent
            // that created the box's own sandbox — a box does not have one.
            let agent = launch_spec_agent(&name)
                .filter(|a| valid_runtime(a))
                .unwrap_or_else(crate::runtime::fleet_default_runtime);
            // Branch resolution, most-authoritative first. Lifecycle probes refresh the per-store
            // registry after an in-box checkout. The launch spec is only the creation fallback; the
            // host clone is a different worktree (often on main) and must never override box state.
            let branch = Some(said.entry.branch.clone())
                .filter(|b| !b.is_empty() && b != "?")
                .or_else(|| repo.as_ref().and_then(|_| launch_spec_branch(&name)))
                // Nothing is read out of the name: a box is not named after a branch (rebuild
                // 0.3), and one made on the base branch has none until its probe records one. Host
                // git only for a box of no registered repo, as `repos::branch_of` does: the slug
                // step that used to answer first for every repo box kept this from ever reaching a
                // checkout that is not the box's own, and its going must not open that door.
                .or_else(|| repo.is_none().then(|| git_branch_for(&dir)).flatten())
                .unwrap_or_default();
            // Turn-state: what skein's plugin wrote about the box, its engine where it has a word
            // and its hook edge where it has none, or the launch shell's word that the agent is
            // gone. The box's screen is not read (SKEIN-1523).
            let TurnState {
                status,
                blocked_kind,
                from: status_from,
                since,
            } = turn_state(&said, &agent);
            let (engine, launch) = (&said.engine, said.launch.as_ref());
            // Liveness through `box_liveness`, the one reading the board and the per-box session
            // view share: a placed box's tmux server in the shared sandbox.
            // A box whose record does not read has no anchor, and the sweep asked its socket.
            let live = match unreadable.contains_key(&name) {
                true => crate::fleet::fleet_liveness()
                    .get(&name)
                    .map_or(Liveness::Unknown, |up| match up {
                        true => Liveness::Running,
                        false => Liveness::Stopped,
                    }),
                false => box_liveness(&name),
            };
            // The row's status is the box status noun's (`state::box_status`): what is observed
            // about the box, gathered here, and one derivation. A start's records are read as
            // `fleet::start` keeps them; a failure after the box came up (SKEIN-1922) is said
            // beside the status its signals give, and `skein doctor`'s `starts` line reads the
            // same row (`health::unfinished_of`).
            let starting = crate::fleet::start_in_progress(&name);
            let unmade = crate::fleet::first_start_stopped(&name);
            let shown = box_status::derive(&box_status::Observed {
                turn: status.unwrap_or_default(),
                live,
                last_seen_secs: said.entry.age_secs(said.at),
                starting,
                start_failure: if starting {
                    None
                } else {
                    crate::fleet::start_failure_now(&name)
                },
                first_start_stopped: unmade,
                failed_after_up: crate::fleet::last_failed_step(&name)
                    .is_some_and(crate::fleet::StartStep::box_is_up),
            });
            let (state, tier) = (shown.state, shown.tier);
            // Only of a row that waits on its person: a working box's edge is written again at every
            // tool call, and a time that moves would send the row again at each.
            let waiting_since = match (state.as_str(), tier) {
                ("failed", _) => crate::fleet::start_failed_at(&name),
                (_, 0 | 1) => since,
                _ => None,
            }
            .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
            .unwrap_or_default();
            // From the engine alone, which writes the time it entered the state and leaves it.
            let working_since = match (state.as_str(), &status_from) {
                ("working" | "compacting", StatusFrom::Engine) => since,
                _ => None,
            }
            .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
            .unwrap_or_default();
            let (failure, start) = match shown.start {
                box_status::Start::None => (None, None),
                box_status::Start::Running => (None, crate::fleet::start_step_now(&name)),
                box_status::Start::Failed(why) => (why, crate::fleet::failed_start_step(&name)),
            };
            // The narrative signal (box-session.sh): a cheap per-box file read, no model call.
            // Headline = the blocking prompt when waiting on you, else the gist of the last
            // message; pause classifies *why* it stopped so the inbox can rank and label it.
            let sig = said.session.says();
            let blocked = state == "needs-input";
            let last_said = match blocked || tier == 1 {
                true => sig
                    .map(|s| s.last_message.trim().chars().take(LAST_SAID_MAX).collect())
                    .unwrap_or_default(),
                false => String::new(),
            };
            let finish = match (tier, sig) {
                (1, Some(s)) => s.ts.clone(),
                _ => String::new(),
            };
            let gist = sig.map(SessionSignal::gist).unwrap_or_default();
            // The live "what's it doing now" signal (box-task.sh / journal `next`), then the first
            // line of the prompt that started the turn now running, from the box's engine
            // (`engine_task`). The terminal title it replaced (SKEIN-1583) is not read: a session
            // whose mod predates the prompt line has no task line from the engine (SKEIN-1523).
            let task = said.doing.clone().or_else(|| engine_task(engine));
            // When that agent started, for the cockpit to age: a fixed time, as `engine_seen` is.
            let agent_started = match [AGENT_STARTING, NOT_STARTED].contains(&state.as_str()) {
                true => launch
                    .and_then(|l| chrono::DateTime::from_timestamp(l.at, 0))
                    .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
                    .unwrap_or_default(),
                false => String::new(),
            };
            // Only of an agent that has not started: what it waits on, by the box's files (SKEIN-2005).
            let signed_out = state == NOT_STARTED && signed_out(&name);
            // A placement skein cannot read outranks everything the row says, which it read
            // without knowing where the box runs. Then a failed start's reason: the box's own last
            // words are older.
            let unreadable = unreadable.get(&name);
            let headline = match (unreadable, failure.as_deref()) {
                (Some(why), _) => Some(why.clone()),
                (None, Some(why)) => first_line(why),
                (None, None) => headline(
                    &said,
                    status_from,
                    &state,
                    gist,
                    task.as_deref(),
                    signed_out,
                ),
            };
            let is_outcome = state == "error" || state == "ended";
            let pause = if tier == 3 || is_outcome || failure.is_some() {
                Pause::None // still working, or a terminal outcome whose pill speaks for itself
            } else {
                classify_message(gist, blocked)
            };
            let running = live == Liveness::Running;
            let in_repo = Name::new(&name).is_some_and(|name| store_for_box(&name).is_some());
            let hook_health = hook_health(&said, running, in_repo).to_string();
            // Whether skein's mod is reporting from inside the session, said quietly on the row.
            let engine_health = mod_load(&said, &agent, running).key();
            // When the engine last beat: a fixed time rather than an age, so a row that reads
            // `not-reporting` does not change on every tick and is not re-sent on every one.
            let engine_seen = engine
                .last()
                .map(|sig| sig.seen.clone())
                .unwrap_or_default();
            // Read once and asked twice below: whether skein placed this box at all, and which
            // cover it was placed under.
            let record = shared_record(&name);
            // Which cover it was placed under, as the reasons it is not the current one. Only while
            // it is running, and that is not a shortcut: a stopped box has no namespace to be
            // uncovered in, and starting it runs the current launcher. Saying "older" of one would
            // be asking somebody to restart a box that is already going to get the current cover
            // the moment it exists. A running box whose record does not read has none to compare.
            let stale: Vec<String> = match (live == Liveness::Running, record.as_ref()) {
                (true, Some(rec)) => crate::fleet::why_cover_is_stale(&name, rec)
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
                _ => Vec::new(),
            };
            // Only of a running box, for `stale`'s reason: a stopped one has no route to report.
            let gh_broker = match live == Liveness::Running
                && crate::fleet::broker_switch_without_broker(&name)
            {
                true => "not-running".to_string(),
                false => String::new(),
            };
            // A new conversation where `--continue` failed (SKEIN-1892): this runtime's record only.
            let resume_failed = launch
                .filter(|l| l.agent == agent)
                .and_then(|l| l.resume_failed);
            let unattended = unattended_job(&state, running_jobs.get(&name));
            let jobs_unread = queue_unread && !in_a_turn(&state);
            // Only of a running box whose own session says so: what waits for a stopped one waits for
            // its start.
            let held_mail = (live == Liveness::Running && status_from == StatusFrom::Engine)
                .then(|| crate::signals::engine_held_mail(engine, said.at))
                .flatten();
            let view = BoxView {
                name: name.clone(),
                state,
                tier,
                branch,
                age: said.entry.age(said.at),
                age_secs: said.entry.age_secs(said.at),
                waiting_since,
                working_since,
                dir: shorten(&dir),
                repo: repo.clone().unwrap_or_default(),
                agent,
                diff: said.diff.clone(),
                headline,
                task,
                pause,
                blocked_kind: blocked_kind.to_string(),
                last_said,
                finish,
                hook_health,
                status_from: status_from.key().to_string(),
                engine_health: engine_health.to_string(),
                engine_seen,
                agent_started,
                failure,
                start,
                unmade,
                // Same record, same tick. `uncapped …` is the launcher's own word for it and the
                // rest of the line is the reason; empty means no launcher answered, which is not
                // the same as capped and must not read as it.
                ceiling: match live == Liveness::Running {
                    false => String::new(),
                    true => record
                        .as_ref()
                        .map(|rec| rec.ceiling.clone())
                        .unwrap_or_default(),
                },
                // The same record, read once above. A box carries the cover the launcher gave it at
                // start and nothing later changes that, so this is the only place the answer is.
                cover: match stale.is_empty() {
                    true => String::new(),
                    false => "older".to_string(),
                },
                stale,
                gh_broker,
                scoped: record
                    .as_ref()
                    .filter(|_| live == Liveness::Running)
                    .and_then(|rec| rec.scoped),
                // Same record, same tick. Empty for a stopped box, which has no session to be
                // walled, and for one whose record does not read; a running box whose launcher did
                // not say is `unrecorded` (SKEIN-1915).
                signals: match (live == Liveness::Running, record.as_ref()) {
                    (true, Some(rec)) => crate::fleet::signals_on_row(rec),
                    _ => String::new(),
                },
                disk_mb: usage.get(&name).map(|(_, mb)| *mb),
                disk_at: usage
                    .get(&name)
                    .map(|(at, _)| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
                disk_limit_mb: usage
                    .get(&name)
                    .and(Name::new(&name).and_then(|name| box_disk_limit(&name))),
                unattended_job: unattended,
                held_mail,
                jobs_unread,
                resume_failed,
                // Not while a start is under way: the row says the start's step then, and the
                // record is the stop before it. Nor of a box skein cannot tell about.
                stopped: match (live == Liveness::Stopped && !starting, said.stopped_by()) {
                    (true, Some(why)) => crate::signals::stopped_words(why).to_string(),
                    _ => String::new(),
                },
            };
            ((name, said), view)
        })
        .unzip();
    sort(&mut views);
    Board {
        began,
        began_at,
        said,
        views,
    }
}

/// "Who needs me first": by tier, then what the row waits for, then name.
fn sort(views: &mut [BoxView]) {
    views.sort_by(|a, b| {
        a.tier
            .cmp(&b.tier)
            .then(a.pause.rank().cmp(&b.pause.rank()))
            .then(a.name.cmp(&b.name))
    });
}

/// **A box's headline, from what it reported**: the first of these that applies to a row in `state`,
/// whose turn state came from `from`. `gist` is the last thing it said ([`SessionSignal::gist`]) and
/// `task` what it is on.
fn headline(
    said: &Reports,
    from: StatusFrom,
    state: &str,
    gist: &str,
    task: Option<&str>,
    signed_out: bool,
) -> Option<String> {
    let by_engine = from == StatusFrom::Engine;
    // A refused turn reads as waiting on you, so the row says why. Not once its session is over or its
    // box is stopped: there is no prompt to reword it at.
    if by_engine && state == "waiting" {
        if let Some(line) = engine_stop_line(&said.engine) {
            return Some(line.to_string());
        }
    }
    match state {
        AGENT_STARTING => return Some("Its agent is starting.".to_string()),
        NOT_STARTED => return Some(not_started_line(said, signed_out)),
        _ => {}
    }
    // An agent process its own shell says is gone: the exit status is the reason, or the CLI that
    // was never found (SKEIN-1685); the hooks' last detail is of the session before (SKEIN-1678).
    if let Some(line) = launch_line(from, said.launch.as_ref()) {
        return Some(line);
    }
    // A turn over with agents still at work reads as working (`turn_state`), and says how many: the
    // last message is the main loop's, which is not what the box is doing now.
    if by_engine && state == "working" {
        if let Some(line) = engine_agents_line(&said.engine) {
            return Some(line);
        }
    }
    // A turn its engine says ended on the usage limit: when it resets, which the hooks' "API error:
    // rate limit" does not say (SKEIN-1703).
    if by_engine {
        if let Some(line) = engine_limit_line(&said.engine, said.at) {
            return Some(line);
        }
    }
    // The probe's own reason, and what to do about it (SKEIN-752), over anything it said earlier.
    if state == "error" || state == "ended" {
        let reason = said.turn.says().and_then(|turn| turn.detail.as_deref());
        return Some(outcome_line(state, reason));
    }
    // What it said or asks; the task when that is nothing, or only the generic "waiting for your
    // input", so even a `needs-input` row says what it was working on.
    let gist = first_line(gist);
    match task {
        Some(task) if gist.as_deref().is_none_or(is_generic_wait) => Some(task.to_string()),
        _ => gist,
    }
}

/// What a row in `not-started` says: the box's agent started and nothing has come from it since,
/// so it is at a screen before its session (docs/architecture.md §11.1). The folder-trust question
/// when the boot record or the agent's environment predicts it (`signals::trust_prompt_of`), then
/// the sign-in screen when it is [`signed_out`], the same two readings the `agent_trust` and
/// `agent_login` health checks make; otherwise that it has not started. Each says the one step:
/// its terminal is the only place any of them is answered.
fn not_started_line(said: &Reports, signed_out: bool) -> String {
    let boot = said.boot.as_ref();
    let trust = boot.and_then(|boot| trust_prompt_of(boot, said.launch.as_ref()));
    match (trust, signed_out) {
        (Some(_), _) => {
            "Its agent is waiting for you to trust this folder: open its terminal and answer Yes \
             to \"Do you trust the files in this folder?\"."
        }
        (None, true) => {
            "Its agent is waiting for you to sign in: open its terminal and sign in to Claude there."
        }
        (None, false) => {
            "Its agent has not started: nothing has come from it since its session began. Open its \
             terminal to see what it is showing."
        }
    }
    .to_string()
}

/// Whether box `name`'s home holds no working login (`fleet::box_login`).
fn signed_out(name: &str) -> bool {
    let login = Name::new(name).and_then(|name| {
        let home = std::path::Path::new(&crate::fleet::box_root(&name)).join("home");
        // `Live` for the fleet: a copy that is only stale may still work, and the row says a
        // box IS waiting for sign-in, so a doubt is no reason to say it (the agent-login check says
        // the doubt, with the fleet's freshest copy).
        crate::fleet::box_login(
            &home,
            chrono::Utc::now().timestamp_millis(),
            crate::fleet::LoginState::Live,
        )
    });
    login.is_some()
}

/// What a row in `error` or `ended` says: the probe's reason, when it gave one, and then the step.
///
/// `error` is a turn that stopped on an error with the session still up, at its prompt
/// (the mod, `src/plugin/hooks/attention.ts`, counts it among the turns that are over), so telling it
/// to carry on is the move. `ended` is a session that is over: the box's terminal is what starts
/// one again, as `signals::launch_line` says of a session closed under the agent, since attaching
/// makes the agent's session when it has none (`sandbox::agent_session_shell`). The rows the
/// launch record or the usage limit decide are said by their own lines instead, which name a
/// different step or none to take.
fn outcome_line(state: &str, reason: Option<&str>) -> String {
    let step = match state {
        "error" => {
            "it is waiting at its prompt: tell it to carry on in the box's terminal".to_string()
        }
        _ => "open the box's terminal to start it again".to_string(),
    };
    let reason = reason
        .map(|r| r.trim().trim_end_matches('.'))
        .filter(|r| !r.is_empty());
    match (state, reason) {
        ("error", Some(r)) => format!("{r}. Its turn stopped there, and {step}."),
        ("error", None) => format!("Its turn stopped on an error, and {step}."),
        (_, Some(r)) => format!("{r}. Its session has ended: {step}."),
        (_, None) => format!("Its session has ended: {step}."),
    }
}

/// **What the idle test reads for a box** (`fleet::idle`), from one reading of its engine's own
/// signal ([`Reports::engine`]): its state, the exact facts of its turn, and what it holds in the
/// background, one line each, for the note a box restarted onto a rollout is left
/// (`fleet::versions::restarted_note`).
///
/// The state is the engine's word (`signals::engine_turn_state`) while the box's process is up,
/// `stale` when it is not, and `unknown` when the engine says nothing or skein cannot tell whether
/// the process is up. Never the row's `state`, which falls back to the plugin's hook edges, and
/// which for a box whose engine went quiet used to read as idle (SKEIN-1580): a rollout restart
/// decided on an inference cuts off a turn.
///
/// The facts (`fleet::idle::ExactTurn`) are there while the mod is beating and writes them; `None`
/// otherwise, and for a mod that could not count its agents, which is not knowing.
pub fn engine_now(name: &str) -> (String, Option<ExactTurn>, Vec<String>) {
    let engine = Reports::read(name).engine;
    let state = match box_liveness(name) {
        Liveness::Running => engine_turn_state(&engine).unwrap_or("unknown"),
        Liveness::Stopped => "stale",
        Liveness::Unknown => "unknown",
    };
    let turn = match &engine {
        EngineRead::Fresh(sig) => sig.turn,
        _ => None,
    };
    let exact = turn.and_then(|turn| {
        Some(ExactTurn {
            turn_complete: turn.complete,
            open_asks: turn.asks,
            running_subagents: turn.subagents?,
        })
    });
    (
        state.to_string(),
        exact,
        crate::signals::engine_watchers(&engine),
    )
}

/// [`engine_now`]'s state.
pub fn engine_state(name: &str) -> String {
    engine_now(name).0
}

/// [`engine_now`]'s facts of the turn.
pub fn engine_exact(name: &str) -> Option<ExactTurn> {
    engine_now(name).1
}

/// [`engine_now`]'s background work.
pub fn engine_watchers(name: &str) -> Vec<String> {
    engine_now(name).2
}

/// **What work box `name` has running that a restart would end**, in words for a person; empty when
/// it is idle (`fleet::restarts::work`).
pub fn work_now(name: &str) -> Vec<String> {
    let (state, exact, background) = engine_now(name);
    crate::fleet::restarts::work(
        crate::fleet::idle::unattended_held(exact.as_ref(), &state),
        || crate::fleet::idle::others_now(name),
        &background,
    )
}

/// The most of a box's last message [`BoxView::last_said`] carries, in characters.
pub const LAST_SAID_MAX: usize = 4000;

/// A registry entry enriched for display — what the CLI table and the web API both render.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]

pub struct BoxView {
    pub name: String,
    pub state: String,
    /// 0 waiting/done-attention, sorted up; higher = quieter. See [`crate::state::box_status::derive`].
    pub tier: u8,
    pub branch: String,
    pub age: String,
    /// The same age in seconds, when it is knowable.
    ///
    /// `age` is for reading and this is for comparing: a string like "2m" cannot be compared with
    /// anything, so the number travels beside the words rather than being parsed back out of them.
    #[serde(default)]
    pub age_secs: Option<i64>,
    /// Since when a box that waits on its person has (`tier` 0 and 1), RFC 3339: when its question,
    /// its permission prompt, its turn's end or its failed start came, not when it last reported,
    /// which is `age` (SKEIN-2070). Empty for any other box, and where nothing says when.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub waiting_since: String,
    /// Since when a box at work has been, RFC 3339, by its engine: a fixed time, so the row is not
    /// sent again for it. Empty for any other box, and where the engine has no word.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub working_since: String,
    pub dir: String,
    /// the registered repo this box belongs to (`<repo>-<branch>`), empty if it matches none.
    /// Lets the cockpit group rows by repo once more than one is managed.
    #[serde(default)]
    pub repo: String,
    /// The runtime this box runs (`claude`): its launch spec's pick when this build has an adapter
    /// for it, else the fleet's default — never a retired runtime's name (SKEIN-1511).
    #[serde(default = "default_agent")]
    pub agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<DiffStat>,
    /// one-line gist of the box's last reported signal (the inbox headline) — the blocking
    /// prompt when it's waiting on you, else the first line of its last message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headline: Option<String>,
    /// what the box is doing *right now* — the in-progress TodoWrite item (or journal `next`).
    /// The peripheral "what's happening in the other tabs" signal; shown subtly on every row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// why the turn ended (the fork-detector) — lets the inbox rank and label the asks.
    pub pause: Pause,
    /// which dialog is blocking, when the box's engine says one is: `permission` | `question`. Empty
    /// when nothing blocks, or when the engine is not the source — each wants a different move from
    /// you, so the row names it instead of saying "decision".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blocked_kind: String,
    /// The agent's last message, whole up to [`LAST_SAID_MAX`] characters, while the box waits on
    /// you (`needs-input`, SKEIN-2028) or its turn is over (`tier` 1, SKEIN-2085), and only then:
    /// what the Inbox shows of it, so the owner reads where it stopped. The box's own words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_said: String,
    /// Which finish this is, for a box whose turn is over: when that last message was written, as
    /// the box wrote it. A restart leaves it as it was. Empty for any other box, and for one that
    /// has said nothing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub finish: String,
    /// probe wiring health:
    /// "" = fine; "never" = the sandbox is Running but no probe has EVER reported (no heartbeat, no
    /// status file) — hooks dark for this box; "misfiled" = a signal IS there under this box's name
    /// and says it is a different box's, so it was refused; "stale" = the session predates the
    /// installed probe contract. See [`crate::signals::hook_health`] for what each one asks of a
    /// person; the cockpit badges them.
    ///
    /// `misfiled` is a separate value rather than folded into `never` because the two are the same
    /// row and different jobs: `never` is a box to reattach, `misfiled` is a store to clean, and
    /// until this existed the second rendered as the first.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hook_health: String,
    /// Where the displayed state came from: `engine`, `edge` or `launcher`. See
    /// [`crate::signals::StatusFrom`].
    pub status_from: String,
    /// Whether skein's mod is reporting for this box: "" | "absent" | "stale". See
    /// [`crate::signals::mod_load`]. Quiet by design: a box without the mod is a box on the
    /// inference every box had before the mod existed, not a box with a fault.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub engine_health: String,
    /// When skein's mod last beat for this box, RFC 3339, or empty with no mod signal. With
    /// `state` `not-reporting` it is how long the engine has been quiet; the client ages it, since
    /// an age computed here would change the row on every tick.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub engine_seen: String,
    /// When the box's agent started, by its launch record, with `state` `agent-starting` or
    /// `not-started` (nothing has come from it since); empty otherwise. The cockpit says how long.
    pub agent_started: String,
    /// Why the box's last start failed, with `state` `failed`: the reason `fleet::start_box` kept,
    /// which a person creating the box from the cockpit otherwise saw only in a terminal that had
    /// already closed. Also on a running box whose last start or relaunch brought it up and then
    /// failed, at provisioning or after (SKEIN-1922), whatever its `state`. `None` otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// Where a start is, with `state` `starting`, or where it stopped, with a `failure`, and then
    /// also what to do: see [`crate::fleet::StartView`]. `None` before a start's first step, for a
    /// start refused before it had one, and otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<crate::fleet::StartView>,
    /// The box was never made, because its first start was stopped: opening it has nothing to attach
    /// to, and starting it is creating it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unmade: bool,
    /// `"older"` when this box was started by a launcher that is not the one skein installs now,
    /// and empty when it was started by the current one.
    ///
    /// A box keeps the mount namespace it was born with, and everything skein does about isolation
    /// it does in `box-session.sh` at box start. So a launcher that gains a cover — `/run` going
    /// private, the fleet root going out of sight — reaches new boxes and no running one, and the
    /// running ones look exactly like the covered ones from every angle. That is what this says.
    ///
    /// The whole argument for a cover derived per box is that it cannot be forgotten; a fleet where
    /// half the boxes predate it is the state the mechanism was meant to make impossible to be in
    /// unknowingly. This is the part that makes it *known*, and no more: skein must not restart a
    /// box for it. A restart loses whatever the agent had half-finished, and the board's job is to
    /// surface what needs a person (architecture §9), not to act on their behalf.
    ///
    /// Empty means checked and current, not unchecked — a box with no placement record at all
    /// reads `"older"`, since nothing said otherwise and this is not a direction to guess in.
    #[serde(default)]
    pub cover: String,
    /// Why [`Self::cover`] reads `"older"`: the start-time decisions this box was born with that are
    /// not the ones skein would make now — `fleet::why_cover_is_stale`'s keys (each of
    /// `fleet::RESTART_REASONS`), and `["launcher"]` for a running box with no placement record. Empty exactly when
    /// `cover` is. The cockpit's Restart restarts the whole box for a non-empty one and says which
    /// reason it is (SKEIN-1326).
    #[serde(default)]
    pub stale: Vec<String>,
    /// `"not-running"` when the box's "GitHub through the broker" switch is on and skein's broker
    /// is not running, so the box went the direct way with its own token
    /// (`ghbroker::switched_on_without_broker`, SKEIN-2024); empty otherwise. Its own field and not
    /// a [`Self::stale`] key, because a restart does not clear it: the broker running does, and
    /// then the box reads `gh-broker` there until it is restarted whole behind it.
    #[serde(default)]
    pub gh_broker: String,
    /// What bounds this box's memory — `capped <limits>`, `uncapped <reason>`, or empty for a box
    /// that is not running or whose launcher never said.
    ///
    /// On the row because it was nowhere else: an uncapped box looks identical to a capped one
    /// right up until a build in it takes the sandbox with it. The launcher leaves it in
    /// `limits.state` in the box's host state directory, and a start copies it into the placement
    /// record ([`crate::fleet::ceiling_said`]), which the board reads for nothing. `box-session.sh`'s own comment is the argument: the ceiling "keeps one box's
    /// runaway build from killing every other box in the sandbox."
    ///
    /// Four ways to be uncapped and they are not one problem. *no-limit-computed* is skein's own
    /// memory plan producing nothing for this box. *limit-not-written* is a ceiling that did not
    /// read back from the box's cgroup, which another start may write. *could-not-join-cgroup* and
    /// *no-cgroup-delegation* are the sandbox's answer, and need a different fleet rather than a
    /// different setting. The reason travels so the row does not have to guess which.
    #[serde(default)]
    pub ceiling: String,
    /// Whether this running box STARTED scoped to its own repository (SKEIN-1331), when its
    /// launcher said — `None` for a box that is not running or whose launcher did not say.
    ///
    /// Every box starts scoped now (SKEIN-1643), so the one answer worth a badge is `false`: a box
    /// started at fleet scope before that, still holding the fleet-wide credential until it
    /// restarts. It badges the exception, as `legacy` does; the restart is on the row as a
    /// `"scope"` reason in [`Self::stale`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoped: Option<bool>,
    /// Whether this running box's session is behind the signal wall (SKEIN-1901): `scoped`,
    /// `unscoped <why>`, `workshop`, `unrecorded` for a running box whose launcher did not say
    /// (SKEIN-1915), or empty for a box that is not running — the placement record's
    /// [`crate::place::PlaceRecord::signals`], as [`crate::fleet::signals_on_row`] reads it.
    ///
    /// On the row because it was nowhere else. A box that started unscoped — no skein where the
    /// launcher looks for it, or a kernel without Landlock signal scoping — can signal skein and
    /// every other box, and the only word of it was on a stderr a successful start drops
    /// (SKEIN-846). `workshop` is the box unscoped by design, and is not a fault.
    #[serde(default)]
    pub signals: String,
    /// MiB this box occupies on the fleet's shared disk, and what it is allowed. Absent for a box
    /// with a sandbox of its own, whose disk is nobody else's problem.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_mb: Option<u64>,
    /// RFC3339, when the walk that measured `disk_mb` began: five minutes ago at most on a fleet
    /// whose walk is quick, an hour at most on one whose walk is slow (`util::paced`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_limit_mb: Option<u64>,
    /// The status `claude --continue` exited with, while the agent running is the new conversation
    /// `interactive_resume` started in its place (SKEIN-1892): the launch record's `started`, as
    /// [`crate::signals::AgentLaunch::resume_failed`] reads it, for this box's runtime. `None` once
    /// that session exits or its session is closed, since the record then says that instead, and
    /// after a restart that resumed. The state and the headline are not changed by it: the cockpit
    /// says it on the row's hint line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_failed: Option<i64>,
    /// Who or what stopped this box, in the owner's words (`signals::stopped_words`), when its
    /// launch record says skein stopped it and it has not run since (SKEIN-2008). Empty for a box
    /// that is running, or that skein has no word about.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub stopped: String,
    /// This box's heavy jobs, while any runs and no turn of its agent does (SKEIN-1523, "unattended
    /// jobs are visible"): one the agent started in the background and stopped watching, or one
    /// still running after its turn ended. [`unattended_job`] says when. `None` while the agent is
    /// in a turn, which is watching its own work, and for a box with no job running. The cockpit
    /// says it on the row's hint line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unattended_job: Option<crate::jobs::Running>,
    /// The messages a used-up usage limit holds from this box, and until when
    /// ([`crate::signals::engine_held_mail`], SKEIN-2191). `None` when none is held, and for a box
    /// that is not running, is in a turn, or whose plugin does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_mail: Option<crate::signals::HeldMail>,
    /// The heavy-work queue is there and skein cannot read it, so [`BoxView::unattended_job`] is
    /// `None` without meaning that no job runs. Only where that field would have spoken, with no
    /// turn of the agent on. Why, and what to do, is the jobs list's (`jobs::FleetView`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub jobs_unread: bool,
}

/// What a box's row says of its running heavy jobs ([`BoxView::unattended_job`]): `running`, its
/// entry in [`crate::jobs::running_by_box`], unless `state` is a turn going on ([`in_a_turn`]).
pub(crate) fn unattended_job(
    state: &str,
    running: Option<&crate::jobs::Running>,
) -> Option<crate::jobs::Running> {
    match in_a_turn(state) {
        true => None,
        false => running.cloned(),
    }
}

/// Whether `state` is a turn of the agent going on. `working` and `compacting` are the two states
/// the plugin writes while a turn runs; every other state is a turn that ended (waiting on the
/// person, done, an error), a session that is over, or a box that has not said.
fn in_a_turn(state: &str) -> bool {
    matches!(state, "working" | "compacting")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{load_config, save_config};
    use crate::place::{record_place, PlaceRecord};
    use crate::repos::REPOS_CACHE;
    use crate::testutil::*;
    use std::env;
    use std::fs;

    // A fleet box is not a sandbox, so `sbx ls` never mentions it. Until the placement records were
    // consulted here, a perfectly healthy fleet was simply absent from the board — and the sandbox
    // hosting it sat there instead, looking like a stale box nobody could attach to.
    #[test]
    fn the_board_shows_boxes_in_the_shared_sandbox_and_not_the_sandbox_itself() {
        let _g = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);
        // **A fleet root of this test's own.** `load_views` measures every box's disk through
        // `fleet::fleet_disk_usage`, which unpinned walks `/boxes` — the owner's live fleet,
        // measured at 383,606 files — so every run of this test recursively stats somebody's
        // running work to answer a question about two names. Nothing here is placed under the
        // root, which is what these assertions already assume: none of the boxes below is running.
        env::set_var(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let mut config = load_config();
        config.fleet_sandbox = "skein-fleet".into();
        save_config(&config).unwrap();
        record_place(
            "demo-task",
            &PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 1,
                home: "/home/agent".into(),
                tree: "/boxes/demo-task/tree".into(),
                sock: "/boxes/demo-task/session.sock".into(),
                generation: "test-boot".into(),
                ns_start: 1,
                ..Default::default()
            },
        )
        .unwrap();

        let names: Vec<String> = load_views().into_iter().map(|v| v.name).collect();
        assert!(
            names.iter().any(|n| n == "demo-task"),
            "a placed box must appear even though sbx has never heard of it: {names:?}"
        );
        assert!(
            !names.iter().any(|n| n == "skein-fleet"),
            "the sandbox that hosts the boxes is not itself a box: {names:?}"
        );

        env::remove_var("SKEIN_FLEET_ROOT");
        env::remove_var("SKEIN_HOME");
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// **A refused turn is said while its session is up, and not once that session was closed**
    /// (SKEIN-2123): the row is `ended` then, and says how to start it again.
    ///
    /// What would make it fail: the engine's last word, which outlives its session, read before what
    /// decided the row.
    #[test]
    fn a_refused_turn_is_not_said_of_a_session_that_is_over() {
        let sig = crate::signals::EngineSignal {
            state: "refused".into(),
            at: "2026-12-25T10:00:00Z".into(),
            ..Default::default()
        };
        let said = Reports {
            engine: EngineRead::Fresh(sig),
            launch: Some(crate::signals::AgentLaunch {
                agent: "claude".into(),
                event: crate::signals::LaunchEvent::Closed,
                at: 1_790_000_000,
                trust_env: None,
                resume_failed: None,
            }),
            ..Default::default()
        };
        let line = |from, state| headline(&said, from, state, "", None, false).unwrap();
        assert!(line(StatusFrom::Engine, "waiting").contains("Reword it"));
        let ended = line(StatusFrom::Launcher, "ended");
        assert!(
            ended.contains("its session was closed") && !ended.contains("Reword"),
            "{ended}"
        );
    }

    /// **The board lists what waits on you first, by what each box ended on, then by name**: a box
    /// that asked something is above one that only reported, and both are above one at work.
    ///
    /// What would make it fail: `load_views` ordering by any one of the three alone or in another
    /// order. The names run against the first two.
    #[test]
    fn the_board_is_in_the_order_of_what_waits_on_you() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home).set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let mut config = load_config();
        config.fleet_sandbox = "skein-fleet".into();
        save_config(&config).unwrap();
        for (name, state, message) in [
            ("a-working", "working", ""),
            ("b-report", "waiting", "The parser is fixed."),
            (
                "c-proceed",
                "waiting",
                "The plan is above. Shall I proceed?",
            ),
            ("e-question", "waiting", "Which of the two databases is it?"),
            ("d-question", "waiting", "Which of the two names is it?"),
        ] {
            // Not this process's placement, so that the box's own word decides its row.
            record_place(
                name,
                &PlaceRecord {
                    sandbox: "skein-fleet".into(),
                    ns_pid: 1,
                    ..Default::default()
                },
            )
            .unwrap();
            last_said(name, state);
            fs::write(
                crate::reports::report(name, crate::reports::SESSION),
                serde_json::json!({ "box": name, "kind": "stop", "lastMessage": message,
                                    "ts": chrono::Utc::now().to_rfc3339() })
                .to_string(),
            )
            .unwrap();
        }
        let views = load_views();
        let order: Vec<(&str, &str)> = views
            .iter()
            .map(|v| (v.name.as_str(), v.state.as_str()))
            .collect();
        assert_eq!(
            order,
            [
                ("d-question", "waiting"),
                ("e-question", "waiting"),
                ("c-proceed", "waiting"),
                ("b-report", "waiting"),
                ("a-working", "working"),
            ]
        );
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// **A box whose placement record will not parse is a row that says so, not a missing row**
    /// (SKEIN-360), and a `places` that cannot be listed leaves the checkouts on disk as rows that
    /// say that.
    ///
    /// `placed_boxes` used to drop a record that would not parse and flatten a listing error to no
    /// entries, so either one took boxes off the board with nothing said. A zero-length record is
    /// what a crash between `write_atomic`'s write and its rename leaves; `places` as a plain file
    /// is a listing that fails the same way for root and for anyone else.
    ///
    /// What would make it fail: not putting the unreadable names on the board (no row); not
    /// standing the checkouts in for an unlistable `places` (no row in the second half); not asking
    /// the unreadable box's socket (its row reads `working`, from a session that is gone).
    #[test]
    fn a_box_skein_cannot_read_the_placement_of_has_a_row_that_says_so() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home).set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let mut config = load_config();
        config.fleet_sandbox = "skein-fleet".into();
        save_config(&config).unwrap();
        placed("demo-fine");
        fs::write(crate::state::places::record(&home, "demo-torn"), b"").unwrap();
        // Its last session's word, and a directory with no session in it: it is not running.
        fs::create_dir_all(crate::util::fleet_root() + "/demo-torn").unwrap();
        last_said("demo-torn", "working");

        let views = load_views();
        let torn = views
            .iter()
            .find(|v| v.name == "demo-torn")
            .unwrap_or_else(|| panic!("a box with an unreadable record has no row: {views:?}"));
        let headline = torn.headline.clone().unwrap_or_default();
        assert!(
            headline.contains("cannot read this box's placement record")
                && headline.contains("demo-torn.json"),
            "the row does not say its record could not be read, or which file: {headline:?}"
        );
        assert_eq!(
            torn.state, "stale",
            "a box with no session is shown as its last session left it"
        );
        assert!(
            views.iter().any(|v| v.name == "demo-fine"),
            "the box whose record reads lost its row: {views:?}"
        );

        // And `places` that cannot be listed at all: the checkouts on disk stand in for it.
        fs::remove_dir_all(crate::state::places::dir(&home)).unwrap();
        fs::write(crate::state::places::dir(&home), b"not a directory").unwrap();
        fs::create_dir_all(crate::state::boxes::of_box(&home, "demo-fine").join("tree")).unwrap();
        let views = load_views();
        let fine = views
            .iter()
            .find(|v| v.name == "demo-fine")
            .unwrap_or_else(|| {
                panic!("a checkout on disk has no row when places fails: {views:?}")
            });
        let headline = fine.headline.clone().unwrap_or_default();
        assert!(
            headline.contains("cannot list its placement records"),
            "the row does not say the records could not be listed: {headline:?}"
        );
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// **A box being created, and a create that failed, each have a row** (SKEIN-1580).
    ///
    /// Neither has a placement: the first because the record is written late in the start, the
    /// second because it never got that far. Until the start records were read here the board said
    /// nothing about either, and the failure's reason was only in a terminal that had closed.
    ///
    /// What would make it fail: not adding the start records' names to the board (no row at all);
    /// believing a start record whose process is gone (the dead one reads `starting` for ever);
    /// dropping the reason off the row.
    #[test]
    fn a_box_being_created_and_a_create_that_failed_each_have_a_row() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home).set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let mut config = load_config();
        config.fleet_sandbox = "skein-fleet".into();
        save_config(&config).unwrap();

        let starts = crate::state::starts::dir(&home);
        fs::create_dir_all(&starts).unwrap();
        use crate::state::starts::Starting;
        // Started by this process, which is alive: a start under way.
        fs::write(
            starts.join("demo-new.starting"),
            Starting {
                step: Some("clone".into()),
                ..Starting::here()
            }
            .render(),
        )
        .unwrap();
        // Started by a process that has exited: killed before it could clean up.
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        let gone_pid = gone.id();
        gone.wait().unwrap();
        fs::write(
            starts.join("demo-dead.starting"),
            Starting {
                pid: Some(gone_pid.into()),
                step: Some("launch".into()),
                ..Starting::here()
            }
            .render(),
        )
        .unwrap();
        crate::fleet::remember_start_failure(
            "demo-broke",
            "the fleet sandbox cannot see /store, so box demo-broke would come up with no store.",
        );

        let views = load_views();
        let row = |name: &str| {
            views
                .iter()
                .find(|v| v.name == name)
                .unwrap_or_else(|| panic!("{name} has no row: {views:?}"))
        };
        assert_eq!(row("demo-new").state, "starting");
        assert_eq!(row("demo-new").failure, None);
        // Where each start is, or stopped (SKEIN-1595): the page reads the step off the row.
        let new = row("demo-new")
            .start
            .clone()
            .expect("a start under way has no step on its row");
        assert_eq!((new.step.as_str(), new.what_to_do), ("clone", None));
        let dead_at = row("demo-dead")
            .start
            .clone()
            .expect("a killed start's row does not say where it stopped");
        assert_eq!(dead_at.step, "launch");
        assert!(
            dead_at.what_to_do.is_some(),
            "a failed row does not say what to do"
        );
        assert_eq!(
            row("demo-broke").start,
            None,
            "a start refused before its first step was given one"
        );
        let dead = row("demo-dead");
        assert_eq!(
            dead.state, "failed",
            "a start whose process is gone was believed, or read as anything but a failure"
        );
        assert!(
            dead.failure
                .as_deref()
                .is_some_and(|why| why.contains("stopped before it finished")),
            "{:?}",
            dead.failure
        );
        let broke = row("demo-broke");
        assert_eq!((broke.state.as_str(), broke.tier), ("failed", 0));
        assert!(
            broke
                .failure
                .as_deref()
                .is_some_and(|why| why.contains("cannot see /store")),
            "the reason the start failed is not on the row: {:?}",
            broke.failure
        );
        assert!(
            broke
                .headline
                .as_deref()
                .is_some_and(|h| h.contains("cannot see /store")),
            "a failed row's headline is why it failed: {:?}",
            broke.headline
        );

        drop(pins);
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// The gap SKEIN-88 was filed from, closed at the layer a person reads.
    ///
    /// A box gets its cover from `box-session.sh` at start and keeps the namespace it was born
    /// with. `install_launcher` refreshes that script at every start and every heal, so the copy in
    /// the sandbox always describes the NEXT box — and there is nothing on the host that says which
    /// running boxes predate it. The placement record is where that answer now lives, and this is
    /// the walk from the record to the row.
    #[test]
    fn a_box_started_under_an_older_launcher_says_so_on_its_row() {
        let _g = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);
        let mut config = load_config();
        config.fleet_sandbox = "skein-fleet".into();
        save_config(&config).unwrap();

        // The liveness sweep, answered: this only applies to a RUNNING box, since a stopped one has
        // no namespace to be uncovered in and will get the current cover the moment it has one.
        //
        // It was answered by a fake `sbx` on `$PATH`, standing in for the sweep's `sbx exec` hop.
        // There is no hop (SKEIN-576), so the fake was bypassed and the sweep read the real
        // `/boxes` — this machine's live fleet, which has no `demo-task` in it (SKEIN-530). A
        // fleet root of its own and a real listening socket say "running" the way the sweep
        // actually asks: by being something that accepts on the box's socket.
        let root = crate::testutil::fleet_root_beside(&home);
        env::set_var("SKEIN_FLEET_ROOT", &root);
        fs::create_dir_all(root.join("demo-task")).unwrap();
        let sock = root.join("demo-task/session.sock");
        let _listening = std::os::unix::net::UnixListener::bind(&sock).expect("a listener");

        let place = |launcher: &str| PlaceRecord {
            sandbox: "skein-fleet".into(),
            ns_pid: 1,
            home: "/boxes/demo-task/home".into(),
            tree: "/boxes/demo-task/tree".into(),
            sock: sock.to_string_lossy().into_owned(),
            generation: "test-boot".into(),
            ns_start: 1,
            launcher: launcher.to_string(),
            ..Default::default()
        };
        let cover_of = || -> String {
            crate::fleet::forget_fleet_liveness();
            load_views()
                .into_iter()
                .find(|v| v.name == "demo-task")
                .expect("the placed box is on the board")
                .cover
        };
        // Which reasons the row gives for it (SKEIN-1326): the cockpit says which before it
        // restarts a whole box. What would make the two checks below fail: the row's `stale` not
        // filled from `fleet::why_cover_is_stale`, or one reason standing in for the other.
        let stale_of = || -> Vec<String> {
            crate::fleet::forget_fleet_liveness();
            load_views()
                .into_iter()
                .find(|v| v.name == "demo-task")
                .expect("the placed box is on the board")
                .stale
        };

        record_place("demo-task", &place(&crate::fleet::launcher_revision())).unwrap();
        assert_eq!(
            cover_of(),
            "",
            "a box started by this very launcher was asked to restart for a cover it already has"
        );

        record_place("demo-task", &place("0000000000000000")).unwrap();
        assert_eq!(
            cover_of(),
            "older",
            "a box born under a different launcher looked exactly like a covered one — which is \
             the whole defect: from the row, from inside the box, and from the sandbox, it does"
        );
        assert_eq!(stale_of(), vec!["launcher".to_string()]);

        // The case that actually exists in the fleet today: every box placed before the record
        // carried this field at all. Silence is not agreement.
        record_place("demo-task", &place("")).unwrap();
        assert_eq!(
            cover_of(),
            "older",
            "a record too old to name a cover was read as naming the current one"
        );

        // **A switch that changes no byte of the launcher** (SKEIN-1331).
        //
        // Whether a box may run Claude Code's telemetry plugin lives in `config.json`, and flipping
        // it leaves `box-session.sh` byte for byte identical — so `launcher_revision`, which hashes
        // that file, cannot see it. A box still running what it was born with would compare equal
        // to the current cover and nobody would be asked to restart it.
        //
        // **The launcher revision is deliberately the CURRENT one in both assertions below**, and
        // that is what makes this a test of the recorded decision rather than of the comparison
        // above it. (This walked the peer switch until SKEIN-1618 retired it.)
        let born_without_telemetry = PlaceRecord {
            telemetry: Some(false),
            ..place(&crate::fleet::launcher_revision())
        };
        record_place("demo-task", &born_without_telemetry).unwrap();
        assert_eq!(
            cover_of(),
            "",
            "a box born without the telemetry plugin, under this launcher, with the switch still \
             off, was asked to restart for a cover it already has"
        );
        record_place(
            "demo-task",
            &PlaceRecord {
                telemetry: Some(true),
                ..place(&crate::fleet::launcher_revision())
            },
        )
        .unwrap();
        assert_eq!(
            cover_of(),
            "older",
            "a box born with a decision skein would not make now said nothing on its row, because \
             `launcher_revision` hashes a script the switch does not touch"
        );
        assert_eq!(
            stale_of(),
            vec!["telemetry".to_string()],
            "a box whose only stale decision is the telemetry switch was given another reason"
        );

        // And a launcher too old to say what it decided is left alone rather than being read as
        // either position: `None` is the third answer, not a quiet `false`.
        record_place(
            "demo-task",
            &PlaceRecord {
                telemetry: None,
                ..place(&crate::fleet::launcher_revision())
            },
        )
        .unwrap();
        assert_eq!(
            cover_of(),
            "",
            "a record from a launcher too old to report its decisions was read as disagreeing \
             with them, which asks for a restart that would tell nobody anything new"
        );

        env::remove_var("SKEIN_FLEET_ROOT");
        env::remove_var("SKEIN_HOME");
    }

    /// **A running box whose record does not say which side of the signal wall it is on is not
    /// counted as behind it** (SKEIN-1915), from the placement record through the row to the
    /// doctor's `signals` line.
    ///
    /// Seen on the live fleet: boxes started on a launcher from before `SKEIN_SIGNALS` had no
    /// signals in their records, the row carried that as empty, and the doctor said every running
    /// box was behind the wall. Three running boxes here: one whose launcher said `scoped`, one
    /// whose launcher said nothing, and the workshop box, whose launcher also said nothing of the
    /// wall but whose record says `workshop` as its exposure. What would make it fail: a record with no signals
    /// read as empty again (the line is satisfied), the workshop box's exposure not read (it is
    /// listed as unknown), or the wording changed without this test.
    #[test]
    fn a_running_box_with_no_signals_fact_is_not_counted_as_behind_the_wall() {
        let _g = env_lock();
        let home = tempdir();
        let root = crate::testutil::fleet_root_beside(&home);
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &root);
        let mut config = load_config();
        config.fleet_sandbox = "skein-fleet".into();
        save_config(&config).unwrap();
        // Running is a socket that accepts, as the liveness sweep asks; see the test above.
        let mut listening = Vec::new();
        for (name, signals, exposure) in [
            ("calm", Some("scoped"), Some("covered")),
            ("old", None, Some("covered")),
            ("shop", None, Some("workshop")),
        ] {
            fs::create_dir_all(root.join(name)).unwrap();
            let sock = root.join(name).join("session.sock");
            listening.push(std::os::unix::net::UnixListener::bind(&sock).expect("a listener"));
            let rec = PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 1,
                home: format!("/boxes/{name}/home"),
                tree: format!("/boxes/{name}/tree"),
                sock: sock.to_string_lossy().into_owned(),
                generation: "test-boot".into(),
                ns_start: 1,
                launcher: crate::fleet::launcher_revision(),
                signals: signals.map(str::to_string),
                exposure: exposure.map(str::to_string),
                ..Default::default()
            };
            record_place(name, &rec).unwrap();
        }
        crate::fleet::forget_fleet_liveness();
        let views = load_views();
        let row = |name: &str| {
            views
                .iter()
                .find(|v| v.name == name)
                .unwrap_or_else(|| panic!("{name} is not on the board"))
                .signals
                .clone()
        };
        assert_eq!(
            (row("calm"), row("old"), row("shop")),
            (
                "scoped".to_string(),
                "unrecorded".to_string(),
                "workshop".to_string()
            )
        );
        let line = crate::health::signals_health(&crate::health::signals_of(&views));
        assert_eq!(line.level, crate::health::Level::Unknown, "{}", line.detail);
        assert_eq!(
            line.detail,
            "old is not known to be behind the signal wall: it started before skein recorded which \
             side of the wall a box is on, and its next start puts it behind it. The developer box \
             shop is outside it by design"
        );
        assert!(
            line.fix
                .starts_with("stop old with Stop, in Settings on its page"),
            "{}",
            line.fix
        );

        drop(listening);
    }

    /// SKEIN-752: a row in `error` or `ended` says what to do after its reason. Fails if either
    /// state's step goes (the reason alone, which is what the row said before), if the reason is
    /// dropped, or if a reason that ends in a full stop gets a second one.
    #[test]
    fn an_error_or_an_ended_row_says_its_reason_and_then_what_to_do() {
        assert_eq!(
            outcome_line("error", Some("API error: overloaded")),
            "API error: overloaded. Its turn stopped there, and it is waiting at its prompt: tell \
             it to carry on in the box's terminal."
        );
        assert_eq!(
            outcome_line("error", None),
            "Its turn stopped on an error, and it is waiting at its prompt: tell it to carry on \
             in the box's terminal."
        );
        assert_eq!(
            outcome_line("ended", Some("session ended: exit.")),
            "session ended: exit. Its session has ended: open the box's terminal to start it again."
        );
        assert_eq!(
            outcome_line("ended", Some("  ")),
            "Its session has ended: open the box's terminal to start it again."
        );
    }

    /// **A box relaunched after a failed start does not read failed once it is stopped**
    /// (SKEIN-1916). Seen on the live fleet: a start failed in the morning, the relaunch an attach
    /// makes brought the box up later, the board ignored the old reason while the box ran, and when
    /// the owner stopped it on purpose its row read **failed** with the morning's reason.
    ///
    /// Three halves, each its own way to break it:
    /// - the relaunch forgets the failure (fails if `ensure_box_session_telling` stops calling
    ///   `forget_start_failure`: the reason file is still there);
    /// - a reason older than the last placement is not believed even when nothing forgot it (fails
    ///   if `answered_since` always says no: the row reads `failed`);
    /// - a start that fails after that placement still reads failed (fails if the guard ignores
    ///   every record: the row reads `stopped`, hiding a real failure).
    #[test]
    fn a_box_relaunched_after_a_failed_start_does_not_read_failed_once_stopped() {
        let _g = env_lock();
        let home = tempdir();
        let root = crate::testutil::fleet_root_beside(&home);
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", &root)
            .set("SKEIN_TEST_DOCKER", "/dev/null/docker")
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let mut config = load_config();
        config.fleet_sandbox = "skein-fleet".into();
        save_config(&config).unwrap();
        let name = crate::util::Name::new("demo-task").unwrap();
        // Placed long ago, by a boot that is not this one, and nothing listens on its socket: the
        // box is not running, so an attach relaunches it.
        fs::create_dir_all(root.join("demo-task")).unwrap();
        record_place(
            "demo-task",
            &PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 4242,
                home: "/boxes/demo-task/home".into(),
                tree: "/boxes/demo-task/tree".into(),
                sock: root
                    .join("demo-task/session.sock")
                    .to_string_lossy()
                    .into_owned(),
                generation: "boot-a".into(),
                ns_start: 900,
                ..Default::default()
            },
        )
        .unwrap();
        // No repository, so the relaunch provisions nothing; allowed, so it is not refused for that.
        crate::fleet::allow_uncovered(&name, true).unwrap();
        // This morning's failure, written the way the live one was.
        crate::sandbox::remember_launch_never_ran("demo-task", 127)
            .expect("a launch that exited 127 is recorded");
        let reason = crate::state::starts::failure(&home, "demo-task");
        assert!(
            reason.exists(),
            "the failure was not recorded, so nothing is tested"
        );
        // Coarse file clocks: the relaunch must be visibly later than the failure.
        std::thread::sleep(std::time::Duration::from_millis(30));

        let _crossing = crate::place::seam::install(Box::new(|argv: &[String]| {
            let all = argv.join(" ");
            let answer = if all.contains("tree=0; sess=0") {
                "echo 10" // a tree and no session: what sends the relaunch
            } else if all.contains("box-session") {
                "echo 'SKEIN_ANCHOR 5001'"
            } else if all.contains("/proc/5001/stat") {
                "echo 'SKEIN_BELONGS own 901'; echo 'boot-b 901'"
            } else {
                return crate::place::seam::nothing(
                    argv,
                    &[
                        crate::testutil::crossings::INSTALL,
                        crate::testutil::crossings::START,
                    ],
                );
            };
            Some(vec![
                "sh".into(),
                "-c".into(),
                format!("cat >/dev/null; {answer}"),
            ])
        }));
        crate::fleet::ensure_box_session(&name).expect("the relaunch works");
        assert_eq!(
            shared_record("demo-task").map(|r| r.ns_pid),
            Some(5001),
            "the relaunch did not re-record the box, so it is not what this tested"
        );
        assert!(
            !reason.exists(),
            "the relaunch brought the box up and kept the failure from before it"
        );

        // The owner stops it: its session is gone (the stamp is another boot's and nothing listens),
        // so the board reads it as not running, which is when a failure record is read at all.
        let row = || {
            load_views()
                .into_iter()
                .find(|v| v.name == "demo-task")
                .expect("the stopped box has a row")
        };
        let stopped = row();
        assert_eq!(
            (stopped.state == "failed", stopped.failure.clone()),
            (false, None),
            "a box stopped on purpose reads failed after a later relaunch ({})",
            stopped.state
        );

        // A path that forgets: the same reason, dated before the relaunch's placement. Still not
        // believed, because a later success answered it.
        crate::fleet::remember_start_failure("demo-task", "env exited non-zero");
        let before = crate::place::place_recorded_at("demo-task").unwrap()
            - std::time::Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(&reason)
            .unwrap()
            .set_modified(before)
            .unwrap();
        let forgot = row();
        assert_eq!(
            (forgot.state.as_str() == "failed", forgot.failure.clone()),
            (false, None),
            "a failure from before the box's last relaunch was believed"
        );

        // And a start that failed after it is a real failure, and the row says so.
        crate::fleet::remember_start_failure("demo-task", "env exited non-zero");
        let after = crate::place::place_recorded_at("demo-task").unwrap()
            + std::time::Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(&reason)
            .unwrap()
            .set_modified(after)
            .unwrap();
        let failed = row();
        assert_eq!(
            (failed.state.as_str(), failed.failure.as_deref()),
            ("failed", Some("env exited non-zero")),
            "a start that failed after the last success is hidden"
        );

        drop(pins);
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// A box `demo-task` of repository `demo`, placed in a fleet whose anchor is from another boot
    /// and with nothing on its socket, so the sweep reads it as down and an attach relaunches it.
    /// `kit` is the kit its record says last provisioned it. For the SKEIN-1922 and SKEIN-1923
    /// relaunch tests; the caller holds `env_lock`.
    fn relaunch_fixture(kit: Option<&str>) -> (TempDir, EnvPins) {
        let home = tempdir();
        let root = crate::testutil::fleet_root_beside(&home);
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", &root)
            .set("SKEIN_TEST_DOCKER", "/dev/null/docker")
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let mut config = load_config();
        config.fleet_sandbox = "skein-fleet".into();
        save_config(&config).unwrap();
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "demo".into(),
            store: home.join("store/.claude").to_string_lossy().into(),
            ..Default::default()
        }])
        .unwrap();
        let name = crate::util::Name::new("demo-task").unwrap();
        assert!(
            crate::repos::repo_for_box("demo-task").unwrap().is_some(),
            "the box has no repository, so the relaunch would not provision it"
        );
        fs::create_dir_all(root.join("demo-task")).unwrap();
        place_down(&root, kit);
        crate::fleet::allow_uncovered(&name, true).unwrap();
        (home, pins)
    }

    /// `demo-task`'s placement as a box that is down: an anchor from another boot. Then a pause, as
    /// file clocks are coarse and the relaunch must be visibly later than this.
    fn place_down(root: &std::path::Path, kit: Option<&str>) {
        record_place(
            "demo-task",
            &PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 4242,
                home: "/boxes/demo-task/home".into(),
                tree: "/boxes/demo-task/tree".into(),
                sock: root
                    .join("demo-task/session.sock")
                    .to_string_lossy()
                    .into_owned(),
                generation: "boot-a".into(),
                ns_start: 900,
                kit: kit.map(str::to_string),
                ..Default::default()
            },
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
    }

    /// The crossing a relaunch of `demo-task` goes through, with `provision` as the provisioning
    /// script's answer. The new anchor is this process, on this boot, so the sweep finds it alive.
    fn relaunch_crossing(provision: &'static str) -> (u32, crate::place::seam::Installed) {
        let pid = std::process::id();
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .unwrap()
            .trim()
            .to_string();
        let started =
            crate::place::parse_proc_starttime(&fs::read_to_string("/proc/self/stat").unwrap())
                .unwrap();
        let crossing = crate::place::seam::install(Box::new(move |argv: &[String]| {
            let all = argv.join(" ");
            let answer = if all.contains("SKEIN_PROVISION=1") {
                provision.to_string()
            } else if all.contains("tree=0; sess=0") {
                "echo 10".to_string() // a tree and no session: what sends the relaunch
            } else if all.contains("box-session") {
                // Nothing runs here, so this launch is never refused. The launcher drops the last
                // session's turn once it has found that, and before the new one (`boxstart::run`).
                crate::fleet::forget_turn_state("demo-task");
                format!("echo 'SKEIN_ANCHOR {pid}'")
            } else if all.contains(&format!("/proc/{pid}/stat")) {
                format!("echo 'SKEIN_BELONGS own {started}'; echo '{boot} {started}'")
            } else {
                return crate::place::seam::nothing(
                    argv,
                    &[
                        crate::testutil::crossings::INSTALL,
                        crate::testutil::crossings::START,
                        crate::testutil::crossings::STOP,
                    ],
                );
            };
            Some(vec![
                "sh".into(),
                "-c".into(),
                format!("cat >/dev/null; {answer}"),
            ])
        }));
        (pid, crossing)
    }

    /// Box `name`'s hook edge as its session last wrote it, just now.
    fn last_said(name: &str, status: &str) {
        fs::create_dir_all(crate::reports::box_reports_dir(name)).unwrap();
        fs::write(
            crate::reports::report(name, crate::reports::TURN),
            serde_json::json!({ "box": name, "status": status, "ts": chrono::Utc::now().to_rfc3339() })
                .to_string(),
        )
        .unwrap();
    }

    fn row_of(name: &str) -> BoxView {
        load_views()
            .into_iter()
            .find(|v| v.name == name)
            .unwrap_or_else(|| panic!("{name} has no row"))
    }

    /// **A relaunched box is not shown as its last session left it** (SKEIN-1516). The fleet
    /// restarted under an agent at a permission prompt, or skein stopped the box; opening its Shell
    /// tab brings the box up with no agent in it.
    ///
    /// What would make it fail: the relaunch keeping what the last session said (the running row
    /// reads `needs-input`, then `ended` with "Stopped" on it).
    #[test]
    fn a_relaunched_box_is_not_shown_as_its_last_session_left_it() {
        let _g = env_lock();
        let (home, pins) = relaunch_fixture(None);
        let name = crate::util::Name::new("demo-task").unwrap();
        let (_, _crossing) = relaunch_crossing("exit 0");

        last_said("demo-task", "blocked");
        assert_eq!(
            row_of("demo-task").state,
            "stale",
            "the fixture is not down"
        );
        crate::fleet::ensure_box_session(&name).expect("the relaunch works");
        assert_eq!(row_of("demo-task").state, "live");

        place_down(&crate::testutil::fleet_root_beside(&home), None);
        crate::fleet::say_stopped(&name, crate::reports::StopReason::Cockpit);
        assert_ne!(row_of("demo-task").stopped, "", "the stop was not recorded");
        crate::fleet::ensure_box_session(&name).expect("the relaunch works");
        let up = row_of("demo-task");
        assert_eq!((up.state.as_str(), up.headline), ("live", None));

        drop(pins);
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// **A box stopped on purpose reads stopped, not failed, though its last start did not finish**
    /// (SKEIN-1516): that start brought it up and failed at its kit, it ran, and somebody stopped it.
    /// The same for a start whose process was killed there, which leaves its record behind.
    ///
    /// What would make it fail: the stop keeping the failure, or only the start record.
    #[test]
    fn a_box_stopped_after_an_unfinished_start_reads_stopped() {
        use crate::state::starts;
        let _g = env_lock();
        let (home, pins) = relaunch_fixture(None);
        let name = crate::util::Name::new("demo-task").unwrap();
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::STOP]);
        fs::create_dir_all(crate::reports::box_reports_dir("demo-task")).unwrap();
        let killed = starts::Starting {
            boot: Some("an-earlier-boot".into()),
            step: Some("provision".into()),
            ..starts::Starting::here()
        };
        let unfinished: [&dyn Fn(); 2] = [
            &|| crate::fleet::remember_start_failure("demo-task", "the kit was not installed"),
            &|| fs::write(starts::starting(&home, "demo-task"), killed.render()).unwrap(),
        ];
        for leave in unfinished {
            leave();
            assert_eq!(row_of("demo-task").state, "failed", "nothing to answer");
            crate::sandbox::stop_box(&name, crate::reports::StopReason::Cockpit).unwrap();
            let row = row_of("demo-task");
            assert_eq!((row.state.as_str(), row.failure), ("stale", None));
            assert_ne!(row.stopped, "", "the row does not say who stopped it");
        }

        drop(pins);
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// **A relaunch whose provisioning fails is recorded, and a running box's row says so**
    /// (SKEIN-1922). The relaunch an attach makes forgets the last failed start once the box is up
    /// and recorded (SKEIN-1916); its provisioning comes after, and a failure there went only to the
    /// terminal that set it off. The box ran with no kit, and nothing on its row said why.
    ///
    /// The provisioning is made to fail through the crossing seam, and the anchor the launcher
    /// reports is this test's own process, so the sweep reads the box as running.
    ///
    /// What would make it fail: `ensure_box_session_telling` not keeping the failure (no reason on
    /// disk), keeping it before the placement (`answered_since` hides it), or the board reading a
    /// failure only on a box that is not running (the running row carries none).
    #[test]
    fn a_relaunch_whose_provisioning_fails_is_kept_and_shown_on_the_running_row() {
        let _g = env_lock();
        let (_home, pins) = relaunch_fixture(None);
        let name = crate::util::Name::new("demo-task").unwrap();
        let (pid, _crossing) =
            relaunch_crossing("echo 'the kit could not be installed' >&2; exit 3");
        let err = crate::fleet::ensure_box_session(&name)
            .expect_err("the provisioning failed, so the relaunch cannot have worked");
        assert_eq!(
            shared_record("demo-task").map(|r| r.ns_pid),
            Some(pid),
            "the relaunch did not get as far as placing the box, so this is not the provisioning \
             failure: {err}"
        );
        assert_eq!(
            crate::fleet::last_failed_step("demo-task").map(|s| s.key),
            Some("provision"),
            "the relaunch's provisioning failure was not kept where the board reads it: {err}"
        );

        let row = load_views()
            .into_iter()
            .find(|v| v.name == "demo-task")
            .expect("the box has a row");
        assert_ne!(
            row.state, "failed",
            "a box that is running reads as a failed start"
        );
        assert!(
            row.failure
                .as_deref()
                .is_some_and(|why| why.contains("IS running")),
            "the running box's row does not say its provisioning failed ({}): {:?}",
            row.state,
            row.failure
        );
        assert_eq!(
            row.start.as_ref().map(|s| s.step.as_str()),
            Some("provision"),
            "the running box's row does not say which step failed"
        );

        drop(pins);
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// **The kit goes on a relaunched box's record only once it has run** (SKEIN-1923). The record
    /// was written with this build's kit before the provisioning, so a box whose provisioning then
    /// failed claimed the kit it did not get, and its cover never read `kit`.
    ///
    /// Two relaunches of a box last provisioned with an older kit: one whose provisioning fails,
    /// then one whose provisioning works.
    ///
    /// What would make it fail: the kit written with the placement again (the failed relaunch's
    /// record names this build's kit, and no `kit` on the cover); written after the provisioning
    /// whatever it did (the same, and the failure, older than that rewrite, reads as answered); or
    /// never written (the working relaunch still names the old kit).
    #[test]
    fn a_relaunch_records_its_kit_only_once_the_provisioning_works() {
        let _g = env_lock();
        let (home, pins) = relaunch_fixture(Some("kit-of-an-older-skein"));
        let name = crate::util::Name::new("demo-task").unwrap();
        let row = || {
            load_views()
                .into_iter()
                .find(|v| v.name == "demo-task")
                .expect("the box has a row")
        };

        let (pid, crossing) =
            relaunch_crossing("echo 'the kit could not be installed' >&2; exit 3");
        crate::fleet::ensure_box_session(&name)
            .expect_err("the provisioning failed, so the relaunch cannot have worked");
        drop(crossing);
        let record = shared_record("demo-task").expect("the box is placed");
        assert_eq!(record.ns_pid, pid, "the relaunch did not place the box");
        assert_eq!(
            record.kit.as_deref(),
            Some("kit-of-an-older-skein"),
            "a relaunch whose provisioning failed claims a kit it did not get"
        );
        assert_eq!(
            crate::fleet::last_failed_step("demo-task").map(|s| s.key),
            Some("provision"),
            "the failed provisioning reads as answered"
        );
        assert!(
            row().stale.iter().any(|k| k == "kit"),
            "the box left on an older kit does not say so on its cover: {:?}",
            row().stale
        );

        place_down(
            &crate::testutil::fleet_root_beside(&home),
            Some("kit-of-an-older-skein"),
        );
        let (_, _crossing) = relaunch_crossing("exit 0");
        crate::fleet::ensure_box_session(&name).expect("the provisioning worked");
        assert_eq!(
            shared_record("demo-task").and_then(|r| r.kit),
            Some(crate::fleet::kit_revision()),
            "a relaunch whose provisioning worked does not record the kit it ran"
        );
        assert!(
            !row().stale.iter().any(|k| k == "kit"),
            "a box this build's kit provisioned still reads as on an older one"
        );

        drop(pins);
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// **A box's row says its heavy jobs while they run with no turn of its agent on** (SKEIN-1523,
    /// "unattended jobs are visible"): the one granted first, and how many run. A turn in progress
    /// is the agent watching its own work, so the row says nothing then.
    ///
    /// **What would make this fail:** the row carrying the job whatever the state (or never), the
    /// count or the first job taken from the queue's order rather than the grants, or a waiting
    /// job, or another box's, counted as this box's.
    #[test]
    fn a_running_job_is_on_the_row_only_while_no_turn_is() {
        use crate::jobs::{running_by_box, Job, Queue};
        let job = |id: &str, box_name: &str, state: &str, granted: &str| Job {
            id: id.into(),
            box_name: box_name.into(),
            state: state.into(),
            short: format!("cargo {id}"),
            granted: granted.into(),
            ..Job::default()
        };
        let queue = Queue {
            schema: 1,
            jobs: vec![
                job("build", "api-main", "granted", "2026-12-15T10:05:00Z"),
                job("test", "api-main", "granted", "2026-12-15T10:00:00Z"),
                job("bench", "api-main", "waiting", ""),
                job("doc", "web-main", "granted", "2026-12-15T09:00:00Z"),
            ],
        };
        let running = running_by_box(&queue);
        let api = running.get("api-main");
        let said = unattended_job("waiting", api).expect("a turn that ended hid the box's jobs");
        assert_eq!(
            (said.short.as_str(), said.since.as_str(), said.count),
            ("cargo test", "2026-12-15T10:00:00Z", 2),
            "[the job granted first, when, how many run]"
        );
        for state in ["idle", "ended", "live", "needs-input"] {
            assert!(
                unattended_job(state, api).is_some(),
                "{state} hid the box's jobs"
            );
        }
        for state in ["working", "compacting"] {
            assert_eq!(
                unattended_job(state, api),
                None,
                "{state} said the box's jobs"
            );
        }
        assert_eq!(unattended_job("idle", running.get("ops-main")), None);
    }

    /// **While the heavy-work queue cannot be read, a box's row says so rather than showing no
    /// running job**, and only then: a queue file that is not there is an empty queue.
    ///
    /// What would make it fail: the board reading a damaged queue as an empty one, or a row whose
    /// agent is in a turn, which never says its jobs, saying it.
    #[test]
    fn a_row_says_when_the_heavy_work_queue_cannot_be_read() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home).set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let mut config = load_config();
        config.fleet_sandbox = "skein-fleet".into();
        save_config(&config).unwrap();
        placed("demo-fine");
        let unread = || {
            let row = load_views().into_iter().find(|v| v.name == "demo-fine");
            row.expect("the box has a row").jobs_unread
        };
        assert!(
            !unread(),
            "no queue file yet, and the row says it is unread"
        );

        let queue = crate::jobs::queue_path();
        fs::create_dir_all(queue.parent().unwrap()).unwrap();
        fs::write(&queue, b"{\"schema\":1,\"jobs\":[{\"id\":").unwrap();
        assert!(unread(), "a damaged queue reads as no job running");
        assert!(in_a_turn("working") && in_a_turn("compacting") && !in_a_turn("waiting"));

        fs::write(&queue, b"{\"schema\":1,\"jobs\":[]}").unwrap();
        assert!(
            !unread(),
            "the queue reads again and the row still says not"
        );

        drop(pins);
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

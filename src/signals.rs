//! Turn state: what a box is doing, and whether anyone is waiting on you.
//!
//! **Skein's plugin is the only writer of it** (SKEIN-1523). Its mod writes the box's engine signal
//! from inside the session, which decides every state it writes; its command hooks write the edge
//! a session with no mod is read by. The shell that ran the agent says only whether the process is
//! gone. The box's screen is not read: the grammar that guessed `working`, `waiting` or a dialog
//! from it, and the fusion that weighed that guess against the hooks, went with SKEIN-1523, and
//! docs/architecture.md §11.1 lists what the screen said that nothing says now.

use crate::digest::read_journal;
use crate::jobs::pulse::{Clocks, Pulse, PULSE};
use crate::registry::store_for_box;
use crate::util::*;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// A signal file out of the shared store, which every box of the repo can write. Read through
/// [`crate::boxfile`], because these are read on every board poll and a FIFO or a link to a device
/// at one of these paths parked or exhausted the reader (SKEIN-1257).
fn read_signal(path: &Path) -> std::io::Result<String> {
    crate::boxfile::read_text(path, crate::boxfile::SIGNAL_CAP)
}

/// **Did this box's session load hook wiring older than this build's?** — the revision this build
/// installs ([`crate::probes::probe_revision`]) against the one the box's start recorded in its own
/// boot report ([`crate::reports::BOOT`]).
///
/// Neither half is anything a sibling can write (SKEIN-1954). Both were in the repo's store, which
/// every box of the repo can write: one rewrite of `skein/probe-revision` made every row of the repo
/// read `stale`, and a box's `skein/boot/<box>.json` could be rewritten by any of its siblings. The
/// box still writes its own boot report, and can say what it likes about itself there.
pub(crate) fn probe_is_stale(name: &str) -> bool {
    let Some(name) = Name::new(name) else {
        return false;
    };
    let current = crate::probes::probe_revision();
    let booted = read_signal(&crate::reports::report(name.as_str(), crate::reports::BOOT))
        .ok()
        .and_then(|value| serde_json::from_str::<serde_json::Value>(&value).ok())
        .and_then(|value| value.get("probe_revision")?.as_str().map(str::to_string))
        .filter(|value| !value.is_empty());
    booted.is_some_and(|booted| booted != current)
}

/// **Is this signal the box's own?** — the filename says so, and this is what checks it.
///
/// Every per-box signal lives at `<store>/<kind>/<box>.json`, and the probes write the name
/// *inside* the file too, so the path is not the only thing asserting whose signal it is. A file misfiled
/// under another box's name is the worst possible shape for that: well-formed, fresh, and rendering
/// as that box's own state with nothing on the row to mark it. The probes write the box's own name
/// ("The BOX, not the VM" in each of them); this is for a store that was copied or restored, and
/// any file written some other way.
///
/// A signal that names nobody passes — it came from a probe that could not say, which is
/// `health::Level::Unknown`: not checked, not a fault. Refusing those would take the signal away
/// from every box still running an older probe, a certain loss traded against a possible one. A
/// *non-empty* name that disagrees with the file it came out of is the fault.
///
/// Deliberately not a version bump anywhere: `box` adds a key without changing what any existing
/// key means, so an older skein ignores it (serde drops unknown fields) and a newer one checks it.
pub(crate) fn signal_is_ours(v: &serde_json::Value, name: &str) -> bool {
    match v.get("box").and_then(|b| b.as_str()).map(str::trim) {
        None | Some("") => true,
        Some(claimed) => claimed == name,
    }
}

/// The narrative signal a box writes on each turn-end (box-session.sh): the last assistant
/// message (Stop) or the prompt it's blocked on (Notification). The free digest source —
/// the agent already wrote the words, so reading them costs no model tokens.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct SessionSignal {
    #[serde(default)]
    pub ts: String,
    #[serde(default)]
    pub kind: String, // "stop" | "notification"
    #[serde(default, rename = "lastMessage")]
    pub last_message: String,
    #[serde(default)]
    pub prompt: String,
    /// **Whose words these are** — the box `box-session.sh` believed it was reporting for. Empty
    /// from a probe that predates the field. See [`signal_is_ours`].
    #[serde(default, rename = "box")]
    pub box_name: String,
}

/// Read the box's `session.json` report ([`crate::reports::SESSION`]) — the last narrative signal
/// the box reported.
///
/// `None` rather than the wrong box's words when the file turns out to be another box's: this is
/// the headline the row shows, so a misfiled one reads as this box having said something it never
/// said, and there is nothing in the sentence itself that could give that away.
pub fn session_signal(name: &str) -> Option<SessionSignal> {
    let path = crate::reports::report(Name::new(name)?.as_str(), crate::reports::SESSION);
    let txt = read_signal(&path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&txt).ok()?;
    if !signal_is_ours(&v, name) {
        return None;
    }
    serde_json::from_value(v).ok()
}

/// The box's *current task* — what it's doing right now, for the fleet's peripheral view. Prefers
/// the live signal (`box-task.sh` writes the in-progress TodoWrite item to its `task.json` report)
/// and falls back to the `next …` clause of the box's most recent journal line. No model call.
pub fn current_task(name: &str) -> Option<String> {
    let checked = Name::new(name)?;
    let p = crate::reports::report(checked.as_str(), crate::reports::TASK);
    if let Ok(txt) = read_signal(&p) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
            // Another box's task is not this box's live signal, so fall through to the journal
            // rather than show it. The row would otherwise carry a plausible sentence about
            // work this box is not doing, which is indistinguishable from a correct one.
            if signal_is_ours(&v, name) {
                if let Some(t) = v.get("task").and_then(|t| t.as_str()).map(str::trim) {
                    if !t.is_empty() {
                        return first_line(t);
                    }
                }
            }
        }
    }
    journal_next(name)
}

/// **A box's turn state, as every surface shows it**: the shell that ran the agent when it says
/// the process is gone ([`launch_decides`]) or that it started and nothing has come from it since
/// ([`before_first_hook`]), then the box's own engine while it has a word
/// ([`engine_decides`]), and only without one the plugin's hook edge from
/// its `turn.json` report, as written. Every one of them is written about the agent by skein's
/// plugin or its launch shell; the box's screen is not read (SKEIN-1523).
///
/// One function, asked only by `board::load_views`, which every surface reads (the board, the
/// Inbox, `skein doctor`, a rollout's list of boxes): a second reader is how a surface comes to say
/// something the board beside it does not.
pub(crate) struct TurnState {
    /// The status key, or `None` when nothing says anything.
    pub status: Option<String>,
    /// The blocking kind when the engine names one, else empty.
    pub blocked_kind: &'static str,
    /// Where `status` came from; see [`StatusFrom`].
    pub from: StatusFrom,
    /// When the box entered `status`, as whatever decided it says: the engine's `at`, when the
    /// hook edge was written, or when the launch record was. `None` when it gives no time.
    pub since: Option<DateTime<Utc>>,
    /// What the box's own engine last said, through skein's mod ([`engine_signal`]), and whether
    /// it is still being said. [`engine_health`] needs it to say "mod not loaded".
    pub engine: EngineRead,
    /// What the shell that ran the agent last said of its process ([`agent_launch`]), whether or
    /// not it decided the status: the row's headline says the exit status when it did.
    pub launch: Option<AgentLaunch>,
}

/// See [`TurnState`]. `agent` is the box's runtime, which the launch record must name.
pub(crate) fn turn_state(name: &str, agent: &str) -> TurnState {
    let edge = status_edge(name);
    let engine = engine_signal(name);
    // The agent's process, from the shell that ran it (SKEIN-1678): gone, with nothing of a later
    // session written since, is `ended` whatever the engine last said. Before the engine, because a
    // process that was killed never said `ended`, and its engine file would read `working` and
    // then `not-reporting` about a process that is not there.
    let launch = agent_launch(name);
    if launch_decides(
        launch.as_ref(),
        agent,
        &engine,
        edge_as_written(name).as_ref(),
    ) {
        return TurnState {
            status: Some("ended".to_string()),
            blocked_kind: "",
            from: StatusFrom::Launcher,
            since: launch
                .as_ref()
                .and_then(|l| DateTime::from_timestamp(l.at, 0)),
            engine,
            launch,
        };
    }
    // An agent process that started and has said nothing since: no hook, no engine beat, no edge
    // later than its start. It is starting for [`MOD_GRACE_SECS`], and past that it is held at a
    // screen before its session: the trust and sign-in screens come before any hook
    // (docs/architecture.md §11.1), so this is the one place the row can know it; the board says which
    // of them, when the box's files predict one (`board::not_started_line`).
    if let Some(status) = before_first_hook(
        launch.as_ref(),
        agent,
        &engine,
        edge_as_written(name).as_ref(),
        hook_fired_at(name),
        Utc::now().timestamp(),
    ) {
        return TurnState {
            status: Some(status.to_string()),
            blocked_kind: "",
            from: StatusFrom::Launcher,
            since: launch
                .as_ref()
                .and_then(|l| DateTime::from_timestamp(l.at, 0)),
            engine,
            launch,
        };
    }
    // The engine's own word first: it is the one source that saw the moment rather than inferring
    // it (SKEIN-1360), and since SKEIN-1580 it decides every state it writes and its own silence.
    if let Some((status, blocked_kind)) = engine_decides(&engine) {
        // A main loop whose turn is over with its agents still at work is a box at work, not one
        // waiting on its person (SKEIN-1987): the row says how many beside it (`engine_agents`).
        let status = match status == "waiting" && engine_agents(&engine).is_some() {
            true => "working",
            false => status,
        };
        return TurnState {
            status: Some(status.to_string()),
            blocked_kind,
            from: StatusFrom::Engine,
            since: match &engine {
                EngineRead::Fresh(sig) | EngineRead::Stale(sig) => {
                    DateTime::parse_from_rfc3339(&sig.at).ok().map(Into::into)
                }
                EngineRead::Absent => None,
            },
            engine,
            launch,
        };
    }
    // No word from the engine: a session with no mod, a state from a newer mod than this build, or
    // nothing at all before a session's first hook. The plugin's command hooks are what is left,
    // read as written: nothing corrects an edge no hook clears (a dialog dismissed with `Esc`), and
    // the row's `engine_health` says the mod is absent beside it.
    //
    // **A session with no mod is a fleet that has one** (docs/architecture.md §11.1): every box loads
    // skein's plugin, and its turn-state hooks, by the launcher's argv, but only the full variant
    // names the hooks module the mod is (`register.tsx`). A fleet whose plugin switch is off
    // loads the narrow variant, which carries the hooks and no module (`runtime::box_plugin`,
    // `probes::plugin_install_under`), and an account whose `tengu_plugin_hooks_modules` is cached
    // off loads no module from either. An older CLI is not one: the depot binds only a Claude Code
    // at or above the floor that passed `tools/plugin-check.sh`, which loads the module
    // (`fleet::versions::candidate`).
    TurnState {
        since: edge
            .as_ref()
            .filter(|(_, at)| *at > 0)
            .and_then(|(_, at)| DateTime::from_timestamp(*at, 0)),
        status: edge.map(|(status, _)| status),
        blocked_kind: "",
        from: StatusFrom::Edge,
        engine,
        launch,
    }
}

/// **What became of a box's agent process, said by the shell that ran it** —
/// the box's `agent.json` report ([`crate::reports::LAUNCH`]), written by `probe/box-launch.sh` from
/// [`crate::runtime::guarded_agent_command`] before the agent's command and when it returns
/// (SKEIN-1678).
///
/// The signal's six things (docs/decisions/a-signal-says-where-it-came-from.md):
///
/// * **subject** — the box, by name, and the runtime whose command it was. A file naming another
///   box, or no box, is refused, as the engine's is.
/// * **kind** — level: the last word only. A new start replaces the last exit, and a start
///   (`fleet::start`'s `forget_turn_state`) removes the file.
/// * **source** — `file`, in the box's own reports, which only that box can write (SKEIN-1896):
///   still requested state, never authoritative (architecture §2.1). It decides only what the board
///   shows.
/// * **observed_at** — `ts`, when the shell wrote it: after the process returned, for an exit.
/// * **cost** — one file read per box per board tick, no fork.
/// * **cadence** — written twice per agent process (a start, then an exit or a closed session),
///   read ungated on the tick; once per attach whose CLI is never found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentLaunch {
    /// The runtime whose command the shell ran: `claude`.
    pub agent: String,
    /// What the shell last said of the process.
    pub event: LaunchEvent,
    /// When the shell wrote this, epoch seconds.
    pub at: i64,
    /// Whether the two variables that decide Claude Code's folder-trust dialog were set in the
    /// agent's environment, as a `started` record says them (SKEIN-1705). `None` for any other
    /// event, and for a value `box-launch.sh` would not write.
    pub trust_env: Option<TrustEnv>,
    /// The status `claude --continue` exited with, when a `started` record says the agent now
    /// running is the new conversation `interactive_resume` fell back to (SKEIN-1892). `None` for
    /// any other event, and for a start whose resume worked or that resumed nothing. A
    /// status only, 1 to 255: the words the row says of it are skein's, so a box that writes it
    /// can make its row say no more than that its conversation started new.
    pub resume_failed: Option<i64>,
}

/// [`AgentLaunch::trust_env`]: measured on Claude Code 2.1.332 (docs/architecture.md §11.1),
/// `CLAUDE_CODE_SANDBOXED` opens no folder-trust dialog even in an untrusted folder, and
/// `CLAUDE_CODE_IGNORE_PERSISTED_TRUST` opens it in a trusted one, at every start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrustEnv {
    pub sandboxed: bool,
    pub ignore_persisted_trust: bool,
}

/// What an [`AgentLaunch`] says became of the agent's process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchEvent {
    /// The guard is about to run the agent's command, and it has not returned since.
    Started,
    /// The agent's command returned, with this exit status.
    Exited(i64),
    /// It never ran: the attach shell looked for the command `cli` on PATH for `waited` seconds
    /// and did not find it (SKEIN-1685, `sandbox::agent_session_shell`).
    Missing { cli: String, waited: i64 },
    /// Its session was closed under it (`tmux kill-session`), which ends the shell that ran it
    /// before that shell can say `exited`; the watcher a `started` leaves says this instead, once
    /// the shell is gone and nothing has been recorded since (SKEIN-1693, `probe/box-launch.sh`).
    /// No status: nothing that saw the process end is left to read one.
    Closed,
    /// skein ended the whole box, and says why (SKEIN-2008): written by skein after the stop has
    /// run (`reports::write_stopped`), since the stop ends the shell and its watcher too.
    Stopped(crate::reports::StopReason),
}

impl AgentLaunch {
    /// Whether the record says the agent's process is not there: it exited, or never started.
    fn gone(&self) -> bool {
        !matches!(self.event, LaunchEvent::Started)
    }
}

/// Read [`AgentLaunch`] for `name`. `None` for no record, one this build cannot read, and one
/// that is not this box's.
pub(crate) fn agent_launch(name: &str) -> Option<AgentLaunch> {
    let path = crate::reports::report(Name::new(name)?.as_str(), crate::reports::LAUNCH);
    let v: serde_json::Value = serde_json::from_str(&read_signal(&path).ok()?).ok()?;
    // Named, and named this box: the script always writes the name box-self.sh gave it.
    if v.get("from")?.as_str()? != "launch" || v.get("box")?.as_str()? != name {
        return None;
    }
    let event = match v.get("event")?.as_str()? {
        "started" => LaunchEvent::Started,
        "exited" => LaunchEvent::Exited(v.get("code")?.as_i64()?),
        "missing" => LaunchEvent::Missing {
            cli: v.get("cli")?.as_str()?.to_string(),
            waited: v.get("waited")?.as_i64()?,
        },
        "closed" => LaunchEvent::Closed,
        "stopped" => LaunchEvent::Stopped(crate::reports::StopReason::from_key(
            v.get("by")?.as_str()?,
        )?),
        _ => return None,
    };
    // Names and 0/1 only, as box-launch.sh writes them; a value it would not write is no claim.
    let set = |env: &serde_json::Value, key: &str| match env.get(key)?.as_i64()? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    let trust_env = v
        .get("env")
        .filter(|_| event == LaunchEvent::Started)
        .and_then(|env| {
            Some(TrustEnv {
                sandboxed: set(env, "CLAUDE_CODE_SANDBOXED")?,
                ignore_persisted_trust: set(env, "CLAUDE_CODE_IGNORE_PERSISTED_TRUST")?,
            })
        });
    let resume_failed = v
        .get("resume_failed")
        .filter(|_| event == LaunchEvent::Started)
        .and_then(serde_json::Value::as_i64)
        .filter(|code| (1..=255).contains(code));
    Some(AgentLaunch {
        agent: v.get("agent")?.as_str()?.to_string(),
        event,
        trust_env,
        resume_failed,
        at: DateTime::parse_from_rfc3339(v.get("ts")?.as_str()?)
            .ok()?
            .timestamp(),
    })
}

/// Whether the launch record says this box's agent process is gone and nothing has run since.
///
/// It does when the record is this runtime's and an exit or a CLI never found, and neither the hooks nor the engine
/// wrote anything after it. Something written later is a session the record knows nothing of: a
/// person who typed the agent's command into the shell the exit left. Then the record is history,
/// and the engine or the hooks decide as before. A `started` record decides nothing: a process
/// that is running says its own state.
///
/// The edge is taken as written ([`edge_as_written`]), not as [`status_edge`] believes it: an
/// old `working` is not believed as a state, and is still something written after the exit.
fn launch_decides(
    launch: Option<&AgentLaunch>,
    agent: &str,
    engine: &EngineRead,
    edge: Option<&(String, i64)>,
) -> bool {
    let Some(launch) = launch else {
        return false;
    };
    if launch.agent != agent || !launch.gone() {
        return false;
    }
    if edge.is_some_and(|(_, at)| *at > launch.at) {
        return false;
    }
    let beaten_since = match engine {
        EngineRead::Fresh(sig) | EngineRead::Stale(sig) => {
            DateTime::parse_from_rfc3339(&sig.seen).is_ok_and(|seen| seen.timestamp() > launch.at)
        }
        EngineRead::Absent => false,
    };
    !beaten_since
}

/// What the launch record says of a Claude agent that started and from which nothing has come
/// since: no hook ran (`hook_fired`, when the hook heartbeat was last appended to), the engine has
/// not beaten, and the hook edge was not written. [`AGENT_STARTING`] for the first
/// [`MOD_GRACE_SECS`] after its start, [`NOT_STARTED`] after that; `None` for any other agent.
///
/// Every hook a Claude session runs appends to the heartbeat first (`probe/box-status.sh`,
/// `probe/box-session.sh`), and its `SessionStart` runs one, so a session that started has written
/// it. The fleet's five agents started on 2026-12-21 ran their first hook 0 to 3 s after their
/// launch record, so a minute without one is not a slow start: the agent is at a screen before its
/// session, the folder-trust question, the sign-in screen, or something else only its terminal
/// shows. Only Claude: it is the runtime whose session start runs a hook, as [`mod_load`] assumes
/// too. Times are compared in whole seconds, and a write in the second the record was written
/// counts as after it, since the record is written before the agent's command runs.
fn before_first_hook(
    launch: Option<&AgentLaunch>,
    agent: &str,
    engine: &EngineRead,
    edge: Option<&(String, i64)>,
    hook_fired: Option<i64>,
    now: i64,
) -> Option<&'static str> {
    let launch = launch?;
    if agent != "claude" || launch.agent != agent || launch.event != LaunchEvent::Started {
        return None;
    }
    let since = |at: i64| at >= launch.at;
    let beaten = match engine {
        EngineRead::Fresh(sig) | EngineRead::Stale(sig) => {
            DateTime::parse_from_rfc3339(&sig.seen).is_ok_and(|seen| since(seen.timestamp()))
        }
        EngineRead::Absent => false,
    };
    if beaten || edge.is_some_and(|(_, at)| since(*at)) || hook_fired.is_some_and(since) {
        return None;
    }
    Some(match now - launch.at < MOD_GRACE_SECS {
        true => AGENT_STARTING,
        false => NOT_STARTED,
    })
}

/// When a hook last ran in box `name`: the modification time of its hook heartbeat
/// ([`crate::reports::HOOK_LOG`]), in epoch seconds. `None` when there is none.
fn hook_fired_at(name: &str) -> Option<i64> {
    let path = crate::reports::report(Name::new(name)?.as_str(), crate::reports::HOOK_LOG);
    let modified = std::fs::symlink_metadata(path).ok()?.modified().ok()?;
    Some(DateTime::<Utc>::from(modified).timestamp())
}

/// The kit's boot record for box `name` (the `boot.json` report, written at each start by
/// `skein-startup.sh`), or `None` when there is none that reads.
pub fn boot_record(name: &str) -> Option<serde_json::Value> {
    let path = crate::reports::report(Name::new(name)?.as_str(), crate::reports::BOOT);
    serde_json::from_str(&read_signal(&path).ok()?).ok()
}

/// The turn states of a box whose agent started and has said nothing since ([`turn_state`]):
/// still starting, then held before its session.
pub use crate::registry::{AGENT_STARTING, NOT_STARTED};

/// The line a row says for an agent process the launch record says is gone: its exit status, and
/// that the session it left is a shell when it failed, or that it went with a clean exit; or, for a CLI never found, that the agent
/// is not installed in the box and what the owner can do; or, for a session closed under it, that
/// and how to start it again. `None` unless the record decided the row.
pub fn launch_line(from: StatusFrom, launch: Option<&AgentLaunch>) -> Option<String> {
    let launch = launch.filter(|_| from == StatusFrom::Launcher)?;
    let agent = &launch.agent;
    Some(match &launch.event {
        LaunchEvent::Started => return None,
        // The guard keeps a shell only after a failure, so a clean exit takes the session with it,
        // and the step is the one a session closed under the agent has (SKEIN-752).
        LaunchEvent::Exited(0) => format!(
            "{agent} exited, and its session with it. Open the box's terminal to start it again."
        ),
        LaunchEvent::Exited(code) => format!(
            "{agent} exited with status {code}. Its session is a shell now: read the error there, \
             then stop and start the box."
        ),
        LaunchEvent::Missing { cli, waited } => format!(
            "{agent} never started: skein looked for the {cli} command in this box for {waited} \
             s and did not find it. If it was being installed, stop and start the box to try \
             again; if not, install and sign in to {agent} from the box's shell, or create a box \
             for an agent this sandbox has."
        ),
        LaunchEvent::Closed => format!(
            "{agent} is not running: its session was closed while it ran. Open the box's \
             terminal to start it again."
        ),
        LaunchEvent::Stopped(why) => format!(
            "{}. Open the box's terminal to start it again.",
            stopped_words(*why)
        ),
    })
}

/// Who or what stopped a box, in the owner's words: the row's line for a box whose launch record
/// says skein ended it ([`LaunchEvent::Stopped`]), and the board's `stopped` field.
pub fn stopped_words(why: crate::reports::StopReason) -> &'static str {
    use crate::reports::StopReason;
    match why {
        StopReason::Cockpit => "Stopped from the cockpit",
        StopReason::Command => "Stopped with skein stop",
        StopReason::Restart => "Stopped for a restart, and not started again",
        StopReason::Rollout => {
            "Stopped by skein to move it onto a new version while it was idle, and not started \
             again"
        }
        StopReason::Orphan => {
            "Stopped by skein: its session could not be entered, so skein ended it to start the \
             box again"
        }
        StopReason::Archive => "Stopped because its repo was archived",
        StopReason::Move => "Stopped for a move to another fleet or machine",
    }
}

/// What the launch record says stopped `name`, when it says skein stopped it (SKEIN-2008).
pub fn stopped_by(name: &str) -> Option<crate::reports::StopReason> {
    match agent_launch(name)?.event {
        LaunchEvent::Stopped(why) => Some(why),
        _ => None,
    }
}

/// Why a box's Claude Code will ask whether to trust its tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustPrompt {
    /// `~/.claude.json` does not hold the tree as trusted (the boot record's `agent_trust`).
    Untrusted,
    /// The agent's environment sets `CLAUDE_CODE_IGNORE_PERSISTED_TRUST`, so it asks at every
    /// start whatever `~/.claude.json` says.
    IgnoresTrust,
}

/// What one box's boot record predicts Claude Code will ask about trusting its tree. `unknown`
/// and an absent field are no claim, never a fault.
///
/// `launch` is the box's launch record ([`crate::signals::agent_launch`]). A `started` one that
/// says the agent's environment and is not older than the boot record decides the trust half: a
/// sandboxed agent is not asked, and one that ignores persisted trust is, whatever the boot record
/// says. Both set was not measured; sandboxed is taken to win, since it skips the dialog itself.
pub fn trust_prompt_of(
    boot: &serde_json::Value,
    launch: Option<&AgentLaunch>,
) -> Option<TrustPrompt> {
    let field = |key: &str| boot.get(key).and_then(|v| v.as_str()).unwrap_or("");
    let booted = boot
        .get("ts")
        .and_then(|v| v.as_str())
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.timestamp());
    let env = launch
        .filter(|l| booted.is_none_or(|booted| l.at >= booted))
        .and_then(|l| l.trust_env);
    match env {
        Some(env) if env.sandboxed => None,
        Some(env) if env.ignore_persisted_trust => Some(TrustPrompt::IgnoresTrust),
        _ => (field("agent_trust") == "asks").then_some(TrustPrompt::Untrusted),
    }
}

/// The shape of skein's mod signal this build reads: the shape tag `src/plugin/hooks/attention.ts`
/// writes. A file of another shape is read as no signal, so a newer mod beside an older cockpit
/// falls back to the inference that cockpit already has.
pub(crate) const ENGINE_SHAPE: &str = "attention-1";

/// How long the mod's word is believed after its last heartbeat: three of its heartbeats (30s
/// each), so one late beat, or one torn read of a file being rewritten, does not flicker the row.
/// A session that died stops beating, and within this the board is back on its own reading.
/// Counted in time the sandbox ran ([`beating`]).
pub(crate) const ENGINE_FRESH_SECS: i64 = 90;

/// **The box's engine's own word on whether it needs you** — its `mod.json` report,
/// written from inside the agent's Claude Code session by skein's mod (`hooks/attention.ts`).
///
/// The signal's six things (docs/decisions/a-signal-says-where-it-came-from.md):
///
/// * **subject** — the box, by name; the file says which and a file naming another box, or none,
///   is refused. One writer: the box's interactive session alone, so no helper `claude -p` in the
///   box can write over the agent's state.
/// * **kind** — level. Each state is entered on an event (an ask a person answers, a question
///   opened, a turn's end and its reason, a session's end), and the file is rewritten on a
///   heartbeat while the session lives, so an observation missed costs one beat and a session that
///   died is seen to have stopped. Without the beat it would be one more edge nothing clears.
/// * **source** — `file`, in the box's own reports, which only that box can write (SKEIN-1896):
///   still requested state, never authoritative (architecture §2.1). It decides only what the board
///   shows.
/// * **observed_at** — `seen`, the last heartbeat; `at` is when the state was entered.
/// * **cost** — one file read per box per board tick, no fork ([`crate::signal::Signal::BoxEngine`]).
/// * **cadence** — the mod beats every 30s and the board believes it for [`ENGINE_FRESH_SECS`];
///   ungated, like every other per-box file on the tick.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct EngineSignal {
    #[serde(default, rename = "box")]
    pub box_name: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub shape: String,
    /// The plugin's version, as the mod read its own manifest.
    #[serde(default)]
    pub version: String,
    /// `loaded`, `working`, `permission`, `question`, `waiting`, `interrupted`, `refused`,
    /// `error` or `ended`.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub seen: String,
    /// The tool a permission is asked for, or why the session ended.
    #[serde(default)]
    pub detail: String,
    /// Why the last turn ended: `answer`, `aborted`, `refusal` or `error`.
    #[serde(default)]
    pub stop: String,
    /// The engine's session id: which session is the one beating. A permission prompt that session
    /// did not file is a dead session's, and is not offered (`permask::list`).
    #[serde(default)]
    pub session: String,
    /// The facts an unattended restart of the box is decided on (SKEIN-1654), which the state
    /// cannot carry: a background subagent runs on after the main loop's turn ends, and the state
    /// then reads `waiting`. `None` from a mod built before it wrote them.
    #[serde(default)]
    pub turn: Option<EngineTurn>,
    /// What else the engine held in the background when the main loop last stopped: shells and
    /// monitors. Words a box wrote, so [`engine_watchers`] is the only reader.
    #[serde(default)]
    pub watchers: Vec<EngineWatcher>,
    /// The first line of the prompt that started the main loop's last turn, as the mod cut it
    /// (`onTurnStart` in attention.ts); empty before a session's first turn. `None` from a mod that
    /// predates the field, whose session has no task line from the engine.
    #[serde(default)]
    pub prompt: Option<String>,
    /// The highest rate-limit mark a window last crossed, as `onMeasure` in attention.ts wrote it:
    /// `{kind, mark, percentUsed, resetsAt}`, or null. Kept as written and read only through
    /// [`engine_limit_line`], so a malformed one costs that line and not the whole signal.
    #[serde(default)]
    pub limit: Option<serde_json::Value>,
}

/// [`EngineSignal::turn`]: the main loop's turn is over, how many questions are open to the
/// person, and how many agents (and workflows) still run, `None` where the engine could not say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct EngineTurn {
    #[serde(default)]
    pub complete: bool,
    #[serde(default)]
    pub asks: u32,
    #[serde(default)]
    pub subagents: Option<u32>,
}

/// One of [`EngineSignal::watchers`]: its kind (`shell`, `monitor`) and what it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct EngineWatcher {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub what: String,
}

/// The most watchers read out of one signal, and the most characters of each.
const WATCHERS_CAP: usize = 20;
const WATCHER_CAP: usize = 200;

/// The turn facts of a box whose mod is beating and writes them, or `None`: an older mod, a stale
/// or absent signal, or a file that is not this box's. A decision that acts on a box unattended
/// reads `None` as not knowing (`fleet::idle::unattended`).
pub fn engine_turn(name: &str) -> Option<EngineTurn> {
    match engine_signal(name) {
        EngineRead::Fresh(sig) => sig.turn,
        _ => None,
    }
}

/// **What a box at work is working on, in its person's own words**: the first line of the prompt
/// that started the turn now running, from the engine. `None` unless the engine is beating and says
/// a turn is running (`working`, or `compacting` in the middle of one): once the turn is over the
/// prompt is the last turn's, and a row that showed it would describe work that has stopped.
///
/// This is what the board's task line falls back to; it replaced the terminal title read off the
/// screen (SKEIN-1583), which nothing reads now (SKEIN-1523).
pub fn engine_task(engine: &EngineRead) -> Option<String> {
    match engine {
        EngineRead::Fresh(sig) if matches!(sig.state.as_str(), "working" | "compacting") => {
            sig.prompt.as_deref().and_then(first_line)
        }
        _ => None,
    }
}

/// What box `name`'s engine held in the background when its main loop last stopped, one line
/// each (`shell: npm run dev`), from a beating mod; none otherwise.
///
/// **A box's words, made safe to repeat.** The file is in the repo's store, which every box of
/// the repo can write, and these lines are told to the box's agent after a restart. So each is
/// one line with no control character, [`WATCHER_CAP`] characters at most, at most
/// [`WATCHERS_CAP`] of them, and whoever tells them says they are the box's own report.
pub fn engine_watchers(name: &str) -> Vec<String> {
    let EngineRead::Fresh(sig) = engine_signal(name) else {
        return Vec::new();
    };
    let plain = |text: &str, cap: usize| -> String {
        let one: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        one.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(cap)
            .collect()
    };
    sig.watchers
        .iter()
        .map(|w| (plain(&w.kind, 40), plain(&w.what, WATCHER_CAP)))
        .filter(|(_, what)| !what.is_empty())
        .take(WATCHERS_CAP)
        .map(|(kind, what)| match kind.is_empty() {
            true => what,
            false => format!("{kind}: {what}"),
        })
        .collect()
}

/// The line a row says for a turn the engine says ended the way the person must read about:
/// a refusal. It shows as `waiting` (the person's move), so the reason has to be said in words, or
/// the row would read like any answered turn.
pub fn engine_stop_line(engine: &EngineRead) -> Option<&'static str> {
    match engine {
        EngineRead::Fresh(sig) if sig.state == "refused" => {
            Some("The model refused the last turn. Reword it and try again.")
        }
        _ => None,
    }
}

/// **How many agents are still at work in a box whose main loop's turn is over** (SKEIN-1987), from
/// a beating mod's `turn.subagents` (agents and workflows in flight, [`EngineTurn::subagents`]):
/// `None` when the count is zero or unknown, for a turn still running or blocked on the person, and
/// for a refusal, whose row has to tell the person to reword it ([`engine_stop_line`]). While it is
/// `Some`, [`turn_state`] reads the box as `working` rather than `waiting`.
///
/// The idle test does not read this: it reads the count itself (`fleet::idle`), beside the
/// engine's own state.
pub fn engine_agents(engine: &EngineRead) -> Option<u32> {
    let EngineRead::Fresh(sig) = engine else {
        return None;
    };
    if !matches!(sig.state.as_str(), "waiting" | "interrupted" | "loaded") {
        return None;
    }
    sig.turn.and_then(|t| t.subagents).filter(|n| *n > 0)
}

/// The line a row says while [`engine_agents`] counts agents at work: `3 agents working`.
pub fn engine_agents_line(engine: &EngineRead) -> Option<String> {
    engine_agents(engine).map(|n| match n {
        1 => "1 agent working".to_string(),
        n => format!("{n} agents working"),
    })
}

/// The line a row says for a turn the engine says ended on its usage limit (SKEIN-1703): the
/// state is `error`, and the last rate-limit window the mod saw cross a mark crossed 100% and has
/// not reset yet. Measured on Claude Code 2.1.332, a subscription's limit reaches the mod as a
/// `session.measure` at 100% and then the turn's end with `error`, in the same millisecond
/// (docs/architecture.md §11.1), so the two are read together here.
///
/// The row stays `error`: a box at its limit needs nobody to sign in, which is what the `auth`
/// kind tells a person to do, and nothing to answer. What it needs is the time, so the line says
/// it. `None` for any other state, a mark below 100, and a reset time missing, unreadable or
/// past: `limit` is the last crossing and is not cleared when the window resets, so a past
/// `resetsAt` is an error that is not the quota.
pub fn engine_limit_line(engine: &EngineRead, now: DateTime<Utc>) -> Option<String> {
    let EngineRead::Fresh(sig) = engine else {
        return None;
    };
    if sig.state != "error" {
        return None;
    }
    let limit = sig.limit.as_ref()?;
    if limit.get("mark")?.as_f64()? < 100.0 {
        return None;
    }
    let resets = DateTime::parse_from_rfc3339(limit.get("resetsAt")?.as_str()?)
        .ok()?
        .with_timezone(&Utc);
    if resets <= now {
        return None;
    }
    let what = match limit.get("kind").and_then(|k| k.as_str()).unwrap_or("") {
        "five_hour" => "5-hour usage limit".to_string(),
        "seven_day" => "weekly usage limit".to_string(),
        "spend_limit" => "spending limit".to_string(),
        "" => "usage limit".to_string(),
        other => format!("{} limit", other.replace('_', " ")),
    };
    let when = match resets - now < chrono::Duration::hours(24) {
        true => resets.format("%H:%M UTC"),
        false => resets.format("%a %-d %b, %H:%M UTC"),
    };
    Some(format!(
        "Stopped at its {what}, which resets at {when}. It needs nothing from you until then."
    ))
}

/// What [`engine_signal`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum EngineRead {
    /// The mod is beating, and this is what it says.
    Fresh(EngineSignal),
    /// The mod wrote this, and has not beaten for longer than [`ENGINE_FRESH_SECS`].
    Stale(EngineSignal),
    /// No mod signal for this box: none written, unreadable, another box's, or a shape this build
    /// does not read. For a running Claude box that is a session whose mod did not load.
    #[default]
    Absent,
}

/// Whether a mod that last beat at `seen` is still beating at `at`: no more than
/// [`ENGINE_FRESH_SECS`] of the time since is time the sandbox ran. While the computer sleeps no
/// mod can beat, so the first look after it woke would call every box `not-reporting` until its
/// next beat (SKEIN-2070). `pulse` is skein-server's look, and `kept` the file it keeps the pauses it
/// saw in, which is what a command run beside it knows of them (SKEIN-2095).
fn beating(seen: DateTime<Utc>, pulse: &Pulse, kept: &std::path::Path, at: Clocks) -> bool {
    let fresh = |silent: std::time::Duration| silent.as_secs() <= ENGINE_FRESH_SECS as u64;
    let silent = (at.wall - seen).to_std().unwrap_or_default();
    fresh(silent) || fresh(silent.saturating_sub(pulse.paused_since(kept, seen, at)))
}

/// Read [`EngineSignal`] for `name`, freshness applied. A future `seen` is accepted: clock skew
/// between the box and the host must not blind the signal.
pub(crate) fn engine_signal(name: &str) -> EngineRead {
    let Some(checked) = Name::new(name) else {
        return EngineRead::Absent;
    };
    let path = crate::reports::report(checked.as_str(), crate::reports::ENGINE);
    let Some(sig) = read_signal(&path)
        .ok()
        .and_then(|txt| serde_json::from_str::<EngineSignal>(&txt).ok())
    else {
        return EngineRead::Absent;
    };
    // Named, and named this box: the mod always writes the name box-self.sh gave it, so a file
    // that names nobody did not come from it.
    if sig.from != "mod" || sig.shape != ENGINE_SHAPE || sig.box_name != name {
        return EngineRead::Absent;
    }
    let fresh = DateTime::parse_from_rfc3339(&sig.seen).is_ok_and(|t| {
        let kept = crate::state::home::pauses(&crate::config::skein_home());
        beating(t.with_timezone(&Utc), &PULSE, &kept, Clocks::now())
    });
    match fresh {
        true => EngineRead::Fresh(sig),
        false => EngineRead::Stale(sig),
    }
}

/// **The session box `name`'s engine names, and whether it is beating** (SKEIN-1566): from
/// [`engine_signal`], `None` when there is none. What an answer is judged late on
/// (`transcript::session_ended`), which the server hands this to as `transcript::ENGINE_SESSION`.
pub fn engine_session(name: &str) -> Option<(String, bool)> {
    match engine_signal(name) {
        EngineRead::Fresh(sig) => Some((sig.session, true)),
        EngineRead::Stale(sig) => Some((sig.session, false)),
        EngineRead::Absent => None,
    }
}

/// The status the engine signal decides, with its blocking kind, or `None` to leave the decision to
/// the plugin's hook edge ([`turn_state`]) — which is only a box with no engine signal at all: a
/// runtime other than Claude, a session whose mod did not load, or a file that is not this box's
/// (SKEIN-1580).
///
/// Fresh, the engine decides every state it writes. `loaded` is an older mod's word for a session
/// that has started and run no turn, which is a person at the prompt, so it is `waiting` as the
/// current mod writes it. `compacting` is busy and keeps its own word, as the board's tiers do.
///
/// Stale, the engine has stopped beating, and what that means depends on its last word. `ended` is
/// a session that ended and stopped the heartbeat on purpose, so the session is over. Anything else
/// is a session that stopped reporting without saying so — killed, hung, or its mod unloaded — and
/// the row says exactly that, `not-reporting`, rather than the hooks' or the registry's guess:
/// with nothing written recently, the inference reads `idle` while the box might be at work.
fn engine_decides(engine: &EngineRead) -> Option<(&'static str, &'static str)> {
    let sig = match engine {
        EngineRead::Absent => return None,
        EngineRead::Fresh(sig) | EngineRead::Stale(sig) => sig,
    };
    if let EngineRead::Stale(_) = engine {
        return Some(match sig.state.as_str() {
            "ended" => ("ended", ""),
            _ => (NOT_REPORTING, ""),
        });
    }
    match sig.state.as_str() {
        "working" => Some(("working", "")),
        "compacting" => Some(("compacting", "")),
        "permission" => Some(("blocked", Blocked::Permission.key())),
        "question" => Some(("blocked", Blocked::Question.key())),
        // Each is the turn over, or none run yet, and the person's move: the answer, an interrupt
        // they made, a refusal they now have to word around, or a session at its first prompt.
        "waiting" | "interrupted" | "refused" | "loaded" => Some(("waiting", "")),
        "error" => Some(("error", "")),
        "ended" => Some(("ended", "")),
        // A state this build does not know, from a newer mod: left to the inference this build
        // has, as a shape it does not read is.
        _ => None,
    }
}

/// The state of a box whose engine signal stopped beating without the session saying it ended:
/// see [`engine_decides`]. The row carries when it last beat, [`EngineSignal::seen`]. Kept in
/// `registry` beside the tiers, which `signals` already depends on.
pub use crate::registry::NOT_REPORTING;

/// **The box's turn state by its engine alone**, with no hook edge behind it: what
/// every decision that acts on a box unattended reads (the idle test, `fleet::idle`), so that a box
/// is never restarted on an inference. `None` when the engine says nothing this build reads, which
/// such a decision must treat as not knowing.
pub fn engine_turn_state(name: &str) -> Option<String> {
    engine_decides(&engine_signal(name)).map(|(status, _)| status.to_string())
}

/// Whether skein's mod is reporting for this box, said quietly beside the row: [`mod_load`] as the
/// row's key, with the box's hook edge and the clock read here. `"absent"` is what the cockpit says
/// as "mod not loaded" (SKEIN-1381).
///
/// Not a fault in either case, and not in `skein doctor`: the board falls back to the inference it
/// had before the mod existed, and says where its state came from through [`StatusFrom`].
pub fn engine_health(
    name: &str,
    agent: &str,
    engine: &EngineRead,
    launch: Option<&AgentLaunch>,
    running: bool,
) -> &'static str {
    let edge = edge_as_written(name);
    mod_load(
        agent,
        running,
        engine,
        launch,
        edge.as_ref(),
        Utc::now().timestamp(),
    )
    .key()
}

/// How long after the agent's process started a session with no word from its mod waits before
/// it reads as [`ModLoad::NotLoaded`]: two of the mod's 30 s heartbeats. The command hooks that
/// say a session started run before the mod's own part of `session.start` (`register.tsx` calls
/// `next` first), so for a moment every session that is loading its mod looks like one that is not.
pub const MOD_GRACE_SECS: i64 = 60;

/// [`mod_load`]'s answer: whether skein's mod loaded in the box's **current** session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModLoad {
    /// Not a running Claude box: nothing to load a mod into, or a runtime that loads none.
    NotExpected,
    /// The current agent process has no session yet that the hooks reported, or its session
    /// started less than [`MOD_GRACE_SECS`] after the process did and the mod has not written yet.
    NoSession,
    /// The mod is beating for this process's session.
    Loaded,
    /// The mod wrote for this process's session and stopped beating: the row is `not-reporting`.
    Stale,
    /// The session started, the grace is over, and its mod has written nothing.
    NotLoaded,
}

impl ModLoad {
    /// The row's `engine_health`: `"absent"` for [`ModLoad::NotLoaded`], `"stale"`, else `""`.
    pub fn key(self) -> &'static str {
        match self {
            ModLoad::NotLoaded => "absent",
            ModLoad::Stale => "stale",
            ModLoad::NotExpected | ModLoad::NoSession | ModLoad::Loaded => "",
        }
    }
}

/// **Did skein's mod load in this box's current session?** Whether it does is the account's
/// `tengu_plugin_hooks_modules` flag (SKEIN-1381), and when it does not nothing says so: the
/// command hooks, the MCP server and the monitor still run.
///
/// Two records, neither of them new, and both keyed to the current agent process:
///
/// * **the process**: `launch`, the shell that ran the agent ([`agent_launch`]). Its `at` is when
///   the current process started (or the last one ended), so anything written before it belongs to
///   a previous session. A mod file a restart left behind therefore never reads as this session's
///   mod: its last `seen` is older than the start. With no launch record, nothing is set aside.
/// * **the session**: `edge`, the hook edge as written ([`edge_as_written`]). The settings'
///   `SessionStart` runs `box-status.sh started`, a command hook that runs whatever the flag says,
///   and it writes `waiting` where the edge was absent (a box start removes it) or `ended`. An edge
///   written after the process started, and not `ended`, is a session of this process the hooks saw.
///   Before one, the agent has not started a session (it is booting, or at a sign-in or trust
///   screen, all before `session.start`), so the mod not having written is not news.
///
/// The mod's own file is believed as this session's when its `seen` is after the process started:
/// fresh is [`ModLoad::Loaded`], stale [`ModLoad::Stale`]. A session with no such file is
/// [`ModLoad::NotLoaded`] once [`MOD_GRACE_SECS`] have passed since the process started (or since
/// the edge, with no launch record).
///
/// What it does not see: a process killed without its `SessionEnd` and started again leaves the
/// edge at its last turn state, which `started` does not rewrite, so the new session is
/// [`ModLoad::NoSession`] until its first prompt writes the edge. That errs quiet, never loud.
pub fn mod_load(
    agent: &str,
    running: bool,
    engine: &EngineRead,
    launch: Option<&AgentLaunch>,
    edge: Option<&(String, i64)>,
    now: i64,
) -> ModLoad {
    if !running || agent != "claude" {
        return ModLoad::NotExpected;
    }
    let since = launch.filter(|l| l.agent == agent).map(|l| l.at);
    let this_process = |at: i64| since.is_none_or(|p| at > p);
    if let EngineRead::Fresh(sig) | EngineRead::Stale(sig) = engine {
        let seen = DateTime::parse_from_rfc3339(&sig.seen).map(|t| t.timestamp());
        if seen.is_ok_and(this_process) {
            return match engine {
                EngineRead::Fresh(_) => ModLoad::Loaded,
                _ => ModLoad::Stale,
            };
        }
    }
    let Some((_, at)) =
        edge.filter(|(status, at)| status != "ended" && *at > 0 && this_process(*at))
    else {
        return ModLoad::NoSession;
    };
    if now - since.unwrap_or(*at) < MOD_GRACE_SECS {
        return ModLoad::NoSession;
    }
    ModLoad::NotLoaded
}

/// The plugin's hook edge, the box's `turn.json` report, with the time it was written at (epoch
/// seconds), and a busy claim past its age dropped. `ts` is 0 when the probe wrote none.
pub(crate) fn status_edge(name: &str) -> Option<(String, i64)> {
    let (status, at) = edge_as_written(name)?;
    // A *busy* status is a claim of current activity — trust it only while fresh. If the agent
    // process dies mid-turn (crash/OOM: no hook fires again), "working" would otherwise stick to a
    // Running sandbox forever and the user would dutifully leave it alone. Past the threshold,
    // fall back to liveness ("live": sandbox up, no agent claim) — the next real turn event
    // rewrites the file and the state snaps back. Outcome states (waiting/blocked/error/ended)
    // stay sticky: they describe how the turn ENDED, and age is expected.
    // `at` is 0 for an edge with no readable time, which is believed as it always was.
    let busy = matches!(status.as_str(), "working" | "compacting");
    if busy && at != 0 && Utc::now().timestamp() - at > 45 * 60 {
        return None;
    }
    Some((status, at))
}

/// The hook edge as the probe wrote it, with no judgement of its age: what [`status_edge`]
/// believes or not, and what [`launch_decides`] reads to tell whether anything was written after
/// an agent's exit. `ts` is 0 when the probe wrote none.
fn edge_as_written(name: &str) -> Option<(String, i64)> {
    let p = crate::reports::report(Name::new(name)?.as_str(), crate::reports::TURN);
    let v: serde_json::Value = serde_json::from_str(&read_signal(&p).ok()?).ok()?;
    // Before the status is read at all, because attribution is prior to every other question about
    // it: another box's "working" is not a stale claim about this box, it is not a claim about this
    // box, and showing it on this box's row would say a turn state this box is not in.
    if !signal_is_ours(&v, name) {
        return None;
    }
    let at = v
        .get("ts")
        .and_then(|t| t.as_str())
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.timestamp())
        .unwrap_or(0);
    let status = v
        .get("status")
        .and_then(|s| s.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    Some((status, at))
}

/// **Is a hook signal filed under this box's name actually another box's?** — the edge's
/// attribution question, asked over the three files the hooks write.
///
/// `status_edge`, `current_status_detail`, `session_signal` and `current_task` each refuse such a
/// file (`signal_is_ours`), and each refuses it *silently* — the value they return for "somebody
/// else's" is the value they return for "nothing there". This is the question those refusals were
/// answering, asked once more so the row can say which of the two happened. The `turn.json`,
/// `session.json` and `task.json` reports and no others: the engine's own file names its box
/// and is refused as absent ([`engine_signal`]), which `engine_health` says.
///
/// A file that names nobody is not a misfiling — same rule as everywhere else attribution is
/// checked, and the reason is in [`signal_is_ours`].
fn hook_signal_misfiled(name: &str) -> bool {
    use crate::reports::{report, SESSION, TASK, TURN};
    [TURN, SESSION, TASK].iter().any(|file| {
        read_signal(&report(name, file))
            .ok()
            .and_then(|txt| serde_json::from_str::<serde_json::Value>(&txt).ok())
            .is_some_and(|v| !signal_is_ours(&v, name))
    })
}

/// Whether the plugin's **command hooks** are contributing for this box, and if not, why: a missing
/// signal is otherwise invisible, since a row with no turn state looks like a quiet box.
///
/// * `""` — the hooks are reporting (or the box isn't running, where they cannot be).
/// * `"never"` — nothing has ever been written: the probes are not wired. Restart the box.
/// * `"misfiled"` — a signal under this box's name says it belongs to a different box, so it is
///   refused. Distinct from `never` in the part that decides what a person does: `never` is a box
///   to reattach, this is a store to clean, and the file on disk is somebody else's turn state.
///   Asked FIRST, because attribution is prior to every other question — a refused signal
///   tells us nothing about whether this box's probes are wired, so calling it `never` or `stale`
///   would send somebody to restart a box whose probes are fine.
/// * `"stale"` — the session predates the installed probe contract, so it may emit a payload shape
///   this host misreads.
///
/// One definition, in the same file as the predicate it applies, because the alternative is what
/// this item found: the refusal lived in `signals.rs` and the disclosure was spelled out by hand in
/// `board.rs`, so a signal could be dropped on one side and still announced as healthy on the other.
pub fn hook_health(name: &str, running: bool) -> &'static str {
    if !running {
        return "";
    }
    if Name::new(name)
        .and_then(|name| store_for_box(&name))
        .is_none()
    {
        return "never";
    }
    if hook_signal_misfiled(name) {
        return "misfiled";
    }
    // Silence alone is normal between lifecycle events; nothing ever having been written is not.
    // Both in the box's own reports, so no other box can make this one's hooks look wired
    // (SKEIN-1948): the heartbeat was in the repo's store, which every box of the repo can write.
    use crate::reports::{report, HOOK_LOG, TURN};
    if !report(name, HOOK_LOG).exists() && !report(name, TURN).exists() {
        return "never";
    }
    if probe_is_stale(name) {
        return "stale";
    }
    ""
}

/// Which kind of dialog is blocking, as the engine names it. Each wants a different move from the
/// human, which is why the board says which one rather than a single "decision".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// "Do you want to allow…" — a tool wants permission
    Permission,
    /// a question or plan approval — a judgement call
    Question,
}

impl Blocked {
    pub fn key(self) -> &'static str {
        match self {
            Blocked::Permission => "permission",
            Blocked::Question => "question",
        }
    }
}

/// Where a box's turn state came from. Every value is something written about the agent by
/// skein's plugin or the shell that ran it; none of them is the box's screen, which nothing reads
/// (SKEIN-1523).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusFrom {
    /// The plugin's command hooks alone (`box-status.sh`, the box's `turn.json` report): a session
    /// whose mod is not writing, or a state from a newer mod than this build reads. An edge no hook
    /// clears stays until the next one, which the row's `engine_health` (`absent`) says beside it.
    Edge,
    /// The box's own engine said it, through skein's mod ([`engine_signal`]): the event itself, at
    /// the moment it happened. Also the engine's silence: a signal that stopped beating is `ended`
    /// or `not-reporting` by what it last said ([`engine_decides`]).
    Engine,
    /// The shell that ran the box's agent said its process is gone ([`agent_launch`]), and nothing
    /// has been written by a session since ([`launch_decides`]); or said it started, and nothing
    /// has come from it since ([`before_first_hook`]). The engine was not asked.
    Launcher,
}

impl StatusFrom {
    pub fn key(self) -> &'static str {
        match self {
            StatusFrom::Edge => "edge",
            StatusFrom::Engine => "engine",
            StatusFrom::Launcher => "launcher",
        }
    }
}

/// The human-readable `detail` the probe attaches to a state that carries one — the StopFailure
/// `error` ("API error: rate limit") or the SessionEnd `reason` ("session ended: logout").
/// Empty/absent for the common states. Surfaced as the box's headline so the row says *why*.
pub fn current_status_detail(name: &str) -> Option<String> {
    let p = crate::reports::report(Name::new(name)?.as_str(), crate::reports::TURN);
    let v: serde_json::Value = serde_json::from_str(&read_signal(&p).ok()?).ok()?;
    // The same file `status_edge` reads, so it must refuse it for the same reason and at the same
    // moment. A detail that survives a status that was rejected is how a row comes to say "API
    // error: rate limit" about a box that never hit one.
    if !signal_is_ours(&v, name) {
        return None;
    }
    v.get("detail")
        .and_then(|s| s.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The `next …` clause of the box's most recent journal line (the ritual is `did … / next … /
/// blocked-on …`) — a free, end-of-turn "what's next" when there's no live task signal.
pub(crate) fn journal_next(name: &str) -> Option<String> {
    let j = read_journal(name)?;
    for line in j.lines().rev() {
        // case-insensitive find of "next"; ASCII fold keeps byte offsets valid in the original line.
        let lower = line.to_ascii_lowercase();
        let Some(i) = lower.find("next") else {
            continue;
        };
        let rest = line[i + 4..].trim_start_matches([':', ' ', '-', '\t', '…']);
        // a clause runs to the next "/" separator, or to an inline "blocked" if not slash-delimited.
        let clause = rest.split('/').next().unwrap_or(rest);
        let clause = match clause.to_ascii_lowercase().find("blocked") {
            Some(b) => &clause[..b],
            None => clause,
        };
        if let Some(h) = first_line(clause.trim()) {
            return Some(h);
        }
    }
    None
}

/// The Notification signal carries only Claude Code's generic "waiting for your input" text — it says
/// a box needs you but not what it was doing. Detect it so the headline can fall back to the task.
pub(crate) fn is_generic_wait(h: &str) -> bool {
    h.to_ascii_lowercase().contains("waiting for your input")
}

/// Why a turn ended — the heuristic fork-detector (step 5). A deterministic classification of
/// the agent's last message into what the human owes it, so the inbox can rank and label
/// them. Read-only: this never decides for you, it only routes attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pause {
    /// blocked on a permission/decision (the Notification signal) — most urgent
    NeedsInput,
    /// ended on a trivial "shall I proceed?" — the least urgent kind of ask
    Proceed,
    /// ended on a real question that needs a judgement call — a genuine fork
    Fork,
    /// ended on a statement (work reported, nothing asked) — review at your leisure
    Statement,
    /// nothing to act on (still working, or no signal yet)
    #[default]
    None,
}

impl Pause {
    /// Inbox tie-breaker within a status tier: a genuine decision outranks a rote "proceed?",
    /// which outranks a bare statement. Lower = wants your attention sooner.
    pub fn rank(self) -> u8 {
        match self {
            Pause::NeedsInput => 0,
            Pause::Fork => 1,
            Pause::Proceed => 2,
            Pause::Statement => 3,
            Pause::None => 4,
        }
    }
}

/// Classify the last assistant message. `blocked` is true when the box's status is the
/// permission-prompt signal (Notification), which dominates regardless of the text.
pub fn classify_message(msg: &str, blocked: bool) -> Pause {
    if blocked {
        return Pause::NeedsInput;
    }
    let trimmed = msg.trim();
    if trimmed.is_empty() {
        return Pause::None;
    }
    // Only the tail matters — a turn that *ends* on a question is asking; a "?" buried in the
    // middle of a long report is not. Look at the last non-empty line.
    let last_line = trimmed
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(trimmed)
        .trim();
    let ends_question = last_line.ends_with('?');
    let hay = last_line.to_lowercase();
    // Trivial "may I continue" endings — the least urgent ask there is.
    const PROCEED: &[&str] = &[
        "shall i proceed",
        "should i proceed",
        "want me to proceed",
        "shall i continue",
        "should i continue",
        "want me to continue",
        "want me to go ahead",
        "shall i go ahead",
        "should i go ahead",
        "ok to proceed",
        "okay to proceed",
        "proceed?",
        "continue?",
        "go ahead?",
        "want me to start",
        "shall i start",
        "should i start",
        "ready to proceed",
        "let me know if you want me to",
    ];
    if PROCEED.iter().any(|p| hay.contains(p)) {
        return Pause::Proceed;
    }
    if ends_question {
        return Pause::Fork;
    }
    Pause::Statement
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A box is not `not-reporting` because the computer slept** (SKEIN-2070): after ten minutes
    /// in which nothing ran, a mod that had just beaten still counts as beating, until it has had
    /// its ninety seconds of running time and has said nothing.
    ///
    /// What would make it fail: the silence counted on the wall clock alone, which is every box
    /// stale at once on waking; or a pause that excuses a mod for good, or one already silent.
    #[test]
    fn a_mod_that_could_not_beat_while_the_sandbox_was_paused_is_still_beating() {
        use crate::jobs::pulse::{PAUSED_AFTER, STALLED_AFTER};
        use std::time::Duration;
        let every = Duration::from_secs(2);
        let pulse = Pulse::new(every, PAUSED_AFTER, STALLED_AFTER);
        let start = Clocks::now();
        // The guest's clock stops while it is paused, and the wall clock is put right after.
        let after = |ran: u64, paused: i64| Clocks {
            mono: start.mono + Duration::from_secs(ran),
            wall: start.wall + chrono::Duration::seconds(ran as i64 + paused),
        };
        pulse.began(start);
        pulse.ended(start);
        let beat = start.wall - chrono::Duration::seconds(10);
        let home = tempdir();
        let kept = crate::state::home::pauses(&home);
        let beating = |seen, pulse: &Pulse, at| super::beating(seen, pulse, &kept, at);
        assert!(beating(beat, &pulse, after(1, 600)), "before the next look");
        pulse.began(after(2, 600));
        pulse.ended(after(2, 600));
        assert!(beating(beat, &pulse, after(3, 600)), "and after it");
        let dead = start.wall - chrono::Duration::seconds(100);
        assert!(!beating(dead, &pulse, after(3, 600)), "silent before it");
        // A command makes no look, and reads what the server's kept (SKEIN-2095).
        let command = Pulse::new(every, PAUSED_AFTER, STALLED_AFTER);
        pulse.keep_at(&kept, &mut Vec::new()).unwrap();
        assert!(beating(beat, &command, after(3, 600)), "in a command");
        assert!(!beating(dead, &command, after(3, 600)), "silent before it");
        for ran in (4..=90).step_by(2) {
            pulse.began(after(ran, 600));
            pulse.ended(after(ran, 600));
        }
        assert!(!beating(beat, &pulse, after(91, 600)), "silent since");
    }
    #[allow(unused_imports)]
    use crate::testutil::*;
    #[allow(unused_imports)]
    use std::{env, fs};

    /// **Each state the engine is given reads on the board as it did before `done` went**
    /// (SKEIN-1523): [`engine_decides`] called with each state the mod writes, fresh and gone
    /// quiet, and its word put through the board's own status (`state::box_status::derive`) on a
    /// running box. A state from a newer mod is left to the hooks, as it was.
    ///
    /// What would make it fail: a state the mod writes mapped to another word, or a word the board
    /// reads at another tier (the `blocked` arm dropped with `needs-decision`, `working` with
    /// `running`), or a stale engine's silence said as anything but `ended` or `not-reporting`.
    #[test]
    fn each_state_the_engine_is_given_reads_on_the_board_as_it_did() {
        use crate::state::box_status::{derive, Live, Observed};
        let board = |word: &str| {
            let shown = derive(&Observed {
                turn: word.into(),
                live: Live::Running,
                last_seen_secs: None,
                starting: false,
                start_failure: None,
                failed_after_up: false,
            });
            (shown.state, shown.tier)
        };
        let sig = |state: &str| EngineSignal {
            state: state.into(),
            ..Default::default()
        };
        let read = |engine: EngineRead| engine_decides(&engine).map(|(word, _)| board(word));
        let as_was = |word: &str, tier: u8| Some((word.to_string(), tier));
        for (state, want) in [
            ("working", as_was("working", 3)),
            ("compacting", as_was("compacting", 3)),
            ("permission", as_was("needs-input", 0)),
            ("question", as_was("needs-input", 0)),
            ("waiting", as_was("waiting", 1)),
            ("interrupted", as_was("waiting", 1)),
            ("refused", as_was("waiting", 1)),
            ("loaded", as_was("waiting", 1)),
            ("error", as_was("error", 0)),
            ("ended", as_was("ended", 4)),
            ("a-state-from-a-newer-mod", None),
        ] {
            assert_eq!(read(EngineRead::Fresh(sig(state))), want, "fresh {state}");
        }
        for (state, want) in [
            ("ended", as_was("ended", 4)),
            ("working", as_was(NOT_REPORTING, 4)),
            ("waiting", as_was(NOT_REPORTING, 4)),
        ] {
            assert_eq!(read(EngineRead::Stale(sig(state))), want, "stale {state}");
        }
        assert_eq!(read(EngineRead::Absent), None, "no engine");
    }

    #[test]
    fn classify_message_routes_pauses() {
        // a permission prompt dominates regardless of text
        assert_eq!(classify_message("anything", true), Pause::NeedsInput);
        // trivial "may I continue" endings
        assert_eq!(
            classify_message("Done with step 1.\nShall I proceed to step 2?", false),
            Pause::Proceed
        );
        assert_eq!(
            classify_message("Want me to continue?", false),
            Pause::Proceed
        );
        assert_eq!(
            classify_message("Tests pass. Should I go ahead and merge?", false),
            Pause::Proceed
        );
        // a real question that isn't a rote proceed → a genuine fork
        assert_eq!(
            classify_message("Two schemas are possible. Which one do you want?", false),
            Pause::Fork
        );
        // a report with a '?' earlier but a statement ending → not asking
        assert_eq!(
            classify_message("Is the cache stale? I checked and refreshed it.", false),
            Pause::Statement
        );
        // plain sign-off
        assert_eq!(
            classify_message("All done; pushed the branch.", false),
            Pause::Statement
        );
        assert_eq!(classify_message("   ", false), Pause::None);
    }

    /// **No sibling can make a box read `stale`, nor make a stale box read current** (SKEIN-1954).
    ///
    /// `stale` compares the hook revision a box's start recorded with the one skein installed. Both
    /// halves were files in the repo's store, which every box of the repo can write: the store's
    /// `skein/probe-revision` and `skein/boot/<box>.json`. Now the box's own boot report holds the
    /// first and this build answers the second, so what the store says decides nothing.
    ///
    /// **What would make it fail**: the installed revision read out of the store's
    /// `skein/probe-revision` again, or the boot report out of the store's `skein/boot/` (the first
    /// assertion, where the store says `forged`, and the second, where it agrees with the box).
    #[test]
    fn no_file_in_the_store_decides_whether_a_box_is_stale() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        // A repo whose store the box's name resolves to, so a reader of the store would find
        // these files.
        let store = dir.join("store");
        fs::create_dir_all(store.join("skein/boot")).unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://example.com/web.git".into(),
            store: store.to_string_lossy().into_owned(),
            ..Default::default()
        }])
        .unwrap();
        let sibling_writes = |rev: &str| {
            fs::write(store.join("skein/probe-revision"), format!("{rev}\n")).unwrap();
            fs::write(
                store.join("skein/boot/web-main.json"),
                serde_json::json!({ "probe_revision": rev }).to_string(),
            )
            .unwrap();
        };
        let boot = crate::reports::report("web-main", crate::reports::BOOT);
        fs::create_dir_all(boot.parent().unwrap()).unwrap();
        let box_booted = |rev: &str| {
            fs::write(
                &boot,
                serde_json::json!({ "probe_revision": rev }).to_string(),
            )
            .unwrap();
        };
        let current = crate::probes::probe_revision();

        box_booted(&current);
        sibling_writes("forged");
        assert!(
            !probe_is_stale("web-main"),
            "a sibling's store files made a current box read stale"
        );

        box_booted("old");
        sibling_writes("old");
        assert!(
            probe_is_stale("web-main"),
            "a box whose start loaded old hooks read current, because the store agreed with it"
        );

        // A box that has reported no start is not known to be stale.
        fs::remove_file(&boot).unwrap();
        assert!(!probe_is_stale("web-main"));
        *crate::repos::REPOS_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    #[test]
    fn session_signal_reads_the_boxs_own_report() {
        let _g = env_lock();
        let dir = tempdir();
        // Pinned, because `config::skein_home` refuses an unpinned test rather than answering
        // with the real `~/.skein` — where this fixture's state would otherwise land (SKEIN-626).
        let reg = dir.join("sandboxes.json");
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        fs::write(
            &reg,
            r#"{"thing-x":{"branch":"x","lastSeen":"","status":""}}"#,
        )
        .unwrap();
        fs::create_dir_all(crate::reports::box_reports_dir("thing-x")).unwrap();
        fs::write(
            crate::reports::report("thing-x", crate::reports::SESSION),
            r#"{"ts":"2026-06-28T00:00:00Z","kind":"stop","lastMessage":"hi"}"#,
        )
        .unwrap();
        register_store(&dir, &["thing"]);

        let s = session_signal("thing-x").expect("signal present");
        assert_eq!(s.kind, "stop");
        assert_eq!(s.last_message, "hi");
        assert!(session_signal("thing-missing").is_none());
        assert!(session_signal("../escape").is_none());
    }

    #[test]
    fn current_task_prefers_live_then_journal() {
        let _g = env_lock();
        let dir = tempdir();
        // Pinned, because `config::skein_home` refuses an unpinned test rather than answering
        // with the real `~/.skein` — where this fixture's state would otherwise land (SKEIN-626).
        std::env::set_var("SKEIN_HOME", &dir);
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let work = dir.join("work");
        fs::create_dir_all(work.join(".skein")).unwrap();
        let reg = dir.join("sandboxes.json");
        fs::write(&reg, "{}").unwrap();
        // Where the box's checkout is, in its placement record (SKEIN-1954).
        placed_with_tree("thing-x", &work.to_string_lossy());
        register_store(&dir, &["thing"]);

        // journal-only fallback: the `next …` clause of the last line, stopping at the blocked-on part.
        fs::write(
            work.join(".skein").join("journal.md"),
            "did: scaffolded api / next: wire the reducer / blocked-on: nothing\n",
        )
        .unwrap();
        assert_eq!(current_task("thing-x").as_deref(), Some("wire the reducer"));

        // the live task signal wins over the journal.
        let task = crate::reports::report("thing-x", crate::reports::TASK);
        fs::create_dir_all(task.parent().unwrap()).unwrap();
        fs::write(
            &task,
            r#"{"ts":"2026-06-29T00:00:00Z","task":"Running the tests"}"#,
        )
        .unwrap();
        assert_eq!(
            current_task("thing-x").as_deref(),
            Some("Running the tests")
        );

        // an empty live task falls back to the journal again.
        fs::write(&task, r#"{"ts":"2026-06-29T00:00:00Z","task":""}"#).unwrap();
        assert_eq!(current_task("thing-x").as_deref(), Some("wire the reducer"));

        assert!(current_task("../escape").is_none()); // name guard

        std::env::remove_var("SKEIN_HOME");
    }

    // Every board poll reads a box's hook signals out of the store, which the boxes write. Fails
    // if `read_signal` opens the path plainly again: the FIFO open waits for a writer, and
    // `within` fails after five seconds.
    #[test]
    fn a_fifo_where_a_hook_signal_is_read_is_no_signal_rather_than_a_hang() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        register_store(&dir, &["fifo"]);
        fs::write(
            dir.join("sandboxes.json"),
            r#"{"fifo-box":{"branch":"b","lastSeen":"","status":""}}"#,
        )
        .unwrap();
        let fifo = crate::reports::report("fifo-box", crate::reports::SESSION);
        fs::create_dir_all(fifo.parent().unwrap()).unwrap();
        crate::boxfile::plant_fifo(&fifo);
        let signal = crate::boxfile::within(&fifo, "the session signal", || {
            session_signal("fifo-box").is_some()
        });
        assert!(!signal);
    }
}

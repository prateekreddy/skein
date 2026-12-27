//! **Everything a box reported, read at one moment** (SKEIN-2109). [`Reports::read`] is the one
//! reader of a box's reports ([`crate::reports`]) for what the board and the checks say of the box:
//! its turn state, its headline, its health and since when are each worked out from the value it
//! returns, so no two of them answer from different moments.
//!
//! The box writes every one of these files, so each is opened below its folder held open, never
//! through a link, never waiting on a FIFO, and no further than [`SIGNAL_CAP`]
//! ([`crate::boxfile`], SKEIN-1257).

use super::*;
use crate::boxfile::{read_text, Dir, SIGNAL_CAP};
use crate::diff::DiffStat;
use crate::jobs::pulse::{Clocks, PULSE};
use crate::registry::Sandbox;
use crate::reports::StopReason;
use crate::reports::{BOOT, DIFF, ENGINE, HOOK_LOG, LAUNCH, REGISTRY, SESSION, TASK, TURN};
use serde_json::Value;

/// One file of a box's reports.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Report<T> {
    /// No such file.
    #[default]
    Absent,
    /// Something is there that this build does not read: a link, a FIFO, a file over the cap, one
    /// that is torn or of another shape.
    Unreadable,
    /// It names another box ([`signal_is_ours`]), so it says nothing of this one.
    Misfiled,
    Says(T),
}

impl<T> Report<T> {
    pub fn says(&self) -> Option<&T> {
        match self {
            Report::Says(said) => Some(said),
            _ => None,
        }
    }

    fn then<U>(self, read: impl FnOnce(T) -> Option<U>) -> Report<U> {
        match self {
            Report::Says(said) => read(said).map_or(Report::Unreadable, Report::Says),
            Report::Absent => Report::Absent,
            Report::Unreadable => Report::Unreadable,
            Report::Misfiled => Report::Misfiled,
        }
    }
}

/// The plugin's hook edge as the probe wrote it, with no judgement of its age.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Turn {
    /// Empty when the probe wrote none.
    pub status: String,
    /// When it was written, in epoch seconds; 0 when it gives no time that reads.
    pub at: i64,
    /// Why, for a state that carries one: the StopFailure `error` ("API error: rate limit") or the
    /// SessionEnd `reason` ("session ended: logout").
    pub detail: Option<String>,
}

/// See the module. The default is a box that reported nothing.
#[derive(Debug, Clone, Default)]
pub struct Reports {
    /// When they were read: the `now` every age here is counted to.
    pub at: DateTime<Utc>,
    /// `None` for no record, one this build cannot read, and one that is not this box's.
    pub launch: Option<AgentLaunch>,
    pub turn: Report<Turn>,
    pub engine: EngineRead,
    pub session: Report<SessionSignal>,
    /// The task in progress; empty when there is none.
    pub task: Report<String>,
    /// What it is on: its task, or else the `next …` clause of its journal's last line.
    pub doing: Option<String>,
    /// When a hook last ran in the box, in epoch seconds: every one appends to the heartbeat first.
    pub hook_ran: Option<i64>,
    /// The kit's boot record, written at each start by `skein-startup.sh`.
    pub boot: Option<Value>,
    pub diff: Option<DiffStat>,
    pub entry: Sandbox,
}

impl Reports {
    /// Read what box `name` has reported. A name that is no box's, or a folder that is a link or
    /// not there, reported nothing.
    pub fn read(name: &str) -> Reports {
        let now = Clocks::now();
        let own = Name::new(name)
            .and_then(|name| Dir::open(&crate::reports::box_reports_dir(name.as_str())).ok());
        let json = |file: &str| -> Report<Value> {
            let Some(path) = own.as_ref().map(|own| own.path(file)) else {
                return Report::Absent;
            };
            match read_text(&path, SIGNAL_CAP).map(|text| serde_json::from_str(&text)) {
                Ok(Ok(said)) => Report::Says(said),
                Err(_) if path.symlink_metadata().is_err() => Report::Absent,
                _ => Report::Unreadable,
            }
        };
        let named = |file: &str| match json(file) {
            Report::Says(said) if !signal_is_ours(&said, name) => Report::Misfiled,
            read => read,
        };
        // The launch record first: whatever a session wrote after it is then seen beside it.
        let launch = json(LAUNCH).says().and_then(|v| agent_launch(v, name));
        let task = named(TASK).then(|v| Some(text(&v, "task")));
        Reports {
            at: now.wall,
            launch,
            turn: named(TURN).then(|v| {
                Some(Turn {
                    status: text(&v, "status"),
                    at: time(&v, "ts").unwrap_or(0),
                    detail: Some(text(&v, "detail")).filter(|s| !s.is_empty()),
                })
            }),
            engine: engine_signal(json(ENGINE), name, now),
            session: named(SESSION).then(|v| serde_json::from_value(v).ok()),
            doing: (task.says().and_then(|task| first_line(task))).or_else(|| journal_next(name)),
            task,
            // Of the file at the name: a link there is the box's own, and is not followed.
            hook_ran: own
                .as_ref()
                .and_then(|own| own.path(HOOK_LOG).symlink_metadata().ok()?.modified().ok())
                .map(|at| DateTime::<Utc>::from(at).timestamp()),
            boot: json(BOOT).says().cloned(),
            diff: json(DIFF).says().and_then(crate::diff::reported),
            entry: json(REGISTRY)
                .then(|v| serde_json::from_value(v).ok())
                .says()
                .cloned()
                .unwrap_or_default(),
        }
    }

    /// Whether box `name` has reported anything at `since` or later.
    pub fn written_since(name: &str, since: std::time::SystemTime) -> bool {
        crate::util::written_since(&crate::reports::box_reports_dir(name), since)
    }

    /// The hook edge as written, and when; `None` for one that names no state.
    pub(super) fn edge(&self) -> Option<(&str, i64)> {
        let turn = self.turn.says().filter(|turn| !turn.status.is_empty())?;
        Some((&turn.status, turn.at))
    }
}

/// The words of `v`'s `key`, trimmed; empty when it has none.
fn text(v: &Value, key: &str) -> String {
    let said = v.get(key).and_then(|said| said.as_str());
    said.unwrap_or_default().trim().to_string()
}

fn time(v: &Value, key: &str) -> Option<i64> {
    let at = DateTime::parse_from_rfc3339(v.get(key)?.as_str()?).ok()?;
    Some(at.timestamp())
}

/// Read box `name`'s [`AgentLaunch`]; `None` for one that is not its, or that says what
/// `box-launch.sh` does not write.
fn agent_launch(v: &Value, name: &str) -> Option<AgentLaunch> {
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
        "stopped" => LaunchEvent::Stopped(StopReason::from_key(v.get("by")?.as_str()?)?),
        _ => return None,
    };
    // Names and 0/1 only, as box-launch.sh writes them; a value it would not write is no claim.
    let set = |env: &Value, key: &str| match env.get(key)?.as_i64()? {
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
        .and_then(Value::as_i64)
        .filter(|code| (1..=255).contains(code));
    Some(AgentLaunch {
        agent: v.get("agent")?.as_str()?.to_string(),
        event,
        trust_env,
        resume_failed,
        at: time(v, "ts")?,
    })
}

/// Box `name`'s [`EngineSignal`], freshness applied. A future `seen` is accepted: clock skew
/// between the box and the host must not blind the signal.
fn engine_signal(said: Report<Value>, name: &str, now: Clocks) -> EngineRead {
    // Named, and named this box: the mod always writes the name box-self.sh gave it, so a file
    // that names nobody did not come from it.
    let ours =
        |sig: &EngineSignal| sig.from == "mod" && sig.shape == ENGINE_SHAPE && sig.box_name == name;
    let said = said.then(|v| serde_json::from_value(v).ok().filter(ours));
    let Some(sig) = said.says().cloned() else {
        return EngineRead::Absent;
    };
    let fresh = DateTime::parse_from_rfc3339(&sig.seen).is_ok_and(|t| {
        let kept = crate::state::home::pauses(&crate::config::skein_home());
        beating(t.with_timezone(&Utc), &PULSE, &kept, now)
    });
    match fresh {
        true => EngineRead::Fresh(sig),
        false => EngineRead::Stale(sig),
    }
}

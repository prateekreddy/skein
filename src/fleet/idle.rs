//! Is a box idle: the one reading every "only when it is idle" decision asks (SKEIN-1372).
//!
//! **Idle** means between turns with nothing waiting: the agent's turn has ended, no question is
//! open to the person, and no subagent is still running. The state read is the engine's own
//! (`signals::engine_turn_state`), never the board's fusion of hooks and screen
//! (`docs/inventory.md` §9.1), and only for a box whose process is up: `waiting` is "the turn ended
//! and the agent is at its prompt", and every other state is not idle. A box whose engine says
//! nothing, or went quiet (`not-reporting`), is not known to be idle, so nothing acts on it
//! unattended (SKEIN-1580).
//!
//! **The exact reading** is [`ExactTurn`]: the three facts themselves, as the agent's own engine
//! knows them. skein's plugin becoming a Claude Code mod (SKEIN-1358) is what can supply it. When it
//! is given, it wins outright; when it is not, [`idle`] falls back to the fused state. One function,
//! so the rule cannot be spelled two ways by two callers.

/// The three facts that make a box idle, as an agent's own engine reports them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExactTurn {
    /// The last turn has ended.
    pub turn_complete: bool,
    /// Questions open to the person: a permission prompt, a question tool.
    pub open_asks: u32,
    /// Subagents still running.
    pub running_subagents: u32,
}

/// The answer, with the reason when it is not idle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Idle {
    Idle,
    Busy(String),
    /// skein cannot tell. Never read as idle.
    Unknown,
}

/// **The one reader.** `exact` when the box's engine supplied it; otherwise `state`, the box's turn
/// state as its engine gives it, with `stale` for a box that is not running and `unknown` for one
/// whose engine says nothing.
pub fn idle(exact: Option<&ExactTurn>, state: &str) -> Idle {
    if let Some(e) = exact {
        return if !e.turn_complete {
            Idle::Busy("turn".into())
        } else if e.open_asks > 0 {
            Idle::Busy("asking".into())
        } else if e.running_subagents > 0 {
            Idle::Busy("subagents".into())
        } else {
            Idle::Idle
        };
    }
    match state {
        "waiting" => Idle::Idle,
        "" | "unknown" | "stale" | "not-reporting" => Idle::Unknown,
        other => Idle::Busy(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Only `waiting` is idle by the fallback, and the exact reading wins when it is given.**
    ///
    /// What would make it fail: reading anything but `waiting` as idle (`needs-input` is a person
    /// being asked); reading an unknown state, or an engine gone quiet, as idle; the fused state overriding an exact reading
    /// that says a subagent still runs.
    #[test]
    fn idle_is_a_finished_turn_with_nothing_open_and_nothing_running() {
        assert_eq!(idle(None, "waiting"), Idle::Idle);
        for busy in ["working", "needs-input", "compacting"] {
            assert_eq!(idle(None, busy), Idle::Busy(busy.into()), "{busy}");
        }
        for unknown in ["", "unknown", "stale", "not-reporting"] {
            assert_eq!(idle(None, unknown), Idle::Unknown, "{unknown:?}");
        }
        let done = ExactTurn {
            turn_complete: true,
            ..Default::default()
        };
        assert_eq!(idle(Some(&done), "working"), Idle::Idle);
        let sub = ExactTurn {
            running_subagents: 1,
            ..done
        };
        assert_eq!(idle(Some(&sub), "waiting"), Idle::Busy("subagents".into()));
        let ask = ExactTurn {
            open_asks: 1,
            ..done
        };
        assert_eq!(idle(Some(&ask), "waiting"), Idle::Busy("asking".into()));
    }
}

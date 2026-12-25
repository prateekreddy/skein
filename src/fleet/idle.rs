//! Is a box idle: the one reading every "only when it is idle" decision asks (SKEIN-1372).
//!
//! **Idle** means between turns with nothing waiting: the agent's turn has ended, no question is
//! open to the person, and no subagent is still running. The state read is the engine's own
//! (`signals::engine_turn_state`), never the board's fusion of hooks and screen
//! (`docs/architecture.md` §11.1), and only for a box whose process is up: `waiting` is "the turn ended
//! and the agent is at its prompt", and every other state is not idle. A box whose engine says
//! nothing, or went quiet (`not-reporting`), is not known to be idle, so nothing acts on it
//! unattended (SKEIN-1580).
//!
//! **The exact reading** is [`ExactTurn`]: the three facts themselves, as the agent's own engine
//! knows them, which skein's mod writes beside its state (`hooks/attention.ts`,
//! `board::engine_exact`). When it is given, it wins outright; when it is not, [`idle`] falls back
//! to the state. One function, so the rule cannot be spelled two ways by two callers.
//!
//! **An act nobody is watching needs more** ([`truly`], the owner's A9): the exact facts and not
//! the fallback, since the state alone reads `waiting` while a background subagent works
//! ([`unattended`]); nothing the box asked of the owner waiting; and no process in the box but its
//! session, its agent and what the agent itself holds ([`others`]).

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

/// **What holds a box back**, one reading at a time: the reason behind every answer here that is
/// not [`Idle::Idle`], kept apart so that it can be said to a person (SKEIN-1680, the Update
/// pane's "why has this box not moved"). [`Idle`] is this with the detail folded away
/// (`From<Held>`), so the rule is still spelled once: [`idle`], [`unattended`] and [`truly`] each
/// ask the function that answers in this type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// The engine's facts say the turn has not ended.
    Turn,
    /// The engine's facts say a question is open to the person in the session.
    Asking,
    /// The engine's facts say this many subagents still run.
    Subagents(u32),
    /// The engine's state is this, and it is not `waiting`: `working`, `needs-input`, ...
    State(String),
    /// At its prompt by its state, and its mod writes no turn facts (or could not count its
    /// agents): a session started before the mod that writes them. Never idle by itself.
    NoFacts,
    /// The engine says nothing, went quiet, or the box's process is not up.
    NotReporting,
    /// Something the box asked of the owner through skein waits for an answer.
    Owner,
    /// What the box asked of the owner could not be read.
    OwnerUnread,
    /// Processes of the box that are not its agent's, as [`others`] names them.
    Running(Vec<String>),
    /// The box's processes could not be read.
    ProcessesUnread,
}

impl From<Held> for Idle {
    fn from(h: Held) -> Idle {
        match h {
            Held::Turn => Idle::Busy("turn".into()),
            Held::Asking => Idle::Busy("asking".into()),
            Held::Subagents(_) => Idle::Busy("subagents".into()),
            Held::State(s) => Idle::Busy(s),
            Held::Owner => Idle::Busy("waiting on the owner".into()),
            Held::Running(found) => Idle::Busy(format!("running {}", found.join(", "))),
            Held::NoFacts | Held::NotReporting | Held::OwnerUnread | Held::ProcessesUnread => {
                Idle::Unknown
            }
        }
    }
}

fn answer(held: Option<Held>) -> Idle {
    held.map_or(Idle::Idle, Idle::from)
}

/// What the engine's own facts hold a box back on, or `None` when they say it is at rest.
fn held_by_facts(e: &ExactTurn) -> Option<Held> {
    if !e.turn_complete {
        Some(Held::Turn)
    } else if e.open_asks > 0 {
        Some(Held::Asking)
    } else if e.running_subagents > 0 {
        Some(Held::Subagents(e.running_subagents))
    } else {
        None
    }
}

/// What the engine's state alone holds a box back on: anything but `waiting`.
fn held_by_state(state: &str) -> Option<Held> {
    match state {
        "waiting" => None,
        "" | "unknown" | "stale" | "not-reporting" => Some(Held::NotReporting),
        other => Some(Held::State(other.to_string())),
    }
}

/// **The one reader.** `exact` when the box's engine supplied it; otherwise `state`, the box's turn
/// state as its engine gives it, with `stale` for a box that is not running and `unknown` for one
/// whose engine says nothing.
pub fn idle(exact: Option<&ExactTurn>, state: &str) -> Idle {
    answer(match exact {
        Some(e) => held_by_facts(e),
        None => held_by_state(state),
    })
}

/// **The turn, as an act nobody is watching may read it** (SKEIN-1654): `state` must say the box
/// is up and at its prompt, and then the engine's own facts decide. Without them it is not known:
/// `waiting` is also what the state reads while a subagent the main loop sent to the background
/// is still at work, and a box running a mod that does not write the facts cannot say which.
/// `state` is never overruled towards idle, since it alone knows the box's process is up
/// (`board::engine_state`).
pub fn unattended(exact: Option<&ExactTurn>, state: &str) -> Idle {
    answer(unattended_held(exact, state))
}

/// [`unattended`], with the reason kept: `None` is a turn an unattended act may read as over.
pub fn unattended_held(exact: Option<&ExactTurn>, state: &str) -> Option<Held> {
    match (held_by_state(state), exact) {
        (None, Some(e)) => held_by_facts(e),
        (None, None) => Some(Held::NoFacts),
        (held, _) => held,
    }
}

/// **Truly idle**: what an unattended act on the box reads (the owner's A9; SKEIN-1617,
/// SKEIN-1654). Three readings, each of which alone holds the act back:
///
/// * the turn, by [`unattended`];
/// * `owner`, `queue::waits_on_owner`'s answer for the box. The engine sees a permission prompt
///   or a question tool, which hold the turn open. A question the box put to the owner through
///   skein (`skein_ask_person`), a package, a GitHub write or more disk it asked for, does not:
///   the agent asks and ends its turn;
/// * `running`, [`others`]' answer: the box's processes that are not its session, its agent or
///   the agent's own.
///
/// A reading skein could not make is not known to be idle.
pub fn truly(
    exact: Option<&ExactTurn>,
    state: &str,
    owner: Result<bool, String>,
    running: Result<Vec<String>, String>,
) -> Idle {
    answer(truly_held(exact, state, owner, running))
}

/// [`truly`], with the reason kept: the first of the three readings that holds the act back, in
/// the order [`truly`] names them, or `None` for a box that is truly idle.
pub fn truly_held(
    exact: Option<&ExactTurn>,
    state: &str,
    owner: Result<bool, String>,
    running: Result<Vec<String>, String>,
) -> Option<Held> {
    if let Some(held) = unattended_held(exact, state) {
        return Some(held);
    }
    match owner {
        Ok(false) => {}
        Ok(true) => return Some(Held::Owner),
        Err(_) => return Some(Held::OwnerUnread),
    }
    match running {
        Ok(found) if found.is_empty() => None,
        Ok(found) => Some(Held::Running(found)),
        Err(_) => Some(Held::ProcessesUnread),
    }
}

/// One process of a box, as `/proc` gives it (`fleet::clean::BoxProcesses::table`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    /// Its `comm`, for naming it.
    pub comm: String,
    /// Its arguments, as it was started.
    pub args: Vec<String>,
    /// In a cgroup of its own under the box's: a granted skein-job's, or a container's.
    pub apart: bool,
}

/// How many processes [`others`] names before it says how many more there are.
const NAMED: usize = 3;

/// **The processes of a box that are not the agent's**, named for a person (`node (pid 1234)`):
/// what "no process in the box beyond the agent itself" (the owner's A9) finds. Empty is a box
/// with nothing else running.
///
/// What is the agent's, and so does not count:
///
/// * **the session**: `anchor`, the box's tmux server (its placement's `ns_pid`), and its
///   children, which are the shells of its windows: the agent's, and the Shell tab's;
/// * **the agent**: a child of one of those shells started with `--name <box>`, which is how
///   every launch names it (`runtime::RUNTIME_ADAPTERS`), so a `claude` a person typed into the
///   Shell tab is not it;
/// * **what the agent holds**: every process that descends from the agent. With its turn over
///   and no subagent running, which [`unattended`] has already established, those are its MCP
///   servers, the plugin's monitors, and the shells and monitors the engine runs in the
///   background: the watchers, which do not hold a restart back and are named to the resumed
///   agent (the owner, 2026-12-02).
///
/// Everything else counts: a command running in the Shell tab; a process that left the agent's
/// tree (`nohup`, `setsid`, a command put in the background with `&` whose shell has exited: the
/// kernel hands each to pid 1), which nothing can tell from work; and any process in a cgroup of
/// its own under the box's, whoever started it: a granted skein-job is heavy work, and a
/// container is a server.
///
/// `Err` when `anchor` is not among `procs`: the table is not this box's, or the box is gone, and
/// either way nothing is known about what runs in it.
pub fn others(box_name: &str, anchor: u32, procs: &[Proc]) -> Result<Vec<String>, String> {
    if !procs.iter().any(|p| p.pid == anchor) {
        return Err(format!(
            "{box_name}'s session (pid {anchor}) is not among its processes"
        ));
    }
    let shells: Vec<u32> = procs
        .iter()
        .filter(|p| p.ppid == anchor)
        .map(|p| p.pid)
        .collect();
    let is_agent = |p: &Proc| {
        shells.contains(&p.ppid)
            && p.args
                .windows(2)
                .any(|w| w[0] == "--name" && w[1] == box_name)
    };
    let mut own: std::collections::BTreeSet<u32> = procs
        .iter()
        .filter(|p| is_agent(p))
        .map(|p| p.pid)
        .collect();
    loop {
        let before = own.len();
        let children: Vec<u32> = procs
            .iter()
            .filter(|p| own.contains(&p.ppid))
            .map(|p| p.pid)
            .collect();
        own.extend(children);
        if own.len() == before {
            break;
        }
    }
    let found: Vec<&Proc> = procs
        .iter()
        .filter(|p| {
            p.apart || !(p.pid == anchor || shells.contains(&p.pid) || own.contains(&p.pid))
        })
        .collect();
    let mut said: Vec<String> = found
        .iter()
        .take(NAMED)
        .map(|p| {
            let plain =
                !p.comm.is_empty() && p.comm.chars().all(|c| c.is_ascii_graphic() || c == ' ');
            match plain {
                true => format!("{} (pid {})", p.comm, p.pid),
                false => format!("a process (pid {})", p.pid),
            }
        })
        .collect();
    if found.len() > NAMED {
        said.push(format!("{} more", found.len() - NAMED));
    }
    Ok(said)
}

/// [`others`] for box `name` as it is now: its session from its placement record, its processes
/// from this machine's `/proc` (boxes share the sandbox's pid namespace, and skein runs in it).
pub fn others_now(name: &str) -> Result<Vec<String>, String> {
    let anchor = crate::place::shared_record(name)
        .ok_or_else(|| format!("{name} has no placement record"))?
        .ns_pid;
    let table = super::clean::box_processes_under(std::path::Path::new("/proc")).table(name);
    others(name, anchor, &table)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A box that waits on the owner, or whose requests cannot be read, is not idle, however
    /// idle its turn reads.**
    ///
    /// What would make it fail: [`truly`] ignoring `owner` (the asking box reads idle), reading an
    /// unreadable queue as nothing waiting, or letting `owner` turn a busy box idle.
    #[test]
    fn a_box_waiting_on_the_owner_is_not_idle() {
        let done = Some(&DONE);
        assert_eq!(truly(done, "waiting", Ok(false), Ok(vec![])), Idle::Idle);
        assert_eq!(
            truly(done, "waiting", Ok(true), Ok(vec![])),
            Idle::Busy("waiting on the owner".into())
        );
        assert_eq!(
            truly(done, "waiting", Err("unreachable".into()), Ok(vec![])),
            Idle::Unknown
        );
        assert_eq!(
            truly(done, "working", Ok(false), Ok(vec![])),
            Idle::Busy("working".into())
        );
    }

    const DONE: ExactTurn = ExactTurn {
        turn_complete: true,
        open_asks: 0,
        running_subagents: 0,
    };

    /// **An unattended act reads the engine's own facts, and without them does not know**
    /// (SKEIN-1654).
    ///
    /// What would make it fail: [`unattended`] falling back to the state when no facts are given
    /// (a box whose main loop answered while a background subagent works reads idle, and is
    /// restarted under it); ignoring the facts' subagent or open ask; or letting the facts turn a
    /// box idle whose state says its process is not up or its engine went quiet.
    #[test]
    fn an_unattended_act_needs_the_engines_own_facts() {
        assert_eq!(unattended(Some(&DONE), "waiting"), Idle::Idle);
        assert_eq!(unattended(None, "waiting"), Idle::Unknown);
        let sub = ExactTurn {
            running_subagents: 1,
            ..DONE
        };
        assert_eq!(
            unattended(Some(&sub), "waiting"),
            Idle::Busy("subagents".into())
        );
        let ask = ExactTurn {
            open_asks: 1,
            ..DONE
        };
        assert_eq!(
            unattended(Some(&ask), "waiting"),
            Idle::Busy("asking".into())
        );
        for (state, want) in [
            ("stale", Idle::Unknown),
            ("not-reporting", Idle::Unknown),
            ("unknown", Idle::Unknown),
            ("working", Idle::Busy("working".into())),
        ] {
            assert_eq!(unattended(Some(&DONE), state), want, "{state}");
        }
        assert_eq!(
            truly(Some(&sub), "waiting", Ok(false), Ok(vec![])),
            Idle::Busy("subagents".into())
        );
        assert_eq!(truly(None, "waiting", Ok(false), Ok(vec![])), Idle::Unknown);
    }

    /// **A box with a process that is not its agent's is not idle, and one skein could not look
    /// into is not known to be** (SKEIN-1654).
    ///
    /// What would make it fail: [`truly`] ignoring `running`, or reading an unreadable process
    /// table as nothing running.
    #[test]
    fn a_box_with_another_process_running_is_not_idle() {
        let done = Some(&DONE);
        assert_eq!(
            truly(done, "waiting", Ok(false), Ok(vec!["node (pid 7)".into()])),
            Idle::Busy("running node (pid 7)".into())
        );
        assert_eq!(
            truly(done, "waiting", Ok(false), Err("no table".into())),
            Idle::Unknown
        );
    }

    /// **Each reading that holds a box back keeps its own reason, in the order the readings are
    /// made** (SKEIN-1680): what the Update pane says of a box that has not moved.
    ///
    /// What would make it fail: folding two reasons into one (a session with no facts and one
    /// that went quiet both read "not known", and only the first is cured by a restart); losing
    /// the count of subagents or the names of the processes; a later reading named while an
    /// earlier one holds (the processes of a box that is mid-turn).
    #[test]
    fn what_holds_a_box_back_is_kept_reading_by_reading() {
        let done = Some(&DONE);
        let node = || Ok(vec!["node (pid 7)".to_string()]);
        let none = || Ok(vec![]);
        let held = truly_held;
        assert_eq!(held(done, "waiting", Ok(false), none()), None);
        let mid = ExactTurn {
            turn_complete: false,
            ..DONE
        };
        assert_eq!(
            held(Some(&mid), "waiting", Ok(true), node()),
            Some(Held::Turn)
        );
        let ask = ExactTurn {
            open_asks: 1,
            ..DONE
        };
        assert_eq!(
            held(Some(&ask), "waiting", Ok(false), none()),
            Some(Held::Asking)
        );
        let subs = ExactTurn {
            running_subagents: 2,
            ..DONE
        };
        assert_eq!(
            held(Some(&subs), "waiting", Ok(false), none()),
            Some(Held::Subagents(2))
        );
        assert_eq!(
            held(done, "working", Ok(true), node()),
            Some(Held::State("working".into()))
        );
        assert_eq!(
            held(None, "waiting", Ok(false), none()),
            Some(Held::NoFacts)
        );
        for quiet in ["", "unknown", "stale", "not-reporting"] {
            assert_eq!(
                held(None, quiet, Ok(false), none()),
                Some(Held::NotReporting),
                "{quiet:?}"
            );
        }
        assert_eq!(held(done, "waiting", Ok(true), node()), Some(Held::Owner));
        assert_eq!(
            held(done, "waiting", Err("no".into()), node()),
            Some(Held::OwnerUnread)
        );
        assert_eq!(
            held(done, "waiting", Ok(false), node()),
            Some(Held::Running(vec!["node (pid 7)".into()]))
        );
        assert_eq!(
            held(done, "waiting", Ok(false), Err("no".into())),
            Some(Held::ProcessesUnread)
        );
    }

    fn p(pid: u32, ppid: u32, comm: &str, args: &[&str]) -> Proc {
        Proc {
            pid,
            ppid,
            comm: comm.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            apart: false,
        }
    }

    /// A box at rest, as `/proc` shows one on a live fleet (2026-12-10): the tmux server, the
    /// Shell tab's shell, the agent's window shell, the agent, its MCP server and the plugin's
    /// monitor under a shell of the engine's.
    fn at_rest() -> Vec<Proc> {
        vec![
            p(
                10,
                1,
                "tmux: server",
                &["/usr/bin/tmux", "-S", "/boxes/web-main/session.sock"],
            ),
            p(11, 10, "bash", &["bash", "-l"]),
            p(
                12,
                10,
                "bash",
                &["bash", "-c", "claude --name 'web-main' --continue"],
            ),
            p(
                13,
                12,
                "claude",
                &["claude", "--name", "web-main", "--plugin-dir", "/p"],
            ),
            p(14, 13, "python3", &["python3", "/p/bin/skein-mcp"]),
            p(15, 13, "bash", &["/bin/bash", "-c", "source snapshot"]),
            p(
                16,
                15,
                "python3",
                &["python3", "/p/bin/skein-resources", "monitor"],
            ),
        ]
    }

    /// **Only the session, the agent and what the agent holds are the agent's; every other
    /// process of the box is named** (SKEIN-1654, the owner's A9).
    ///
    /// What would make each assertion fail:
    ///   * at rest, nothing: counting the session's shells, the agent or its MCP server and
    ///     monitor as work (no box would ever be idle);
    ///   * the dev server on pid 1: passing a process outside the agent's tree, which is the
    ///     `nohup` that nothing can tell from work;
    ///   * the Shell tab's command: passing every descendant of the session, not of the agent;
    ///   * a watcher under the agent passes, and the same process in a job's cgroup does not:
    ///     dropping `apart`, so a granted skein-job the agent started reads as a watcher;
    ///   * the other box's agent: taking any `--name`, or any `claude`, for this box's agent;
    ///   * `Err` without the anchor: reading a table that is not this box's as nothing running.
    #[test]
    fn only_the_agent_and_what_it_holds_are_not_other_processes() {
        assert_eq!(others("web-main", 10, &at_rest()), Ok(vec![]));

        let mut dev = at_rest();
        dev.push(p(20, 1, "node", &["node", "vite", "preview"]));
        assert_eq!(
            others("web-main", 10, &dev),
            Ok(vec!["node (pid 20)".to_string()])
        );

        let mut typed = at_rest();
        typed.push(p(21, 11, "cargo", &["cargo", "build"]));
        assert_eq!(
            others("web-main", 10, &typed),
            Ok(vec!["cargo (pid 21)".to_string()])
        );

        let mut watcher = at_rest();
        watcher.push(p(22, 13, "bash", &["/bin/bash", "-c", "npm run dev"]));
        watcher.push(p(23, 22, "npm", &["npm", "run", "dev"]));
        assert_eq!(others("web-main", 10, &watcher), Ok(vec![]));
        watcher[8].apart = true;
        assert_eq!(
            others("web-main", 10, &watcher),
            Ok(vec!["npm (pid 23)".to_string()])
        );

        // A `claude` in the Shell tab named for another box, and one with no name, are a
        // person's commands; what they start is not this box's agent's either.
        let mut other = at_rest();
        other.push(p(30, 11, "claude", &["claude", "--name", "web-other"]));
        other.push(p(31, 30, "node", &["node", "server.js"]));
        other.push(p(32, 11, "claude", &["claude"]));
        other.push(p(33, 1, "\u{1b}[31m", &[]));
        assert_eq!(
            others("web-main", 10, &other),
            Ok(vec![
                "claude (pid 30)".to_string(),
                "node (pid 31)".to_string(),
                "claude (pid 32)".to_string(),
                "1 more".to_string(),
            ])
        );
        assert_eq!(
            others("web-main", 10, &other[10..]),
            Err("web-main's session (pid 10) is not among its processes".to_string())
        );
        assert!(others("web-main", 99, &at_rest()).is_err());
        // A name that cannot be shown plainly is not shown.
        assert_eq!(
            others("web-main", 10, &[at_rest()[0].clone(), other[10].clone()]),
            Ok(vec!["a process (pid 33)".to_string()])
        );
    }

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

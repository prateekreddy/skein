//! A box's status: the one word a board row shows for it, and how urgent that is, derived from
//! what skein observes about the box. No status is stored anywhere. The board gathers the
//! observations ([`Observed`]) and [`derive`] is the one place they become a word.
//!
//! What is observed, and where each fact lives:
//!
//! - **the box's turn state**: what its engine or its hooks last said, read by
//!   `signals::turn_state`. Empty when nothing has reported.
//! - **whether its process is up**: `sbx::box_liveness`, the tmux server in the fleet sandbox for
//!   a placed box.
//! - **when the box last wrote its registry entry**: `lastSeen` in `sandboxes.json`, as an age.
//!   It is only asked when neither of the two above has a word.
//! - **its start**: whether a start is under way, and why the last one failed, from the start
//!   records under `starts/` (`fleet::start_in_progress`, `fleet::start_failure_now`), and whether
//!   that failure came after the box was already up (`fleet::last_failed_step`).
//! - **whether skein runs inside this box**: such a box is up whatever any register says.
//!
//! Before this module the derivation was split between a method of `registry::Sandbox`, which
//! carried a turn state that `sandboxes.json` never holds, and a run of overrides in
//! `board::load_views`, so no test could reach the whole rule.

/// Whether the box's process is up, as `sbx::box_liveness` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Live {
    Running,
    Stopped,
    /// Nothing could say: the age of the registry entry is read instead.
    Unknown,
}

/// What skein observes about one box.
#[derive(Debug, Clone, PartialEq)]
pub struct Observed {
    /// The turn state its engine or hooks last said; empty for none.
    pub turn: String,
    pub live: Live,
    /// Seconds since the box last wrote its registry entry; `None` when it has none that reads.
    pub last_seen_secs: Option<i64>,
    /// skein-server runs inside this box.
    pub self_box: bool,
    /// A start of this box is under way.
    pub starting: bool,
    /// Why its last start failed, when it did and it has not started since.
    pub start_failure: Option<String>,
    /// That failure came at or after the step that had already brought the box up.
    pub failed_after_up: bool,
}

/// Where the box's start stands, as the row shows it beside the status.
#[derive(Debug, Clone, PartialEq)]
pub enum Start {
    /// Nothing about a start to show.
    None,
    /// Under way: the row says which step it is on.
    Running,
    /// The last start failed and the row says where and why. A box that is up keeps the status its
    /// signals give, and says this beside it.
    Failed(Option<String>),
}

/// What people are shown for a box.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    /// The word: `needs-input`, `waiting`, `working`, `starting`, `failed`, `stale` and the rest.
    pub state: String,
    /// "Who needs me first", lower first: 0 error, needs-input or a failed start; 1 waiting;
    /// 3 working, compacting, starting or live; 4 ended, not-reporting or idle; 5 stale or
    /// unknown. Nothing is tier 2: it was `done`, a word no writer of a turn state says.
    pub tier: u8,
    pub start: Start,
}

/// The turn state of a box whose engine stopped beating without its session saying it ended.
pub const NOT_REPORTING: &str = "not-reporting";

/// The word and tier for a turn state alone, or `None` for no turn state.
///
/// The words are the ones `signals::turn_state` can return: what the plugin's command hooks write
/// (`probe/box-status.sh`), what the engine decides (`signals::engine_decides`), and the launch
/// shell's `ended`. `done`, `running`, `needs-input` and `needs-decision` were read here too, and
/// nothing has written them since the screen's grammar went (SKEIN-1523).
fn of_turn(turn: &str) -> Option<(String, u8)> {
    let (word, tier) = match turn {
        "" => return None,
        "error" => ("error", 0),
        "blocked" => ("needs-input", 0),
        "waiting" => ("waiting", 1),
        "working" => ("working", 3),
        "compacting" => ("compacting", 3),
        "ended" => ("ended", 4),
        // The engine stopped beating without the session saying it ended: not a box at work, and
        // not one to read as idle either (`signals::engine_turn_state`).
        NOT_REPORTING => (NOT_REPORTING, 4),
        other => (other, 3),
    };
    Some((word.to_string(), tier))
}

/// The word and tier from the registry entry's age, for a box nothing else has a word about.
fn of_age(secs: Option<i64>) -> (String, u8) {
    let (word, tier) = match secs {
        Some(s) if s < 120 => ("live", 3),
        Some(s) if s < 1800 => ("idle", 4),
        Some(_) => ("stale", 5),
        None => ("unknown", 5),
    };
    (word.to_string(), tier)
}

/// The one status for a box.
///
/// A box whose process is up is never aged: with no turn state it is `live`, and its turn state
/// wins when it has one. A stopped box is `stale` whatever its last turn state said. Only when
/// liveness cannot be read does the registry entry's age decide, and then skein's own box is
/// `live` however old its entry. A start under way beats every one of those, a failed start beats
/// them while the box is not up, and a box that came up and then failed its start keeps its status
/// and says the failure beside it.
pub fn derive(o: &Observed) -> Shown {
    let (mut state, mut tier) = match o.live {
        Live::Running => of_turn(&o.turn).unwrap_or_else(|| ("live".into(), 3)),
        Live::Stopped => ("stale".into(), 5),
        Live::Unknown => of_turn(&o.turn).unwrap_or_else(|| of_age(o.last_seen_secs)),
    };
    if o.live == Live::Unknown && o.turn.is_empty() && o.self_box && tier > 3 {
        state = "live".into();
        tier = 3;
    }
    let start = if o.starting {
        state = "starting".into();
        tier = 3;
        Start::Running
    } else if o.live != Live::Running {
        match &o.start_failure {
            Some(why) => {
                state = "failed".into();
                tier = 0;
                Start::Failed(Some(why.clone()))
            }
            None => Start::None,
        }
    } else if o.failed_after_up {
        Start::Failed(o.start_failure.clone())
    } else {
        Start::None
    };
    Shown { state, tier, start }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(turn: &str, live: Live, secs: Option<i64>) -> Observed {
        Observed {
            turn: turn.into(),
            live,
            last_seen_secs: secs,
            self_box: false,
            starting: false,
            start_failure: None,
            failed_after_up: false,
        }
    }

    fn word(o: &Observed) -> (String, u8) {
        let s = derive(o);
        (s.state, s.tier)
    }

    /// **Every word a turn state's writers say reads as it did before the dead words went**
    /// (SKEIN-1523). The words are read from the writers' source: each literal `write_status` in
    /// `probe/box-status.sh`, which the plugin's command hooks run, and each state
    /// `signals::engine_decides` returns, `not-reporting` with them. The launch shell says `ended`,
    /// which both have. Each must be in the table below, so a writer's new word fails here until it
    /// is given its row; and each must read, on a running box, as the table says.
    ///
    /// What would make it fail: a written word's arm removed with a dead one (`blocked` with
    /// `needs-decision`, `working` with `running`), its tier moved, or a writer given a word this
    /// does not map.
    #[test]
    fn the_words_the_plugin_and_the_engine_write_read_as_they_did() {
        let mut written = std::collections::BTreeSet::new();
        for line in include_str!("../probe/box-status.sh").lines() {
            let code = line.split('#').next().unwrap_or("");
            for (i, call) in code.match_indices("write_status ") {
                let word: String = code[i + call.len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_lowercase() || *c == '-')
                    .collect();
                if !word.is_empty() {
                    written.insert(word);
                }
            }
        }
        let signals = include_str!("../signals.rs");
        let from = signals
            .find("fn engine_decides(")
            .expect("signals has engine_decides");
        let body = &signals[from..from + signals[from..].find("\n}\n").unwrap()];
        for (i, _) in body.match_indices("(\"") {
            let word: String = body[i + 2..]
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || *c == '-')
                .collect();
            if body[i + 2 + word.len()..].starts_with("\", ") && !word.is_empty() {
                written.insert(word);
            }
        }
        assert!(
            body.contains("NOT_REPORTING"),
            "engine_decides no longer says not-reporting"
        );
        written.insert(NOT_REPORTING.to_string());
        written.insert("ended".to_string());
        let reads: [(&str, (&str, u8)); 7] = [
            ("error", ("error", 0)),
            ("blocked", ("needs-input", 0)),
            ("waiting", ("waiting", 1)),
            ("working", ("working", 3)),
            ("compacting", ("compacting", 3)),
            ("ended", ("ended", 4)),
            (NOT_REPORTING, (NOT_REPORTING, 4)),
        ];
        let known: std::collections::BTreeSet<String> =
            reads.iter().map(|(w, _)| w.to_string()).collect();
        assert_eq!(
            written, known,
            "the words written, and the words this table reads"
        );
        for (turn, (want, tier)) in reads {
            assert_eq!(
                word(&seen(turn, Live::Running, None)),
                (want.to_string(), tier),
                "{turn}"
            );
        }
    }

    /// **A box's status is derived from what is observed about it, and every rule is here.**
    ///
    /// The turn state reads as its word and tier; a running box is never aged; a stopped one is
    /// stale whatever its last turn said; the registry entry's age decides only when liveness is
    /// unknown, and then skein's own box is live; a start under way beats everything; a failed
    /// start beats the signals only while the box is not up.
    ///
    /// What would make it fail: a stopped box shown by its last turn state (the old `working` that
    /// outlived its box), a running box aged to `idle`, a failed start hiding a box that is up, or
    /// any of the overrides the board used to apply after the fact left out of [`derive`].
    #[test]
    fn a_box_status_is_derived_from_what_is_observed() {
        let cases = [
            ("error", Live::Running, None, ("error", 0)),
            ("blocked", Live::Running, None, ("needs-input", 0)),
            ("waiting", Live::Running, None, ("waiting", 1)),
            ("compacting", Live::Running, None, ("compacting", 3)),
            ("compiling", Live::Running, None, ("compiling", 3)),
            ("ended", Live::Running, None, ("ended", 4)),
            (NOT_REPORTING, Live::Running, None, (NOT_REPORTING, 4)),
            ("", Live::Running, Some(99_999), ("live", 3)),
            ("working", Live::Stopped, Some(5), ("stale", 5)),
            ("waiting", Live::Unknown, Some(99_999), ("waiting", 1)),
            ("", Live::Unknown, Some(10), ("live", 3)),
            ("", Live::Unknown, Some(600), ("idle", 4)),
            ("", Live::Unknown, Some(7200), ("stale", 5)),
            ("", Live::Unknown, None, ("unknown", 5)),
        ];
        for (turn, live, secs, (want, tier)) in cases {
            assert_eq!(
                word(&seen(turn, live, secs)),
                (want.to_string(), tier),
                "{turn:?} {live:?} {secs:?}"
            );
        }

        // skein's own box is up when nothing else can say so, and only then.
        let mine = Observed {
            self_box: true,
            ..seen("", Live::Unknown, Some(7200))
        };
        assert_eq!(word(&mine), ("live".into(), 3));
        let stopped_mine = Observed {
            self_box: true,
            ..seen("", Live::Stopped, None)
        };
        assert_eq!(word(&stopped_mine), ("stale".into(), 5));

        // A start under way beats what the last session said.
        let starting = Observed {
            starting: true,
            start_failure: Some("an older failure".into()),
            ..seen("waiting", Live::Running, None)
        };
        assert_eq!(
            derive(&starting),
            Shown {
                state: "starting".into(),
                tier: 3,
                start: Start::Running
            }
        );

        // A failed start is the status of a box that is not up, with its reason.
        let failed = Observed {
            start_failure: Some("the image could not be pulled".into()),
            ..seen("working", Live::Stopped, None)
        };
        assert_eq!(
            derive(&failed),
            Shown {
                state: "failed".into(),
                tier: 0,
                start: Start::Failed(Some("the image could not be pulled".into()))
            }
        );

        // A box that is up keeps its status; a failure after it came up is said beside it, and
        // one before is not its to show.
        let up = Observed {
            start_failure: Some("the kit was not installed".into()),
            ..seen("working", Live::Running, None)
        };
        assert_eq!(
            derive(&up),
            Shown {
                state: "working".into(),
                tier: 3,
                start: Start::None
            }
        );
        let up_then_failed = Observed {
            failed_after_up: true,
            ..up
        };
        assert_eq!(
            derive(&up_then_failed),
            Shown {
                state: "working".into(),
                tier: 3,
                start: Start::Failed(Some("the kit was not installed".into()))
            }
        );
    }
}

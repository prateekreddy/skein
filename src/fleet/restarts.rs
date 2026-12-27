//! **"Restart them all", carried out** (SKEIN-1428): one pass over the standing run
//! (`state::notice`), which gives notice to a box with work running, takes its ask for more time,
//! and restarts each box when it is idle or due, at most [`notice::AT_ONCE`] at a time.
//!
//! A stop or restart of one box by its own button or command, a crash, and the fleet's own stop do
//! not pass here and are never delayed by it.

use super::idle::Held;
use super::self_asks;
use crate::state::notice::{self, End, Notice, Seen, Start, Step};
use crate::util::Name;
use chrono::{DateTime, Utc};

/// What of a restart's cost [`work`] says when skein cannot read it, which counts as work.
const CANNOT_TELL: &str = "skein cannot tell what it runs";

/// **The work a restart of a box would end**, in words for a person; empty when it is idle. A turn,
/// a question or a permission prompt on its screen, a subagent, a process that is not its agent's,
/// and a shell its agent runs in the background. A monitor is not work: it only watches, and the
/// note a restarted box is left names it. Nor is a question, a package or a write waiting on the
/// person in the Inbox: those are kept on the host and still wait after the restart.
pub fn work(
    held: Option<Held>,
    others: impl FnOnce() -> Result<Vec<String>, String>,
    background: &[String],
) -> Vec<String> {
    let turn = match held {
        None => None,
        Some(Held::Turn) => Some("a turn".to_string()),
        Some(Held::Asking) => Some("a question on its screen".into()),
        Some(Held::Subagents(1)) => Some("1 subagent".into()),
        Some(Held::Subagents(n)) => Some(format!("{n} subagents")),
        Some(Held::State(s)) => Some(match s.as_str() {
            "needs-input" => "a question on its screen".into(),
            _ => "a turn".into(),
        }),
        Some(_) => Some(CANNOT_TELL.into()),
    };
    if let Some(turn) = turn {
        return vec![turn];
    }
    let mut found: Vec<String> = background
        .iter()
        .filter_map(|w| w.strip_prefix("shell: "))
        .map(str::to_string)
        .collect();
    found.extend(others().unwrap_or_else(|_| vec![CANNOT_TELL.into()]));
    found
}

/// The boxes as a pass reads and restarts them.
pub trait Fleet {
    /// One box's restart, held so that nothing else restarts it meanwhile.
    type Hold;
    /// Whether the box is running; `None` when skein cannot tell.
    fn up(&self, name: &str) -> Option<bool>;
    fn start(&self, name: &str) -> Option<Start>;
    fn work(&self, name: &str) -> bool;
    /// Take the box's restart, or `None` while anything is restarting it.
    fn hold(&self, name: &str) -> Option<Self::Hold>;
    /// Restart the box without waiting for it, then call [`finished`].
    fn restart(&self, hold: Self::Hold, name: &Name, cut_off: bool);
}

/// **One pass over the run.** Returns what it did, a line each; empty when nothing changed.
pub fn pass(now: DateTime<Utc>, fleet: &impl Fleet) -> Result<Vec<String>, String> {
    let Some(run) = crate::state::notice::read(&crate::config::skein_home())? else {
        return Ok(Vec::new());
    };
    let mut said = Vec::new();
    // Asks are read before the boxes, so an ask filed in time moves the restart it is about. One
    // that waits after its box's part ended is refused, for as long as the run is shown.
    if run.ended.is_none_or(|at| now < at + notice::SHOWN_AFTER) {
        for name in run.boxes.keys() {
            said.extend(take_asks(name, now)?);
        }
    }
    let run = crate::state::notice::read(&crate::config::skein_home())?;
    let standing = run
        .iter()
        .filter(|r| r.standing())
        .flat_map(|r| r.boxes.iter());
    let mut begun = 0;
    let mut go: Vec<(&String, &Notice, bool)> = Vec::new();
    for (name, n) in standing.filter(|(_, n)| n.end.is_none()) {
        // Held: this server is restarting it, or somebody is by hand. What came of it is read once
        // that is over.
        let Some(hold) = fleet.hold(name) else {
            begun += usize::from(n.going.is_some());
            continue;
        };
        drop(hold);
        let up = fleet.up(name);
        let seen = Seen {
            up,
            start: fleet.start(name),
            work: up == Some(true) && fleet.work(name),
        };
        match notice::step(n, &seen, now) {
            Step::Wait => {}
            Step::Give => {
                crate::state::notice::change_box(&crate::config::skein_home(), name, now, |n| {
                    if n.waits() {
                        n.given = Some(now);
                        n.due = Some(now + notice::NOTICE);
                    }
                })?;
                said.push(format!("{name} has work running and was given notice"));
            }
            Step::End(end) => {
                said.push(match end {
                    End::Restarted => format!("{name} is restarted"),
                    _ => format!("{name} was stopped before its restart"),
                });
                crate::state::notice::change_box(&crate::config::skein_home(), name, now, |n| {
                    n.end = Some(end)
                })?;
            }
            Step::Go => go.push((name, n, seen.work)),
        }
    }
    // The idle ones first: they cost nobody anything, and one that starts work while it waits in
    // this line is given its notice at the next pass.
    go.sort_by_key(|(_, n, work)| (*work, n.due));
    for (name, _, cut_off) in go.into_iter().take(notice::AT_ONCE.saturating_sub(begun)) {
        let (Some(hold), Ok(checked)) = (fleet.hold(name), Name::checked(name)) else {
            continue;
        };
        // On disk before the box is stopped, so a server that stops here finishes it.
        let cut_off =
            crate::state::notice::change_box(&crate::config::skein_home(), name, now, |n| {
                // Called off since the reading above.
                if n.end.is_some() {
                    return None;
                }
                n.going = Some(now);
                n.cut_off |= cut_off;
                Some(n.cut_off)
            })?;
        if let Some(cut_off) = cut_off.flatten() {
            fleet.restart(hold, &checked, cut_off);
            said.push(format!("restarting {name}"));
        }
    }
    let run = crate::state::notice::read(&crate::config::skein_home())?;
    for name in run.iter().flat_map(|r| r.boxes.keys()) {
        let told = notice::told(run.as_ref(), name, now);
        if crate::state::notice::tell(&crate::config::skein_home(), name, told.as_ref())? {
            said.push(format!("what {name} is told changed"));
        }
    }
    Ok(said)
}

/// Give or refuse each ask for more time box `name` has waiting.
fn take_asks(name: &str, now: DateTime<Utc>) -> Result<Vec<String>, String> {
    let name = Name::checked(name)?;
    let mut said = Vec::new();
    for ask in self_asks::waiting(&name, self_asks::MORE_TIME) {
        let Some((minutes, why)) = self_asks::more_time(&ask.envelope) else {
            continue;
        };
        let id = ask.envelope.id;
        let more = notice::More {
            id: id.clone(),
            minutes: u32::try_from(minutes)
                .unwrap_or(notice::MORE_MAX)
                .min(notice::MORE_MAX),
            why,
        };
        if crate::state::notice::give_more(&crate::config::skein_home(), name.as_str(), more, now)?
        {
            self_asks::grant(&name, self_asks::MORE_TIME, &[id])?;
            said.push(format!("{name} was given {minutes} more minutes"));
        } else {
            self_asks::refuse(
                &name,
                self_asks::MORE_TIME,
                &[id],
                "its restart had already begun, or was called off",
            )?;
        }
    }
    Ok(said)
}

/// A box's restart is over: tell the box what it lost, record how it ended, and take its notice
/// away. `Ok(Some)` is a box that was restarted and whose agent was not reopened: it lost what it
/// ran like any other, and the person is told that its agent is not up. `cut_off` and `background`
/// are [`back_note`]'s.
pub fn finished(
    name: &Name,
    result: Result<Option<String>, String>,
    cut_off: bool,
    background: &[String],
    now: DateTime<Utc>,
) -> Result<(), String> {
    if result.is_ok() {
        self_asks::restarted(name);
        if let Some(note) = back_note(cut_off, background) {
            if let Err(e) =
                crate::mailbox::send_message(name, super::versions::RESTARTED_KIND, &note)
            {
                eprintln!("skein: {name} was not told it was restarted: {e}");
            }
        }
    }
    crate::state::notice::change_box(&crate::config::skein_home(), name.as_str(), now, |n| {
        n.end = Some(match result {
            Ok(None) => End::Restarted,
            Ok(Some(why)) | Err(why) => End::Failed(why.trim().to_string()),
        });
    })?;
    crate::state::notice::tell(&crate::config::skein_home(), name.as_str(), None).map(|_| ())
}

/// What a box is told once it is back, or `None` when it lost nothing. `background` is what its
/// session reported running before the restart, in the box's own words.
pub fn back_note(cut_off: bool, background: &[String]) -> Option<String> {
    if !cut_off {
        return super::versions::restarted_note(background);
    }
    let mut note =
        "this box was restarted onto the new build with every other box on the old one, \
                    and it had work running, which stopped. Its files and this conversation are \
                    kept. Carry on from where you were"
            .to_string();
    if background.is_empty() {
        note.push('.');
    } else {
        let quoted: Vec<String> = background.iter().map(|w| format!("> {w}")).collect();
        note.push_str(&format!(
            ", and start again what you still need of what its session reported running (its own \
             words, quoted):\n{}",
            quoted.join("\n")
        ));
    }
    Some(note)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    /// The boxes: each one's start and work, those stopped, those skein cannot tell about, those
    /// held, and every restart begun.
    #[derive(Default)]
    struct Fake {
        boxes: RefCell<BTreeMap<String, (u32, bool)>>,
        stopped: RefCell<BTreeSet<String>>,
        unseen: RefCell<BTreeSet<String>>,
        held: RefCell<BTreeSet<String>>,
        restarts: RefCell<Vec<(String, bool)>>,
    }

    fn start(pid: u32) -> Start {
        Start {
            boot: "b".into(),
            pid,
            at: 1,
        }
    }

    impl Fake {
        fn put(&self, name: &str, pid: u32, work: bool) {
            self.boxes.borrow_mut().insert(name.into(), (pid, work));
        }
        fn begun(&self) -> Vec<String> {
            self.restarts.borrow().iter().map(|r| r.0.clone()).collect()
        }
        /// The restart of `name` ends well: it is up on another start, with no work.
        fn back(&self, name: &str, now: DateTime<Utc>) {
            let pid = self.boxes.borrow()[name].0;
            self.put(name, pid + 100, false);
            finished(&Name::new(name).unwrap(), Ok(None), false, &[], now).unwrap();
            self.held.borrow_mut().remove(name);
        }
    }

    impl Fleet for Fake {
        type Hold = ();
        fn up(&self, name: &str) -> Option<bool> {
            // One that is not here is asked of the fleet itself, as the server asks of every box.
            if !self.boxes.borrow().contains_key(name) {
                return crate::fleet::is_up(name);
            }
            (!self.unseen.borrow().contains(name)).then(|| !self.stopped.borrow().contains(name))
        }
        fn start(&self, name: &str) -> Option<Start> {
            self.boxes.borrow().get(name).map(|b| start(b.0))
        }
        fn work(&self, name: &str) -> bool {
            self.boxes.borrow()[name].1
        }
        fn hold(&self, name: &str) -> Option<()> {
            (!self.held.borrow().contains(name)).then_some(())
        }
        fn restart(&self, _: (), name: &Name, cut_off: bool) {
            self.held.borrow_mut().insert(name.to_string());
            self.restarts.borrow_mut().push((name.to_string(), cut_off));
        }
    }

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + secs, 0).unwrap()
    }

    fn begin(home: &Path, fleet: &Fake) {
        let boxes = fleet
            .boxes
            .borrow()
            .iter()
            .map(|(n, b)| (n.clone(), start(b.0)))
            .collect();
        notice::begin(home, "r1", boxes, at(0)).unwrap();
    }

    fn end_of(home: &Path, name: &str) -> Option<End> {
        notice::read(home).unwrap().unwrap().boxes[name].end.clone()
    }

    /// **With nothing running anywhere no box waits, and only a few restart at a time; one that
    /// does not come back is kept as failed and the rest go on.**
    ///
    /// What would make it fail: an idle box given a wait; more than `AT_ONCE` begun together; the
    /// next not begun when one ends, or when one fails; a failure recorded as a restart; or a box
    /// restarted twice.
    #[test]
    fn idle_boxes_restart_at_once_a_few_at_a_time() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_HOME", home.join("home"));
        let home = home.join("home");
        let fleet = Fake::default();
        for (i, n) in ["a", "b", "c", "d", "e"].iter().enumerate() {
            fleet.put(n, i as u32 + 1, false);
        }
        begin(&home, &fleet);
        pass(at(0), &fleet).unwrap();
        pass(at(2), &fleet).unwrap();
        assert_eq!(fleet.begun(), ["a", "b", "c"]);

        let b = Name::new("b").unwrap();
        finished(&b, Err("no disk".into()), true, &[], at(3)).unwrap();
        fleet.stopped.borrow_mut().insert("b".into());
        fleet.held.borrow_mut().remove("b");
        pass(at(4), &fleet).unwrap();
        assert_eq!(fleet.begun(), ["a", "b", "c", "d"]);
        assert_eq!(end_of(&home, "b"), Some(End::Failed("no disk".into())));

        for n in ["a", "c", "d"] {
            fleet.back(n, at(5));
        }
        pass(at(6), &fleet).unwrap();
        fleet.back("e", at(7));
        assert!(pass(at(8), &fleet).unwrap().is_empty());
        assert_eq!(fleet.begun(), ["a", "b", "c", "d", "e"]);
        assert!(!notice::read(&home).unwrap().unwrap().standing());
        assert!(fleet.restarts.borrow().iter().all(|r| !r.1));
    }

    /// **A box deleted while it waits ends its part of the run, and one skein cannot tell about goes
    /// on waiting** (SKEIN-2164), "Restart now" or not.
    ///
    /// What would make it fail: a deleted box read as one skein cannot tell about (the run never ends,
    /// and no other can begin), or the other way round (a box that may be working is passed over, or
    /// restarted unseen).
    #[test]
    fn a_box_deleted_while_it_waits_does_not_keep_the_run_open() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_HOME", home.join("home"));
        let home = home.join("home");
        let fleet = Fake::default();
        for n in ["gone", "hid"] {
            fleet.put(n, 1, true);
        }
        begin(&home, &fleet);
        pass(at(0), &fleet).unwrap();
        fleet.boxes.borrow_mut().remove("gone");
        fleet.unseen.borrow_mut().insert("hid".into());
        notice::hurry(&home, at(1)).unwrap();
        pass(at(2), &fleet).unwrap();
        assert_eq!(end_of(&home, "gone"), Some(End::Stopped));
        assert_eq!(end_of(&home, "hid"), None);
        assert!(fleet.begun().is_empty(), "{:?}", fleet.begun());

        fleet.unseen.borrow_mut().clear();
        pass(at(4), &fleet).unwrap();
        fleet.back("hid", at(5));
        assert!(!notice::read(&home).unwrap().unwrap().standing());
    }

    /// **A working box is told and waits; its one ask for more time, filed in its outbox, moves its
    /// restart and is answered; a second is refused; and a new server reading the same file neither
    /// forgets the wait nor restarts the box again.**
    ///
    /// Each pass here reads everything from disk, so every one is what a server just started does.
    ///
    /// What would make it fail: the box cut off before it is due, or never; the notice not written
    /// for it or left once it is back; the ask not given, given and not answered, or given twice;
    /// the restart not marked as one that cut work off; or the box restarted again after it.
    #[test]
    fn a_working_box_has_notice_and_one_ask_for_more_time() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_HOME", dir.join("home"));
        let home = dir.join("home");
        let web = Name::new("web").unwrap();
        let state = crate::state::boxes::of_box(&home, "web");
        std::fs::create_dir_all(&state).unwrap();
        let fleet = Fake::default();
        fleet.put("web", 1, true);
        let ask = |id: &str, minutes: u32| {
            let envelope = serde_json::json!({"schema": 1, "id": id, "kind": "more-time",
                "at": "2026-12-15T10:00:00Z", "body": {"minutes": minutes, "why": "tests"}});
            crate::outbox::file_for(&web, id, envelope.to_string().as_bytes()).unwrap();
            crate::inbox::copy_box(&web).unwrap();
        };
        let answer = |id: &str| {
            crate::outbox::refused("web")
                .into_iter()
                .find(|(i, _, _)| i == id)
                .map(|_| "refused".to_string())
                .or_else(|| {
                    self_asks::recorded_answers(&web, self_asks::MORE_TIME)
                        .into_iter()
                        .find(|(a, _)| a.request == id)
                        .map(|(a, _)| a.state)
                })
        };
        ask("t-0", 5);
        assert_eq!(answer("t-0").as_deref(), Some("refused"), "no notice yet");

        begin(&home, &fleet);
        pass(at(0), &fleet).unwrap();
        assert!(notice::restarting(&state), "the box was not told");
        ask("t-1", 7);
        pass(at(10), &fleet).unwrap();
        assert_eq!(answer("t-1").as_deref(), Some("granted"));
        ask("t-2", 7);
        assert_eq!(answer("t-2").as_deref(), Some("refused"));

        pass(at(120 + 419), &fleet).unwrap();
        assert!(fleet.begun().is_empty(), "cut off before it was due");
        pass(at(120 + 420), &fleet).unwrap();
        assert_eq!(*fleet.restarts.borrow(), [("web".to_string(), true)]);

        // The server stops once the box is back and before it could record that.
        fleet.put("web", 2, true);
        fleet.held.borrow_mut().clear();
        pass(at(600), &fleet).unwrap();
        assert_eq!(end_of(&home, "web"), Some(End::Restarted));
        pass(at(602), &fleet).unwrap();
        assert_eq!(fleet.begun().len(), 1);
        assert!(!notice::restarting(&state), "its notice was left behind");
    }

    /// **A box that was restarted is told what it lost, though its agent was not reopened**, and the
    /// person is told that it was not (SKEIN-2082). One that was not restarted is told nothing.
    ///
    /// What would make it fail: a box that is up without its agent taken for one that was not
    /// restarted, or for one whose restart ended well.
    #[test]
    fn a_box_up_without_its_agent_is_told_what_its_restart_ended() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_HOME", home.join("home"));
        let home = home.join("home");
        let fleet = Fake::default();
        for n in ["up", "down"] {
            fleet.put(n, 1, true);
        }
        begin(&home, &fleet);
        let told = |name: &str| -> Vec<String> {
            std::fs::read_dir(crate::mailbox::owner_inbox(&Name::new(name).unwrap()))
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| std::fs::read_to_string(e.path()).ok())
                .collect()
        };
        let ran = ["shell: npm run dev".to_string()];
        for (name, result) in [
            ("up", Ok(Some("its agent was not reopened".to_string()))),
            ("down", Err("no disk".to_string())),
        ] {
            finished(&Name::new(name).unwrap(), result, true, &ran, at(3)).unwrap();
        }
        let up = told("up");
        assert!(
            up.len() == 1 && up[0].contains("> shell: npm run dev"),
            "the box was not told what its restart ended: {up:?}"
        );
        assert!(
            told("down").is_empty(),
            "a box still down was told it is back"
        );
        assert_eq!(
            end_of(&home, "up"),
            Some(End::Failed("its agent was not reopened".into()))
        );
    }

    /// **What counts as work**: a turn, a prompt on the screen, a subagent, a background shell or
    /// process, and anything skein cannot read; not a monitor.
    ///
    /// What would make it fail: a shell dropped (a build run in the background is cut off with no
    /// notice), a monitor counted (a box that only watches a log waits), or a reading that failed
    /// taken as idle.
    #[test]
    fn what_a_restart_would_end_is_work() {
        let none = || Ok(Vec::new());
        assert_eq!(work(Some(Held::Turn), none, &[]), ["a turn"]);
        assert_eq!(work(Some(Held::Subagents(2)), none, &[]), ["2 subagents"]);
        for held in [Held::Asking, Held::State("needs-input".into())] {
            assert_eq!(work(Some(held), none, &[]), ["a question on its screen"]);
        }
        assert_eq!(work(Some(Held::NoFacts), none, &[]), [CANNOT_TELL]);
        assert_eq!(work(None, || Err("gone".into()), &[]), [CANNOT_TELL]);
        let background = ["shell: make".to_string(), "monitor: the log".to_string()];
        assert_eq!(work(None, none, &background), ["make"]);
        assert_eq!(work(None, none, &background[1..]), [""; 0]);
    }
}

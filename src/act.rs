//! An Act: a streaming, non-idempotent thing skein is doing, that any surface can watch (architecture §2.4).
//!
//! # What this is for
//!
//! Creating a box was reachable only from a WebSocket. The cockpit opened
//! `/api/boxes/<name>/terminal?launch=<branch>` and the server ran the create inside the PTY it had
//! just made — so a surface that never opens a terminal could not create a box at all, and porting
//! the REST API alone would have lost the feature entirely.
//!
//! The PTY was not incidental. Creating a box is minutes of clone, substrate and provisioning, and a
//! person watching wants to see it; when it fails, that terminal is where the error is. So the fix is
//! not "make it a POST that returns 201": what a caller needs is to start it, watch it, and still be
//! able to read what happened after the stream has closed.
//!
//! **The registry was built for box creation; it does not make creation an Act** (SKEIN-1893).
//! Starting a box is an Operation (docs/decisions/five-nouns-replace-the-primitives.md, `operation::BoxLifecycle`): it adopts what it finds, so
//! starting twice is not doing it twice. What [`begin`] keeps is the transcript of its doer, which
//! is how a surface watches an Operation being performed. The Acts proper are the [`Act`] enum below.
//!
//! # Three properties, and each is a bug somebody has had
//!
//! **It outlives its watchers.** The output is buffered here, not piped to whoever asked. A browser
//! that reloads mid-create used to reconnect to a terminal that had closed and find nothing —
//! `fleet::remember_start_failure` exists because of exactly that, and it keeps the *reason*; this
//! keeps the transcript.
//!
//! **Many watchers, one run.** Two tabs watching is two receivers on one broadcast, not two creates.
//! It is the same rule as docs/decisions/a-signal-says-where-it-came-from.md's "one producer, fanned out" and the same lesson: check-then-act once
//! gave every browser tab its own subprocess every tick.
//!
//! **Asking twice does not do it twice.** An Act is non-idempotent by definition, so the guard
//! cannot be "check whether it is needed" — it is that an id already running is refused, and the
//! caller is handed the one that is running.
//!
//! # Bounded on purpose
//!
//! The buffer has a cap and drops from the front, saying so where it dropped. An act that prints a
//! gigabyte is a build with a broken progress bar, and a cockpit that dies of it is worse than one
//! that shows the last megabyte. The registry has a retention window for the same reason the
//! warden's outcome store does: something has to say when a finished thing may be forgotten, and the
//! answer must not be "never".

use crate::drain::Lines;
use serde::Serialize;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How much of an act's output is kept. Enough for a create's whole transcript, bounded so a runaway
/// one cannot take the process down with it.
pub const KEPT: usize = 256 * 1024;

/// How long a finished act stays readable. A person who reloads a browser gets their answer; a
/// server that has been up for a month does not accumulate every box it ever made.
pub const RETENTION: Duration = Duration::from_secs(30 * 60);

/// How often a running act's output is read.
const LOOKED_AT_EVERY: Duration = Duration::from_millis(50);

/// The Acts (architecture §2.4), named — because leaving them unnamed is how they grow *beside* the primitives.
///
/// These have no `desired` and no `check`: they are streaming, non-idempotent, and **doing them twice is doing
/// them twice**. Forcing them into Operation makes "ensure, never do" a lie.
///
/// Every Act reports its outcome. Having no `check` is not having no result: an upload nobody
/// acknowledged could arrive short, with nothing to say so.
///
/// [`disturbs`](crate::signal::Disturbs::disturbs) is an exhaustive match, so a new Act must say what
/// it disturbs before it compiles — which is the same discipline `signal::Signal` uses for cost, and
/// for the same reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Putting a file into a box.
    Upload,
}

impl crate::signal::Disturbs for Act {
    /// What this Act makes wrong, so the board never serves the value from before it.
    ///
    /// **An Act must settle the gate**, and that is not a nicety: a `Gate` serves its last good
    /// answer while refreshing behind the caller, so an Act whose effect nobody announced leaves the
    /// person who just did it looking at the state from before they did. Three box acts had exactly
    /// this bug and nothing caught it.
    ///
    /// **This list is what settles them**, not a description of something else that does:
    /// `fleet::performing` and `fleet::settle` read it, so a gate dropped from a row is a gate that
    /// act stops settling (SKEIN-1887). Starting, stopping and destroying a box are Operations, and
    /// declare theirs on `operation::BoxLifecycle` the same way (SKEIN-1893).
    fn disturbs(self) -> &'static [crate::signal::Remembered] {
        match self {
            // A file in the box is bytes on the shared disk — the box's `/tmp` is under the fleet
            // root the disk walk measures — and still nothing is settled, on purpose. The disk
            // figure is a five-minute signal because nobody watches it move (`fleet_disk_measured`),
            // and settling it here would make the next board read wait on a walk of the whole
            // fleet once per file of a folder drop. Production never settled it; the row used to
            // say `BoxDisk` while nothing read it (SKEIN-1887).
            Act::Upload => &[],
        }
    }
}

/// What an act is doing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum State {
    /// Still going.
    Running,
    /// Finished, with the command's exit code. **Not `ok`/`failed`** — the code is what the caller
    /// renders and what a person quotes, and collapsing it loses the difference between a refusal
    /// and a crash.
    Ended { code: i32 },
}

/// An act as a caller sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Look {
    pub id: String,
    #[serde(flatten)]
    pub state: State,
    /// Everything it has said, up to [`KEPT`].
    pub output: String,
    /// RFC3339.
    pub started_at: String,
}

struct Running {
    output: Mutex<String>,
    state: Mutex<State>,
    /// When it ended, which is where [`RETENTION`] counts from; `None` while it runs.
    ended: Mutex<Option<Instant>>,
    started_at: String,
    say: tokio::sync::broadcast::Sender<String>,
}

/// Drop every act that ended more than [`RETENTION`] before `now`.
///
/// Counted from when it **ended**, not when it started (SKEIN-1285). Counted from the start, a create
/// that ran for twenty-nine minutes was readable for one more, and one that ran past the window was
/// forgotten at the first `begin` after it finished — before the person who started it could read
/// why it failed.
fn forget_finished(acts: &mut HashMap<String, std::sync::Arc<Running>>, now: Instant) {
    acts.retain(
        |_, act| match *act.ended.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(at) => now.saturating_duration_since(at) < RETENTION,
            None => true,
        },
    );
}

fn registry() -> &'static Mutex<HashMap<String, std::sync::Arc<Running>>> {
    static ACTS: OnceLock<Mutex<HashMap<String, std::sync::Arc<Running>>>> = OnceLock::new();
    ACTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// What a person is told when an act would not start.
///
/// **The sentence about the program is [`crate::util::spawn_failure`]'s, and it is now called
/// rather than copied** (SKEIN-429). This file carried that paragraph word for word, which is two
/// things to keep in step and one of them drifts — skein should say one thing about a program it
/// could not start.
///
/// The prefix is act's own, and it has to be said: an act runs under `sh -c`, so what could not be
/// started is the SHELL. "No such file or directory (os error 2)" on its own sends the reader to
/// look for the act's command, which was fine.
///
/// Its own function so it can be checked without arranging a failing spawn. The failure worth
/// checking here is a wording that drifted apart again, not an ENOENT.
fn did_not_start(id: &str, cmd: &Command, e: &std::io::Error) -> String {
    format!(
        "{id} runs under `sh -c`, and {}",
        crate::util::spawn_failure(cmd, e)
    )
}

/// A file for what an act says, to write to and to read from. It has no name once this returns, so it
/// is gone when the last of the act and this server is.
///
/// **A file and not a pipe, because an act outlives the server** (SKEIN-2164). A pipe closes with
/// whoever reads it, and the next line written to a closed one ends the command that wrote it: a box
/// being created when the server was restarted died at its next step. A file takes every line whoever
/// reads it.
fn transcript() -> std::io::Result<(File, File)> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let at = std::env::temp_dir().join(format!(
        "skein-act-{}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        chrono::Utc::now().timestamp_micros(),
    ));
    // Appended to, so that the command's two streams and what it starts write after each other.
    let write = File::options().append(true).create_new(true).open(&at)?;
    let read = File::open(&at);
    std::fs::remove_file(&at)?;
    Ok((write, read?))
}

/// Begin an act, or say who is already doing it.
///
/// `command` runs under `sh -c`, because every act skein has today is a command line it composes —
/// and composing one is what `sandbox::launch_command_as` already does.
pub fn begin(id: &str, command: &str) -> Result<Look, String> {
    if !crate::util::valid_name(id) {
        return Err(format!("{id:?} is not an act id"));
    }
    let mut acts = registry().lock().unwrap_or_else(|e| e.into_inner());
    // Finished acts past their window go here, so the registry is pruned by use rather than by a
    // timer — a server nobody is asking anything of has nothing to forget.
    forget_finished(&mut acts, Instant::now());
    if let Some(existing) = acts.get(id) {
        if matches!(
            *existing.state.lock().unwrap_or_else(|e| e.into_inner()),
            State::Running
        ) {
            return Err(format!(
                "{id} is already running — watch that one rather than starting a second. An act is \
                 not idempotent: doing it twice is doing it twice."
            ));
        }
    }

    // stdout and stderr both into one transcript — because a create's errors and its progress are one
    // story and interleaving them is how it reads on a terminal.
    let (out, mut said) = transcript().map_err(|e| {
        format!("{id} was not started: no file could be made for what it says ({e})")
    })?;
    let err = out
        .try_clone()
        .map_err(|e| format!("{id} was not started: {e}"))?;
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    // **Not in a group of its own, and not registered for interrupt forwarding** — the two are
    // the same decision, and `util::run_bounded` takes the opposite one. An act is allowed to leave
    // work behind: a `setsid` started under an act is started precisely so it outlives it, so
    // ending an act's group would kill the daemons acts exist to start. This child
    // therefore stays in skein's own group, where a terminal's Ctrl-C already reaches it without
    // anything here forwarding anything. Nothing in `util`'s table is ever this pid: it holds only
    // groups `run_bounded` created, so the handler can never signal the group skein is in.
    let mut child = cmd.spawn().map_err(|e| did_not_start(id, &cmd, &e))?;

    let (say, _) = tokio::sync::broadcast::channel(256);
    let act = std::sync::Arc::new(Running {
        output: Mutex::new(String::new()),
        state: Mutex::new(State::Running),
        ended: Mutex::new(None),
        started_at: chrono::Utc::now().to_rfc3339(),
        say,
    });
    acts.insert(id.to_string(), std::sync::Arc::clone(&act));
    drop(acts);

    // The state must not say `Ended` before the transcript is whole. A caller that reads it once, when
    // the state flips, is the case this whole shape exists for — the browser that reloads mid-create —
    // and a create that failed on its last line of stderr would report ended with the reason missing.
    // So the file is read to its end after the command is seen to be over.
    std::thread::spawn(move || {
        let mut lines = Lines::default();
        let mut some = [0u8; 8192];
        let ended = loop {
            let ended = child.try_wait();
            while let Ok(n @ 1..) = said.read(&mut some) {
                lines.take(&some[..n], |line| {
                    act.append(&String::from_utf8_lossy(line))
                });
            }
            match ended {
                Ok(None) => std::thread::sleep(LOOKED_AT_EVERY),
                Ok(Some(status)) => break status.code(),
                Err(_) => break None,
            }
        };
        lines.take(&[], |line| act.append(&String::from_utf8_lossy(line)));
        // Killed by a signal. `-1` rather than a pretend success, because "it stopped and nobody
        // knows why" is a real answer and a zero here would be a lie.
        let code = ended.unwrap_or(-1);
        act.end(code);
    });

    look(id).ok_or_else(|| format!("{id} vanished as it started"))
}

impl Running {
    /// Say that it ended. Once: an act [`let_go`] ended keeps the end it was given.
    fn end(&self, code: i32) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*state, State::Ended { .. }) {
            return;
        }
        *self.ended.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        *state = State::Ended { code };
        drop(state);
        // A watcher blocked on the stream has to learn that there will be no more, and a closed
        // channel is the only signal that cannot be mistaken for a slow act.
        let _ = self.say.send(String::new());
    }

    fn append(&self, chunk: &str) {
        let mut held = self.output.lock().unwrap_or_else(|e| e.into_inner());
        held.push_str(chunk);
        if held.len() > KEPT {
            // Said where it happened, rather than silently. A transcript that begins mid-sentence
            // with no explanation reads as a bug in whatever produced it.
            let keep = held.len() - KEPT;
            let cut = held
                .char_indices()
                .map(|(i, _)| i)
                .find(|i| *i >= keep)
                .unwrap_or(held.len());
            *held = format!("… earlier output dropped …\n{}", &held[cut..]);
        }
        let _ = self.say.send(chunk.to_string());
    }
}

/// What an act is doing, and everything it has said.
pub fn look(id: &str) -> Option<Look> {
    let act = {
        let acts = registry().lock().unwrap_or_else(|e| e.into_inner());
        std::sync::Arc::clone(acts.get(id)?)
    };
    let state = act.state.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let output = act.output.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Some(Look {
        id: id.to_string(),
        state,
        output,
        started_at: act.started_at.clone(),
    })
}

/// Watch an act: everything it has said so far, and a receiver for the rest.
///
/// Both together and under one lock, because taking them separately is a race that loses whatever
/// the act said in between — which for a create is the line that mattered.
pub fn watch(id: &str) -> Option<(String, tokio::sync::broadcast::Receiver<String>)> {
    let act = {
        let acts = registry().lock().unwrap_or_else(|e| e.into_inner());
        std::sync::Arc::clone(acts.get(id)?)
    };
    let held = act.output.lock().unwrap_or_else(|e| e.into_inner());
    Some((held.clone(), act.say.subscribe()))
}

/// How long [`let_go`] gives an act to end by itself, which leaves its last words in its output.
const LET_GO_AFTER: Duration = Duration::from_secs(1);

/// Count an act as over though its command still runs: a create that was stopped, whose process stays
/// for the work it shares with other boxes (`fleet::finish_shared_steps`). The name can then be
/// created again, and whoever watches the act hears that it ended. Waits up to a second for the
/// command to end by itself, and does nothing for an act that has ended.
pub fn let_go(id: &str) {
    let Some(act) = registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .cloned()
    else {
        return;
    };
    let running = || {
        matches!(
            *act.state.lock().unwrap_or_else(|e| e.into_inner()),
            State::Running
        )
    };
    let until = Instant::now() + LET_GO_AFTER;
    while running() && Instant::now() < until {
        std::thread::sleep(LOOKED_AT_EVERY);
    }
    if running() {
        act.end(1);
    }
}

/// The act id for creating a box. Its own function so the route and the watcher cannot disagree.
pub fn creating(box_name: &str) -> String {
    format!("create-{box_name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wait for an act to finish. **Generously**, because this asserts an outcome and not a latency.
    ///
    /// The first version waited two seconds, which is less than one of these tests' own `sleep 2`
    /// and not enough for any of them on a loaded machine: it passed alone and failed in a full
    /// parallel run, which is the worst way for a budget to be wrong. A wait that is too long costs
    /// nothing when the act finishes, and a wait that is too short is a test that fails for reasons
    /// that have nothing to do with what it is about.
    fn settle(id: &str) -> Look {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while std::time::Instant::now() < deadline {
            if let Some(seen) = look(id) {
                if !matches!(seen.state, State::Running) {
                    return seen;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("{id} never finished");
    }

    /// **An act that is let go is over for whoever watches it, and can be begun again** while its
    /// command runs on (SKEIN-2066). What the command says as it ends is not a second end.
    #[test]
    fn an_act_that_is_let_go_is_over_and_can_be_begun_again() {
        let _env = crate::testutil::env_lock();
        let id = "create-let-go-2066";
        begin(id, "echo first; exec sleep 5").expect("begun");
        let (_, mut rest) = watch(id).expect("an act");
        let_go(id);
        assert_eq!(look(id).unwrap().state, State::Ended { code: 1 });
        let mut ends = 0;
        while let Ok(chunk) = rest.try_recv() {
            ends += usize::from(chunk.is_empty());
        }
        assert_eq!(
            ends, 1,
            "whoever watches it was not told once that it ended"
        );
        begin(id, "echo second").expect("begun again");
        let second = settle(id);
        assert_eq!(second.state, State::Ended { code: 0 });
        assert_eq!(second.output.trim(), "second");
        let_go(id);
        assert_eq!(look(id).unwrap().state, State::Ended { code: 0 });
    }

    /// **A finished act stays readable for [`RETENTION`] after it ENDED** (SKEIN-1285).
    ///
    /// An act that started forty minutes ago and ended one minute ago is kept; one that ended
    /// thirty-one minutes ago is not; a running one is kept however old. What would make it fail:
    /// counting the window from the start again — the long create is then forgotten a minute after
    /// it finished.
    #[test]
    fn a_finished_act_is_kept_for_the_window_after_it_ended_not_after_it_started() {
        let t0 = Instant::now();
        let act = |ended: Option<Duration>| {
            std::sync::Arc::new(Running {
                output: Mutex::new(String::new()),
                state: Mutex::new(match ended {
                    Some(_) => State::Ended { code: 0 },
                    None => State::Running,
                }),
                ended: Mutex::new(ended.map(|d| t0 + d)),
                started_at: String::new(),
                say: tokio::sync::broadcast::channel(1).0,
            })
        };
        let mut acts = HashMap::new();
        acts.insert("long".to_string(), act(Some(Duration::from_secs(40 * 60))));
        acts.insert("old".to_string(), act(Some(Duration::from_secs(10 * 60))));
        acts.insert("running".to_string(), act(None));
        forget_finished(&mut acts, t0 + Duration::from_secs(41 * 60));
        let mut kept: Vec<_> = acts.keys().cloned().collect();
        kept.sort();
        assert_eq!(kept, ["long", "running"]);
    }

    /// [`begin`], with the environment held still across the spawn — and nothing else.
    ///
    /// An act runs under `sh -c`, and `sh` is found through the process-global `PATH`. So every
    /// test here *reads* a variable other tests in this same process *write*, and two of them once
    /// wrote a `PATH` no shell lives in: `src/sbx.rs` set `PATH=""` to prove a branch can be read
    /// without forking `git`, and the model-call module (gone since SKEIN-1802) narrowed it to a
    /// stub directory to prove `sbx` is absent. Either one landing inside this spawn is
    /// `act-slow could not be started: No such file or directory (os error 2)` — a red test in the
    /// one file the change did not touch, which is what SKEIN-421 cost a stream. Measured before
    /// this guard: 1 failure in 20 `cargo test --lib` runs, in `act-drain`, on an unmodified tree.
    ///
    /// The crate's single env lock is what makes taking it here sufficient rather than hopeful:
    /// every writer takes the same one, and `tools/env-lock-check.py` is what keeps that true.
    ///
    /// **Across the spawn and nothing else.** The child gets its own copy of the environment the
    /// moment it exists, so there is nothing left to race with afterwards — and these acts sleep
    /// for seconds each, which held under the lock would serialize them against every env-taking
    /// test in the crate for no property gained.
    fn begin_undisturbed(id: &str, command: &str) -> Result<Look, String> {
        let _env = crate::testutil::env_lock();
        begin(id, command)
    }

    /// One sentence about a program skein could not start, and one place it is written.
    ///
    /// This file used to carry `util::spawn_failure`'s paragraph word for word (SKEIN-429). The
    /// failure worth checking is therefore not an ENOENT — it is the day someone improves the
    /// wording in one of two places, so the assertion is that act's line still ENDS in util's,
    /// whatever util's has become.
    ///
    /// Checked against a made-up error rather than a failing spawn, because arranging one means
    /// taking `sh` off the process's PATH, and doing that is the bug SKEIN-428 has just finished
    /// removing from this crate.
    #[test]
    fn an_act_that_would_not_start_names_the_shell_and_the_path_it_looked_on() {
        let _env = crate::testutil::env_lock();
        let cmd = Command::new("sh");

        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        let said = did_not_start("act-x", &cmd, &missing);
        assert!(
            said.starts_with("act-x runs under `sh -c`, and"),
            "the reader is not told which act, or what it runs a command under: {said}"
        );
        assert!(
            said.ends_with(&crate::util::spawn_failure(&cmd, &missing)),
            "act has gone back to writing its own version of util's sentence: {said}"
        );
        // The PATH itself. By the time the reader goes to check, they are checking their own
        // shell's, which is the one that works — so it cannot be recovered later.
        let path = std::env::var("PATH").unwrap_or_default();
        assert!(
            !path.is_empty() && said.contains(&path),
            "the message never says which PATH skein looked on: {said}"
        );

        // A permission bit is not a PATH problem, and reporting it as one sends the reader to the
        // wrong file entirely.
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let said = did_not_start("act-x", &cmd, &denied);
        assert!(
            !said.contains("PATH"),
            "a fault that had nothing to do with the PATH was reported as a missing one: {said}"
        );
        assert!(
            said.contains(&denied.to_string()),
            "the OS's own reason was thrown away: {said}"
        );
    }

    /// The transcript is whole at the moment the state says it ended.
    ///
    /// The case this whole shape exists for is a caller that reads **once**, when the state flips —
    /// `/v2`'s create watcher does exactly that, and the browser reloading mid-create is the story
    /// in the doc above. An act that declared itself ended with some of its output unread would hand
    /// that caller a create whose failure is missing its last line.
    ///
    /// What would make it fail: the output read before the command is looked at and not after, or the
    /// state said before the reading. A burst on stderr immediately before exiting, because stderr
    /// carries the reason and is the one most likely to still be unread.
    #[test]
    fn what_it_said_is_all_there_the_moment_it_says_it_ended() {
        let lines = 20_000;
        begin_undisturbed(
            "act-drain",
            &format!(
                "i=0; while [ $i -lt {lines} ]; do echo line-$i >&2; i=$((i+1)); done; exit 7"
            ),
        )
        .unwrap();
        // Polled tightly, so the first sighting of `Ended` is the one asserted on rather than a
        // later one that had time to catch up.
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let done = loop {
            let seen = look("act-drain").expect("registered");
            if !matches!(seen.state, State::Running) {
                break seen;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "act-drain never finished"
            );
        };
        assert_eq!(done.state, State::Ended { code: 7 });
        let got = done
            .output
            .lines()
            .filter(|l| l.starts_with("line-"))
            .count();
        assert_eq!(
            got, lines,
            "it declared itself ended with some of what it said still to come"
        );
    }

    /// An act whose output somebody else is holding open still ends, with all it said itself.
    ///
    /// What would make it fail: the end of the act taken from the end of its output, which something
    /// it left behind can hold open, so that a create shows `running` for ever.
    ///
    /// **The grandchild is killed HERE, and not by `begin`** (SKEIN-912). The same defect at the
    /// warden's `bounded` was fixed in the production code, because a wedged command is nobody's
    /// intention; this site is the opposite case. An act is *allowed* to leave work behind — a
    /// `setsid` under an act exists precisely to outlive it — so a `begin` that ended its child's
    /// process group would kill the daemons acts are for. What was wrong was not the grandchild but this test's silence about it: a `sleep 30`
    /// after every run made `tests/ui/harness/leaks.mjs` red for thirty seconds and green after, and
    /// a check whose verdict depends on how fast you type teaches its readers to re-run until green.
    /// So the script writes down what it started and the test ends exactly that pid — never a
    /// pattern, and never a group, since this shell shares the test runner's.
    #[test]
    fn an_act_whose_output_is_held_open_still_ends() {
        let dir = crate::testutil::tempdir();
        let pidfile = dir.join("holder.pid");
        // `sh` exits at once; the background `sleep` inherits stdout and keeps it open.
        begin_undisturbed(
            "act-held",
            &format!(
                "sleep 30 & echo $! > {}; echo started; exit 0",
                pidfile.display()
            ),
        )
        .unwrap();
        let done = settle("act-held");
        assert_eq!(done.state, State::Ended { code: 0 });
        assert_eq!(done.output, "started\n");

        let holder = crate::util::probe::pid_in(&pidfile)
            .expect("the act never wrote down the pid of what it left running");
        // Asserted with the SAME finder that reports it gone below, and that is the point: a finder
        // that has quietly stopped seeing anything would otherwise make "it is gone" true of every
        // pid in the world (SKEIN-833).
        assert!(
            crate::util::probe::alive_named(holder, "sleep"),
            "pid {holder} was not a running `sleep` before this test ended it, so the check below \
             would be true of nothing"
        );
        // SAFETY: `kill` has no memory effects, and the pid is one this test's own command wrote
        // down a moment ago. A plain pid and not `-pid`: this shell inherited the test runner's
        // process group, so the negative form would kill the suite.
        unsafe { libc::kill(holder, libc::SIGKILL) };
        assert!(
            crate::util::probe::gone_within(holder, "sleep", Duration::from_secs(2)),
            "the `sleep 30` this test started (pid {holder}) survived it"
        );
    }

    /// It runs, it says what it said, and it is still readable after it has ended.
    ///
    /// The last part is the whole point: a browser that reloads mid-create used to reconnect to a
    /// terminal that had closed and find nothing at all.
    #[test]
    fn an_act_outlives_the_thing_that_started_it() {
        begin_undisturbed("act-hello", "echo one; echo two >&2; exit 3").unwrap();
        let done = settle("act-hello");
        assert_eq!(
            done.state,
            State::Ended { code: 3 },
            "the exit code is the answer"
        );
        assert!(done.output.contains("one"), "{:?}", done.output);
        assert!(
            done.output.contains("two"),
            "stderr is part of the transcript, not a separate story: {:?}",
            done.output
        );
        // Still there, a moment later, with nobody watching.
        assert_eq!(
            look("act-hello").map(|l| l.state),
            Some(State::Ended { code: 3 })
        );
        // And it knows when it ended, which is what its retention counts from (SKEIN-1285).
        let ended = registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get("act-hello")
            .map(|a| *a.ended.lock().unwrap_or_else(|e| e.into_inner()));
        assert!(
            matches!(ended, Some(Some(_))),
            "an ended act with no end time is never forgotten: {ended:?}"
        );
    }

    /// Asking twice does not do it twice, and the refusal says what to do instead.
    #[test]
    fn a_second_ask_is_refused_while_the_first_is_running() {
        begin_undisturbed("act-slow", "sleep 2; echo done").unwrap();
        let why = begin_undisturbed("act-slow", "echo a second one").unwrap_err();
        assert!(why.contains("already running"), "{why}");
        assert!(
            why.contains("doing it twice"),
            "the refusal must say why it is not simply retried: {why}"
        );
        // And once it has ended, the id can be used again — a create that failed is one somebody
        // fixes and asks for again.
        let done = settle("act-slow");
        assert_eq!(done.state, State::Ended { code: 0 });
        assert!(begin_undisturbed("act-slow", "echo again").is_ok());
    }

    /// A watcher gets what it missed and then the rest, with no gap between the two.
    #[test]
    fn a_watcher_arriving_late_is_not_missing_the_beginning() {
        begin_undisturbed("act-watch", "echo first; sleep 1; echo second").unwrap();
        // **Waited for, not slept through.** A fixed pause has to be long enough for the first line
        // on a loaded machine and short enough to be inside the second's window, and on a machine
        // busy enough it is neither — which showed up as this test failing about one run in three
        // while the code it tests was fine. Polling for the thing the test is waiting on has no such
        // window: it is as fast as the machine and as patient as it needs to be.
        let began = std::time::Instant::now();
        while !look("act-watch").is_some_and(|l| l.output.contains("first")) {
            assert!(
                began.elapsed() < Duration::from_millis(900),
                "the act produced nothing in almost the whole gap before its second line"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let (so_far, mut rest) = watch("act-watch").expect("watchable");
        assert!(
            so_far.contains("first"),
            "the buffer did not carry what was missed"
        );
        assert!(!so_far.contains("second"));

        let heard = std::thread::spawn(move || {
            let mut all = String::new();
            while let Ok(chunk) = rest.blocking_recv() {
                if chunk.is_empty() {
                    break;
                }
                all.push_str(&chunk);
            }
            all
        })
        .join()
        .unwrap();
        assert!(
            heard.contains("second"),
            "the rest never arrived: {heard:?}"
        );
        settle("act-watch");
    }

    /// An id that is not one is refused before anything runs.
    ///
    /// Deliberately the **same** guard as a box name, `util::valid_name`, because an act id is
    /// derived from the box it is about (`create-<box>`) — a stricter rule here would refuse to
    /// create a box whose name skein itself considers legal, and the refusal would arrive as a
    /// mysterious "not an act id" about a name the user never typed.
    #[test]
    fn an_id_that_is_not_one_starts_nothing() {
        for bad in ["../escape", "", "a/b", "x\0y"] {
            let why = begin(bad, "echo should not run").unwrap_err();
            assert!(why.contains("is not an act id"), "{bad:?}: {why}");
        }
        // And every id skein mints for a box it would accept is itself acceptable.
        for name in ["web-main", "gadget-demo-optimize-AI", "a.b"] {
            assert!(
                crate::util::valid_name(&creating(name)),
                "skein would create a box called {name:?} and could not name the act for it"
            );
        }
    }
}

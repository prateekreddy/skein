//! A heavy job sent to a paired machine: `skein-job run --on <machine> -- <argv>` (SKEIN-1743,
//! `docs/designs/jobs-on-another-machine.md`, "A job, end to end" and "Failure cases").
//!
//! # The sending machine
//!
//! The queue holds the job as `sending` (`jobs::remote`) and [`dispatcher`] sends it:
//!
//! 1. **Check.** [`send`] runs the job here instead, saying why, when the repo's switch is off, the
//!    machine is not paired, it does not answer, it does not take jobs, its architecture
//!    differs, or the files it lacks would not fit on its disk ([`no_room`], SKEIN-1798). "Its status is older than 30 s" is checked by asking: the offer below is answered
//!    with the machine's status, read that moment, so the status a send acts on is never older
//!    than the call that carried it. When the machine port's 10 s look keeps a status per peer
//!    (build item 4), a status already older than 30 s can refuse here before anything is asked.
//! 2. **Send.** The files are read out of the box's checkout and compared by path, size, time and mode
//!    ([`crate::volume::jobfiles`]); only what the other machine lacks crosses, as a tar, with the
//!    job and the whole list, so it deletes what is gone.
//! 3. **Once.** A send that ends without an answer is asked about by the job's id, and the job runs
//!    here only when the other machine says it never will there ([`send`]).
//!
//! # The receiving machine
//!
//! [`offer`] answers which files it lacks, with its status; [`receive`] unpacks them into the
//! sending box's visiting box (`crate::repos::visiting`), started first if it is not running, and
//! opens a new window in that box's own session running `skein-job run -- <argv>`
//! (`fleet::open_window`), so the wrapper is in that box's cgroup and files into this machine's
//! own queue, which grants it cores and measures it as for any box here. It keeps one record of
//! each job it was sent ([`FarJob`]), and sending, output, stop and the tidying up all go by it, so
//! a job sent twice is started once.
//!
//! # Output, status and stop (SKEIN-1744, build item 7)
//!
//! The job there keeps the sending job's id (`skein-job run --id <id> --keep-output`), so its
//! window is `job-<id>`, its queue entry there is the visiting box's `<id>`, and its output and
//! status land in the visiting box's drop-box as `<id>.out` and `<id>.exit`.
//!
//! - **Output, by byte offset.** The sending machine's follower ([`follow`]) asks [`OUTPUT_PATH`]
//!   for what lies past what it already has ([`output`]), appends it to the box's
//!   `signals/remote/<id>.out` (`jobs::remote::remote_dir`), and on the end writes `<id>.end`
//!   ([`End`]). A dropped link loses nothing: the next ask starts where the file ends. The wrapper
//!   prints the file as it grows and exits with the status.
//! - **Stop.** The owner's Stop of the `sent` job here, or the wrapper cancelled (Ctrl-C) or gone, is
//!   told to the far machine ([`STOP_PATH`], [`stop`]), which stops its job as its own cockpit's Stop
//!   does; the far wrapper says so and exits 137, and that comes back as any end does. Stop on the
//!   far machine's own Heavy jobs is that same Stop.
//! - **Lost touch.** While a machine does not answer, or answers with a refusal, the job's row says
//!   which, since when, and what it refused with (`jobs::remote::note_quiet`). After [`LOST_AFTER`]
//!   of either the job ends here with [`NOT_FOLLOWED`]: "lost touch with mini-01; the job may still
//!   be running there", or the refusal. A refusal ends it as silence does because it lasts until a
//!   person acts, on an update or on the pairing, and whoever waits for the job can go on once they
//!   know. It is not run here either way.
//! - **Lost there.** A job whose wrapper is gone with no status written ([`State::Lost`]) ends
//!   here with [`NOT_FOLLOWED`], saying that machine lost it.
//! - **Nobody reading.** On the far machine a job whose output nobody asked for in
//!   [`UNREAD_STOP`] is stopped, and output whose job ended [`KEEP_OUTPUT`] ago is removed
//!   ([`sweep`]).
//!
//! Visiting jobs rank after local ones (item 8) by their repo, `visiting-…`
//! (`jobs::repo_of_box`), SKEIN-1745.

use crate::boxfile::Beneath;
use crate::jobs::remote::{
    remote_dir, results_dir, write_outcome, Outcome, Quiet, Sent, ToSend, QUIET,
};
use crate::jobs::{Places, Request, CLASSES};
use crate::machine::call::{Link, Reply, Route, Who};
use crate::volume::jobfiles::{self, Entry};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The machine port's route a sending machine asks which files it lacks.
pub const OFFER_PATH: &str = "/machine/jobs/offer";
/// The machine port's route a job and its missing files are sent to.
pub const SEND_PATH: &str = "/machine/jobs/send";

/// The machine port's route the sending machine reads a job's output and end from.
pub const OUTPUT_PATH: &str = "/machine/jobs/output";
/// The machine port's route the sending machine stops a job with.
pub const STOP_PATH: &str = "/machine/jobs/stop";

/// The status a job sent elsewhere ends with when its own could not be brought back: 75, the
/// wrapper's existing status for a job that ended without its command's status here
/// (`src/plugin/bin/skein-job`, which spells it the same).
pub const NOT_FOLLOWED: i32 = 75;
/// The status of a job the owner stopped, as the wrapper exits with it (`src/plugin/bin/skein-job`,
/// which spells it the same).
pub const STOPPED: i32 = 137;
/// How long the far machine may not answer before a followed job is given up here: the design's
/// 60 s.
pub const LOST_AFTER: Duration = Duration::from_secs(60);
/// How long a job there may go with nobody asking for its output before it is stopped: the
/// design's 30 minutes, for a sending machine that went away.
pub const UNREAD_STOP: Duration = Duration::from_secs(30 * 60);
/// How long a job's output is kept there after it ended: the design's 24 hours.
pub const KEEP_OUTPUT: Duration = Duration::from_secs(24 * 3600);
/// The most of a job's output one ask carries.
pub const OUTPUT_CHUNK: u64 = 1 << 20;
/// How long after its window opened a job's wrapper has to start there, which it shows by making
/// its `<id>.out`, before the job is given up as never started (SKEIN-1830). A chosen figure, not a
/// measured one: the wrapper makes that file before anything else it does.
pub const START_WITHIN: Duration = Duration::from_secs(60);

/// The most a box's file list may be: some 100,000 paths.
const MAX_LIST_BYTES: u64 = 16 << 20;
/// The most a job's header (the job and its list) may be on the receiving side.
pub const MAX_HEADER_BYTES: u64 = 64 << 20;
/// How long a stop waits for its job to have arrived: within what [`STOP`] is answered in.
const STOP_WAIT: Duration = Duration::from_secs(20);

pub static OFFER: Route = Route {
    path: OFFER_PATH,
    who: Who::SameSkein,
    asks: Some(MAX_HEADER_BYTES as usize),
    // Past this the machine is not answering now.
    wait: Duration::from_secs(30),
    answers: MAX_HEADER_BYTES as usize,
};
/// The far side unpacks and may start a box before it answers.
pub static SEND: Route = Route {
    path: SEND_PATH,
    asks: None,
    wait: Duration::from_secs(300),
    ..OFFER
};
/// Asked over a connection that is kept, so one that died without a word is given up sooner than
/// a machine that was just reached.
pub static OUTPUT: Route = Route {
    path: OUTPUT_PATH,
    asks: Some(64 << 10),
    wait: Duration::from_secs(10),
    answers: OUTPUT_CHUNK as usize + (64 << 10),
    ..OFFER
};
pub static STOP: Route = Route {
    path: STOP_PATH,
    asks: Some(64 << 10),
    ..OFFER
};

/// **Where a job that leaves this machine runs**: the whole of what the queue, the row and the
/// wrapper need of it, so a new kind of machine is one more of these and one more line in
/// [`runner_for`], and in [`offerable`] if a waiting job is to be told of it. Made for one job.
///
/// A job that stays is not behind this: its own wrapper starts it in its box when the queue grants
/// it, and its output never passes through skein.
pub trait Runner: Send {
    /// The machine, as a person knows it.
    fn name(&self) -> &str;
    /// Start the job there, or say why it runs here ([`send`]), which is only for a job that is
    /// certain not to run there. `ready` is why it cannot be sent only when a send before this one
    /// may have arrived.
    fn start(&mut self, places: &Places, job: &ToSend, ready: Result<Ready, String>) -> Outcome;
    /// The job as it is there now, and its output past `from` bytes.
    fn output(&mut self, from: u64) -> Result<(FarJob, Vec<u8>), Unheard>;
    fn stop(&mut self) -> Result<(), String>;
}

/// Why a machine did not say what it was asked of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unheard {
    /// There was no answer that can be read.
    Silent(String),
    /// It answered that it will not say, and this is its reason.
    Refused(String),
}

/// A machine's refusal as it goes inside a sentence of skein's: on one line, without its full stop.
fn one_sentence(why: &str) -> String {
    let why = why.trim().replace('\n', " ");
    why.trim_end_matches('.').to_string()
}

impl From<String> for Unheard {
    fn from(why: String) -> Unheard {
        Unheard::Silent(why)
    }
}

/// Which machine a job's [`ToSend::on`] names, `None` when it is none skein knows.
pub type Find = dyn Fn(&ToSend) -> Option<Box<dyn Runner>> + Send + Sync;

/// The machine `job` names, among all this one can send to: those paired with it. [`offerable`]
/// names the same ones to a job that waits here.
pub fn runner_for(home: &Path, job: &ToSend) -> Option<Box<dyn Runner>> {
    let peer = crate::machine::call::peer_named(home, &job.on)?;
    Some(Box::new(Paired::new(home, &peer, job)))
}

/// What the queue's loop sends its `sending` and `sent` jobs to ([`crate::jobs::watch_jobs`]): each
/// job not already on its way is sent, or followed, on a thread of its own. About once a minute it
/// also sweeps the visiting boxes' output ([`sweep`]).
pub fn dispatcher() -> impl Fn(Vec<ToSend>) + Send + Sync + 'static {
    let going = std::sync::Arc::new(std::sync::Mutex::new(BTreeSet::new()));
    let find: std::sync::Arc<Find> =
        std::sync::Arc::new(|job| runner_for(&crate::config::skein_home(), job));
    let swept = std::sync::Mutex::new(None::<std::time::Instant>);
    move |jobs| {
        dispatch(jobs, &going, &Places::live(), &find);
        let Ok(mut last) = swept.lock() else { return };
        if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            *last = Some(std::time::Instant::now());
            let home = crate::config::skein_home();
            std::thread::spawn(move || sweep(&home, &Places::live(), std::time::SystemTime::now()));
        }
    }
}

/// Send or follow each of `jobs` not already on its way, on the machine `find` says it names. Each
/// on a thread of its own: a machine that is silent, or slow to stop a job, holds up no other job.
/// `going` is what is on its way, kept by the caller from one tick to the next. All a skein started
/// again needs is on disk: the queue, the output brought back so far, and the notes beside them.
pub fn dispatch(
    jobs: Vec<ToSend>,
    going: &std::sync::Arc<std::sync::Mutex<BTreeSet<ToSend>>>,
    places: &Places,
    find: &std::sync::Arc<Find>,
) {
    for job in jobs {
        let done = match job.follow {
            // Followed to its end already: its wrapper has what it needs, and the queue keeps a
            // stopped job for an hour after (SKEIN-1830).
            true => remote_dir(places, &job.box_name).join(format!("{}.end", job.id)),
            // Sent already, and the tick has still to read how that went.
            false => results_dir(places)
                .join(&job.box_name)
                .join(format!("{}.json", job.id)),
        };
        match going.lock() {
            // Looked for with the job held, so a send that ends in between is not made twice.
            Ok(mut g) if !g.contains(&job) && !done.exists() => g.insert(job.clone()),
            _ => continue,
        };
        let (going, places, find) = (going.clone(), places.clone(), find.clone());
        std::thread::spawn(move || {
            // A box deleted with its job on the way back has nowhere to bring it. That machine is
            // told once, and stops it itself if it does not hear ([`UNREAD_STOP`]).
            if job.follow && !places.states.join(&job.box_name).exists() {
                if let Some(mut runner) = find(&job) {
                    let _ = runner.stop();
                }
                return;
            }
            match job.follow {
                true => follow_live(&places, &*find, &job),
                false => send_live(&places, &*find, &job),
            }
            if let Ok(mut g) = going.lock() {
                g.remove(&job);
            }
        });
    }
}

/// [`send`] one job, its outcome left for the tick.
fn send_live(places: &Places, find: &Find, job: &ToSend) {
    let outcome = send(places, find, job);
    match write_outcome(&results_dir(places), &job.box_name, &job.id, &outcome) {
        // Only now: a skein that stops before this sends the job again, by its id.
        Ok(()) => {
            let drop = places.requests.join(&job.box_name);
            let _ = std::fs::remove_file(drop.join(format!("{}.files", job.id)));
        }
        Err(e) => eprintln!(
            "skein: the outcome of sending {}'s job {} was not kept: {e}",
            job.box_name, job.id
        ),
    }
}

/// What the receiving machine is asked first: which of these it lacks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferAsk {
    /// The job's id: what makes asking again, and sending again, safe.
    pub id: String,
    pub from_box: String,
    pub from_repo: String,
    /// Which checkout of the box they are of ([`Checkout`]).
    pub top: String,
    pub files: Vec<Entry>,
}

/// Its answer: its status, read now, and what it lacks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferAnswer {
    pub machine: String,
    pub arch: String,
    pub takes_jobs: bool,
    pub lacking: Vec<String>,
    /// The box's worktrees kept here, by their tops: what the sender knows to be gone, it says with
    /// the job ([`SendJob::ended`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worktrees: Vec<String>,
    /// The job as it is here, when it was sent before: nothing is to be sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<FarJob>,
}

/// The job itself, ahead of its tar.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendJob {
    pub id: String,
    pub from_box: String,
    pub from_repo: String,
    pub class: String,
    #[serde(default)]
    pub cores: Option<u32>,
    #[serde(default)]
    pub min: Option<u32>,
    pub argv: Vec<String>,
    /// Which checkout of the box it is of ([`Checkout`]), and so where its files go there.
    pub top: String,
    /// Where it runs, relative to that checkout; empty for its top.
    #[serde(default)]
    pub cwd: String,
    /// Every file the job has: what is not among them is deleted there, and none starts unless
    /// each is there as this says.
    pub files: Vec<Entry>,
    /// The worktrees kept there ([`OfferAnswer::worktrees`]) that the box no longer has.
    #[serde(default)]
    pub ended: Vec<String>,
}

/// A checkout of a box by the path of its top below the box's folder: `tree`, a worktree inside it
/// (`tree/.worktrees/x`), or one in the box's own `/var/tmp`, where `skein_lane` makes them
/// (`vartmp/skein-lanes/x`). A job's files are read there on the machine that sends it and put at
/// the same place in its visiting box, so the jobs of two worktrees share no files.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Checkout(String);

impl Checkout {
    /// `None` for anywhere else. Another machine, or a box, may have said it.
    fn new(top: &str) -> Option<Checkout> {
        let names: Vec<&str> = top.split('/').collect();
        let plain = |n: &&str| !n.is_empty() && *n != "." && *n != ".." && !n.contains('\0');
        let place = matches!(names[..], ["tree", ..] | ["vartmp", _, ..]);
        (place && names.iter().all(plain)).then(|| Checkout(top.to_string()))
    }

    /// Its top in the box whose folder is `box_dir`, held open: every name down to it a real folder,
    /// never a link, since a box can swap either for the other. Made first when `make`.
    fn open(&self, box_dir: &Path, make: bool) -> std::io::Result<Beneath> {
        let mut at = Beneath::root(box_dir)?;
        for name in self.0.split('/') {
            at = at.dir(name, make)?;
        }
        Ok(at)
    }
}

fn the_tree() -> String {
    "tree".into()
}

/// How far a job another machine sent has come here.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// On its way in, or being answered for by another request: ask again. Never on disk, since a
    /// request does not outlive skein.
    Receiving,
    /// Its window is open, or about to be, and its wrapper has not made `<id>.out` yet.
    #[default]
    Starting,
    Running,
    /// With this status. Its output is whole.
    Ended(i32),
    /// It has no status and its wrapper is gone, so it will never have one: its box or session
    /// stopped, or it was killed.
    Lost,
    /// Its command was not run here, and never will be.
    GivenUp,
}

/// **A job another machine sent, as this one keeps it and answers for it**: one record at
/// [`record`], with its output beside its request in the visiting box's drop-box, where its wrapper
/// writes it.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct FarJob {
    pub id: String,
    /// The box that sent it, on its own machine.
    pub from: String,
    pub state: State,
    /// How long its output was when this was read.
    pub size: u64,
    /// Unix seconds: when it came to its state, and when its output was last asked for, to the
    /// minute.
    pub at: u64,
    pub read_at: u64,
    pub visiting_box: String,
    /// Which checkout there it runs in ([`Checkout`]).
    #[serde(default = "the_tree")]
    pub top: String,
    pub window: String,
    pub deleted: u64,
    /// Why nothing was deleted, when what to delete could not be known; empty otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub not_deleted: String,
    /// Why it was given up, when it was refused here: what the machine that sent it is told if the
    /// answer to its send was lost. Empty otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// Send one job, or say why it runs here. Never fails otherwise: every way a send can go wrong
/// before its command starts is a reason to run it here (the wrapper never strands its caller).
///
/// **It runs here only when it is certain that it does not run there.** Once all of a job's bytes
/// have gone, no answer leaves that open, so the other machine is asked again by the job's id: it
/// answers with the job it has, or takes it, or says it gave the job up ([`State::GivenUp`]), after which
/// it never runs there. The person is told meanwhile, through the note ([`unsure_path`]), which is
/// on disk before the first byte so that a skein started again asks too. With no such answer in
/// [`LOST_AFTER`] the job ends [`NOT_FOLLOWED`], saying so, and does not run here.
pub fn send(places: &Places, find: &Find, job: &ToSend) -> Outcome {
    let runner = find(job);
    let ready = ready(places, job, runner.is_some());
    match (ready, runner) {
        (Err(why), _) if !unsure_path(places, &job.box_name, &job.id).exists() => here(why),
        (ready, Some(mut runner)) => runner.start(places, job, ready),
        (_, None) => not_known(places, job, lost_touch(&job.on)),
    }
}

fn here(why: String) -> Outcome {
    Outcome::Here(format!("{why}; running here"))
}

/// A paired machine, over its machine port.
struct Paired {
    link: Link,
    from_box: String,
    id: String,
    /// How often it is asked again whether a send arrived, and for how long.
    poll: Duration,
    lost_after: Duration,
    /// How long it may say that it is still taking the job in, and be believed.
    takes_in: Duration,
}

impl Paired {
    fn new(home: &Path, peer: &crate::machine::pair::Peer, job: &ToSend) -> Paired {
        Paired {
            link: Link::to(home, peer),
            from_box: job.box_name.clone(),
            id: job.id.clone(),
            poll: Duration::from_secs(2),
            lost_after: LOST_AFTER,
            takes_in: SEND.wait,
        }
    }

    fn ask(&mut self, route: &Route, from: u64) -> Result<Reply, Unheard> {
        let (from_box, id) = (self.from_box.clone(), self.id.clone());
        let ask = Follow { from_box, id, from };
        self.link
            .ask(route, &ask)?
            .done()
            .map_err(|why| Unheard::Refused(one_sentence(&why)))
    }
}

impl Runner for Paired {
    fn name(&self) -> &str {
        &self.link.peer.name
    }

    /// Once all of a job's bytes have gone, no answer leaves open whether it arrived, so the
    /// machine is asked again by the job's id ([`send`]).
    fn start(&mut self, places: &Places, job: &ToSend, ready: Result<Ready, String>) -> Outcome {
        let note = unsure_path(places, &job.box_name, &job.id);
        let mut unsure = note.exists();
        let name = self.link.peer.name.clone();
        let mut heard = std::time::Instant::now();
        // Since when it has said that it is taking the job in.
        let mut taking: Option<std::time::Instant> = None;
        // What the other machine last said against the job: why it runs here, once it is given up
        // there.
        let mut refusal = None;
        // The same, while the last ask of it was answered: why it is not known what became of it.
        let mut refused = None;
        let mut changed = 0;
        loop {
            if unsure && stopped_here(places, job).unwrap_or(false) {
                // Its follower tells the other machine to stop it.
                return Outcome::Sent(Sent {
                    machine: name.clone(),
                    unsure: true,
                    ..Sent::default()
                });
            }
            match ask_offer(self, ready.as_ref().ok()) {
                Asked::Has(there) => match there.state {
                    // Nothing comes from here now: what it waits for is its own disk, or its
                    // visiting box, which may never start.
                    State::Receiving => {
                        let since = taking.get_or_insert_with(std::time::Instant::now);
                        if since.elapsed() >= self.takes_in {
                            let said = format!(
                                "{name} has been taking this job in for {} without starting it",
                                for_long(since.elapsed())
                            );
                            return not_known(places, job, said);
                        }
                        heard = std::time::Instant::now();
                    }
                    State::GivenUp if !there.why.is_empty() => return here(there.why),
                    State::GivenUp => return here(refusal.unwrap_or_else(|| gave_up(&name))),
                    _ => return went(&name, ready.ok(), changed, there),
                },
                Asked::No(said) | Asked::Silent(said) if !unsure => return here(said),
                Asked::No(said) => {
                    refused = Some(one_sentence(&said));
                    refusal = Some(said);
                }
                Asked::Silent(said) => {
                    refused = None;
                    refusal = Some(said);
                }
                Asked::Lacks(answer) => match &ready {
                    Ok(with) => {
                        if !unsure && !still_asked(places, job) {
                            return here(format!("no longer asked onto {name}"));
                        }
                        taking = None;
                        let lacking: BTreeSet<&String> = answer.lacking.iter().collect();
                        let crossing: Vec<Entry> = with
                            .listed
                            .entries
                            .iter()
                            .filter(|e| lacking.contains(&e.path))
                            .cloned()
                            .collect();
                        changed = crossing.len() as u64;
                        // Noted already while unsure, and then nothing here may have it run here.
                        if !unsure {
                            if let Err(e) = write_note(&note, "") {
                                return here(format!("the send could not be noted here ({e})"));
                            }
                        }
                        let ended = with.gone_among(&answer.worktrees);
                        match send_files(self, with, &crossing, ended) {
                            Went::Taken(there) => return went(&name, ready.ok(), changed, there),
                            Went::No(said) if !unsure => return here(said),
                            Went::No(said) => refusal = Some(said),
                            Went::Unknown(why) => {
                                if !unsure {
                                    heard = std::time::Instant::now();
                                    refusal = Some(why.clone());
                                }
                                unsure = true;
                                let said = format!(
                                    "{why}, after this job's files had gone, so {name} may have it: \
                                     asking again, and not running it here meanwhile"
                                );
                                let _ = write_note(&note, &said);
                            }
                        }
                    }
                    // Nothing to send it with again, so it is given up there, which the next ask
                    // says.
                    Err(why) => {
                        refusal = Some(why.clone());
                        let _ = self.stop();
                    }
                },
            }
            if heard.elapsed() >= self.lost_after {
                let said = match refused {
                    None => lost_touch(&name),
                    Some(why) => format!("{name} refused to say whether it has this job: {why}"),
                };
                return not_known(places, job, said);
            }
            std::thread::sleep(self.poll);
        }
    }

    fn output(&mut self, from: u64) -> Result<(FarJob, Vec<u8>), Unheard> {
        let body = self.ask(&OUTPUT, from)?.body;
        parse_output_reply(&body)
            .ok_or_else(|| format!("{} answered unreadably", self.link.peer.name).into())
    }

    fn stop(&mut self) -> Result<(), String> {
        match self.ask(&STOP, 0) {
            Ok(_) => Ok(()),
            Err(Unheard::Silent(why) | Unheard::Refused(why)) => Err(why),
        }
    }
}

/// The outcome of a send the other machine has the job of.
fn went(machine: &str, ready: Option<Ready>, changed: u64, there: FarJob) -> Outcome {
    let listed = ready.map(|r| r.listed).unwrap_or_default();
    Outcome::Sent(Sent {
        machine: machine.to_string(),
        files: listed.entries.len() as u64,
        bytes: listed.bytes(),
        changed,
        deleted: there.deleted,
        not_deleted: there.not_deleted,
        left_out: listed.left_out,
        visiting_box: there.visiting_box,
        window: there.window,
        ..Sent::default()
    })
}

/// The note that a job's bytes may have reached the other machine, kept while its send has no
/// outcome: beside where the outcome goes ([`results_dir`]). It holds what the person is told, once
/// there is something to tell, which the tick puts in the box's view and which it removes.
fn unsure_path(places: &Places, box_name: &str, id: &str) -> PathBuf {
    results_dir(places)
        .join(box_name)
        .join(format!("{id}{}", crate::jobs::remote::UNSURE))
}

fn write_note(note: &Path, said: &str) -> Result<(), String> {
    let dir = note.parent().ok_or("it has no directory")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    crate::util::write_atomic(note, dir, said.as_bytes())
}

fn lost_touch(machine: &str) -> String {
    format!("lost touch with {machine} while this job was being sent")
}

/// `time` in the words of a sentence: whole minutes, or seconds below one.
fn for_long(time: Duration) -> String {
    match time.as_secs() {
        secs if secs < 60 => format!("{secs} seconds"),
        secs if secs < 120 => "a minute".into(),
        secs => format!("{} minutes", secs / 60),
    }
}

/// The end of a job that may run on the other machine and that nothing more can be learnt of, for
/// what is `said`: it ends here, and is not run here.
fn not_known(places: &Places, job: &ToSend, said: String) -> Outcome {
    let dir = remote_dir(places, &job.box_name);
    let end = End {
        exit: NOT_FOLLOWED,
        said: Some(format!(
            "{said}; it may be running there, so it was not run here"
        )),
        size: 0,
    };
    if let Err(e) = crate::jobs::write_json(&dir.join(format!("{}.end", job.id)), &end) {
        eprintln!(
            "skein: the end of {}'s job {} was not kept: {e}",
            job.box_name, job.id
        );
    }
    Outcome::Sent(Sent {
        machine: job.on.clone(),
        unsure: true,
        ..Sent::default()
    })
}

/// A job as its request asks for it now.
fn request_of(places: &Places, job: &ToSend) -> Option<Request> {
    crate::boxfile::read_text(
        &places
            .requests
            .join(&job.box_name)
            .join(format!("{}.json", job.id)),
        crate::jobs::MAX_REQUEST_BYTES,
    )
    .ok()
    .and_then(|t| serde_json::from_str::<Request>(&t).ok())
}

/// Whether its wrapper still asks for the job on that machine: one that heard nothing of its send
/// runs it here, and files it so.
fn still_asked(places: &Places, job: &ToSend) -> bool {
    request_of(places, job).is_some_and(|r| r.on.trim() == job.on && r.state == "waiting")
}

/// What a send needs from this machine.
pub struct Ready {
    req: Request,
    repo_id: String,
    box_dir: PathBuf,
    top: Checkout,
    /// That checkout, held open.
    root: Beneath,
    /// Where in it the job was started.
    cwd: String,
    listed: jobfiles::Listed,
}

impl Ready {
    /// Which of `worktrees` this box no longer has.
    fn gone_among(&self, worktrees: &[String]) -> Vec<String> {
        let gone = |top: &&String| {
            Checkout::new(top).is_some_and(|c| {
                c.open(&self.box_dir, false)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            })
        };
        worktrees.iter().filter(gone).cloned().collect()
    }
}

/// The checkout a request says it was started in, and the folder below its top, or why skein sends
/// nothing from there. The box says both, so they are only names to look up in its own folder
/// `box_dir`.
fn started_in(box_dir: &Path, req: &Request) -> Result<(Checkout, String), String> {
    if req.top.is_empty() {
        return Err("it did not say which checkout its files are of".into());
    }
    let in_box = |seen: &str| crate::boxfile::fleet_path(box_dir, None, seen);
    let top = in_box(&req.top)
        .and_then(|at| Checkout::new(at.strip_prefix(box_dir).ok()?.to_str()?))
        .ok_or_else(|| {
            format!(
                "it was started in the checkout at {}, and files are sent only from this box's own \
                 checkout, from worktrees inside it, and from those in its /var/tmp",
                req.top
            )
        })?;
    let cwd = in_box(&req.cwd)
        .and_then(|at| {
            let below = at.strip_prefix(box_dir.join(&top.0)).ok()?;
            Some(below.to_str()?.to_string())
        })
        .ok_or_else(|| {
            format!(
                "the folder it was started in, {}, is not in the checkout at {}",
                req.cwd, req.top
            )
        })?;
    Ok((top, cwd))
}

/// Read what a send needs, or why the job runs here: everything this machine can tell without
/// asking the other one. `known` is whether that one is a machine jobs can go to.
fn ready(places: &Places, job: &ToSend, known: bool) -> Result<Ready, String> {
    let list_path = places
        .requests
        .join(&job.box_name)
        .join(format!("{}.files", job.id));
    let req = request_of(places, job).ok_or("its request could not be read again")?;
    let repo = crate::repos::repo_for_box(&job.box_name)?;
    let repo_id = repo
        .as_ref()
        .map(|r| r.id.clone())
        .unwrap_or_else(|| job.box_name.clone());
    if !repo.as_ref().is_some_and(|r| r.jobs_may_leave) {
        return Err(format!(
            "jobs of {repo_id} may not leave this machine (its page has the switch)"
        ));
    }
    if !known {
        return Err(format!(
            "{} is not a machine this one is paired with",
            job.on
        ));
    }
    let list = crate::boxfile::read(&list_path, MAX_LIST_BYTES)
        .map_err(|_| "this box sent no list of its files")?;
    let name = crate::util::Name::new(&job.box_name)
        .ok_or_else(|| crate::util::box_name_refusal(&job.box_name))?;
    let box_dir = PathBuf::from(crate::fleet::box_root(&name));
    let (top, cwd) = started_in(&box_dir, &req)?;
    let root = top
        .open(&box_dir, false)
        .map_err(|e| format!("the checkout at {} could not be read ({e})", req.top))?;
    let listed = jobfiles::listed(&root, Path::new(&top.0), &list);
    Ok(Ready {
        req,
        repo_id,
        box_dir,
        top,
        root,
        cwd,
        listed,
    })
}

/// What the other machine says of a job it is offered.
enum Asked {
    /// It has the job, or had it.
    Has(FarJob),
    /// It does not have it, and lacks these files.
    Lacks(OfferAnswer),
    /// It said no, or something that cannot be read.
    No(String),
    /// It did not answer.
    Silent(String),
}

/// Offer the job, or with nothing `ready` only ask after it.
fn ask_offer(far: &mut Paired, ready: Option<&Ready>) -> Asked {
    let ask = OfferAsk {
        id: far.id.to_string(),
        from_box: far.from_box.to_string(),
        from_repo: ready.map(|r| r.repo_id.clone()).unwrap_or_default(),
        top: ready.map_or_else(the_tree, |r| r.top.0.clone()),
        files: ready.map(|r| r.listed.entries.clone()).unwrap_or_default(),
    };
    let machine = &far.link.peer.name.clone();
    let reply = match far.link.ask(&OFFER, &ask) {
        Err(why) => return Asked::Silent(format!("{machine} did not answer: {why}")),
        Ok(r) if r.status != 200 => return Asked::No(r.said()),
        Ok(r) => r,
    };
    match reply.read::<OfferAnswer>() {
        None => Asked::No(format!("{machine} answered the offer unreadably")),
        Some(OfferAnswer { job: Some(job), .. }) => Asked::Has(job),
        Some(answer) => match refuses(machine, &answer, std::env::consts::ARCH) {
            Some(why) => Asked::No(why),
            None => Asked::Lacks(answer),
        },
    }
}

/// How sending a job's files went.
enum Went {
    /// The other machine has the job.
    Taken(FarJob),
    /// It does not: it refused, or the bytes stopped short, and it starts nothing on part of them.
    No(String),
    /// Every byte went, and what became of them is not known.
    Unknown(String),
}

/// Send the job with the files `crossing`, and which worktrees kept there have `ended`.
fn send_files(far: &mut Paired, ready: &Ready, crossing: &[Entry], ended: Vec<String>) -> Went {
    let req = &ready.req;
    let header = SendJob {
        id: far.id.to_string(),
        from_box: far.from_box.to_string(),
        from_repo: ready.repo_id.clone(),
        class: req.class.clone(),
        cores: req.cores,
        min: req.min,
        argv: req.argv.clone(),
        top: ready.top.0.clone(),
        cwd: ready.cwd.clone(),
        files: ready.listed.entries.clone(),
        ended,
    };
    let Ok(head) = serde_json::to_vec(&header) else {
        return Went::No("the job could not be written".into());
    };
    let mut all_went = false;
    let mut shrank = None;
    let len = 8 + head.len() as u64 + jobfiles::tar_len(crossing);
    let reply = far.link.send(&SEND, len, &mut |w| {
        w.write_all(&(head.len() as u64).to_be_bytes())?;
        w.write_all(&head)?;
        let written = jobfiles::write_tar(&ready.root, crossing, w);
        all_went = written.is_ok();
        let why = written.as_ref().err().and_then(|e| e.get_ref());
        shrank = why
            .filter(|e| e.is::<jobfiles::Shrank>())
            .map(|e| e.to_string());
        written
    });
    let machine = &far.link.peer.name;
    match reply {
        // Its own reason: the other machine did nothing wrong.
        Err(_) if shrank.is_some() => Went::No(shrank.unwrap_or_default()),
        Err(why) if all_went => Went::Unknown(format!("sending to {machine} failed: {why}")),
        Err(why) => Went::No(format!("sending to {machine} failed: {why}")),
        Ok(r) if r.status == 200 => match r.read() {
            Some(there) => Went::Taken(there),
            None => Went::Unknown(format!("{machine} answered the job unreadably")),
        },
        // Not an answer of the route's own, which has always decided when it answers.
        Ok(r) if matches!(r.status, 426 | 500) => Went::Unknown(r.said()),
        Ok(r) => Went::No(r.said()),
    }
}

/// Why a machine's answer to an offer means the job runs here, or `None` when it may go: the
/// machine takes no jobs now, or is another architecture than `ours`.
fn refuses(machine: &str, answer: &OfferAnswer, ours: &str) -> Option<String> {
    if !answer.takes_jobs {
        return Some(format!(
            "{machine} does not take jobs from other machines now"
        ));
    }
    (answer.arch != ours).then(|| format!("{machine} is {} and this box is {ours}", answer.arch))
}

// ───────────────────────────── the receiving machine ─────────────────────────────

/// A refusal on the receiving side: the status to answer with and the sentence.
pub type Refused = (u16, String);

fn gave_up(machine: &str) -> String {
    format!("{machine} gave this job up, and did not run it")
}

/// Where a job's record is kept, for [`KEEP_OUTPUT`] after its end: `private/machine/visiting-jobs/`, by
/// visiting box and id.
fn record(home: &Path, box_name: &str, id: &str) -> PathBuf {
    records(home).join(box_name).join(format!("{id}.json"))
}

fn records(home: &Path) -> PathBuf {
    crate::state::home::machine(home).join("visiting-jobs")
}

fn unix(at: std::time::SystemTime) -> u64 {
    at.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl FarJob {
    fn new(v: &crate::repos::visiting::Visiting, id: &str, state: State, at: u64) -> FarJob {
        FarJob {
            id: id.to_string(),
            from: v.from_box.clone(),
            state,
            at,
            read_at: at,
            visiting_box: v.box_name.clone(),
            top: the_tree(),
            ..FarJob::default()
        }
    }

    fn keep(&self, home: &Path) -> Result<(), Refused> {
        crate::jobs::write_json(&record(home, &self.visiting_box, &self.id), self)
            .map_err(|e| (500, format!("the job could not be recorded here: {e}")))
    }

    fn over(&self) -> bool {
        matches!(self.state, State::Ended(_) | State::Lost | State::GivenUp)
    }

    fn becomes(&mut self, state: State, now: u64) {
        if self.state != state {
            (self.state, self.at) = (state, now);
        }
    }

    /// Job `id` of `v` as it is at `now`, if it was ever sent: its record, brought up to what its
    /// wrapper has left in the drop-box since. Called with the job [`Held`]. A record that cannot be
    /// read, or an output with none, is of a job that may have been started.
    fn look(
        home: &Path,
        v: &crate::repos::visiting::Visiting,
        id: &str,
        now: std::time::SystemTime,
    ) -> Result<Option<FarJob>, Refused> {
        let (at, drop) = (record(home, &v.box_name, id), drop_of(v));
        let kept = match crate::util::read_json_or_why::<FarJob>(&at) {
            Ok(kept) => kept,
            Err(_) => {
                let since = modified(&at).map_or(0, unix);
                Some(FarJob::new(v, id, State::Starting, since))
            }
        };
        let stray = || std::fs::symlink_metadata(drop.join(format!("{id}.out"))).is_ok();
        let found = kept
            .clone()
            .or_else(|| stray().then(|| FarJob::new(v, id, State::Running, unix(now))));
        let Some(mut job) = found else {
            return Ok(None);
        };
        job.catch_up(&drop, unix(now)).map_err(|e| (500, e))?;
        // What cannot be written is found again at the next look.
        if kept.as_ref() != Some(&job) {
            let _ = job.keep(home);
        }
        Ok(Some(job))
    }

    /// Bring a job that is not over up to what is in `drop`. The wrapper holds the lock on
    /// `<id>.out` from before the file has that name until it exits, however it ends, and writes
    /// `<id>.exit` after its last byte. So the lock is looked at before the status and the status
    /// before the length: a job read as ended has all of its output, and one read as lost never
    /// gets a status. One whose window opened [`START_WITHIN`] ago with no output is given up.
    pub fn catch_up(&mut self, drop: &Path, now: u64) -> Result<(), String> {
        if self.over() {
            return Ok(());
        }
        let opened = crate::boxfile::open(&drop.join(format!("{}.out", self.id)));
        let gone = matches!(&opened, Ok((file, _)) if wrapper_gone(file));
        let exit = crate::boxfile::read_text(&drop.join(format!("{}.exit", self.id)), 64)
            .ok()
            .and_then(|t| t.trim().parse::<i32>().ok());
        let there = match opened {
            Ok((file, _)) => Some(file.metadata().map_err(unread)?.len()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(unread(e)),
        };
        self.size = there.unwrap_or(0);
        let state = match (exit, there) {
            (Some(exit), _) => State::Ended(exit),
            (None, Some(_)) if !gone => State::Running,
            (None, Some(_)) => State::Lost,
            (None, None) if self.state == State::Running => State::Lost,
            (None, None) => {
                if now.saturating_sub(self.at) < START_WITHIN.as_secs() || !give_up(drop, &self.id)?
                {
                    return Ok(());
                }
                State::GivenUp
            }
        };
        self.becomes(state, now);
        Ok(())
    }
}

/// The drop-box a visiting box's wrappers write to.
fn drop_of(v: &crate::repos::visiting::Visiting) -> PathBuf {
    PathBuf::from(crate::jobs::box_requests_dir(&v.box_name))
}

fn unread(e: std::io::Error) -> String {
    format!("its output could not be read: {e}")
}

/// What [`Held`] is held by while a job is taken, stopped, or answered for.
fn one_job(from_fleet: &str, from_box: &str, id: &str) -> String {
    format!("{from_fleet}/{from_box}/{id}")
}

fn not_taking(machine: &str) -> Refused {
    (
        503,
        format!("{machine} does not take jobs from other machines now"),
    )
}

/// Where the list of a visiting box's files from the last job of its `tree` is kept, to know what is
/// gone.
fn last_files(home: &Path, box_name: &str) -> PathBuf {
    crate::state::home::machine(home)
        .join("visiting-files")
        .join(format!("{box_name}.json"))
}

/// The same for its worktrees: each one's list by its top, which is also which ones it has.
fn worktree_files(home: &Path, box_name: &str) -> PathBuf {
    crate::state::home::machine(home)
        .join("visiting-worktrees")
        .join(format!("{box_name}.json"))
}

fn worktrees_of(home: &Path, box_name: &str) -> Result<BTreeMap<String, Vec<String>>, String> {
    let kept = crate::util::read_json_or_why(&worktree_files(home, box_name))?;
    Ok(kept.unwrap_or_default())
}

/// What the last job of checkout `top` left there. `Err` when its list is there and cannot be read,
/// in words for the machine that sent it: only that list says which files came from it.
fn last_of(home: &Path, box_name: &str, top: &Checkout) -> Result<Vec<String>, String> {
    match top.0 == the_tree() {
        true => crate::util::read_json_or_why(&last_files(home, box_name))
            .map(Option::unwrap_or_default),
        false => worktrees_of(home, box_name).map(|mut all| all.remove(&top.0).unwrap_or_default()),
    }
    .map_err(|why| {
        format!(
            "it cannot read the list of what your last job left in its checkout ({why}), so \
             files you deleted since then may still be there. Once that checkout is as you \
             want it, remove that list there"
        )
    })
}

/// Keep `files` as what checkout `top` has from its jobs. A list that cannot be read is left.
fn keep_last(home: &Path, box_name: &str, top: &Checkout, files: &BTreeSet<String>) {
    let _ = match top.0 == the_tree() {
        true => crate::jobs::write_json(&last_files(home, box_name), files),
        false => worktrees_of(home, box_name).and_then(|mut all| {
            all.insert(top.0.clone(), files.iter().cloned().collect());
            crate::jobs::write_json(&worktree_files(home, box_name), &all)
        }),
    };
}

/// The visiting box's folder, as skein reaches it.
fn box_dir_of(v: &crate::repos::visiting::Visiting) -> Result<PathBuf, Refused> {
    let name = crate::util::Name::checked(&v.box_name).map_err(|e| (400, e))?;
    Ok(PathBuf::from(crate::fleet::box_root(&name)))
}

fn checkout_named(top: &str) -> Result<Checkout, Refused> {
    Checkout::new(top).ok_or_else(|| (400, "a job of no checkout this machine takes".into()))
}

/// Which job other than `id`, in a checkout of `v` that is `one_of_these`, has not ended. Asked before
/// anything there is changed: a job whose files change under it says what is true of neither.
fn job_in(
    home: &Path,
    v: &crate::repos::visiting::Visiting,
    id: &str,
    one_of_these: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let names = std::fs::read_dir(records(home).join(&v.box_name)).ok()?;
    let ids = names
        .flatten()
        .filter_map(|n| Some(n.file_name().to_str()?.strip_suffix(".json")?.to_string()));
    let there = |other: &String| {
        if other == id || !crate::jobs::id_is_nameable(other) {
            return false;
        }
        let one = one_job(&v.from_fleet, &v.from_box, other);
        // One being answered for this long is taken to be there.
        let Some(_one) = Held::within(&one, STOP_WAIT / 4) else {
            return true;
        };
        match FarJob::look(home, v, other, std::time::SystemTime::now()) {
            Ok(Some(job)) => !job.over() && one_of_these(&job.top),
            Ok(None) => false,
            Err(_) => true,
        }
    };
    ids.filter(|other| there(other)).min()
}

fn still_in_use(by: &str) -> Refused {
    let machine = crate::machine::status().machine;
    (
        409,
        format!(
            "{machine} still runs this checkout's job {by}, and this job's files differ, so they \
             would change under it"
        ),
    )
}

/// Answer the paired machine `peer` which of its files the visiting box of its box lacks, with
/// this machine's status read now; or, of a job it asked about or sent before, what became of it.
/// A job refused here is given up, so one that was sent and arrives late is not run.
pub fn offer(
    home: &Path,
    peer: &crate::machine::pair::Peer,
    ask: &OfferAsk,
) -> Result<OfferAnswer, Refused> {
    if !crate::jobs::id_is_nameable(&ask.id) {
        return Err((400, "that is not a job's id".into()));
    }
    let status = crate::machine::status();
    let answer = OfferAnswer {
        machine: status.machine.clone(),
        arch: status.arch.to_string(),
        takes_jobs: true,
        lacking: Vec::new(),
        worktrees: Vec::new(),
        job: None,
    };
    let has = |job| {
        Ok(OfferAnswer {
            job: Some(job),
            ..answer.clone()
        })
    };
    let Some(_one) = Held::within(
        &one_job(&peer.fleet_id, &ask.from_box, &ask.id),
        Duration::ZERO,
    ) else {
        return has(FarJob {
            state: State::Receiving,
            ..FarJob::default()
        });
    };
    let now = std::time::SystemTime::now();
    let known = visiting_of(home, peer, &ask.from_box).ok();
    if let Some(v) = &known {
        if let Some(job) = FarJob::look(home, v, &ask.id, now)? {
            return has(job);
        }
    }
    let lacking = lacks(home, peer, ask, &status);
    if let (Err(_), Some(v)) = (&lacking, &known) {
        let _ = FarJob::new(v, &ask.id, State::GivenUp, unix(now)).keep(home);
    }
    let worktrees = known.and_then(|v| worktrees_of(home, &v.box_name).ok());
    Ok(OfferAnswer {
        lacking: lacking?,
        worktrees: worktrees.unwrap_or_default().into_keys().collect(),
        ..answer
    })
}

/// The files of a job new here that its visiting box lacks, or why it is refused.
fn lacks(
    home: &Path,
    peer: &crate::machine::pair::Peer,
    ask: &OfferAsk,
    status: &crate::machine::Status,
) -> Result<Vec<String>, Refused> {
    if !status.takes_jobs {
        return Err(not_taking(&status.machine));
    }
    // Asked after with nothing to send, by a machine that cannot send it again.
    if ask.from_repo.is_empty() {
        return Ok(Vec::new());
    }
    let v = crate::repos::visiting::ensure(
        home,
        &peer.fleet_id,
        &peer.name,
        &ask.from_repo,
        &ask.from_box,
    )
    .map_err(|e| (400, e))?;
    let (box_dir, top) = (box_dir_of(&v)?, checkout_named(&ask.top)?);
    let lacking = match top.open(&box_dir, false) {
        Ok(root) => jobfiles::lacking(&root, &ask.files),
        // No checkout yet: it has never run a job. Everything is lacked.
        Err(_) => ask.files.iter().map(|e| e.path.clone()).collect(),
    };
    let before = last_of(home, &v.box_name, &top).unwrap_or_default();
    if !lacking.is_empty() || !gone_from(before, &ask.files).is_empty() {
        // Before the files cross; asked again once they are here ([`start_sent`]).
        if let Some(by) = job_in(home, &v, &ask.id, &|at| at == top.0) {
            return Err(still_in_use(&by));
        }
    }
    let wanted: BTreeSet<&String> = lacking.iter().collect();
    let need: u64 = ask
        .files
        .iter()
        .filter(|e| wanted.contains(&e.path))
        .map(|e| e.size)
        .sum();
    match no_room(&status.machine, &box_dir.join(&top.0), need) {
        Some(why) => Err((507, why)),
        None => Ok(lacking),
    }
}

/// Why `need` bytes of a job's files will not fit where the visiting box's checkout `tree` is, or
/// `None` when they fit (SKEIN-1798, the design's "A disk on mini-01 too full to unpack": refused
/// before the command starts, so the job runs here). Asked of the filesystem that will hold the
/// checkout, its deepest part that exists. A disk whose room cannot be read refuses too: a check
/// that passes when it could not be made is not one (`volume::available_kb`).
pub fn no_room(machine: &str, tree: &Path, need: u64) -> Option<String> {
    let Some(free_kb) = crate::volume::available_kb(&crate::volume::nearest_existing(tree)) else {
        return Some(format!(
            "{machine} could not tell how much room its disk has for this job's files"
        ));
    };
    let need_kb = need.div_ceil(1024);
    (need_kb >= free_kb).then(|| {
        format!(
            "{machine} has {} free where its visiting box keeps files, and this job's files need {}",
            crate::volume::human(free_kb),
            crate::volume::human(need_kb)
        )
    })
}

/// Where the files of visiting box `box_name`'s jobs arrive, each job's in a directory of its own.
fn incoming(home: &Path, box_name: &str) -> PathBuf {
    crate::state::home::machine(home)
        .join("incoming")
        .join(box_name)
}

/// One thing only one request at a time works on, by name, until this goes. Kept in memory: only
/// skein-server takes jobs, and a request does not outlive it.
struct Held(String);

static HELD: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());
static LET_GO: std::sync::Condvar = std::sync::Condvar::new();

impl Held {
    fn wait(name: &str) -> Held {
        loop {
            if let Some(held) = Held::within(name, Duration::from_secs(60)) {
                return held;
            }
        }
    }

    /// `None` when something else had it for all of `within`.
    fn within(name: &str, within: Duration) -> Option<Held> {
        let held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        let (mut held, _) = LET_GO
            .wait_timeout_while(held, within, |held| held.contains(name))
            .unwrap_or_else(|e| e.into_inner());
        held.insert(name.to_string())
            .then(|| Held(name.to_string()))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
        held.remove(&self.0);
        LET_GO.notify_all();
    }
}

/// Take a job from `peer`: its header and its tar, read from `body` to its end; start the visiting
/// box of its box if need be; put the files in its checkout; delete what is gone; open the job's
/// window. A job sent again is answered with what became of it the first time, and one refused is
/// given up.
pub fn receive(
    home: &Path,
    peer: &crate::machine::pair::Peer,
    body: &mut dyn std::io::Read,
) -> Result<FarJob, Refused> {
    let mut len = [0u8; 8];
    body.read_exact(&mut len)
        .map_err(|_| (400, "the job ended before its header".to_string()))?;
    let len = u64::from_be_bytes(len);
    if len > MAX_HEADER_BYTES {
        return Err((413, "the job's header is too long".into()));
    }
    let mut head = vec![0u8; len as usize];
    body.read_exact(&mut head)
        .map_err(|_| (400, "the job ended inside its header".to_string()))?;
    let job: SendJob =
        serde_json::from_slice(&head).map_err(|_| (400, "an unreadable job".to_string()))?;
    if job.argv.is_empty() || !crate::jobs::id_is_nameable(&job.id) {
        return Err((400, "a job with no command or no usable id".into()));
    }
    let _one = Held::wait(&one_job(&peer.fleet_id, &job.from_box, &job.id));
    let status = crate::machine::status();
    if let Ok(v) = visiting_of(home, peer, &job.from_box) {
        match FarJob::look(home, &v, &job.id, std::time::SystemTime::now())? {
            Some(there) if there.state == State::GivenUp => {
                let why = match there.why.is_empty() {
                    true => gave_up(&status.machine),
                    false => there.why,
                };
                return Err((409, why));
            }
            Some(there) => {
                // Read to its end, so the answer finds the sender listening.
                let _ = std::io::copy(body, &mut std::io::sink());
                return Ok(there);
            }
            None => {}
        }
    }
    if !status.takes_jobs {
        return Err(not_taking(&status.machine));
    }
    let v = crate::repos::visiting::ensure(
        home,
        &peer.fleet_id,
        &peer.name,
        &job.from_repo,
        &job.from_box,
    )
    .map_err(|e| (400, e))?;
    start_sent(home, &v, &job, body).inspect_err(|(_, why)| {
        let now = unix(std::time::SystemTime::now());
        let given_up = FarJob {
            why: why.clone(),
            ..FarJob::new(&v, &job.id, State::GivenUp, now)
        };
        let _ = given_up.keep(home);
    })
}

/// Take in and start a job that is new here. An error is one that did not start and never will.
fn start_sent(
    home: &Path,
    v: &crate::repos::visiting::Visiting,
    job: &SendJob,
    body: &mut dyn std::io::Read,
) -> Result<FarJob, Refused> {
    let top = checkout_named(&job.top)?;
    let staged = jobfiles::stage(&incoming(home, &v.box_name).join(&job.id), body)
        .map_err(|e| (422, format!("its files were refused: {e}")))?;
    crate::fleet::start_visiting_box(v)
        .map_err(|e| (503, format!("its visiting box would not start: {e}")))?;
    let name = crate::util::Name::checked(&v.box_name).map_err(|e| (400, e))?;
    let box_dir = box_dir_of(v)?;
    // One job's files at a time, until its window is open: the checkout is every job's of that box.
    let _placing = Held::wait(&v.box_name);
    let root = top
        .open(&box_dir, true)
        .map_err(|e| (422, format!("its checkout there could not be opened: {e}")))?;
    let (deleted, not_deleted) = put_in_place(home, v, job, &top, &root, &staged)?;
    let cwd = folder_of(&root, &box_dir.join(&top.0), &job.cwd)?;
    let mut started = FarJob {
        top: top.0.clone(),
        deleted,
        not_deleted,
        ..FarJob::new(
            v,
            &job.id,
            State::Starting,
            unix(std::time::SystemTime::now()),
        )
    };
    // Before the window: from here on a repeat of this send is answered with the job rather than
    // started, and a wrapper that never starts is found out (SKEIN-1830). Without it nothing opens,
    // and the job runs on the sending machine instead.
    started.keep(home)?;
    match crate::fleet::open_window(
        &name,
        &format!("job-{}", job.id),
        &cwd.to_string_lossy(),
        &wrapper_argv(job),
    ) {
        Ok(window) => {
            started.window = window;
            let _ = started.keep(home);
        }
        // Opened or not is not known, so it did not start only if it can be given up.
        Err(e) => {
            if give_up(&drop_of(v), &job.id) == Ok(true) {
                return Err((500, e));
            }
        }
    }
    remove_ended(home, v, &box_dir, job);
    Ok(started)
}

/// Make checkout `top`, held open as `root`, what the job was sent: what is gone deleted, what
/// arrived put in place. Nothing is touched while another job is in it, unless nothing changes.
/// Refused unless every file is then there as the job's list says, so none runs on another's: what
/// crossed was chosen by what was there when it was offered. Answers how many files went, and why
/// none did when that could not be known.
fn put_in_place(
    home: &Path,
    v: &crate::repos::visiting::Visiting,
    job: &SendJob,
    top: &Checkout,
    root: &Beneath,
    staged: &jobfiles::Staged,
) -> Result<(u64, String), Refused> {
    let (before, not_deleted) = match last_of(home, &v.box_name, top) {
        Ok(before) => (before, String::new()),
        Err(why) => (Vec::new(), why),
    };
    let gone = gone_from(before, &job.files);
    if !staged.is_empty() || !gone.is_empty() {
        if let Some(by) = job_in(home, v, &job.id, &|at| at == top.0) {
            return Err(still_in_use(&by));
        }
    }
    let files: BTreeSet<String> = job.files.iter().map(|e| e.path.clone()).collect();
    let keep = |files: &BTreeSet<String>| {
        if not_deleted.is_empty() {
            keep_last(home, &v.box_name, top, files);
        }
    };
    // Both until it is done, so what a stop part way leaves is known to have been sent.
    keep(&files.iter().chain(&gone).cloned().collect());
    let deleted = jobfiles::delete(root, &gone);
    staged
        .place(root, &job.files)
        .map_err(|e| (422, format!("its files were refused: {e}")))?;
    if let Some(path) = jobfiles::lacking(root, &job.files).first() {
        return Err((
            409,
            format!("its checkout there changed while its files were on their way ({path})"),
        ));
    }
    keep(&files);
    Ok((deleted, not_deleted))
}

/// What `before` has and `files` do not.
fn gone_from(before: Vec<String>, files: &[Entry]) -> Vec<String> {
    let now: BTreeSet<&str> = files.iter().map(|e| e.path.as_str()).collect();
    let mut gone = before;
    gone.retain(|p| !now.contains(p.as_str()));
    gone
}

/// Remove the worktrees the box that sent a job no longer has, with their build output: nothing
/// else would, and a lane's is as large as the checkout's. Only what a job was sent for is known here
/// and so removed, and never one a job is still in; what cannot be removed is tried again with the
/// next job.
fn remove_ended(home: &Path, v: &crate::repos::visiting::Visiting, box_dir: &Path, job: &SendJob) {
    let Ok(mut kept) = worktrees_of(home, &v.box_name) else {
        return;
    };
    let known = kept.len();
    for top in job.ended.iter().filter_map(|t| Checkout::new(t)) {
        let within = |at: &str| Path::new(at).starts_with(&top.0);
        if !kept.contains_key(&top.0)
            || within(&job.top)
            || job_in(home, v, &job.id, &within).is_some()
        {
            continue;
        }
        let Some((above, name)) = top.0.rsplit_once('/') else {
            continue;
        };
        let removed = Checkout(above.to_string())
            .open(box_dir, false)
            .and_then(|above| above.remove_tree(name));
        match removed {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => eprintln!(
                "skein: {}'s worktree {} could not be removed: {e}",
                v.box_name, top.0
            ),
            _ => {
                kept.remove(&top.0);
            }
        }
    }
    if kept.len() != known {
        let _ = crate::jobs::write_json(&worktree_files(home, &v.box_name), &kept);
    }
}

/// The folder of the visiting box's checkout a job runs in: the one it was started in, `cwd` below
/// the top of the sending box's checkout. `root` is that checkout, held open, and `at` its path.
/// Refused when that folder is not there, so the job runs on the sending machine instead of in
/// another folder (SKEIN-2142): only the files git lists cross, and a folder with none of them stays
/// behind.
fn folder_of(root: &Beneath, at: &Path, cwd: &str) -> Result<PathBuf, Refused> {
    if cwd.is_empty() {
        return Ok(at.to_path_buf());
    }
    let below = cwd
        .split('/')
        .try_fold(None::<Beneath>, |above, name| match name {
            "." => None,
            _ => above
                .as_ref()
                .unwrap_or(root)
                .dir(name, false)
                .ok()
                .map(Some),
        });
    match below.is_some() {
        true => Ok(at.join(cwd)),
        false => Err((
            422,
            format!(
                "the folder it was started in, {cwd}, is not in its checkout there: only files git \
                 lists are sent, and it has none of them"
            ),
        )),
    }
}

/// Remove every visiting box the paired machine `fleet_id` has here, and its record: what goes
/// with its pairing (the design's "The visiting box", "removed with its pairing"). A box whose
/// teardown fails keeps its record, so it is still known and can be removed again. Answers what
/// could not be removed, each with why, a removed box's work-tracking token that is still live
/// among it; one line for them all when the records cannot be read.
pub fn forget_visiting(home: &Path, fleet_id: &str) -> Vec<String> {
    let mut kept = Vec::new();
    let boxes = match crate::repos::visiting::of_fleet(home, fleet_id) {
        Ok(boxes) => boxes,
        Err(why) => return vec![format!("its visiting boxes, if it has any here: {why}")],
    };
    for v in boxes {
        let removed = crate::util::Name::checked(&v.box_name).and_then(|name| {
            // Deleted by itself already, or never brought up: only its record is left.
            match crate::fleet::name_taken(&name) {
                Ok(false) => Ok(None),
                _ => crate::sandbox::destroy_box(&name),
            }
        });
        match removed {
            Ok(warning) => {
                if let Some(warning) = warning {
                    kept.push(format!("{} is gone, but {warning}", v.box_name));
                }
                let _ = std::fs::remove_file(last_files(home, &v.box_name));
                let _ = std::fs::remove_file(worktree_files(home, &v.box_name));
                let _ = std::fs::remove_dir_all(records(home).join(&v.box_name));
                if let Err(e) = crate::repos::visiting::forget(home, &v.box_name) {
                    kept.push(format!("{}: {e}", v.box_name));
                }
            }
            Err(e) => kept.push(format!("{}: {e}", v.box_name)),
        }
    }
    kept
}

/// Remove every visiting box here of a machine that is not paired with this one, as
/// [`forget_visiting`] does: one whose pairing the other machine ended, or a person who deleted the
/// record of the pairings, and any that a Forget could not remove or was stopped before. Answers which
/// went, or as the error what could not, or cannot be known: while either record cannot be read,
/// nothing is removed.
pub fn remove_unpaired(home: &Path) -> Result<Vec<String>, String> {
    // Before the pairings: one made since is then among them.
    let boxes = crate::repos::visiting::all_or_why(home)?;
    if boxes.is_empty() {
        return Ok(Vec::new());
    }
    let paired = crate::machine::pair::peers_or_why(home)?;
    let unpaired: BTreeSet<&String> = boxes
        .iter()
        .map(|v| &v.from_fleet)
        .filter(|fleet| !paired.iter().any(|p| p.fleet_id == **fleet))
        .collect();
    let kept: Vec<String> = unpaired
        .iter()
        .flat_map(|fleet| forget_visiting(home, fleet))
        .collect();
    let left = crate::repos::visiting::all_or_why(home)?;
    let gone = |v: &&crate::repos::visiting::Visiting| {
        unpaired.contains(&v.from_fleet) && !left.iter().any(|l| l.box_name == v.box_name)
    };
    let removed: Vec<String> = boxes
        .iter()
        .filter(gone)
        .map(|v| {
            format!(
                "removed {}, which ran jobs of {}: that machine is not paired with this one any more",
                v.box_name, v.from_machine
            )
        })
        .collect();
    match kept.is_empty() {
        true => Ok(removed),
        false => Err(kept
            .into_iter()
            .chain(removed)
            .collect::<Vec<_>>()
            .join("; ")),
    }
}

// ───────────────────────── output, status and stop (SKEIN-1744) ─────────────────────────

/// What the sending machine asks of a job it sent: its output past `from` bytes, or its stop.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Follow {
    pub from_box: String,
    pub id: String,
    #[serde(default)]
    pub from: u64,
}

/// How a job sent elsewhere ended, kept as `<id>.end` beside its output here: the status its
/// wrapper exits with, a line it says first, and the length its output ends at.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct End {
    pub exit: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    pub size: u64,
}

/// The visiting box of `peer`'s box `from_box`, if it has one here. Asking never makes one.
fn visiting_of(
    home: &Path,
    peer: &crate::machine::pair::Peer,
    from_box: &str,
) -> Result<crate::repos::visiting::Visiting, Refused> {
    crate::repos::visiting::of_fleet(home, &peer.fleet_id)
        .map_err(|why| (500, why))?
        .into_iter()
        .find(|v| v.from_box == from_box)
        .ok_or_else(|| (404, format!("{from_box} has sent no job here")))
}

/// Give job `id` up as never started, unless its wrapper has started: answers whether it is given
/// up, so its command never runs. Only one of the two can make `<id>.out`, and a wrapper that did
/// not make it runs nothing. A drop-box that is not there is given up too: the wrapper refuses to
/// run where its output cannot be kept.
pub fn give_up(drop: &Path, id: &str) -> Result<bool, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = match crate::boxfile::Dir::open(drop) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(format!("its drop-box could not be read: {e}")),
    };
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.path(format!("{id}.out")))
    {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(format!("it could not be given up: {e}")),
    }
}

/// A job `peer` sent here, as it is now, and its output past `ask.from`, at most [`OUTPUT_CHUNK`]
/// of it. Kept as read, for [`sweep`].
pub fn output(
    home: &Path,
    peer: &crate::machine::pair::Peer,
    ask: &Follow,
) -> Result<(FarJob, Vec<u8>), Refused> {
    if !crate::jobs::id_is_nameable(&ask.id) {
        return Err((400, "that is not a job's id".into()));
    }
    let v = visiting_of(home, peer, &ask.from_box)?;
    let _one = Held::within(
        &one_job(&peer.fleet_id, &ask.from_box, &ask.id),
        STOP_WAIT / 4,
    )
    .ok_or_else(|| (409, "the job is still arriving here".to_string()))?;
    let now = std::time::SystemTime::now();
    let mut job = FarJob::look(home, &v, &ask.id, now)?
        .ok_or_else(|| (404, format!("{} was not sent here", ask.id)))?;
    if unix(now).saturating_sub(job.read_at) >= 60 {
        job.read_at = unix(now);
        let _ = job.keep(home);
    }
    let bytes = read_output(&drop_of(&v), &ask.id, ask.from).map_err(|e| (500, e))?;
    if bytes.is_empty() && ask.from != job.size {
        // Its box took back what was read of it, so nothing more of it comes.
        if !job.over() {
            job.becomes(State::Lost, unix(now));
            let _ = job.keep(home);
        }
        job.size = ask.from;
    }
    Ok((job, bytes))
}

/// Job `id`'s output in the drop-box `drop`, past `from`: a file the box wrote, so it is read as
/// `boxfile` reads one. None when there is none.
pub fn read_output(drop: &Path, id: &str, from: u64) -> Result<Vec<u8>, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = match crate::boxfile::open(&drop.join(format!("{id}.out"))) {
        Ok((file, _)) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(unread(e)),
    };
    let mut bytes = Vec::new();
    file.seek(SeekFrom::Start(from)).map_err(unread)?;
    file.take(OUTPUT_CHUNK)
        .read_to_end(&mut bytes)
        .map_err(unread)?;
    Ok(bytes)
}

/// Whether the wrapper that made the output `file` has exited: it holds the file's lock until then.
/// A filesystem that keeps no locks cannot say so.
fn wrapper_gone(file: &std::fs::File) -> bool {
    crate::state::locks::try_take(file).unwrap_or(false)
}

/// The body of an answer to [`OUTPUT`]: the job's length in eight bytes, the job, the bytes.
pub fn output_reply(job: &FarJob, bytes: &[u8]) -> Vec<u8> {
    let job = serde_json::to_vec(job).unwrap_or_default();
    [&(job.len() as u64).to_be_bytes(), &job[..], bytes].concat()
}

/// [`output_reply`] read back; `None` when it is not one.
pub fn parse_output_reply(body: &[u8]) -> Option<(FarJob, Vec<u8>)> {
    let len = u64::from_be_bytes(body.get(..8)?.try_into().ok()?) as usize;
    let at = 8usize.checked_add(len)?;
    let job = serde_json::from_slice(body.get(8..at)?).ok()?;
    Some((job, body[at..].to_vec()))
}

/// Stop the job `peer` sent here, as this machine's own cockpit's Stop does: its wrapper says it
/// was stopped and exits [`STOPPED`], and that is what the sending machine reads next. A job whose
/// wrapper has not started is given up instead ([`give_up`]), and reads as never started; so is one
/// that has not arrived, which is then not run if it does. One on its way in is waited for.
pub fn stop(home: &Path, peer: &crate::machine::pair::Peer, ask: &Follow) -> Result<(), Refused> {
    if !crate::jobs::id_is_nameable(&ask.id) {
        return Err((400, "that is not a job's id".into()));
    }
    let v = visiting_of(home, peer, &ask.from_box)?;
    let _one = Held::within(&one_job(&peer.fleet_id, &ask.from_box, &ask.id), STOP_WAIT)
        .ok_or_else(|| (409, "the job is still arriving here".to_string()))?;
    let now = std::time::SystemTime::now();
    let mut job = match FarJob::look(home, &v, &ask.id, now)? {
        Some(job) if job.over() => return Ok(()),
        Some(job) => job,
        None => return FarJob::new(&v, &ask.id, State::GivenUp, unix(now)).keep(home),
    };
    if job.state == State::Starting && give_up(&drop_of(&v), &ask.id).map_err(|e| (500, e))? {
        job.becomes(State::GivenUp, unix(now));
        return job.keep(home);
    }
    crate::jobs::stop_from_cockpit(&v.box_name, &ask.id)
        .map(|_| ())
        .map_err(|why| (409, why))
}

/// What a follower watches here, and how often it asks.
pub struct Watch<'a> {
    /// Its wrapper is still in its box: somebody is reading.
    pub alive: &'a dyn Fn() -> bool,
    /// The owner stopped it here, or its wrapper was cancelled.
    pub stopped: &'a dyn Fn() -> bool,
    pub poll: Duration,
    pub lost_after: Duration,
}

/// Follow one job on the machine it was sent to: append its output to `<dir>/<id>.out` from where
/// that file ends, until it ends there, and then write `<id>.end`. A machine that has not answered
/// for a twelfth of `watch.lost_after`, 5 s, or has refused to, is noted as `<id>.quiet` until it
/// does ([`note_unheard`]). Tells the far machine to stop it once `watch.stopped` says so, which is checked before whether its wrapper is still here, so a wrapper
/// cancelled and gone still has its job stopped. Answers the end written, or `None` when its
/// wrapper left first: the next tick finds it gone, and the job is followed again as one to stop.
pub fn follow(dir: &Path, id: &str, far: &mut dyn Runner, watch: &Watch) -> Option<End> {
    use std::io::Write;
    let out = dir.join(format!("{id}.out"));
    let end_at = dir.join(format!("{id}.end"));
    if let Ok(t) = std::fs::read_to_string(&end_at) {
        return serde_json::from_str(&t).ok();
    }
    std::fs::create_dir_all(dir).ok()?;
    let mut offset = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    let finish = |exit: i32, said: Option<String>, size: u64| -> Option<End> {
        let end = End { exit, said, size };
        crate::jobs::write_json(&end_at, &end).ok()?;
        let _ = std::fs::remove_file(dir.join(format!("{id}{QUIET}")));
        Some(end)
    };
    let machine = &far.name().to_string();
    // Said while it goes unanswered, and since when, from before a restart of skein if need be.
    // The wait before the job is given up is of asking, so a restart begins that again.
    let quiet = dir.join(format!("{id}{QUIET}"));
    let mut heard = std::time::Instant::now();
    let mut stop_asked: Option<std::time::Instant> = None;
    let mut stop_told = false;
    loop {
        let stopping = (watch.stopped)();
        if stopping {
            let at = *stop_asked.get_or_insert_with(std::time::Instant::now);
            // A machine that already said nothing of the job for as long is not waited for again.
            let waited = at.elapsed().max(heard.elapsed());
            if !stop_told {
                match far.stop() {
                    Ok(()) => stop_told = true,
                    Err(why) if waited >= watch.lost_after => {
                        return finish(
                            STOPPED,
                            Some(format!(
                                "stopped here, but {machine} did not stop it ({why}); it may still \
                                 be running there, where Stop on {machine}'s own Heavy jobs ends it"
                            )),
                            offset,
                        )
                    }
                    Err(_) => {}
                }
            } else if waited >= watch.lost_after {
                return finish(
                    STOPPED,
                    Some(format!(
                        "stopped here; {machine} has not said the job ended, so it may still be \
                         running there"
                    )),
                    offset,
                );
            }
        } else if !(watch.alive)() {
            return None;
        }
        match far.output(offset) {
            Ok((job, bytes)) => {
                heard = std::time::Instant::now();
                let _ = std::fs::remove_file(&quiet);
                if !bytes.is_empty() {
                    let mut f = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&out)
                        .ok()?;
                    f.write_all(&bytes).ok()?;
                    offset += bytes.len() as u64;
                    continue;
                }
                if let (State::Ended(exit), true) = (job.state, offset >= job.size) {
                    return finish(exit, None, offset);
                }
                if job.state == State::GivenUp {
                    let (exit, said) = match stop_asked {
                        Some(_) => (
                            STOPPED,
                            format!(
                                "stopped here before it started on {machine}; it was not run there"
                            ),
                        ),
                        None => (
                            NOT_FOLLOWED,
                            format!("the job did not start on {machine}; it was not run there"),
                        ),
                    };
                    return finish(exit, Some(said), offset);
                }
                if job.state == State::Lost && offset >= job.size {
                    let gone = "its box or session there stopped, or it was killed";
                    let (exit, said) = match stop_asked {
                        Some(_) => (
                            STOPPED,
                            format!("stopped here, and it is not running on {machine} now: {gone}"),
                        ),
                        None => (
                            NOT_FOLLOWED,
                            format!(
                                "{machine} lost this job before it ended: {gone}. How far its \
                                 command got is not known"
                            ),
                        ),
                    };
                    return finish(exit, Some(said), offset);
                }
            }
            // Of a job being stopped, how the Stop went is what is said, above.
            Err(unheard) if !stopping && heard.elapsed() >= watch.lost_after => {
                let said = match unheard {
                    Unheard::Silent(_) => {
                        format!("lost touch with {machine}; the job may still be running there")
                    }
                    Unheard::Refused(why) => format!(
                        "{machine} refused to say how this job is: {why}. The job may still be \
                         running there"
                    ),
                };
                return finish(NOT_FOLLOWED, Some(said), offset);
            }
            Err(unheard) => {
                let for_now = heard.elapsed();
                if for_now >= watch.lost_after / 12 {
                    note_unheard(&quiet, dir, chrono::Utc::now() - for_now, &unheard);
                }
            }
        }
        std::thread::sleep(watch.poll);
    }
}

/// Note at `quiet`, in `dir`, that a job's machine has not said how it is `since` then, or since the
/// time noted already, and what it refused with if it refused: [`crate::jobs::remote::Quiet`].
fn note_unheard(quiet: &Path, dir: &Path, since: chrono::DateTime<chrono::Utc>, unheard: &Unheard) {
    let was = Quiet::read(quiet);
    let now = Quiet {
        since: match &was {
            Some(was) => was.since.clone(),
            None => since.to_rfc3339(),
        },
        why: match unheard {
            Unheard::Silent(_) => String::new(),
            Unheard::Refused(why) => why.clone(),
        },
    };
    if was.as_ref() != Some(&now) {
        let _ = crate::util::write_atomic(quiet, dir, now.text().as_bytes());
    }
}

/// Whether the owner stopped `job` here, its wrapper cancelled it, or its wrapper is gone, when nobody
/// can read what comes back and a rerun may be on its way: the queue says so, or, before
/// the tick has read it, the wrapper's own request does. An error naming the queue when it cannot
/// be read and the request does not say so: a Stop may stand in it, and this cannot tell.
fn stopped_here(places: &Places, job: &ToSend) -> Result<bool, String> {
    let queue = crate::jobs::read_queue(&places.queue);
    let stopped = |q: &crate::jobs::Queue| {
        q.jobs.iter().any(|j| {
            j.box_name == job.box_name && j.id == job.id && crate::jobs::remote::over_here(&j.state)
        })
    };
    let cancelled = crate::boxfile::read_in(
        &places.requests.join(&job.box_name),
        &format!("{}.json", job.id),
        crate::jobs::MAX_REQUEST_BYTES,
    )
    .ok()
    .and_then(|t| serde_json::from_str::<Request>(&t).ok())
    .is_some_and(|r| r.state == "cancelled");
    match cancelled {
        true => Ok(true),
        false => queue.map(|q| stopped(&q)),
    }
}

/// Follow one `sent` job, or one stopped or cancelled while it was ([`crate::jobs::remote::to_send`]),
/// with `far` standing for the machine it went to: told to stop when the queue or its request says
/// so ([`stopped_here`]), which a restart in between does not lose, since both are on disk. While
/// the queue cannot be read the job is followed on, which skein's log says once, and a Stop in it
/// is told as soon as it reads.
pub fn follow_job(
    places: &Places,
    job: &ToSend,
    far: &mut dyn Runner,
    poll: Duration,
    lost_after: Duration,
) -> Option<End> {
    let dir = remote_dir(places, &job.box_name);
    let alive = || crate::jobs::wrapper_alive(&places.cgroups, &job.box_name, job.pid, job.started);
    let said = std::cell::Cell::new(false);
    let machine = far.name().to_string();
    let stopped = || match stopped_here(places, job) {
        Ok(stopped) => {
            said.set(false);
            stopped
        }
        Err(why) => {
            if !said.replace(true) {
                eprintln!(
                    "skein: whether {}'s job {} on {machine} was stopped cannot be told, because \
                     the queue of heavy jobs cannot be read ({why}). It is followed on until it can",
                    job.box_name, job.id
                );
            }
            false
        }
    };
    follow(
        &dir,
        &job.id,
        far,
        &Watch {
            alive: &alive,
            stopped: &stopped,
            poll,
            lost_after,
        },
    )
}

/// [`follow_job`] on the machine `find` says it is on.
fn follow_live(places: &Places, find: &Find, job: &ToSend) {
    if let Some(mut runner) = find(job) {
        let poll = Duration::from_millis(500);
        follow_job(places, job, &mut *runner, poll, LOST_AFTER);
        return;
    }
    let dir = remote_dir(places, &job.box_name);
    let size = std::fs::metadata(dir.join(format!("{}.out", job.id))).map_or(0, |m| m.len());
    let end = End {
        exit: NOT_FOLLOWED,
        said: Some(format!(
            "{} is no longer paired with this machine; the job may still be running there",
            job.on
        )),
        size,
    };
    let _ = crate::jobs::write_json(&dir.join(format!("{}.end", job.id)), &end);
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .ok()
}

fn older_than(at: Option<std::time::SystemTime>, now: std::time::SystemTime, by: Duration) -> bool {
    at.and_then(|t| now.duration_since(t).ok())
        .is_some_and(|age| age >= by)
}

/// Tidy what jobs between machines leave, at `now`. On the machine that ran them: a job whose
/// output nobody asked for in [`UNREAD_STOP`] is stopped (asked once each [`UNREAD_STOP`]), and one
/// that was over [`KEEP_OUTPUT`] ago goes, record and output. On the machine that sent them: output
/// brought back [`KEEP_OUTPUT`] ago is removed.
pub fn sweep(home: &Path, places: &Places, now: std::time::SystemTime) {
    for v in crate::repos::visiting::all(home) {
        let (drop, kept) = (drop_of(&v), records(home).join(&v.box_name));
        let ids: BTreeSet<String> = [(&drop, ".out"), (&kept, ".json")]
            .into_iter()
            .flat_map(|(dir, end)| {
                let names = std::fs::read_dir(dir).into_iter().flatten().flatten();
                names.filter_map(move |n| {
                    Some(n.file_name().to_str()?.strip_suffix(end)?.to_string())
                })
            })
            .filter(|id| crate::jobs::id_is_nameable(id))
            .collect();
        for id in ids {
            let one = one_job(&v.from_fleet, &v.from_box, &id);
            let Some(_one) = Held::within(&one, Duration::ZERO) else {
                continue;
            };
            let Ok(Some(mut job)) = FarJob::look(home, &v, &id, now) else {
                continue;
            };
            let since = |at: u64| Duration::from_secs(unix(now).saturating_sub(at));
            if job.over() && since(job.at) >= KEEP_OUTPUT {
                for end in ["out", "exit"] {
                    let _ = std::fs::remove_file(drop.join(format!("{id}.{end}")));
                }
                let _ = std::fs::remove_file(record(home, &v.box_name, &id));
            } else if job.state == State::Running
                && since(job.read_at) >= UNREAD_STOP
                && crate::jobs::ask_owner_stop(places, &v.box_name, &id).is_ok()
            {
                job.read_at = unix(now);
                let _ = job.keep(home);
            }
        }
        let _ = std::fs::remove_dir(kept);
    }
    // What an earlier skein kept of these jobs, in files of their own.
    for old in ["visiting-sent", "visiting-read"] {
        let _ = std::fs::remove_dir_all(crate::state::home::machine(home).join(old));
    }
    // Files that arrived for a job and were left by a skein that stopped.
    let arrived = crate::state::home::machine(home).join("incoming");
    for b in std::fs::read_dir(&arrived).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(b.path()).into_iter().flatten().flatten() {
            if older_than(modified(&f.path()), now, KEEP_OUTPUT) {
                let _ = std::fs::remove_dir_all(f.path());
            }
        }
        let _ = std::fs::remove_dir(b.path());
    }
    for b in std::fs::read_dir(&places.states)
        .into_iter()
        .flatten()
        .flatten()
    {
        let dir = b.path().join("signals").join("remote");
        for f in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if older_than(modified(&f.path()), now, KEEP_OUTPUT) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
}

// ───────────────────────── the wait line's offer (SKEIN-1744) ─────────────────────────

/// A paired machine a waiting job here could be sent to now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    /// What `--on` takes: the name `pair::peers` gives it.
    pub name: String,
    /// What a waiting job could start with there.
    pub free: u32,
    /// Unix seconds: when it said so.
    pub heard_at: u64,
}

/// What a box reads to offer another machine: `signals/machines.json` beside its view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offers {
    /// RFC3339, when skein wrote it.
    pub at: String,
    pub machines: Vec<Offer>,
}

/// The paired machines a job here could go to at `now` (Unix seconds): taking jobs, of this
/// architecture and protocol, with cores free, and that answered this machine within
/// `look::FRESH_FOR`. One that only asks this machine is heard from and is not reached, so it is
/// not offered. The same checks a send makes, so a machine is never offered that the send would
/// refuse.
pub fn offerable(home: &Path, now: u64) -> Vec<Offer> {
    let fresh = crate::machine::look::FRESH_FOR.as_secs();
    crate::machine::pair::peers(home)
        .into_iter()
        .filter(|p| crate::machine::pair::reach_of(p).is_ok())
        .filter_map(|p| {
            let heard = crate::machine::look::heard(&p.fleet_id)?;
            let at = heard
                .answered_at
                .filter(|at| now.saturating_sub(*at) < fresh)?;
            let s = heard.status?;
            let ok = s.takes_jobs
                && s.arch == std::env::consts::ARCH
                && s.protocol == crate::machine::pair::PROTOCOL;
            let free = s.cores_free.filter(|f| ok && *f > 0)?;
            Some(Offer {
                name: p.name,
                free,
                heard_at: at,
            })
        })
        .collect()
}

/// Write each box's offer of `machines`, for a box whose repo lets its jobs leave (`Repo::
/// jobs_may_leave`), and remove it for every other box: a box never sees a machine offered that its
/// repo's switch would keep its job from. Only into a box state that has its `signals/` already.
pub fn write_offers(places: &Places, machines: &[Offer], at: chrono::DateTime<chrono::Utc>) {
    let said = Offers {
        at: at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        machines: machines.to_vec(),
    };
    for b in std::fs::read_dir(&places.states)
        .into_iter()
        .flatten()
        .flatten()
    {
        let Ok(name) = b.file_name().into_string() else {
            continue;
        };
        let signals = b.path().join("signals");
        let path = signals.join("machines.json");
        // The names are the box states skein made; `repo_for_box` only compares them.
        // While that cannot be told its offer stays as it was: the switch is asked again when a job
        // is sent ([`ready`]).
        let Ok(repo) = crate::repos::repo_for_box(&name) else {
            continue;
        };
        let leaves = !machines.is_empty() && repo.is_some_and(|r| r.jobs_may_leave);
        if leaves && signals.is_dir() {
            let _ = crate::jobs::write_json(&path, &said);
        } else {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// The wrapper's command line in the visiting box: the sending job's id, its output kept where
/// [`output`] reads it, this machine's own queue, the job's class and ask, and its command.
pub fn wrapper_argv(job: &SendJob) -> Vec<String> {
    let mut argv = vec![
        "python3".to_string(),
        format!("{}/bin/skein-job", crate::runtime::plugin_dir()),
        "run".to_string(),
        "--id".to_string(),
        job.id.clone(),
        "--keep-output".to_string(),
        "--class".to_string(),
        if CLASSES.contains(&job.class.as_str()) {
            job.class.clone()
        } else {
            "build".to_string()
        },
    ];
    if let Some(n) = job.cores.filter(|n| *n >= 1) {
        argv.extend(["--cores".to_string(), n.to_string()]);
        if let Some(m) = job.min.filter(|m| *m >= 1 && *m <= n) {
            argv.extend(["--min".to_string(), m.to_string()]);
        }
    }
    argv.push("--".to_string());
    argv.extend(job.argv.iter().cloned());
    argv
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::remote::tests::{file_request, pinned, places};

    /// Job `j-1` as it is told of from the drop-box `drop`, its window opened at `at`.
    fn told(drop: &Path, at: u64) -> FarJob {
        let mut job = FarJob {
            id: "j-1".into(),
            at,
            ..FarJob::default()
        };
        job.catch_up(drop, unix(std::time::SystemTime::now()))
            .unwrap();
        job
    }

    /// The machines paired with the skein at `home`, as skein-server finds them.
    fn live(home: &Path) -> impl Fn(&ToSend) -> Option<Box<dyn Runner>> + Send + Sync {
        let home = home.to_path_buf();
        move |job| runner_for(&home, job)
    }

    fn just_now() -> u64 {
        unix(std::time::SystemTime::now())
    }

    /// **A far job's output is read from any offset, it reads as ended only with its status file
    /// there, and what is answered of it survives the trip.** What would make it fail: the offset
    /// ignored (the same bytes sent twice), a job with no output yet read as over, or a reply whose
    /// job and bytes do not round-trip.
    #[test]
    fn a_far_jobs_output_is_read_by_offset_and_ends_with_its_status() {
        let dir = crate::testutil::tempdir();
        assert_eq!(told(&dir, just_now()).state, State::Starting);
        let wrapper = std::fs::File::create(dir.join("j-1.out")).unwrap();
        assert!(crate::state::locks::try_take(&wrapper).unwrap());
        std::fs::write(dir.join("j-1.out"), b"one\ntwo\n").unwrap();
        assert_eq!(read_output(&dir, "j-1", 4).unwrap(), b"two\n");
        let job = told(&dir, just_now());
        assert_eq!((job.state, job.size), (State::Running, 8));
        std::fs::write(dir.join("j-1.exit"), b"3\n").unwrap();
        let job = told(&dir, just_now());
        assert_eq!((job.state, job.size), (State::Ended(3), 8));
        let mut reply = output_reply(&job, b"two\n");
        let back = Some((job, b"two\n".to_vec()));
        assert_eq!(parse_output_reply(&reply), back);
        reply.truncate(12);
        assert_eq!(parse_output_reply(&reply), None);
    }

    /// A far machine played by the test: output handed out in `chunk`-sized pieces, an end once
    /// it is all out, and whether it answers at all.
    struct Played {
        output: Vec<u8>,
        chunk: usize,
        exit: Option<i32>,
        answers: bool,
        stops: u32,
    }

    impl Runner for Played {
        fn name(&self) -> &str {
            "mini-01"
        }
        fn start(&mut self, _: &Places, _: &ToSend, _: Result<Ready, String>) -> Outcome {
            unreachable!("it was sent already")
        }
        fn output(&mut self, from: u64) -> Result<(FarJob, Vec<u8>), Unheard> {
            if !self.answers {
                return Err("nothing answered".to_string().into());
            }
            let from = from as usize;
            let bytes = self.output[from.min(self.output.len())..]
                .iter()
                .take(self.chunk)
                .cloned()
                .collect::<Vec<u8>>();
            let job = FarJob {
                state: self.exit.map_or(State::Running, State::Ended),
                size: self.output.len() as u64,
                ..FarJob::default()
            };
            Ok((job, bytes))
        }
        fn stop(&mut self) -> Result<(), String> {
            self.stops += 1;
            self.exit = Some(STOPPED);
            self.output
                .extend_from_slice(b"skein-job: stopped by you\n");
            Ok(())
        }
    }

    fn watch<'a>(alive: &'a dyn Fn() -> bool, stopped: &'a dyn Fn() -> bool) -> Watch<'a> {
        Watch {
            alive,
            stopped,
            poll: Duration::from_millis(5),
            lost_after: Duration::from_millis(200),
        }
    }

    /// **The follower brings a far job's output back whole, piece by piece and from where its
    /// file already ends, then writes its end with the far status; a machine that stops answering
    /// ends it [`NOT_FOLLOWED`] with the design's sentence; the owner's stop here is told there
    /// once and its end comes back; and a wrapper gone with nothing stopped is followed no more.**
    /// What would make it fail: an end written before the last bytes (the `.out` short), output
    /// asked from 0 again after a restart (the first bytes twice), no limit on waiting for a silent
    /// machine (the test never returns), the stop not told or told on every ask (`stops` not 1), or
    /// the stop checked after the wrapper's absence (a cancelled job left running there).
    #[test]
    fn the_follower_brings_output_and_status_back_and_tells_a_stop_once() {
        let dir = crate::testutil::tempdir();
        let yes = || true;
        let no = || false;
        let mut far = Played {
            output: b"line one\nline two\nlast".to_vec(),
            chunk: 4,
            exit: Some(5),
            answers: true,
            stops: 0,
        };
        std::fs::write(dir.join("j-1.out"), b"line").unwrap();
        let end = follow(&dir, "j-1", &mut far, &watch(&yes, &no)).unwrap();
        assert_eq!(
            std::fs::read(dir.join("j-1.out")).unwrap(),
            far.output,
            "the output did not come back whole, once"
        );
        assert_eq!(
            end,
            End {
                exit: 5,
                said: None,
                size: far.output.len() as u64
            }
        );
        let kept: End =
            serde_json::from_str(&std::fs::read_to_string(dir.join("j-1.end")).unwrap()).unwrap();
        assert_eq!(kept, end);

        let mut silent = Played {
            output: vec![],
            chunk: 4,
            exit: None,
            answers: false,
            stops: 0,
        };
        let end = follow(&dir, "j-2", &mut silent, &watch(&yes, &no)).unwrap();
        assert_eq!(end.exit, NOT_FOLLOWED);
        assert_eq!(
            end.said.as_deref(),
            Some("lost touch with mini-01; the job may still be running there")
        );

        let mut running = Played {
            output: b"x\n".to_vec(),
            chunk: 64,
            exit: None,
            answers: true,
            stops: 0,
        };
        // Its wrapper cancelled and already gone: the stop is still told.
        let end = follow(&dir, "j-3", &mut running, &watch(&no, &yes)).unwrap();
        assert_eq!((end.exit, running.stops), (STOPPED, 1));
        assert!(std::fs::read_to_string(dir.join("j-3.out"))
            .unwrap()
            .ends_with("stopped by you\n"));

        let mut unread = Played {
            output: vec![],
            chunk: 4,
            exit: None,
            answers: true,
            stops: 0,
        };
        assert_eq!(follow(&dir, "j-4", &mut unread, &watch(&no, &no)), None);
        assert!(!dir.join("j-4.end").exists());
    }

    /// **A job whose wrapper never started there ends here, once [`START_WITHIN`] has passed since
    /// its window opened, with the sentence saying it was not run, and the far side has given it up
    /// so a wrapper starting late does not run it** (SKEIN-1830). The far side is the real one,
    /// [`FarJob::catch_up`] over a drop-box with no `<id>.out`. What would make it fail: a job given
    /// up never (the follower asks until the stand-in stops answering, and ends "lost touch"), or
    /// read as not started without `<id>.out` made (a late wrapper would make it, and run what the
    /// sending side said did not run).
    #[test]
    fn a_job_whose_wrapper_never_started_there_ends_here_saying_it_was_not_run() {
        struct NeverStarted {
            drop: PathBuf,
            job: FarJob,
            asks: u32,
        }
        impl Runner for NeverStarted {
            fn name(&self) -> &str {
                "mini-01"
            }
            fn start(&mut self, _: &Places, _: &ToSend, _: Result<Ready, String>) -> Outcome {
                unreachable!("it was sent already")
            }
            fn output(&mut self, from: u64) -> Result<(FarJob, Vec<u8>), Unheard> {
                self.asks += 1;
                if self.asks > 200 {
                    return Err("the stand-in stopped answering".to_string().into());
                }
                assert_eq!(from, 0);
                self.job.catch_up(&self.drop, just_now())?;
                Ok((self.job.clone(), Vec::new()))
            }
            fn stop(&mut self) -> Result<(), String> {
                Err("not asked".into())
            }
        }
        let (drop, back) = (crate::testutil::tempdir(), crate::testutil::tempdir());
        let mut far = NeverStarted {
            drop: drop.to_path_buf(),
            job: FarJob {
                id: "j-1".into(),
                at: just_now() - START_WITHIN.as_secs() - 1,
                ..FarJob::default()
            },
            asks: 0,
        };
        let (yes, no) = (|| true, || false);
        let end = follow(&back, "j-1", &mut far, &watch(&yes, &no)).unwrap();
        assert_eq!(
            (end.exit, end.said.as_deref()),
            (
                NOT_FOLLOWED,
                Some("the job did not start on mini-01; it was not run there")
            )
        );
        assert!(
            drop.join("j-1.out").exists(),
            "read as not started, but a late wrapper would still run it"
        );
    }

    /// **A Stop asked of a `sent` job before skein-server restarted is still told to the far
    /// machine after it**: the queue on disk holds the job `stopped` with its `sent`, which is the
    /// whole of what a restarted server has, and resuming from it follows the job and tells the
    /// stop once (SKEIN-1830). What would make it fail: resuming only the jobs still `sent`, as it
    /// did (nothing followed, `stops` 0), or the follower not reading the stop from the queue.
    #[test]
    fn a_stop_asked_before_a_restart_is_told_to_the_far_machine_after_it() {
        let (_g, _env, home) = pinned();
        let places = places(&home);
        let mut queue = crate::jobs::Queue::default();
        queue.jobs.push(crate::jobs::Job {
            id: "j-1".into(),
            box_name: "web-main".into(),
            on: "mini-01".into(),
            pid: 1,
            started: None,
            state: "stopped".into(),
            sent: Some(crate::jobs::remote::Sent {
                machine: "mini-01".into(),
                ..Default::default()
            }),
            ..Default::default()
        });
        crate::jobs::write_json(&places.queue, &queue).unwrap();
        // The restarted server: only what is on disk.
        let resumed =
            crate::jobs::remote::to_send(&crate::jobs::read_queue(&places.queue).unwrap());
        let mut far = Played {
            output: b"x\n".to_vec(),
            chunk: 64,
            exit: None,
            answers: true,
            stops: 0,
        };
        let ends: Vec<_> = resumed
            .iter()
            .filter(|j| j.follow)
            .map(|j| {
                follow_job(
                    &places,
                    j,
                    &mut far,
                    Duration::from_millis(5),
                    Duration::from_millis(200),
                )
            })
            .collect();
        assert_eq!(far.stops, 1, "the stop was not told after the restart");
        assert_eq!(
            ends.into_iter()
                .flatten()
                .map(|e| e.exit)
                .collect::<Vec<_>>(),
            vec![STOPPED]
        );
    }

    /// **A visiting box removed with its pairing says that its token is still live**: the
    /// destroy's own warning is in what the forget answers, which the Fleet page shows, and the
    /// box's record is gone all the same.
    ///
    /// What would make it fail: `forget_visiting` dropping what `destroy_box` answers (nothing is
    /// said).
    #[test]
    fn a_visiting_boxs_token_that_could_not_be_revoked_is_said_when_its_machine_is_forgotten() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let _warden = crate::testutil::no_warden();
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let v = crate::repos::visiting::ensure(&home, "f1ee7abc", "m3-max", "web", "web-amber")
            .unwrap();
        crate::testutil::placed(&v.box_name);
        // Minted at a connection skein no longer has, so nothing can revoke it.
        let minted = crate::state::boxes::root(&home)
            .join(&v.box_name)
            .join("tracking-minted");
        std::fs::create_dir_all(minted.parent().unwrap()).unwrap();
        std::fs::write(&minted, "vanished").unwrap();
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);

        let said = forget_visiting(&home, "f1ee7abc");
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].starts_with(&format!(
                "{} is gone, but its work-tracking token could not be revoked (",
                v.box_name
            )) && said[0].contains("vanished"),
            "{said:?}"
        );
        assert_eq!(
            crate::repos::visiting::of_fleet(&home, "f1ee7abc"),
            Ok(vec![])
        );
    }

    /// **A visiting box that could not be removed with its pairing is removed by its own Delete, and
    /// what is left of it goes when its machine is forgotten again** (SKEIN-2065), after pairing
    /// anew. The same is so of one deleted by itself while its machine was paired.
    ///
    /// What would make it fail: `forget_visiting` asking `destroy_box` for a box that is not there
    /// (it says the box could not be removed, for ever, and keeps its record), or dropping the
    /// record of one it could not remove.
    #[test]
    fn a_visiting_box_deleted_by_itself_leaves_nothing_a_forget_cannot_clear() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let _warden = crate::testutil::no_warden();
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let v = crate::repos::visiting::ensure(&home, "f1ee7abc", "m3-max", "web", "web-amber")
            .unwrap();
        crate::testutil::placed(&v.box_name);
        let refusing = crate::place::seam::install(Box::new(|_: &[String]| {
            Some(vec!["sh".into(), "-c".into(), "exit 1".into()])
        }));
        assert_eq!(forget_visiting(&home, "f1ee7abc").len(), 1);
        assert!(crate::place::shared_record(&v.box_name).is_some());
        assert_eq!(
            crate::repos::visiting::of_fleet(&home, "f1ee7abc"),
            Ok(vec![v.clone()])
        );
        drop(refusing);

        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);
        let name = crate::util::Name::new(&v.box_name).unwrap();
        assert_eq!(crate::sandbox::destroy_box(&name), Ok(None));
        assert!(crate::place::shared_record(&v.box_name).is_none());
        assert_eq!(forget_visiting(&home, "f1ee7abc"), Vec::<String>::new());
        assert_eq!(
            crate::repos::visiting::of_fleet(&home, "f1ee7abc"),
            Ok(vec![])
        );
    }

    /// **A visiting box that is being started is named when its machine is forgotten, and the others
    /// go all the same** (SKEIN-2065).
    ///
    /// What would make it fail: `forget_visiting` waiting for as long as the box is held, or
    /// stopping at the one that was refused.
    #[test]
    fn a_visiting_box_being_started_is_named_and_the_others_are_removed() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let _warden = crate::testutil::no_warden();
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);
        let [busy, idle] = ["web-amber", "web-blue"].map(|from| {
            let v =
                crate::repos::visiting::ensure(&home, "f1ee7abc", "m3-max", "web", from).unwrap();
            crate::testutil::placed(&v.box_name);
            v
        });
        let name = crate::util::Name::new(&busy.box_name).unwrap();
        let _held = crate::fleet::hold_start(&name, &mut |_| {}).expect("the hold");
        let forgetting = std::thread::spawn({
            let home = home.to_path_buf();
            move || forget_visiting(&home, "f1ee7abc")
        });
        let until = std::time::Instant::now() + Duration::from_secs(30);
        while !forgetting.is_finished() {
            assert!(
                std::time::Instant::now() < until,
                "it waits for as long as the start"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let said = forgetting.join().unwrap();
        assert!(
            said.len() == 1 && said[0].starts_with(&format!("{0}: {0} is already", busy.box_name)),
            "{said:?}"
        );
        assert!(crate::place::shared_record(&idle.box_name).is_none());
        assert_eq!(
            crate::repos::visiting::of_fleet(&home, "f1ee7abc"),
            Ok(vec![busy])
        );
    }

    /// **A job that arrives while its visiting box is being deleted waits** (SKEIN-2065), and then
    /// looks at whether it is still one.
    ///
    /// What would make it fail: `start_visiting_box` not taking `fleet::hold_start`, or reading the
    /// box's record before it has it (it goes on to the sandbox).
    #[test]
    fn a_job_for_a_visiting_box_being_deleted_waits_for_the_delete() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::DELETE]);
        let v = crate::repos::visiting::ensure(&home, "f1ee7abc", "m3-max", "web", "web-amber")
            .unwrap();
        let name = crate::util::Name::new(&v.box_name).unwrap();
        let held = crate::fleet::hold_start(&name, &mut |_| {}).expect("the hold");
        let job = std::thread::spawn({
            let v = v.clone();
            move || crate::fleet::start_visiting_box(&v)
        });
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!job.is_finished(), "it did not wait: {:?}", job.join());
        crate::repos::visiting::forget(&home, &v.box_name).unwrap();
        drop(held);
        assert_eq!(
            job.join().unwrap(),
            Err(format!("{} is not a visiting box skein made", v.box_name))
        );
    }

    /// **A queue that cannot be read is not one that says the job runs on** (SKEIN-2044): whether
    /// the owner stopped it is then an error naming the file, while a wrapper's own cancel is still
    /// read from its request.
    ///
    /// What would make it fail: the queue read as empty while it cannot be read. Watched: with
    /// `read_queue(…).unwrap_or_default()` in `stopped_here`, it answered `Ok(false)`.
    #[test]
    fn a_queue_that_cannot_be_read_does_not_say_a_job_was_not_stopped() {
        let (_g, _env, home) = pinned();
        let places = places(&home);
        let job = ToSend {
            box_name: "web-main".into(),
            id: "j-1".into(),
            on: "mini-01".into(),
            pid: 1,
            started: None,
            follow: true,
        };
        assert_eq!(stopped_here(&places, &job), Ok(false), "no queue yet");
        std::fs::create_dir_all(places.queue.parent().unwrap()).unwrap();
        std::fs::write(&places.queue, "{\"jobs\": [").unwrap();
        let why = stopped_here(&places, &job).expect_err("read as not stopped");
        assert!(why.contains(&places.queue.display().to_string()), "{why}");

        let drop = places.requests.join("web-main");
        std::fs::create_dir_all(&drop).unwrap();
        let request = serde_json::json!({"id": "j-1", "state": "cancelled"});
        crate::jobs::write_json(&drop.join("j-1.json"), &request).unwrap();
        assert_eq!(stopped_here(&places, &job), Ok(true));
    }

    /// **On the machine that ran it, a job whose output nobody read for [`UNREAD_STOP`] is asked to
    /// stop, and an ended job goes after [`KEEP_OUTPUT`]; on the machine that sent it,
    /// output brought back that long ago goes.** What would make it fail: the unread rule reading
    /// anything but when it was last read (a job read a minute ago stopped), the stop not asked of the
    /// queue, or output kept for ever on either side.
    #[test]
    fn the_sweep_stops_an_unread_job_and_removes_old_output() {
        let (_g, _env, home) = pinned();
        let places = places(&home);
        let v = crate::repos::visiting::ensure(&home, "f1ee7abc-1", "m3-max", "synapse", "amber")
            .unwrap();
        let drop = places.requests.join(&v.box_name);
        std::fs::create_dir_all(&drop).unwrap();
        file_request(&places, &v.box_name, "j-run");
        file_request(&places, &v.box_name, "j-read");
        let mut queue = crate::jobs::Queue::default();
        crate::jobs::merge(
            &mut queue,
            &crate::jobs::read_requests(&places.requests),
            &|_, _, _| true,
            &|b| b.to_string(),
            chrono::Utc::now(),
        );
        crate::jobs::write_json(&places.queue, &queue).unwrap();
        let now = std::time::SystemTime::now();
        let long_ago = now - Duration::from_secs(2 * 3600);
        // Each with its wrapper still there, holding its output's lock; `j-lost`'s is gone.
        let running = ["j-run", "j-read", "j-lost"].map(|id| {
            let f = std::fs::File::create(drop.join(format!("{id}.out"))).unwrap();
            f.set_modified(long_ago).unwrap();
            assert!(id == "j-lost" || crate::state::locks::try_take(&f).unwrap());
            f
        });
        // j-read's output was asked for just now; j-run's not since its window opened, long ago.
        for (id, read) in [("j-run", long_ago), ("j-read", now), ("j-lost", long_ago)] {
            let job = FarJob {
                read_at: unix(read),
                ..FarJob::new(&v, id, State::Starting, unix(long_ago))
            };
            job.keep(&home).unwrap();
        }
        std::fs::write(drop.join("j-old.out"), b"").unwrap();
        std::fs::write(drop.join("j-old.exit"), b"0").unwrap();
        let back = crate::jobs::remote::remote_dir(&places, "web-main");
        std::fs::create_dir_all(&back).unwrap();
        std::fs::write(back.join("j-9.out"), b"x").unwrap();
        sweep(&home, &places, now);
        let stops = crate::jobs::read_stops(&crate::jobs::stops_dir(&places));
        assert!(
            stops.contains(&(v.box_name.clone(), "j-run".to_string())),
            "a job nobody read for two hours was not stopped: {stops:?}"
        );
        assert!(
            !stops.contains(&(v.box_name.clone(), "j-read".to_string())),
            "a job read a moment ago was stopped"
        );
        assert!(
            !stops.contains(&(v.box_name.clone(), "j-lost".to_string())),
            "a job whose wrapper is gone was asked to stop"
        );
        assert!(drop.join("j-old.out").exists() && back.join("j-9.out").exists());
        assert!(drop.join("j-lost.out").exists());
        // Past a day: old output goes on both sides, and a running job's stays.
        sweep(&home, &places, now + KEEP_OUTPUT + Duration::from_secs(1));
        assert!(!drop.join("j-old.out").exists() && !drop.join("j-old.exit").exists());
        assert!(
            drop.join("j-run.out").exists(),
            "a running job's output went"
        );
        assert!(record(&home, &v.box_name, "j-run").exists());
        assert!(!record(&home, &v.box_name, "j-old").exists());
        assert!(!drop.join("j-lost.out").exists() && !back.join("j-9.out").exists());
        std::mem::drop(running);
    }

    /// **A job whose wrapper is gone there with no status ends here saying that machine lost it,
    /// with the output it had; stopped from here, it ends as stopped.** The far side is the real
    /// one, [`told`] over a drop-box. What would make it fail: `Lost` not said while
    /// the lock is free (the stand-in stops answering, and it ends "lost touch … may still be
    /// running there"), or said while the wrapper still holds it.
    #[test]
    fn a_job_lost_by_the_machine_that_ran_it_ends_here_saying_so() {
        struct There {
            drop: PathBuf,
            asks: u32,
        }
        impl Runner for There {
            fn name(&self) -> &str {
                "mini-01"
            }
            fn start(&mut self, _: &Places, _: &ToSend, _: Result<Ready, String>) -> Outcome {
                unreachable!("it was sent already")
            }
            fn output(&mut self, from: u64) -> Result<(FarJob, Vec<u8>), Unheard> {
                self.asks += 1;
                match self.asks > 50 {
                    true => Err("the stand-in stopped answering".to_string().into()),
                    false => {
                        let bytes = read_output(&self.drop, "j-1", from)?;
                        Ok((told(&self.drop, just_now()), bytes))
                    }
                }
            }
            fn stop(&mut self) -> Result<(), String> {
                Ok(())
            }
        }
        let drop = crate::testutil::tempdir();
        let wrapper = std::fs::File::create(drop.join("j-1.out")).unwrap();
        std::fs::write(drop.join("j-1.out"), b"half way\n").unwrap();
        assert!(crate::state::locks::try_take(&wrapper).unwrap());
        let state = told(&drop, just_now()).state;
        assert_eq!(state, State::Running, "lost while its wrapper runs");
        std::mem::drop(wrapper);

        let ended = |stopped: &dyn Fn() -> bool| {
            let back = crate::testutil::tempdir();
            let mut there = There {
                drop: drop.to_path_buf(),
                asks: 0,
            };
            let end = follow(&back, "j-1", &mut there, &watch(&|| true, stopped));
            assert_eq!(
                std::fs::read(back.join("j-1.out")).unwrap(),
                b"half way\n",
                "its output did not come back"
            );
            let end = end.unwrap();
            (end.exit, end.said.unwrap())
        };
        let (exit, said) = ended(&|| false);
        assert_eq!(exit, NOT_FOLLOWED);
        assert!(
            said.starts_with("mini-01 lost this job before it ended: "),
            "{said}"
        );
        let (exit, said) = ended(&|| true);
        assert_eq!(exit, STOPPED);
        assert!(said.contains("it is not running on mini-01 now"), "{said}");
    }

    /// **A machine heard from that this one has no address for is not offered**, and one it has an
    /// address for is. What would make it fail: `offerable` not asking `reach_of` (both are
    /// offered, and a job sent to the first cannot be).
    #[test]
    fn a_machine_with_no_address_here_is_not_offered() {
        let (_g, _env, home) = pinned();
        let peer = |fleet: &str, address: Option<&str>| crate::machine::pair::Peer {
            fleet_id: fleet.into(),
            name: fleet.into(),
            address: address.map(str::to_string),
            first_address: None,
            paired_at: 0,
            fingerprint: "ab".repeat(32),
            ssh: None,
            earlier_names: Vec::new(),
        };
        let peers = [
            peer("offer-joined-here", None),
            peer("offer-reached", Some("127.0.0.1:1")),
        ];
        let path = crate::state::home::machine(&home).join("peers.json");
        crate::jobs::write_json(&path, &peers).unwrap();
        for p in &peers {
            let status = crate::machine::pair::Hello {
                fleet_id: p.fleet_id.clone(),
                machine: p.name.clone(),
                protocol: crate::machine::pair::PROTOCOL,
                arch: std::env::consts::ARCH.into(),
                cores: 8,
                cores_free: Some(6),
                holds_repos: true,
                takes_jobs: true,
                ..Default::default()
            };
            crate::machine::look::heard_from(
                &home,
                &p.fleet_id,
                status,
                crate::machine::look::Came::Answered,
                100,
            );
        }
        let offered: Vec<String> = offerable(&home, 101).into_iter().map(|o| o.name).collect();
        for p in &peers {
            crate::machine::look::drop_heard(&p.fleet_id);
        }
        assert_eq!(offered, ["offer-reached"]);
    }

    /// **A box whose repo lets its jobs leave is told the machines it may offer; every other box
    /// has the file removed, and with no machine to offer nobody has it.** What would make it
    /// fail: the repo's switch not read (the `stays` box offered a machine its send would refuse),
    /// or a stale file left behind once the switch is off.
    #[test]
    fn only_a_box_whose_repo_lets_jobs_leave_is_offered_a_machine() {
        let (_g, _env, home) = pinned();
        let places = places(&home);
        crate::repos::save_repos(&[
            crate::repos::Repo {
                id: "leaves".into(),
                jobs_may_leave: true,
                ..Default::default()
            },
            crate::repos::Repo {
                id: "stays".into(),
                ..Default::default()
            },
        ])
        .unwrap();
        for b in ["leaves-one", "stays-one"] {
            std::fs::create_dir_all(places.states.join(b).join("signals")).unwrap();
            std::fs::write(places.states.join(b).join("signals/machines.json"), b"{}").unwrap();
        }
        let offered = places.states.join("leaves-one/signals/machines.json");
        let kept = places.states.join("stays-one/signals/machines.json");
        let m = Offer {
            name: "mini-01".into(),
            free: 6,
            heard_at: 1,
        };
        write_offers(&places, std::slice::from_ref(&m), chrono::Utc::now());
        let said: Offers =
            serde_json::from_str(&std::fs::read_to_string(&offered).unwrap()).unwrap();
        assert_eq!(said.machines, vec![m]);
        assert!(
            !kept.exists(),
            "a box whose repo keeps its jobs was offered a machine"
        );
        write_offers(&places, &[], chrono::Utc::now());
        assert!(!offered.exists(), "an offer outlived every machine");
    }

    /// **A job asked onto another machine runs here, saying why, when its repo's switch is off or
    /// the machine is not paired, and nothing is asked of any machine first.** What would make it
    /// fail: the switch read as on when the repo says nothing (a repo's jobs leave without its
    /// owner's word), or a send attempted to a machine that never paired.
    #[test]
    fn a_job_stays_here_when_its_repo_says_no_or_the_machine_is_not_paired() {
        let (_g, _env, home) = pinned();
        let places = places(&home);
        let repo = crate::repos::Repo {
            id: "demo".into(),
            ..Default::default()
        };
        crate::repos::save_repos(std::slice::from_ref(&repo)).unwrap();
        let job = ToSend {
            box_name: "demo-one".into(),
            id: "j-1".into(),
            on: "mini-01".into(),
            pid: 1,
            started: None,
            follow: false,
        };
        file_request(&places, "demo-one", "j-1");
        assert_eq!(
            send(&places, &live(&home), &job),
            Outcome::Here(
                "jobs of demo may not leave this machine (its page has the switch); running here"
                    .into()
            )
        );
        crate::repos::save_repos(&[crate::repos::Repo {
            jobs_may_leave: true,
            ..repo
        }])
        .unwrap();
        file_request(&places, "demo-one", "j-1");
        assert_eq!(
            send(&places, &live(&home), &job),
            Outcome::Here("mini-01 is not a machine this one is paired with; running here".into())
        );
    }

    /// The far machine's answer refuses a job that machine would not take, or could not run.
    /// What would make it fail: comparing anything but the architecture the machine reports, or
    /// sending to a machine that just said it takes no jobs.
    #[test]
    fn a_machine_that_takes_no_jobs_or_is_another_architecture_is_not_sent_one() {
        let answer = |takes_jobs: bool, arch: &str| OfferAnswer {
            machine: "mini-01".into(),
            arch: arch.into(),
            takes_jobs,
            lacking: vec![],
            worktrees: vec![],
            job: None,
        };
        assert_eq!(
            refuses("mini-01", &answer(true, "aarch64"), "aarch64"),
            None
        );
        assert_eq!(
            refuses("mini-01", &answer(true, "x86_64"), "aarch64").as_deref(),
            Some("mini-01 is x86_64 and this box is aarch64")
        );
        assert_eq!(
            refuses("mini-01", &answer(false, "aarch64"), "aarch64").as_deref(),
            Some("mini-01 does not take jobs from other machines now")
        );
    }

    /// **A machine refuses an offer whose missing files would not fit on the disk its visiting box
    /// keeps them on, saying how much is free and how much they need, so the job runs at home; a
    /// job whose files fit is offered as before** (SKEIN-1798). The disk is pinned to 1 MiB free
    /// (`SKEIN_TEST_DISK`). What would make it fail: the check left out (the 2 MiB job is taken and
    /// its unpack fills the disk), the files the machine already has counted too, or `>=` read as
    /// room to spare.
    #[test]
    fn an_offer_whose_files_will_not_fit_on_the_disk_there_is_refused() {
        let (_g, mut env, home) = pinned();
        env.set(crate::util::TEST_DISK, "100 99 1");
        std::fs::write(crate::state::home::config(&home), r#"{"takes_jobs":true}"#).unwrap();
        let peer = crate::machine::pair::Peer {
            fleet_id: "f1ee7abc-1".into(),
            name: "m3-max".into(),
            address: None,
            first_address: None,
            paired_at: 0,
            fingerprint: "ab".repeat(32),
            ssh: None,
            earlier_names: Vec::new(),
        };
        let ask = |size: u64| OfferAsk {
            id: format!("j-{size}"),
            from_box: "synapse-amber".into(),
            from_repo: "synapse".into(),
            top: the_tree(),
            files: vec![Entry {
                path: "big.bin".into(),
                size,
                mtime: 1,
                nanos: 0,
                mode: 0o644,
                link: None,
            }],
        };
        let (status, said) = offer(&home, &peer, &ask(2 << 20)).unwrap_err();
        assert_eq!(status, 507);
        assert!(
            said.ends_with(
                "has 1.0 MB free where its visiting box keeps files, and this job's \
                            files need 2.0 MB"
            ),
            "{said}"
        );
        assert_eq!(
            offer(&home, &peer, &ask(4096)).unwrap().lacking,
            ["big.bin"]
        );
        assert!(
            no_room("mini-01", &home, 1 << 20).is_some(),
            "exactly full is not room"
        );
    }

    /// **A machine whose "Takes jobs from other machines" is off refuses an offer with the
    /// design's sentence, and one whose switch is on answers with its architecture and lacks
    /// every file of a box that never sent it a job.** What would make it fail: `offer` not
    /// reading the switch, or answering a status other than this machine's.
    #[test]
    fn an_offer_reads_this_machines_switch_and_says_what_it_lacks() {
        let (_g, _env, home) = pinned();
        let peer = crate::machine::pair::Peer {
            fleet_id: "f1ee7abc-1".into(),
            name: "m3-max".into(),
            address: None,
            first_address: None,
            paired_at: 0,
            fingerprint: "ab".repeat(32),
            ssh: None,
            earlier_names: Vec::new(),
        };
        let ask = OfferAsk {
            id: "j-1".into(),
            from_box: "synapse-amber".into(),
            from_repo: "synapse".into(),
            top: the_tree(),
            files: vec![Entry {
                path: "Cargo.toml".into(),
                size: 1,
                mtime: 1,
                nanos: 0,
                mode: 0o644,
                link: None,
            }],
        };
        let (status, said) = offer(&home, &peer, &ask).unwrap_err();
        assert_eq!(status, 503);
        assert!(
            said.ends_with("does not take jobs from other machines now"),
            "{said}"
        );
        std::fs::write(crate::state::home::config(&home), r#"{"takes_jobs":true}"#).unwrap();
        let answer = offer(&home, &peer, &ask).unwrap();
        assert_eq!(answer.arch, std::env::consts::ARCH);
        assert_eq!(answer.lacking, ["Cargo.toml"]);
        assert!(
            crate::repos::visiting::for_box("visiting-f1ee7abc-synapse-amber")
                .unwrap()
                .is_some()
        );
    }

    /// A box `demo-one` with a checkout of one file, a job of it asked onto `mini-01`, and leave for
    /// it to go.
    fn one_to_send(home: &Path) -> (Places, ToSend) {
        let places = places(home);
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "demo".into(),
            jobs_may_leave: true,
            ..Default::default()
        }])
        .unwrap();
        let name = crate::util::Name::new("demo-one").unwrap();
        let tree = PathBuf::from(format!("{}/tree", crate::fleet::box_root(&name)));
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::create_dir_all(places.states.join("demo-one")).unwrap();
        std::fs::write(tree.join("Cargo.toml"), "[package]\n").unwrap();
        file_request(&places, "demo-one", "j-1");
        let job = ToSend {
            box_name: "demo-one".into(),
            id: "j-1".into(),
            on: "mini-01".into(),
            pid: 1,
            started: None,
            follow: false,
        };
        (places, job)
    }

    /// **A machine that answers and refuses is said to, with its reason, and not to be silent; the
    /// job ends here after as long as for a silent one, saying it may still run there**
    /// (SKEIN-2129). The other machine is a stand-in on loopback that answers nothing at first and
    /// then speaks another protocol, as after an update of one of the two.
    ///
    /// What would make it fail: a refusal taken for no answer (the row and the end give no reason),
    /// the note left as it was when the machine began to answer, since when not kept over that, or a
    /// job that is followed for ever.
    #[test]
    fn a_machine_that_refuses_is_said_to_refuse_and_why() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        let (_g, _env, home) = pinned();
        let (places, job) = one_to_send(&home);
        let spoken = crate::machine::pair::PROTOCOL;
        let why = crate::machine::pair::other_protocol("mini-01", spoken, spoken + 1);
        let answers = std::sync::Arc::new(AtomicBool::new(false));
        let (said, on) = (why.clone().into_bytes(), answers.clone());
        let peer = crate::machine::call::tests::stand_in(
            &home,
            Some(crate::machine::pair::PROTOCOL + 1),
            Box::new(move |path, _| {
                assert_eq!(path, OUTPUT_PATH);
                on.load(SeqCst).then(|| (426, said.clone()))
            }),
        );
        let dir = remote_dir(&places, "demo-one");
        let row = || {
            let mut queue: crate::jobs::Queue = serde_json::from_value(serde_json::json!({
                "schema": 1, "jobs": [{"id": "j-1", "box": "demo-one", "repo": "demo",
                    "class": "test", "command": "cargo test", "cwd": "/", "pid": 7,
                    "state": "sent", "queued": "2026-12-25T10:00:00+00:00", "reason": "",
                    "on": "mini-01", "sent": {"machine": "mini-01", "files": 3, "bytes": 9,
                        "changed": 1, "visiting_box": "visiting-f1-demo-one", "window": "@4"}}]}))
            .unwrap();
            crate::jobs::remote::note_quiet(&mut queue, &places);
            let job = queue.jobs.remove(0);
            (job.reason, job.sent.unwrap())
        };
        let ended = std::thread::scope(|s| {
            let follower = s.spawn(|| {
                let (yes, no) = (|| true, || false);
                let watch = Watch {
                    lost_after: Duration::from_secs(6),
                    ..watch(&yes, &no)
                };
                follow(&dir, &job.id, &mut Paired::new(&home, &peer, &job), &watch)
            });
            let until = |what: &str, met: &dyn Fn(&str) -> bool| {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                while !met(&row().0) {
                    let late = std::time::Instant::now() > deadline;
                    assert!(!late, "{what}: {:?}", row());
                    std::thread::sleep(Duration::from_millis(20));
                }
            };
            until("its silence is not said", &|r| {
                r.starts_with("no answer from mini-01 since ")
            });
            let since = row().1.quiet_since;
            assert_eq!(row().1.refused, "");
            answers.store(true, SeqCst);
            until("its refusal is not said", &|r| {
                r.starts_with("mini-01 has refused to say how this job is since ")
                    && r.contains(&why)
            });
            assert_eq!(
                row().1,
                Sent {
                    refused: why.clone(),
                    quiet_since: since,
                    ..row().1
                }
            );
            follower.join().unwrap().unwrap()
        });
        assert_eq!(ended.exit, NOT_FOLLOWED);
        let want = format!(
            "mini-01 refused to say how this job is: {why}. The job may still be running there"
        );
        assert_eq!(ended.said, Some(want));
        assert!(!dir.join("j-1.quiet").exists(), "still noted once it ended");
    }

    /// **A Stop that the other machine refuses, as after only one of the two was updated, ends the job
    /// here saying why, that it may still run there, and both ways on** (SKEIN-2148): updating the
    /// other machine too, and stopping the job there. No older protocol is spoken, so the refusal
    /// itself is meant (docs/designs/jobs-on-another-machine.md, "As built").
    ///
    /// The machine had refused to say how the job is before the Stop, as it does then.
    ///
    /// What would make it fail: the job ended for that first refusal, as one nobody stopped; or the
    /// refusal, or either way on, left out of the end.
    #[test]
    fn a_stop_the_other_machine_refuses_says_what_to_do() {
        let (_g, _env, home) = pinned();
        let (places, job) = one_to_send(&home);
        let spoken = crate::machine::pair::PROTOCOL;
        let why = crate::machine::pair::other_protocol("mini-01", spoken - 1, spoken);
        let said = why.clone().into_bytes();
        let peer = crate::machine::call::tests::stand_in(
            &home,
            Some(spoken - 1),
            Box::new(move |_, _| Some((426, said.clone()))),
        );
        let began = std::time::Instant::now();
        let (yes, stopped) = (|| true, || began.elapsed() > Duration::from_millis(500));
        let watch = Watch {
            lost_after: Duration::from_secs(1),
            ..watch(&yes, &stopped)
        };
        let dir = remote_dir(&places, "demo-one");
        let ended = follow(&dir, &job.id, &mut Paired::new(&home, &peer, &job), &watch).unwrap();
        assert_eq!(ended.exit, STOPPED);
        assert!(why.ends_with("until skein is updated on mini-01 too"));
        let want = format!(
            "stopped here, but mini-01 did not stop it ({why}); it may still be running there, \
             where Stop on mini-01's own Heavy jobs ends it"
        );
        assert_eq!(ended.said, Some(want));
    }

    /// **A job whose send ended without an answer runs here only once the other machine says it
    /// never will there; with no word of it, it ends here saying it may run there; and a skein
    /// started again in the middle asks rather than runs it.**
    ///
    /// The far machine is a stand-in on loopback that takes the job's bytes and closes, and then
    /// answers the next offers as each case says.
    ///
    /// What would make it fail: a send with no answer taken as one that did not arrive (`Here`, and
    /// the job runs on both), the job sent a second time where the first arrived, or the note not
    /// written, or not read, before anything else is decided. And, for a job refused there, why it
    /// was not said here (SKEIN-2116), which is where a person looks for it; nor why the other
    /// machine will not say what became of one (SKEIN-2129).
    #[test]
    fn a_job_whose_send_had_no_answer_runs_here_only_if_it_never_will_there() {
        use std::sync::atomic::{AtomicU32, Ordering};
        #[derive(Clone, Copy, PartialEq, Debug)]
        enum Then {
            HasIt,
            GaveUp,
            Refused,
            Silent,
            WillNotSay,
        }
        for then in [
            Then::HasIt,
            Then::GaveUp,
            Then::Refused,
            Then::Silent,
            Then::WillNotSay,
        ] {
            let (_g, _env, home) = pinned();
            let (places, job) = one_to_send(&home);
            let note = unsure_path(&places, "demo-one", "j-1");
            let sends = std::sync::Arc::new(AtomicU32::new(0));
            let took = sends.clone();
            let answer = |job: Option<FarJob>| OfferAnswer {
                machine: "mini-01".into(),
                arch: std::env::consts::ARCH.into(),
                takes_jobs: true,
                lacking: vec!["Cargo.toml".into()],
                worktrees: vec![],
                job,
            };
            let lacks = serde_json::to_vec(&answer(None)).unwrap();
            let has = |state| {
                let job = FarJob {
                    state,
                    window: "@4".into(),
                    ..FarJob::default()
                };
                serde_json::to_vec(&answer(Some(job))).unwrap()
            };
            let (runs, gave_up) = (has(State::Running), has(State::GivenUp));
            let refused = FarJob {
                state: State::GivenUp,
                why: "its visiting box would not start: no room".into(),
                ..FarJob::default()
            };
            let refused = serde_json::to_vec(&answer(Some(refused))).unwrap();
            let noted = note.clone();
            crate::machine::call::tests::stand_in(
                &home,
                Some(crate::machine::pair::PROTOCOL),
                Box::new(move |path, _| {
                    if path == SEND_PATH {
                        assert!(noted.exists(), "sent before it was noted");
                        took.fetch_add(1, Ordering::SeqCst);
                        return None;
                    }
                    assert_eq!(path, OFFER_PATH);
                    match (took.load(Ordering::SeqCst), then) {
                        (0, _) => Some((200, lacks.clone())),
                        (_, Then::HasIt) => Some((200, runs.clone())),
                        (_, Then::GaveUp) => Some((200, gave_up.clone())),
                        (_, Then::Refused) => Some((200, refused.clone())),
                        (_, Then::Silent) => None,
                        (_, Then::WillNotSay) => {
                            let said = crate::machine::pair::other_protocol("mini-01", 2, 1);
                            Some((426, said.into_bytes()))
                        }
                    }
                }),
            );
            let send = || {
                let (lost, poll) = (Duration::from_millis(500), Duration::from_millis(20));
                let from = home.to_path_buf();
                let find = move |job: &ToSend| {
                    let peer = crate::machine::call::peer_named(&from, &job.on)?;
                    let paired = Paired::new(&from, &peer, job);
                    let lost_after = lost;
                    Some(Box::new(Paired {
                        poll,
                        lost_after,
                        ..paired
                    }) as Box<dyn Runner>)
                };
                super::send(&places, &find, &job)
            };
            let outcome = send();
            assert_eq!(sends.load(Ordering::SeqCst), 1, "{then:?}: sent twice");
            let end = crate::jobs::remote::remote_dir(&places, "demo-one").join("j-1.end");
            match then {
                Then::HasIt => {
                    let Outcome::Sent(sent) = &outcome else {
                        panic!("it runs there and here: {outcome:?}");
                    };
                    assert_eq!((sent.window.as_str(), sent.files), ("@4", 1));
                    // As a skein started again finds it, the box's list gone and its repo's jobs
                    // no longer let out: it is asked after all the same.
                    crate::repos::save_repos(&[]).unwrap();
                    let list = places.requests.join("demo-one/j-1.files");
                    std::fs::remove_file(list).unwrap();
                    assert!(matches!(send(), Outcome::Sent(s) if s.window == "@4"));
                    assert_eq!(sends.load(Ordering::SeqCst), 1);
                }
                Then::GaveUp => assert!(
                    matches!(&outcome, Outcome::Here(why) if why.starts_with("sending to mini-01")
                        && why.ends_with("; running here")),
                    "{outcome:?}"
                ),
                Then::Refused => assert_eq!(
                    outcome,
                    Outcome::Here("its visiting box would not start: no room; running here".into()),
                    "the job does not say why it was not run there"
                ),
                Then::Silent | Then::WillNotSay => {
                    assert!(
                        matches!(&outcome, Outcome::Sent(s) if s.unsure),
                        "it may run there, and runs here: {outcome:?}"
                    );
                    let end: End =
                        serde_json::from_str(&std::fs::read_to_string(&end).unwrap()).unwrap();
                    assert_eq!(end.exit, NOT_FOLLOWED);
                    let (said, why) = (
                        end.said.unwrap(),
                        "until skein is updated on the machine asking it too; it may",
                    );
                    assert!(said.contains("it may be running there"), "{said}");
                    assert_eq!(said.contains(why), then == Then::WillNotSay, "{said}");
                }
            }
            let kept = std::fs::read_to_string(&note).unwrap();
            assert!(
                kept.contains("mini-01 may have it") && kept.contains("not running it here"),
                "the person is not told: {kept:?}"
            );
        }
    }

    /// **A machine that says for ever that it is still taking a job in is not waited for for ever**: the
    /// job ends here, saying so, and does not run here.
    ///
    /// What would make it fail: `State::Receiving` taken for a sign of life however long it lasts (the
    /// send never ends), or its end said as lost touch, of a machine that answers.
    #[test]
    fn a_job_that_is_taken_in_for_ever_ends_here_saying_so() {
        let (_g, _env, home) = pinned();
        let (places, job) = one_to_send(&home);
        let taking = OfferAnswer {
            machine: "mini-01".into(),
            arch: std::env::consts::ARCH.into(),
            takes_jobs: true,
            lacking: vec![],
            worktrees: vec![],
            job: Some(FarJob {
                state: State::Receiving,
                ..FarJob::default()
            }),
        };
        let taking = serde_json::to_vec(&taking).unwrap();
        let peer = crate::machine::call::tests::stand_in(
            &home,
            Some(crate::machine::pair::PROTOCOL),
            Box::new(move |_, _| Some((200, taking.clone()))),
        );
        let (ended, end) = std::sync::mpsc::channel();
        let (from, to) = (home.to_path_buf(), places.clone());
        std::thread::spawn(move || {
            let find = move |job: &ToSend| {
                Some(Box::new(Paired {
                    poll: Duration::from_millis(20),
                    lost_after: Duration::from_millis(200),
                    takes_in: Duration::from_secs(1),
                    ..Paired::new(&from, &peer, job)
                }) as Box<dyn Runner>)
            };
            let _ = ended.send(super::send(&to, &find, &job));
        });
        let outcome = end
            .recv_timeout(Duration::from_secs(20))
            .expect("it is waited for for ever");
        assert!(
            matches!(&outcome, Outcome::Sent(s) if s.unsure),
            "{outcome:?}"
        );
        let end = remote_dir(&places, "demo-one").join("j-1.end");
        let end: End = serde_json::from_str(&std::fs::read_to_string(end).unwrap()).unwrap();
        assert_eq!(end.exit, NOT_FOLLOWED);
        assert_eq!(
            end.said.unwrap(),
            "mini-01 has been taking this job in for 1 seconds without starting it; it may be \
             running there, so it was not run here"
        );
    }

    /// **A job one of whose files is cut shorter while it is on its way runs here and says so**, and
    /// not there on a file nobody wrote. The other machine is a stand-in that lacks the file, which is
    /// written again, shorter, once it is listed.
    ///
    /// What would make it fail: the file sent padded to the size it was listed with, so the other
    /// machine gets every byte it was told of and takes the job; or that machine blamed for it.
    #[test]
    fn a_job_whose_file_shrinks_on_its_way_runs_here_and_says_why() {
        let (_g, _env, home) = pinned();
        let (places, job) = one_to_send(&home);
        let file = home.join("fleet/demo-one/tree/Cargo.toml");
        assert!(file.exists());
        crate::machine::call::tests::stand_in(
            &home,
            Some(crate::machine::pair::PROTOCOL),
            Box::new(move |path, _| {
                if path == SEND_PATH {
                    let took = serde_json::to_vec(&FarJob::default()).unwrap();
                    return Some((200, took));
                }
                std::fs::write(&file, "[").unwrap();
                let lacks = OfferAnswer {
                    machine: "mini-01".into(),
                    arch: std::env::consts::ARCH.into(),
                    takes_jobs: true,
                    lacking: vec!["Cargo.toml".into()],
                    worktrees: vec![],
                    job: None,
                };
                Some((200, serde_json::to_vec(&lacks).unwrap()))
            }),
        );
        let from = home.to_path_buf();
        let find = move |job: &ToSend| {
            let peer = crate::machine::call::peer_named(&from, &job.on)?;
            Some(Box::new(Paired::new(&from, &peer, job)) as Box<dyn Runner>)
        };
        assert_eq!(
            super::send(&places, &find, &job),
            Outcome::Here(
                "Cargo.toml changed while this job's files were being sent; running here".into()
            )
        );
    }

    /// **This machine starts a job once and answers for it the same way each time it is asked: with
    /// the job it has, or that it gave it up, which a stop of a job not yet here does, and a
    /// refusal; and one still arriving is said to be.** No box can start here, so a job that were
    /// taken anew would be refused with 503.
    ///
    /// What would make it fail: a repeat of a send started again, the switch asked before the job
    /// is looked for, a stop or a refusal of a job that then arrives forgotten, or a second request
    /// for one id let in beside the first.
    #[test]
    fn a_job_sent_again_is_answered_with_what_became_of_it() {
        let (_g, _env, home) = pinned();
        let _no_box = crate::place::seam::install(Box::new(|_: &[String]| {
            Some(vec!["sh".into(), "-c".into(), "exit 1".into()])
        }));
        let takes = |on: bool| {
            let said = format!(r#"{{"takes_jobs":{on}}}"#);
            std::fs::write(crate::state::home::config(&home), said).unwrap();
        };
        takes(true);
        let peer = crate::machine::pair::Peer {
            fleet_id: "f1ee7abc".into(),
            name: "m3-max".into(),
            address: None,
            first_address: None,
            paired_at: 0,
            fingerprint: "ab".repeat(32),
            ssh: None,
            earlier_names: Vec::new(),
        };
        let v = crate::repos::visiting::ensure(&home, "f1ee7abc", "m3-max", "web", "web-amber")
            .unwrap();
        let send = |id: &str| {
            let head = serde_json::to_vec(&SendJob {
                id: id.into(),
                from_box: "web-amber".into(),
                from_repo: "web".into(),
                class: "test".into(),
                cores: None,
                min: None,
                argv: vec!["true".into()],
                top: the_tree(),
                cwd: String::new(),
                files: vec![],
                ended: vec![],
            })
            .unwrap();
            let mut body = (head.len() as u64).to_be_bytes().to_vec();
            body.extend(head);
            jobfiles::write_tar(&Beneath::root(&home).unwrap(), &[], &mut body).unwrap();
            receive(&home, &peer, &mut body.as_slice())
        };
        let ask = |id: &str| OfferAsk {
            id: id.into(),
            from_box: "web-amber".into(),
            from_repo: "web".into(),
            top: the_tree(),
            files: vec![],
        };
        let offered = |id: &str| {
            let answer = offer(&home, &peer, &ask(id)).map_err(|(status, _)| status)?;
            Ok(answer.job.map(|j| j.state))
        };
        let follow = |id: &str| Follow {
            from_box: "web-amber".into(),
            id: id.into(),
            from: 0,
        };

        let has = FarJob {
            window: "@7".into(),
            ..FarJob::new(&v, "j-has", State::Starting, just_now())
        };
        has.keep(&home).unwrap();
        takes(false);
        assert_eq!(send("j-has"), Ok(has.clone()));
        assert_eq!(offered("j-has"), Ok(Some(State::Starting)));
        takes(true);
        std::fs::write(record(&home, &v.box_name, "j-has"), b"").unwrap();
        assert!(
            send("j-has").is_ok(),
            "a record not read is a job not known"
        );
        let gone = output(
            &home,
            &peer,
            &Follow {
                from: 9,
                ..follow("j-has")
            },
        );
        assert_eq!(gone.unwrap().0.state, State::Lost, "it shrank");

        stop(&home, &peer, &follow("j-stopped")).unwrap();
        assert_eq!(send("j-stopped").unwrap_err().0, 409);
        let (job, _) = output(&home, &peer, &follow("j-stopped")).unwrap();
        assert_eq!(job.state, State::GivenUp);

        // Why its box would not start is on the job for as long as it is kept, for a machine that
        // did not hear the first answer (SKEIN-2116).
        let (status, why) = send("j-refused").unwrap_err();
        assert_eq!(status, 503);
        assert!(
            why.starts_with("its visiting box would not start: "),
            "{why}"
        );
        assert_eq!(offered("j-refused"), Ok(Some(State::GivenUp)));
        let kept = offer(&home, &peer, &ask("j-refused")).unwrap().job.unwrap();
        assert_eq!(kept.why, why);
        assert_eq!(send("j-refused"), Err((409, why)));
        takes(false);
        assert_eq!(offered("j-off"), Err(503));
        takes(true);
        assert_eq!(send("j-off").unwrap_err().0, 409);

        assert_eq!(offered("j-new"), Ok(None));
        let arriving = Held::wait(&one_job(&peer.fleet_id, "web-amber", "j-new"));
        assert_eq!(offered("j-new"), Ok(Some(State::Receiving)));
        std::mem::drop(arriving);
    }

    /// **Two jobs of one box that arrive together each have all their own files, and only one at a
    /// time puts them in the checkout.** The first one's body stops half way while the second's
    /// arrives whole. Neither has a visiting box to start here, which is where each is refused,
    /// after its files arrived.
    ///
    /// What would make it fail: the two unpacked in one directory (the first is refused for its
    /// files, which the second removed), or `Held` letting a second in.
    #[test]
    fn two_jobs_of_one_box_arriving_together_do_not_share_a_folder() {
        use std::io::Read;
        let (_g, _env, home) = pinned();
        let _no_box = crate::place::seam::install(Box::new(|_: &[String]| {
            Some(vec!["sh".into(), "-c".into(), "exit 1".into()])
        }));
        std::fs::write(crate::state::home::config(&home), r#"{"takes_jobs":true}"#).unwrap();
        let from = crate::testutil::tempdir();
        for f in ["a.rs", "b.rs"] {
            std::fs::write(from.join(f), f.repeat(2000)).unwrap();
        }
        let held = Beneath::root(&from).unwrap();
        let files = jobfiles::listed(&held, Path::new("tree"), b"a.rs\0b.rs\0").entries;
        let body = |id: &str| {
            let head = serde_json::to_vec(&SendJob {
                id: id.into(),
                from_box: "web-amber".into(),
                from_repo: "web".into(),
                class: "test".into(),
                cores: None,
                min: None,
                argv: vec!["true".into()],
                top: the_tree(),
                cwd: String::new(),
                files: files.clone(),
                ended: vec![],
            })
            .unwrap();
            let mut body = (head.len() as u64).to_be_bytes().to_vec();
            body.extend(head);
            jobfiles::write_tar(&held, &files, &mut body).unwrap();
            body
        };
        /// A body whose next bytes come when the sender gives them.
        struct Fed(std::sync::mpsc::Receiver<Vec<u8>>, Vec<u8>);
        impl Read for Fed {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.1.is_empty() {
                    self.1 = self.0.recv().unwrap_or_default();
                }
                let n = buf.len().min(self.1.len());
                buf[..n].copy_from_slice(&self.1[..n]);
                self.1.drain(..n);
                Ok(n)
            }
        }
        let peer = crate::machine::pair::Peer {
            fleet_id: "f1ee7abc".into(),
            name: "m3-max".into(),
            address: None,
            first_address: None,
            paired_at: 0,
            fingerprint: "ab".repeat(32),
            ssh: None,
            earlier_names: Vec::new(),
        };
        let refused = |r: Result<FarJob, Refused>| {
            let (status, said) = r.expect_err("no visiting box can start here");
            assert!(
                status == 503 && said.contains("its visiting box would not start"),
                "refused before its files had all arrived: {status} {said}"
            );
        };
        let (feed, fed) = std::sync::mpsc::channel();
        let first = body("j-1");
        let half = first.len() - 8000;
        feed.send(first[..half].to_vec()).unwrap();
        let taking = std::thread::spawn({
            let (home, peer) = (home.to_path_buf(), peer.clone());
            move || receive(&home, &peer, &mut Fed(fed, Vec::new()))
        });
        let arrived = crate::state::home::machine(&home).join("incoming");
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while !arrived.exists() {
            assert!(std::time::Instant::now() < until, "nothing arrived");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(200));
        refused(receive(&home, &peer, &mut body("j-2").as_slice()));
        feed.send(first[half..].to_vec()).unwrap();
        std::mem::drop(feed);
        refused(taking.join().unwrap());

        let one = Held::wait("a-visiting-box");
        let other = std::thread::spawn(|| std::mem::drop(Held::wait("a-visiting-box")));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!other.is_finished(), "two were let in at once");
        std::mem::drop(one);
        other.join().unwrap();
    }

    /// A job of checkout `top` of the visiting box of `web-amber`, whose files are those `names` of
    /// the folder `from`, put in place there as [`start_sent`] does, all of them having crossed.
    fn put(
        home: &Path,
        from: &Path,
        id: &str,
        top: &str,
        names: &[&str],
    ) -> Result<(u64, String), Refused> {
        let v =
            crate::repos::visiting::ensure(home, "f1ee7abc", "m3-max", "web", "web-amber").unwrap();
        let held = Beneath::root(from).unwrap();
        let list = names.join("\0").into_bytes();
        let files = jobfiles::listed(&held, Path::new(top), &list).entries;
        let (box_dir, checkout) = (box_dir_of(&v).unwrap(), Checkout::new(top).unwrap());
        std::fs::create_dir_all(&box_dir).unwrap();
        let root = checkout.open(&box_dir, true).unwrap();
        let lacks = jobfiles::lacking(&root, &files);
        let crossing: Vec<Entry> = (files.iter().filter(|e| lacks.contains(&e.path)))
            .cloned()
            .collect();
        let mut tar = Vec::new();
        jobfiles::write_tar(&held, &crossing, &mut tar).unwrap();
        let staged = jobfiles::stage(&home.join("stage"), &mut tar.as_slice()).unwrap();
        let job = SendJob {
            id: id.into(),
            from_box: "web-amber".into(),
            from_repo: "web".into(),
            class: "test".into(),
            cores: None,
            min: None,
            argv: vec!["true".into()],
            top: top.into(),
            cwd: String::new(),
            files,
            ended: vec![],
        };
        put_in_place(home, &v, &job, &checkout, &root, &staged)
    }

    /// **While the list of what the last job left cannot be read, nothing in the visiting checkout
    /// is deleted, the list is left, and it says so; once it reads, what is gone is deleted.** So for
    /// a worktree's as for the checkout's.
    /// What would make it fail: the damaged list read as none, which writes this job's over it, so
    /// the file deleted there is never deleted here.
    #[test]
    fn a_last_job_whose_list_cannot_be_read_has_nothing_deleted_and_says_so() {
        let (_g, _env, home) = pinned();
        let from = crate::testutil::tempdir();
        for f in ["kept.rs", "gone.rs"] {
            std::fs::write(from.join(f), "x").unwrap();
        }
        let name = "visiting-f1ee7abc-web-amber";
        for (top, list) in [
            ("tree", last_files(&home, name)),
            ("vartmp/skein-lanes/x", worktree_files(&home, name)),
        ] {
            let there = home.join("fleet").join(name).join(top);
            let put = |names: &[&str]| put(&home, &from, "j-1", top, names).unwrap();
            assert_eq!(put(&["kept.rs", "gone.rs"]).0, 0);
            let good = std::fs::read(&list).unwrap();
            std::fs::write(&list, &good[..good.len() / 2]).unwrap();

            let (_, why) = put(&["kept.rs"]);
            assert!(why.contains(&list.display().to_string()), "{why}");
            assert!(there.join("gone.rs").exists());
            assert_eq!(std::fs::read(&list).unwrap(), &good[..good.len() / 2]);

            std::fs::write(&list, &good).unwrap();
            assert_eq!(put(&["kept.rs"]), (1, String::new()));
            assert!(!there.join("gone.rs").exists() && there.join("kept.rs").exists());
        }
    }

    /// **While a job runs, no other changes the files of its checkout**: one with other files is
    /// refused, at the offer and once it is here, and says which job is in the way. One with the same
    /// files is taken, one of another worktree is, and so is a change once the job has ended.
    ///
    /// What would make it fail: a rerun putting its files under the job it was meant to replace, or a
    /// job of one worktree holding up another's.
    #[test]
    fn a_running_jobs_files_are_not_changed_by_the_next_job() {
        let (_g, _env, home) = pinned();
        std::fs::write(crate::state::home::config(&home), r#"{"takes_jobs":true}"#).unwrap();
        let from = crate::testutil::tempdir();
        std::fs::write(from.join("a.rs"), "one").unwrap();
        let put = |id: &str, top: &str| put(&home, &from, id, top, &["a.rs"]);
        put("j-runs", "tree").unwrap();
        let v = crate::repos::visiting::ensure(&home, "f1ee7abc", "m3-max", "web", "web-amber")
            .unwrap();
        let mut runs = FarJob::new(&v, "j-runs", State::Starting, just_now());
        runs.keep(&home).unwrap();
        put("j-same", "tree").expect("nothing changes under it");

        std::fs::write(from.join("a.rs"), "three").unwrap();
        let (status, why) = put("j-other", "tree").unwrap_err();
        assert!(
            status == 409 && why.contains("still runs this checkout's job j-runs"),
            "{why}"
        );
        let there = home.join("fleet").join(&v.box_name);
        let read = |top: &str| std::fs::read_to_string(there.join(top).join("a.rs")).unwrap();
        assert_eq!(read("tree"), "one");
        let peer = crate::machine::pair::Peer {
            fleet_id: "f1ee7abc".into(),
            name: "m3-max".into(),
            address: None,
            first_address: None,
            paired_at: 0,
            fingerprint: "ab".repeat(32),
            ssh: None,
            earlier_names: Vec::new(),
        };
        let ask = OfferAsk {
            id: "j-offered".into(),
            from_box: "web-amber".into(),
            from_repo: "web".into(),
            top: the_tree(),
            files: jobfiles::listed(&Beneath::root(&from).unwrap(), Path::new("tree"), b"a.rs")
                .entries,
        };
        assert_eq!(offer(&home, &peer, &ask).unwrap_err(), (409, why));

        put("j-lane", "tree/.worktrees/x").unwrap();
        assert_eq!(read("tree/.worktrees/x"), "three");
        runs.state = State::Ended(0);
        runs.keep(&home).unwrap();
        put("j-other", "tree").unwrap();
        assert_eq!(read("tree"), "three");
    }

    /// **What was there when a job was offered may not be there when it arrives, and then it does not
    /// start.** Here nothing crosses, as after an offer that lacked nothing, and the checkout holds
    /// another job's file by then.
    ///
    /// What would make it fail: the job started on the other one's files, its status said of its own.
    #[test]
    fn a_job_is_not_started_on_another_jobs_files() {
        let (_g, _env, home) = pinned();
        let from = crate::testutil::tempdir();
        std::fs::write(from.join("a.rs"), "another job's").unwrap();
        put(&home, &from, "j-1", "tree", &["a.rs"]).unwrap();
        let v = crate::repos::visiting::ensure(&home, "f1ee7abc", "m3-max", "web", "web-amber")
            .unwrap();
        std::fs::write(from.join("a.rs"), "its own").unwrap();
        let held = Beneath::root(&from).unwrap();
        let job = SendJob {
            id: "j-2".into(),
            from_box: "web-amber".into(),
            from_repo: "web".into(),
            class: "test".into(),
            cores: None,
            min: None,
            argv: vec!["true".into()],
            top: the_tree(),
            cwd: String::new(),
            files: jobfiles::listed(&held, Path::new("tree"), b"a.rs").entries,
            ended: vec![],
        };
        let top = Checkout::new("tree").unwrap();
        let root = top.open(&box_dir_of(&v).unwrap(), false).unwrap();
        let mut tar = Vec::new();
        jobfiles::write_tar(&held, &[], &mut tar).unwrap();
        let staged = jobfiles::stage(&home.join("stage"), &mut tar.as_slice()).unwrap();
        let (status, why) = put_in_place(&home, &v, &job, &top, &root, &staged).unwrap_err();
        assert!(status == 409 && why.contains("(a.rs)"), "{why}");
    }

    /// **A worktree the box no longer has goes from its visiting box, build output and all, and one
    /// a job is still in, or that no job was sent for, stays.** What would make it fail: a lane's
    /// folder left there for good, or a name another machine said removed unasked.
    #[test]
    fn a_worktree_the_box_no_longer_has_is_removed_there() {
        let (_g, _env, home) = pinned();
        let from = crate::testutil::tempdir();
        std::fs::write(from.join("a.rs"), "a").unwrap();
        let tops = ["vartmp/skein-lanes/old", "vartmp/skein-lanes/busy"];
        for top in tops {
            put(&home, &from, "j-1", top, &["a.rs"]).unwrap();
        }
        let v = crate::repos::visiting::ensure(&home, "f1ee7abc", "m3-max", "web", "web-amber")
            .unwrap();
        let box_dir = box_dir_of(&v).unwrap();
        let lanes = box_dir.join("vartmp/skein-lanes");
        std::fs::create_dir_all(lanes.join("old/target/debug")).unwrap();
        std::fs::create_dir_all(lanes.join("unsent")).unwrap();
        let busy = FarJob {
            top: tops[1].into(),
            ..FarJob::new(&v, "j-busy", State::Starting, just_now())
        };
        busy.keep(&home).unwrap();
        let job = SendJob {
            id: "j-2".into(),
            from_box: "web-amber".into(),
            from_repo: "web".into(),
            class: "test".into(),
            cores: None,
            min: None,
            argv: vec!["true".into()],
            top: the_tree(),
            cwd: String::new(),
            files: vec![],
            ended: [tops[0], tops[1], "vartmp/skein-lanes/unsent", "tree"]
                .map(String::from)
                .to_vec(),
        };
        std::fs::create_dir_all(box_dir.join("tree")).unwrap();
        remove_ended(&home, &v, &box_dir, &job);
        assert!(
            !lanes.join("old").exists(),
            "the lane that ended is still there"
        );
        assert!(lanes.join("busy/a.rs").exists() && lanes.join("unsent").exists());
        assert!(box_dir.join("tree").exists());
        let kept: Vec<String> = worktrees_of(&home, &v.box_name)
            .unwrap()
            .into_keys()
            .collect();
        assert_eq!(kept, [tops[1]]);
    }

    /// **A job is of the checkout or worktree it was started in, read in the box's own folder, and
    /// one started anywhere else is not sent, saying where that was.** The box's words are only names:
    /// a link where a folder should be is not followed, so nothing outside the box is read.
    ///
    /// What would make it fail: a worktree's job read from `tree`, a folder outside its checkout taken
    /// for the top, `/var/tmp` read as this machine's own, or a link on the way to a worktree followed.
    #[test]
    fn a_job_is_read_from_the_worktree_it_was_started_in_or_not_sent() {
        let (_g, _env, home) = pinned();
        let (places, job) = one_to_send(&home);
        let box_dir = home.join("fleet/demo-one");
        let outside = crate::testutil::tempdir();
        std::fs::write(outside.join("Cargo.toml"), "not the box's").unwrap();
        for top in ["tree/.worktrees/in", "vartmp/skein-lanes/out", "home/wt"] {
            std::fs::create_dir_all(box_dir.join(top).join("sub")).unwrap();
            std::fs::write(box_dir.join(top).join("Cargo.toml"), top).unwrap();
        }
        std::os::unix::fs::symlink(&outside, box_dir.join("tree/.worktrees/link")).unwrap();
        let asked = |top: &str, cwd: &str| {
            let request = serde_json::json!({"id": "j-1", "argv": ["true"], "cwd": cwd, "top": top,
                "pid": 1, "state": "waiting", "on": "mini-01"});
            crate::jobs::write_json(&places.requests.join("demo-one/j-1.json"), &request).unwrap();
            ready(&places, &job, true).map(|r| {
                let mut tar = Vec::new();
                jobfiles::write_tar(&r.root, &r.listed.entries, &mut tar).unwrap();
                (r.top.0, r.cwd, String::from_utf8_lossy(&tar).into_owned())
            })
        };
        let tree = box_dir.join("tree");
        let spelt = |p: &str| tree.join(p).display().to_string();
        let lane = "/var/tmp/skein-lanes/out";
        for (top, cwd, want) in [
            (
                spelt(".worktrees/in"),
                spelt(".worktrees/in/sub"),
                ("tree/.worktrees/in", "sub"),
            ),
            (lane.into(), lane.into(), ("vartmp/skein-lanes/out", "")),
        ] {
            let (at, below, sent) = asked(&top, &cwd).unwrap();
            assert_eq!((at.as_str(), below.as_str()), want);
            assert!(sent.contains(want.0), "another checkout's file was sent");
        }
        let main = tree.display().to_string();
        let wt = box_dir.join("home/wt").display().to_string();
        let link = spelt(".worktrees/link");
        for (top, cwd, why) in [
            (
                &wt,
                &wt,
                format!("it was started in the checkout at {wt}, and files are sent only"),
            ),
            (
                &main,
                &wt,
                format!("the folder it was started in, {wt}, is not in the checkout at {main}"),
            ),
            (
                &link,
                &link,
                format!("the checkout at {link} could not be read"),
            ),
            (
                &"/etc".to_string(),
                &"/etc".to_string(),
                "it was started in the checkout at /etc,".into(),
            ),
            (
                &String::new(),
                &main,
                "it did not say which checkout".into(),
            ),
        ] {
            let said = asked(top, cwd).expect_err("it was sent");
            assert!(said.starts_with(&why), "{said}");
        }
    }

    /// **A kind of machine skein does not know is added with a [`Runner`] and the line that finds
    /// it, and a job goes to it from the queue to its end** (SKEIN-2122): asked onto `cloud-1`,
    /// which is paired with nothing, started there, its output brought back while the skein that
    /// asked is started again in the middle, and ended with the status it had there. It is silent
    /// for a while on the way, which its row says until it answers.
    ///
    /// What would make it fail: anything outside [`Runner`] asking whether the machine is a paired
    /// one; the output asked from its start again, or its end lost, after the restart; a row that
    /// says it runs while nothing answers, or that goes on saying nothing does.
    #[test]
    fn a_new_kind_of_machine_is_one_runner_and_a_job_goes_through_it_to_its_end() {
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
        use std::sync::{Arc, Mutex};
        /// What it has written, how it ended, and whether it answers or refuses to.
        #[derive(Default)]
        struct Cloud {
            said: Mutex<Vec<u8>>,
            exit: Mutex<Option<i32>>,
            silent: Mutex<bool>,
            refuses: Mutex<Option<String>>,
            starts: AtomicU32,
        }
        /// As one skein reaches it, until that skein is stopped: its threads then go no further.
        struct OnCloud(Arc<Cloud>, Arc<AtomicBool>);
        impl Runner for OnCloud {
            fn name(&self) -> &str {
                "cloud-1"
            }
            fn start(&mut self, _: &Places, _: &ToSend, ready: Result<Ready, String>) -> Outcome {
                assert_eq!(ready.unwrap().req.argv, ["cargo", "test"]);
                self.0.starts.fetch_add(1, SeqCst);
                Outcome::Sent(Sent {
                    machine: "cloud-1".into(),
                    ..Sent::default()
                })
            }
            fn output(&mut self, from: u64) -> Result<(FarJob, Vec<u8>), Unheard> {
                while self.1.load(SeqCst) {
                    std::thread::park();
                }
                if *self.0.silent.lock().unwrap() {
                    return Err("nothing answered".to_string().into());
                }
                if let Some(why) = self.0.refuses.lock().unwrap().clone() {
                    return Err(Unheard::Refused(why));
                }
                let exit = *self.0.exit.lock().unwrap();
                let said = self.0.said.lock().unwrap();
                let job = FarJob {
                    state: exit.map_or(State::Running, State::Ended),
                    size: said.len() as u64,
                    ..FarJob::default()
                };
                Ok((job, said[from as usize..].to_vec()))
            }
            fn stop(&mut self) -> Result<(), String> {
                unreachable!("nobody stopped it")
            }
        }

        let (_g, _env, home) = pinned();
        let (places, _) = one_to_send(&home);
        let tree = home.join("fleet/demo-one/tree");
        // Its wrapper: this process, which is there throughout.
        let request = places.requests.join("demo-one/j-1.json");
        let ask = |more: serde_json::Value| {
            let mut r = serde_json::json!({"id": "j-1", "argv": ["cargo", "test"],
                "cwd": tree, "top": tree,
                "pid": std::process::id(), "state": "waiting", "on": "cloud-1"});
            r.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            crate::jobs::write_json(&request, &r).unwrap();
        };
        ask(serde_json::json!({}));
        let cloud = Arc::new(Cloud::default());
        let limits = crate::jobs::Limits {
            cores: 4,
            max_cores_per_job: 4,
            oversubscribe: 1.0,
            mem_free_mib: None,
        };
        let tick = || {
            let mut rates = crate::jobs::cgroup::Rates::default();
            let queue = crate::jobs::tick(
                &places,
                limits,
                &|b| b.to_string(),
                chrono::Utc::now(),
                &mut rates,
                &Default::default(),
            )
            .unwrap()
            .0;
            let view = std::fs::read_to_string(crate::jobs::fleet_view_path(&places)).unwrap();
            let view: crate::jobs::FleetView = serde_json::from_str(&view).unwrap();
            (queue, view)
        };
        // A skein: what it sends and follows, how it finds a machine, and whether it is stopped.
        struct Skein {
            going: Arc<Mutex<BTreeSet<ToSend>>>,
            find: Arc<Find>,
            stopped: Arc<AtomicBool>,
        }
        let skein = || {
            let (far, stopped) = (cloud.clone(), Arc::new(AtomicBool::new(false)));
            let gone = stopped.clone();
            let find = move |job: &ToSend| {
                let runner = OnCloud(far.clone(), gone.clone());
                (job.on == "cloud-1").then(|| Box::new(runner) as Box<dyn Runner>)
            };
            Skein {
                going: Arc::default(),
                find: Arc::new(find),
                stopped,
            }
        };
        let until = |on: &Skein, what: &str, met: &dyn Fn(&crate::jobs::FleetView) -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            loop {
                let (queue, view) = tick();
                if met(&view) {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "{what}: {view:#?}");
                let jobs = crate::jobs::remote::to_send(&queue);
                dispatch(jobs, &on.going, &places, &on.find);
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let out = remote_dir(&places, "demo-one").join("j-1.out");
        let back = || std::fs::read(&out).unwrap_or_default();

        let first = skein();
        until(&first, "it was never sent", &|v| {
            v.jobs
                .first()
                .is_some_and(|j| j.state == "sent" && j.on == "cloud-1")
        });
        cloud.said.lock().unwrap().extend(b"one\n");
        until(&first, "its output did not come", &|_| back() == b"one\n");

        *cloud.silent.lock().unwrap() = true;
        until(&first, "its silence is not said", &|v| {
            v.jobs[0].quiet_secs.is_some()
        });
        let since = |queue: crate::jobs::Queue| queue.jobs[0].sent.clone().unwrap().quiet_since;
        let was = since(tick().0);
        // Started again with nothing but what is on disk, while the machine is still silent.
        first.stopped.store(true, SeqCst);
        let second = skein();
        until(&second, "a skein started again forgot it", &|_| {
            second.going.lock().unwrap().iter().any(|j| j.follow)
        });
        assert_eq!(since(tick().0), was, "since when is not kept");
        *cloud.refuses.lock().unwrap() = Some("not today".into());
        *cloud.silent.lock().unwrap() = false;
        until(&second, "its row does not say why", &|v| {
            v.jobs[0].refused == "not today"
        });
        assert_eq!(since(tick().0), was, "since when is not kept as it refuses");
        cloud.said.lock().unwrap().extend(b"two\nthree\n");
        *cloud.refuses.lock().unwrap() = None;
        until(&second, "it still says nothing answers", &|v| {
            v.jobs[0].quiet_secs.is_none() && v.jobs[0].refused.is_empty()
        });
        assert_eq!(tick().0.jobs[0].reason, "running on cloud-1");

        *cloud.exit.lock().unwrap() = Some(3);
        let end = out.with_file_name("j-1.end");
        until(&second, "its end did not come", &|_| end.exists());
        let end: End = serde_json::from_str(&std::fs::read_to_string(&end).unwrap()).unwrap();
        assert_eq!((end.exit, end.said), (3, None));
        assert_eq!(back(), b"one\ntwo\nthree\n", "not whole, or not once");
        // As its wrapper does with that end.
        ask(serde_json::json!({"state": "done", "exit": end.exit}));
        let (queue, _) = tick();
        assert_eq!(
            (queue.jobs[0].state.as_str(), queue.jobs[0].exit),
            ("done", Some(3))
        );
        assert_eq!(cloud.starts.load(SeqCst), 1, "started more than once");
    }
}

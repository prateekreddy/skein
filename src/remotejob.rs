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
//! own queue, which grants it cores and measures it as for any box here. It keeps what became of
//! each id ([`Taken`]), so a job sent twice is started once.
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
//! - **Stop.** The owner's Stop of the `sent` job here, or the wrapper cancelled (Ctrl-C), is told
//!   to the far machine ([`STOP_PATH`], [`stop`]), which stops its job as its own cockpit's Stop
//!   does; the far wrapper says so and exits 137, and that comes back as any end does. Stop on the
//!   far machine's own Heavy jobs is that same Stop.
//! - **Lost touch.** A machine that does not answer for [`LOST_AFTER`] ends the job here with
//!   [`NOT_FOLLOWED`] and "lost touch with mini-01; the job may still be running there".
//! - **Lost there.** A job whose wrapper is gone with no status written ([`OutputHead::lost`]) ends
//!   here with [`NOT_FOLLOWED`], saying that machine lost it.
//! - **Nobody reading.** On the far machine a job whose output nobody asked for in
//!   [`UNREAD_STOP`] is stopped, and output whose job ended [`KEEP_OUTPUT`] ago is removed
//!   ([`sweep`]).
//!
//! Visiting jobs rank after local ones (item 8) by their repo, `visiting-…`
//! (`jobs::repo_of_box`), SKEIN-1745.

use crate::jobs::remote::{results_dir, write_outcome, Outcome, Sent, ToSend};
use crate::jobs::{Places, Request, CLASSES};
use crate::volume::jobfiles::{self, Entry};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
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
/// How long an offer may take to be answered: past this the machine is not answering now.
const OFFER_WAIT: Duration = Duration::from_secs(30);
/// How long a stop waits for its job to have arrived: within the [`OFFER_WAIT`] it is answered in.
const STOP_WAIT: Duration = Duration::from_secs(20);
/// How long a send may take to be answered: the far side unpacks and may start a box first.
const SEND_WAIT: Duration = Duration::from_secs(300);

/// What the queue's loop sends its `sending` and `sent` jobs to ([`crate::jobs::watch_jobs`]): each
/// job not already on its way is sent, or followed, on a thread of its own. About once a minute it
/// also sweeps the visiting boxes' output ([`sweep`]).
pub fn dispatcher() -> impl Fn(Vec<ToSend>) + Send + Sync + 'static {
    let going = std::sync::Arc::new(std::sync::Mutex::new(BTreeSet::new()));
    let swept = std::sync::Mutex::new(None::<std::time::Instant>);
    move |jobs| {
        dispatch(jobs, &going, &Places::live());
        let Ok(mut last) = swept.lock() else { return };
        if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            *last = Some(std::time::Instant::now());
            let home = crate::config::skein_home();
            std::thread::spawn(move || sweep(&home, &Places::live(), std::time::SystemTime::now()));
        }
    }
}

/// Send each of `jobs` not already on its way, each on a thread of its own, its outcome left for
/// the tick. `going` is what is on its way, kept by the caller from one tick to the next.
pub fn dispatch(
    jobs: Vec<ToSend>,
    going: &std::sync::Arc<std::sync::Mutex<BTreeSet<ToSend>>>,
    places: &Places,
) {
    for job in jobs {
        {
            let Ok(mut g) = going.lock() else { return };
            if !g.insert(job.clone()) {
                continue;
            }
        }
        // Followed to its end already: its wrapper has what it needs, and the queue keeps a stopped
        // job for an hour after (SKEIN-1830).
        if job.follow
            && crate::jobs::remote::remote_dir(places, &job.box_name)
                .join(format!("{}.end", job.id))
                .exists()
        {
            if let Ok(mut g) = going.lock() {
                g.remove(&job);
            }
            continue;
        }
        // Sent already, and the tick has still to read how that went.
        let told = results_dir(places)
            .join(&job.box_name)
            .join(format!("{}.json", job.id));
        if !job.follow && told.exists() {
            if let Ok(mut g) = going.lock() {
                g.remove(&job);
            }
            continue;
        }
        let going = going.clone();
        let places = places.clone();
        if job.follow {
            std::thread::spawn(move || {
                follow_live(&places, &crate::config::skein_home(), &job);
                if let Ok(mut g) = going.lock() {
                    g.remove(&job);
                }
            });
            continue;
        }
        std::thread::spawn(move || {
            let outcome = send(&places, &crate::config::skein_home(), &job);
            match write_outcome(&results_dir(&places), &job.box_name, &job.id, &outcome) {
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
            if let Ok(mut g) = going.lock() {
                g.remove(&job);
            }
        });
    }
}

/// What the receiving machine is asked first: which of these it lacks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferAsk {
    /// The job's id: what makes asking again, and sending again, safe.
    pub id: String,
    pub from_box: String,
    pub from_repo: String,
    pub files: Vec<Entry>,
}

/// Its answer: its status, read now, and what it lacks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferAnswer {
    pub machine: String,
    pub arch: String,
    pub takes_jobs: bool,
    pub lacking: Vec<String>,
    /// The job is here already: nothing is to be sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub already: Option<Started>,
    /// The job is arriving, or being started, now: ask again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub taking: bool,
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
    /// Where it runs, relative to the checkout; empty for its top.
    #[serde(default)]
    pub cwd: String,
    /// Every path the job has: what is not among them is deleted there.
    pub files: Vec<String>,
}

/// What the receiving machine answers once the job is running there.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Started {
    pub visiting_box: String,
    pub window: String,
    pub placed: u64,
    pub deleted: u64,
    /// Why nothing was deleted, when what to delete could not be known; empty otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub not_deleted: String,
}

/// Send one job, or say why it runs here. Never fails otherwise: every way a send can go wrong
/// before its command starts is a reason to run it here (the wrapper never strands its caller).
///
/// **It runs here only when it is certain that it does not run there.** Once all of a job's bytes
/// have gone, no answer leaves that open, so the other machine is asked again by the job's id: it
/// answers with the job it has, or takes it, or says it gave the job up ([`GIVEN_UP`]), after which
/// it never runs there. The person is told meanwhile, through the note ([`unsure_path`]), which is
/// on disk before the first byte so that a skein started again asks too. With no such answer in
/// [`LOST_AFTER`] the job ends [`NOT_FOLLOWED`], saying so, and does not run here.
pub fn send(places: &Places, home: &Path, job: &ToSend) -> Outcome {
    send_within(places, home, job, LOST_AFTER, Duration::from_secs(2))
}

/// [`send`], asking again every `poll` for `lost_after`.
fn send_within(
    places: &Places,
    home: &Path,
    job: &ToSend,
    lost_after: Duration,
    poll: Duration,
) -> Outcome {
    let here = |why: String| Outcome::Here(format!("{why}; running here"));
    let note = unsure_path(places, &job.box_name, &job.id);
    let mut unsure = note.exists();
    let ready = ready(places, home, job);
    let peer = match (&ready, crate::machine::call::peer_named(home, &job.on)) {
        (Err(why), _) if !unsure => return here(why.clone()),
        (_, Some(peer)) => peer,
        (_, None) => return not_known(places, job),
    };
    let far = Live {
        home,
        peer: &peer,
        from_box: &job.box_name,
        id: &job.id,
    };
    let mut heard = std::time::Instant::now();
    // What the other machine last said against the job: why it runs here, once it is given up there.
    let mut refusal = None;
    let mut changed = 0;
    loop {
        if unsure && stopped_here(places, job).unwrap_or(false) {
            // Its follower tells the other machine to stop it.
            return Outcome::Sent(Sent {
                machine: peer.name.clone(),
                unsure: true,
                ..Sent::default()
            });
        }
        match ask_offer(&far, ready.as_ref().ok()) {
            Asked::Has(started) => return went(&peer.name, ready.ok(), changed, started),
            Asked::Taking => heard = std::time::Instant::now(),
            Asked::GaveUp(said) => return here(refusal.unwrap_or(said)),
            Asked::No(said) if !unsure => return here(said),
            Asked::No(said) => refusal = Some(said),
            Asked::Lacks(answer) => match &ready {
                Ok(with) => {
                    if !unsure && !still_asked(places, job) {
                        return here(format!("no longer asked onto {}", peer.name));
                    }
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
                    match send_files(&far, with, &crossing) {
                        Went::Taken(started) => {
                            return went(&peer.name, ready.ok(), changed, started)
                        }
                        Went::No(said) if !unsure => return here(said),
                        Went::No(said) => refusal = Some(said),
                        Went::Unknown(why) => {
                            if !unsure {
                                heard = std::time::Instant::now();
                                refusal = Some(why.clone());
                            }
                            unsure = true;
                            let said = format!(
                                "{why}, after this job's files had gone, so {} may have it: asking \
                                 again, and not running it here meanwhile",
                                peer.name
                            );
                            let _ = write_note(&note, &said);
                        }
                    }
                }
                // Nothing to send it with again, so it is given up there, which the next ask says.
                Err(why) => {
                    refusal = Some(why.clone());
                    let _ = far.ask(STOP_PATH, 0, 64 << 10);
                }
            },
        }
        if heard.elapsed() >= lost_after {
            return not_known(places, job);
        }
        std::thread::sleep(poll);
    }
}

/// The outcome of a send the other machine has the job of.
fn went(machine: &str, ready: Option<Ready>, changed: u64, started: Started) -> Outcome {
    let listed = ready.map(|r| r.listed).unwrap_or_default();
    Outcome::Sent(Sent {
        machine: machine.to_string(),
        files: listed.entries.len() as u64,
        bytes: listed.bytes(),
        changed,
        deleted: started.deleted,
        not_deleted: started.not_deleted,
        left_out: listed.left_out,
        visiting_box: started.visiting_box,
        window: started.window,
        unsure: false,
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

/// The end of a job that may run on the other machine and that nothing more can be learnt of: it
/// ends here, and is not run here.
fn not_known(places: &Places, job: &ToSend) -> Outcome {
    let dir = crate::jobs::remote::remote_dir(places, &job.box_name);
    let end = End {
        exit: NOT_FOLLOWED,
        said: Some(format!(
            "lost touch with {} while this job was being sent; it may be running there, so it was \
             not run here",
            job.on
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
struct Ready {
    req: Request,
    repo_id: String,
    tree: PathBuf,
    listed: jobfiles::Listed,
}

/// Read what a send needs, or why the job runs here: everything this machine can tell without
/// asking the other one.
fn ready(places: &Places, home: &Path, job: &ToSend) -> Result<Ready, String> {
    let list_path = places
        .requests
        .join(&job.box_name)
        .join(format!("{}.files", job.id));
    let req = request_of(places, job).ok_or("its request could not be read again")?;
    let repo = crate::repos::repo_for_box(&job.box_name);
    let repo_id = repo
        .as_ref()
        .map(|r| r.id.clone())
        .unwrap_or_else(|| job.box_name.clone());
    if !repo.as_ref().is_some_and(|r| r.jobs_may_leave) {
        return Err(format!(
            "jobs of {repo_id} may not leave this machine (its page has the switch)"
        ));
    }
    if crate::machine::call::peer_named(home, &job.on).is_none() {
        return Err(format!(
            "{} is not a machine this one is paired with",
            job.on
        ));
    }
    let list = crate::boxfile::read(&list_path, MAX_LIST_BYTES)
        .map_err(|_| "this box sent no list of its files")?;
    let name = crate::util::Name::new(&job.box_name)
        .ok_or_else(|| crate::util::box_name_refusal(&job.box_name))?;
    let tree = PathBuf::from(format!("{}/tree", crate::fleet::box_root(&name)));
    let listed = jobfiles::listed(&tree, &list)
        .map_err(|e| format!("this box's checkout could not be read ({e})"))?;
    Ok(Ready {
        req,
        repo_id,
        tree,
        listed,
    })
}

/// What the other machine says of a job it is offered.
enum Asked {
    /// It has the job.
    Has(Started),
    /// The job is on its way in.
    Taking,
    /// It does not have it, and lacks these files.
    Lacks(OfferAnswer),
    /// It will never run it.
    GaveUp(String),
    /// Anything else: a refusal, or no answer.
    No(String),
}

/// Offer the job, or with nothing `ready` only ask after it.
fn ask_offer(far: &Live, ready: Option<&Ready>) -> Asked {
    let ask = OfferAsk {
        id: far.id.to_string(),
        from_box: far.from_box.to_string(),
        from_repo: ready.map(|r| r.repo_id.clone()).unwrap_or_default(),
        files: ready.map(|r| r.listed.entries.clone()).unwrap_or_default(),
    };
    let Ok(body) = serde_json::to_vec(&ask) else {
        return Asked::No("its list could not be written".into());
    };
    let machine = &far.peer.name;
    let reply = match far.post(OFFER_PATH, &body, MAX_HEADER_BYTES) {
        Err(why) => return Asked::No(format!("{machine} did not answer: {why}")),
        Ok(r) if r.status == GIVEN_UP => return Asked::GaveUp(r.said()),
        Ok(r) if r.status != 200 => return Asked::No(r.said()),
        Ok(r) => r,
    };
    match serde_json::from_slice::<OfferAnswer>(&reply.body) {
        Err(_) => Asked::No(format!("{machine} answered the offer unreadably")),
        Ok(OfferAnswer {
            already: Some(started),
            ..
        }) => Asked::Has(started),
        Ok(answer) if answer.taking => Asked::Taking,
        Ok(answer) => match refuses(machine, &answer, std::env::consts::ARCH) {
            Some(why) => Asked::No(why),
            None => Asked::Lacks(answer),
        },
    }
}

/// How sending a job's files went.
enum Went {
    /// The other machine has the job.
    Taken(Started),
    /// It does not: it refused, or the bytes stopped short, and it starts nothing on part of them.
    No(String),
    /// Every byte went, and what became of them is not known.
    Unknown(String),
}

/// Send the job with the files `crossing`.
fn send_files(far: &Live, ready: &Ready, crossing: &[Entry]) -> Went {
    let req = &ready.req;
    let cwd = Path::new(&req.cwd)
        .strip_prefix(&ready.tree)
        .ok()
        .and_then(|p| p.to_str())
        .unwrap_or("")
        .to_string();
    let header = SendJob {
        id: far.id.to_string(),
        from_box: far.from_box.to_string(),
        from_repo: ready.repo_id.clone(),
        class: req.class.clone(),
        cores: req.cores,
        min: req.min,
        argv: req.argv.clone(),
        cwd,
        files: ready
            .listed
            .entries
            .iter()
            .map(|e| e.path.clone())
            .collect(),
    };
    let Ok(head) = serde_json::to_vec(&header) else {
        return Went::No("the job could not be written".into());
    };
    let mut all_went = false;
    let reply = crate::machine::call::call(
        far.home,
        far.peer,
        "POST",
        SEND_PATH,
        crate::machine::call::Body {
            content_type: "application/octet-stream",
            len: 8 + head.len() as u64 + jobfiles::tar_len(crossing),
            write: &mut |w| {
                w.write_all(&(head.len() as u64).to_be_bytes())?;
                w.write_all(&head)?;
                let written = jobfiles::write_tar(&ready.tree, crossing, w);
                all_went = written.is_ok();
                written
            },
        },
        crate::machine::call::Wait {
            for_answer: SEND_WAIT,
            max_reply: 1 << 20,
        },
    );
    let machine = &far.peer.name;
    match reply {
        Err(why) if all_went => Went::Unknown(format!("sending to {machine} failed: {why}")),
        Err(why) => Went::No(format!("sending to {machine} failed: {why}")),
        Ok(r) if r.status == 200 => match serde_json::from_slice(&r.body) {
            Ok(started) => Went::Taken(started),
            Err(_) => Went::Unknown(format!("{machine} answered the job unreadably")),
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

/// The status of a refusal that is for good: this machine gave the job up, and whatever of it
/// still arrives here is never run.
pub const GIVEN_UP: u16 = 410;

/// What this machine keeps of a job another one sent, for [`KEEP_OUTPUT`], so that it answers for
/// that id the same way every time and starts it once: `private/machine/visiting-sent/<box>/<id>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Taken {
    /// Its window was opened, or was about to be when this was written.
    Started(Started),
    GivenUp,
}

/// What is kept of job `id`; one that cannot be read is of a job that may have been started.
fn taken(home: &Path, box_name: &str, id: &str) -> Option<Taken> {
    match crate::util::read_json_or_why::<Taken>(&sent_mark(home, box_name, id)) {
        Ok(kept) => kept,
        Err(_) => Some(Taken::Started(Started {
            visiting_box: box_name.to_string(),
            ..Started::default()
        })),
    }
}

fn keep(home: &Path, box_name: &str, id: &str, what: &Taken) -> Result<(), Refused> {
    crate::jobs::write_json(&sent_mark(home, box_name, id), what)
        .map_err(|e| (500, format!("the job could not be recorded here: {e}")))
}

fn given_up(machine: &str) -> Refused {
    (
        GIVEN_UP,
        format!("{machine} gave this job up, and did not run it"),
    )
}

/// What [`Held`] is held by while a job is taken, stopped, or answered for.
fn one_job(peer: &crate::machine::pair::Peer, from_box: &str, id: &str) -> String {
    format!("{}/{from_box}/{id}", peer.fleet_id)
}

fn not_taking(machine: &str) -> Refused {
    (
        503,
        format!("{machine} does not take jobs from other machines now"),
    )
}

/// Where the list of a visiting box's files from its last job is kept, to know what is gone.
fn last_files(home: &Path, box_name: &str) -> PathBuf {
    crate::state::home::machine(home)
        .join("visiting-files")
        .join(format!("{box_name}.json"))
}

/// The visiting box's checkout, as skein reaches it.
fn tree_of(v: &crate::repos::visiting::Visiting) -> Result<PathBuf, (u16, String)> {
    let name = crate::util::Name::checked(&v.box_name).map_err(|e| (400, e))?;
    Ok(PathBuf::from(format!(
        "{}/tree",
        crate::fleet::box_root(&name)
    )))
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
        already: None,
        taking: false,
    };
    let Some(_one) = Held::within(&one_job(peer, &ask.from_box, &ask.id), Duration::ZERO) else {
        return Ok(OfferAnswer {
            taking: true,
            ..answer
        });
    };
    let known = visiting_of(home, peer, &ask.from_box).ok();
    if let Some(v) = &known {
        match taken(home, &v.box_name, &ask.id) {
            Some(Taken::Started(started)) => {
                return Ok(OfferAnswer {
                    already: Some(started),
                    ..answer
                })
            }
            Some(Taken::GivenUp) => return Err(given_up(&status.machine)),
            None => {}
        }
    }
    let lacking = lacks(home, peer, ask, &status);
    if let (Err(_), Some(v)) = (&lacking, &known) {
        let _ = keep(home, &v.box_name, &ask.id, &Taken::GivenUp);
    }
    Ok(OfferAnswer {
        lacking: lacking?,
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
    let tree = tree_of(&v)?;
    let lacking = match jobfiles::lacking(&tree, &ask.files) {
        Ok(l) => l,
        // No checkout yet: the box has never run a job. Everything is lacked.
        Err(_) => ask.files.iter().map(|e| e.path.clone()).collect(),
    };
    let wanted: BTreeSet<&String> = lacking.iter().collect();
    let need: u64 = ask
        .files
        .iter()
        .filter(|e| wanted.contains(&e.path))
        .map(|e| e.size)
        .sum();
    match no_room(&status.machine, &tree, need) {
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
) -> Result<Started, Refused> {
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
    let _one = Held::wait(&one_job(peer, &job.from_box, &job.id));
    let status = crate::machine::status();
    let known = visiting_of(home, peer, &job.from_box).ok();
    match known.and_then(|v| taken(home, &v.box_name, &job.id)) {
        Some(Taken::Started(started)) => {
            // Read to its end, so the answer finds the sender listening.
            let _ = std::io::copy(body, &mut std::io::sink());
            return Ok(started);
        }
        Some(Taken::GivenUp) => return Err(given_up(&status.machine)),
        None => {}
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
    start_sent(home, &v, &job, body).inspect_err(|_| {
        let _ = keep(home, &v.box_name, &job.id, &Taken::GivenUp);
    })
}

/// Take in and start a job that is new here. An error is one that did not start and never will.
fn start_sent(
    home: &Path,
    v: &crate::repos::visiting::Visiting,
    job: &SendJob,
    body: &mut dyn std::io::Read,
) -> Result<Started, Refused> {
    let staged = jobfiles::stage(&incoming(home, &v.box_name).join(&job.id), body)
        .map_err(|e| (422, format!("its files were refused: {e}")))?;
    crate::fleet::start_visiting_box(v)
        .map_err(|e| (503, format!("its visiting box would not start: {e}")))?;
    let name = crate::util::Name::checked(&v.box_name).map_err(|e| (400, e))?;
    let tree = tree_of(v)?;
    // One job's files at a time, until its window is open: the checkout is every job's of that box.
    let _placing = Held::wait(&v.box_name);
    let placed = staged
        .place(&tree)
        .map_err(|e| (422, format!("its files were refused: {e}")))?;
    let (deleted, not_deleted) = match delete_gone(home, &v.box_name, &tree, &job.files) {
        Ok(deleted) => (deleted, String::new()),
        Err(why) => (0, why),
    };
    let cwd = job
        .cwd
        .split('/')
        .all(|p| !p.is_empty() && p != "." && p != "..")
        .then(|| tree.join(&job.cwd))
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| tree.clone());
    let mut started = Started {
        visiting_box: v.box_name.clone(),
        window: String::new(),
        placed,
        deleted,
        not_deleted,
    };
    // Before the window: from here on a repeat of this send is answered with the job rather than
    // started, and a wrapper that never starts is found out (SKEIN-1830). Without it nothing opens,
    // and the job runs on the sending machine instead.
    keep(home, &v.box_name, &job.id, &Taken::Started(started.clone()))?;
    match crate::fleet::open_window(
        &name,
        &format!("job-{}", job.id),
        &cwd.to_string_lossy(),
        &wrapper_argv(job),
    ) {
        Ok(window) => {
            started.window = window;
            let _ = keep(home, &v.box_name, &job.id, &Taken::Started(started.clone()));
        }
        // Opened or not is not known, so it did not start only if it can be given up.
        Err(e) => {
            let drop = crate::jobs::box_requests_dir(&v.box_name);
            if give_up(Path::new(&drop), &job.id) == Ok(true) {
                return Err((500, e));
            }
        }
    }
    Ok(started)
}

/// Delete from the visiting box's checkout `tree` what its last job had and this one's `files` do
/// not, and record `files` for the next. Answers how many went. While the last job's list is there
/// and cannot be read, nothing is deleted and the list is left, since only it says which files here
/// came from the other machine; `Err` is that, in words for that machine.
fn delete_gone(home: &Path, box_name: &str, tree: &Path, files: &[String]) -> Result<u64, String> {
    let list = last_files(home, box_name);
    let before: Vec<String> = crate::util::read_json_or_why(&list)
        .map_err(|why| {
            format!(
                "it cannot read the list of what your last job left in its checkout ({why}), so \
                 files you deleted since then may still be there. Once that checkout is as you \
                 want it, remove that list there"
            )
        })?
        .unwrap_or_default();
    let now: BTreeSet<&String> = files.iter().collect();
    let gone: Vec<String> = before.into_iter().filter(|p| !now.contains(p)).collect();
    let deleted = jobfiles::delete(tree, &gone).unwrap_or(0);
    let _ = crate::jobs::write_json(&list, &files);
    Ok(deleted)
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
                if let Err(e) = crate::repos::visiting::forget(home, &v.box_name) {
                    kept.push(format!("{}: {e}", v.box_name));
                }
            }
            Err(e) => kept.push(format!("{}: {e}", v.box_name)),
        }
    }
    kept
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

/// The head of an answer to [`OUTPUT_PATH`], ahead of the output's bytes ([`output_reply`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OutputHead {
    /// The offset the bytes start at.
    pub from: u64,
    /// How many bytes follow the head.
    pub len: u64,
    /// The output's whole length when it was read.
    pub size: u64,
    /// The job's status once it has ended there; its output is then whole at `size`.
    #[serde(default)]
    pub ended: Option<i32>,
    /// Its wrapper never started there and never will: given up ([`give_up`]), so its command was
    /// not run (SKEIN-1830).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_started: bool,
    /// It started and has no status, and its wrapper is gone, so it will never have one: its box
    /// or session stopped, or it was killed. `size` is then all the output there will be.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lost: bool,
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

/// The mark that the sending machine read a job's output: its modification time is when.
fn read_mark(home: &Path, box_name: &str, id: &str) -> PathBuf {
    crate::state::home::machine(home)
        .join("visiting-read")
        .join(box_name)
        .join(id)
}

/// Where [`Taken`] is kept for a job: its modification time is when its window was opened here, and
/// what [`START_WITHIN`] counts from. Written before the window opens, so a job whose output is
/// asked for always has it.
fn sent_mark(home: &Path, box_name: &str, id: &str) -> PathBuf {
    crate::state::home::machine(home)
        .join("visiting-sent")
        .join(box_name)
        .join(id)
}

/// Give job `id` up as never started, unless its wrapper has started: answers whether it is given
/// up, so its command never runs. The two sides each make their own file and then look for the
/// other's: the wrapper makes `<id>.out` and then refuses to run if `<id>.given-up` is there, and
/// this makes `<id>.given-up` and then looks for `<id>.out`. Whichever looks second sees the
/// other's file, so a job read here as given up is one whose wrapper, if it ever starts, will not
/// run its command; one that started in between runs on, or refuses and says so in its own output.
/// A drop-box that is not there is given up too: the wrapper refuses to run where its output
/// cannot be kept.
pub fn give_up(drop: &Path, id: &str) -> Result<bool, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = match crate::boxfile::Dir::open(drop) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(format!("its drop-box could not be read: {e}")),
    };
    let started = |dir: &crate::boxfile::Dir| {
        !matches!(std::fs::symlink_metadata(dir.path(format!("{id}.out"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    };
    if started(&dir) {
        return Ok(false);
    }
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.path(format!("{id}.given-up")))
    {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("it could not be given up: {e}")),
    }
    Ok(!started(&dir))
}

/// [`read_output`], and whether the job never started: nothing there, no status, and either given
/// up already or its window opened at `sent_at` more than [`START_WITHIN`] before `now`. A job with
/// no `sent_at` is given up only once something else gave it up.
pub fn read_sent_output(
    drop: &Path,
    id: &str,
    from: u64,
    sent_at: Option<std::time::SystemTime>,
    now: std::time::SystemTime,
) -> Result<(OutputHead, Vec<u8>), String> {
    let (mut head, bytes) = read_output(drop, id, from)?;
    if head.size == 0
        && head.ended.is_none()
        && (older_than(sent_at, now, START_WITHIN)
            || std::fs::symlink_metadata(drop.join(format!("{id}.given-up"))).is_ok())
    {
        head.not_started = give_up(drop, id)?;
    }
    Ok((head, bytes))
}

/// The output of a job `peer` sent here, past `ask.from`, at most [`OUTPUT_CHUNK`] of it, and its
/// status once it has ended, or that it never started ([`read_sent_output`]). Marks it read, for
/// [`sweep`].
pub fn output(
    home: &Path,
    peer: &crate::machine::pair::Peer,
    ask: &Follow,
) -> Result<(OutputHead, Vec<u8>), Refused> {
    if !crate::jobs::id_is_nameable(&ask.id) {
        return Err((400, "that is not a job's id".into()));
    }
    let v = visiting_of(home, peer, &ask.from_box)?;
    let mark = read_mark(home, &v.box_name, &ask.id);
    if let Some(dir) = mark.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&mark, b"");
    if taken(home, &v.box_name, &ask.id) == Some(Taken::GivenUp) {
        let never = OutputHead {
            from: ask.from,
            not_started: true,
            ..OutputHead::default()
        };
        return Ok((never, Vec::new()));
    }
    read_sent_output(
        Path::new(&crate::jobs::box_requests_dir(&v.box_name)),
        &ask.id,
        ask.from,
        modified(&sent_mark(home, &v.box_name, &ask.id)),
        std::time::SystemTime::now(),
    )
    .map_err(|e| (500, e))
}

/// Job `id`'s output in the drop-box `drop`, past `from`. The status is read **before** the
/// output, and the wrapper writes it only after its last byte, so a job read as ended has all of
/// its output at `size`. Both are files the box wrote, so both are read as `boxfile` reads one.
///
/// The wrapper holds the lock on `<id>.out` from before the file has that name until it exits, and
/// the kernel lets go of it however the wrapper ended. So one whose lock is free, looked at before
/// the status is, and that has no status, is [`OutputHead::lost`]; as is one whose output is
/// shorter than was already read from it, or gone.
pub fn read_output(drop: &Path, id: &str, from: u64) -> Result<(OutputHead, Vec<u8>), String> {
    use std::io::{Read, Seek, SeekFrom};
    let nothing = |ended| {
        Ok((
            OutputHead {
                from,
                ended,
                lost: from > 0 && ended.is_none(),
                ..OutputHead::default()
            },
            Vec::new(),
        ))
    };
    let Ok(dir) = crate::boxfile::Dir::open(drop) else {
        return nothing(None);
    };
    let opened = crate::boxfile::open(&dir.path(format!("{id}.out")));
    let gone = matches!(&opened, Ok((file, _)) if wrapper_gone(file));
    let ended = crate::boxfile::read_text(&dir.path(format!("{id}.exit")), 64)
        .ok()
        .and_then(|t| t.trim().parse::<i32>().ok());
    let mut file = match opened {
        Ok((file, _)) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return nothing(ended),
        Err(e) => return Err(format!("its output could not be read: {e}")),
    };
    let size = file
        .metadata()
        .map_err(|e| format!("its output could not be read: {e}"))?
        .len();
    let mut bytes = Vec::new();
    if from < size {
        file.seek(SeekFrom::Start(from))
            .map_err(|e| format!("its output could not be read: {e}"))?;
        file.take(OUTPUT_CHUNK.min(size - from))
            .read_to_end(&mut bytes)
            .map_err(|e| format!("its output could not be read: {e}"))?;
    }
    Ok((
        OutputHead {
            from,
            len: bytes.len() as u64,
            size,
            ended,
            not_started: false,
            lost: ended.is_none() && (gone || from > size),
        },
        bytes,
    ))
}

/// Whether the wrapper that made the output `file` has exited: it holds the file's lock until then.
/// A filesystem that keeps no locks cannot say so.
fn wrapper_gone(file: &std::fs::File) -> bool {
    crate::state::locks::try_take(file).unwrap_or(false)
}

/// The body of an answer to [`OUTPUT_PATH`]: the head's length in eight bytes, the head, the bytes.
pub fn output_reply(head: &OutputHead, bytes: &[u8]) -> Vec<u8> {
    let head = serde_json::to_vec(head).unwrap_or_default();
    let mut out = Vec::with_capacity(8 + head.len() + bytes.len());
    out.extend_from_slice(&(head.len() as u64).to_be_bytes());
    out.extend_from_slice(&head);
    out.extend_from_slice(bytes);
    out
}

/// [`output_reply`] read back; `None` when it is not one, or its bytes are not as long as it says.
pub fn parse_output_reply(body: &[u8]) -> Option<(OutputHead, Vec<u8>)> {
    let len = u64::from_be_bytes(body.get(..8)?.try_into().ok()?) as usize;
    let head: OutputHead = serde_json::from_slice(body.get(8..8usize.checked_add(len)?)?).ok()?;
    let bytes = body.get(8 + len..)?.to_vec();
    (bytes.len() as u64 == head.len).then_some((head, bytes))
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
    let _one = Held::within(&one_job(peer, &ask.from_box, &ask.id), STOP_WAIT)
        .ok_or_else(|| (409, "the job is still arriving here".to_string()))?;
    let drop = crate::jobs::box_requests_dir(&v.box_name);
    match taken(home, &v.box_name, &ask.id) {
        Some(Taken::GivenUp) => return Ok(()),
        None if !Path::new(&drop).join(format!("{}.out", ask.id)).exists() => {
            return keep(home, &v.box_name, &ask.id, &Taken::GivenUp)
        }
        _ => {}
    }
    if give_up(Path::new(&drop), &ask.id).map_err(|e| (500, e))? {
        return Ok(());
    }
    crate::jobs::stop_from_cockpit(&v.box_name, &ask.id)
        .map(|_| ())
        .map_err(|why| (409, why))
}

/// What a follower asks of the far machine: [`OUTPUT_PATH`] and [`STOP_PATH`] over the machine
/// port in skein-server ([`follow_live`]); a test's own stand-in otherwise.
pub trait Far {
    fn output(&mut self, from: u64) -> Result<(OutputHead, Vec<u8>), String>;
    fn stop(&mut self) -> Result<(), String>;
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

/// Follow one job sent to `machine`: append its output to `<dir>/<id>.out` from where that file
/// ends, until it ends there, and then write `<id>.end`. Tells the far machine to stop it once
/// `watch.stopped` says so, which is checked before whether its wrapper is still here, so a wrapper
/// cancelled and gone still has its job stopped. Answers the end written, or `None` when its
/// wrapper left first: nobody is reading, and the far machine stops it in [`UNREAD_STOP`].
pub fn follow(
    dir: &Path,
    id: &str,
    machine: &str,
    far: &mut dyn Far,
    watch: &Watch,
) -> Option<End> {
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
        Some(end)
    };
    let mut heard = std::time::Instant::now();
    let mut stop_asked: Option<std::time::Instant> = None;
    let mut stop_told = false;
    loop {
        if (watch.stopped)() {
            let at = *stop_asked.get_or_insert_with(std::time::Instant::now);
            if !stop_told {
                match far.stop() {
                    Ok(()) => stop_told = true,
                    Err(why) if at.elapsed() >= watch.lost_after => {
                        return finish(
                            STOPPED,
                            Some(format!(
                                "stopped here, but {machine} did not stop it ({why}); it may still \
                                 be running there"
                            )),
                            offset,
                        )
                    }
                    Err(_) => {}
                }
            } else if at.elapsed() >= watch.lost_after {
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
            Ok((head, bytes)) => {
                heard = std::time::Instant::now();
                if head.from == offset && !bytes.is_empty() {
                    let mut f = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&out)
                        .ok()?;
                    f.write_all(&bytes).ok()?;
                    offset += bytes.len() as u64;
                    continue;
                }
                if let Some(exit) = head.ended.filter(|_| offset >= head.size) {
                    return finish(exit, None, offset);
                }
                if head.not_started {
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
                if head.lost && offset >= head.size {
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
            Err(_) if heard.elapsed() >= watch.lost_after => {
                return finish(
                    NOT_FOLLOWED,
                    Some(format!(
                        "lost touch with {machine}; the job may still be running there"
                    )),
                    offset,
                );
            }
            Err(_) => {}
        }
        std::thread::sleep(watch.poll);
    }
}

/// The far machine over its machine port.
struct Live<'a> {
    home: &'a Path,
    peer: &'a crate::machine::pair::Peer,
    from_box: &'a str,
    id: &'a str,
}

impl Live<'_> {
    fn post(
        &self,
        path: &str,
        body: &[u8],
        max_reply: u64,
    ) -> Result<crate::machine::call::Reply, String> {
        crate::machine::call::call(
            self.home,
            self.peer,
            "POST",
            path,
            crate::machine::call::Body {
                content_type: "application/json",
                len: body.len() as u64,
                write: &mut |w| w.write_all(body),
            },
            crate::machine::call::Wait {
                for_answer: OFFER_WAIT,
                max_reply,
            },
        )
    }

    fn ask(&self, path: &str, from: u64, max_reply: u64) -> Result<Vec<u8>, String> {
        let body = serde_json::to_vec(&Follow {
            from_box: self.from_box.to_string(),
            id: self.id.to_string(),
            from,
        })
        .map_err(|e| e.to_string())?;
        let reply = self.post(path, &body, max_reply)?;
        match reply.status {
            200 => Ok(reply.body),
            _ => Err(reply.said()),
        }
    }
}

impl Far for Live<'_> {
    fn output(&mut self, from: u64) -> Result<(OutputHead, Vec<u8>), String> {
        let body = self.ask(OUTPUT_PATH, from, OUTPUT_CHUNK + (64 << 10))?;
        parse_output_reply(&body).ok_or_else(|| format!("{} answered unreadably", self.peer.name))
    }

    fn stop(&mut self) -> Result<(), String> {
        self.ask(STOP_PATH, 0, 64 << 10).map(|_| ())
    }
}

/// Whether the owner stopped `job` here, or its wrapper cancelled it: the queue says so, or, before
/// the tick has read it, the wrapper's own request does. An error naming the queue when it cannot
/// be read and the request does not say so: a Stop may stand in it, and this cannot tell.
fn stopped_here(places: &Places, job: &ToSend) -> Result<bool, String> {
    let queue = crate::jobs::read_queue(&places.queue);
    let stopped = |q: &crate::jobs::Queue| {
        q.jobs.iter().any(|j| {
            j.box_name == job.box_name
                && j.id == job.id
                && (j.state == "stopped" || j.state == "cancelled")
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
    machine: &str,
    far: &mut dyn Far,
    poll: Duration,
    lost_after: Duration,
) -> Option<End> {
    let dir = crate::jobs::remote::remote_dir(places, &job.box_name);
    let alive = || crate::jobs::wrapper_alive(&places.cgroups, &job.box_name, job.pid, job.started);
    let said = std::cell::Cell::new(false);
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
        machine,
        far,
        &Watch {
            alive: &alive,
            stopped: &stopped,
            poll,
            lost_after,
        },
    )
}

/// Follow one `sent` job in skein-server ([`follow_job`] against the machine port).
fn follow_live(places: &Places, home: &Path, job: &ToSend) {
    let dir = crate::jobs::remote::remote_dir(places, &job.box_name);
    let Some(peer) = crate::machine::call::peer_named(home, &job.on) else {
        let end = dir.join(format!("{}.end", job.id));
        if !end.exists() && std::fs::create_dir_all(&dir).is_ok() {
            let size = std::fs::metadata(dir.join(format!("{}.out", job.id)))
                .map(|m| m.len())
                .unwrap_or(0);
            let _ = crate::jobs::write_json(
                &end,
                &End {
                    exit: NOT_FOLLOWED,
                    said: Some(format!(
                        "{} is no longer paired with this machine; the job may still be running \
                         there",
                        job.on
                    )),
                    size,
                },
            );
        }
        return;
    };
    let mut far = Live {
        home,
        peer: &peer,
        from_box: &job.box_name,
        id: &job.id,
    };
    follow_job(
        places,
        job,
        &peer.name,
        &mut far,
        Duration::from_millis(500),
        LOST_AFTER,
    );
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
/// output nobody asked for in [`UNREAD_STOP`] is stopped (asked once each [`UNREAD_STOP`]), and the
/// output of one that ended [`KEEP_OUTPUT`] ago is removed, as are a never-started job's
/// `<id>.given-up` and the marks of windows opened, past the same age. On the machine that sent
/// them: output brought back [`KEEP_OUTPUT`] ago is removed.
pub fn sweep(home: &Path, places: &Places, now: std::time::SystemTime) {
    for v in crate::repos::visiting::all(home) {
        let drop = places.requests.join(&v.box_name);
        let Ok(names) = std::fs::read_dir(&drop) else {
            continue;
        };
        for name in names.flatten() {
            // A job given up as never started has no output to go with it (SKEIN-1830).
            if name
                .file_name()
                .to_str()
                .is_some_and(|n| n.ends_with(".given-up"))
                && older_than(modified(&name.path()), now, KEEP_OUTPUT)
            {
                let _ = std::fs::remove_file(name.path());
                continue;
            }
            let Some(id) = name
                .file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".out"))
                .filter(|id| crate::jobs::id_is_nameable(id))
                .map(str::to_string)
            else {
                continue;
            };
            let out = drop.join(format!("{id}.out"));
            let exit = drop.join(format!("{id}.exit"));
            let mark = read_mark(home, &v.box_name, &id);
            if exit.exists() {
                if older_than(modified(&exit), now, KEEP_OUTPUT) {
                    let _ = std::fs::remove_file(&out);
                    let _ = std::fs::remove_file(&exit);
                    let _ = std::fs::remove_file(&mark);
                    let _ = std::fs::remove_file(drop.join(format!("{id}.given-up")));
                }
                continue;
            }
            // Lost: nothing is left to stop, and its output is kept as an ended job's is.
            if crate::boxfile::open(&out).is_ok_and(|(file, _)| wrapper_gone(&file)) {
                if older_than(modified(&out), now, KEEP_OUTPUT) {
                    let _ = std::fs::remove_file(&out);
                    let _ = std::fs::remove_file(&mark);
                }
                continue;
            }
            let read = modified(&mark).or_else(|| modified(&out));
            if older_than(read, now, UNREAD_STOP)
                && crate::jobs::ask_owner_stop(places, &v.box_name, &id).is_ok()
            {
                if let Some(dir) = mark.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&mark, b"");
            }
        }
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
    // The marks of windows opened here, each kept as long as the output it would explain.
    let sent = crate::state::home::machine(home).join("visiting-sent");
    for b in std::fs::read_dir(&sent).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(b.path()).into_iter().flatten().flatten() {
            if older_than(modified(&f.path()), now, KEEP_OUTPUT) {
                let _ = std::fs::remove_file(f.path());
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
    /// As it paired: what `--on` takes.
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
        let leaves = !machines.is_empty()
            && crate::repos::repo_for_box(&name).is_some_and(|r| r.jobs_may_leave);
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

    /// **A far job's output is read from any offset, and it reads as ended only with its status
    /// file there, whose answer survives the trip.** What would make it fail: the offset ignored (the
    /// same bytes sent twice), the status read after the output (a job could read ended with its
    /// last bytes missing, which the order of reads here cannot show, but the head's `size` does),
    /// or a reply whose head and bytes do not round-trip.
    #[test]
    fn a_far_jobs_output_is_read_by_offset_and_ends_with_its_status() {
        let dir = crate::testutil::tempdir();
        let (head, bytes) = read_output(&dir, "j-1", 0).unwrap();
        assert_eq!((head.size, head.ended, bytes.len()), (0, None, 0));
        std::fs::write(dir.join("j-1.out"), b"one\ntwo\n").unwrap();
        let (head, bytes) = read_output(&dir, "j-1", 4).unwrap();
        assert_eq!(bytes, b"two\n");
        assert_eq!(
            (head.from, head.len, head.size, head.ended),
            (4, 4, 8, None)
        );
        std::fs::write(dir.join("j-1.exit"), b"3\n").unwrap();
        let (head, bytes) = read_output(&dir, "j-1", 8).unwrap();
        assert_eq!((head.ended, bytes.len()), (Some(3), 0));
        let reply = output_reply(&head, b"");
        assert_eq!(parse_output_reply(&reply), Some((head.clone(), Vec::new())));
        let mut cut = output_reply(&OutputHead { len: 5, ..head }, b"abc");
        assert_eq!(
            parse_output_reply(&cut),
            None,
            "a reply shorter than it says"
        );
        cut.truncate(3);
        assert_eq!(parse_output_reply(&cut), None);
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

    impl Far for Played {
        fn output(&mut self, from: u64) -> Result<(OutputHead, Vec<u8>), String> {
            if !self.answers {
                return Err("nothing answered".into());
            }
            let from = from as usize;
            let bytes = self.output[from.min(self.output.len())..]
                .iter()
                .take(self.chunk)
                .cloned()
                .collect::<Vec<u8>>();
            Ok((
                OutputHead {
                    from: from as u64,
                    len: bytes.len() as u64,
                    size: self.output.len() as u64,
                    ended: self.exit,
                    not_started: false,
                    lost: false,
                },
                bytes,
            ))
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
        let end = follow(&dir, "j-1", "mini-01", &mut far, &watch(&yes, &no)).unwrap();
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
        let end = follow(&dir, "j-2", "mini-01", &mut silent, &watch(&yes, &no)).unwrap();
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
        let end = follow(&dir, "j-3", "mini-01", &mut running, &watch(&no, &yes)).unwrap();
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
        assert_eq!(
            follow(&dir, "j-4", "mini-01", &mut unread, &watch(&no, &no)),
            None
        );
        assert!(!dir.join("j-4.end").exists());
    }

    /// **A job whose wrapper never started there ends here, once [`START_WITHIN`] has passed since
    /// its window opened, with the sentence saying it was not run, and the far side has given it up
    /// so a wrapper starting late does not run it** (SKEIN-1830). The far side is the real one,
    /// [`read_sent_output`] over a drop-box with no `<id>.out`. What would make it fail: the far
    /// side answering an empty output with nothing more, as it did (the follower asks until the
    /// stand-in stops answering, and ends "lost touch"), or the job read as not started without
    /// `<id>.given-up` made (a late wrapper would run it after the sending side said it did not).
    #[test]
    fn a_job_whose_wrapper_never_started_there_ends_here_saying_it_was_not_run() {
        struct NeverStarted {
            drop: PathBuf,
            sent_at: std::time::SystemTime,
            asks: u32,
        }
        impl Far for NeverStarted {
            fn output(&mut self, from: u64) -> Result<(OutputHead, Vec<u8>), String> {
                self.asks += 1;
                if self.asks > 200 {
                    return Err("the stand-in stopped answering".into());
                }
                read_sent_output(
                    &self.drop,
                    "j-1",
                    from,
                    Some(self.sent_at),
                    std::time::SystemTime::now(),
                )
            }
            fn stop(&mut self) -> Result<(), String> {
                Err("not asked".into())
            }
        }
        let (drop, back) = (crate::testutil::tempdir(), crate::testutil::tempdir());
        let mut far = NeverStarted {
            drop: drop.to_path_buf(),
            sent_at: std::time::SystemTime::now() - START_WITHIN - Duration::from_secs(1),
            asks: 0,
        };
        let (yes, no) = (|| true, || false);
        let end = follow(&back, "j-1", "mini-01", &mut far, &watch(&yes, &no)).unwrap();
        assert_eq!(
            (end.exit, end.said.as_deref()),
            (
                NOT_FOLLOWED,
                Some("the job did not start on mini-01; it was not run there")
            )
        );
        assert!(
            drop.join("j-1.given-up").exists(),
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
                    "mini-01",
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
    /// stop, and an ended job's output goes after [`KEEP_OUTPUT`]; on the machine that sent it,
    /// output brought back that long ago goes.** What would make it fail: the unread rule reading
    /// anything but the read mark (a job read a minute ago stopped), the stop not asked of the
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
        // j-read's output was asked for just now; j-run's not since it was written, long ago.
        let mark = read_mark(&home, &v.box_name, "j-read");
        std::fs::create_dir_all(mark.parent().unwrap()).unwrap();
        std::fs::write(&mark, b"").unwrap();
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
        assert!(!drop.join("j-lost.out").exists() && !back.join("j-9.out").exists());
        std::mem::drop(running);
    }

    /// **A job whose wrapper is gone there with no status ends here saying that machine lost it,
    /// with the output it had; stopped from here, it ends as stopped.** The far side is the real
    /// one, [`read_sent_output`] over a drop-box. What would make it fail: `lost` not said while
    /// the lock is free (the stand-in stops answering, and it ends "lost touch … may still be
    /// running there"), or said while the wrapper still holds it.
    #[test]
    fn a_job_lost_by_the_machine_that_ran_it_ends_here_saying_so() {
        struct There {
            drop: PathBuf,
            asks: u32,
        }
        impl Far for There {
            fn output(&mut self, from: u64) -> Result<(OutputHead, Vec<u8>), String> {
                self.asks += 1;
                match self.asks > 50 {
                    true => Err("the stand-in stopped answering".into()),
                    false => {
                        let now = std::time::SystemTime::now();
                        read_sent_output(&self.drop, "j-1", from, Some(now), now)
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
        let (head, _) = read_output(&drop, "j-1", 0).unwrap();
        assert!(!head.lost, "lost while its wrapper runs");
        std::mem::drop(wrapper);

        let ended = |stopped: &dyn Fn() -> bool| {
            let back = crate::testutil::tempdir();
            let mut there = There {
                drop: drop.to_path_buf(),
                asks: 0,
            };
            let end = follow(
                &back,
                "j-1",
                "mini-01",
                &mut there,
                &watch(&|| true, stopped),
            );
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
        assert!(read_output(&drop, "j-1", 100).unwrap().0.lost, "it shrank");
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
            send(&places, &home, &job),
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
            send(&places, &home, &job),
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
            already: None,
            taking: false,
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
        };
        let ask = |size: u64| OfferAsk {
            id: format!("j-{size}"),
            from_box: "synapse-amber".into(),
            from_repo: "synapse".into(),
            files: vec![Entry {
                path: "big.bin".into(),
                size,
                mtime: 1,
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
        };
        let ask = OfferAsk {
            id: "j-1".into(),
            from_box: "synapse-amber".into(),
            from_repo: "synapse".into(),
            files: vec![Entry {
                path: "Cargo.toml".into(),
                size: 1,
                mtime: 1,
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
        assert!(crate::repos::visiting::for_box("visiting-f1ee7abc-synapse-amber").is_some());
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

    /// **A job whose send ended without an answer runs here only once the other machine says it
    /// never will there; with no word of it, it ends here saying it may run there; and a skein
    /// started again in the middle asks rather than runs it.**
    ///
    /// The far machine is a stand-in on loopback that takes the job's bytes and closes, and then
    /// answers the next offers as each case says.
    ///
    /// What would make it fail: a send with no answer taken as one that did not arrive (`Here`, and
    /// the job runs on both), the job sent a second time where the first arrived, or the note not
    /// written, or not read, before anything else is decided.
    #[test]
    fn a_job_whose_send_had_no_answer_runs_here_only_if_it_never_will_there() {
        use std::sync::atomic::{AtomicU32, Ordering};
        #[derive(Clone, Copy, PartialEq, Debug)]
        enum Then {
            HasIt,
            GaveUp,
            Silent,
        }
        for then in [Then::HasIt, Then::GaveUp, Then::Silent] {
            let (_g, _env, home) = pinned();
            let (places, job) = one_to_send(&home);
            let note = unsure_path(&places, "demo-one", "j-1");
            let sends = std::sync::Arc::new(AtomicU32::new(0));
            let took = sends.clone();
            let answer = |already: Option<Started>| OfferAnswer {
                machine: "mini-01".into(),
                arch: std::env::consts::ARCH.into(),
                takes_jobs: true,
                lacking: vec!["Cargo.toml".into()],
                already,
                taking: false,
            };
            let lacks = serde_json::to_vec(&answer(None)).unwrap();
            let has = serde_json::to_vec(&answer(Some(Started {
                visiting_box: "visiting-one".into(),
                window: "@4".into(),
                ..Started::default()
            })))
            .unwrap();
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
                        (_, Then::HasIt) => Some((200, has.clone())),
                        (_, Then::GaveUp) => Some((GIVEN_UP, br#"{"error":"no"}"#.to_vec())),
                        (_, Then::Silent) => None,
                    }
                }),
            );
            let send = || {
                let (lost, poll) = (Duration::from_millis(500), Duration::from_millis(20));
                send_within(&places, &home, &job, lost, poll)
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
                Then::Silent => {
                    assert!(
                        matches!(&outcome, Outcome::Sent(s) if s.unsure),
                        "it may run there, and runs here: {outcome:?}"
                    );
                    let end: End =
                        serde_json::from_str(&std::fs::read_to_string(&end).unwrap()).unwrap();
                    assert_eq!(end.exit, NOT_FOLLOWED);
                    assert!(end.said.unwrap().contains("it may be running there"));
                }
            }
            let kept = std::fs::read_to_string(&note).unwrap();
            assert!(
                kept.contains("mini-01 may have it") && kept.contains("not running it here"),
                "the person is not told: {kept:?}"
            );
        }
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
                cwd: String::new(),
                files: vec![],
            })
            .unwrap();
            let mut body = (head.len() as u64).to_be_bytes().to_vec();
            body.extend(head);
            jobfiles::write_tar(&home, &[], &mut body).unwrap();
            receive(&home, &peer, &mut body.as_slice())
        };
        let ask = |id: &str| OfferAsk {
            id: id.into(),
            from_box: "web-amber".into(),
            from_repo: "web".into(),
            files: vec![],
        };
        let status = |r: Result<OfferAnswer, Refused>| r.map(|_| ()).map_err(|(status, _)| status);
        let follow = |id: &str| Follow {
            from_box: "web-amber".into(),
            id: id.into(),
            from: 0,
        };

        let has = Started {
            visiting_box: v.box_name.clone(),
            window: "@7".into(),
            ..Started::default()
        };
        keep(&home, &v.box_name, "j-has", &Taken::Started(has.clone())).unwrap();
        takes(false);
        assert_eq!(send("j-has"), Ok(has.clone()));
        let answer = offer(&home, &peer, &ask("j-has")).unwrap();
        assert_eq!(answer.already, Some(has));
        takes(true);
        std::fs::write(sent_mark(&home, &v.box_name, "j-has"), b"").unwrap();
        assert!(
            send("j-has").is_ok(),
            "a record not read is a job not known"
        );

        stop(&home, &peer, &follow("j-stopped")).unwrap();
        assert_eq!(send("j-stopped").unwrap_err().0, GIVEN_UP);
        let (head, _) = output(&home, &peer, &follow("j-stopped")).unwrap();
        assert!(head.not_started, "{head:?}");

        assert_eq!(send("j-refused").unwrap_err().0, 503);
        assert_eq!(
            status(offer(&home, &peer, &ask("j-refused"))),
            Err(GIVEN_UP)
        );
        takes(false);
        assert_eq!(status(offer(&home, &peer, &ask("j-off"))), Err(503));
        takes(true);
        assert_eq!(send("j-off").unwrap_err().0, GIVEN_UP);

        assert_eq!(status(offer(&home, &peer, &ask("j-new"))), Ok(()));
        let arriving = Held::wait(&one_job(&peer, "web-amber", "j-new"));
        assert!(offer(&home, &peer, &ask("j-new")).unwrap().taking);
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
        let files = jobfiles::listed(&from, b"a.rs\0b.rs\0").unwrap().entries;
        let body = |id: &str| {
            let head = serde_json::to_vec(&SendJob {
                id: id.into(),
                from_box: "web-amber".into(),
                from_repo: "web".into(),
                class: "test".into(),
                cores: None,
                min: None,
                argv: vec!["true".into()],
                cwd: String::new(),
                files: files.iter().map(|e| e.path.clone()).collect(),
            })
            .unwrap();
            let mut body = (head.len() as u64).to_be_bytes().to_vec();
            body.extend(head);
            jobfiles::write_tar(&from, &files, &mut body).unwrap();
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
        };
        let refused = |r: Result<Started, Refused>| {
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

    /// **While the list of what the last job left cannot be read, nothing in the visiting checkout
    /// is deleted, the list is left, and it says so; once it reads, what is gone is deleted.**
    /// What would make it fail: the damaged list read as none, which writes this job's over it, so
    /// the file deleted there is never deleted here.
    #[test]
    fn a_last_job_whose_list_cannot_be_read_has_nothing_deleted_and_says_so() {
        let home = crate::testutil::tempdir();
        let tree = home.join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        for f in ["kept.rs", "gone.rs"] {
            std::fs::write(tree.join(f), "x").unwrap();
        }
        let both = ["kept.rs".to_string(), "gone.rs".to_string()];
        assert_eq!(delete_gone(&home, "visiting-one", &tree, &both), Ok(0));
        let list = last_files(&home, "visiting-one");
        let good = std::fs::read(&list).unwrap();
        std::fs::write(&list, &good[..good.len() / 2]).unwrap();

        let why = delete_gone(&home, "visiting-one", &tree, &both[..1]).unwrap_err();
        assert!(why.contains(&list.display().to_string()), "{why}");
        assert!(tree.join("gone.rs").exists());
        assert_eq!(std::fs::read(&list).unwrap(), &good[..good.len() / 2]);

        std::fs::write(&list, &good).unwrap();
        assert_eq!(delete_gone(&home, "visiting-one", &tree, &both[..1]), Ok(1));
        assert!(!tree.join("gone.rs").exists() && tree.join("kept.rs").exists());
    }
}

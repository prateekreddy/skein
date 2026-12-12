//! A heavy job sent to a paired machine: `skein-job run --on <machine> -- <argv>` (SKEIN-1743,
//! `docs/designs/jobs-on-another-machine.md`, "A job, end to end" and "Failure cases").
//!
//! # The sending machine
//!
//! The queue holds the job as `sending` (`jobs::remote`) and [`dispatcher`] sends it:
//!
//! 1. **Check.** [`send`] runs the job here instead, saying why, when the repo's switch is off, the
//!    machine is not paired, it does not answer, it does not take jobs, or its architecture
//!    differs. "Its status is older than 30 s" is checked by asking: the offer below is answered
//!    with the machine's status, read that moment, so the status a send acts on is never older
//!    than the call that carried it. When the machine port's 10 s look keeps a status per peer
//!    (build item 4), a status already older than 30 s can refuse here before anything is asked.
//! 2. **Send.** The files are read out of the box's checkout and compared by path, size and time
//!    ([`crate::volume::jobfiles`]); only what the other machine lacks crosses, as a tar, with the
//!    job and the whole list, so it deletes what is gone.
//!
//! # The receiving machine
//!
//! [`offer`] answers which files it lacks, with its status; [`receive`] unpacks them into the
//! sending box's visiting box (`crate::repos::visiting`), started first if it is not running, and
//! opens a new window in that box's own session running `skein-job run -- <argv>`
//! (`fleet::open_window`), so the wrapper is in that box's cgroup and files into this machine's
//! own queue, which grants it cores and measures it as for any box here.
//!
//! # Not here yet
//!
//! The job's output, its status and its stop across machines are build item 7; visiting jobs
//! ranking after local ones is item 8. Until item 7, the wrapper on the sending side says where its
//! job went and exits [`NOT_FOLLOWED`]; the window on the receiving side is named after the job
//! (`job-<id>`), which is what item 7 finds it by, and the visiting box's jobs are its repo's,
//! `visiting-…` (`jobs::repo_of_box`), which is what item 8 ranks by.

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

/// The status the wrapper exits with once its job is running on another machine, until build item
/// 7 brings the status back: 75, the wrapper's existing status for a job that ended without its
/// command's status here (`src/plugin/bin/skein-job`, which spells it the same).
pub const NOT_FOLLOWED: i32 = 75;

/// The most a box's file list may be: some 100,000 paths.
const MAX_LIST_BYTES: u64 = 16 << 20;
/// The most a job's header (the job and its list) may be on the receiving side.
pub const MAX_HEADER_BYTES: u64 = 64 << 20;
/// How long an offer may take to be answered: past this the machine is not answering now.
const OFFER_WAIT: Duration = Duration::from_secs(30);
/// How long a send may take to be answered: the far side unpacks and may start a box first.
const SEND_WAIT: Duration = Duration::from_secs(300);

/// What the queue's loop sends its `sending` jobs to ([`crate::jobs::watch_jobs`]): each job not
/// already on its way is sent on a thread of its own, its outcome left for the tick.
pub fn dispatcher() -> impl Fn(Vec<ToSend>) + Send + Sync + 'static {
    let going = std::sync::Arc::new(std::sync::Mutex::new(BTreeSet::new()));
    move |jobs| dispatch(jobs, &going, &Places::live())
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
        let going = going.clone();
        let places = places.clone();
        std::thread::spawn(move || {
            let outcome = send(&places, &crate::config::skein_home(), &job);
            if let Err(e) = write_outcome(&results_dir(&places), &job.box_name, &job.id, &outcome) {
                eprintln!(
                    "skein: the outcome of sending {}'s job {} was not kept: {e}",
                    job.box_name, job.id
                );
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
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Started {
    pub visiting_box: String,
    pub window: String,
    pub placed: u64,
    pub deleted: u64,
}

/// Send one job, or say why it runs here. Never fails otherwise: every way a send can go wrong
/// before its command starts is a reason to run it here (the wrapper never strands its caller).
pub fn send(places: &Places, home: &Path, job: &ToSend) -> Outcome {
    let here = |why: String| Outcome::Here(format!("{why}; running here"));
    let drop = places.requests.join(&job.box_name);
    let list_path = drop.join(format!("{}.files", job.id));
    let list = crate::boxfile::read(&list_path, MAX_LIST_BYTES);
    let _ = std::fs::remove_file(&list_path);
    let Some(req) = crate::boxfile::read_text(
        &drop.join(format!("{}.json", job.id)),
        crate::jobs::MAX_REQUEST_BYTES,
    )
    .ok()
    .and_then(|t| serde_json::from_str::<Request>(&t).ok()) else {
        return here("its request could not be read again".into());
    };
    let repo = crate::repos::repo_for_box(&job.box_name);
    let repo_id = repo
        .as_ref()
        .map(|r| r.id.clone())
        .unwrap_or_else(|| job.box_name.clone());
    if !repo.as_ref().is_some_and(|r| r.jobs_may_leave) {
        return here(format!(
            "jobs of {repo_id} may not leave this machine (its page has the switch)"
        ));
    }
    let Some(peer) = crate::machine::call::peer_named(home, &job.on) else {
        return here(format!(
            "{} is not a machine this one is paired with",
            job.on
        ));
    };
    let Ok(list) = list else {
        return here("this box sent no list of its files".into());
    };
    let tree = PathBuf::from(format!("{}/tree", crate::fleet::box_root(&job.box_name)));
    let listed = match jobfiles::listed(&tree, &list) {
        Ok(l) => l,
        Err(e) => return here(format!("this box's checkout could not be read ({e})")),
    };
    let ask = OfferAsk {
        from_box: job.box_name.clone(),
        from_repo: repo_id.clone(),
        files: listed.entries.clone(),
    };
    let Ok(body) = serde_json::to_vec(&ask) else {
        return here("its list could not be written".into());
    };
    let reply = crate::machine::call::call(
        home,
        &peer,
        "POST",
        OFFER_PATH,
        crate::machine::call::Body {
            content_type: "application/json",
            len: body.len() as u64,
            write: &mut |w| w.write_all(&body),
        },
        crate::machine::call::Wait {
            for_answer: OFFER_WAIT,
            max_reply: MAX_HEADER_BYTES,
        },
    );
    let answer = match reply {
        Err(why) => return here(format!("{} did not answer: {why}", peer.name)),
        Ok(r) if r.status != 200 => return here(r.said()),
        Ok(r) => match serde_json::from_slice::<OfferAnswer>(&r.body) {
            Ok(a) => a,
            Err(_) => {
                return here(format!(
                    "{} answered, but not as this skein does: it runs a different skein, which \
                     updates itself when idle",
                    peer.name
                ))
            }
        },
    };
    if let Some(why) = refuses(&peer.name, &answer, std::env::consts::ARCH) {
        return here(why);
    }
    let lacking: BTreeSet<&String> = answer.lacking.iter().collect();
    let crossing: Vec<Entry> = listed
        .entries
        .iter()
        .filter(|e| lacking.contains(&e.path))
        .cloned()
        .collect();
    let cwd = Path::new(&req.cwd)
        .strip_prefix(&tree)
        .ok()
        .and_then(|p| p.to_str())
        .unwrap_or("")
        .to_string();
    let header = SendJob {
        id: job.id.clone(),
        from_box: job.box_name.clone(),
        from_repo: repo_id,
        class: req.class.clone(),
        cores: req.cores,
        min: req.min,
        argv: req.argv.clone(),
        cwd,
        files: listed.entries.iter().map(|e| e.path.clone()).collect(),
    };
    let Ok(head) = serde_json::to_vec(&header) else {
        return here("the job could not be written".into());
    };
    let len = 8 + head.len() as u64 + jobfiles::tar_len(&crossing);
    let reply = crate::machine::call::call(
        home,
        &peer,
        "POST",
        SEND_PATH,
        crate::machine::call::Body {
            content_type: "application/octet-stream",
            len,
            write: &mut |w| {
                w.write_all(&(head.len() as u64).to_be_bytes())?;
                w.write_all(&head)?;
                jobfiles::write_tar(&tree, &crossing, w)
            },
        },
        crate::machine::call::Wait {
            for_answer: SEND_WAIT,
            max_reply: 1 << 20,
        },
    );
    let started = match reply {
        Err(why) => return here(format!("sending to {} failed: {why}", peer.name)),
        Ok(r) if r.status != 200 => return here(r.said()),
        Ok(r) => match serde_json::from_slice::<Started>(&r.body) {
            Ok(s) => s,
            Err(_) => return here(format!("{} answered the job unreadably", peer.name)),
        },
    };
    Outcome::Sent(Sent {
        machine: peer.name.clone(),
        files: listed.entries.len() as u64,
        bytes: listed.bytes(),
        changed: crossing.len() as u64,
        deleted: started.deleted,
        left_out: listed.left_out,
        visiting_box: started.visiting_box,
        window: started.window,
    })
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

fn not_taking(machine: &str) -> Refused {
    (
        503,
        format!("{machine} does not take jobs from other machines now"),
    )
}

/// Where the list of a visiting box's files from its last job is kept, to know what is gone.
fn last_files(home: &Path, box_name: &str) -> PathBuf {
    home.join("private")
        .join("machine")
        .join("visiting-files")
        .join(format!("{box_name}.json"))
}

/// The visiting box's checkout, as skein reaches it.
fn tree_of(v: &crate::repos::visiting::Visiting) -> PathBuf {
    PathBuf::from(format!("{}/tree", crate::fleet::box_root(&v.box_name)))
}

/// Answer the paired machine `peer` which of its files the visiting box of its box lacks, with
/// this machine's status read now.
pub fn offer(
    home: &Path,
    peer: &crate::machine::pair::Peer,
    ask: &OfferAsk,
) -> Result<OfferAnswer, Refused> {
    let status = crate::machine::status();
    if !status.takes_jobs {
        return Err(not_taking(&status.machine));
    }
    let v = crate::repos::visiting::ensure(
        home,
        &peer.fleet_id,
        &peer.name,
        &ask.from_repo,
        &ask.from_box,
    )
    .map_err(|e| (400, e))?;
    let tree = tree_of(&v);
    let lacking = match jobfiles::lacking(&tree, &ask.files) {
        Ok(l) => l,
        // No checkout yet: the box has never run a job. Everything is lacked.
        Err(_) => ask.files.iter().map(|e| e.path.clone()).collect(),
    };
    Ok(OfferAnswer {
        machine: status.machine,
        arch: status.arch.to_string(),
        takes_jobs: true,
        lacking,
    })
}

/// Take a job from `peer`: its header and its tar, read from `body`; unpack into the visiting box
/// of its box, started first if need be; delete what is gone; open the job's window.
pub fn receive(
    home: &Path,
    peer: &crate::machine::pair::Peer,
    body: &mut dyn std::io::Read,
) -> Result<Started, Refused> {
    let status = crate::machine::status();
    if !status.takes_jobs {
        return Err(not_taking(&status.machine));
    }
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
    let v = crate::repos::visiting::ensure(
        home,
        &peer.fleet_id,
        &peer.name,
        &job.from_repo,
        &job.from_box,
    )
    .map_err(|e| (400, e))?;
    crate::fleet::start_visiting_box(&v)
        .map_err(|e| (503, format!("its visiting box would not start: {e}")))?;
    let tree = tree_of(&v);
    let stage = home
        .join("private")
        .join("machine")
        .join("incoming")
        .join(&v.box_name);
    let placed = jobfiles::unpack(&tree, &stage, body)
        .map_err(|e| (422, format!("its files were refused: {e}")))?;
    let kept = last_files(home, &v.box_name);
    let before: Vec<String> = std::fs::read_to_string(&kept)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let now: BTreeSet<&String> = job.files.iter().collect();
    let gone: Vec<String> = before.into_iter().filter(|p| !now.contains(p)).collect();
    let deleted = jobfiles::delete(&tree, &gone).unwrap_or(0);
    if let Some(dir) = kept.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = crate::jobs::write_json(&kept, &job.files);
    let cwd = job
        .cwd
        .split('/')
        .all(|p| !p.is_empty() && p != "." && p != "..")
        .then(|| tree.join(&job.cwd))
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| tree.clone());
    let window = crate::fleet::open_window(
        &v.box_name,
        &format!("job-{}", job.id),
        &cwd.to_string_lossy(),
        &wrapper_argv(&job),
    )
    .map_err(|e| (500, e))?;
    Ok(Started {
        visiting_box: v.box_name,
        window,
        placed,
        deleted,
    })
}

/// Remove every visiting box the paired machine `fleet_id` has here, and its record: what goes
/// with its pairing (the design's "The visiting box", "removed with its pairing"). A box whose
/// teardown fails keeps its record, so it is still known and can be removed again. Answers what
/// could not be removed, each with why.
pub fn forget_visiting(home: &Path, fleet_id: &str) -> Vec<String> {
    let mut kept = Vec::new();
    for v in crate::repos::visiting::of_fleet(home, fleet_id) {
        match crate::sandbox::destroy_box(&v.box_name) {
            Ok(_) => {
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

/// The wrapper's command line in the visiting box: this machine's own queue, the job's class and
/// ask, and its command.
pub fn wrapper_argv(job: &SendJob) -> Vec<String> {
    let mut argv = vec![
        "python3".to_string(),
        format!("{}/bin/skein-job", crate::runtime::plugin_dir()),
        "run".to_string(),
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
        };
        file_request(&places, "demo-one", "j-1");
        assert_eq!(
            send(&places, &home, &job),
            Outcome::Here(
                "jobs of demo may not leave this machine (its page has the switch); running here"
                    .into()
            )
        );
        assert!(
            !places.requests.join("demo-one/j-1.files").exists(),
            "the box's list is read once and removed"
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
            paired_at: 0,
            fingerprint: None,
            ssh: None,
        };
        let ask = OfferAsk {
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
        std::fs::write(home.join("config.json"), r#"{"takes_jobs":true}"#).unwrap();
        let answer = offer(&home, &peer, &ask).unwrap();
        assert_eq!(answer.arch, std::env::consts::ARCH);
        assert_eq!(answer.lacking, ["Cargo.toml"]);
        assert!(crate::repos::visiting::for_box("visiting-f1ee7abc-synapse-amber").is_some());
    }
}

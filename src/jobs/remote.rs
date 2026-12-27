//! A heavy job asked onto a paired machine, as the queue holds it (SKEIN-1743,
//! `docs/designs/jobs-on-another-machine.md`, "A job, end to end").
//!
//! The wrapper files its request with `on` set (`skein-job run --on <machine>`), and the box's own
//! list of its checkout's files beside it as `<id>.files`. [`super::merge`] takes such a job in as
//! `sending`, which holds no cores and is never granted; the server's loop hands each one to the
//! sender (`crate::remotejob`, through [`super::watch_jobs`]'s dispatcher), which sends it on a
//! thread of its own, since a send takes as long as its files take and the tick must not wait.
//!
//! The sender leaves its outcome as a file under [`results_dir`], on the host, and the next tick
//! applies it ([`apply_results`]): `sent`, or back to `waiting` here with the reason in
//! [`super::Job::on_said`]. Only the tick writes the queue, as for the owner's stops. The queue
//! needs nothing else of the send, which is why the sending, the machine port and the files are in
//! `crate::remotejob` and not here.
//!
//! **A `sent` job is still active** (SKEIN-1744): it holds no cores, but its wrapper is waiting for
//! the far job's output and status, so the owner can stop it, a wrapper killed under it ends it as
//! `gone` and has it stopped there, and it ends when its wrapper writes `done` with the status that came back. While it is
//! `sent`, the loop hands it to the follower too ([`to_send`], `follow` set), which brings its output
//! into [`remote_dir`].

use super::*;

/// What crossed, as the job's first line says it.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    /// The machine, as it paired.
    pub machine: String,
    /// Every file the job has there, and their bytes.
    pub files: u64,
    pub bytes: u64,
    /// The files that crossed this time.
    pub changed: u64,
    /// The files deleted there, gone here since the last job.
    #[serde(default)]
    pub deleted: u64,
    /// Why nothing was deleted there, when that machine could not tell what to; empty otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub not_deleted: String,
    /// The listed paths that did not travel, each with why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// The visiting box it runs in there, and its window: what build item 7 follows.
    pub visiting_box: String,
    pub window: String,
    /// Whether it arrived there at all is not known, so none of the rest is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
    /// Since when that machine has not said how the job is ([`note_quiet`]); empty while it does.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub quiet_since: String,
    /// What it refused with, when that is why; empty otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refused: String,
}

/// How a send ended: sent, or to run here for the reason given.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Sent(Sent),
    Here(String),
}

/// The ending of the note a send leaves beside where its outcome goes, `<box>/<id>.unsure`, while
/// the other machine may have its job and has not said so (`crate::remotejob`).
pub const UNSURE: &str = ".unsure";

/// The ending of the note a follower leaves beside a job's output, `<id>.quiet`, for as long as its
/// machine does not say how it is: a [`Quiet`].
pub const QUIET: &str = ".quiet";

/// Since when a job's machine has not said how it is, and why not when it refused to. Kept as the
/// time on the first line and the reason on the second.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quiet {
    /// RFC 3339.
    pub since: String,
    /// What it refused with, on one line; empty when it does not answer.
    pub why: String,
}

impl Quiet {
    pub fn text(&self) -> String {
        match self.why.is_empty() {
            true => self.since.clone(),
            false => format!("{}\n{}", self.since, self.why),
        }
    }

    /// The note at `path`, `None` when there is none that can be read.
    pub fn read(path: &Path) -> Option<Quiet> {
        let text = std::fs::read_to_string(path).ok()?;
        let (since, why) = text.split_once('\n').unwrap_or((&text, ""));
        parse_stamp(since)?;
        Some(Quiet {
            since: since.into(),
            why: why.into(),
        })
    }
}

/// Say of each `sent` job whether its machine says how it is, as its follower notes it.
pub fn note_quiet(queue: &mut Queue, places: &Places) {
    for job in queue.jobs.iter_mut().filter(|j| j.state == "sent") {
        let note = remote_dir(places, &job.box_name).join(format!("{}{QUIET}", job.id));
        let (since, why) = Quiet::read(&note).map(|q| (q.since, q.why)).unzip();
        let Some(sent) = job.sent.as_mut() else {
            continue;
        };
        sent.quiet_since = since.unwrap_or_default();
        sent.refused = why.unwrap_or_default();
        job.reason = match parse_stamp(&sent.quiet_since) {
            Some(at) if !sent.refused.is_empty() => format!(
                "{} has refused to say how this job is since {} UTC: {}. The job may still be \
                 running there",
                sent.machine,
                at.format("%H:%M:%S"),
                sent.refused
            ),
            Some(at) => format!(
                "no answer from {} since {} UTC; the job may still be running there",
                sent.machine,
                at.format("%H:%M:%S")
            ),
            None => format!("running on {}", sent.machine),
        };
    }
}

/// Where sends leave their outcome for the tick: beside the queue, on the host, `<box>/<id>.json`.
pub fn results_dir(places: &Places) -> PathBuf {
    places.queue.with_file_name("sent")
}

pub fn write_outcome(
    dir: &Path,
    box_name: &str,
    id: &str,
    outcome: &Outcome,
) -> Result<(), String> {
    let dir = dir.join(box_name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("making {}: {e}", dir.display()))?;
    write_json(&dir.join(format!("{id}.json")), outcome)
}

/// Whether a job in `state` is over here while the other machine may still run it: the owner
/// stopped it, its wrapper cancelled it, or its wrapper is gone, and then nobody can read what comes
/// back. That machine is told to stop it.
pub fn over_here(state: &str) -> bool {
    matches!(state, "stopped" | "cancelled" | "gone")
}

/// Apply every send's outcome to its job, if the job is still being sent, and remove it. A job
/// stopped, cancelled or left by its wrapper while it was being sent keeps its state and is given only where it went,
/// so [`to_send`] has a follower tell that machine to stop it.
///
/// A send's note is shown as its job's reason while the job is being sent. A job stopped meanwhile
/// is taken as gone there, so that machine is told even when this skein has started since and
/// nothing sends the job any more. The note goes once its job is no longer being sent.
pub fn apply_results(queue: &mut Queue, dir: &Path) {
    let Ok(boxes) = std::fs::read_dir(dir) else {
        return;
    };
    for b in boxes.flatten() {
        let Ok(name) = b.file_name().into_string() else {
            continue;
        };
        let Ok(files) = std::fs::read_dir(b.path()) else {
            continue;
        };
        for f in files.flatten() {
            let path = f.path();
            let noted = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(UNSURE));
            if let Some(id) = noted {
                let job = queue
                    .jobs
                    .iter_mut()
                    .find(|j| j.box_name == name && j.id == id);
                match job {
                    Some(job) if job.state == "sending" => {
                        job.reason = std::fs::read_to_string(&path).unwrap_or_default();
                        continue;
                    }
                    Some(job) if job.sent.is_none() && over_here(&job.state) => {
                        job.sent = Some(Sent {
                            machine: job.on.clone(),
                            unsure: true,
                            ..Sent::default()
                        });
                    }
                    _ => {}
                }
                let _ = std::fs::remove_file(&path);
                continue;
            }
            let Some(id) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".json"))
                .map(str::to_string)
            else {
                continue;
            };
            let outcome = std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<Outcome>(&t).ok());
            let _ = std::fs::remove_file(&path);
            let Some(outcome) = outcome else { continue };
            let Some(job) = queue.jobs.iter_mut().find(|j| {
                j.box_name == name && j.id == id && (j.state == "sending" || over_here(&j.state))
            }) else {
                continue;
            };
            match outcome {
                Outcome::Sent(sent) if job.state != "sending" => job.sent = Some(sent),
                Outcome::Here(_) if job.state != "sending" => {}
                Outcome::Sent(sent) => {
                    // Not ended: it runs there, and ends when its wrapper says the status.
                    job.state = "sent".into();
                    job.reason = format!("running on {}", sent.machine);
                    job.sent = Some(sent);
                }
                Outcome::Here(why) => {
                    job.state = "waiting".into();
                    job.on_said = why;
                }
            }
        }
        let _ = std::fs::remove_dir(b.path());
    }
}

/// One job to send, or to follow once sent, as the queue holds it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ToSend {
    pub box_name: String,
    pub id: String,
    pub on: String,
    /// Its wrapper's pid, as the queue first saw it: while it is in its box, someone is reading.
    pub pid: u32,
    /// When that wrapper started ([`super::Job::started`]).
    pub started: Option<u64>,
    /// Sent already: its output is to be brought back, not its files sent.
    pub follow: bool,
}

/// The jobs the queue holds as `sending`, less those of a box about to restart, whose wrapper would
/// not be there to read them, and those `sent` whose output is still to come. With
/// them, every job that was `sent` and is [`over_here`]: the far machine has still to be told,
/// and a server restarted since has no follower left to tell it, so one is started again
/// (SKEIN-1830). The queue is on disk, so the stop is not lost; the follower ends at its `<id>.end`,
/// and the dispatcher starts none for a job that has one.
pub fn to_send(queue: &Queue) -> Vec<ToSend> {
    queue
        .jobs
        .iter()
        .filter(|j| {
            (j.state == "sending" && !j.box_restarts)
                || j.state == "sent"
                || (j.sent.is_some() && over_here(&j.state))
        })
        .map(|j| ToSend {
            box_name: j.box_name.clone(),
            id: j.id.clone(),
            on: j.on.clone(),
            pid: j.pid,
            started: j.started,
            follow: j.state != "sending",
        })
        .collect()
}

/// Where the output of box `box_name`'s jobs sent to other machines is brought back to: under its
/// state's `signals/`, which the box reads and cannot write, as its view is
/// ([`super::view_path`]). `<id>.out` is the output, `<id>.end` its end (`crate::remotejob::End`).
pub fn remote_dir(places: &Places, box_name: &str) -> PathBuf {
    places.states.join(box_name).join("signals").join("remote")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testutil::*;

    pub(crate) fn pinned() -> (EnvGuard, EnvPins, TempDir) {
        let g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        (g, env, home)
    }

    pub(crate) fn places(home: &Path) -> Places {
        Places {
            requests: home.join("fleet/.skein/jobs/requests"),
            states: home.join("states"),
            queue: crate::state::home::jobs_queue(home),
            cgroups: home.join("cgroups"),
        }
    }

    pub(crate) fn file_request(places: &Places, box_name: &str, id: &str) {
        let drop = places.requests.join(box_name);
        let fleet = places.requests.ancestors().nth(3).unwrap();
        let tree = fleet.join(box_name).join("tree");
        std::fs::create_dir_all(&drop).unwrap();
        std::fs::write(
            drop.join(format!("{id}.json")),
            serde_json::json!({"id": id, "argv": ["cargo", "test"], "cwd": tree, "top": tree,
                               "pid": 1, "state": "waiting", "on": "mini-01"})
            .to_string(),
        )
        .unwrap();
        std::fs::write(drop.join(format!("{id}.files")), b"Cargo.toml\0").unwrap();
    }

    /// **A job asked onto another machine is never granted cores here while it is being sent,
    /// and the send's outcome is what moves it on**: back to `waiting` with the reason, or `sent`.
    /// What would make it fail: `merge` taking it in as `waiting` (it would run here as well as
    /// there), or `apply_results` touching a job that is no longer being sent.
    #[test]
    fn a_job_being_sent_waits_for_its_outcome_and_then_runs_here_or_is_sent() {
        let (_g, _env, home) = pinned();
        let places = places(&home);
        file_request(&places, "demo-one", "j-1");
        file_request(&places, "demo-one", "j-2");
        let requests = read_requests(&places.requests);
        let mut queue = Queue::default();
        let now = Utc::now();
        merge(
            &mut queue,
            &requests,
            &|_, _, _| true,
            &|b| b.to_string(),
            now,
        );
        assert!(queue
            .jobs
            .iter()
            .all(|j| j.state == "sending" && j.on == "mini-01"));
        assert_eq!(to_send(&queue).len(), 2);
        assert!(to_send(&queue).iter().all(|t| !t.follow));
        let dir = results_dir(&places);
        write_outcome(
            &dir,
            "demo-one",
            "j-1",
            &Outcome::Here("no; running here".into()),
        )
        .unwrap();
        let sent = Sent {
            machine: "mini-01".into(),
            files: 3,
            window: "@4".into(),
            ..Default::default()
        };
        write_outcome(&dir, "demo-one", "j-2", &Outcome::Sent(sent.clone())).unwrap();
        apply_results(&mut queue, &dir);
        let j1 = queue.jobs.iter().find(|j| j.id == "j-1").unwrap();
        assert_eq!(
            (j1.state.as_str(), j1.on_said.as_str()),
            ("waiting", "no; running here")
        );
        let j2 = queue.jobs.iter().find(|j| j.id == "j-2").unwrap();
        assert_eq!((j2.state.as_str(), j2.sent.as_ref()), ("sent", Some(&sent)));
        // Sent is not ended: its wrapper still waits for what comes back, so it stays active, is
        // followed, and the owner can stop it (SKEIN-1744).
        assert!(j2.ended.is_empty() && j2.is_active(), "{j2:?}");
        let followed = to_send(&queue);
        assert_eq!(followed.len(), 1);
        assert!(followed[0].follow && followed[0].id == "j-2");
        // A late outcome for a job sent back to run here changes nothing.
        write_outcome(&dir, "demo-one", "j-1", &Outcome::Sent(sent)).unwrap();
        apply_results(&mut queue, &dir);
        assert_eq!(
            queue.jobs.iter().find(|j| j.id == "j-1").unwrap().state,
            "waiting"
        );
    }

    /// **A queue an earlier skein wrote with a job running on another machine is taken on**: the job
    /// is followed from it and its row says it runs. What would make it fail: a field of [`Sent`]
    /// that such a queue does not have being needed (the queue cannot be read, and nothing starts).
    #[test]
    fn a_job_an_earlier_skein_sent_is_followed_on() {
        let (_g, _env, home) = pinned();
        let mut queue: Queue = serde_json::from_str(
            r#"{"schema": 1, "jobs": [{"id": "j-1", "box": "demo-one", "repo": "demo",
                "class": "test", "command": "cargo test", "cwd": "/", "pid": 7,
                "state": "sent", "queued": "2026-12-25T10:00:00+00:00",
                "reason": "running on mini-01", "on": "mini-01",
                "sent": {"machine": "mini-01", "files": 3, "bytes": 9, "changed": 1,
                         "visiting_box": "visiting-f1-demo-one", "window": "@4"}}]}"#,
        )
        .unwrap();
        let places = places(&home);
        apply_results(&mut queue, &results_dir(&places));
        note_quiet(&mut queue, &places);
        assert_eq!(queue.jobs[0].reason, "running on mini-01");
        let next = to_send(&queue);
        assert!(
            next.len() == 1 && next[0].follow && next[0].pid == 7,
            "{next:?}"
        );
    }

    /// **What a send does not know is the reason its job shows while it is being sent, and a job
    /// stopped meanwhile is followed, so the other machine is told.** The note goes with neither
    /// before that. What would make it fail: the note not read (nobody is told), or a stopped job
    /// left without `sent` (a skein started since tells that machine nothing).
    #[test]
    fn a_send_that_is_not_known_to_have_arrived_is_said_and_its_stop_is_told() {
        let (_g, _env, home) = pinned();
        let dir = results_dir(&places(&home));
        let note = dir.join("demo-one").join(format!("j-1{UNSURE}"));
        std::fs::create_dir_all(note.parent().unwrap()).unwrap();
        std::fs::write(&note, "mini-01 may have it").unwrap();
        let mut queue = Queue::default();
        queue.jobs.push(Job {
            id: "j-1".into(),
            box_name: "demo-one".into(),
            state: "sending".into(),
            on: "mini-01".into(),
            ..Job::default()
        });
        apply_results(&mut queue, &dir);
        assert_eq!(queue.jobs[0].reason, "mini-01 may have it");
        assert!(note.exists(), "a skein started again would not know");
        queue.jobs[0].state = "cancelled".into();
        apply_results(&mut queue, &dir);
        assert!(to_send(&queue).iter().any(|j| j.follow), "{queue:#?}");
        assert!(!note.exists());
    }

    /// **A job stopped, cancelled or left by its wrapper while it was being sent stays so, and once its send says it
    /// went, is followed, which is what tells the other machine to stop it.** One whose send came
    /// back is not. What would make it fail: `apply_results` dropping the outcome of a job no
    /// longer `sending` (nobody is told, and the job runs on there), or making it `sent` again.
    #[test]
    fn a_job_stopped_while_it_was_being_sent_is_followed_once_it_arrived() {
        let (_g, _env, home) = pinned();
        let dir = results_dir(&places(&home));
        let mut queue = Queue::default();
        for (id, state) in [
            ("j-stop", "stopped"),
            ("j-ctrlc", "cancelled"),
            ("j-left", "gone"),
        ] {
            queue.jobs.push(Job {
                id: id.into(),
                box_name: "demo-one".into(),
                state: state.into(),
                on: "mini-01".into(),
                ..Job::default()
            });
        }
        let write = |id: &str, outcome| write_outcome(&dir, "demo-one", id, &outcome).unwrap();
        write("j-stop", Outcome::Here("no; running here".into()));
        apply_results(&mut queue, &dir);
        assert_eq!(to_send(&queue), []);
        for id in ["j-stop", "j-ctrlc", "j-left"] {
            write(id, Outcome::Sent(Sent::default()));
        }
        apply_results(&mut queue, &dir);
        let told: Vec<_> = to_send(&queue)
            .into_iter()
            .map(|j| (j.id, j.follow))
            .collect();
        let all = ["j-stop", "j-ctrlc", "j-left"].map(|id| (id.to_string(), true));
        assert_eq!(told, all);
        let states: Vec<_> = queue.jobs.iter().map(|j| j.state.as_str()).collect();
        assert_eq!(states, ["stopped", "cancelled", "gone"]);
    }
}

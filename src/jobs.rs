//! One queue for the fleet's heavy work: builds, tests, CI, WebKit runs (SKEIN-1388, phase 1).
//!
//! **Why.** CPU is the fleet's bottleneck, and each repo had built its own slots: a flock-edited
//! queue file, a CI runner with two slots, a cron that refills lanes. skein's own lanes share one
//! flock, `/var/tmp/skein-lanes-heavy.lock`, and every box has a private `/var/tmp`
//! (`src/box-session.sh`, the `vartmp` bind), so that lock lines up the lanes of one box and no
//! more. Nothing showed anybody what was waiting.
//!
//! **The shape**, as the primitives of architecture §2 name it:
//!
//! * a box asks with `skein-job run -- <argv>` (`src/plugin/bin/skein-job`), which writes one file
//!   into the box's own drop-box, `<fleet root>/.skein/jobs/requests/<box>/<id>.json`. The box's
//!   start makes that directory and binds it alone read-write into that box
//!   (`fleet::binds::DROP_BOXES`, and the walls), so, as for [`crate::asks`], **the directory is
//!   the identity** and every field in the file is the box's own word. That is *requested* state:
//!   never authoritative.
//! * skein-server is the **only writer of the queue**, [`queue_path`], on the host under
//!   `~/.skein`, where no box can write. It is *declared* state with one owner: this loop.
//! * each box is shown its own jobs in `<box_state>/signals/jobs.json` ([`view_path`]), which the
//!   launcher binds read-only into the box beside `resources.json`: an *artifact*. The wrapper
//!   waits on it and runs its command when its job reads `granted`.
//!
//! **The job runs inside the box, as the wrapper's own child.** The wrapper is a child of the box's
//! own shell, and a child cannot leave its parent's cgroup by forking, so the job is under the
//! box's memory ceiling and floor (`fleet::box_cgroup`) by birth. A command skein starts from
//! outside gets there only because a crossing joins the box's cgroup before its `nsenter`
//! (`place::argv`'s `join`, SKEIN-1902), and only where that write is allowed.
//!
//! **What a box's file can and cannot do.** It can add a job of its own, and mark one of its own
//! `cancelled` or `done`. It cannot place, rank or grant anything: the file is read into
//! [`Request`], which has no field for a priority, a position or a grant, so whatever a box writes
//! under those names is never read. The order is the order skein first saw the jobs in.
//!
//! **A box may move its own waiting job ahead of its own others** (`skein-job bump <id>`, which
//! leaves `<id>.bump` beside the job's file, or `skein-job run --first`, which leaves it for the
//! job it files once that job is in the queue): a bump. Its jobs share out again the places they
//! already held, so no other box's job changes place ([`in_line`]). Moving another box's job,
//! even one of the same repo, is not a box's to ask.
//!
//! **A job is granted cores, not a slot** (SKEIN-1420). It asks for some (`--cores`, at most
//! [`Limits::max_cores_per_job`]; one that names none asks for that many and starts with as few as
//! its command used before, [`ask_unnamed`]), and [`schedule`] starts it when the cores running
//! jobs are measured to use plus its ask fit the machine, the cores granted in all stay under
//! [`Limits::grant_ceiling`], and the memory free exceeds what it is expected to need. The wrapper
//! hands the grant to the job's tools as `CARGO_BUILD_JOBS`, `MAKEFLAGS=-jN` and the test-thread
//! counts. A repo alone may use every core; when another repo has a job waiting, that job takes the
//! next freed cores first. Nothing running is ever stopped by the queue.
//!
//! **An idle job lends its cores** (SKEIN-1469). A granted job measured using under
//! [`IDLE_BELOW`] of a core for [`IDLE_AFTER`] is idle, and [`schedule`] counts its cores as free
//! while it stays so: two CI runs were measured holding two cores each for six minutes at 0.01,
//! waiting on their own script's lock. It is never stopped and its grant is never taken back; the
//! moment it is read busy again it holds its cores again, and the pool may be over-granted until
//! enough jobs end. Each job is capped at its own grant while another job runs or waits
//! ([`cgroup::cap`], SKEIN-1586), so the kernel shares the cores by weight within those caps
//! meanwhile, and nothing new is granted until the busy jobs fit.
//!
//! **A grant is freed by the kernel's word, not the box's.** A granted job holds its cores while
//! the wrapper's pid is in the box's `cgroup.procs`; a wrapper killed with `-9` writes no done
//! file, and gives them back on the next tick anyway. Every duration is measured on the host's
//! clock.
//!
//! **An agent's way in is the `skein-job` command, and no MCP tool is wanted beside it.** A job
//! has to run as the wrapper's own child in the agent's shell (above), which a tool answered by
//! the plugin's server cannot be; what a tool could add is a listing and a bump, and those are
//! `skein-job bump` and `skein_repo`, which shows every box of the repo with its jobs, their places
//! and when each waiting one is likely to start.
//!
//! A box moves only its own jobs, and no box coordinates another's (the owner, 2026-12-15).
//! Not yet: the owner reordering from the cockpit (SKEIN-1890).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub mod cgroup;
pub mod history;
pub mod machine;
pub mod pulse;
pub mod remote;

/// How often the queue is looked at: fast enough that freed cores are taken within a couple of
/// seconds. Its own loop, apart from the resource signal's minute, because a job waiting a minute
/// for cores that were free is the waste this queue exists to remove.
pub const LOOK_EVERY: Duration = Duration::from_secs(2);

/// The fewest cores a job that names none starts with while its command has no history
/// ([`history::History::cores`], [`ask_unnamed`]). The wrapper's fallback run, one skein never
/// answered, is told the same two (`src/plugin/bin/skein-job`).
pub const DEFAULT_CORES: u32 = 2;

/// The most cores one job may ask for unless the config says otherwise.
pub const DEFAULT_MAX_CORES_PER_JOB: u32 = 4;

/// How far the cores granted may run past the machine's unless the config says otherwise: jobs
/// rarely use every core they ask for, and admission also counts what they are measured to use.
pub const DEFAULT_OVERSUBSCRIBE: f64 = 1.5;

/// The most cores a granted job may be read using and still count as idle: what a process blocked
/// on a lock, a socket or a sleep uses, and well under what a compiler or a test thread uses while
/// it works. The jobs measured idle on 2026-11-02 read 0.00 to 0.01.
pub const IDLE_BELOW: f64 = 0.1;

/// How long a granted job must stay under [`IDLE_BELOW`], on every reading, before its cores are
/// lent (SKEIN-1469). A chosen figure, not a measured one: long enough that the pauses inside busy
/// work (a link waiting on its last crate, a fetch of dependencies, a test waiting on a server it
/// started) are not taken for idleness, since lending across a pause starts a job beside one that
/// is about to need its cores back; short enough to lend most of the shortest idle spell measured,
/// six minutes on its own script's lock, where the longest was 58 minutes.
pub const IDLE_AFTER: Duration = Duration::from_secs(180);

/// How long a job refused for memory waits before it holds newer jobs back (SKEIN-1570): before
/// then they may start past it, as the memory they take is often given back by jobs ending anyway.
/// Ten minutes is about the 75th percentile of how long a job runs: of the 259 runs in this fleet's
/// history on 2026-12-14 the median ran 120 s and the 75th percentile 624 s. So by then most of the
/// jobs running when it began to wait have ended, and a job still short of memory is short because
/// newer ones keep taking what they gave back. The waits reported were 80 minutes to 3 hours.
pub const MEMORY_HOLD_AFTER: Duration = Duration::from_secs(600);

/// The kinds of heavy work a job may say it is. Anything else is read as `build`.
pub const CLASSES: [&str; 5] = ["build", "test", "ci", "webkit", "train"];

/// The reason of a job whose wrapper waits for its own box's heavy-work lock (SKEIN-1608).
pub const BEHIND_OWN_BOX: &str = "behind this box's own job";

/// What a job waiting in a box about to restart is told.
pub const BOX_RESTARTS: &str = "this box is about to restart";

/// Every visiting repo's id starts with this: the repo skein records for a visiting box, which runs
/// another machine's job here (`docs/designs/jobs-on-another-machine.md`, "The visiting box"). A
/// job of one is [`Job::visiting`]. Read from the repo skein looked up for the box, never from
/// anything the box wrote, so a visiting job cannot rank itself as this machine's own.
pub const VISITING: &str = crate::repos::VISITING_PREFIX;

/// What a visiting job waiting behind this machine's own says.
pub const BEHIND_LOCAL: &str = "this machine's own jobs go first";

/// How many jobs one box may have waiting or running at once. A box that writes more files than
/// this has the rest left out of the queue until earlier ones finish, and its view says so of each
/// ([`past_the_limit`]): the queue is shared, and one box must
/// not be able to fill it (docs/decisions/the-warden-is-a-separate-host-service.md).
pub const PER_BOX: usize = 20;

/// How long a finished job stays in the queue, for its durations.
const KEEP_FINISHED: Duration = Duration::from_secs(3600);

/// How long a finished job stays in its box's view, and its request file in the drop-box.
const SHOW_FINISHED: Duration = Duration::from_secs(600);

/// A view whose jobs have not changed is written again at least this often, so a wrapper can tell
/// skein still looking from skein gone.
const VIEW_FRESH: Duration = Duration::from_secs(20);

/// A request file larger than this is not read.
pub(crate) const MAX_REQUEST_BYTES: u64 = 64 * 1024;

// ───────────────────────────── where things live ─────────────────────────────

/// The queue's drop-boxes, **inside the sandbox** beside `asks` and `gitgate`: a box must be able
/// to write its own request, so they cannot be on the host.
pub fn jobs_dir() -> String {
    format!("{}/.skein/jobs", crate::fleet::fleet_root())
}

fn requests_dir() -> String {
    format!("{}/requests", jobs_dir())
}

/// One box's drop-box, spelled once so what removes it with the box is what reads it
/// (`fleet::disk`'s `forget_gone_box`).
pub(crate) fn box_requests_dir(box_name: &str) -> String {
    format!("{}/{box_name}", requests_dir())
}

/// The queue itself: on the **host**, where no box can write, and written by this module alone.
pub fn queue_path() -> PathBuf {
    crate::state::home::jobs_queue(&crate::config::skein_home())
}

/// Where one box's view of its jobs lives, given that box's state directory.
pub fn view_path(state: &Path) -> PathBuf {
    state.join("signals").join("jobs.json")
}

// ───────────────────────────── what is written ─────────────────────────────

/// What skein reads of a box's request file, and **all** of it: a priority, a position or a grant
/// written into the file has no field here and is never read.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub class: String,
    /// The command, for showing. skein never runs it: the wrapper does, inside the box.
    #[serde(default)]
    pub argv: Vec<String>,
    #[serde(default)]
    pub cwd: String,
    /// The wrapper's pid. Its presence in the box's `cgroup.procs` is what holds a grant.
    #[serde(default)]
    pub pid: u32,
    /// When that process started ([`started_at`]), as the wrapper read it. With it, a request left
    /// behind by a wrapper that died is not taken for the process that has its pid now.
    #[serde(default)]
    pub started: Option<u64>,
    /// `waiting`, or the box's `cancelled` or `done`. Anything else reads as `waiting`.
    #[serde(default)]
    pub state: String,
    /// The cores it asks for (`--cores`). Absent when it named none, and then it is asked for by
    /// [`ask_unnamed`]. An ask, never a grant: [`schedule`] holds it to the per-job cap.
    #[serde(default)]
    pub cores: Option<u32>,
    /// The fewest cores it will start with (`--min`). Absent ⇒ all it asked for.
    #[serde(default)]
    pub min: Option<u32>,
    /// `true` while its wrapper waits for the box's own heavy-work lock, behind another of the
    /// box's jobs (SKEIN-1608): filed before the lock so the queue shows it, and never granted
    /// until the wrapper files it again without this.
    #[serde(default)]
    pub box_lock: bool,
    /// The status its command exited with, written beside `done`: what the box says its own
    /// command did, kept by [`merge`] as [`Job::exit`] when it is a shell status, 0 to 255.
    #[serde(default)]
    pub exit: Option<i64>,
    /// The paired machine the box asks to run it on (`skein-job run --on`, SKEIN-1743): its name
    /// as it paired, or its fleet id. Empty for a job run here. An ask: `remotejob::send` decides.
    #[serde(default)]
    pub on: String,
}

/// One job, as the queue holds it. Every field but the box's words (`class`, `command`, `cwd`) is
/// skein's.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    /// The directory the request was found in, never a field of the file.
    #[serde(rename = "box")]
    pub box_name: String,
    /// The box's repo, as skein's registry says; the box's own name for a box with none.
    pub repo: String,
    pub class: String,
    pub command: String,
    pub cwd: String,
    pub pid: u32,
    /// When the process `pid` started ([`started_at`]). A pid is used again once its process is
    /// gone, so the wrapper is this pid and this start together ([`wrapper_alive`]): a process
    /// that only has the pid neither holds the job's grant nor is signalled by its stop. Filled in
    /// by the tick when the request did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<u64>,
    /// `waiting`, `granted`, or one of the ends: `done`, `cancelled`, `gone` (the wrapper left the
    /// box's cgroup, or its request was removed), `stopped` (the owner stopped it from the cockpit,
    /// [`ask_owner_stop`]; never from a box's file).
    pub state: String,
    /// When skein first saw it, by the host's clock.
    pub queued: String,
    #[serde(default)]
    pub granted: String,
    #[serde(default)]
    pub ended: String,
    /// Why a waiting job did not start on the last tick, such as `waiting for 2 cores (1 free)`.
    #[serde(default)]
    pub reason: String,
    /// The cores it asks for, held by [`schedule`] to the per-job cap and the machine. Zero until
    /// the tick fills in a job that named none ([`ask_unnamed`]), and in a queue from before cores,
    /// read as [`DEFAULT_CORES`].
    #[serde(default)]
    pub cores: u32,
    /// The fewest it will start with, at most `cores`; `0` ⇒ all of `cores`.
    #[serde(default)]
    pub min: u32,
    /// The cores it was granted: `cores`, or fewer down to `min`. Zero until it is granted.
    #[serde(default)]
    pub granted_cores: u32,
    /// What it used, read from its own cgroup once it ended ([`cgroup::finish`]). `None` while it
    /// runs, and for a job that never had a cgroup of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<Usage>,
    /// The command in two words, for another box's view: [`short_command`] of its argv. Also what
    /// its runs are kept under in the history ([`history`]).
    #[serde(default)]
    pub short: String,
    /// The cores it is using now, from its own cgroup between the last two ticks. `None` while it
    /// waits, before a second reading, and for a job with no cgroup of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub using: Option<f64>,
    /// The memory it holds now, in MiB, from its own cgroup's `memory.current`. `None` as `using`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_mib: Option<u64>,
    /// The memory it is expected to need before it may start, in MiB, set each tick while it
    /// waits from [`memory_estimate_mib`]. Zero in a queue from before the history, and then the
    /// class default.
    #[serde(default)]
    pub memory_need_mib: u64,
    /// The free memory, in MiB, of the reading it was granted against. While the reading the
    /// schedule sees is still that one, the job's memory is not in it yet: the reading is taken at
    /// most every 30 s and the queue ticks every 2, so [`schedule`] takes the job's need off the
    /// free memory itself until a new reading arrives (SKEIN-1572). `None` when it was granted with
    /// memory unread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_reading: Option<u64>,
    /// Whether the last [`schedule`] held newer jobs back for its memory: refused for memory after
    /// waiting [`MEMORY_HOLD_AFTER`], with memory that running jobs ending can free (SKEIN-1570).
    /// While it is, and on the pass its memory is free, it goes before every other job of its kind
    /// ([`rank`]), so a job of a repo holding fewer cores does not take that memory either.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub memory_hold: bool,
    /// Whether a tick ever capped it at its grant while it ran ([`cgroup::cap`], SKEIN-1586):
    /// what its run in the history says, so a capped run does not teach its command's default
    /// cores.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub capped: bool,
    /// Whether its box has notice of a restart (`state::notice`): nothing starts in a box about to
    /// stop, so it waits with [`BOX_RESTARTS`] and holds nothing up.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub box_restarts: bool,
    /// Whether its wrapper is waiting for its box's own heavy-work lock ([`Request::box_lock`],
    /// as its file says on each tick). It waits with [`BEHIND_OWN_BOX`] and holds nothing up.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub box_lock: bool,
    /// The seconds its command usually runs, from the history ([`history::History::secs`]): set
    /// while it waits and kept once it runs, so a waiting job can be told roughly when it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_secs: Option<i64>,
    /// How many processes skein stopped in its cgroup after it ended: what its command left
    /// running once its wrapper had gone ([`cgroup::stop_leftovers`]).
    #[serde(default)]
    pub leftovers: u32,
    /// When it was first read using under [`IDLE_BELOW`], with every reading since under it too;
    /// empty while it is read busy and once it is not running. A tick with no reading of it leaves
    /// this as it was. It is idle once this is [`IDLE_AFTER`] ago ([`Job::idle_secs`]).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub idle_since: String,
    /// The status its command exited with, as its wrapper wrote it beside `done` (SKEIN-1633):
    /// `0` passed, anything else failed. Only a job that ended `done` has one, so a job the owner
    /// stopped (`stopped`, whose wrapper exits 137) never reads as a command that failed; `None`
    /// too for a job cancelled or gone, and one whose wrapper predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<u8>,
    /// The machine its box asked it to run on ([`Request::on`]), while it is `sending` and after.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub on: String,
    /// Why it runs here after all, when it was asked to run on [`Job::on`] (`remotejob::send`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub on_said: String,
    /// What crossed and where it runs, once it is `sent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<remote::Sent>,
    /// When skein, by the host's clock, last took up its box's ask to move it ahead of the box's
    /// other waiting jobs (`<id>.bump`, [`take_bumps`]). Empty for a job never bumped. It orders
    /// the box's own jobs among themselves and nothing else ([`in_line`]).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bumped: String,
    /// When skein, by the host's clock, last took up the owner's ask from the cockpit to move it to
    /// the front of the whole fleet ([`ask_owner_front`], SKEIN-1890). Empty for a job never
    /// moved. Unlike [`Job::bumped`] it orders every waiting job, of every box, repo and machine,
    /// and it is the first key of [`rank`]. Written by the tick alone, from a file only the host
    /// can write ([`fronts_dir`]); never from anything a box wrote.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fronted: String,
}

/// What a finished job used, from its own cgroup.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Its CPU time over the seconds it ran: the cores it used on average.
    pub avg_cores: f64,
    /// The most memory it held at once, in MiB. `None` where the kernel did not count it.
    pub peak_mem_mib: Option<u64>,
    /// The seconds it ran, from its grant to the tick that saw it end, by the host's clock.
    pub secs: i64,
    /// The most cores it was seen using between two of the queue's readings ([`cgroup::Rates`]).
    /// `None` for a job that ended before it was read twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_cores: Option<f64>,
}

impl Usage {
    /// From what the job's cgroup counted over `secs` seconds of running, and the highest rate the
    /// queue read while it ran. A job that ran under a second is averaged over one, so its average
    /// is its CPU seconds.
    pub fn from_cgroup(counted: &cgroup::Usage, secs: i64, peak_cores: Option<f64>) -> Usage {
        let secs = secs.max(0);
        Usage {
            avg_cores: counted.cpu_usec as f64 / 1e6 / secs.max(1) as f64,
            peak_mem_mib: counted.memory_peak.map(|b| b >> 20),
            secs,
            peak_cores,
        }
    }

    /// For a person: `used 1.5 cores on average, at most 2.0 GB`.
    pub fn said(&self) -> String {
        let cores = format!("used {:.1} cores on average", self.avg_cores);
        match self.peak_mem_mib {
            Some(mib) => format!("{cores}, at most {:.1} GB", mib as f64 / 1024.0),
            None => cores,
        }
    }
}

/// A command in at most two words, for showing to another box: its program's name and its first
/// argument that is not a flag, such as `cargo test`. Never the whole argv, which may hold paths,
/// tokens or values another box has no business reading. Of each word only what follows its last
/// `/` is kept, an argument with an `=` is never taken (`KEY=value`, `--flag=value`), and each is
/// cut to 40 characters.
///
/// It is also what a command's runs are kept under in the history, so leading launchers are skipped
/// first, with their own flags and arguments: `env`, `bash`/`sh`/`zsh`/`dash`, `timeout`, `nice`,
/// `nohup`, `stdbuf`, `time` and `ionice`, stacked in any order. `env A=1 timeout 200 bash x.sh
/// foo` is `x.sh foo`; kept whole it would be `env timeout`, one record for every command run that
/// way, without the word that tells them apart. A shell given `-c` or `-s` has no script to name, so it
/// is `bash -c` (or `-s`). A command that is nothing but launchers, such as `timeout 200`, is named
/// as before.
pub fn short_command(argv: &[String]) -> String {
    let word = |w: &str| -> String {
        w.rsplit('/')
            .next()
            .unwrap_or("")
            .chars()
            .take(40)
            .collect()
    };
    // The flags of each launcher that take the next word as their value. A flag given its value
    // after an `=`, or joined to it (`-n5`, `-oL`), is one word and needs no entry.
    let takes_value = |launcher: &str, flag: &str| -> bool {
        let flags: &[&str] = match launcher {
            "env" => &["-u", "--unset", "-C", "--chdir", "-S", "--split-string"],
            "timeout" => &["-s", "--signal", "-k", "--kill-after"],
            "nice" => &["-n", "--adjustment"],
            "stdbuf" => &["-i", "-o", "-e", "--input", "--output", "--error"],
            "time" => &["-f", "--format", "-o", "--output"],
            "ionice" => &[
                "-c",
                "--class",
                "-n",
                "--classdata",
                "-p",
                "--pid",
                "-P",
                "--pgid",
                "-u",
                "--uid",
            ],
            _ => &[],
        };
        flags.contains(&flag)
    };
    let mut i = 0;
    while let Some(launcher) = argv.get(i).map(|p| word(p)) {
        let mut j = i + 1;
        match launcher.as_str() {
            "env" | "timeout" | "nice" | "stdbuf" | "time" | "ionice" | "nohup" => {
                while let Some(a) = argv.get(j) {
                    if a == "--" {
                        j += 1;
                        break;
                    }
                    let is_flag = a.starts_with('-') && a.len() > 1;
                    if !(is_flag || (launcher == "env" && a.contains('='))) {
                        break;
                    }
                    j += if is_flag && takes_value(&launcher, a) {
                        2
                    } else {
                        1
                    };
                }
                // `timeout`'s own first plain word is its duration, not the command.
                if launcher == "timeout" {
                    j += 1;
                }
            }
            "bash" | "sh" | "zsh" | "dash" => {
                while let Some(a) = argv.get(j) {
                    if a == "--" {
                        j += 1;
                        break;
                    }
                    if !(a.starts_with('-') || a.starts_with('+')) || a.len() < 2 {
                        break;
                    }
                    // A cluster of short options, such as `-ec`: `-c` means the next word is
                    // shell code and `-s` means the script is read from stdin, so there is no
                    // script to name, and the code is not a name either (it may hold anything, and
                    // is never the same twice). The shell and that flag are the most there is.
                    let cluster = !a.starts_with("--");
                    if cluster {
                        if let Some(mode) = a[1..].chars().find(|&c| c == 'c' || c == 's') {
                            return format!("{launcher} -{mode}");
                        }
                    }
                    // `-o pipefail`, `+O extglob`, `--rcfile <file>`: the option is the next word.
                    let value_next = match cluster {
                        true => a.ends_with('o') || a.ends_with('O'),
                        false => a == "--rcfile" || a == "--init-file",
                    };
                    j += if value_next { 2 } else { 1 };
                }
            }
            _ => break,
        }
        i = j;
    }
    // Nothing but launchers: named as before, from the first word.
    let argv = match i < argv.len() {
        true => &argv[i..],
        false => argv,
    };
    let Some(program) = argv.first().map(|p| word(p)).filter(|p| !p.is_empty()) else {
        return String::new();
    };
    match argv[1..]
        .iter()
        .find(|a| !a.starts_with('-') && !a.contains('='))
        .map(|a| word(a))
        .filter(|a| !a.is_empty())
    {
        Some(first) => format!("{program} {first}"),
        None => program,
    }
}

impl Job {
    /// Whether it is another machine's job, run here in a visiting box: its repo is a visiting
    /// repo ([`VISITING`]). It ranks after every job of this machine's own (the owner's answer to
    /// question 3 of `docs/designs/jobs-on-another-machine.md`), so it gets only the cores no
    /// local job is waiting for.
    pub fn visiting(&self) -> bool {
        self.repo.starts_with(VISITING)
    }

    /// Waiting, running, on its way to another machine (`sending`) or running there (`sent`,
    /// [`remote`]): a job whose wrapper is still there to end it.
    fn is_active(&self) -> bool {
        self.state == "waiting"
            || self.state == "granted"
            || self.state == "sending"
            || self.state == "sent"
    }

    /// The seconds a granted job has been idle at `now`, once it counts as idle: read under
    /// [`IDLE_BELOW`] on every reading for at least [`IDLE_AFTER`]. `None` for any other job.
    pub fn idle_secs(&self, now: DateTime<Utc>) -> Option<i64> {
        if self.state != "granted" || self.idle_since.is_empty() {
            return None;
        }
        let secs = secs_between(&self.idle_since, now);
        (secs >= IDLE_AFTER.as_secs() as i64).then_some(secs)
    }

    /// The cores a granted job holds: what [`schedule`] gave it.
    fn holds(&self) -> u32 {
        self.granted_cores
    }

    /// The memory it is expected to need, in MiB: [`Job::memory_need_mib`], which the tick sets
    /// on every waiting job before it schedules any.
    fn memory_need(&self) -> u64 {
        self.memory_need_mib
    }

    /// The memory a running job would give back by ending, in MiB: what its cgroup holds, or,
    /// before its first reading, what it is expected to need.
    fn memory_held(&self) -> u64 {
        self.mem_mib.unwrap_or_else(|| self.memory_need())
    }

    /// The memory a running job was promised and has not taken yet, in MiB, against a reading of
    /// `free` MiB free (SKEIN-1522). A job is granted against the memory it is expected to need
    /// ([`Job::memory_need`]), but a build holds little in its first minutes and most at its link
    /// or its test run; a reading taken in between counts only what it holds, and the rest of what
    /// it was promised would be granted again to the next job, which then fails or is killed when
    /// the first reaches its peak. So: all of its need while `free` is the reading it was granted
    /// against, which does not have it in it yet (SKEIN-1572); after that, its need less what its
    /// cgroup holds now ([`Job::mem_mib`]); nothing for a job with no cgroup to read, whose share
    /// of the reading cannot be told apart from its box's.
    fn memory_promised(&self, free: u64) -> u64 {
        if self.mem_reading == Some(free) {
            return self.memory_need();
        }
        self.mem_mib
            .map(|held| self.memory_need().saturating_sub(held))
            .unwrap_or(0)
    }
}

/// The fewest cores a job starts with when its `skein-job run` named none ([`ask_unnamed`]): what
/// its command used before in its repo, by [`history::History::cores`], held to `cap`;
/// [`DEFAULT_CORES`] before it has run.
pub fn default_cores(history: &history::History, job: &Job, cap: u32) -> u32 {
    history
        .cores(&job.repo, &job.short, cap)
        .unwrap_or(DEFAULT_CORES)
}

/// Fill in the ask of a job whose `skein-job run` named no cores: every core one job may have,
/// `cap`, and at least `learned`, what its command used before ([`default_cores`]), as its `--min`
/// unless it named one (SKEIN-1522).
///
/// **Why not `learned` as the ask.** The ask is also the grant's upper bound, and the grant is what
/// the job's tools are told (`CARGO_BUILD_JOBS` and the rest) and what it is capped at beside
/// another job. A command that once averaged under a core then ran on one core on an idle machine,
/// averaged under a core again because its tools were told one, and so taught the next run one: a
/// one-core trap it could never leave, reported from three boxes. With the learned figure as the
/// least it starts with, it still waits no longer than its command's past use says it must, and on
/// a quiet machine it is granted what is free up to the cap, so its next run is measured at what it
/// can use.
pub fn ask_unnamed(job: &mut Job, learned: u32, cap: u32) {
    let cap = cap.max(1);
    job.cores = cap;
    if job.min == 0 {
        job.min = learned.clamp(1, cap);
    }
}

/// The memory a job is expected to need before it may start, in MiB: its command's past peak in
/// its repo plus a margin, by [`history::History::memory_mib`]; a default per class before it has
/// been counted.
pub fn memory_estimate_mib(history: &history::History, job: &Job) -> u64 {
    history
        .memory_mib(&job.repo, &job.short)
        .unwrap_or_else(|| class_memory_mib(&job.class))
}

/// The memory a job of `class` is expected to need while its command has no history, in MiB.
fn class_memory_mib(class: &str) -> u64 {
    match class {
        "webkit" | "train" => 4096,
        // Measured: a CI run with every stage at once peaked at about 7 GB on a peer box, so 3 GB
        // started runs the memory free could not hold.
        "ci" => 4096,
        _ => 2048,
    }
}

/// The queue file.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Queue {
    #[serde(default = "schema_one")]
    pub schema: u32,
    /// In the order skein first saw them, which is the order they are granted in.
    #[serde(default)]
    pub jobs: Vec<Job>,
}

fn schema_one() -> u32 {
    1
}

/// What jobs may be granted, and the machine reading it was worked out from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// The machine's cores.
    pub cores: u32,
    /// The most one job may ask for (`jobs_max_cores_per_job`).
    pub max_cores_per_job: u32,
    /// How far the cores granted may run past `cores` (`jobs_oversubscribe`).
    pub oversubscribe: f64,
    /// The memory free to start a job with, in MiB, or `None` when it could not be read, and then
    /// no job waits on memory.
    pub mem_free_mib: Option<u64>,
}

impl Limits {
    /// The most cores that may be granted at once: the cores times the oversubscription, rounded
    /// down. Never below the cores themselves.
    pub fn grant_ceiling(&self) -> u32 {
        (self.cores as f64 * self.oversubscribe.max(1.0)).floor() as u32
    }
}

/// The limits as configured, against the machine as last measured. The cores are the sandbox's
/// `nproc` and the free memory its `MemAvailable`, both from the one resource reading
/// (`fleet::fleet_resources`, `mem_total - mem_used`); the cores fall back to this process's own
/// count when the sandbox did not answer, since skein-server runs in the sandbox, and a reading
/// the sandbox has stopped refreshing gates no job on memory.
pub fn limits() -> Limits {
    let config = crate::config::load_config();
    let reading = crate::fleet::fleet_resources();
    let cores = reading
        .as_ref()
        .map(|r| r.cpus)
        .filter(|&c| c > 0)
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get() as u64)
                .unwrap_or(1)
        });
    let mem_free_mib = reading
        .filter(|r| r.mem_total > 0 && !r.stale)
        .map(|r| r.mem_total.saturating_sub(r.mem_used));
    Limits {
        cores: u32::try_from(cores).unwrap_or(u32::MAX).max(1),
        max_cores_per_job: match config.jobs_max_cores_per_job {
            0 => DEFAULT_MAX_CORES_PER_JOB,
            n => n,
        },
        oversubscribe: match config.jobs_oversubscribe {
            x if x.is_finite() && x >= 1.0 => x,
            _ => DEFAULT_OVERSUBSCRIBE,
        },
        mem_free_mib,
    }
}

/// The cores as [`schedule`] left them, for the views.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pool {
    pub cores: u32,
    /// Granted to running jobs, fleet-wide, idle ones too.
    pub granted: u32,
    /// What a waiting job could start with now.
    pub free: u32,
    /// Of `granted`, the cores of idle jobs, which `free` counts as free (SKEIN-1469).
    pub lent: u32,
}

/// One box's view of its jobs: what the wrapper waits on.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct View {
    #[serde(default = "schema_one")]
    pub schema: u32,
    /// RFC3339, when skein wrote it.
    #[serde(default)]
    pub at: String,
    /// The machine's cores.
    #[serde(default)]
    pub cores: u32,
    /// Cores granted to running jobs, fleet-wide.
    #[serde(default)]
    pub granted: u32,
    /// Cores a waiting job could start with now.
    #[serde(default)]
    pub free: u32,
    /// Of `granted`, the cores of idle jobs, lent to waiting ones ([`Pool::lent`]).
    #[serde(default)]
    pub lent: u32,
    #[serde(default)]
    pub running: usize,
    #[serde(default)]
    pub jobs: Vec<ViewJob>,
    /// Every waiting job that goes before this box's first waiting one, in the order they go, each
    /// named with its box. Empty when nothing of this box waits.
    #[serde(default)]
    pub ahead: Vec<Ahead>,
    /// Every running job in the fleet, the most cores first, each named with its box: who holds
    /// the cores a waiting job of this box waits for (SKEIN-1608). Empty when nothing of this box
    /// waits.
    #[serde(default)]
    pub holders: Vec<Holder>,
    /// Why nothing is granted now, while skein cannot read the queue ([`UNREAD_IN_A_BOX`]), and
    /// empty while it can. The jobs beside it are as the last tick that read the queue left them.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unread: String,
}

/// A running job, in a view whose box has a job waiting.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Holder {
    #[serde(rename = "box")]
    pub box_name: String,
    /// Its command in two words ([`short_command`]): never its whole argv.
    pub command: String,
    /// The cores it holds.
    pub cores: u32,
    /// Seconds it has run so far.
    pub secs: i64,
    /// The seconds its command usually runs ([`Job::expect_secs`]), when it has run before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_secs: Option<i64>,
}

/// A waiting job ahead of the box's own, in its view.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ahead {
    #[serde(rename = "box")]
    pub box_name: String,
    pub id: String,
    pub class: String,
    /// Its command in two words, such as `cargo test` ([`short_command`]): never its whole argv.
    #[serde(default)]
    pub command: String,
    /// The cores it asks for.
    pub cores: u32,
}

/// One of the box's own jobs, in its view.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewJob {
    pub id: String,
    pub class: String,
    pub command: String,
    pub cwd: String,
    pub state: String,
    /// The cores it asks for.
    #[serde(default)]
    pub cores: u32,
    /// The fewest it will start with.
    #[serde(default)]
    pub min: u32,
    /// The cores it was granted; zero while it waits.
    #[serde(default)]
    pub granted_cores: u32,
    /// Its place among every waiting job in the fleet, in the order they go, from 1. `None` once
    /// it is not waiting.
    pub position: Option<usize>,
    pub reason: String,
    /// Seconds it waited, or has waited so far, by the host's clock.
    pub waited_secs: i64,
    /// Seconds it ran, once it has ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ran_secs: Option<i64>,
    /// What it used, once it has ended and was measured; `reason` then says it in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<Usage>,
    /// Seconds it has been idle, while it runs idle and its cores are lent ([`Job::idle_secs`]);
    /// `reason` then says it in words, such as `idle 6m, its cores lent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_secs: Option<i64>,
    /// Roughly how many seconds until it starts, while it waits for cores: when enough running
    /// jobs are expected to have ended, by how long their commands usually run, to free its
    /// cores and those of every job ahead of it ([`rough_start`]). `None` when no such guess can
    /// be made: it waits on something else, or a job it waits behind has never run before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_secs: Option<i64>,
    /// [`Job::on`], [`Job::on_said`] and [`Job::sent`], for the wrapper to say (SKEIN-1743).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub on: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub on_said: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<remote::Sent>,
}

// ───────────────────────────── one tick ─────────────────────────────

/// The places one tick reads and writes. [`Places::live`] in skein-server; a test names its own.
#[derive(Debug, Clone)]
pub struct Places {
    /// `requests/`, holding one drop-box per box.
    pub requests: PathBuf,
    /// The box state root: `<states>/<box>/signals/` is where each view goes.
    pub states: PathBuf,
    pub queue: PathBuf,
    /// The cgroup parent of every box: `<cgroups>/<box>/cgroup.procs`.
    pub cgroups: PathBuf,
}

impl Places {
    /// What each command used before ([`history`]): beside the queue, on the host, written by the
    /// tick alone.
    pub fn history(&self) -> PathBuf {
        self.queue.with_file_name("history.json")
    }

    pub fn live() -> Places {
        Places {
            requests: PathBuf::from(requests_dir()),
            states: crate::state::boxes::root(&crate::config::skein_home()),
            queue: queue_path(),
            // The cgroup root's guard, which a test must pin (SKEIN-1840): the tick writes job
            // cgroups and weights under this.
            cgroups: PathBuf::from(crate::util::cgroup_root())
                .join(crate::fleet::boxes_cgroup_rel()),
        }
    }
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn parse_stamp(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn secs_between(from: &str, to: DateTime<Utc>) -> i64 {
    parse_stamp(from)
        .map(|f| (to - f).num_seconds().max(0))
        .unwrap_or(0)
}

/// A request id: a filename, so the whitelist every other queue's ids keep.
pub(crate) fn id_is_nameable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// What the boxes' drop-boxes hold, and what in them is there and could not be read.
#[derive(Debug, Default)]
pub struct Requests {
    /// By box and then by id.
    pub boxes: BTreeMap<String, BTreeMap<String, Request>>,
    /// The folder of every drop-box could not be read, or not all of it.
    all_unread: bool,
    /// The boxes whose drop-box could not be read, or not all of it.
    boxes_unread: BTreeSet<String>,
    /// The requests, by box and id, whose file could not be read as one, or is another id's.
    unread: BTreeSet<(String, String)>,
}

impl Requests {
    /// Whether job `id` of box `name` has no request here because it could not be read, which says
    /// nothing about whether there is one.
    fn unread(&self, name: &str, id: &str) -> bool {
        let read = self.boxes.get(name).is_some_and(|m| m.contains_key(id));
        !read
            && (self.all_unread
                || self.boxes_unread.contains(name)
                || self.unread.contains(&(name.to_string(), id.to_string())))
    }
}

/// Every box's requests. What is there and cannot be read, or says another id than its name, is
/// kept apart from what is not there ([`Requests::unread`]): the second ends a job.
pub fn read_requests(dir: &Path) -> Requests {
    let there = |e: &std::io::Error| e.kind() != std::io::ErrorKind::NotFound;
    let mut out = Requests::default();
    let boxes = match std::fs::read_dir(dir) {
        Ok(boxes) => boxes,
        Err(e) => {
            out.all_unread = there(&e);
            return out;
        }
    };
    for entry in boxes {
        let Ok(entry) = entry else {
            out.all_unread = true;
            continue;
        };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        // The entry's own type, which is not followed: a box's drop-box is a directory the launcher
        // made, never a link.
        if !crate::util::valid_name(&name) {
            continue;
        }
        let files = match entry.file_type() {
            Ok(t) if !t.is_dir() => continue,
            Ok(_) => std::fs::read_dir(entry.path()),
            Err(e) => Err(e),
        };
        let files = match files {
            Ok(files) => files,
            Err(e) => {
                if there(&e) {
                    out.boxes_unread.insert(name);
                }
                continue;
            }
        };
        let mut mine = BTreeMap::new();
        for file in files {
            let Ok(file) = file else {
                out.boxes_unread.insert(name.clone());
                continue;
            };
            let Some(id) = file
                .file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".json"))
                .map(str::to_string)
            else {
                continue;
            };
            if !id_is_nameable(&id) {
                continue;
            }
            // **Opened, then checked, and only what was opened is read** (`boxfile::read_text`:
            // `O_NOFOLLOW | O_NONBLOCK`, a regular file by `fstat`, at most the cap). skein-server
            // can read what no box may, and the box writes this directory: a check of the path
            // followed by a read of the path lets the box swap the file for a link to a host file
            // in between, and a FIFO would park this loop until something wrote to it.
            let req = match crate::boxfile::read_text(&file.path(), MAX_REQUEST_BYTES) {
                Ok(text) => serde_json::from_str::<Request>(&text).ok(),
                Err(e) if !there(&e) => continue,
                Err(_) => None,
            };
            match req.filter(|req| req.id == id) {
                Some(req) => {
                    mine.insert(id, req);
                }
                None => {
                    out.unread.insert((name.clone(), id));
                }
            }
        }
        out.boxes.insert(name, mine);
    }
    out
}

/// Whether `pid` is in box `name`'s cgroup or one under it, by the kernel's `cgroup.procs`: the
/// box's own processes are in its leaf and a granted job's in a cgroup of its own
/// ([`cgroup`]). A box with no cgroup to read (no delegation) falls back to the pid existing at all,
/// since boxes share the sandbox's pid namespace.
pub fn pid_in_box(cgroups: &Path, name: &str, pid: u32) -> bool {
    if pid <= 1 {
        return false;
    }
    cgroup::pid_in_subtree(&cgroups.join(name), pid)
        .unwrap_or_else(|| Path::new("/proc").join(pid.to_string()).exists())
}

/// When process `pid` started, in the kernel's clock ticks since boot. `None` when there is no such
/// process.
pub fn started_at(pid: u32) -> Option<u64> {
    started_in(Path::new("/proc"), pid)
}

fn started_in(proc: &Path, pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(proc.join(pid.to_string()).join("stat")).ok()?;
    crate::util::parse_proc_starttime(&stat)
}

/// Whether `pid` is still the process that started at `started`. `None` is a job whose start was
/// never read, which only its pid names.
fn still_the_same(proc: &Path, pid: u32, started: Option<u64>) -> bool {
    started.is_none() || started_in(proc, pid) == started
}

/// Whether a job's wrapper is still in its box: its pid is ([`pid_in_box`]), and is still the
/// process that started at `started`.
pub fn wrapper_alive(cgroups: &Path, name: &str, pid: u32, started: Option<u64>) -> bool {
    pid_in_box(cgroups, name, pid) && still_the_same(Path::new("/proc"), pid, started)
}

/// Whether skein has asked box `name` to free memory: a `memory` ask in its resource signal,
/// `signals/resources.json`, which skein-server writes (`resource_signal`), read by `state`.
fn memory_asked(states: &Path, name: &str) -> bool {
    crate::state::boxes::asked_to_free_memory(&states.join(name))
}

/// Each active job's wrapper by its box, pid and start, and whether it was there.
type Looked = BTreeMap<(String, u32, Option<u64>), bool>;

/// Which wrappers of `queue`'s active jobs are there, and then what the boxes ask.
///
/// **In that order.** A wrapper writes how its job ended and then exits, and one whose job ran on
/// another machine exits at once. Read the other way round, one that did both in between left a
/// request that says it runs and a process that is gone, and a job that ended with a status was
/// `gone` for good (SKEIN-2101). One that exits after it was looked at is found by the next tick,
/// which reads what it wrote.
fn look(
    places: &Places,
    queue: Option<&Queue>,
    alive: &dyn Fn(&str, u32, Option<u64>) -> bool,
) -> (Looked, Requests) {
    let looked = queue
        .into_iter()
        .flat_map(|q| q.jobs.iter().filter(|j| j.is_active()))
        .map(|j| {
            let there = alive(&j.box_name, j.pid, j.started);
            ((j.box_name.clone(), j.pid, j.started), there)
        })
        .collect();
    (looked, read_requests(&places.requests))
}

/// Bring the queue up to date with what the boxes wrote and which wrappers are still alive.
///
/// An active job ends when its box marks it `cancelled` or `done`, when its request file is gone,
/// or when its wrapper has left the box's cgroup: `alive` is given its box, pid and start. A new request is appended, after every job
/// already queued, if its wrapper is alive and its box has fewer than [`PER_BOX`] active.
///
/// **A request that could not be read is not one that is gone** ([`Requests`]): its job is left as
/// it is while its wrapper lives. Ended, a running job's cores would be given out a second time
/// while it still uses them, and a waiting one's wrapper would give up.
pub fn merge(
    queue: &mut Queue,
    requests: &Requests,
    alive: &dyn Fn(&str, u32, Option<u64>) -> bool,
    repo_of: &dyn Fn(&str) -> String,
    now: DateTime<Utc>,
) {
    let mut known = BTreeSet::new();
    for job in queue.jobs.iter_mut() {
        known.insert((job.box_name.clone(), job.id.clone()));
        if !job.is_active() {
            continue;
        }
        let req = requests
            .boxes
            .get(&job.box_name)
            .and_then(|m| m.get(&job.id));
        let unread = requests.unread(&job.box_name, &job.id);
        let end = match req.map(|r| r.state.as_str()) {
            None if unread && alive(&job.box_name, job.pid, job.started) => continue,
            None => Some("gone"),
            Some("cancelled") => Some("cancelled"),
            Some("done") => Some("done"),
            // The pid skein first saw, not whatever the file says now: a box cannot keep a grant
            // by naming another of its live processes.
            Some(_) if !alive(&job.box_name, job.pid, job.started) => Some("gone"),
            Some(_) => None,
        };
        if let Some(end) = end {
            job.state = end.into();
            job.ended = stamp(now);
            job.reason.clear();
            job.exit = match end {
                "done" => req.and_then(|r| r.exit).and_then(|e| u8::try_from(e).ok()),
                _ => None,
            };
        }
        // Kept while it is `sending` too: a job sent back to run here waits for that lock then.
        job.box_lock =
            matches!(job.state.as_str(), "waiting" | "sending") && req.is_some_and(|r| r.box_lock);
    }
    for (name, mine) in &requests.boxes {
        let mut active = queue
            .jobs
            .iter()
            .filter(|j| &j.box_name == name && j.is_active())
            .count();
        for (id, req) in mine {
            if known.contains(&(name.clone(), id.clone())) {
                continue;
            }
            if matches!(req.state.as_str(), "cancelled" | "done")
                || !alive(name, req.pid, req.started)
            {
                continue;
            }
            if active >= PER_BOX {
                break;
            }
            active += 1;
            let class = match CLASSES.contains(&req.class.as_str()) {
                true => req.class.clone(),
                false => "build".into(),
            };
            let mut command = req.argv.join(" ");
            if command.len() > 300 {
                let mut cut = 300;
                while !command.is_char_boundary(cut) {
                    cut -= 1;
                }
                command.truncate(cut);
                command.push('…');
            }
            let mut job = Job {
                id: id.clone(),
                box_name: name.clone(),
                repo: repo_of(name),
                class,
                command,
                cwd: req.cwd.chars().take(1024).collect(),
                pid: req.pid,
                started: req.started,
                state: "waiting".into(),
                queued: stamp(now),
                min: req.min.unwrap_or(0),
                short: short_command(&req.argv),
                box_lock: req.box_lock,
                ..Job::default()
            };
            // No ask is left at zero, and the tick fills it from the command's history before it
            // is scheduled.
            job.cores = req.cores.unwrap_or(0);
            // Asked to run on another machine: `sending` until `remotejob::send` says where it
            // runs. Never granted while it is (the schedule takes only `waiting` jobs).
            let on = req.on.trim();
            if !on.is_empty() && on.len() <= 128 {
                job.on = on.to_string();
                job.state = "sending".into();
            }
            queue.jobs.push(job);
        }
    }
}

/// The cores of every granted job, by repo: what decides whose waiting job goes next.
fn cores_by_repo(queue: &Queue) -> BTreeMap<String, u32> {
    let mut per_repo: BTreeMap<String, u32> = BTreeMap::new();
    for j in queue.jobs.iter().filter(|j| j.state == "granted") {
        *per_repo.entry(j.repo.clone()).or_default() += j.holds();
    }
    per_repo
}

/// The order waiting jobs go in, as it stands: every job of this machine's own before any visiting
/// one ([`Job::visiting`]); then the job of the repo holding the fewest cores first, and among
/// equals the one skein saw first, with a box's bumped jobs before its others ([`in_line`]).
/// Indices into `queue.jobs`. Also each box's place in the queue in its repo's view
/// (`resource_signal::repo_view`, SKEIN-1390), so the two cannot disagree.
pub(crate) fn waiting_order(queue: &Queue) -> Vec<usize> {
    let per_repo = cores_by_repo(queue);
    let line = in_line(queue);
    let mut order: Vec<usize> = (0..queue.jobs.len())
        .filter(|&i| queue.jobs[i].state == "waiting")
        .collect();
    order.sort_by_key(|&i| rank(queue, &per_repo, &line, i));
    order
}

/// Where waiting job `i` goes: [`waiting_order`]'s key, and the one [`schedule`] picks by. A job
/// the owner moved to the front ([`Job::fronted`]) goes before every other, the latest moved
/// first. Then a job holding newer jobs back for its memory ([`Job::memory_hold`], from the last pass) goes before
/// every other job of its kind, local or visiting: aging, read from skein's own clock and the
/// memory reading, never from anything a box wrote. The last key is its place in line, `line[i]`
/// ([`in_line`]), which is `i` for every job no bump has moved.
fn rank(
    queue: &Queue,
    per_repo: &BTreeMap<String, u32>,
    line: &[usize],
    i: usize,
) -> (
    bool,
    std::cmp::Reverse<Option<DateTime<Utc>>>,
    bool,
    bool,
    u32,
    usize,
) {
    let job = &queue.jobs[i];
    let fronted = parse_stamp(&job.fronted);
    (
        fronted.is_none(),
        std::cmp::Reverse(fronted),
        job.visiting(),
        !job.memory_hold,
        per_repo.get(&job.repo).copied().unwrap_or(0),
        line[i],
    )
}

/// Each job's place in line, by index into `queue.jobs`: the first-come key [`rank`] ends with.
///
/// **A bump moves a job ahead of its own box's waiting jobs and of no other box's** (SKEIN-1388:
/// "a coordinator box can bump its own repo's jobs"). The waiting jobs of one box, taken apart by
/// [`Job::memory_hold`] since that key comes before this one, keep between them exactly the places
/// they had, and only share those places out again: the bumped first, the latest bump first, then
/// the rest as skein first saw them. So every other box's job sits between the same jobs as before
/// and its place in the queue does not move. A job that is not waiting keeps its own index.
pub(crate) fn in_line(queue: &Queue) -> Vec<usize> {
    let mut line: Vec<usize> = (0..queue.jobs.len()).collect();
    let mut groups: BTreeMap<(&str, bool), Vec<usize>> = BTreeMap::new();
    for (i, job) in queue.jobs.iter().enumerate() {
        if job.state == "waiting" {
            groups
                .entry((job.box_name.as_str(), job.memory_hold))
                .or_default()
                .push(i);
        }
    }
    for places in groups.into_values() {
        let mut who = places.clone();
        who.sort_by_key(|&i| {
            let bumped = parse_stamp(&queue.jobs[i].bumped);
            (bumped.is_none(), std::cmp::Reverse(bumped), i)
        });
        for (place, i) in places.into_iter().zip(who) {
            line[i] = place;
        }
    }
    line
}

/// Take up each box's asks to move one of its waiting jobs ahead of its others: a file named
/// `<id>.bump` in its own drop-box, written by `skein-job bump <id>` or `run --first`. The file's
/// contents are never read, only that the entry is there: so neither a link nor a FIFO can make
/// skein read anything.
/// Each one is removed once seen, so the same job can be asked for again later, and a job that is
/// not waiting, or not this box's, is not moved. The directory is the identity, as for the job
/// files: a box can name only its own jobs, since it can write only its own drop-box.
pub fn take_bumps(requests: &Path, queue: &mut Queue, now: DateTime<Utc>) {
    let Ok(boxes) = std::fs::read_dir(requests) else {
        return;
    };
    for entry in boxes.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !crate::util::valid_name(&name) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(entry.path()) else {
            continue;
        };
        for file in files.flatten() {
            let Some(id) = file
                .file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".bump"))
                .filter(|id| id_is_nameable(id))
                .map(str::to_string)
            else {
                continue;
            };
            if let Some(job) = queue
                .jobs
                .iter_mut()
                .find(|j| j.box_name == name && j.id == id && j.state == "waiting")
            {
                job.bumped = stamp(now);
            }
            let _ = std::fs::remove_file(file.path());
        }
    }
}

fn cores_word(n: u32) -> String {
    match n {
        1 => "1 core".into(),
        n => format!("{n} cores"),
    }
}

/// Seconds as a short span, as the cockpit's `jobSpan` says it: `40s`, `6m`, `2h 5m`.
fn span(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s % 3600 < 60 => format!("{}h", s / 3600),
        s => format!("{}h {}m", s / 3600, (s % 3600) / 60),
    }
}

/// `idle 6m, its cores lent`: what an idle job's row says.
fn idle_said(secs: i64) -> String {
    format!("idle {}, its cores lent", span(secs))
}

/// `stopped 2 leftover processes`.
fn leftovers_said(n: u32) -> String {
    match n {
        1 => "stopped 1 leftover process".into(),
        n => format!("stopped {n} leftover processes"),
    }
}

/// MiB as GB for a person: `3` for 3072, `1.2` for 1228.
fn gb(mib: u64) -> String {
    let s = format!("{:.1}", mib as f64 / 1024.0);
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

/// Grant what can run.
///
/// **Which job goes next.** The waiting job of the repo that holds the fewest cores, and among
/// equals the one skein saw first; the counts move as each grant is made. So a repo alone takes
/// every core, and another repo's job that arrives goes before the busy repo's queued ones. But a
/// visiting job ([`Job::visiting`]) goes after every job of this machine's own, however many cores
/// their repos hold: a local job queued behind it goes first, and since a job that does not fit
/// holds the cores it waits for, a visiting job gets only the cores no local job is waiting for.
///
/// **Whether it starts.** All three of:
///
/// * the cores running jobs use, by `in_use` (a job it has no reading for counts at its grant),
///   plus its ask, fit the machine's cores;
/// * the cores granted in all stay within [`Limits::grant_ceiling`];
/// * the cores busy on the whole machine, by `machine_busy`, plus its ask, fit the cores: work
///   outside the queue (an agent's own browser run, another repo's tests) loads the machine too,
///   and two e2e runs beside WebKit once drove the load to 50 and timed WebKit's tests out. The
///   reading predates this pass, so what this pass grants is added to it. `None`, unread, gates
///   nothing;
/// * the memory free exceeds the job's `memory_need_mib` ([`memory_estimate_mib`], which the tick
///   sets), less what every running job was promised and does not hold yet
///   ([`Job::memory_promised`]): all of the need of a job granted since the reading was taken
///   ([`Job::mem_reading`]), since the reading is refreshed every 30 s and the queue ticks every 2,
///   so two ticks inside one reading would otherwise grant the same memory twice; and for an older
///   job, its need less what it holds now, so memory a build will take at its link is not granted
///   to another job before it gets there.
///
/// A job with a `min` starts with fewer than it asked, never fewer than `min`, when that is what
/// fits.
///
/// **An idle job's cores are lent.** A running job `idle` names ([`Job::idle_secs`], which the
/// tick passes) does not count against the ceiling, so its cores may be granted to a waiting job.
/// Its grant stands, and the moment it is not idle it counts again: the cores held may then be
/// past the ceiling, and nothing is granted until they are back within it.
///
/// **What waits behind what.** A job that does not fit for cores holds the cores it waits for:
/// every job after it waits too, so a big ask is not passed for ever by small ones, and another
/// repo's job really does get the next freed cores. A job whose wrapper waits for its own box's
/// heavy-work lock ([`Job::box_lock`]) is not granted and holds nothing up (SKEIN-1608). A job
/// refused for memory lets newer jobs pass it until it has waited [`MEMORY_HOLD_AFTER`] since it
/// was queued, by `now`; from then it holds them back, and goes first itself ([`rank`]), but only
/// while the memory free and what running jobs hold ([`Job::mem_mib`], from the last tick) would
/// be enough once they end. One that would not fit even then holds nothing up and says so: the
/// memory it lacks is held by the boxes themselves or is more than the machine has, and no job
/// ending gives it back (SKEIN-1570, SKEIN-1572). A job whose box is asked to free memory does not
/// hold anything up. Every job left waiting carries its reason, and one held back for another's
/// memory names that job. Nothing running is ever stopped here.
pub fn schedule(
    queue: &mut Queue,
    limits: Limits,
    memory_asked: &dyn Fn(&str) -> bool,
    in_use: &dyn Fn(&Job) -> Option<f64>,
    idle: &dyn Fn(&Job) -> bool,
    machine_busy: Option<f64>,
    now: DateTime<Utc>,
) -> Pool {
    let ask_cap = limits.max_cores_per_job.min(limits.cores).max(1);
    for job in queue.jobs.iter_mut().filter(|j| j.state == "waiting") {
        if job.cores == 0 {
            job.cores = DEFAULT_CORES;
        }
        job.cores = job.cores.clamp(1, ask_cap);
        job.min = match job.min {
            0 => job.cores,
            m => m.clamp(1, job.cores),
        };
    }
    let ceiling = limits.grant_ceiling();
    // The cores held against the ceiling: every running job's but an idle one's, which are lent.
    let mut granted: u32 = 0;
    let mut lent: u32 = 0;
    let mut used: f64 = 0.0;
    for j in queue.jobs.iter().filter(|j| j.state == "granted") {
        let holds = j.holds();
        match idle(j) {
            true => lent += holds,
            false => granted += holds,
        }
        used += in_use(j)
            .filter(|u| u.is_finite() && *u >= 0.0)
            .unwrap_or(holds as f64);
    }
    let free = |granted: u32, used: f64| -> u32 {
        let by_use = (limits.cores as f64 - used).floor().max(0.0) as u32;
        by_use.min(ceiling.saturating_sub(granted))
    };
    let machine_busy = machine_busy.filter(|b| b.is_finite() && *b >= 0.0);
    // What the machine has idle once this pass's grants are added to the reading; all of it when
    // there is no reading.
    let idle_now = |given: u32| -> u32 {
        match machine_busy {
            Some(busy) => (limits.cores as f64 - busy - given as f64).floor().max(0.0) as u32,
            None => u32::MAX,
        }
    };
    let mut given: u32 = 0;
    let mut per_repo = cores_by_repo(queue);
    // The memory free, less what every running job was promised and has not taken yet
    // ([`Job::memory_promised`]): all of it for a job granted since this reading was taken, which
    // the reading does not have in it yet (SKEIN-1572), and for an older one the part of its need
    // it does not hold yet (SKEIN-1522).
    let mut mem_free = limits.mem_free_mib.map(|free| {
        let promised: u64 = queue
            .jobs
            .iter()
            .filter(|j| j.state == "granted")
            .map(|j| j.memory_promised(free))
            .sum();
        free.saturating_sub(promised)
    });
    // What every running job would give back by ending, its promise included: what a job refused
    // for memory may yet have, and so whether it holds the jobs after it.
    let mut mem_running: u64 = queue
        .jobs
        .iter()
        .filter(|j| j.state == "granted")
        .map(|j| match limits.mem_free_mib {
            Some(free) if j.mem_reading != Some(free) => j.memory_held() + j.memory_promised(free),
            _ => j.memory_held(),
        })
        .sum();
    // Which jobs hold newer ones back for their memory, before the order is drawn, so one goes
    // first on the very pass it has waited long enough ([`rank`]); and one that held on the last
    // pass and now fits still goes first, or a newer job ranked before it by the repo rule takes
    // the memory just freed for it, and it is short again. Each is decided again when its turn
    // comes, against the memory the jobs granted before it have taken.
    for job in queue.jobs.iter_mut().filter(|j| j.state == "waiting") {
        let held = job.memory_hold;
        job.memory_hold = !memory_asked(&job.box_name)
            && !job.box_lock
            && !job.box_restarts
            && mem_free.is_some_and(|have| {
                holds_for_memory(job, have, mem_running, now) || (held && have > job.memory_need())
            });
    }
    let line = in_line(queue);
    let mut left = waiting_order(queue);
    // The first job that did not fit, which holds what it waits for against every job after it:
    // its repo, and for one held for its memory, what the jobs it holds back are told.
    let mut held_for: Option<Held> = None;
    while !left.is_empty() {
        let pick = left
            .iter()
            .enumerate()
            .min_by_key(|&(_, &i)| rank(queue, &per_repo, &line, i))
            .map(|(at, _)| at)
            .unwrap_or(0);
        let job = &mut queue.jobs[left.remove(pick)];
        job.memory_hold = false;
        if memory_asked(&job.box_name) {
            job.reason = "this box is asked to free memory".into();
            continue;
        }
        // Its wrapper cannot start it until the box's own job ends, so cores granted now would
        // sit unused; and it holds nothing up, since it is not waiting on the fleet.
        if job.box_lock {
            job.reason = BEHIND_OWN_BOX.into();
            continue;
        }
        if job.box_restarts {
            job.reason = BOX_RESTARTS.into();
            continue;
        }
        if let Some(held) = &held_for {
            job.reason = match (*held.repo == job.repo, &held.memory) {
                (false, _) if job.visiting() && !held.repo.starts_with(VISITING) => {
                    BEHIND_LOCAL.into()
                }
                (_, Some(said)) => said.clone(),
                (true, None) => "an earlier job goes first".into(),
                (false, None) => "another repo's job goes first".into(),
            };
            continue;
        }
        let need = job.memory_need();
        if let Some(have) = mem_free.filter(|&have| have <= need) {
            job.reason = format!("memory: needs ~{} GB, {} GB free", gb(need), gb(have));
            // Held back once it has waited long, and only while running jobs ending can free what
            // it needs, so newer jobs do not pass it on every tick for ever; never while even that
            // would not be enough, or a job that cannot fit would stop every job behind it.
            if holds_for_memory(job, have, mem_running, now) {
                job.memory_hold = true;
                job.reason.push_str(&format!(
                    "; it has waited over {}, so newer jobs wait until running jobs free it",
                    span(MEMORY_HOLD_AFTER.as_secs() as i64)
                ));
                held_for = Some(Held {
                    repo: job.repo.clone(),
                    memory: Some(format!(
                        "held back for {}'s {}, which has waited over {} for ~{} GB of memory",
                        job.box_name,
                        short_of(job),
                        span(MEMORY_HOLD_AFTER.as_secs() as i64),
                        gb(need)
                    )),
                });
            } else if mem_running > 0 && have + mem_running <= need {
                job.reason.push_str(&format!(
                    " and {} GB held by running jobs: it cannot fit while the boxes use what \
                     they do now, so it holds nothing back",
                    gb(mem_running)
                ));
            }
            continue;
        }
        let fits = free(granted, used);
        if fits < job.min {
            job.reason = format!("waiting for {} ({fits} free)", cores_word(job.min));
            held_for = Some(Held::cores(&job.repo));
            continue;
        }
        if idle_now(given) < job.min {
            let busy = machine_busy.unwrap_or(0.0) + given as f64;
            job.reason = format!(
                "machine busy: {} of {} cores in use",
                (busy * 10.0).round() / 10.0,
                limits.cores
            );
            held_for = Some(Held::cores(&job.repo));
            continue;
        }
        let give = job.cores.min(fits).min(idle_now(given));
        job.state = "granted".into();
        job.granted_cores = give;
        job.reason.clear();
        granted += give;
        given += give;
        used += give as f64;
        *per_repo.entry(job.repo.clone()).or_default() += give;
        job.mem_reading = limits.mem_free_mib;
        mem_free = mem_free.map(|m| m.saturating_sub(need));
        mem_running += need;
    }
    Pool {
        cores: limits.cores,
        granted: granted + lent,
        free: free(granted, used).min(idle_now(given)),
        lent,
    }
}

/// Whether waiting `job`, refused for memory with `have` MiB free and `running` MiB held by
/// running jobs, holds newer jobs back ([`Job::memory_hold`]): it has waited [`MEMORY_HOLD_AFTER`]
/// since it was queued, and the memory it needs can become free, `have + running` above its need.
fn holds_for_memory(job: &Job, have: u64, running: u64, now: DateTime<Utc>) -> bool {
    let need = job.memory_need();
    have <= need
        && have + running > need
        && secs_between(&job.queued, now) >= MEMORY_HOLD_AFTER.as_secs() as i64
}

/// What the first job that did not fit holds against every job after it, in [`schedule`].
struct Held {
    /// Its repo: a job of the same repo is told an earlier job goes first.
    repo: String,
    /// For a job held for its memory ([`Job::memory_hold`]), the reason every job after it is
    /// given, naming it; `None` for one held for cores.
    memory: Option<String>,
}

impl Held {
    fn cores(repo: &str) -> Held {
        Held {
            repo: repo.to_string(),
            memory: None,
        }
    }
}

fn granted_now(queue: &mut Queue, before: &BTreeSet<(String, String)>, now: DateTime<Utc>) {
    for job in queue.jobs.iter_mut() {
        if job.state == "granted" && !before.contains(&(job.box_name.clone(), job.id.clone())) {
            job.granted = stamp(now);
        }
    }
}

/// Drop jobs that ended more than [`KEEP_FINISHED`] ago.
fn prune(queue: &mut Queue, now: DateTime<Utc>) {
    queue
        .jobs
        .retain(|j| j.is_active() || secs_between(&j.ended, now) < KEEP_FINISHED.as_secs() as i64);
}

/// The jobs of box `name` that wait outside the queue because it has [`PER_BOX`] in it already, for
/// its view: without them the wrapper of each would take it that skein is not answering, and run its
/// command outside the queue. Every other request of a live wrapper is in the queue once [`merge`]
/// has run.
fn past_the_limit(
    queue: &Queue,
    name: &str,
    requests: &BTreeMap<String, Request>,
    alive: &dyn Fn(&str, u32, Option<u64>) -> bool,
) -> Vec<ViewJob> {
    let queued: BTreeSet<&str> = queue
        .jobs
        .iter()
        .filter(|j| j.box_name == name)
        .map(|j| j.id.as_str())
        .collect();
    requests
        .iter()
        .filter(|(id, r)| {
            !queued.contains(id.as_str())
                && !matches!(r.state.as_str(), "cancelled" | "done")
                && alive(name, r.pid, r.started)
        })
        .map(|(id, r)| ViewJob {
            id: id.clone(),
            command: short_command(&r.argv),
            state: "waiting".into(),
            cores: r.cores.unwrap_or(0),
            min: r.min.unwrap_or(0),
            reason: format!(
                "this box already has {PER_BOX} jobs waiting or running, the most one box may \
                 have; this one joins the queue when one of them ends"
            ),
            ..ViewJob::default()
        })
        .collect()
}

/// Box `name`'s view of the queue.
///
/// Its own jobs, in the order skein saw them, each with its place in the order waiting jobs go
/// ([`waiting_order`]); and every waiting job ahead of its first, named with its box: the owner
/// chose named over counted (2026-10-31), so the box can tell whose work it waits behind.
pub fn view_for(queue: &Queue, name: &str, pool: Pool, now: DateTime<Utc>) -> View {
    let order = waiting_order(queue);
    let place = |i: usize| order.iter().position(|&o| o == i).map(|p| p + 1);
    let ahead = order
        .iter()
        .take_while(|&&i| queue.jobs[i].box_name != name)
        .map(|&i| Ahead {
            box_name: queue.jobs[i].box_name.clone(),
            id: queue.jobs[i].id.clone(),
            class: queue.jobs[i].class.clone(),
            command: short_of(&queue.jobs[i]),
            cores: queue.jobs[i].cores,
        })
        .collect::<Vec<_>>();
    let waits = order.iter().any(|&i| queue.jobs[i].box_name == name);
    let ahead = match waits {
        true => ahead,
        false => Vec::new(),
    };
    let mut holders: Vec<Holder> = match waits {
        true => queue
            .jobs
            .iter()
            .filter(|j| j.state == "granted")
            .map(|j| Holder {
                box_name: j.box_name.clone(),
                command: short_of(j),
                cores: j.holds(),
                secs: secs_between(&j.granted, now),
                expect_secs: j.expect_secs,
            })
            .collect(),
        false => Vec::new(),
    };
    holders.sort_by_key(|h| std::cmp::Reverse(h.cores));
    let mut jobs = Vec::new();
    for (i, job) in queue.jobs.iter().enumerate() {
        if job.box_name != name {
            continue;
        }
        if !job.is_active() && secs_between(&job.ended, now) >= SHOW_FINISHED.as_secs() as i64 {
            continue;
        }
        let waited_until = match job.granted.as_str() {
            "" if job.is_active() => now,
            "" => parse_stamp(&job.ended).unwrap_or(now),
            g => parse_stamp(g).unwrap_or(now),
        };
        let idle_secs = job.idle_secs(now);
        jobs.push(ViewJob {
            id: job.id.clone(),
            class: job.class.clone(),
            command: job.command.clone(),
            cwd: job.cwd.clone(),
            state: job.state.clone(),
            cores: job.cores,
            min: job.min,
            granted_cores: job.granted_cores,
            position: (job.state == "waiting").then(|| place(i)).flatten(),
            reason: match (job.used, job.leftovers) {
                _ if job.is_active() => match (idle_secs, job.reason.as_str()) {
                    (Some(secs), "") => idle_said(secs),
                    (Some(secs), why) => format!("{why}; {}", idle_said(secs)),
                    (None, why) => why.to_string(),
                },
                (Some(u), 0) => u.said(),
                (Some(u), n) => format!("{}; {}", u.said(), leftovers_said(n)),
                (None, 0) => job.reason.clone(),
                (None, n) => leftovers_said(n),
            },
            waited_secs: secs_between(&job.queued, waited_until),
            ran_secs: (!job.ended.is_empty() && !job.granted.is_empty())
                .then(|| parse_stamp(&job.ended).map(|e| secs_between(&job.granted, e)))
                .flatten(),
            used: job.used,
            idle_secs,
            start_secs: (job.state == "waiting")
                .then(|| rough_start(queue, &order, i, pool, now))
                .flatten(),
            on: job.on.clone(),
            on_said: job.on_said.clone(),
            sent: job.sent.clone(),
        });
    }
    View {
        schema: 1,
        at: stamp(now),
        cores: pool.cores,
        granted: pool.granted,
        free: pool.free,
        lent: pool.lent,
        running: queue.jobs.iter().filter(|j| j.state == "granted").count(),
        jobs,
        ahead,
        holders,
        unread: String::new(),
    }
}

/// A job's command in two words: [`Job::short`], or for a job queued before the short form was
/// kept, the first two words of its command, which is the same for any argv without a space inside
/// a word.
pub(crate) fn short_of(job: &Job) -> String {
    match job.short.as_str() {
        "" => {
            let words: Vec<String> = job.command.split_whitespace().map(str::to_string).collect();
            short_command(&words)
        }
        s => s.to_string(),
    }
}

/// Roughly how many seconds until waiting job `i` starts, for its view (SKEIN-1608), or `None`.
///
/// Only for a job waiting on cores: for its own, or behind a job ahead that waits for them. It
/// needs the fewest cores it and every job ahead of it in `order` will start with, less what is
/// free now; the running jobs are taken in the order they are expected to end, each by how long
/// its command usually runs ([`Job::expect_secs`]) less how long it has run, and the guess is when
/// the cores they hold first cover that. A running job whose command has never run before has no
/// expected end and frees nothing here, so the guess may be `None` though the job will start.
/// Rough on purpose: a job may run longer than it usually does, and a new job of a repo holding
/// fewer cores may go first.
fn rough_start(
    queue: &Queue,
    order: &[usize],
    i: usize,
    pool: Pool,
    now: DateTime<Utc>,
) -> Option<i64> {
    let job = &queue.jobs[i];
    let on_cores = job.reason.starts_with("waiting for ")
        || job.reason == "an earlier job goes first"
        || job.reason == "another repo's job goes first";
    if !on_cores {
        return None;
    }
    let at = order.iter().position(|&o| o == i)?;
    let need: u32 = order[..=at]
        .iter()
        .map(|&o| &queue.jobs[o])
        .filter(|j| !j.box_lock && !j.box_restarts)
        .map(|j| j.min.max(1))
        .sum();
    let mut free = pool.free;
    if free >= need {
        return None;
    }
    let mut ends: Vec<(i64, u32)> = queue
        .jobs
        .iter()
        .filter(|j| j.state == "granted")
        .filter_map(|j| {
            let left = j.expect_secs? - secs_between(&j.granted, now);
            Some((left.max(0), j.holds()))
        })
        .collect();
    ends.sort();
    for (left, cores) in ends {
        free += cores;
        if free >= need {
            return Some(left);
        }
    }
    None
}

/// The queue at `path`: empty when there is no file yet, and an error naming the file when it is
/// there and cannot be read or parsed, which is not an empty queue.
pub fn read_queue(path: &Path) -> Result<Queue, String> {
    Ok(
        crate::util::read_json_or_why(path)?.unwrap_or_else(|| Queue {
            schema: 1,
            jobs: Vec::new(),
        }),
    )
}

/// What a box is told while skein cannot read the queue: in its view ([`View::unread`]), which its
/// waiting `skein-job` says. Not the file or the error, which are the owner's to mend.
pub const UNREAD_IN_A_BOX: &str = "skein cannot read the fleet's heavy-work queue, so it starts \
     no job from it. The owner's Fleet page says why and what to do";

/// What the owner is told while skein cannot read the queue, on the Fleet page.
fn queue_unread(why: &str) -> crate::state::locks::Unread {
    crate::state::locks::Unread {
        says: format!(
            "skein cannot read the queue of heavy jobs ({why}). Until it can, it starts no job \
             from the queue, and none can be stopped or moved from here. Running jobs carry on, \
             and this list is as skein last read it"
        ),
        fix: "make that file readable by the user skein runs as, or if its contents are damaged, \
              delete it: skein then lists the jobs again from what their boxes asked, shows the \
              running ones as waiting until there are cores for them, and sends again any that \
              was sent to another machine. It reads the file again by itself, with no restart"
            .into(),
    }
}

pub fn read_view(state: &Path) -> Option<View> {
    let raw = std::fs::read_to_string(view_path(state)).ok()?;
    serde_json::from_str(&raw).ok()
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("{} has no directory", path.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    crate::util::write_atomic(path, dir, &bytes)
}

/// One tick: read the requests, bring the queue up to date, grant what can run, write the queue
/// and every view that changed, and tidy the drop-boxes of what finished long enough ago.
///
/// `rates` is the last reading of each running job's cgroup, which the tick has no state of its
/// own to keep: the caller holds it from one tick to the next ([`watch_jobs`]), and what it gives
/// is what [`schedule`] admits on. `machine` is how busy the whole machine is ([`machine::Busy`]):
/// its `now`, the cores busy since the caller's last tick, is what [`schedule`] admits on, `None`
/// to gate nothing on it, and its averages go to the cockpit's jobs list with the jobs' own.
///
/// **A queue that is there and cannot be read is left as it is**, and is this tick's error: taken
/// as empty and written back, every running job would lose its grant and every job its place.
/// Nothing starts, stops or moves meanwhile, running jobs carry on, and the views say why
/// ([`say_unread`]).
pub fn tick(
    places: &Places,
    limits: Limits,
    repo_of: &dyn Fn(&str) -> String,
    now: DateTime<Utc>,
    rates: &mut cgroup::Rates,
    machine: &machine::Busy,
) -> Result<Queue, String> {
    let cgroups = places.cgroups.clone();
    let alive = move |name: &str, pid: u32, started: Option<u64>| {
        wrapper_alive(&cgroups, name, pid, started)
    };
    let queue = read_queue(&places.queue);
    let (looked, requests) = look(places, queue.as_ref().ok(), &alive);
    let seen = |name: &str, pid: u32, started: Option<u64>| {
        let of_queue = looked.get(&(name.to_string(), pid, started));
        of_queue
            .copied()
            .unwrap_or_else(|| alive(name, pid, started))
    };
    let mut queue = match queue {
        Ok(queue) => queue,
        Err(why) => {
            say_unread(places, limits, &requests.boxes, &why, now)?;
            return Err(crate::state::locks::unreadable_refusal(&places.queue, &why));
        }
    };
    let granted = |q: &Queue| -> BTreeSet<(String, String)> {
        q.jobs
            .iter()
            .filter(|j| j.state == "granted")
            .map(|j| (j.box_name.clone(), j.id.clone()))
            .collect()
    };
    let was_running = granted(&queue);
    merge(&mut queue, &requests, &seen, repo_of, now);
    for job in queue.jobs.iter_mut().filter(|j| j.is_active()) {
        job.started = job.started.or_else(|| started_at(job.pid));
    }
    // A box's asks to move one of its own waiting jobs ahead of its others (SKEIN-1388).
    take_bumps(&places.requests, &mut queue, now);
    // The owner's moves to the front of the fleet, read from the host and never from a box's
    // file (SKEIN-1890).
    take_owner_fronts(&fronts_dir(places), &mut queue, now);
    // The owner's stops, read from the host and never from a box's file (SKEIN-1422).
    let stops = read_stops(&stops_dir(places));
    apply_owner_stops(&mut queue, &stops, now);
    // Where each job sent to another machine went, or why it runs here (SKEIN-1743).
    remote::apply_results(&mut queue, &remote::results_dir(places));
    remote::note_quiet(&mut queue, places);
    // What each command used before (SKEIN-1421), read only on a tick that needs it: one with a
    // job that ended or one waiting.
    let mut history: Option<history::History> = None;
    let mut recorded = false;
    // A job that ended: what its cgroup counted, then the cgroup gone (SKEIN-1419). A wrapper no
    // longer in its box was killed under its command, which runs on in the job's cgroup holding
    // cores the queue just gave back: the job has ended, so that goes first.
    for job in queue.jobs.iter_mut().filter(|j| !j.is_active()) {
        if !was_running.contains(&(job.box_name.clone(), job.id.clone())) {
            continue;
        }
        let peak = rates.peak(&job.box_name, &job.id);
        rates.forget(&job.box_name, &job.id);
        let wrapper_gone = !alive(&job.box_name, job.pid, job.started);
        // A running job the owner stopped: its processes are killed before it is measured, and
        // its wrapper is left to tell its caller who stopped it (SKEIN-1422).
        if job.state == "stopped" && !wrapper_gone {
            if let Err(why) = stop_running(places, job) {
                job.reason = format!("{STOPPED_BY_OWNER}, but {why}");
            }
        }
        if wrapper_gone {
            job.leftovers = cgroup::members(&places.cgroups, &job.box_name, &job.id);
        }
        let Some(used) = cgroup::finish(&places.cgroups, &job.box_name, &job.id, wrapper_gone)
        else {
            continue;
        };
        let used = Usage::from_cgroup(&used, secs_between(&job.granted, now), peak);
        job.used = Some(used);
        // Only a run that finished: one cancelled or killed part way used less than the command
        // does, and would teach the next run to ask for too little.
        if job.state == "done" {
            history
                .get_or_insert_with(|| history::History::read(&places.history()))
                .record(
                    &job.repo,
                    &job.short,
                    history::Run {
                        ended: stamp(now),
                        asked: job.cores,
                        avg_cores: used.avg_cores,
                        peak_cores: used.peak_cores,
                        peak_mem_mib: used.peak_mem_mib,
                        secs: used.secs,
                        capped: job.capped,
                    },
                );
            recorded = true;
        }
    }
    // A job the owner stopped on an earlier tick, whose wrapper is still there: one that had read
    // its grant and not started its command yet had nothing to kill then, and starts it all the
    // same. By the wrapper and not the job's cgroup, which the stop moved the wrapper out of. It
    // finds nothing under a wrapper that is only saying who stopped it.
    for job in queue.jobs.iter_mut().filter(|j| j.state == "stopped") {
        if was_running.contains(&(job.box_name.clone(), job.id.clone()))
            || !alive(&job.box_name, job.pid, job.started)
        {
            continue;
        }
        if let Err(why) = kill_job(places, job) {
            job.reason = format!("{STOPPED_BY_OWNER}, but {why}");
        }
    }
    // A job that ended on an earlier tick, whose wrapper has since left the box: what its command
    // left running in its cgroup (a test server, a compiler daemon) is stopped, then measured and
    // its cgroup removed (SKEIN-1438). A job the owner stopped too: its stop killed its cgroup, and
    // this takes whatever that missed (SKEIN-1422). Never while the wrapper is still there: it may still be
    // exiting, and killing it would lose the status it hands back to its caller.
    for job in queue.jobs.iter_mut() {
        if !matches!(job.state.as_str(), "done" | "cancelled" | "stopped")
            || was_running.contains(&(job.box_name.clone(), job.id.clone()))
            || !cgroup::job_cgroup(&places.cgroups, &job.box_name, &job.id).is_dir()
            || alive(&job.box_name, job.pid, job.started)
        {
            continue;
        }
        if let Some((n, read)) = cgroup::stop_leftovers(&places.cgroups, &job.box_name, &job.id) {
            job.leftovers = job.leftovers.max(n);
            // What it used now counts what it left running too, over the seconds the job ran.
            if let (Some(read), Some(was)) = (read, job.used) {
                job.used = Some(Usage::from_cgroup(&read, was.secs, was.peak_cores));
            }
        }
    }
    // A waiting job's ask, when it named none, and the memory it is expected to need: from what its
    // command used before, here and nowhere else. A job that named no cores asks for the per-job
    // cap and starts with as few as its command used before ([`ask_unnamed`]).
    let cap = limits.max_cores_per_job.min(limits.cores).max(1);
    for job in queue.jobs.iter_mut().filter(|j| j.state == "waiting") {
        let history = history.get_or_insert_with(|| history::History::read(&places.history()));
        if job.cores == 0 {
            ask_unnamed(job, default_cores(history, job, cap), cap);
        }
        job.memory_need_mib = memory_estimate_mib(history, job);
        job.expect_secs = history.secs(&job.repo, &job.short);
    }
    let before = granted(&queue);
    rates.retain(&|b, id| before.contains(&(b.to_string(), id.to_string())));
    // What each running job is using now, from its own cgroup, between this tick's reading and the
    // last: a job just granted, or with no cgroup of its own, has none and counts at its grant.
    let mut live: BTreeMap<(String, String), f64> = BTreeMap::new();
    for (b, id) in &before {
        if let Some(rate) = rates.observe(&places.cgroups, b, id, now) {
            live.insert((b.clone(), id.clone()), rate);
        }
    }
    // Whether each running job is idle, from the rate just read and no second measurement
    // (SKEIN-1469): a reading under IDLE_BELOW starts its idle spell or carries it on, any other
    // reading ends it, and a job with no reading this tick keeps the spell it had.
    for job in queue.jobs.iter_mut().filter(|j| j.state == "granted") {
        match live.get(&(job.box_name.clone(), job.id.clone())) {
            Some(&rate) if rate < IDLE_BELOW => {
                if job.idle_since.is_empty() {
                    job.idle_since = stamp(now);
                }
            }
            Some(_) => job.idle_since.clear(),
            None => {}
        }
    }
    let states = places.states.clone();
    for job in queue.jobs.iter_mut().filter(|j| j.is_active()) {
        job.box_restarts = matches!(job.state.as_str(), "waiting" | "sending")
            && crate::state::notice::restarting(&states.join(&job.box_name));
    }
    let pool = schedule(
        &mut queue,
        limits,
        &|name| memory_asked(&states, name),
        &|job| live.get(&(job.box_name.clone(), job.id.clone())).copied(),
        &|job| job.idle_secs(now).is_some(),
        machine.now,
        now,
    );
    granted_now(&mut queue, &before, now);
    // A job granted now moves into a cgroup of its own, weighted for the cores it was granted
    // (SKEIN-1469), before its view says `granted`, which is what the wrapper waits for before it
    // starts the command (SKEIN-1419).
    for job in queue.jobs.iter_mut().filter(|j| j.state == "granted") {
        if before.contains(&(job.box_name.clone(), job.id.clone())) {
            continue;
        }
        let cores = Some(job.holds() as f64);
        if let Err(why) = cgroup::place(&places.cgroups, &job.box_name, &job.id, job.pid, cores) {
            job.reason = format!("runs in its box's cgroup, unweighted and unmeasured: {why}");
        }
    }
    let boxes_with_jobs: BTreeSet<&String> = queue.jobs.iter().map(|j| &j.box_name).collect();
    for name in boxes_with_jobs {
        let running = |id: &str| {
            queue
                .jobs
                .iter()
                .any(|j| &j.box_name == name && j.id == id && j.state == "granted")
        };
        cgroup::sweep(&places.cgroups, name, &running);
    }
    // Every running job capped at the cores it holds while any other job is running or waiting,
    // and uncapped while it is alone (SKEIN-1586): written each tick, so the cap follows a grant,
    // a job's cores lent and taken back, and the queue emptying, before any view says `granted`.
    // A job running on another machine (`sent`) takes nothing here, so it is nobody's other.
    // Nor is a job whose wrapper waits for its own box's lock (SKEIN-1608): it cannot start until a
    // job of its box ends, so capping that job only makes it wait longer (SKEIN-1522).
    let others = queue
        .jobs
        .iter()
        .filter(|j| j.is_active() && j.state != "sent" && !j.box_lock)
        .count()
        > 1;
    for job in queue.jobs.iter_mut().filter(|j| j.state == "granted") {
        let cores = others.then(|| job.holds());
        if cgroup::cap(&places.cgroups, &job.box_name, &job.id, cores) == Some(true) {
            job.capped = true;
        }
    }
    let mut granted_by_box: BTreeMap<String, u32> = BTreeMap::new();
    for j in queue.jobs.iter().filter(|j| j.state == "granted") {
        *granted_by_box.entry(j.box_name.clone()).or_default() += j.holds();
    }
    cgroup::weigh_boxes(&places.cgroups, &granted_by_box);
    // What each running job is using now, for the cockpit's jobs list (SKEIN-1422).
    for job in queue.jobs.iter_mut() {
        let key = (job.box_name.clone(), job.id.clone());
        let running = job.state == "granted";
        job.using = live.get(&key).copied().filter(|_| running);
        if !running {
            job.idle_since.clear();
        }
        job.mem_mib = running
            .then(|| {
                cgroup::memory_now(&cgroup::job_cgroup(&places.cgroups, &job.box_name, &job.id))
            })
            .flatten();
    }
    prune(&mut queue, now);
    write_json(&places.queue, &queue)?;
    // After the queue: a queue that failed to write is read again next tick with these jobs still
    // running, and they would be recorded twice.
    let mut failed = Vec::new();
    if let (true, Some(h)) = (recorded, &history) {
        if let Err(e) = write_json(&places.history(), h) {
            failed.push(format!("the job history: {e}"));
        }
    }
    if let Err(e) = write_json(
        &fleet_view_path(places),
        &fleet_view(&queue, pool, now, rates, machine),
    ) {
        failed.push(format!("the cockpit's jobs list: {e}"));
    }
    tidy_stops(&stops_dir(places), &stops, &queue);

    let mut boxes: BTreeSet<String> = queue.jobs.iter().map(|j| j.box_name.clone()).collect();
    boxes.extend(requests.boxes.keys().cloned());
    for name in boxes {
        let state = places.states.join(&name);
        if !state.is_dir() {
            continue;
        }
        let mut view = view_for(&queue, &name, pool, now);
        if let Some(mine) = requests.boxes.get(&name) {
            view.jobs
                .extend(past_the_limit(&queue, &name, mine, &alive));
        }
        let prev = read_view(&state);
        // A box with nothing to show and no view yet gets none: most boxes never queue anything.
        if prev.is_none() && view.jobs.is_empty() {
            continue;
        }
        if let Err(e) = write_view(&state, prev.as_ref(), &view, now) {
            failed.push(format!("{name}: {e}"));
        }
    }

    // Each request file of a job that ended a while ago, and each that names no active job and
    // has sat untouched as long: the box's own file, removed by skein because the box need never
    // look at it again.
    //
    // One skein could not read as a request goes by the same two rules (SKEIN-2097): it names no
    // job it could start, and a job that is active keeps its file until it ends.
    for (name, mine) in &requests.boxes {
        let unread = requests.unread.iter().filter(|(b, _)| b == name);
        for id in mine.keys().chain(unread.map(|(_, id)| id)) {
            let job = queue
                .jobs
                .iter()
                .find(|j| &j.box_name == name && &j.id == id);
            let stale = match job {
                Some(j) if j.is_active() => false,
                Some(j) => secs_between(&j.ended, now) >= SHOW_FINISHED.as_secs() as i64,
                None => {
                    let path = places.requests.join(name).join(format!("{id}.json"));
                    std::fs::symlink_metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|m| m.elapsed().ok())
                        .is_some_and(|age| age >= SHOW_FINISHED)
                }
            };
            if stale {
                let _ = std::fs::remove_file(places.requests.join(name).join(format!("{id}.json")));
            }
        }
    }
    match failed.is_empty() {
        true => Ok(queue),
        false => Err(failed.join("; ")),
    }
}

/// Write a box's `view` where its wrappers read it, unless `prev`, the one there, says the same and
/// is fresh ([`VIEW_FRESH`]).
fn write_view(
    state: &Path,
    prev: Option<&View>,
    view: &View,
    now: DateTime<Utc>,
) -> Result<(), String> {
    let unchanged = prev.is_some_and(|p| {
        View {
            at: view.at.clone(),
            ..p.clone()
        } == *view
            && secs_between(&p.at, now) < VIEW_FRESH.as_secs() as i64
    });
    match unchanged {
        true => Ok(()),
        false => write_json(&view_path(state), view),
    }
}

/// A tick's views while the queue cannot be read, `why`: the cockpit's jobs list and each box's
/// view as they were, saying so. A box with a request and no view yet gets one, so the wrapper that
/// filed it hears why it waits.
fn say_unread(
    places: &Places,
    limits: Limits,
    requests: &BTreeMap<String, BTreeMap<String, Request>>,
    why: &str,
    now: DateTime<Utc>,
) -> Result<(), String> {
    let mut failed = Vec::new();
    let list = FleetView {
        at: stamp(now),
        cores: limits.cores,
        unread: Some(queue_unread(why)),
        ..fleet_view_at(&fleet_view_path(places))
    };
    if let Err(e) = write_json(&fleet_view_path(places), &list) {
        failed.push(format!("the cockpit's jobs list: {e}"));
    }
    for entry in std::fs::read_dir(&places.states)
        .into_iter()
        .flatten()
        .flatten()
    {
        let state = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let prev = read_view(&state);
        let asked = requests.get(&name).is_some_and(|mine| !mine.is_empty());
        if !state.is_dir() || (prev.is_none() && !asked) {
            continue;
        }
        let view = View {
            schema: 1,
            at: stamp(now),
            cores: limits.cores,
            unread: UNREAD_IN_A_BOX.into(),
            ..prev.clone().unwrap_or_default()
        };
        if let Err(e) = write_view(&state, prev.as_ref(), &view, now) {
            failed.push(format!("{name}: {e}"));
        }
    }
    match failed.is_empty() {
        true => Ok(()),
        false => Err(format!(
            "the queue cannot be read ({why}), and it could not be said: {}",
            failed.join("; ")
        )),
    }
}

/// The repo a box's jobs count against: its repo's id, or the box's own name for a box in none.
pub fn repo_of_box(name: &str) -> String {
    crate::repos::repo_for_box(name)
        .map(|r| r.id)
        .unwrap_or_else(|| name.to_string())
}

/// Whether the jobs list moved between the queue the last tick left (`was`, `None` before the first)
/// and this one's: what `/api/fleet/jobs` is named on the cockpit's event stream for (SKEIN-1523).
///
/// **Not the readings.** A running job's [`Job::using`] and [`Job::mem_mib`] are read on every tick,
/// and a waiting job's [`Job::reason`] says the machine's free cores or memory as that tick read
/// them, so with any job running or waiting the whole queue differed every two seconds and the page
/// asked the jobs list again each time. What the page acts on from the event is which jobs there
/// are, in what state and order, with what grant: the rail's count and a repo move's wait. The
/// Fleet page, which shows the readings, asks the list for itself while it is on screen.
pub fn list_moved(was: Option<&Queue>, now: &Queue) -> bool {
    let listed = |q: &Queue| -> Vec<Job> {
        q.jobs
            .iter()
            .map(|j| Job {
                using: None,
                mem_mib: None,
                reason: String::new(),
                ..j.clone()
            })
            .collect()
    };
    was.is_none_or(|w| w.schema != now.schema || listed(w) != listed(now))
}

/// A box's heavy jobs running now, as its row on the board says them (SKEIN-1523).
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct Running {
    /// The command of the one granted first, in two words ([`Job::short`]).
    pub short: String,
    /// When that one was granted, by the host's clock: a fixed time, so the row does not change on
    /// every tick, which the page ages.
    pub since: String,
    /// How many of the box's jobs are running, that one included.
    pub count: u32,
}

/// Each box's running jobs, by box name ([`Running`]). A job sent to another machine runs there,
/// not in the box, and is left out.
pub fn running_by_box(queue: &Queue) -> BTreeMap<String, Running> {
    let mut out: BTreeMap<String, Running> = BTreeMap::new();
    for j in queue.jobs.iter().filter(|j| j.state == "granted") {
        let first = Running {
            short: j.short.clone(),
            since: j.granted.clone(),
            count: 0,
        };
        let r = out
            .entry(j.box_name.clone())
            .or_insert_with(|| first.clone());
        if parse_stamp(&j.granted) < parse_stamp(&r.since) {
            *r = Running {
                count: r.count,
                ..first
            };
        }
        r.count += 1;
    }
    out
}

/// The loop skein-server runs, handing each job asked onto another machine to `send`
/// (`remotejob::dispatcher`, SKEIN-1743). Never returns. An error is printed once each time it changes, so a
/// fleet with a broken drop-box does not print a line every two seconds.
///
/// `moved` is called when a tick leaves the jobs list different from the last ([`list_moved`]): the server names
/// `/api/fleet/jobs` on the cockpit's event stream with it (SKEIN-1523).
///
/// `began` is called as each tick starts and `ended` as it ends, with why it failed when it did: the
/// server records each tick with them on the reconciler registry, where the loop is listed beside why
/// it runs by itself (SKEIN-1523).
pub async fn watch_jobs(
    send: impl Fn(Vec<remote::ToSend>) + Send + Sync + 'static,
    moved: impl Fn() + Send + Sync + 'static,
    began: impl Fn() + Send + Sync + 'static,
    ended: impl Fn(Result<(), String>) + Send + Sync + 'static,
) {
    let mut tick_every = tokio::time::interval(LOOK_EVERY);
    tick_every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last = String::new();
    // The queue as the last tick left it, so the page is told `/api/fleet/jobs` moved only when its
    // list did, never for a reading (SKEIN-1523).
    let mut last_queue: Option<Queue> = None;
    // Each running job's cgroup readings, and the whole machine's `/proc/stat` readings, carried
    // from one tick to the next: the tick keeps no state of its own, a rate needs two readings,
    // and the cockpit's averages need the last 15 minutes of them.
    let mut rates = cgroup::Rates::default();
    let mut machine = machine::MachineBusy::default();
    // Said at once rather than kept to the change-only line below: the stall and its end are two
    // different lines, and each is said once by `pulse::timed` itself.
    let mut say = |line: String| eprintln!("{line}");
    let mut pauses = Vec::new();
    loop {
        tick_every.tick().await;
        began();
        // Bounded, and marked on `pulse::PULSE`, so a look the sandbox does not answer, and a gap
        // in which the sandbox did not run, are both seen (SKEIN-1613).
        let look = tokio::task::spawn_blocking(move || {
            let limits = limits();
            let now = Utc::now();
            let busy = machine.read(Path::new("/proc/stat"), limits.cores, now);
            machine::PUBLISHED.publish(&busy, now);
            let r = tick(
                &Places::live(),
                limits,
                &repo_of_box,
                now,
                &mut rates,
                &busy,
            );
            (rates, machine, r.map(|q| (remote::to_send(&q), q)))
        });
        let ran = pulse::timed(&pulse::PULSE, look, &mut say).await;
        let kept = pulse::PULSE.keep_at(
            &crate::state::home::pauses(&crate::config::skein_home()),
            &mut pauses,
        );
        let said = match ran {
            Ok((read_rates, read, r)) => {
                rates = read_rates;
                machine = read;
                match r {
                    Ok((sending, queue)) => {
                        send(sending);
                        if list_moved(last_queue.as_ref(), &queue) {
                            moved();
                            last_queue = Some(queue);
                        }
                        match kept {
                            Ok(()) => String::new(),
                            Err(e) => format!("skein: the sandbox's pauses were not kept: {e}"),
                        }
                    }
                    Err(e) => format!("skein: the heavy-work queue: {e}"),
                }
            }
            // A tick that panicked took the readings with it: the next starts over, and its
            // running jobs count at their grants until two readings give them a rate again.
            Err(e) => {
                rates = cgroup::Rates::default();
                machine = machine::MachineBusy::default();
                format!("skein: the heavy-work queue did not run: {e}")
            }
        };
        ended(match said.is_empty() {
            true => Ok(()),
            false => Err(said.trim_start_matches("skein: ").to_string()),
        });
        if said != last && !said.is_empty() {
            eprintln!("{said}");
        }
        last = said;
    }
}

// ───────────────────────────── the owner's stop ─────────────────────────────
//
// **The owner can stop any job, waiting or running, from the cockpit's jobs list** (SKEIN-1422).
// A box stops only its own, as it always could: its wrapper writes `cancelled` into its own
// drop-box, and a file in one box's drop-box names only that box's jobs, because the directory is
// the identity ([`read_requests`]). So no box can stop another's.
//
// **The owner's stop is host state.** The cockpit's press writes one file under [`stops_dir`],
// beside the queue under `~/.skein`, where no box can write, and the next tick reads it
// ([`read_stops`]). A box that writes `stopped` into its own request has written a state
// [`merge`] reads as `waiting`. Only the tick writes the queue, as before: the press asks, the tick
// stops, so a stop and a grant can never race on the file.
//
// **What a stop does.** A waiting job leaves the queue: its view reads `stopped` and its wrapper,
// which is polling that view, says who stopped it and exits. A running job's processes are killed:
// with its own cgroup, the wrapper is moved back into its box's leaf and the job's `cgroup.kill`
// takes everything else ([`cgroup::stop`]); without one, every process under the wrapper, and
// every one that carries the job's marks in its environment, is killed ([`kill_under`]). Either way the wrapper is left alive, so it can tell its caller it was
// stopped by the owner rather than fail with a bare signal.

/// What a job the owner stopped says, in its queue entry and through its wrapper
/// (`src/plugin/bin/skein-job`, which spells it the same).
pub const STOPPED_BY_OWNER: &str = "stopped by you (the owner) from the cockpit";

/// Where the owner's stops wait for the next tick: beside the queue, on the host. One file per job,
/// `<box>/<id>`.
pub fn stops_dir(places: &Places) -> PathBuf {
    places.queue.with_file_name("stops")
}

/// Where the tick writes the cockpit's list of every job: beside the queue, on the host.
pub fn fleet_view_path(places: &Places) -> PathBuf {
    places.queue.with_file_name("fleet.json")
}

/// Ask for box `box_name`'s job `id` to be stopped on the next tick. Refused, in words for the
/// cockpit, when no such job is waiting or running.
pub fn ask_owner_stop(places: &Places, box_name: &str, id: &str) -> Result<(), String> {
    let gone = || format!("{box_name} has no job {id} waiting or running");
    if !crate::util::valid_name(box_name) || !id_is_nameable(id) {
        return Err(gone());
    }
    let queue = read_queue(&places.queue).map_err(|why| queue_unread(&why).says)?;
    if !queue
        .jobs
        .iter()
        .any(|j| j.box_name == box_name && j.id == id && j.is_active())
    {
        return Err(gone());
    }
    let dir = stops_dir(places).join(box_name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    crate::util::write_atomic(&dir.join(id), &dir, b"")
}

/// Every stop the owner asked for, as (box, id).
pub fn read_stops(dir: &Path) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    for b in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Some(name) = b.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !crate::util::valid_name(&name) {
            continue;
        }
        for f in std::fs::read_dir(b.path()).into_iter().flatten().flatten() {
            if let Some(id) = f.file_name().to_str().filter(|i| id_is_nameable(i)) {
                out.insert((name.clone(), id.to_string()));
            }
        }
    }
    out
}

/// End every waiting or running job in `stops` as `stopped`.
pub fn apply_owner_stops(
    queue: &mut Queue,
    stops: &BTreeSet<(String, String)>,
    now: DateTime<Utc>,
) {
    for job in queue.jobs.iter_mut().filter(|j| j.is_active()) {
        if stops.contains(&(job.box_name.clone(), job.id.clone())) {
            job.state = "stopped".into();
            job.ended = stamp(now);
            job.reason = STOPPED_BY_OWNER.into();
        }
    }
}

/// Remove each stop whose job is no longer waiting or running: it has been done, or there was
/// nothing left to do.
fn tidy_stops(dir: &Path, stops: &BTreeSet<(String, String)>, queue: &Queue) {
    for (b, id) in stops {
        let active = queue
            .jobs
            .iter()
            .any(|j| &j.box_name == b && &j.id == id && j.is_active());
        if !active {
            let _ = std::fs::remove_file(dir.join(b).join(id));
            let _ = std::fs::remove_dir(dir.join(b));
        }
    }
}

// ───────────────────────────── the owner's move to the front ─────────────────────────────
//
// **Written the way the owner's stop is** (SKEIN-1890). The cockpit's press writes one file under
// [`fronts_dir`], beside the queue on the host, where no box can write; the next tick takes it up
// ([`take_owner_fronts`]), stamps [`Job::fronted`] and removes the file. A box's own ask to move a
// job (`<id>.bump`, [`take_bumps`]) is read from its drop-box and orders only its own jobs; nothing
// in a drop-box sets `fronted`.

/// Where the owner's moves to the front wait for the next tick: beside the queue, on the host. One
/// file per job, `<box>/<id>`.
pub fn fronts_dir(places: &Places) -> PathBuf {
    places.queue.with_file_name("fronts")
}

/// Ask for box `box_name`'s waiting job `id` to go before every other waiting job in the fleet on
/// the next tick. Refused, in words for the cockpit, when no such job is waiting.
pub fn ask_owner_front(places: &Places, box_name: &str, id: &str) -> Result<(), String> {
    let gone = || format!("{box_name} has no job {id} waiting");
    if !crate::util::valid_name(box_name) || !id_is_nameable(id) {
        return Err(gone());
    }
    let queue = read_queue(&places.queue).map_err(|why| queue_unread(&why).says)?;
    if !queue
        .jobs
        .iter()
        .any(|j| j.box_name == box_name && j.id == id && j.state == "waiting")
    {
        return Err(gone());
    }
    let dir = fronts_dir(places).join(box_name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    crate::util::write_atomic(&dir.join(id), &dir, b"")
}

/// Take up every move to the front the owner asked for: each waiting job named is stamped
/// [`Job::fronted`] with `now`, and every file is removed once seen, so a job that is no longer
/// waiting is not moved and the same job can be moved again later.
pub fn take_owner_fronts(dir: &Path, queue: &mut Queue, now: DateTime<Utc>) {
    for b in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Some(name) = b.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !crate::util::valid_name(&name) {
            continue;
        }
        for f in std::fs::read_dir(b.path()).into_iter().flatten().flatten() {
            if let Some(id) = f.file_name().to_str().filter(|i| id_is_nameable(i)) {
                if let Some(job) = queue
                    .jobs
                    .iter_mut()
                    .find(|j| j.box_name == name && j.id == id && j.state == "waiting")
                {
                    job.fronted = stamp(now);
                }
            }
            let _ = std::fs::remove_file(f.path());
        }
        let _ = std::fs::remove_dir(b.path());
    }
}

/// The cockpit's move to the front: ask, then wait up to a few ticks for the queue to take it up.
/// `Ok(true)` once the job is moved, or no longer waiting; `Ok(false)` when the queue has not
/// looked yet.
pub fn front_from_cockpit(box_name: &str, id: &str) -> Result<bool, String> {
    let places = Places::live();
    ask_owner_front(&places, box_name, id)?;
    let deadline = std::time::Instant::now() + LOOK_EVERY * 4;
    while std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        let done = read_queue(&places.queue).is_ok_and(|q| {
            q.jobs
                .iter()
                .find(|j| j.box_name == box_name && j.id == id)
                .is_none_or(|j| !j.fronted.is_empty() || j.state != "waiting")
        });
        if done {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Kill a running job's processes, leaving its wrapper: through its own cgroup when it has one,
/// else every process under the wrapper.
fn stop_running(places: &Places, job: &Job) -> Result<(), String> {
    if cgroup::job_cgroup(&places.cgroups, &job.box_name, &job.id).is_dir() {
        return cgroup::stop(&places.cgroups, &job.box_name, &job.id, job.pid);
    }
    kill_job(places, job)
}

/// [`kill_under`] for `job`.
fn kill_job(places: &Places, job: &Job) -> Result<(), String> {
    kill_under(
        Path::new("/proc"),
        &places.cgroups,
        &job.box_name,
        &job.id,
        job.pid,
        job.started,
    )
}

/// Kill every process under box `box_name`'s wrapper `wrapper`, by the parent links in `proc`, and
/// not the wrapper itself.
///
/// **The pid is the box's word**, written in its request, and with no cgroup to read it in, the
/// queue only knows that some process has it. So it is first confirmed as this box's wrapper: in
/// the box's cgroup, or, where the box has none, a process whose command is `skein-job` and whose
/// environment says `SKEIN_BOX=<box>`, which the launcher sets and no other box can set on a
/// process it did not start; and it is the process the job recorded, which started at `started`,
/// and not one given its pid since. Otherwise nothing is killed: a box must not be able to point the
/// owner's stop at skein, or at another box's processes.
///
/// **A process that left the tree is reached by the job's marks** (SKEIN-1443). A daemon that
/// double-forked, or a `setsid` child, is no longer under the wrapper, and it has left the session
/// and the process group the wrapper started its command in, so neither of those would find it
/// either. What it keeps is its environment: the wrapper runs its command with `SKEIN_JOB_ID=<id>`
/// and its own pid, `SKEIN_JOB_PID`, beside the `SKEIN_BOX=<box>` the launcher set, and a fork
/// inherits them all ([`marked`]). A process
/// that clears its environment as it leaves is still not reached; a job cgroup is what reaches
/// that one.
///
/// Each process is signalled only while it is still the one that was found, by its start.
pub fn kill_under(
    proc: &Path,
    cgroups: &Path,
    box_name: &str,
    id: &str,
    wrapper: u32,
    started: Option<u64>,
) -> Result<(), String> {
    let in_its_cgroup = cgroup::pid_in_subtree(&cgroups.join(box_name), wrapper) == Some(true);
    if wrapper <= 1
        || !(in_its_cgroup || is_the_boxs_wrapper(proc, box_name, wrapper))
        || !still_the_same(proc, wrapper, started)
    {
        return Err(
            "its wrapper could not be confirmed as this box's, so nothing was killed".into(),
        );
    }
    let job_processes = || {
        // The wrapper may end while its processes are killed, and its pid be another's.
        let mut all = match still_the_same(proc, wrapper, started) {
            true => descendants(proc, wrapper),
            false => Vec::new(),
        };
        // Where the box's cgroup says which processes are its own, only those.
        if in_its_cgroup {
            let own = cgroups.join(box_name);
            all.retain(|&(pid, _)| cgroup::pid_in_subtree(&own, pid) == Some(true));
        }
        for found in marked(proc, cgroups, box_name, id, wrapper) {
            if found.0 != wrapper && !all.contains(&found) {
                all.push(found);
            }
        }
        all
    };
    // Again until none is left, for a process forked while the last round was killing.
    for _ in 0..5 {
        let under = job_processes();
        if under.is_empty() {
            return Ok(());
        }
        for (pid, started) in under {
            if still_the_same(proc, pid, started) {
                kill_pid(pid);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    match job_processes().is_empty() {
        true => Ok(()),
        false => Err("some of its processes were still running".into()),
    }
}

/// Whether `pid` is a `skein-job` started in box `box_name`.
fn is_the_boxs_wrapper(proc: &Path, box_name: &str, pid: u32) -> bool {
    let read = |f: &str| std::fs::read(proc.join(pid.to_string()).join(f)).unwrap_or_default();
    let words = |b: Vec<u8>| -> Vec<String> {
        b.split(|&c| c == 0)
            .map(|w| String::from_utf8_lossy(w).into_owned())
            .collect()
    };
    let env = format!("SKEIN_BOX={box_name}");
    words(read("environ")).contains(&env)
        && words(read("cmdline"))
            .iter()
            .any(|a| a == "skein-job" || a.ends_with("/skein-job"))
}

/// Every process whose environment says it is box `box_name`'s job `id`: both `SKEIN_BOX=<box>`
/// and `SKEIN_JOB_ID=<id>`, which the wrapper's command and everything it forks inherit. Each with
/// its start ([`started_at`]).
///
/// **An id is the wrapper's word** (`skein-job run --id`), so two wrappers of one box can run under
/// the same one. `SKEIN_JOB_PID` says which wrapper a process came from: one that names another
/// than `wrapper` is not this job's.
///
/// **Neither mark lets a box reach past itself.** `SKEIN_BOX` is set by the launcher, and a box can
/// put it on no process but its own, so a process carrying another box's name was put there by
/// the box it runs in. Where the box has a cgroup that can be read, a marked process must be in it
/// as well. The wrapper is never one of them: it is left alive, as under [`kill_under`].
fn marked(
    proc: &Path,
    cgroups: &Path,
    box_name: &str,
    id: &str,
    wrapper: u32,
) -> Vec<(u32, Option<u64>)> {
    if !id_is_nameable(id) {
        return Vec::new();
    }
    let want = [
        format!("SKEIN_BOX={box_name}").into_bytes(),
        format!("SKEIN_JOB_ID={id}").into_bytes(),
    ];
    let from_it = format!("SKEIN_JOB_PID={wrapper}").into_bytes();
    let mut out = Vec::new();
    for entry in std::fs::read_dir(proc).into_iter().flatten().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|&p| p > 1)
        else {
            continue;
        };
        // Before its environment, so a process that takes the pid in between is not signalled.
        let started = started_in(proc, pid);
        let Ok(environ) = std::fs::read(entry.path().join("environ")) else {
            continue;
        };
        let words: Vec<&[u8]> = environ.split(|&c| c == 0).collect();
        if !want.iter().all(|w| words.contains(&w.as_slice())) {
            continue;
        }
        if words
            .iter()
            .any(|w| w.starts_with(b"SKEIN_JOB_PID=") && *w != from_it.as_slice())
        {
            continue;
        }
        if cgroup::pid_in_subtree(&cgroups.join(box_name), pid) == Some(false) {
            continue;
        }
        out.push((pid, started));
    }
    out
}

/// Every process under `root`, by the parent pid each one's `stat` names, with its start
/// ([`started_at`]).
fn descendants(proc: &Path, root: u32) -> Vec<(u32, Option<u64>)> {
    let mut children: BTreeMap<u32, Vec<(u32, Option<u64>)>> = BTreeMap::new();
    for entry in std::fs::read_dir(proc).into_iter().flatten().flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        // `pid (comm) state ppid …`, where comm may hold spaces and parentheses: after its last `)`.
        let ppid = stat
            .rsplit_once(')')
            .and_then(|(_, rest)| rest.split_whitespace().nth(1))
            .and_then(|p| p.parse::<u32>().ok());
        if let Some(ppid) = ppid {
            children
                .entry(ppid)
                .or_default()
                .push((pid, crate::util::parse_proc_starttime(&stat)));
        }
    }
    let mut out = Vec::new();
    let mut next = vec![root];
    while let Some(p) = next.pop() {
        for &c in children.get(&p).into_iter().flatten() {
            if c.0 != root && !out.contains(&c) {
                out.push(c);
                next.push(c.0);
            }
        }
    }
    out
}

/// SIGKILL `pid`, through `sudo -n` when skein may not signal it itself.
fn kill_pid(pid: u32) {
    let Ok(p) = i32::try_from(pid) else {
        return;
    };
    // SAFETY: `kill` has no memory effects; `p` is a positive pid confirmed under the box's wrapper.
    let refused = unsafe { libc::kill(p, libc::SIGKILL) } != 0
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    if refused {
        let _ = std::process::Command::new("sudo")
            .args(["-n", "kill", "-KILL", "--", &pid.to_string()])
            .output();
    }
}

/// The cockpit's stop: ask, then wait up to a few ticks for it to be done. `Ok(true)` once the job
/// has ended, `Ok(false)` when the queue has not looked yet.
pub fn stop_from_cockpit(box_name: &str, id: &str) -> Result<bool, String> {
    let places = Places::live();
    ask_owner_stop(&places, box_name, id)?;
    let deadline = std::time::Instant::now() + LOOK_EVERY * 4;
    while std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        let ended = read_queue(&places.queue).is_ok_and(|q| {
            q.jobs
                .iter()
                .find(|j| j.box_name == box_name && j.id == id)
                .is_none_or(|j| !j.is_active())
        });
        if ended {
            return Ok(true);
        }
    }
    Ok(false)
}

// ───────────────────────────── the cockpit's jobs list ─────────────────────────────

/// Every waiting and running job in the fleet, for the owner: the cockpit's jobs list. The owner
/// chose that other repos' jobs are named (2026-10-31), and the owner sees everything, so each row
/// carries the whole command beside its two-word form.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct FleetView {
    /// RFC3339, when the tick that wrote it ran.
    #[serde(default)]
    pub at: String,
    /// The machine's cores, those granted to running jobs, and those a waiting job could start
    /// with now.
    #[serde(default)]
    pub cores: u32,
    #[serde(default)]
    pub granted: u32,
    #[serde(default)]
    pub free: u32,
    /// Of `granted`, the cores of idle jobs, lent to waiting ones ([`Pool::lent`]).
    #[serde(default)]
    pub lent: u32,
    /// The cores busy on the whole machine since the tick before, which is what [`schedule`]
    /// admitted on; `None` before two readings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy: Option<f64>,
    /// The same on average over each span of [`cgroup::AVERAGE_OVER`] the readings cover, keyed by
    /// its seconds; a span not covered yet is left out.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub busy_avg: BTreeMap<String, f64>,
    /// Running jobs first, in the order skein saw them, then waiting ones in the order they go.
    #[serde(default)]
    pub jobs: Vec<FleetJob>,
    /// Jobs that ended within the last hour the queue keeps them ([`KEEP_FINISHED`]), the most
    /// recent first: the Fleet page's "Finished" (SKEIN-1594). A list of its own rather than more
    /// rows of `jobs`, whose readers take every row there as waiting or running.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub finished: Vec<FleetJob>,
    /// That the queue cannot be read, and what to do; `None` while it can. The rest is then as the
    /// last tick that read it left it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread: Option<crate::state::locks::Unread>,
}

/// One row of the cockpit's jobs list.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct FleetJob {
    #[serde(rename = "box")]
    pub box_name: String,
    pub repo: String,
    pub id: String,
    pub class: String,
    /// Its command in two words, such as `cargo test`.
    pub short: String,
    /// Its whole command, as the box wrote it, cut to 300 characters.
    pub command: String,
    /// `waiting`, `granted`, or `sent`: running on another machine, [`FleetJob::on`].
    pub state: String,
    /// The machine a `sent` job runs on, as it paired (SKEIN-1744): the row reads "on mini-01".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub on: String,
    /// Of a `sent` job whose machine does not say how it is: for how many seconds
    /// ([`remote::note_quiet`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet_secs: Option<i64>,
    /// What that machine refuses with, when it answers; empty when it does not.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refused: String,
    /// Whose a visiting box's job is: "from m3-max · synapse/amber-fox", from skein's own record of
    /// the visiting box (`repos::visiting`), never from anything the box wrote. Empty for this
    /// machine's own jobs.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// The cores it asked for, the fewest it will start with, and those it was granted.
    pub cores: u32,
    pub min: u32,
    pub granted_cores: u32,
    /// The cores it is using now; `None` while it waits or before it was measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub using: Option<f64>,
    /// The cores it used on average while it runs ([`cgroup::Rates::averages`]): over each span of
    /// [`cgroup::AVERAGE_OVER`] its readings cover, keyed by the span's seconds, and over its whole
    /// run as `run`. A span not covered yet is left out; empty while it waits.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub using_avg: BTreeMap<String, f64>,
    /// The memory it holds now while it runs, or is expected to need while it waits, in MiB.
    #[serde(default)]
    pub mem_mib: u64,
    /// Whether `mem_mib` was measured, rather than the estimate a waiting job is held to.
    #[serde(default)]
    pub mem_measured: bool,
    /// Its place among the waiting, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
    /// Whether the owner moved it to the front of the fleet ([`Job::fronted`]) and it still waits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fronted: bool,
    /// Why a waiting job has not started; why a running one is unmeasured, when it is.
    pub reason: String,
    /// Seconds it has waited, while it waits, or run, while it runs, at `at`.
    pub secs: i64,
    /// Seconds it has been idle, while it runs idle and its cores are lent ([`Job::idle_secs`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_secs: Option<i64>,
    /// The seconds its command usually runs ([`Job::expect_secs`]), when it has run before: how a
    /// running row says roughly when it ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_secs: Option<i64>,
    /// Roughly how many seconds until a waiting job starts ([`rough_start`]), as its own box's
    /// view says it (SKEIN-1608). `None` when no guess can be made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_secs: Option<i64>,
    /// Of a finished job: seconds since it ended, at `at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_secs: Option<i64>,
    /// Of a finished job: what its own cgroup counted it using, when it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<Usage>,
    /// Of a finished job whose `state` is `done`: the status its command exited with
    /// ([`Job::exit`], SKEIN-1633), `0` passed and anything else failed. Absent for a job the owner
    /// stopped (`state: "stopped"`), cancelled or gone, and for a wrapper that did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<u8>,
}

/// The cockpit's jobs list, from the queue, the pool and the readings as one tick left them.
pub fn fleet_view(
    queue: &Queue,
    pool: Pool,
    now: DateTime<Utc>,
    rates: &cgroup::Rates,
    machine: &machine::Busy,
) -> FleetView {
    let order = waiting_order(queue);
    let row = |job: &Job, position: Option<usize>| {
        let running = job.state == "granted";
        let ended = !job.is_active();
        FleetJob {
            box_name: job.box_name.clone(),
            repo: job.repo.clone(),
            id: job.id.clone(),
            class: job.class.clone(),
            short: job.short.clone(),
            command: job.command.clone(),
            state: job.state.clone(),
            on: match job.state.as_str() {
                "sent" => job.on.clone(),
                _ => String::new(),
            },
            quiet_secs: (job.state == "sent")
                .then(|| parse_stamp(&job.sent.as_ref()?.quiet_since))
                .flatten()
                .map(|since| (now - since).num_seconds().max(0)),
            refused: match (job.state.as_str(), &job.sent) {
                ("sent", Some(sent)) => sent.refused.clone(),
                _ => String::new(),
            },
            from: match job.visiting() {
                true => crate::repos::visiting::for_box(&job.box_name)
                    .map(|v| format!("from {} · {}/{}", v.from_machine, v.from_repo, v.from_box))
                    .unwrap_or_default(),
                false => String::new(),
            },
            cores: job.cores,
            min: job.min,
            granted_cores: job.granted_cores,
            using: job.using.filter(|_| running),
            using_avg: match running {
                true => rates.averages(&job.box_name, &job.id, parse_stamp(&job.granted)),
                false => BTreeMap::new(),
            },
            mem_mib: match job.mem_mib.filter(|_| running) {
                Some(m) => m,
                // What the tick worked out from its command's history.
                None => job.memory_need_mib,
            },
            mem_measured: running && job.mem_mib.is_some(),
            position,
            fronted: job.state == "waiting" && !job.fronted.is_empty(),
            reason: job.reason.clone(),
            secs: match (running, ended) {
                (true, _) => secs_between(&job.granted, now),
                // A finished job: how long it ran, or waited when it never ran.
                (false, true) => {
                    let end = parse_stamp(&job.ended).unwrap_or(now);
                    match job.granted.as_str() {
                        "" => secs_between(&job.queued, end),
                        g => secs_between(g, end),
                    }
                }
                (false, false) => secs_between(&job.queued, now),
            },
            idle_secs: job.idle_secs(now),
            expect_secs: job.expect_secs.filter(|_| !ended),
            start_secs: position
                .and_then(|p| order.get(p - 1))
                .and_then(|&i| rough_start(queue, &order, i, pool, now)),
            ended_secs: ended.then(|| secs_between(&job.ended, now)),
            used: job.used.filter(|_| ended),
            exit: job.exit.filter(|_| job.state == "done"),
        }
    };
    // Running here, then running on another machine (SKEIN-1744), then waiting.
    let mut jobs: Vec<FleetJob> = queue
        .jobs
        .iter()
        .filter(|j| j.state == "granted")
        .chain(queue.jobs.iter().filter(|j| j.state == "sent"))
        .map(|j| row(j, None))
        .collect();
    jobs.extend(
        order
            .iter()
            .enumerate()
            .map(|(at, &i)| row(&queue.jobs[i], Some(at + 1))),
    );
    let mut finished: Vec<FleetJob> = queue
        .jobs
        .iter()
        .filter(|j| !j.is_active() && !j.ended.is_empty())
        .map(|j| row(j, None))
        .collect();
    finished.sort_by_key(|j| j.ended_secs);
    FleetView {
        at: stamp(now),
        cores: pool.cores,
        granted: pool.granted,
        free: pool.free,
        lent: pool.lent,
        busy: machine.now,
        busy_avg: machine.over.clone(),
        jobs,
        finished,
        unread: None,
    }
}

/// The jobs list at `path`, empty when there is none to read: each tick writes it whole.
fn fleet_view_at(path: &Path) -> FleetView {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// The jobs list as the last tick wrote it, and whether that tick was recent enough that the
/// queue is still running.
pub fn read_fleet_view(now: DateTime<Utc>) -> (FleetView, bool) {
    let view = fleet_view_at(&queue_path().with_file_name("fleet.json"));
    let fresh = parse_stamp(&view.at)
        .is_some_and(|_| secs_between(&view.at, now) < VIEW_FRESH.as_secs() as i64);
    (view, fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-10-30T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            + chrono::Duration::seconds(secs)
    }

    /// A fleet in a temporary directory: drop-boxes, box state, a queue and a fake cgroup parent,
    /// each box's `cgroup.procs` written by the test as the kernel would.
    struct Fleet {
        _dir: crate::testutil::TempDir,
        places: Places,
    }

    impl Fleet {
        fn new(boxes: &[&str]) -> Fleet {
            let dir = crate::testutil::tempdir();
            let root: &Path = dir.as_ref();
            let places = Places {
                requests: root.join("fleet/.skein/jobs/requests"),
                states: root.join("home/boxes"),
                queue: root.join("home/jobs/queue.json"),
                cgroups: root.join("cgroup/skein"),
            };
            for b in boxes {
                std::fs::create_dir_all(places.requests.join(b)).unwrap();
                std::fs::create_dir_all(places.states.join(b).join("signals")).unwrap();
                std::fs::create_dir_all(places.cgroups.join(b)).unwrap();
                std::fs::write(places.cgroups.join(b).join("cgroup.procs"), "").unwrap();
            }
            Fleet { _dir: dir, places }
        }

        /// A wrapper in box `b` with pid `pid` files `id`, with any extra fields the box chooses.
        fn submit(&self, b: &str, id: &str, pid: u32, extra: serde_json::Value) {
            // Two cores named, so a test of the order or the fit is not one of how a job that
            // names none is asked for ([`ask_unnamed`]); `"cores": null` in `extra` names none.
            let mut body = serde_json::json!({
                "id": id, "class": "test", "argv": ["cargo", "test"], "cwd": "/w", "pid": pid,
                "state": "waiting", "cores": 2,
            });
            if let (Some(o), Some(e)) = (body.as_object_mut(), extra.as_object()) {
                o.extend(e.clone());
            }
            std::fs::write(
                self.places.requests.join(b).join(format!("{id}.json")),
                body.to_string(),
            )
            .unwrap();
            self.live(b, pid, true);
        }

        /// Put `pid` into, or take it out of, box `b`'s `cgroup.procs`.
        fn live(&self, b: &str, pid: u32, alive: bool) {
            let path = self.places.cgroups.join(b).join("cgroup.procs");
            let mut pids: Vec<String> = std::fs::read_to_string(&path)
                .unwrap()
                .lines()
                .map(str::to_string)
                .filter(|p| p != &pid.to_string())
                .collect();
            if alive {
                pids.push(pid.to_string());
            }
            std::fs::write(&path, pids.join("\n") + "\n").unwrap();
        }

        fn tick(&self, secs: i64, limits: Limits, repos: &[(&str, &str)]) -> Queue {
            self.tick_busy(secs, limits, repos, None)
        }

        /// [`Fleet::tick`] with the whole machine read as `busy` cores busy.
        fn tick_busy(
            &self,
            secs: i64,
            limits: Limits,
            repos: &[(&str, &str)],
            busy: Option<f64>,
        ) -> Queue {
            let repos: BTreeMap<String, String> = repos
                .iter()
                .map(|(b, r)| (b.to_string(), r.to_string()))
                .collect();
            let repo_of = move |b: &str| repos.get(b).cloned().unwrap_or_else(|| b.to_string());
            tick(
                &self.places,
                limits,
                &repo_of,
                at(secs),
                &mut cgroup::Rates::default(),
                &machine::Busy::now(busy),
            )
            .unwrap()
        }

        fn view(&self, b: &str) -> View {
            read_view(&self.places.states.join(b)).expect("no view written")
        }
    }

    /// **A job's request file is deleted ten minutes after the job ended, and an active job's never
    /// is.** A file that says it is done and names no job in the queue is left as long from its last
    /// write.
    ///
    /// What would make it fail: `tick` not deleting (the box's directory grows with every job it
    /// ever ran), deleting a job's file as it ends, or deleting the file of one that still waits.
    #[test]
    fn a_request_file_is_deleted_once_its_job_is_long_over() {
        let f = Fleet::new(&["alpha"]);
        let there = || {
            let mut names: Vec<String> = std::fs::read_dir(f.places.requests.join("alpha"))
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        f.submit("alpha", "j-over", 100, serde_json::json!({}));
        f.submit("alpha", "j-runs", 200, serde_json::json!({}));
        // Two whose jobs the queue does not hold: one just written, one from an hour ago.
        for (id, ago) in [("j-new", 0), ("j-old", 3600)] {
            let path = f.places.requests.join("alpha").join(format!("{id}.json"));
            let done = serde_json::json!({"id": id, "class": "test", "argv": ["cargo", "test"],
                "cwd": "/w", "pid": 300, "state": "done", "cores": 2});
            std::fs::write(&path, done.to_string()).unwrap();
            let then = std::time::SystemTime::now() - Duration::from_secs(ago);
            std::fs::File::open(&path)
                .unwrap()
                .set_modified(then)
                .unwrap();
        }
        // The same two, of files that are no request (SKEIN-2097), and one from an hour ago that is
        // a request under another id than its name (SKEIN-2103).
        let torn = r#"{"id": "j-to"#;
        let other = r#"{"id": "j-else", "class": "test", "argv": ["true"], "pid": 300}"#;
        assert!(serde_json::from_str::<Request>(other).is_ok());
        for (id, ago, text) in [
            ("j-newtorn", 0, torn),
            ("j-torn", 3600, torn),
            ("j-other", 3600, other),
        ] {
            let path = f.places.requests.join("alpha").join(format!("{id}.json"));
            std::fs::write(&path, text).unwrap();
            let then = std::time::SystemTime::now() - Duration::from_secs(ago);
            let file = std::fs::File::open(&path).unwrap();
            file.set_modified(then).unwrap();
        }
        f.tick(0, machine(8), &[]);
        let new = f.places.requests.join("alpha/j-newtorn.json");
        assert!(new.exists(), "one that may be being written was removed");
        std::fs::remove_file(new).unwrap();
        assert_eq!(
            there(),
            ["j-new.json", "j-over.json", "j-runs.json"],
            "the first tick"
        );
        f.live("alpha", 100, false);
        let queue = f.tick(10, machine(8), &[]);
        assert!(
            queue
                .jobs
                .iter()
                .any(|j| j.id == "j-over" && !j.is_active())
                && queue.jobs.iter().any(|j| j.id == "j-runs" && j.is_active()),
            "{:?}",
            queue.jobs
        );
        let shown = SHOW_FINISHED.as_secs() as i64;
        f.tick(10 + shown - 1, machine(8), &[]);
        assert_eq!(
            there(),
            ["j-new.json", "j-over.json", "j-runs.json"],
            "just before its time"
        );
        f.tick(10 + shown, machine(8), &[]);
        assert_eq!(there(), ["j-new.json", "j-runs.json"], "at its time");
    }

    /// **A queue that is there and cannot be read is never read as empty and written back**: the
    /// tick grants nothing and leaves the file, every view says why with its jobs as they were, a
    /// stop is refused in the same words, and the job that was running still is once the file reads.
    ///
    /// One core, a job running and one waiting; then the file is damaged, a third is filed in a box
    /// with no view yet, and a tick runs.
    ///
    /// What would make it fail: a damaged queue read as empty (the waiting job is granted beside
    /// the running one, whose grant is gone, and the file is written over), or a box with no view
    /// being left to wait without a word.
    #[test]
    fn a_queue_that_cannot_be_read_is_left_alone_and_nothing_is_granted() {
        let f = Fleet::new(&["web-one", "web-two", "web-new"]);
        let one = || machine(1);
        f.submit("web-one", "j-1", 11, serde_json::json!({ "cores": 1 }));
        f.tick(0, one(), &[]);
        f.submit("web-two", "j-2", 12, serde_json::json!({ "cores": 1 }));
        f.tick(2, one(), &[]);
        let good = std::fs::read(&f.places.queue).unwrap();
        let torn = &good[..good.len() / 2];
        std::fs::write(&f.places.queue, torn).unwrap();
        f.submit("web-new", "j-3", 13, serde_json::json!({ "cores": 1 }));

        let tick_now = |secs: i64| {
            tick(
                &f.places,
                one(),
                &|b| b.to_string(),
                at(secs),
                &mut cgroup::Rates::default(),
                &machine::Busy::now(None),
            )
        };
        let why = tick_now(4).unwrap_err();
        assert!(
            why.contains("queue.json") && why.contains("left alone"),
            "{why}"
        );
        // The same words again, which is what has the loop print them once.
        assert_eq!(tick_now(6).unwrap_err(), why);
        assert_eq!(std::fs::read(&f.places.queue).unwrap(), torn);
        let state = |b: &str| f.view(b).jobs.first().map(|j| j.state.clone());
        for (b, was) in [
            ("web-one", Some("granted")),
            ("web-two", Some("waiting")),
            ("web-new", None),
        ] {
            assert_eq!(f.view(b).unread, UNREAD_IN_A_BOX, "{b}");
            assert_eq!(state(b).as_deref(), was, "{b}");
        }
        let list = fleet_view_at(&fleet_view_path(&f.places));
        assert_eq!(list.jobs.len(), 2, "{list:?}");
        let says = list.unread.expect("the jobs list does not say it").says;
        assert!(says.contains("queue.json"), "{says}");
        let stop = ask_owner_stop(&f.places, "web-one", "j-1").unwrap_err();
        assert_eq!(stop, says);

        std::fs::write(&f.places.queue, &good).unwrap();
        let queue = tick_now(8).unwrap();
        let states: Vec<_> = queue
            .jobs
            .iter()
            .map(|j| (j.id.as_str(), j.state.as_str()))
            .collect();
        assert_eq!(
            states,
            [("j-1", "granted"), ("j-2", "waiting"), ("j-3", "waiting")]
        );
        assert_eq!(f.view("web-two").unread, "");
        assert!(fleet_view_at(&fleet_view_path(&f.places)).unread.is_none());
    }

    /// A machine of `cores` cores, the default per-job cap and oversubscription, and memory unread.
    fn machine(cores: u32) -> Limits {
        Limits {
            cores,
            max_cores_per_job: DEFAULT_MAX_CORES_PER_JOB,
            oversubscribe: DEFAULT_OVERSUBSCRIBE,
            mem_free_mib: None,
        }
    }

    fn state_of<'a>(q: &'a Queue, id: &str) -> &'a str {
        q.jobs
            .iter()
            .find(|j| j.id == id)
            .map(|j| j.state.as_str())
            .unwrap_or("absent")
    }

    /// **A priority, a position or a grant written in a box's file moves nothing.**
    ///
    /// The first box files first and is granted the machine's two cores. A second box files a tick
    /// later, and a third with every field a box might use to jump the line: a priority, position
    /// 0, a grant, `granted` as its state, a grant of cores. It is still third, still waiting, and
    /// its view puts it second among the waiting.
    ///
    /// What would make it fail: a `priority` field on [`Request`] that [`schedule`] or [`merge`]
    /// orders by (the sabotage that was run), or a box's `state: granted` read as a grant.
    #[test]
    fn a_priority_written_in_a_box_file_moves_nothing() {
        let f = Fleet::new(&["web-main", "api-main", "ops-main"]);
        let limits = Limits {
            oversubscribe: 1.0,
            ..machine(2)
        };
        f.submit("web-main", "j-first", 101, serde_json::json!({}));
        f.tick(0, limits, &[]);
        f.submit("ops-main", "j-second", 102, serde_json::json!({}));
        f.tick(2, limits, &[]);
        f.submit(
            "api-main",
            "j-pushy",
            103,
            serde_json::json!({"priority": -100, "position": 0, "grant": true, "granted_cores": 2,
                               "granted": "2026-10-30T11:00:00Z", "queued": "2026-01-01T00:00:00Z"}),
        );
        let q = f.tick(4, limits, &[]);
        // And once more with `granted` as its state, in case a later tick reads what an earlier
        // one did not.
        f.submit(
            "api-main",
            "j-pushy",
            103,
            serde_json::json!({"priority": -100, "position": 0, "state": "granted"}),
        );
        let q2 = f.tick(6, limits, &[]);
        for q in [&q, &q2] {
            assert_eq!(state_of(q, "j-first"), "granted", "{q:#?}");
            assert_eq!(state_of(q, "j-second"), "waiting", "{q:#?}");
            assert_eq!(state_of(q, "j-pushy"), "waiting", "{q:#?}");
            let order: Vec<&str> = q.jobs.iter().map(|j| j.id.as_str()).collect();
            assert_eq!(
                order,
                ["j-first", "j-second", "j-pushy"],
                "the box's fields moved its job"
            );
        }
        let pushy = f.view("api-main");
        assert_eq!(pushy.jobs[0].position, Some(2), "{pushy:#?}");
        assert_eq!(pushy.jobs[0].granted_cores, 0, "{pushy:#?}");
        assert_eq!(pushy.jobs[0].reason, "another repo's job goes first");
    }

    /// **A box's bump moves its own job ahead of its own others, the latest bump first, and moves
    /// no other box's job.**
    ///
    /// Two boxes of one repo, so the repo rule ranks them equal and only first-come orders them.
    /// `web-main` holds both cores; then it files `j-a`, `web-lane` files `j-other`, `web-main`
    /// files `j-b` and `j-c`, and `web-lane` files `j-other2`, in that order, a tick apart.
    /// `web-main` bumps `j-c`: the line is `j-c, j-other, j-a, j-b, j-other2`, and `j-other` is
    /// second as it was. It then bumps `j-b`, which goes first. A bump `web-main` writes naming
    /// `web-lane`'s later job `j-other2`, which would put it ahead of `j-other` were it read, and
    /// one naming its own running job, move nothing. Every bump file is gone once read. When the cores come free, the job granted
    /// is the bumped one, so the scheduler orders by it and not only the views.
    ///
    /// What would make it fail, each run as a sabotage: [`rank`] ending with `i` rather than
    /// `line[i]` (no bump moves anything); [`in_line`] grouping by repo rather than box (`j-other`
    /// is pushed back to third); the `Reverse` taken out (the first bump stays ahead of the
    /// second); [`take_bumps`] matching the id in any box (`j-other2` goes ahead of `j-other`); its
    /// `remove_file` taken out (the files stay).
    #[test]
    fn a_bump_moves_a_boxs_own_job_ahead_of_its_others_and_no_other_boxs() {
        let f = Fleet::new(&["web-main", "web-lane"]);
        let repos = [("web-main", "web"), ("web-lane", "web")];
        let limits = Limits {
            oversubscribe: 1.0,
            ..machine(2)
        };
        let bump = |b: &str, id: &str| {
            std::fs::write(f.places.requests.join(b).join(format!("{id}.bump")), "").unwrap();
        };
        let line = |q: &Queue| -> Vec<String> {
            waiting_order(q)
                .iter()
                .map(|&i| q.jobs[i].id.clone())
                .collect()
        };
        f.submit("web-main", "j-run", 100, serde_json::json!({}));
        assert_eq!(state_of(&f.tick(0, limits, &repos), "j-run"), "granted");
        f.submit("web-main", "j-a", 101, serde_json::json!({}));
        f.tick(2, limits, &repos);
        f.submit("web-lane", "j-other", 102, serde_json::json!({}));
        f.tick(4, limits, &repos);
        f.submit("web-main", "j-b", 103, serde_json::json!({}));
        f.tick(6, limits, &repos);
        f.submit("web-main", "j-c", 104, serde_json::json!({}));
        f.tick(8, limits, &repos);
        f.submit("web-lane", "j-other2", 105, serde_json::json!({}));
        let q = f.tick(9, limits, &repos);
        assert_eq!(
            line(&q),
            ["j-a", "j-other", "j-b", "j-c", "j-other2"],
            "before any bump"
        );

        bump("web-main", "j-c");
        let q = f.tick(10, limits, &repos);
        assert_eq!(
            line(&q),
            ["j-c", "j-other", "j-a", "j-b", "j-other2"],
            "after bumping j-c"
        );
        assert_eq!(f.view("web-lane").jobs[0].position, Some(2));

        bump("web-main", "j-b");
        // Another box's job, and the box's own running one: neither moves.
        bump("web-main", "j-other2");
        bump("web-main", "j-run");
        let q = f.tick(12, limits, &repos);
        assert_eq!(
            line(&q),
            ["j-b", "j-other", "j-c", "j-a", "j-other2"],
            "after bumping j-b"
        );
        assert_eq!(state_of(&q, "j-run"), "granted");
        let places: BTreeMap<String, Option<usize>> = f
            .view("web-main")
            .jobs
            .iter()
            .map(|j| (j.id.clone(), j.position))
            .collect();
        assert_eq!(places["j-b"], Some(1), "{places:?}");
        assert_eq!(places["j-c"], Some(3), "{places:?}");
        assert_eq!(places["j-a"], Some(4), "{places:?}");
        let lane = f.view("web-lane");
        assert_eq!(lane.jobs[0].position, Some(2), "{lane:#?}");
        assert_eq!(lane.jobs[1].position, Some(5), "{lane:#?}");
        let left: Vec<_> = std::fs::read_dir(f.places.requests.join("web-main"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".bump"))
            .collect();
        assert!(left.is_empty(), "bump files left: {left:?}");

        // The cores come free: the bumped job is the one granted.
        f.live("web-main", 100, false);
        let q = f.tick(14, limits, &repos);
        assert_eq!(state_of(&q, "j-b"), "granted", "{q:#?}");
        assert_eq!(state_of(&q, "j-other"), "waiting", "{q:#?}");
    }

    /// **A wrapper that dies frees its cores, though it never wrote that it was done.**
    ///
    /// The grant is held by the wrapper's pid in its box's `cgroup.procs`, which is the kernel's
    /// to write.
    /// The pid is asserted present and the job granted first, so the freeing is a change and not
    /// an absence that was always there. Then the pid leaves the cgroup, with the request file
    /// still saying `waiting`, and the next job is granted on the next tick.
    ///
    /// What would make it fail: [`merge`] ending a job only on the box's `done` file (the
    /// liveness arm removed, the sabotage that was run), or checking the pid the file says now
    /// rather than the one first seen.
    #[test]
    fn a_dead_wrapper_frees_its_cores() {
        let f = Fleet::new(&["web-main", "api-main"]);
        let limits = Limits {
            oversubscribe: 1.0,
            ..machine(2)
        };
        f.submit("web-main", "j-dies", 301, serde_json::json!({}));
        f.tick(0, limits, &[]);
        f.submit("api-main", "j-next", 302, serde_json::json!({}));
        let q = f.tick(2, limits, &[]);
        let procs =
            std::fs::read_to_string(f.places.cgroups.join("web-main/cgroup.procs")).unwrap();
        assert!(
            procs.lines().any(|l| l == "301"),
            "the pid was never there: {procs:?}"
        );
        assert_eq!(state_of(&q, "j-dies"), "granted");
        assert_eq!(state_of(&q, "j-next"), "waiting");

        // Killed: out of the cgroup, and the file still says waiting. A box naming another live
        // pid of its own does not keep the grant either.
        f.live("web-main", 301, false);
        f.submit("web-main", "j-dies", 399, serde_json::json!({}));
        let q = f.tick(10, limits, &[]);
        assert_eq!(state_of(&q, "j-dies"), "gone", "{q:#?}");
        assert_eq!(state_of(&q, "j-next"), "granted", "{q:#?}");
        let gone = q.jobs.iter().find(|j| j.id == "j-dies").unwrap();
        assert_eq!(
            gone.ended,
            stamp(at(10)),
            "the end was not measured on the host"
        );
        let v = f.view("web-main");
        assert_eq!(v.jobs[0].ran_secs, Some(10), "{v:#?}");
    }

    /// A box asked to free memory waits with its reason, and another box runs past it.
    #[test]
    fn a_box_asked_to_free_memory_is_skipped_with_its_reason() {
        let f = Fleet::new(&["web-main", "api-main"]);
        let signals = serde_json::json!({"asks": [{"kind": "memory", "amount": 90,
            "since": "2026-10-30T11:59:00Z", "crossing_id": "c1", "hold": ""}]});
        std::fs::write(
            f.places.states.join("web-main/signals/resources.json"),
            signals.to_string(),
        )
        .unwrap();
        assert!(
            memory_asked(&f.places.states, "web-main"),
            "the fixture's ask did not parse"
        );
        let limits = machine(4);
        f.submit("web-main", "j-hot", 401, serde_json::json!({}));
        f.submit("api-main", "j-cool", 402, serde_json::json!({}));
        let q = f.tick(0, limits, &[]);
        assert_eq!(state_of(&q, "j-hot"), "waiting");
        assert_eq!(state_of(&q, "j-cool"), "granted");
        assert_eq!(
            f.view("web-main").jobs[0].reason,
            "this box is asked to free memory"
        );
    }

    /// **A drop-box, or a request in it, that cannot be read leaves its jobs as they were, and one
    /// that is gone ends them** (SKEIN-2071). The machine has the cores of `j-run` alone, so a job of
    /// another box that is granted while `j-run` still runs was given cores that are in use.
    ///
    /// What would make it fail: what could not be read taken for what is not there, at the folder of
    /// them all, at the box's or at the file: `j-run` is `gone` and `j-other` is granted. Or the
    /// other way round, when `j-run` outlives its folder, or its wrapper.
    #[test]
    fn a_drop_box_that_cannot_be_read_leaves_its_jobs_and_one_that_is_gone_ends_them() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid cannot fail and touches no memory.
        assert_ne!(unsafe { libc::geteuid() }, 0, "root can read anything");
        let mode = |path: &Path, mode: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        let limits = machine(4);
        let begun = || {
            let f = Fleet::new(&["web-main", "api-main"]);
            f.submit(
                "web-main",
                "j-run",
                601,
                serde_json::json!({"cores": 4, "min": 4}),
            );
            let q = f.tick(0, limits, &[]);
            assert_eq!(state_of(&q, "j-run"), "granted", "{q:#?}");
            f.submit(
                "api-main",
                "j-other",
                602,
                serde_json::json!({"cores": 4, "min": 4}),
            );
            f
        };
        for what in ["every drop-box", "the box's drop-box", "the request"] {
            let f = begun();
            let path = match what {
                "every drop-box" => f.places.requests.clone(),
                "the request" => f.places.requests.join("web-main/j-run.json"),
                _ => f.places.requests.join("web-main"),
            };
            mode(&path, 0o000);
            let q = f.tick(2, limits, &[]);
            mode(&path, if path.is_dir() { 0o755 } else { 0o644 });
            assert_eq!(state_of(&q, "j-run"), "granted", "{what}: {q:#?}");
            assert_ne!(state_of(&q, "j-other"), "granted", "{what}: {q:#?}");
        }

        let f = begun();
        std::fs::write(f.places.requests.join("web-main/j-run.json"), "{").unwrap();
        let q = f.tick(2, limits, &[]);
        assert_eq!(state_of(&q, "j-run"), "granted", "not JSON: {q:#?}");
        f.live("web-main", 601, false);
        let q = f.tick(4, limits, &[]);
        assert_eq!(state_of(&q, "j-run"), "gone", "its wrapper left: {q:#?}");

        let f = begun();
        std::fs::remove_dir_all(f.places.requests.join("web-main")).unwrap();
        let q = f.tick(2, limits, &[]);
        assert_eq!(state_of(&q, "j-run"), "gone", "{q:#?}");
        assert_eq!(state_of(&q, "j-other"), "granted", "{q:#?}");
    }

    /// **A job whose wrapper wrote its end and exited while the queue was being looked at ended as
    /// it says, not `gone`** (SKEIN-2101). The wrapper here does both at the moment it is looked for.
    ///
    /// What would make it fail: the requests read before the wrappers are looked for.
    #[test]
    fn a_wrapper_that_ends_as_it_is_looked_for_is_done_with_its_status() {
        let f = Fleet::new(&["web-main"]);
        f.submit("web-main", "j-away", 601, serde_json::json!({}));
        let mut q = f.tick(0, machine(4), &[]);
        assert!(q.jobs[0].is_active(), "{q:#?}");
        let at = f.places.requests.join("web-main/j-away.json");
        let ends = |_: &str, _: u32, _: Option<u64>| {
            let mut req: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&at).unwrap()).unwrap();
            req["state"] = "done".into();
            req["exit"] = 3.into();
            std::fs::write(&at, req.to_string()).unwrap();
            false
        };
        let (looked, requests) = look(&f.places, Some(&q), &ends);
        assert_eq!(looked.values().collect::<Vec<_>>(), [&false]);
        merge(
            &mut q,
            &requests,
            &|_, _, _| false,
            &repo_of_box,
            Utc::now(),
        );
        assert_eq!(state_of(&q, "j-away"), "done", "{q:#?}");
        assert_eq!(q.jobs[0].exit, Some(3), "{q:#?}");
    }

    /// **A link in a box's drop-box is never read, so a host file it points at is never queued.**
    ///
    /// skein-server can read files no box can. A box that put a link to one in its drop-box, or
    /// swapped a checked file for one before the read, would have skein read the host file as its
    /// request. The host file here is a valid request with a live pid, and the control proves it:
    /// the same bytes as a plain file in another box's drop-box are read and granted.
    ///
    /// What would make it fail: opening the request without `O_NOFOLLOW` (the sabotage that was
    /// run, in `boxfile::open`: `j-link` is queued and granted), or reading by path after a check
    /// of the path, the race this replaced.
    #[test]
    fn a_link_in_a_drop_box_to_a_host_file_is_never_read_or_granted() {
        let f = Fleet::new(&["web-main", "api-main"]);
        let host = f.places.queue.parent().unwrap().join("host-file.json");
        std::fs::create_dir_all(host.parent().unwrap()).unwrap();
        let body = |id: &str| {
            serde_json::json!({"id": id, "class": "test", "argv": ["x"], "cwd": "/w",
                               "pid": 501, "state": "waiting"})
            .to_string()
        };
        std::fs::write(&host, body("j-link")).unwrap();
        std::os::unix::fs::symlink(&host, f.places.requests.join("web-main/j-link.json")).unwrap();
        f.live("web-main", 501, true);
        // The control: the same request as a plain file is read and granted.
        std::fs::write(
            f.places.requests.join("api-main/j-real.json"),
            body("j-real"),
        )
        .unwrap();
        f.live("api-main", 501, true);

        let limits = machine(8);
        let q = f.tick(0, limits, &[]);
        assert_eq!(
            state_of(&q, "j-real"),
            "granted",
            "the control was not granted, so the fixture proves nothing: {q:#?}"
        );
        assert_eq!(
            state_of(&q, "j-link"),
            "absent",
            "skein followed a box's link and queued a host file as its request: {q:#?}"
        );
        assert!(
            !read_requests(&f.places.requests).boxes["web-main"].contains_key("j-link"),
            "the link was read"
        );
    }

    /// **A FIFO in a box's drop-box does not hold up the tick.** Opened without `O_NONBLOCK`, a FIFO
    /// with no writer parks the opener until one comes, and the tick is skein-server's only
    /// scheduler: every box would wait with it. The box's real request beside it is still granted.
    ///
    /// What would make it fail: `O_NONBLOCK` dropped from `boxfile::open` (the sabotage that was
    /// run: the tick waits on the FIFO and `within` fails at 5 s). Dropping the regular-file check
    /// alone does **not** fail it, and cannot here: with `O_NONBLOCK` a FIFO with no writer reads as
    /// empty at once, which parses as nothing. That check is what refuses a FIFO that does have a
    /// writer, and anything else that is not a file.
    #[test]
    fn a_fifo_in_a_drop_box_does_not_hang_the_tick() {
        let f = Fleet::new(&["web-main"]);
        let fifo = f.places.requests.join("web-main/j-fifo.json");
        crate::boxfile::plant_fifo(&fifo);
        f.submit("web-main", "j-ok", 601, serde_json::json!({}));
        let places = f.places.clone();
        let q = crate::boxfile::within(&fifo, "the jobs tick", move || {
            tick(
                &places,
                machine(2),
                &|b: &str| b.to_string(),
                at(0),
                &mut cgroup::Rates::default(),
                &machine::Busy::default(),
            )
            .unwrap()
        });
        assert_eq!(state_of(&q, "j-ok"), "granted", "{q:#?}");
        assert_eq!(state_of(&q, "j-fifo"), "absent", "{q:#?}");
    }

    /// **One box cannot queue more than [`PER_BOX`] jobs, and another box's job still runs.**
    ///
    /// The queue is shared, and a box writes as many request files as it likes. One box files
    /// `PER_BOX + 1` jobs, each with a live wrapper; exactly `PER_BOX` are queued. The machine has
    /// exactly one job's cores more than they take, so the other box's job, filed a tick later,
    /// is granted only if the flooding box was held to its share.
    ///
    /// What would make it fail: the `active >= PER_BOX` check in [`merge`] removed (the sabotage
    /// that was run: all `PER_BOX + 1` are queued and granted, and the other box's job waits for
    /// cores), or the count taken per tick rather than over the box's active jobs.
    #[test]
    fn a_box_cannot_queue_more_than_its_share_of_jobs() {
        let f = Fleet::new(&["web-main", "api-main"]);
        // Two cores a job, and no oversubscription: room for exactly `PER_BOX + 1` jobs.
        let limits = Limits {
            oversubscribe: 1.0,
            ..machine(2 * (PER_BOX as u32 + 1))
        };
        for n in 0..=PER_BOX {
            f.submit(
                "web-main",
                &format!("j-flood-{n:02}"),
                700 + n as u32,
                serde_json::json!({}),
            );
        }
        let q = f.tick(0, limits, &[]);
        let queued = q.jobs.iter().filter(|j| j.box_name == "web-main").count();
        assert_eq!(
            queued,
            PER_BOX,
            "one box queued more than its share: {queued} of {} filed",
            PER_BOX + 1
        );

        f.submit("api-main", "j-other", 799, serde_json::json!({}));
        let q = f.tick(2, limits, &[]);
        assert_eq!(
            q.jobs.iter().filter(|j| j.box_name == "web-main").count(),
            PER_BOX,
            "a later tick let the flooding box past its share"
        );
        assert_eq!(
            state_of(&q, "j-other"),
            "granted",
            "another box's job did not get its turn: {:?}",
            q.jobs.iter().find(|j| j.id == "j-other")
        );
    }

    /// A job of `repo`, in box `<repo>-<id>`, asking for `cores`, in `state` (`granted` holds
    /// all it asked for).
    fn job(id: &str, repo: &str, cores: u32, state: &str) -> Job {
        Job {
            id: id.into(),
            box_name: format!("{repo}-{id}"),
            repo: repo.into(),
            class: "build".into(),
            state: state.into(),
            cores,
            granted_cores: if state == "granted" { cores } else { 0 },
            // What the tick would have set before scheduling it: a build with no history.
            memory_need_mib: class_memory_mib("build"),
            ..Job::default()
        }
    }

    /// **The page is told the jobs list moved when a job did, never for a reading** (SKEIN-1523).
    /// A running job's cores and memory, and a waiting job's reason with the free cores in it, are
    /// read again on every two-second tick; counted as a move, they named `/api/fleet/jobs` on the
    /// event stream every tick while anything ran.
    ///
    /// **What would make this fail:** comparing the queues whole again in `watch_jobs` (`list_moved`
    /// as `was != Some(now)`), or a job that starts, ends or arrives not counting.
    #[test]
    fn the_jobs_list_moves_when_a_job_does_and_not_when_a_reading_does() {
        let was = Queue {
            schema: 1,
            jobs: vec![
                Job {
                    using: Some(1.5),
                    mem_mib: Some(900),
                    ..job("a", "api", 2, "granted")
                },
                Job {
                    reason: "machine busy: 9.1 of 11 cores in use".into(),
                    ..job("b", "api", 4, "waiting")
                },
            ],
        };
        assert!(
            list_moved(None, &was),
            "the first tick's queue is not a move"
        );
        let mut read = was.clone();
        read.jobs[0].using = Some(1.9);
        read.jobs[0].mem_mib = Some(1100);
        read.jobs[1].reason = "machine busy: 9.4 of 11 cores in use".into();
        assert!(
            !list_moved(Some(&was), &read),
            "a tick that only read the jobs again counted as the list moving"
        );
        let mut started = read.clone();
        started.jobs[1].state = "granted".into();
        started.jobs[1].granted_cores = 4;
        assert!(
            list_moved(Some(&read), &started),
            "a job starting is not a move"
        );
        let mut arrived = read.clone();
        arrived.jobs.push(job("c", "web", 1, "waiting"));
        assert!(list_moved(Some(&read), &arrived), "a new job is not a move");
    }

    fn find<'a>(q: &'a Queue, id: &str) -> &'a Job {
        q.jobs
            .iter()
            .find(|j| j.id == id)
            .unwrap_or_else(|| panic!("no {id} in {q:#?}"))
    }

    fn no_box_asked(_: &str) -> bool {
        false
    }

    fn unmeasured(_: &Job) -> Option<f64> {
        None
    }

    fn none_idle(_: &Job) -> bool {
        false
    }

    /// **A local job queued behind a visiting one is granted first** (SKEIN-1745, the owner's
    /// answer to question 3). Four cores; `web` holds two, so two are free. A visiting job, seen
    /// first and of a repo holding nothing, would go first by the repo rule alone; it waits, and
    /// the local job queued after it takes the two cores. The box's view puts the local job first
    /// too. Then the local job asks for more than is free: it holds the two free cores it waits
    /// for, and the visiting job does not get them, saying why.
    ///
    /// What would make it fail, each sabotage run: [`rank`] without its first term (the order
    /// reads `v1` then `l1`); [`schedule`] picking by the repo rule alone while the order keeps
    /// [`rank`] (`l1` waits and `v1` is granted); the visiting arm of the held reason dropped (`v1`
    /// says "another repo's job goes first").
    #[test]
    fn a_local_job_queued_behind_a_visiting_one_is_granted_first() {
        let queue = Queue {
            schema: 1,
            jobs: vec![
                job("r1", "web", 2, "granted"),
                job("v1", "visiting-ab12cd34-synapse", 2, "waiting"),
                job("l1", "api", 2, "waiting"),
            ],
        };
        assert!(find(&queue, "v1").visiting() && !find(&queue, "l1").visiting());
        let ids = |q: &Queue| -> Vec<String> {
            waiting_order(q)
                .iter()
                .map(|&i| q.jobs[i].id.clone())
                .collect()
        };
        assert_eq!(ids(&queue), ["l1", "v1"]);

        let mut q = queue.clone();
        schedule(
            &mut q,
            machine(4),
            &no_box_asked,
            &unmeasured,
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "l1"), "granted", "{q:#?}");
        assert_eq!(state_of(&q, "v1"), "waiting", "{q:#?}");

        let mut q = queue;
        q.jobs[2].cores = 4;
        schedule(
            &mut q,
            machine(4),
            &no_box_asked,
            &unmeasured,
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "l1"), "waiting", "{q:#?}");
        assert_eq!(state_of(&q, "v1"), "waiting", "{q:#?}");
        assert_eq!(find(&q, "v1").reason, BEHIND_LOCAL);
    }

    /// **A repo alone fills the whole machine.** Five two-core jobs of one repo on an eight-core
    /// machine with nothing measured: four start, eight cores granted, and the fifth waits for two
    /// cores with none free. The box's view says the same in cores.
    ///
    /// What would make it fail: any per-repo cap left in [`schedule`], such as the old one of two
    /// jobs (the sabotage that was run: `if of_repo >= 4 { continue }` on the repo's cores, and
    /// only two jobs start).
    #[test]
    fn a_lone_repo_fills_the_whole_pool() {
        let f = Fleet::new(&["web-main"]);
        for n in 1..=5 {
            f.submit(
                "web-main",
                &format!("j-{n}"),
                800 + n,
                serde_json::json!({"cores": 2}),
            );
        }
        let limits = Limits {
            oversubscribe: 1.0,
            ..machine(8)
        };
        let q = f.tick(0, limits, &[("web-main", "web")]);
        for n in 1..=4 {
            assert_eq!(state_of(&q, &format!("j-{n}")), "granted", "{q:#?}");
        }
        assert_eq!(state_of(&q, "j-5"), "waiting", "{q:#?}");
        let v = f.view("web-main");
        assert_eq!((v.cores, v.granted, v.free), (8, 8, 0), "{v:#?}");
        let last = v.jobs.iter().find(|j| j.id == "j-5").unwrap();
        assert_eq!(last.reason, "waiting for 2 cores (0 free)");
        assert!(v.ahead.is_empty(), "nothing waits ahead of j-5: {v:#?}");
        assert!(v
            .jobs
            .iter()
            .filter(|j| j.state == "granted")
            .all(|j| j.granted_cores == 2));
    }

    /// **Another repo's arriving job takes the next freed cores, ahead of the busy repo's queued
    /// ones.** Repo `web` holds all eight cores and has a job queued; then a job of `api` arrives.
    /// `api` holds nothing, so its job goes first: it waits for the cores, and `web`'s queued job,
    /// though seen earlier, is told another repo's job goes first, with that job named by its box
    /// in its view. When one `web` job ends, its two cores go to `api`, and `web`'s job still
    /// waits.
    ///
    /// What would make it fail: the order ignoring the repo's cores, first-seen alone (the
    /// sabotage that was run: `web`'s queued job goes first and the reasons swap), or a job that
    /// does not fit letting the ones after it take what it waits for.
    #[test]
    fn another_repos_job_takes_the_next_freed_cores_first() {
        let f = Fleet::new(&["web-1", "web-2", "web-3", "web-4", "web-5", "api-1"]);
        let repos = [
            ("web-1", "web"),
            ("web-2", "web"),
            ("web-3", "web"),
            ("web-4", "web"),
            ("web-5", "web"),
            ("api-1", "api"),
        ];
        let limits = Limits {
            oversubscribe: 1.0,
            ..machine(8)
        };
        for n in 1..=5u32 {
            f.submit(
                &format!("web-{n}"),
                &format!("j-w{n}"),
                900 + n,
                serde_json::json!({}),
            );
        }
        f.tick(0, limits, &repos);
        // Its argv holds a path and a value no other box should read: the view shows two words.
        f.submit(
            "api-1",
            "j-a1",
            990,
            serde_json::json!({"argv": ["/opt/tools/bin/cargo", "--locked", "nextest",
                                        "run", "--token=abc123", "/srv/private/notes"]}),
        );
        let q = f.tick(2, limits, &repos);
        assert_eq!(state_of(&q, "j-w5"), "waiting", "{q:#?}");
        assert_eq!(state_of(&q, "j-a1"), "waiting", "{q:#?}");
        assert_eq!(find(&q, "j-a1").reason, "waiting for 2 cores (0 free)");
        assert_eq!(find(&q, "j-w5").reason, "another repo's job goes first");
        let w5 = f.view("web-5");
        assert_eq!(w5.jobs[0].position, Some(2), "{w5:#?}");
        assert_eq!(
            w5.ahead,
            [Ahead {
                box_name: "api-1".into(),
                id: "j-a1".into(),
                class: "test".into(),
                command: "cargo nextest".into(),
                cores: 2,
            }],
            "the job ahead is not named with its box"
        );
        assert_eq!(f.view("api-1").jobs[0].position, Some(1));

        std::fs::write(
            f.places.requests.join("web-1/j-w1.json"),
            r#"{"id":"j-w1","pid":901,"state":"done"}"#,
        )
        .unwrap();
        let q = f.tick(4, limits, &repos);
        assert_eq!(state_of(&q, "j-w1"), "done");
        assert_eq!(
            state_of(&q, "j-a1"),
            "granted",
            "the busy repo's queued job took the freed cores: {q:#?}"
        );
        assert_eq!(state_of(&q, "j-w5"), "waiting", "{q:#?}");
    }

    /// **However little running jobs are measured to use, the cores granted stay within 1.5×.**
    /// Four cores, so a ceiling of six; three jobs hold two each and are measured at nothing. A
    /// one-core job would fit by use, and waits, with nothing free.
    ///
    /// What would make it fail: the ceiling dropped from what is free (the sabotage that was run:
    /// `by_use` alone, and the job is granted a seventh core).
    #[test]
    fn oversubscription_stays_within_the_ceiling_however_low_the_use() {
        let limits = machine(4);
        assert_eq!(limits.grant_ceiling(), 6);
        let mut q = Queue {
            schema: 1,
            jobs: vec![
                job("r1", "web", 2, "granted"),
                job("r2", "api", 2, "granted"),
                job("r3", "ops", 2, "granted"),
                job("w1", "doc", 1, "waiting"),
            ],
        };
        let pool = schedule(
            &mut q,
            limits,
            &no_box_asked,
            &|_| Some(0.0),
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "w1"), "waiting", "{q:#?}");
        assert_eq!(find(&q, "w1").reason, "waiting for 1 core (0 free)");
        assert_eq!(
            pool,
            Pool {
                cores: 4,
                granted: 6,
                free: 0,
                lent: 0
            }
        );
    }

    /// **Measured use lets in a job its grants alone would not.** Four cores; two jobs hold two
    /// each, so by their grants the machine is full. Measured at half a core each, the waiting
    /// two-core job starts, and the grants reach six, past the cores and within the ceiling. The
    /// control: with no reading, the same queue waits.
    ///
    /// What would make it fail: `in_use` ignored, every job counted at its grant (the sabotage
    /// that was run: the job waits with nothing free).
    #[test]
    fn measured_use_lets_in_a_job_its_grants_alone_would_not() {
        let queue = Queue {
            schema: 1,
            jobs: vec![
                job("r1", "web", 2, "granted"),
                job("r2", "api", 2, "granted"),
                job("w1", "ops", 2, "waiting"),
            ],
        };
        let mut unread = queue.clone();
        schedule(
            &mut unread,
            machine(4),
            &no_box_asked,
            &unmeasured,
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(
            state_of(&unread, "w1"),
            "waiting",
            "the control started it with nothing measured, so this proves nothing"
        );

        let mut q = queue;
        let pool = schedule(
            &mut q,
            machine(4),
            &no_box_asked,
            &|_| Some(0.5),
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "w1"), "granted", "{q:#?}");
        assert_eq!(find(&q, "w1").granted_cores, 2);
        assert_eq!(pool.granted, 6);
    }

    /// **A busy machine holds a job that the jobs' own accounting would let in.** Eleven cores,
    /// one job holding two and measured at one: by the jobs alone, ten cores are free, and a
    /// four-core job fits. But the machine is 9.5 cores busy with work outside the queue, so it
    /// waits and says so. The control: the same queue with the machine unread starts it. And what
    /// a pass grants counts against the reading: at six busy the first job takes four of the five
    /// idle cores, and the second then finds the machine at ten and waits.
    ///
    /// What would make it fail: `machine_busy` ignored in [`schedule`] (the sabotage that was run:
    /// `idle` always all of it, and the job starts), or the reading taken as the whole truth, with
    /// what this pass already granted not added to it.
    #[test]
    fn a_busy_machine_holds_a_job_the_jobs_alone_would_admit() {
        let queue = Queue {
            schema: 1,
            jobs: vec![
                job("r1", "web", 2, "granted"),
                job("w1", "api", 4, "waiting"),
                job("w2", "ops", 4, "waiting"),
            ],
        };
        let mut unread = queue.clone();
        schedule(
            &mut unread,
            machine(11),
            &no_box_asked,
            &|_| Some(1.0),
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(
            state_of(&unread, "w1"),
            "granted",
            "the control did not start it, so this proves nothing: {unread:#?}"
        );

        let mut q = queue.clone();
        let pool = schedule(
            &mut q,
            machine(11),
            &no_box_asked,
            &|_| Some(1.0),
            &none_idle,
            Some(9.5),
            at(0),
        );
        assert_eq!(state_of(&q, "w1"), "waiting", "{q:#?}");
        assert_eq!(
            find(&q, "w1").reason,
            "machine busy: 9.5 of 11 cores in use"
        );
        assert_eq!(find(&q, "w2").reason, "another repo's job goes first");
        assert_eq!(pool.free, 1);

        // Six busy: the first takes four of the five idle; the second, asking four, then finds
        // the machine at ten and waits, though the jobs' own count says six are free.
        let mut q = queue;
        schedule(
            &mut q,
            machine(11),
            &no_box_asked,
            &|_| Some(1.0),
            &none_idle,
            Some(6.0),
            at(0),
        );
        assert_eq!(find(&q, "w1").granted_cores, 4, "{q:#?}");
        assert_eq!(state_of(&q, "w2"), "waiting", "{q:#?}");
        assert_eq!(find(&q, "w2").reason, "machine busy: 10 of 11 cores in use");
    }

    /// **The tick hands the whole machine's busy cores to the schedule** (SKEIN-1430). Four cores,
    /// 3.5 busy outside the queue: a two-core job waits, saying how busy the machine is; with the
    /// machine unread it starts.
    ///
    /// What would make it fail: the tick passing `None` in place of its `machine_busy` (the sabotage
    /// that was run: the job is granted), or `watch_jobs`' reading not reaching the tick's input.
    #[test]
    fn a_tick_holds_a_job_while_the_whole_machine_is_busy() {
        let f = Fleet::new(&["web-main"]);
        f.submit("web-main", "j-b", 961, serde_json::json!({"cores": 2}));
        let q = f.tick_busy(0, machine(4), &[], Some(3.5));
        assert_eq!(state_of(&q, "j-b"), "waiting", "{q:#?}");
        assert_eq!(
            find(&q, "j-b").reason,
            "machine busy: 3.5 of 4 cores in use",
            "{q:#?}"
        );
        let q = f.tick(2, machine(4), &[]);
        assert_eq!(state_of(&q, "j-b"), "granted", "{q:#?}");
    }

    /// **A job that needs more memory than is free waits, with how much, and does not hold up a
    /// job that fits.** 3.5 GB free: a `ci` job, expected at 4 GB, waits; the `build` job behind
    /// it (2 GB) starts; a second `build` job then finds the 1.5 GB left and waits too.
    ///
    /// What would make it fail: the memory gate removed from [`schedule`] (the sabotage that was
    /// run: all three start), the memory a grant takes not subtracted within the pass (the last
    /// one starts), or the `ci` estimate back at 3 GB (the sabotage that was run: the `ci` job
    /// starts in 3.5 GB, which a CI run measured at about 7 GB at its peak does not fit).
    #[test]
    fn the_memory_gate_refuses_a_job_that_would_not_fit() {
        let mut ci = job("w-ci", "web", 2, "waiting");
        ci.class = "ci".into();
        ci.memory_need_mib = class_memory_mib("ci");
        let mut q = Queue {
            schema: 1,
            jobs: vec![
                ci,
                job("w-b1", "api", 2, "waiting"),
                job("w-b2", "ops", 2, "waiting"),
            ],
        };
        let limits = Limits {
            mem_free_mib: Some(3584),
            ..machine(16)
        };
        schedule(
            &mut q,
            limits,
            &no_box_asked,
            &unmeasured,
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "w-ci"), "waiting", "{q:#?}");
        assert_eq!(find(&q, "w-ci").reason, "memory: needs ~4 GB, 3.5 GB free");
        assert_eq!(state_of(&q, "w-b1"), "granted", "{q:#?}");
        assert_eq!(state_of(&q, "w-b2"), "waiting", "{q:#?}");
        assert_eq!(find(&q, "w-b2").reason, "memory: needs ~2 GB, 1.5 GB free");
    }

    /// **A job refused for memory that has waited [`MEMORY_HOLD_AFTER`] holds newer jobs back
    /// while running jobs ending would free what it needs, and starts when they do, however many
    /// small jobs keep arriving** (SKEIN-1570, SKEIN-1572). 2.5 GB free, a running job holding
    /// 3 GB: the `ci` job (4 GB), queued ten minutes ago, waits, and the newer 2 GB job behind it,
    /// which fits, waits behind it, told which job it is held for. Once the running job ends the
    /// `ci` job starts, and the next small job still waits, now for memory.
    ///
    /// What would make it fail: the memory-refused job not setting `held_for` (the sabotage that
    /// was run: `w-s1` is granted on the first pass, and the `ci` job never sees the memory the
    /// running job gives back), the running job's memory not counted as what can free, or the
    /// job held back not told what for.
    #[test]
    fn a_job_waiting_for_memory_holds_newer_jobs_back_while_running_jobs_can_free_it() {
        let mut ci = job("w-ci", "web", 2, "waiting");
        ci.class = "ci".into();
        ci.memory_need_mib = class_memory_mib("ci");
        ci.short = "ci-run.sh".into();
        ci.queued = stamp(at(-600));
        let mut run = job("r-1", "ops", 2, "granted");
        run.mem_mib = Some(3072);
        let mut q = Queue {
            schema: 1,
            jobs: vec![run, ci, job("w-s1", "api", 2, "waiting")],
        };
        let limits = |free| Limits {
            mem_free_mib: Some(free),
            ..machine(16)
        };
        schedule(
            &mut q,
            limits(2560),
            &no_box_asked,
            &unmeasured,
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "w-ci"), "waiting", "{q:#?}");
        assert_eq!(
            find(&q, "w-ci").reason,
            "memory: needs ~4 GB, 2.5 GB free; it has waited over 10m, so newer jobs wait until \
             running jobs free it"
        );
        assert!(find(&q, "w-ci").memory_hold, "{q:#?}");
        assert_eq!(state_of(&q, "w-s1"), "waiting", "{q:#?}");
        assert_eq!(
            find(&q, "w-s1").reason,
            "held back for web-w-ci's ci-run.sh, which has waited over 10m for ~4 GB of memory"
        );

        // The running job ends and gives its memory back; another small job has arrived.
        q.jobs[0].state = "done".into();
        q.jobs.push(job("w-s2", "api", 2, "waiting"));
        schedule(
            &mut q,
            limits(5632),
            &no_box_asked,
            &unmeasured,
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "w-ci"), "granted", "{q:#?}");
        assert_eq!(state_of(&q, "w-s1"), "waiting", "{q:#?}");
        assert_eq!(find(&q, "w-s1").reason, "memory: needs ~2 GB, 1.5 GB free");
    }

    /// **A job that would not fit even if every running job ended holds nothing back, however
    /// long it has waited, and says why** (the memory guard, SKEIN-1570). 3 GB free and 0.5 GB
    /// held by running jobs: what else is in use is the boxes' own, which no job ending gives
    /// back, so the `ci` job (4 GB), queued an hour ago, cannot fit, and the 2 GB job behind it
    /// starts.
    ///
    /// What would make it fail: the guard gone, so any memory-refused job that has waited long
    /// holds the jobs behind it (`w-s1` waits, held back for the `ci` job), or the reason not
    /// saying it cannot fit and holds nothing back.
    #[test]
    fn a_job_that_cannot_fit_in_memory_holds_nothing_back_and_says_why() {
        let mut ci = job("w-ci", "web", 2, "waiting");
        ci.class = "ci".into();
        ci.memory_need_mib = class_memory_mib("ci");
        ci.queued = stamp(at(-3600));
        let mut run = job("r-1", "ops", 2, "granted");
        run.mem_mib = Some(512);
        // Holding all it was promised, so none of the 3 GB free is still owed to it
        // ([`Job::memory_promised`]).
        run.memory_need_mib = 512;
        let mut q = Queue {
            schema: 1,
            jobs: vec![run, ci, job("w-s1", "api", 2, "waiting")],
        };
        let limits = Limits {
            mem_free_mib: Some(3072),
            ..machine(16)
        };
        schedule(
            &mut q,
            limits,
            &no_box_asked,
            &unmeasured,
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "w-ci"), "waiting", "{q:#?}");
        assert_eq!(state_of(&q, "w-s1"), "granted", "{q:#?}");
        assert_eq!(
            find(&q, "w-ci").reason,
            "memory: needs ~4 GB, 3 GB free and 0.5 GB held by running jobs: it cannot fit while \
             the boxes use what they do now, so it holds nothing back"
        );
        assert!(!find(&q, "w-ci").memory_hold, "{q:#?}");
    }

    /// **A job refused for memory lets newer jobs pass until it has waited [`MEMORY_HOLD_AFTER`],
    /// then goes first and holds them back, even a repo's that holds fewer cores, until running
    /// jobs free what it needs** (SKEIN-1570: aging, never a priority a box can ask for). The
    /// report it fixes: a `ci` run waited hours while short builds kept starting.
    ///
    /// `web` runs a 4-core job holding 4 GB; its `ci` job needs 6 GB. At 0 s, 5 GB free: `api`'s
    /// 1 GB job, of a repo holding no cores, goes first and starts, and the `ci` job waits without
    /// holding anything. At 600 s, with 4 GB free, another `api` job arrives, and `api` now holds
    /// fewer cores than `web`, so by the repo rule alone it would go first and fit; the `ci` job
    /// has waited ten minutes, so it goes first instead (second in the new job's view) and the new
    /// job waits behind it, told which job it waits for and why. At 700 s the first `api` job has
    /// ended and 7 GB are free: the `ci` job, which now fits, still goes before the newer job,
    /// which would otherwise take 1 GB of it first and leave the `ci` job short again, and starts.
    ///
    /// What would make it fail: no threshold, so it holds at once (the `ci` job's first reason
    /// says it holds newer jobs back); the hold not ranking it first (`w-s2` is granted at 600 s,
    /// and the view puts it first); the job behind it not told what for; or the hold dropped on
    /// the pass its memory frees (the sabotage that ran first, by accident: `w-s2` takes the
    /// memory at 700 s and the `ci` job waits on).
    #[test]
    fn a_job_waiting_long_for_memory_goes_before_newer_jobs_of_a_repo_holding_fewer_cores() {
        let mut run = job("r-web", "web", 4, "granted");
        run.mem_mib = Some(4096);
        let mut ci = job("w-ci", "web", 2, "waiting");
        ci.short = "ci-run.sh".into();
        ci.memory_need_mib = 6144;
        ci.queued = stamp(at(0));
        let small = |id: &str, secs: i64| {
            let mut j = job(id, "api", 2, "waiting");
            j.memory_need_mib = 1024;
            j.queued = stamp(at(secs));
            j
        };
        let mut q = Queue {
            schema: 1,
            jobs: vec![run, ci, small("w-s1", 0)],
        };
        let limits = |free| Limits {
            mem_free_mib: Some(free),
            ..machine(16)
        };
        let pass = |q: &mut Queue, free: u64, secs: i64| {
            schedule(
                q,
                limits(free),
                &no_box_asked,
                &unmeasured,
                &none_idle,
                None,
                at(secs),
            )
        };

        pass(&mut q, 5120, 0);
        assert_eq!(state_of(&q, "w-s1"), "granted", "{q:#?}");
        assert_eq!(state_of(&q, "w-ci"), "waiting", "{q:#?}");
        assert_eq!(find(&q, "w-ci").reason, "memory: needs ~6 GB, 4 GB free");
        assert!(!find(&q, "w-ci").memory_hold, "{q:#?}");

        q.jobs[2].mem_mib = Some(1024);
        q.jobs.push(small("w-s2", 600));
        let pool = pass(&mut q, 4096, 600);
        assert_eq!(state_of(&q, "w-s2"), "waiting", "{q:#?}");
        assert_eq!(
            find(&q, "w-s2").reason,
            "held back for web-w-ci's ci-run.sh, which has waited over 10m for ~6 GB of memory"
        );
        assert_eq!(
            find(&q, "w-ci").reason,
            "memory: needs ~6 GB, 4 GB free; it has waited over 10m, so newer jobs wait until \
             running jobs free it"
        );
        let v = view_for(&q, "api-w-s2", pool, at(600));
        assert_eq!(v.jobs[0].position, Some(2), "{v:#?}");
        assert_eq!(v.ahead.len(), 1, "{v:#?}");
        assert_eq!(v.ahead[0].id, "w-ci");

        q.jobs[2].state = "done".into();
        pass(&mut q, 7168, 700);
        assert_eq!(state_of(&q, "w-ci"), "granted", "{q:#?}");
        assert!(!find(&q, "w-ci").memory_hold, "{q:#?}");
    }

    /// **Two ticks inside one memory reading do not grant the same memory twice** (SKEIN-1572).
    /// 5 GB free: a 2 GB job starts. The next tick reads the same 5 GB, which does not have that
    /// job in it yet, so a 4 GB job waits on the 3 GB left. A fresh reading counts the running job
    /// itself, so it is not taken off a second time: 6 GB read, the 4 GB job starts.
    ///
    /// What would make it fail: the jobs granted since the reading not taken off it (the sabotage
    /// that was run: `w-big` is granted on the second pass in memory the first already gave), or
    /// taken off a fresh reading too (`w-big` waits on the third).
    #[test]
    fn two_ticks_inside_one_memory_reading_do_not_grant_the_same_memory_twice() {
        let mut q = Queue {
            schema: 1,
            jobs: vec![job("w-a", "web", 2, "waiting")],
        };
        let limits = |free| Limits {
            mem_free_mib: Some(free),
            ..machine(16)
        };
        schedule(
            &mut q,
            limits(5120),
            &no_box_asked,
            &unmeasured,
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "w-a"), "granted", "{q:#?}");
        q.jobs[0].mem_mib = Some(2048);
        let mut big = job("w-big", "api", 2, "waiting");
        big.memory_need_mib = 4096;
        q.jobs.push(big);
        schedule(
            &mut q,
            limits(5120),
            &no_box_asked,
            &unmeasured,
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "w-big"), "waiting", "{q:#?}");
        assert_eq!(find(&q, "w-big").reason, "memory: needs ~4 GB, 3 GB free");
        schedule(
            &mut q,
            limits(6144),
            &no_box_asked,
            &unmeasured,
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "w-big"), "granted", "{q:#?}");
    }

    /// **A job whose wrapper waits for its own box's lock is in the queue but not granted, holds
    /// nothing back, and is granted once its file no longer says so** (SKEIN-1608).
    ///
    /// What would make it fail: the schedule granting it anyway (the sabotage that was run: the
    /// `box_lock` check taken out, and `j-l` is granted cores its wrapper cannot use), the flag
    /// not read from the request, it holding the job after it back, or the flag not followed when
    /// the wrapper files the job again (it waits on for ever).
    #[test]
    fn a_job_behind_its_own_boxs_lock_waits_without_holding_anything_back() {
        let f = Fleet::new(&["web-main"]);
        f.submit(
            "web-main",
            "j-l",
            961,
            serde_json::json!({"cores": 2, "box_lock": true}),
        );
        f.submit("web-main", "j-n", 962, serde_json::json!({"cores": 2}));
        let q = f.tick(0, machine(4), &[]);
        assert_eq!(state_of(&q, "j-l"), "waiting", "{q:#?}");
        assert_eq!(find(&q, "j-l").reason, BEHIND_OWN_BOX, "{q:#?}");
        assert_eq!(state_of(&q, "j-n"), "granted", "{q:#?}");

        f.submit("web-main", "j-l", 961, serde_json::json!({"cores": 2}));
        let q = f.tick(2, machine(4), &[]);
        assert_eq!(state_of(&q, "j-l"), "granted", "{q:#?}");
    }

    /// **No job starts in a box that has notice of a restart, here or on another machine; it holds
    /// nothing else back, and starts once the restart is called off** (SKEIN-1428).
    ///
    /// What would make it fail: the schedule or `remote::to_send` not asking, the notice read from
    /// another box's state, the job holding the other box's back, or the flag kept once the notice
    /// is gone.
    #[test]
    fn no_job_starts_in_a_box_about_to_restart() {
        let f = Fleet::new(&["web-main", "api"]);
        let state = f.places.states.join("web-main");
        let notice = crate::state::boxes::notice_in(&state);
        std::fs::create_dir_all(notice.parent().unwrap()).unwrap();
        std::fs::write(&notice, r#"{"id":"restart-r1","text":"t"}"#).unwrap();
        f.submit("web-main", "j-r", 961, serde_json::json!({"cores": 2}));
        f.submit(
            "web-main",
            "j-far",
            962,
            serde_json::json!({"cores": 2, "on": "mini-01"}),
        );
        f.submit("api", "j-n", 963, serde_json::json!({"cores": 2}));
        let q = f.tick(0, machine(4), &[]);
        assert_eq!(state_of(&q, "j-r"), "waiting", "{q:#?}");
        assert_eq!(find(&q, "j-r").reason, BOX_RESTARTS, "{q:#?}");
        assert_eq!(state_of(&q, "j-n"), "granted", "{q:#?}");
        assert!(remote::to_send(&q).is_empty(), "{q:#?}");

        std::fs::remove_file(&notice).unwrap();
        let q = f.tick(2, machine(4), &[]);
        assert_eq!(state_of(&q, "j-r"), "granted", "{q:#?}");
        assert_eq!(remote::to_send(&q).len(), 1);
    }

    /// **A box with a job waiting is shown every running job, the most cores first, and roughly
    /// when its job starts** (SKEIN-1608).
    ///
    /// Six cores, none free. `ops`' job holds 4 and usually runs 10 minutes, `api`'s holds 2 and
    /// usually runs 2; both started a minute ago. `web`'s job needs 4: `api`'s ending in a minute
    /// frees 2, not enough, and `ops`' ending in 9 frees the rest, so it starts in about 540 s. Its
    /// second job waits on memory, which no end of a running job is guessed for. A box with
    /// nothing waiting is shown no running jobs.
    ///
    /// What would make it fail: the first end that frees anything taken for the start (the
    /// sabotage that was run: the loop returning at the first end, and the guess is 60), the
    /// running time not taken off the usual one (600), the jobs ahead or the cores free left out of
    /// what it needs, a guess for a job waiting on memory, or the holders unordered.
    #[test]
    fn a_waiting_box_is_shown_who_holds_the_cores_and_roughly_when_it_starts() {
        let mut r1 = job("r1", "ops", 4, "granted");
        r1.granted = stamp(at(0));
        r1.expect_secs = Some(600);
        r1.short = "cargo test".into();
        let mut r2 = job("r2", "api", 2, "granted");
        r2.granted = stamp(at(0));
        r2.expect_secs = Some(120);
        r2.short = "make".into();
        let mut w = job("w", "web", 4, "waiting");
        w.min = 4;
        w.reason = "waiting for 4 cores (0 free)".into();
        let mut w2 = job("w2", "web", 2, "waiting");
        w2.box_name = "web-w".into();
        w2.reason = "memory: needs ~2 GB, 1 GB free".into();
        let q = Queue {
            schema: 1,
            jobs: vec![r2, r1, w, w2],
        };
        let pool = Pool {
            cores: 6,
            granted: 6,
            free: 0,
            lent: 0,
        };
        let v = view_for(&q, "web-w", pool, at(60));
        let held: Vec<(&str, &str, u32, i64, Option<i64>)> = v
            .holders
            .iter()
            .map(|h| {
                (
                    h.box_name.as_str(),
                    h.command.as_str(),
                    h.cores,
                    h.secs,
                    h.expect_secs,
                )
            })
            .collect();
        assert_eq!(
            held,
            vec![
                ("ops-r1", "cargo test", 4, 60, Some(600)),
                ("api-r2", "make", 2, 60, Some(120))
            ]
        );
        let start = |id: &str| v.jobs.iter().find(|j| j.id == id).unwrap().start_secs;
        assert_eq!(start("w"), Some(540), "{v:#?}");
        assert_eq!(start("w2"), None, "{v:#?}");
        assert!(view_for(&q, "ops-r1", pool, at(60)).holders.is_empty());
    }

    /// **The cockpit's list says roughly when each waiting job starts and when each running one
    /// usually ends, and lists what finished in the last hour on its own** (SKEIN-1594).
    ///
    /// The fleet of the test above: `web`'s job starts in about 540 s, its memory-bound one has no
    /// guess. Two jobs ended, 30 s and 300 s ago; they come most recent first, with how long each
    /// ran and what it used, and are never rows of `jobs`, whose readers take every row as waiting
    /// or running.
    ///
    /// What would make it fail: the rough start not carried (or carried for the wrong row, the
    /// position taken from 0), a running job's usual run missing, the finished jobs left out, put
    /// among `jobs`, or unordered.
    #[test]
    fn the_cockpits_list_says_when_waiting_jobs_start_and_what_finished() {
        let mut r1 = job("r1", "ops", 4, "granted");
        r1.granted = stamp(at(0));
        r1.expect_secs = Some(600);
        let mut r2 = job("r2", "api", 2, "granted");
        r2.granted = stamp(at(0));
        r2.expect_secs = Some(120);
        let mut w = job("w", "web", 4, "waiting");
        w.min = 4;
        w.queued = stamp(at(10));
        w.reason = "waiting for 4 cores (0 free)".into();
        let mut w2 = job("w2", "web", 2, "waiting");
        w2.queued = stamp(at(20));
        w2.reason = "memory: needs ~2 GB, 1 GB free".into();
        let mut old = job("old", "ops", 2, "done");
        old.queued = stamp(at(-400));
        old.granted = stamp(at(-390));
        old.ended = stamp(at(-240));
        old.used = Some(Usage {
            avg_cores: 1.5,
            peak_mem_mib: Some(2048),
            secs: 150,
            peak_cores: None,
        });
        let mut new = job("new", "api", 1, "stopped");
        new.queued = stamp(at(0));
        new.ended = stamp(at(30));
        let q = Queue {
            schema: 1,
            jobs: vec![old, r2, r1, w, w2, new],
        };
        let pool = Pool {
            cores: 6,
            granted: 6,
            free: 0,
            lent: 0,
        };
        let v = fleet_view(
            &q,
            pool,
            at(60),
            &cgroup::Rates::default(),
            &machine::Busy::default(),
        );
        let row = |id: &str| v.jobs.iter().find(|j| j.id == id).unwrap();
        assert_eq!(row("w").start_secs, Some(540), "{v:#?}");
        assert_eq!(row("w2").start_secs, None, "{v:#?}");
        assert_eq!(row("r1").expect_secs, Some(600));
        assert_eq!(row("r1").start_secs, None);
        assert!(v.jobs.iter().all(|j| j.ended_secs.is_none()), "{v:#?}");
        let done: Vec<(&str, Option<i64>, i64)> = v
            .finished
            .iter()
            .map(|j| (j.id.as_str(), j.ended_secs, j.secs))
            .collect();
        assert_eq!(
            done,
            vec![("new", Some(30), 30), ("old", Some(300), 150)],
            "the most recent first, each with how long it ran, or waited when it never ran"
        );
        assert_eq!(v.finished[1].used.map(|u| u.avg_cores), Some(1.5));
    }

    /// **Another box is shown a command in two words, never its argv.**
    ///
    /// What would make it fail: the whole argv shown (a path, a token), a flag or a `KEY=value`
    /// taken as the second word, a path kept whole in either word (the sabotage that was run:
    /// `word` returning `w` itself, and `/usr/bin/cargo` is shown), or a job queued before the
    /// short form showing nothing.
    #[test]
    fn a_short_command_is_the_program_and_its_first_plain_argument() {
        let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(short_command(&argv(&["cargo", "test"])), "cargo test");
        assert_eq!(
            short_command(&argv(&[
                "/usr/bin/cargo",
                "-q",
                "--x=1",
                "test",
                "--",
                "secret"
            ])),
            "cargo test"
        );
        assert_eq!(
            short_command(&argv(&[
                "env",
                "TOKEN=abc",
                "/srv/scripts/run.sh",
                "--quiet"
            ])),
            "run.sh"
        );
        assert_eq!(short_command(&argv(&["make", "-j8"])), "make");
        assert_eq!(short_command(&argv(&[])), "");
        assert_eq!(short_command(&argv(&[&"x".repeat(60)])), "x".repeat(40));

        let mut old = job("j-old", "web", 2, "waiting");
        old.box_name = "web-old".into();
        old.command = "/usr/bin/cargo build --release".into();
        let mut mine = job("j-mine", "api", 2, "waiting");
        mine.box_name = "api-main".into();
        let q = Queue {
            schema: 1,
            jobs: vec![old, mine],
        };
        let v = view_for(&q, "api-main", Pool::default(), at(0));
        assert_eq!(v.ahead.len(), 1, "{v:#?}");
        assert_eq!(v.ahead[0].command, "cargo build");
    }

    /// **A command run through a launcher is named by what it launches** (SKEIN-1470): the
    /// history is keyed by this name, and `env corepack` or `bash ci-run.sh` put unrelated
    /// commands in one record and lost the word that tells them apart.
    ///
    /// What would make it fail: the launcher loop removed (every case below names its launcher,
    /// such as `env corepack`), one launcher missing from it (that case names the launcher), a
    /// launcher's flag value or `timeout`'s duration taken as the command (`5 …`, `L …`), a
    /// `bash -c` string taken as a name, or a command of nothing but launchers naming nothing.
    #[test]
    fn a_short_command_skips_the_launchers_in_front_of_it() {
        let short =
            |a: &[&str]| short_command(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            short(&["env", "-u", "HOME", "A=1", "corepack", "pnpm"]),
            "corepack pnpm"
        );
        assert_eq!(
            short(&["/bin/bash", "-e", "ci-run.sh", "s685"]),
            "ci-run.sh s685"
        );
        assert_eq!(short(&["sh", "-o", "pipefail", "x.sh"]), "x.sh");
        assert_eq!(short(&["zsh", "--", "z.sh", "a"]), "z.sh a");
        assert_eq!(short(&["dash", "d.sh"]), "d.sh");
        assert_eq!(short(&["bash", "-ec", "cargo test && rm x"]), "bash -c");
        assert_eq!(short(&["sh", "-s", "arg"]), "sh -s");
        assert_eq!(
            short(&["timeout", "-k", "5", "--signal=INT", "200", "cargo", "test"]),
            "cargo test"
        );
        assert_eq!(short(&["nice", "-n", "19", "make", "all"]), "make all");
        assert_eq!(short(&["nohup", "gentle", "run"]), "gentle run");
        assert_eq!(
            short(&["stdbuf", "-o", "L", "-eL", "tail", "log"]),
            "tail log"
        );
        assert_eq!(
            short(&["/usr/bin/time", "-f", "%e", "cargo", "build"]),
            "cargo build"
        );
        assert_eq!(short(&["ionice", "-c", "3", "rsync", "src"]), "rsync src");
        assert_eq!(
            short(&["env", "A=1", "timeout", "200", "bash", "x.sh", "foo"]),
            "x.sh foo"
        );
        assert_eq!(
            short(&["nohup", "nice", "-n5", "env", "bash", "-c", "secret"]),
            "bash -c"
        );
        // Nothing but launchers: the old rule, from the first word.
        assert_eq!(short(&["timeout", "200"]), "timeout 200");
        assert_eq!(short(&["env", "A=1"]), "env");
    }

    /// **A job with `--min` starts smaller when that is what fits, and never below its min.** Four
    /// cores, three granted: a job asking four with a min of one starts with one. Behind it, with
    /// nothing free, a job with a min of two waits for two.
    ///
    /// What would make it fail: `min` ignored, a job started only with all it asked (the sabotage
    /// that was run: the first job waits for four cores), or `give` taken as `min` rather than
    /// what fits.
    #[test]
    fn a_job_with_a_min_starts_with_fewer_cores_when_that_is_what_fits() {
        let mut flexible = job("w1", "api", 4, "waiting");
        flexible.min = 1;
        let mut firm = job("w2", "ops", 3, "waiting");
        firm.min = 2;
        let mut q = Queue {
            schema: 1,
            jobs: vec![job("r1", "web", 3, "granted"), flexible, firm],
        };
        schedule(
            &mut q,
            machine(4),
            &no_box_asked,
            &unmeasured,
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "w1"), "granted", "{q:#?}");
        assert_eq!(find(&q, "w1").granted_cores, 1, "{q:#?}");
        assert_eq!(state_of(&q, "w2"), "waiting", "{q:#?}");
        assert_eq!(find(&q, "w2").reason, "waiting for 2 cores (0 free)");
    }

    /// **A request file that names no cores is asked for as one naming none, and an ask past the
    /// cap is held to it.** The file has no `cores`, so it asks for the cap, four, and starts with
    /// no fewer than the default two ([`ask_unnamed`]); a box asking for 64 is held to four.
    ///
    /// What would make it fail: [`DEFAULT_CORES`] other than two (the sabotage that was run, before
    /// SKEIN-1522: three, and the old file is granted three; now its `min` reads three), or the ask
    /// not held to
    /// [`Limits::max_cores_per_job`]. (`cores` on [`Request`] is an `Option`, which serde reads as
    /// `None` when absent with or without the attribute, so dropping that one fails nothing.)
    #[test]
    fn an_old_request_without_cores_asks_for_the_default() {
        let f = Fleet::new(&["web-main", "api-main"]);
        std::fs::write(
            f.places.requests.join("web-main/j-old.json"),
            r#"{"id":"j-old","class":"build","argv":["make"],"cwd":"/w","pid":951,"state":"waiting"}"#,
        )
        .unwrap();
        f.live("web-main", 951, true);
        f.submit(
            "api-main",
            "j-greedy",
            952,
            serde_json::json!({"cores": 64}),
        );
        let q = f.tick(0, machine(16), &[]);
        let old = find(&q, "j-old");
        assert_eq!(
            (old.state.as_str(), old.cores, old.min, old.granted_cores),
            ("granted", 4, 2, 4)
        );
        let greedy = find(&q, "j-greedy");
        assert_eq!((greedy.cores, greedy.granted_cores), (4, 4), "{greedy:#?}");
    }

    /// **A job that names no cores is not held to what its command used before: on an idle
    /// machine it is granted every core one job may have, and on a busy one it starts with as few
    /// as that** (SKEIN-1522, reported from three boxes as "no --cores inherited a 1-core cap on
    /// an idle host").
    ///
    /// `cargo test` in `web-main` averaged 0.6 of a core on each of its last three runs, so its
    /// history says one core. Eight idle cores: a `cargo test` naming none must be granted four,
    /// the per-job cap, which is what its tools are told, and must start with no fewer than one.
    /// A second one, filed while the machine reads seven of eight cores busy, starts with the one
    /// core that is idle rather than waiting for four.
    ///
    /// What would make it fail: the learned figure used as the ask, as it was (the sabotage that
    /// was run: `job.cores = learned` in [`ask_unnamed`], and the first job is granted one core on
    /// an idle machine, which its tools are then told, so its next run averages under one again);
    /// or the learned figure not kept as the least it starts with (the second job then waits).
    #[test]
    fn a_job_that_names_no_cores_is_not_trapped_at_what_its_command_used_before() {
        let f = Fleet::new(&["web-main"]);
        let runs: Vec<serde_json::Value> = (0..3)
            .map(|i| {
                serde_json::json!({"ended": format!("2026-10-29T1{i}:00:00Z"), "asked": 1,
                                   "avg_cores": 0.6, "secs": 300})
            })
            .collect();
        let history = serde_json::json!({"schema": 1, "commands": [
            {"repo": "web-main", "command": "cargo test", "runs": runs}]});
        std::fs::create_dir_all(f.places.history().parent().unwrap()).unwrap();
        std::fs::write(f.places.history(), history.to_string()).unwrap();
        f.submit("web-main", "j-1", 951, serde_json::json!({"cores": null}));
        let q = f.tick(0, machine(8), &[]);
        let first = find(&q, "j-1");
        assert_eq!(
            (
                first.state.as_str(),
                first.cores,
                first.min,
                first.granted_cores
            ),
            ("granted", 4, 1, 4),
            "an idle machine held a job that named no cores to its history: {first:#?}"
        );
        assert_eq!(f.view("web-main").jobs[0].granted_cores, 4);

        f.submit("web-main", "j-2", 952, serde_json::json!({"cores": null}));
        let q = f.tick_busy(2, machine(8), &[], Some(7.0));
        let second = find(&q, "j-2");
        assert_eq!(
            (second.state.as_str(), second.min, second.granted_cores),
            ("granted", 1, 1),
            "a job that named no cores waited for more than its command uses: {second:#?}"
        );
    }

    /// **Memory a running job was promised and does not hold yet is not granted again**
    /// (SKEIN-1522). A job is granted against the memory it is expected to need, and a build holds
    /// little of it until its link or its test run.
    ///
    /// `r-1` was granted against an older reading and expected to need 6 GB; it holds 1 GB now.
    /// The reading says 6 GB free, so 5 GB of that is still owed to it. A 2 GB job must wait, and
    /// say that 1 GB is free; once `r-1` holds its whole 6 GB and the reading says 1 GB free, the
    /// same. A job that holds more than it was promised is owed nothing, and a 2 GB job is then
    /// granted from 3 GB free.
    ///
    /// What would make it fail: only jobs granted since the reading counted, as before (the
    /// sabotage that was run: [`Job::memory_promised`] answering 0 for an older job, and the 2 GB
    /// job is granted into memory `r-1` is about to take), or a promise counted again once it is
    /// held (the second case then reads no memory free at all).
    #[test]
    fn memory_a_running_job_was_promised_is_not_granted_again() {
        let mut run = job("r-1", "ops", 2, "granted");
        run.memory_need_mib = 6144;
        run.mem_reading = Some(9999);
        let mut q = Queue {
            schema: 1,
            jobs: vec![run.clone(), job("w-1", "web", 2, "waiting")],
        };
        let free = |mib: u64| Limits {
            mem_free_mib: Some(mib),
            ..machine(16)
        };
        for (held, reading) in [(1024, 6144), (6144, 1024)] {
            q.jobs[0].mem_mib = Some(held);
            schedule(
                &mut q,
                free(reading),
                &no_box_asked,
                &unmeasured,
                &none_idle,
                None,
                at(0),
            );
            assert_eq!(state_of(&q, "w-1"), "waiting", "holding {held}: {q:#?}");
            assert_eq!(find(&q, "w-1").reason, "memory: needs ~2 GB, 1 GB free");
        }
        q.jobs[0].mem_mib = Some(7168);
        schedule(
            &mut q,
            free(3072),
            &no_box_asked,
            &unmeasured,
            &none_idle,
            None,
            at(0),
        );
        assert_eq!(state_of(&q, "w-1"), "granted", "{q:#?}");
    }

    /// **A finished job says whether its command passed or failed, and a job the owner stopped
    /// is never one that failed** (SKEIN-1633).
    ///
    /// Four running jobs. `j-pass` ends `done` with exit 0 and `j-fail` with exit 3; the owner
    /// stops `j-stop`, whose wrapper then writes `done` with 137, as it exits; `j-odd` writes an
    /// exit no shell gives. The queue and the cockpit's list (the file the jobs route serves) keep
    /// 0 and 3, and nothing for the stopped job or the odd one.
    ///
    /// What would make it fail: [`merge`] not keeping the box's `exit` (the `0`/`3` rows read
    /// `None`), [`fleet_view`] not carrying it into `finished`, the stopped job's later `done`
    /// read as its end (it reads 137, a failure), or any number at all taken as a status.
    #[test]
    fn a_finished_job_says_whether_its_command_passed_and_a_stop_is_not_a_failure() {
        let f = Fleet::new(&["web-main"]);
        let ids = [
            ("j-pass", 101),
            ("j-fail", 102),
            ("j-stop", 103),
            ("j-odd", 104),
        ];
        for (id, pid) in ids {
            f.submit("web-main", id, pid, serde_json::json!({"cores": 1}));
        }
        let q = f.tick(0, machine(8), &[]);
        assert!(q.jobs.iter().all(|j| j.state == "granted"), "{q:#?}");

        ask_owner_stop(&f.places, "web-main", "j-stop").unwrap();
        let q = f.tick(2, machine(8), &[]);
        assert_eq!(state_of(&q, "j-stop"), "stopped", "{q:#?}");
        for (id, pid, exit) in [
            ("j-pass", 101, serde_json::json!(0)),
            ("j-fail", 102, serde_json::json!(3)),
            ("j-stop", 103, serde_json::json!(137)),
            ("j-odd", 104, serde_json::json!(-9)),
        ] {
            f.submit(
                "web-main",
                id,
                pid,
                serde_json::json!({"state": "done", "exit": exit}),
            );
        }
        let q = f.tick(4, machine(8), &[]);
        let ended = |id: &str| {
            let j = find(&q, id);
            (j.state.as_str(), j.exit)
        };
        assert_eq!(
            [
                ended("j-pass"),
                ended("j-fail"),
                ended("j-stop"),
                ended("j-odd")
            ],
            [
                ("done", Some(0)),
                ("done", Some(3)),
                ("stopped", None),
                ("done", None),
            ],
            "{q:#?}"
        );
        let list: FleetView = serde_json::from_str(
            &std::fs::read_to_string(fleet_view_path(&f.places)).expect("no list written"),
        )
        .unwrap();
        let exit = |id: &str| list.finished.iter().find(|j| j.id == id).unwrap().exit;
        assert_eq!(
            (
                exit("j-pass"),
                exit("j-fail"),
                exit("j-stop"),
                exit("j-odd")
            ),
            (Some(0), Some(3), None, None),
            "{list:#?}"
        );
        assert!(list.jobs.iter().all(|j| j.exit.is_none()), "{list:#?}");
    }

    // ─────────── the owner's move to the front (SKEIN-1890) ───────────

    /// **The owner's move to the front puts a waiting job before every other in the fleet**: other
    /// boxes', other repos' and a visiting job's, and the scheduler, the box views and the
    /// cockpit's list all say so.
    ///
    /// One core, held by `web-main`'s `j-run`. Waiting, in the order filed: `api-main`'s `j-api`
    /// (first, its repo holds nothing), `web-main`'s `j-web`, and `guest`'s `j-guest`, a visiting
    /// job (last, behind every local one). The owner moves `j-guest` to the front: the line is
    /// `j-guest, j-api, j-web`, `guest`'s view says first, `api-main`'s says second, and the
    /// cockpit's list (`fleet.json`) has `j-guest` first and marked moved. The owner then moves
    /// `j-web`, which goes before `j-guest`, the latest moved first. The ask's files are gone once
    /// read. When the core comes free, `j-web` is granted, and not `j-api`. A move of a running job
    /// is refused.
    ///
    /// What would make it fail, each run as a sabotage: the `take_owner_fronts` call removed from
    /// [`tick`] (`j-api` stays first); [`rank`] without its `fronted` keys (the same); the
    /// `Reverse` on them taken out (`j-guest` stays ahead of `j-web`).
    #[test]
    fn the_owners_move_to_the_front_puts_a_job_before_every_other_in_the_fleet() {
        let f = Fleet::new(&["web-main", "api-main", "guest"]);
        let repos = [
            ("web-main", "web"),
            ("api-main", "api"),
            ("guest", "visiting-ab12cd34-synapse"),
        ];
        let one = Limits {
            oversubscribe: 1.0,
            ..machine(1)
        };
        let line = |q: &Queue| -> Vec<String> {
            waiting_order(q)
                .iter()
                .map(|&i| q.jobs[i].id.clone())
                .collect()
        };
        let position = |b: &str, id: &str| {
            f.view(b)
                .jobs
                .iter()
                .find(|j| j.id == id)
                .and_then(|j| j.position)
        };
        let cockpit = || -> Vec<(String, bool)> {
            let text = std::fs::read_to_string(fleet_view_path(&f.places)).expect("no fleet.json");
            let v: FleetView = serde_json::from_str(&text).unwrap();
            v.jobs
                .iter()
                .filter(|j| j.state == "waiting")
                .map(|j| (j.id.clone(), j.fronted))
                .collect()
        };
        f.submit("web-main", "j-run", 100, serde_json::json!({"cores": 1}));
        assert_eq!(state_of(&f.tick(0, one, &repos), "j-run"), "granted");
        f.submit("api-main", "j-api", 201, serde_json::json!({"cores": 1}));
        f.tick(2, one, &repos);
        f.submit("web-main", "j-web", 101, serde_json::json!({"cores": 1}));
        f.tick(4, one, &repos);
        f.submit("guest", "j-guest", 301, serde_json::json!({"cores": 1}));
        let q = f.tick(6, one, &repos);
        assert_eq!(line(&q), ["j-api", "j-web", "j-guest"], "before any move");

        ask_owner_front(&f.places, "guest", "j-guest").unwrap();
        let q = f.tick(8, one, &repos);
        assert_eq!(
            line(&q),
            ["j-guest", "j-api", "j-web"],
            "after moving j-guest"
        );
        assert_eq!(position("guest", "j-guest"), Some(1));
        assert_eq!(position("api-main", "j-api"), Some(2));
        assert_eq!(
            cockpit(),
            [
                ("j-guest".to_string(), true),
                ("j-api".to_string(), false),
                ("j-web".to_string(), false)
            ]
        );
        assert!(
            !fronts_dir(&f.places).join("guest/j-guest").exists(),
            "a move taken up was left to be taken up again"
        );

        ask_owner_front(&f.places, "web-main", "j-web").unwrap();
        let q = f.tick(10, one, &repos);
        assert_eq!(
            line(&q),
            ["j-web", "j-guest", "j-api"],
            "after moving j-web"
        );
        assert_eq!(position("web-main", "j-web"), Some(1));

        // The core comes free: the job moved last is the one granted.
        f.submit(
            "web-main",
            "j-run",
            100,
            serde_json::json!({"cores": 1, "state": "done"}),
        );
        let q = f.tick(12, one, &repos);
        assert_eq!(state_of(&q, "j-web"), "granted", "{q:#?}");
        assert_eq!(state_of(&q, "j-api"), "waiting", "{q:#?}");
        assert!(ask_owner_front(&f.places, "web-main", "j-web").is_err());
        assert!(ask_owner_front(&f.places, "web-main", "j-none").is_err());
        assert!(ask_owner_front(&f.places, "../etc", "j-api").is_err());
    }

    /// **No box can move its job to the front of the fleet.** The owner's mark is a file under
    /// [`fronts_dir`], on the host beside the queue, and nothing a box writes into its own
    /// drop-box sets it.
    ///
    /// `api-main`'s `j-api` waits ahead of `web-main`'s `j-web`, both of one repo. `web-main` then
    /// writes everything a box could try: `fronted` and `bumped` in its own request, a
    /// `j-web.front` file, a `fronts/web-main/j-web` tree in its drop-box laid out as the owner's,
    /// and a `j-web.bump`, which is its own ask and may only reorder its own jobs. `j-web` is still second, and its
    /// `fronted` is empty. The owner's mark, written the owner's way, then moves it: so the test
    /// is not passing on a move that can never happen.
    ///
    /// What would make it fail: [`take_bumps`] stamping `fronted` as well as `bumped` (the sabotage
    /// that was run: `job.fronted = stamp(now)` added beside `job.bumped`, and `j-web` goes first);
    /// [`fronts_dir`] placed under the drop-boxes (the sabotage that was run: `requests/fronts`, and
    /// the `starts_with` assertion fails).
    #[test]
    fn no_box_can_move_its_job_to_the_front_of_the_fleet() {
        let f = Fleet::new(&["web-main", "api-main"]);
        // One repo, so only first-come orders the two waiting jobs.
        let repos = [("web-main", "web"), ("api-main", "web")];
        let one = Limits {
            oversubscribe: 1.0,
            ..machine(1)
        };
        let line = |q: &Queue| -> Vec<String> {
            waiting_order(q)
                .iter()
                .map(|&i| q.jobs[i].id.clone())
                .collect()
        };
        f.submit("api-main", "j-hold", 200, serde_json::json!({"cores": 1}));
        f.tick(0, one, &repos);
        f.submit("api-main", "j-api", 201, serde_json::json!({"cores": 1}));
        f.tick(2, one, &repos);
        f.submit("web-main", "j-web", 101, serde_json::json!({"cores": 1}));
        let q = f.tick(4, one, &repos);
        assert_eq!(line(&q), ["j-api", "j-web"], "{q:#?}");

        let drop = f.places.requests.join("web-main");
        f.submit(
            "web-main",
            "j-web",
            101,
            serde_json::json!({"cores": 1, "fronted": "2026-10-30T12:00:06Z",
                "bumped": "2026-10-30T12:00:06Z"}),
        );
        std::fs::write(drop.join("j-web.front"), "").unwrap();
        std::fs::write(drop.join("j-web.bump"), "").unwrap();
        std::fs::create_dir_all(drop.join("fronts/web-main")).unwrap();
        std::fs::write(drop.join("fronts/web-main/j-web"), "").unwrap();
        let q = f.tick(6, one, &repos);
        assert_eq!(line(&q), ["j-api", "j-web"], "a box moved itself: {q:#?}");
        let web = q.jobs.iter().find(|j| j.id == "j-web").unwrap();
        assert_eq!(web.fronted, "", "{web:#?}");
        assert!(!fronts_dir(&f.places).starts_with(&f.places.requests));

        ask_owner_front(&f.places, "web-main", "j-web").unwrap();
        let q = f.tick(8, one, &repos);
        assert_eq!(line(&q), ["j-web", "j-api"], "the owner's move: {q:#?}");
    }

    // ─────────── the owner's stop (SKEIN-1422) ───────────

    /// **The owner's stop takes a waiting job out of the queue, and its view says so.**
    ///
    /// One core: `j-run` holds it and `j-wait` waits. The owner stops `j-wait`. On the next tick it
    /// is `stopped`, its view says `stopped`, which is what its wrapper waits on, and the stop's
    /// file is gone. Once `j-run` finishes, `j-wait` is still not granted, and the running job was
    /// never touched.
    ///
    /// What would make it fail: the tick not reading the stops (the sabotage that was run: the
    /// `apply_owner_stops` call removed from `tick`, and `j-wait` reads `waiting`); a stop that
    /// ends the wrong job; or a stopped job read as waiting again on a later tick.
    #[test]
    fn the_owners_stop_takes_a_waiting_job_out_of_the_queue() {
        let f = Fleet::new(&["web-main"]);
        let one = Limits {
            oversubscribe: 1.0,
            ..machine(1)
        };
        f.submit("web-main", "j-run", 101, serde_json::json!({"cores": 1}));
        f.tick(0, one, &[]);
        f.submit("web-main", "j-wait", 102, serde_json::json!({"cores": 1}));
        let q = f.tick(2, one, &[]);
        assert_eq!(
            (state_of(&q, "j-run"), state_of(&q, "j-wait")),
            ("granted", "waiting")
        );

        ask_owner_stop(&f.places, "web-main", "j-wait").unwrap();
        assert!(stops_dir(&f.places).join("web-main/j-wait").exists());
        let q = f.tick(4, one, &[]);
        assert_eq!(state_of(&q, "j-wait"), "stopped", "{q:#?}");
        assert_eq!(state_of(&q, "j-run"), "granted", "{q:#?}");
        let wait = q.jobs.iter().find(|j| j.id == "j-wait").unwrap();
        assert_eq!(wait.reason, STOPPED_BY_OWNER);
        let view = f.view("web-main");
        let seen = view.jobs.iter().find(|j| j.id == "j-wait").unwrap();
        assert_eq!(seen.state, "stopped", "{view:#?}");
        assert!(
            !stops_dir(&f.places).join("web-main/j-wait").exists(),
            "a stop that was done was left to be done again"
        );

        f.submit(
            "web-main",
            "j-run",
            101,
            serde_json::json!({"state": "done"}),
        );
        let q = f.tick(6, one, &[]);
        assert_eq!(state_of(&q, "j-wait"), "stopped", "{q:#?}");
        // And it cannot be stopped twice: it is not waiting or running any more.
        assert!(ask_owner_stop(&f.places, "web-main", "j-wait").is_err());
        assert!(ask_owner_stop(&f.places, "web-main", "j-none").is_err());
        assert!(ask_owner_stop(&f.places, "../etc", "j-wait").is_err());
    }

    /// **The owner's stop is host state: a box that writes `stopped` into its own file stops
    /// nothing, and a box cannot stop another box's job by naming it.**
    ///
    /// `web-main` has a job waiting; `api-main` files a request with the same id, marked
    /// `cancelled` and then `stopped`, in its own drop-box; and `web-main`'s own file says
    /// `stopped`. None of it is the owner's stop: `web-main`'s job is still waiting, and nothing
    /// reads `stopped`. A box's own `cancelled`, written by the box that filed the job, still ends
    /// it, as it always did.
    ///
    /// What would make it fail: [`merge`] reading a box's `stopped` as an end (the sabotage that was
    /// run: `Some("stopped") => Some("stopped")` added to its match, and `j-1` reads `stopped`), or
    /// a request matched by id alone rather than by the drop-box it is in (the sabotage that was
    /// run: the lookup taking the first box with that id, and `api-main`'s `cancelled` ends
    /// `web-main`'s job).
    #[test]
    fn no_box_can_stop_another_boxs_job_or_stand_in_for_the_owner() {
        let f = Fleet::new(&["web-main", "api-main"]);
        let none_free = Limits {
            oversubscribe: 1.0,
            ..machine(1)
        };
        f.submit("web-main", "j-hold", 99, serde_json::json!({"cores": 1}));
        f.tick(0, none_free, &[]);
        f.submit("web-main", "j-1", 101, serde_json::json!({"cores": 1}));
        f.tick(2, none_free, &[]);
        f.submit(
            "api-main",
            "j-1",
            201,
            serde_json::json!({"state": "cancelled"}),
        );
        let q = f.tick(4, none_free, &[]);
        let theirs = q
            .jobs
            .iter()
            .find(|j| j.box_name == "web-main" && j.id == "j-1")
            .unwrap();
        assert_eq!(theirs.state, "waiting", "{q:#?}");

        f.submit(
            "api-main",
            "j-1",
            201,
            serde_json::json!({"state": "stopped"}),
        );
        f.submit(
            "web-main",
            "j-1",
            101,
            serde_json::json!({"state": "stopped"}),
        );
        let q = f.tick(6, none_free, &[]);
        assert!(
            q.jobs.iter().all(|j| j.state != "stopped"),
            "a box's file stood in for the owner's stop: {q:#?}"
        );

        f.submit(
            "web-main",
            "j-1",
            101,
            serde_json::json!({"state": "cancelled"}),
        );
        let q = f.tick(8, none_free, &[]);
        let theirs = q
            .jobs
            .iter()
            .find(|j| j.box_name == "web-main" && j.id == "j-1")
            .unwrap();
        assert_eq!(
            theirs.state, "cancelled",
            "a box could not stop its own job: {q:#?}"
        );
    }

    /// **The owner's stop names a box as well as a job: of two boxes' jobs with the same id, only
    /// the one stopped ends.**
    ///
    /// A job id is the box's own choice, so two boxes can file the same one. `web-main` and
    /// `api-main` each have `j-same` waiting behind a job that holds the one core. The owner stops
    /// `web-main`'s; `api-main`'s still waits, and is the one granted when the core is freed.
    ///
    /// What would make it fail: a stop matched by id alone (the sabotage that was run, by the
    /// coordinator: `stops.iter().any(|(_, i)| i == &job.id)` in `apply_owner_stops`, and
    /// `api-main`'s `j-same` reads `stopped` too).
    #[test]
    fn the_owners_stop_of_one_boxs_job_leaves_another_boxs_job_of_the_same_id() {
        let f = Fleet::new(&["web-main", "api-main"]);
        let one = Limits {
            oversubscribe: 1.0,
            ..machine(1)
        };
        f.submit("web-main", "j-hold", 100, serde_json::json!({"cores": 1}));
        f.tick(0, one, &[]);
        f.submit("web-main", "j-same", 101, serde_json::json!({"cores": 1}));
        f.submit("api-main", "j-same", 201, serde_json::json!({"cores": 1}));
        f.tick(2, one, &[]);
        let state = |q: &Queue, b: &str| -> String {
            q.jobs
                .iter()
                .find(|j| j.box_name == b && j.id == "j-same")
                .map(|j| j.state.clone())
                .unwrap_or_else(|| "absent".into())
        };

        ask_owner_stop(&f.places, "web-main", "j-same").unwrap();
        let q = f.tick(4, one, &[]);
        assert_eq!(
            (state(&q, "web-main"), state(&q, "api-main")),
            ("stopped".to_string(), "waiting".to_string()),
            "{q:#?}"
        );
        f.submit(
            "web-main",
            "j-hold",
            100,
            serde_json::json!({"state": "done"}),
        );
        let q = f.tick(6, one, &[]);
        assert_eq!(state(&q, "api-main"), "granted", "{q:#?}");
    }

    /// **The cockpit's list has every waiting and running job in the fleet, running ones first and
    /// waiting ones in the order they go, and the cores.**
    ///
    /// What would make it fail: a box's jobs left out (the list is the whole fleet's), an ended job
    /// listed, waiting ones out of their order, or the pool not the one the tick left.
    #[test]
    fn the_cockpits_list_has_every_active_job_and_the_pool() {
        let f = Fleet::new(&["web-main", "api-main"]);
        let two = Limits {
            oversubscribe: 1.0,
            ..machine(2)
        };
        f.submit("web-main", "j-a", 101, serde_json::json!({"cores": 2}));
        f.tick(0, two, &[("web-main", "web"), ("api-main", "api")]);
        f.submit("web-main", "j-b", 102, serde_json::json!({"cores": 1}));
        f.tick(2, two, &[("web-main", "web"), ("api-main", "api")]);
        f.submit("api-main", "j-c", 201, serde_json::json!({"cores": 1}));
        f.submit(
            "api-main",
            "j-x",
            202,
            serde_json::json!({"state": "waiting"}),
        );
        f.tick(4, two, &[("web-main", "web"), ("api-main", "api")]);
        f.submit(
            "api-main",
            "j-x",
            202,
            serde_json::json!({"state": "cancelled"}),
        );
        f.tick(10, two, &[("web-main", "web"), ("api-main", "api")]);
        let list: FleetView = serde_json::from_str(
            &std::fs::read_to_string(fleet_view_path(&f.places)).expect("no list written"),
        )
        .unwrap();
        let rows: Vec<(&str, &str, &str, Option<usize>)> = list
            .jobs
            .iter()
            .map(|j| {
                (
                    j.box_name.as_str(),
                    j.id.as_str(),
                    j.state.as_str(),
                    j.position,
                )
            })
            .collect();
        // `api` holds no cores, so its job goes before `web`'s second.
        assert_eq!(
            rows,
            [
                ("web-main", "j-a", "granted", None),
                ("api-main", "j-c", "waiting", Some(1)),
                ("web-main", "j-b", "waiting", Some(2)),
            ],
            "{list:#?}"
        );
        assert_eq!((list.cores, list.granted, list.free), (2, 2, 0));
        let a = &list.jobs[0];
        assert_eq!(
            (a.repo.as_str(), a.short.as_str(), a.secs),
            ("web", "cargo test", 10)
        );
        assert_eq!(list.jobs[1].secs, 6);
        assert!(!list.jobs[1].reason.is_empty(), "{list:#?}");
        // No history for the command, so the class default the tick set as its need.
        assert_eq!(list.jobs[1].mem_mib, class_memory_mib("test"));
    }

    /// **Without a job cgroup, the owner's stop kills every process under the wrapper, and not the
    /// wrapper; and it kills nothing under a pid it cannot confirm is that box's wrapper.**
    ///
    /// Real processes: a stand-in wrapper, a shell script named `skein-job` run with
    /// `SKEIN_BOX=web-main`, which starts a `sleep` as its child and another as its grandchild,
    /// under a subshell, each writing its own pid. The box has no cgroup (the cgroup root does not
    /// exist), so the queue knows the pid only by `/proc`. After the stop both `sleep`s are gone and
    /// the wrapper ends by itself, with no signal, because its `wait` returned. The same shape run
    /// with `SKEIN_BOX=api-main`, a pid another box could have named as its own, is refused, and its
    /// `sleep`s run on. The pids are the script's own word, not [`descendants`]', so a walk that
    /// misses one cannot also miss it in the assertion.
    ///
    /// What would make it fail: the fallback killing the wrapper too (it ends by a signal), or not
    /// reaching the grandchild (the sabotage that was run: `descendants` not walking past the
    /// wrapper's own children, and the subshell's `sleep` is reparented and survives); or the
    /// identity check dropped (the sabotage that was run: `|| true` after it, and the other box's
    /// `sleep`s are killed).
    #[cfg(target_os = "linux")]
    #[test]
    fn without_a_job_cgroup_the_owners_stop_kills_what_is_under_the_wrapper() {
        use std::os::unix::process::ExitStatusExt;
        let dir = crate::testutil::tempdir();
        let root: &Path = dir.as_ref();
        let script = root.join("skein-job");
        // A child and a grandchild, each writing its own pid: the `; :` keeps the subshell from
        // exec'ing its `sleep`, so the second `sleep` really is a grandchild.
        std::fs::write(
            &script,
            "sleep 300 & echo $! >> \"$1\"; ( sleep 300 & echo $! >> \"$1\"; wait; : ) & wait\n",
        )
        .unwrap();
        let start = |box_name: &str, pids: &Path| {
            let mut child = std::process::Command::new("sh")
                .arg(&script)
                .arg(pids)
                .env("SKEIN_BOX", box_name)
                .spawn()
                .unwrap();
            for _ in 0..200 {
                let got: Vec<u32> = std::fs::read_to_string(pids)
                    .unwrap_or_default()
                    .lines()
                    .filter_map(|l| l.trim().parse().ok())
                    .collect();
                if got.len() == 2 {
                    return (child, got);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = child.kill();
            let _ = child.wait();
            panic!("the stand-in wrapper never started its sleeps");
        };
        let alive = |p: &u32| {
            std::fs::read_to_string(format!("/proc/{p}/stat")).is_ok_and(|s| !s.contains(") Z "))
        };
        let cgroups = root.join("no-cgroups");

        let (mut other, theirs) = start("api-main", &root.join("theirs"));
        let refused = kill_under(
            Path::new("/proc"),
            &cgroups,
            "web-main",
            "j1",
            other.id(),
            None,
        );
        let survived: Vec<bool> = theirs.iter().map(alive).collect();
        for p in &theirs {
            kill_pid(*p);
        }
        let _ = other.wait();
        assert!(refused.is_err(), "{refused:?}");
        assert_eq!(
            survived,
            [true, true],
            "another box's processes were killed"
        );

        let (mut wrapper, kids) = start("web-main", &root.join("ours"));
        let stopped = kill_under(
            Path::new("/proc"),
            &cgroups,
            "web-main",
            "j1",
            wrapper.id(),
            None,
        );
        std::thread::sleep(Duration::from_millis(100));
        let survived: Vec<u32> = kids.iter().copied().filter(|p| alive(p)).collect();
        for p in &kids {
            kill_pid(*p);
        }
        let status = wrapper.wait().unwrap();
        stopped.unwrap();
        assert_eq!(survived, Vec::<u32>::new(), "these survived the stop");
        assert_eq!(
            status.signal(),
            None,
            "the wrapper was killed with its command"
        );
    }

    /// **A pid used again is not the job's wrapper**: the process that has it now does
    /// not hold the job's grant, a request its dead wrapper left is not queued for it, and the
    /// owner's stop kills nothing under it.
    ///
    /// Real processes, and the pid used again is made by recording another start for a wrapper that
    /// runs: a stand-in `skein-job` of box `web-main` with a `sleep` under it, which is all that
    /// confirms a wrapper but its start. With its own start, the same request is queued and the
    /// same stop kills the `sleep`.
    ///
    /// What would make it fail: any of the three asking only for the pid ([`still_the_same`]
    /// answering true, which is the sabotage that was run).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_that_has_a_dead_wrappers_pid_is_not_taken_for_it() {
        let dir = crate::testutil::tempdir();
        let root: &Path = dir.as_ref();
        let places = Places {
            requests: root.join("requests"),
            states: root.join("states"),
            queue: crate::state::home::jobs_queue(root),
            cgroups: root.join("no-cgroups"),
        };
        let script = root.join("skein-job");
        std::fs::write(&script, "sleep 300 & echo $! > \"$1\"; wait\n").unwrap();
        let kid_file = root.join("kid");
        let mut wrapper = std::process::Command::new("sh")
            .arg(&script)
            .arg(&kid_file)
            .env("SKEIN_BOX", "web-main")
            .env_remove("SKEIN_JOB_ID")
            .spawn()
            .unwrap();
        let mut kid = None;
        for _ in 0..200 {
            kid = std::fs::read_to_string(&kid_file)
                .ok()
                .and_then(|t| t.trim().parse::<u32>().ok());
            if kid.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let pid = wrapper.id();
        let its_start = started_at(pid);
        let another = its_start.map(|s| s - 1);

        let request = |id: &str, started: Option<u64>| {
            let drop = places.requests.join("web-main");
            std::fs::create_dir_all(&drop).unwrap();
            let body = serde_json::json!({"id": id, "argv": ["true"], "cwd": "/", "pid": pid,
                                          "started": started, "state": "waiting", "cores": 1});
            std::fs::write(drop.join(format!("{id}.json")), body.to_string()).unwrap();
        };
        request("held", another);
        request("left", another);
        request("live", its_start);
        let held = Job {
            id: "held".into(),
            box_name: "web-main".into(),
            pid,
            started: another,
            state: "granted".into(),
            cores: 1,
            granted_cores: 1,
            ..Job::default()
        };
        let queue = Queue {
            jobs: vec![held],
            ..Queue::default()
        };
        write_json(&places.queue, &queue).unwrap();
        let queue = tick(
            &places,
            Limits {
                cores: 4,
                max_cores_per_job: 4,
                oversubscribe: 1.0,
                mem_free_mib: None,
            },
            &|b| b.to_string(),
            Utc::now(),
            &mut cgroup::Rates::default(),
            &machine::Busy::default(),
        );
        let stop = |started| {
            kill_under(
                Path::new("/proc"),
                &places.cgroups,
                "web-main",
                "held",
                pid,
                started,
            )
        };
        let runs = |p: u32| {
            std::fs::read_to_string(format!("/proc/{p}/stat")).is_ok_and(|s| !s.contains(") Z "))
        };
        let refused = stop(another);
        let survived = kid.is_some_and(runs);
        let stopped = stop(its_start);
        std::thread::sleep(Duration::from_millis(100));
        let killed = kid.is_some_and(|k| !runs(k));
        if let Some(k) = kid.filter(|&k| runs(k)) {
            kill_pid(k);
        }
        let _ = wrapper.wait();

        let states: BTreeMap<String, String> = queue
            .unwrap()
            .jobs
            .into_iter()
            .map(|j| (j.id, j.state))
            .collect();
        let want = [("held", "gone"), ("live", "granted")];
        assert_eq!(
            states,
            want.map(|(id, s)| (id.to_string(), s.to_string())).into()
        );
        assert!(refused.is_err() && survived, "{refused:?}, {survived}");
        assert!(stopped.is_ok() && killed, "{stopped:?}, {killed}");
    }

    /// **Without a job cgroup, the owner's stop also kills what the job sent away with `setsid`,
    /// and nothing of the same name in another box or another job** (SKEIN-1443).
    ///
    /// Real processes again. Each stand-in wrapper is a script named `skein-job`, run with
    /// `SKEIN_BOX` set as the launcher sets it, which gives its command `SKEIN_JOB_ID` as the real
    /// wrapper does, and that command starts a `setsid -f` child: forked off, reparented away from
    /// the wrapper, in a session and process group of its own, writing its own pid. Three of them:
    /// web-main's job (the one stopped), api-main's job of the same id, and web-main's other job.
    /// And a fourth, of web-main and the same id, under another wrapper, which `SKEIN_JOB_PID` tells
    /// apart. After the stop the first `setsid` child is gone and the other three run on.
    ///
    /// What would make it fail: the fallback walking parent links alone, as it did (the sabotage
    /// that was run: [`marked`] answering nothing, and web-main's `setsid` child survives); or
    /// matching on the job id without the box, or the box without the job id (api-main's or the
    /// other job's child is killed).
    ///
    /// Each wrapper runs in a process group of its own, and the test kills the whole group, so the
    /// wrapper's own `sleep` dies with it. The `sleep` cannot be exec'd in the wrapper's place,
    /// because the stop confirms the wrapper by its `skein-job` command line. At the end, no process
    /// carrying either job id this test made is still running (SKEIN-1983: killing only the wrapper
    /// left two `sleep 300` behind).
    #[cfg(target_os = "linux")]
    #[test]
    fn without_a_job_cgroup_the_owners_stop_kills_a_child_the_job_sent_away_with_setsid() {
        use std::os::unix::process::CommandExt;
        let dir = crate::testutil::tempdir();
        let root: &Path = dir.as_ref();
        let script = root.join("skein-job");
        // `$1` the pid file, `$2` the job id. The `sleep` is exec'd, so the pid written is the one
        // that sleeps.
        std::fs::write(
            &script,
            "export SKEIN_JOB_ID=\"$2\" SKEIN_JOB_PID=$$\n\
             setsid -f sh -c 'echo $$ >> \"$0\"; exec sleep 300' \"$1\"\n\
             sleep 300\n",
        )
        .unwrap();
        let id = format!("setsid-{}", std::process::id());
        let start = |box_name: &str, job: &str, pids: &Path| {
            let mut child = std::process::Command::new("sh")
                .arg(&script)
                .arg(pids)
                .arg(job)
                .env("SKEIN_BOX", box_name)
                .env_remove("SKEIN_JOB_ID")
                .process_group(0)
                .spawn()
                .unwrap();
            for _ in 0..200 {
                let got: Option<u32> = std::fs::read_to_string(pids)
                    .unwrap_or_default()
                    .trim()
                    .parse()
                    .ok();
                if let Some(pid) = got {
                    return (child, pid);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = child.kill();
            let _ = child.wait();
            panic!("the stand-in wrapper never started its setsid child");
        };
        let alive = |p: u32| {
            std::fs::read_to_string(format!("/proc/{p}/stat")).is_ok_and(|s| !s.contains(") Z "))
        };
        let cgroups = root.join("no-cgroups");

        let (mut ours, sent_away) = start("web-main", &id, &root.join("ours"));
        let (mut theirs, their_child) = start("api-main", &id, &root.join("theirs"));
        let other_id = format!("{id}-other");
        let (mut other_job, other_child) = start("web-main", &other_id, &root.join("other"));
        let (mut same_id, same_id_child) = start("web-main", &id, &root.join("same-id"));
        // A presence before the absence: the `setsid` child really had left the wrapper's tree.
        let left_the_tree = !descendants(Path::new("/proc"), ours.id())
            .iter()
            .any(|d| d.0 == sent_away);
        let was_alive = alive(sent_away);

        let stopped = kill_under(
            Path::new("/proc"),
            &cgroups,
            "web-main",
            &id,
            ours.id(),
            None,
        );
        std::thread::sleep(Duration::from_millis(100));
        let after = [sent_away, their_child, other_child, same_id_child].map(alive);
        for p in [sent_away, their_child, other_child, same_id_child] {
            kill_pid(p);
        }
        for w in [&mut ours, &mut theirs, &mut other_job, &mut same_id] {
            // The wrapper's group: the wrapper and the `sleep` it runs. The `setsid` children left
            // it and were killed above.
            let group = i32::try_from(w.id()).unwrap();
            // SAFETY: `kill` has no memory effects; the group is the one this test started.
            unsafe { libc::kill(-group, libc::SIGKILL) };
            let _ = w.wait();
        }
        // Every process still running with one of this test's job ids, which every process it
        // started inherited. A killed orphan is reaped by whoever adopted it, so this waits a little.
        let ours_left = || -> Vec<u32> {
            let (mark, other) = (
                format!("SKEIN_JOB_ID={id}"),
                format!("SKEIN_JOB_ID={other_id}"),
            );
            std::fs::read_dir("/proc")
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| {
                    let pid: u32 = e.file_name().to_str()?.parse().ok()?;
                    let environ = std::fs::read(e.path().join("environ")).ok()?;
                    environ
                        .split(|&c| c == 0)
                        .any(|w| w == mark.as_bytes() || w == other.as_bytes())
                        .then_some(pid)
                })
                .filter(|&p| alive(p))
                .collect()
        };
        let mut left = ours_left();
        for _ in 0..50 {
            if left.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            left = ours_left();
        }
        for p in &left {
            kill_pid(*p);
        }
        stopped.unwrap();
        assert!(
            was_alive && left_the_tree,
            "the setsid child was never away from the wrapper"
        );
        assert_eq!(
            after,
            [false, true, true, true],
            "[the stopped job's setsid child, api-main's of the same id, web-main's other job's, \
             the one of web-main's other wrapper of the same id]"
        );
        assert_eq!(left, Vec::<u32>::new(), "these outlived the test");
    }
}

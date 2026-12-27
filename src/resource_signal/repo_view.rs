//! Each box's view of its own repo's boxes (SKEIN-1390): for every box of the repo, its
//! worktrees, its jobs and their place in the queue, its CPU and its disk against its allowance.
//!
//! **Why.** A coordinator box could not see another box's working directory or processes (`ps`
//! shows `agent` for every one), so it counted lanes from self-reports. The owner decided on
//! 2026-10-30: "same repo, read-only", which is "within one repo, a single trust domain"
//! (docs/decisions/repos-are-the-trust-boundary.md).
//!
//! **Where it lives.** `<box_state>/signals/repo.json` ([`view_path`]), in every box of the repo,
//! beside `resources.json` and `jobs.json`: the state directory the launcher binds read-only into
//! that one box (`--ro-bind "$state" "$state"`). Not the repo's store, which every box of the repo
//! has read-write (`--bind "$SKEIN_BOX_STORE"`) and whose `status/` holds the boxes' own reports:
//! a view there could be rewritten by any of them, and its reader could not tell skein's word from
//! a box's. Here, a file found is one skein wrote. A box is given the view of the repo
//! `repos::repo_for_box` says it is in, and that view is built from that repo's boxes only; a box
//! in no repo gets none, and a file left from before is removed.
//!
//! **What is measured and what is the box's own word.** Measured by skein: whether the box runs
//! (`fleet_liveness`), its CPU and disk (this tick's `resources.json`, the same figures), each job
//! and its place in the queue (the queue skein alone writes), roughly when a waiting one is likely
//! to start (the guess skein wrote into that box's own `jobs.json`), and whether a process of the box is
//! in a worktree (`fleet::BoxProcesses::holders`, by device and inode through the process's own
//! root). The box's own word, read from plain files and never by running git (the box writes its
//! `.git`): which worktrees there are and their branches (`.git/HEAD`, `.git/worktrees/*/gitdir`
//! and `HEAD`), and a worktree's tracker item, from the lane record `skein_lane` keeps in the
//! box's `~/.local/state/skein/lanes/`. A worktree made by hand has no item, and none is guessed
//! from its branch or name.
//!
//! **A worktree's `state`, and what each is derived from.**
//!
//! * `box-stopped`: the box is not running. `unknown`: skein cannot tell whether it runs.
//! * `job-running`: one of the box's skein-jobs is granted (or sent to another machine) with its
//!   working directory in this worktree, by the queue.
//! * `job-waiting`: one waits in the queue with its working directory here; its place is on the job.
//! * `in-use`: no job, and a process of the box runs from, works in or holds a file open in it.
//! * `idle`: none of those. While the queue cannot be read, `unknown` instead: a job may be there.
//!
//! **While the queue cannot be read** the view says so ([`RepoView::unread`]) and each row's
//! [`BoxRow::jobs_unread`] is true, so a row with no jobs is not read as a box with none.
//!
//! Writing, reviewing and waiting for CI are **not** derived: nothing skein reads tells an edit
//! from a review, and CI's state is on GitHub, which this tick does not ask. A job's `class`
//! (`build`, `test`, `ci`, `webkit`, `train`) is the box's own label for it.

use super::Signals;
use crate::boxfile::Beneath;
use crate::util::Name;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

/// The file's format. A reader refuses a higher one.
pub const SCHEMA: u32 = 1;

/// The most worktrees listed for one box, and the most lane records read: a bound on a list a box
/// can make as long as it likes.
pub const MAX_WORKTREES: usize = 64;

/// The largest git file (`HEAD`, `gitdir`) or lane record read. Real ones are a line, or a page.
const MAX_FILE: u64 = 64 * 1024;

/// `skein_lane`'s record schema (`LANE_SCHEMA` in `src/plugin/bin/skein-mcp`). A record of any
/// other is not read, as the tool itself does not read a newer one.
const LANE_SCHEMA: u64 = 1;

/// Where one box's view of its repo lives, given that box's state directory.
pub fn view_path(state: &Path) -> PathBuf {
    super::signal_path(state).with_file_name("repo.json")
}

/// `repo.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RepoView {
    pub schema: u32,
    /// RFC3339, when skein wrote it: the tick's, the same as `resources.json`'s `at`.
    pub at: String,
    /// The repo's id.
    pub repo: String,
    /// The box this copy was written into.
    #[serde(rename = "box")]
    pub box_name: String,
    /// Why no box's jobs are shown, while skein cannot read the queue
    /// (`jobs::UNREAD_IN_A_BOX`), and empty while it can.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unread: String,
    /// Every box of the repo with a state directory, by name.
    pub boxes: Vec<BoxRow>,
}

/// One box of the repo.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BoxRow {
    pub name: String,
    /// Whether it runs; `None` when skein cannot tell.
    pub running: Option<bool>,
    /// It was destroyed, and only its state directory is left: `mailbox.sh` sends it no mail
    /// (SKEIN-1083).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destroyed: bool,
    /// Cores in use, averaged since the previous tick (`resources.json`'s `cpu.cores`). `None`
    /// before a second reading and while the box is stopped.
    pub cpu_cores: Option<f64>,
    /// MiB it holds on the fleet's disk, and its allowance (`resources.json`'s `disk`).
    pub disk_mb: Option<u64>,
    pub disk_limit_mb: Option<u64>,
    /// Its checkout first, then each linked worktree.
    pub worktrees: Vec<Worktree>,
    /// Its skein-jobs waiting or running, in the queue's order.
    pub jobs: Vec<JobRow>,
    /// Skein cannot read the queue, so whether the box has a job is not known, and `jobs` is empty.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub jobs_unread: bool,
}

/// One worktree of a box's checkout.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Worktree {
    /// As the box spells it: the path a reader in any box of the repo sees its own at.
    pub path: String,
    /// The box's main checkout rather than a linked worktree.
    pub main: bool,
    /// The branch checked out, from its `HEAD`. Empty when detached or unreadable.
    pub branch: String,
    /// The lane `skein_lane` made it for, and that lane's tracker item. Empty for a worktree
    /// made any other way.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lane: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item: String,
    /// `job-running`, `job-waiting`, `in-use`, `idle`, `box-stopped` or `unknown` (the module
    /// doc says what each is read from).
    pub state: String,
    /// The first of the box's processes found in it, as `cargo (pid 1234)`. Empty when none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub held_by: String,
}

/// One of a box's jobs waiting or running.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct JobRow {
    pub id: String,
    pub class: String,
    /// Its command in two words (`jobs::short_command`), never its whole argv, as another box's
    /// jobs are shown in a box's own `jobs.json`.
    pub command: String,
    /// `waiting`, `granted`, `sending` or `sent`.
    pub state: String,
    /// Its place among every waiting job in the fleet, from 1, as its own box's `jobs.json` says
    /// it. `None` once it is not waiting.
    pub position: Option<usize>,
    pub cores: u32,
    pub granted_cores: u32,
    /// Why it has not started, as the queue says it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// Roughly how many seconds until it starts, while it waits: [`crate::jobs::ViewJob::start_secs`]
    /// as its own box's `jobs.json` last said it (SKEIN-1608). `None` when that view makes no
    /// guess, or has no such waiting job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_secs: Option<i64>,
    /// The worktree its working directory is in, as [`Worktree::path`]. Empty when in none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub worktree: String,
}

/// One box of the tick: its name, its state directory and the signals just written for it.
pub(crate) struct Member<'a> {
    pub name: &'a Name,
    pub state: &'a Path,
    pub signals: Option<&'a Signals>,
}

/// Where the tick reads a box's own files: its directory in the fleet, and the HOME its processes
/// see, when known (a running box's place record). `destroyed` says whether anything but its state
/// directory is left of it.
pub(crate) struct Places<'a> {
    pub destroyed: &'a dyn Fn(&Name) -> bool,
    pub box_dir: &'a dyn Fn(&Name) -> PathBuf,
    pub home: &'a dyn Fn(&Name) -> Option<String>,
}

/// Write every member's view of its repo. `repo_of` names a box's repo, `None` for a box in none,
/// whose file is removed. `procs` is the tick's process table; its queue jobs are not used here,
/// since the queue is read whole from `queue`, `None` while it cannot be read.
pub(crate) fn write_views(
    members: &[Member],
    repo_of: &dyn Fn(&str) -> Option<String>,
    places: &Places,
    liveness: &HashMap<String, bool>,
    queue: Option<&crate::jobs::Queue>,
    procs: &crate::fleet::BoxProcesses,
    at: DateTime<Utc>,
) -> Result<usize, String> {
    let mut by_repo: BTreeMap<String, Vec<&Member>> = BTreeMap::new();
    let mut failed = Vec::new();
    for m in members {
        match repo_of(m.name) {
            Some(repo) => by_repo.entry(repo).or_default().push(m),
            None => {
                let path = view_path(m.state);
                if let Err(e) = std::fs::remove_file(&path) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        failed.push(format!("{}: {e}", path.display()));
                    }
                }
            }
        }
    }
    let order = queue.map(crate::jobs::waiting_order).unwrap_or_default();
    let mut written = 0;
    for (repo, boxes) in by_repo {
        let rows: Vec<BoxRow> = boxes
            .iter()
            .map(|m| box_row(m, places, liveness, queue, &order, procs))
            .collect();
        for m in boxes.iter().filter(|m| !(places.destroyed)(m.name)) {
            let view = RepoView {
                schema: SCHEMA,
                at: super::stamp(at),
                repo: repo.clone(),
                box_name: m.name.to_string(),
                unread: match queue {
                    Some(_) => String::new(),
                    None => crate::jobs::UNREAD_IN_A_BOX.into(),
                },
                boxes: rows.clone(),
            };
            match crate::jobs::write_json(&view_path(m.state), &view) {
                Ok(()) => written += 1,
                Err(e) => failed.push(format!("{}: {e}", m.name)),
            }
        }
    }
    match failed.is_empty() {
        true => Ok(written),
        false => Err(failed.join("; ")),
    }
}

fn box_row(
    m: &Member,
    places: &Places,
    liveness: &HashMap<String, bool>,
    queue: Option<&crate::jobs::Queue>,
    order: &[usize],
    procs: &crate::fleet::BoxProcesses,
) -> BoxRow {
    let name = m.name.as_str();
    let running = liveness.get(name).copied();
    let box_dir = (places.box_dir)(m.name);
    let home = (places.home)(m.name);
    let found = worktrees(&box_dir, home.as_deref());
    let lanes = lanes(&box_dir);
    let fleet: Vec<String> = found
        .iter()
        .map(|f| f.fleet.display().to_string())
        .collect();
    let fleet: Vec<&str> = fleet.iter().map(String::as_str).collect();
    // What a process is found in. A process skein may not read (`Held::unreadable`) leaves a
    // worktree `idle` here: this view decides nothing is removed, `skein_clean` does (SKEIN-1899).
    let held = procs.holders(name, &fleet).by;

    let place = |i: usize| order.iter().position(|&o| o == i).map(|p| p + 1);
    // The guess needs the pool as the jobs tick left it, which this tick does not have, so it is
    // taken from the view that tick wrote into this box, where the wrapper reads it too.
    let own = crate::jobs::read_view(m.state);
    let start = |id: &str| {
        own.as_ref()?
            .jobs
            .iter()
            .find(|v| v.id == id && v.state == "waiting")?
            .start_secs
    };
    let jobs: Vec<JobRow> = queue
        .map(|q| q.jobs.as_slice())
        .unwrap_or_default()
        .iter()
        .enumerate()
        .filter(|(_, j)| j.box_name == name && active(&j.state))
        .map(|(i, j)| JobRow {
            id: j.id.clone(),
            class: j.class.clone(),
            command: crate::jobs::short_of(j),
            state: j.state.clone(),
            position: (j.state == "waiting").then(|| place(i)).flatten(),
            cores: j.cores,
            granted_cores: j.granted_cores,
            reason: j.reason.clone(),
            start_secs: (j.state == "waiting").then(|| start(&j.id)).flatten(),
            worktree: deepest(&found, &j.cwd)
                .map(|f| f.seen.clone())
                .unwrap_or_default(),
        })
        .collect();

    let worktrees = found
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let held_by = held.get(fleet[i]).cloned().unwrap_or_default();
            let here = |state: &str| {
                jobs.iter()
                    .any(|j| j.worktree == f.seen && (j.state == state))
            };
            let state = match running {
                None => "unknown",
                Some(false) => "box-stopped",
                Some(true) if here("granted") || here("sending") || here("sent") => "job-running",
                Some(true) if here("waiting") => "job-waiting",
                Some(true) if !held_by.is_empty() => "in-use",
                Some(true) if queue.is_none() => "unknown",
                Some(true) => "idle",
            };
            let (lane, item) = lanes.get(&f.seen).cloned().unwrap_or_default();
            Worktree {
                path: f.seen.clone(),
                main: f.main,
                branch: f.branch.clone(),
                lane,
                item,
                state: state.to_string(),
                held_by: match running {
                    Some(true) => held_by,
                    _ => String::new(),
                },
            }
        })
        .collect();

    let signals = m.signals;
    BoxRow {
        name: name.to_string(),
        running,
        destroyed: (places.destroyed)(m.name),
        cpu_cores: signals
            .and_then(|s| s.cpu.cores)
            .filter(|_| running == Some(true)),
        disk_mb: signals.and_then(|s| s.disk.mb),
        disk_limit_mb: signals.and_then(|s| s.disk.limit_mb),
        worktrees,
        jobs,
        jobs_unread: queue.is_none(),
    }
}

/// A job whose wrapper is still there: the queue's `Job::is_active`.
fn active(state: &str) -> bool {
    matches!(state, "waiting" | "granted" | "sending" | "sent")
}

/// One worktree as found on disk.
#[derive(Debug, Clone, PartialEq)]
struct Found {
    /// Where skein reads it.
    fleet: PathBuf,
    /// Where the box sees it.
    seen: String,
    main: bool,
    branch: String,
}

/// The worktree a box-spelled working directory is in: the deepest one containing it.
fn deepest<'a>(found: &'a [Found], cwd: &str) -> Option<&'a Found> {
    found
        .iter()
        .filter(|f| Path::new(cwd).starts_with(&f.seen))
        .max_by_key(|f| f.seen.len())
}

/// Box `box_dir`'s checkout, `<box>/tree`, and every linked worktree its `.git/worktrees` names,
/// read from plain files. A worktree is listed only where it sits in the box's own directory,
/// every component a real directory: a `.git` or a worktree the box made a link to somewhere else
/// (another box's checkout among them) is not followed.
fn worktrees(box_dir: &Path, home: Option<&str>) -> Vec<Found> {
    let tree = box_dir.join("tree");
    let Some(git) = held(box_dir, &tree.join(".git")) else {
        return Vec::new();
    };
    let mut out = vec![Found {
        seen: tree.display().to_string(),
        fleet: tree,
        main: true,
        branch: branch(&git),
    }];
    let Ok(linked) = git.dir("worktrees", false) else {
        return out;
    };
    let ids = linked.entries().unwrap_or_default().into_iter();
    let ids = ids.filter_map(|(name, _)| linked.dir(&name, false).ok());
    for id in ids.take(MAX_WORKTREES) {
        let Some(gitdir) = small_file(&id, "gitdir") else {
            continue;
        };
        let Some(seen) = gitdir.trim().strip_suffix("/.git").map(str::to_string) else {
            continue;
        };
        let Some(fleet) = fleet_path(box_dir, home, &seen) else {
            continue;
        };
        if held(box_dir, &fleet).is_none() {
            continue;
        }
        out.push(Found {
            fleet,
            seen,
            main: false,
            branch: branch(&id),
        });
    }
    out
}

/// The branch the `HEAD` in the git directory `git` names, or empty for a detached or unreadable one. The box's word:
/// only plain characters, and no longer than git allows a ref.
fn branch(git: &Beneath) -> String {
    small_file(git, "HEAD")
        .and_then(|t| {
            t.trim()
                .strip_prefix("ref: refs/heads/")
                .map(str::to_string)
        })
        .filter(|b| b.len() <= 255 && b.chars().all(|c| !c.is_control()))
        .unwrap_or_default()
}

/// Each lane `skein_lane` recorded in box `box_dir`, by its worktree as the box spells it: (lane,
/// tracker item). The records are the box's own (`~/.local/state/skein/lanes/<name>.json`); one
/// that is not schema [`LANE_SCHEMA`], or whose name or item is not plain, is left out.
fn lanes(box_dir: &Path) -> HashMap<String, (String, String)> {
    let dir = box_dir.join("home/.local/state/skein/lanes");
    let mut out = HashMap::new();
    let Some(dir) = held(box_dir, &dir) else {
        return out;
    };
    let files = dir.entries().unwrap_or_default().into_iter();
    let files = files.filter(|(name, _)| name.ends_with(".json"));
    for (f, _) in files.take(MAX_WORKTREES) {
        let Some(rec) =
            small_file(&dir, &f).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            continue;
        };
        if rec.get("schema").and_then(|s| s.as_u64()) != Some(LANE_SCHEMA) {
            continue;
        }
        let text = |k: &str| rec.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let (Some(name), Some(item), Some(worktree)) =
            (text("name"), text("item"), text("worktree"))
        else {
            continue;
        };
        if crate::util::valid_name(&name) && crate::util::valid_name(&item) {
            out.insert(worktree, (name, item));
        }
    }
    out
}

/// Where skein reads a path box `box_dir` spells `seen`: its own spelling under the box's
/// directory, which the box sees at the same path; `/var/tmp`, the box's `vartmp`; and its HOME,
/// the box's `home`. `None` for anything else, or a path with `.` or `..` in it.
fn fleet_path(box_dir: &Path, home: Option<&str>, seen: &str) -> Option<PathBuf> {
    let p = Path::new(seen);
    if !p.is_absolute()
        || p.components()
            .any(|c| !matches!(c, Component::RootDir | Component::Normal(_)))
    {
        return None;
    }
    if p.starts_with(box_dir) {
        return Some(p.to_path_buf());
    }
    if let Ok(rest) = p.strip_prefix("/var/tmp") {
        return Some(box_dir.join("vartmp").join(rest));
    }
    let home = home.filter(|h| h.starts_with('/') && *h != "/")?;
    p.strip_prefix(home)
        .ok()
        .map(|rest| box_dir.join("home").join(rest))
}

/// The directory at `path`, held open, when it is under `box_dir` with every component from there
/// down a real directory, never a link.
fn held(box_dir: &Path, path: &Path) -> Option<Beneath> {
    Beneath::under(box_dir, path).ok()
}

/// A regular file's text, never through a link and never one over [`MAX_FILE`].
fn small_file(dir: &Beneath, name: &str) -> Option<String> {
    let (bytes, _) = dir.read(name, MAX_FILE).ok()??;
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fleet of boxes in a temporary directory: each with a state directory, a checkout with
    /// `.git`, and whatever worktrees and lane records a test gives it.
    struct Fleet {
        dir: crate::testutil::TempDir,
    }

    impl Fleet {
        fn new() -> Fleet {
            Fleet {
                dir: crate::testutil::tempdir(),
            }
        }

        fn root(&self) -> PathBuf {
            self.dir.join("fleet")
        }

        fn box_dir(&self, name: &str) -> PathBuf {
            self.root().join(name)
        }

        fn state(&self, name: &str) -> PathBuf {
            self.dir.join("states").join(name)
        }

        /// A box with a checkout on `master`.
        fn add(&self, name: &str) {
            let git = self.box_dir(name).join("tree/.git");
            std::fs::create_dir_all(&git).unwrap();
            std::fs::write(git.join("HEAD"), "ref: refs/heads/master\n").unwrap();
            for d in ["home", "vartmp"] {
                std::fs::create_dir_all(self.box_dir(name).join(d)).unwrap();
            }
            std::fs::create_dir_all(self.state(name)).unwrap();
        }

        /// A linked worktree `.worktrees/<wt>` of box `name`'s checkout, on `branch`.
        fn worktree(&self, name: &str, wt: &str, branch: &str) -> String {
            let tree = self.box_dir(name).join("tree");
            let at = tree.join(".worktrees").join(wt);
            std::fs::create_dir_all(&at).unwrap();
            let meta = tree.join(".git/worktrees").join(wt);
            std::fs::create_dir_all(&meta).unwrap();
            std::fs::write(at.join(".git"), format!("gitdir: {}\n", meta.display())).unwrap();
            std::fs::write(meta.join("gitdir"), format!("{}/.git\n", at.display())).unwrap();
            std::fs::write(meta.join("HEAD"), format!("ref: refs/heads/{branch}\n")).unwrap();
            at.display().to_string()
        }

        fn lane(&self, name: &str, lane: &str, item: &str, worktree: &str) {
            let d = self.box_dir(name).join("home/.local/state/skein/lanes");
            std::fs::create_dir_all(&d).unwrap();
            let rec = serde_json::json!({
                "schema": 1, "name": lane, "item": item, "worktree": worktree,
                "branch": format!("lane/{lane}"), "phase": "created",
            });
            std::fs::write(d.join(format!("{lane}.json")), rec.to_string()).unwrap();
        }

        fn view(&self, name: &str) -> Option<RepoView> {
            let text = std::fs::read_to_string(view_path(&self.state(name))).ok()?;
            Some(serde_json::from_str(&text).unwrap())
        }

        /// One tick over `boxes`, each in the repo `repos` names (absent: in none).
        fn tick<'a>(
            &self,
            boxes: &[&str],
            repos: &[(&str, &str)],
            liveness: &[(&str, bool)],
            queue: impl Into<Option<&'a crate::jobs::Queue>>,
            signals: &[(&str, Signals)],
        ) -> Result<usize, String> {
            let names: Vec<Name> = boxes.iter().map(|b| Name::new(b).unwrap()).collect();
            let states: Vec<PathBuf> = boxes.iter().map(|b| self.state(b)).collect();
            let signals: HashMap<&str, &Signals> = signals.iter().map(|(n, s)| (*n, s)).collect();
            let members: Vec<Member> = names
                .iter()
                .zip(&states)
                .map(|(name, state)| Member {
                    name,
                    state,
                    signals: signals.get(name.as_str()).copied(),
                })
                .collect();
            let repos: HashMap<String, String> = repos
                .iter()
                .map(|(b, r)| (b.to_string(), r.to_string()))
                .collect();
            let root = self.root();
            let box_dir = move |n: &Name| root.join(n.as_str());
            let home = |_: &Name| Some("/home/agent".to_string());
            let liveness: HashMap<String, bool> =
                liveness.iter().map(|(b, l)| (b.to_string(), *l)).collect();
            write_views(
                &members,
                &|b| repos.get(b).cloned(),
                &Places {
                    destroyed: &|_| false,
                    box_dir: &box_dir,
                    home: &home,
                },
                &liveness,
                queue.into(),
                &crate::fleet::BoxProcesses::default(),
                DateTime::parse_from_rfc3339("2026-12-15T10:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc),
            )
        }
    }

    fn job(box_name: &str, id: &str, state: &str, cwd: &str) -> crate::jobs::Job {
        crate::jobs::Job {
            id: id.into(),
            box_name: box_name.into(),
            repo: String::new(),
            class: "test".into(),
            command: "cargo test --lib".into(),
            cwd: cwd.into(),
            state: state.into(),
            cores: 2,
            ..Default::default()
        }
    }

    fn names(view: &RepoView) -> Vec<&str> {
        view.boxes.iter().map(|b| b.name.as_str()).collect()
    }

    /// **A box of one repo is shown its own repo's boxes and never another repo's** (SKEIN-1390,
    /// the owner's "same repo"; docs/decisions/repos-are-the-trust-boundary.md level 2).
    ///
    /// Two repos in one fleet, `web` with two boxes and `api` with one, each box with a worktree
    /// on a branch and a job in the queue. Fails if the view is built from the whole fleet rather
    /// than the box's repo, if one repo's view is written into another repo's box, or if a box in
    /// no repo keeps a view. Watched: with `write_views` putting every box with a repo under `web`,
    /// `web-a`'s view listed `api-a` and this failed; with the removal for a box in no repo taken
    /// out, `loose` kept its old file and this failed.
    #[test]
    fn a_boxs_view_holds_its_own_repos_boxes_and_no_other_repos() {
        let f = Fleet::new();
        for b in ["web-a", "web-b", "api-a", "loose"] {
            f.add(b);
        }
        let web_wt = f.worktree("web-a", "pay", "lane/pay");
        let api_wt = f.worktree("api-a", "secret-feature", "lane/secret-feature");
        let queue = crate::jobs::Queue {
            schema: 1,
            jobs: vec![
                job("web-a", "j1", "waiting", &web_wt),
                job("api-a", "j2", "waiting", &api_wt),
            ],
        };
        // A box in no repo once had a view: it must not keep it.
        std::fs::create_dir_all(view_path(&f.state("loose")).parent().unwrap()).unwrap();
        std::fs::write(view_path(&f.state("loose")), "{}").unwrap();

        let wrote = f.tick(
            &["web-a", "web-b", "api-a", "loose"],
            &[("web-a", "web"), ("web-b", "web"), ("api-a", "api")],
            &[("web-a", true), ("web-b", true), ("api-a", true)],
            &queue,
            &[],
        );
        assert_eq!(wrote, Ok(3));

        for b in ["web-a", "web-b"] {
            let v = f.view(b).expect("a web box has a view");
            assert_eq!(v.repo, "web");
            assert_eq!(v.box_name, b);
            assert_eq!(names(&v), vec!["web-a", "web-b"], "{v:?}");
            let text = std::fs::read_to_string(view_path(&f.state(b))).unwrap();
            for other in ["api-a", "secret-feature", "j2"] {
                assert!(!text.contains(other), "{b}'s view names {other}: {text}");
            }
        }
        let api = f.view("api-a").expect("the api box has a view");
        assert_eq!(api.repo, "api");
        assert_eq!(names(&api), vec!["api-a"], "{api:?}");
        let text = std::fs::read_to_string(view_path(&f.state("api-a"))).unwrap();
        for other in ["web-a", "web-b", "lane/pay", "j1"] {
            assert!(!text.contains(other), "api-a's view names {other}: {text}");
        }
        assert!(
            !view_path(&f.state("loose")).exists(),
            "a box in no repo keeps no view"
        );
    }

    /// **Each box's row carries its worktrees with their branches and lane items, its jobs with
    /// their place in the queue, and its CPU and disk** — and each worktree's state is what the
    /// queue and liveness say, never a guess.
    ///
    /// Fails if a job is not put in the worktree its working directory is in (the deepest, so the
    /// main checkout does not take a linked worktree's job), if its place is not the queue's own
    /// order, if a lane's item is lost or one is invented for a worktree made by hand, or if a
    /// stopped box is shown a CPU figure or a worktree state other than `box-stopped`. Watched:
    /// with `deepest` taking the shortest match, the main checkout read `job-waiting` and the
    /// lane `idle`, and this failed; with the lane record's item dropped, `item` read empty.
    #[test]
    fn a_row_is_the_boxs_worktrees_jobs_cpu_and_disk() {
        let f = Fleet::new();
        f.add("web-a");
        f.add("web-b");
        let lane = f.worktree("web-a", "pay", "lane/pay");
        let by_hand = f.worktree("web-a", "scratch", "try-thing");
        f.lane("web-a", "pay", "WEB-12", &lane);
        let queue = crate::jobs::Queue {
            schema: 1,
            jobs: vec![
                job("web-b", "j0", "waiting", "/elsewhere"),
                job("web-a", "j1", "waiting", &format!("{lane}/crates/x")),
                job("web-a", "j2", "granted", &by_hand),
                job("web-a", "j3", "done", &by_hand),
            ],
        };
        let sig = |cores: f64, mb: u64| Signals {
            cpu: super::super::CpuLevel {
                cores: Some(cores),
                usage_usec: None,
            },
            disk: super::super::DiskLevel {
                mb: Some(mb),
                limit_mb: Some(10240),
                ..Default::default()
            },
            ..Default::default()
        };
        f.tick(
            &["web-a", "web-b"],
            &[("web-a", "web"), ("web-b", "web")],
            &[("web-a", true), ("web-b", false)],
            &queue,
            &[("web-a", sig(2.5, 9000)), ("web-b", sig(0.7, 100))],
        )
        .unwrap();

        let v = f.view("web-b").unwrap();
        let a = &v.boxes[0];
        assert_eq!(a.name, "web-a");
        assert_eq!(a.running, Some(true));
        assert_eq!(a.cpu_cores, Some(2.5));
        assert_eq!((a.disk_mb, a.disk_limit_mb), (Some(9000), Some(10240)));
        let wt: Vec<(&str, bool, &str, &str, &str)> = a
            .worktrees
            .iter()
            .map(|w| {
                (
                    w.path.as_str(),
                    w.main,
                    w.branch.as_str(),
                    w.item.as_str(),
                    w.state.as_str(),
                )
            })
            .collect();
        let tree = f.box_dir("web-a").join("tree").display().to_string();
        assert_eq!(
            wt,
            vec![
                (tree.as_str(), true, "master", "", "idle"),
                (lane.as_str(), false, "lane/pay", "WEB-12", "job-waiting"),
                (by_hand.as_str(), false, "try-thing", "", "job-running"),
            ]
        );
        let jobs: Vec<(&str, &str, Option<usize>, &str)> = a
            .jobs
            .iter()
            .map(|j| {
                (
                    j.id.as_str(),
                    j.state.as_str(),
                    j.position,
                    j.worktree.as_str(),
                )
            })
            .collect();
        assert_eq!(
            jobs,
            vec![
                ("j1", "waiting", Some(2), lane.as_str()),
                ("j2", "granted", None, by_hand.as_str()),
            ],
            "the ended job is not listed, and j0 of web-b goes first"
        );
        assert_eq!(a.jobs[0].command, "cargo test");

        let b = &v.boxes[1];
        assert_eq!(b.running, Some(false));
        assert_eq!(b.cpu_cores, None, "a stopped box shows no CPU figure");
        assert_eq!(b.disk_mb, Some(100), "a stopped box still holds its disk");
        assert_eq!(b.worktrees[0].state, "box-stopped");
        assert_eq!(b.jobs[0].position, Some(1));
    }

    /// **A waiting job's row carries when it is likely to start, as its own box's `jobs.json`
    /// says it** (SKEIN-1891), so a box sees another box's ETA in the repo view and not only its
    /// own in the wrapper.
    ///
    /// `web-a`'s `jobs.json` guesses 540 s for `j1`, and still lists `j2` as waiting with a guess,
    /// as a view written just before the grant would. Fails if the row does not take the guess
    /// from the job's own box (`web-b`'s view guesses for an id `j1` too), or if a job the queue
    /// has granted keeps the guess its old view made. Watched: with the row's `start_secs` set to
    /// `None`, every job read `None` and this failed; with the waiting test dropped from both the
    /// row and the lookup, `j2` read `Some(60)` and this failed.
    #[test]
    fn a_waiting_jobs_row_says_when_it_is_likely_to_start() {
        let f = Fleet::new();
        f.add("web-a");
        f.add("web-b");
        let queue = crate::jobs::Queue {
            schema: 1,
            jobs: vec![
                job("web-a", "j1", "waiting", "/elsewhere"),
                job("web-a", "j2", "granted", "/elsewhere"),
                job("web-b", "j3", "waiting", "/elsewhere"),
            ],
        };
        let own = |id: &str, secs: i64| crate::jobs::ViewJob {
            id: id.into(),
            state: "waiting".into(),
            start_secs: Some(secs),
            ..Default::default()
        };
        let view = |jobs| crate::jobs::View {
            jobs,
            ..Default::default()
        };
        crate::jobs::write_json(
            &crate::jobs::view_path(&f.state("web-a")),
            &view(vec![own("j1", 540), own("j2", 60)]),
        )
        .unwrap();
        crate::jobs::write_json(
            &crate::jobs::view_path(&f.state("web-b")),
            &view(vec![own("j1", 7), own("j3", 120)]),
        )
        .unwrap();
        f.tick(
            &["web-a", "web-b"],
            &[("web-a", "web"), ("web-b", "web")],
            &[("web-a", true), ("web-b", true)],
            &queue,
            &[],
        )
        .unwrap();

        let v = f.view("web-b").unwrap();
        let eta: Vec<(&str, Option<i64>)> = v
            .boxes
            .iter()
            .flat_map(|b| &b.jobs)
            .map(|j| (j.id.as_str(), j.start_secs))
            .collect();
        assert_eq!(
            eta,
            vec![("j1", Some(540)), ("j2", None), ("j3", Some(120))],
            "{v:#?}"
        );
    }

    /// **While the queue cannot be read, a view says so, never that a box has no jobs**
    /// (SKEIN-2044): the view says why, each row is marked, and a worktree nothing is seen using
    /// is `unknown`, since a job may be waiting or running in it.
    ///
    /// Fails if an unread queue is shown as an empty one. Watched: with `unwrap_or_default` in
    /// place of the queue's absence, `unread` was empty.
    #[test]
    fn a_queue_that_cannot_be_read_is_not_shown_as_no_jobs() {
        let f = Fleet::new();
        f.add("web-a");
        let on = |queue: Option<&crate::jobs::Queue>| {
            f.tick(
                &["web-a"],
                &[("web-a", "web")],
                &[("web-a", true)],
                queue,
                &[],
            )
            .unwrap();
            f.view("web-a").unwrap()
        };
        let v = on(None);
        assert_eq!(v.unread, crate::jobs::UNREAD_IN_A_BOX);
        assert!(
            v.boxes[0].jobs_unread && v.boxes[0].jobs.is_empty(),
            "{v:?}"
        );
        assert_eq!(v.boxes[0].worktrees[0].state, "unknown");

        let v = on(Some(&crate::jobs::Queue::default()));
        assert_eq!((v.unread.as_str(), v.boxes[0].jobs_unread), ("", false));
        assert_eq!(v.boxes[0].worktrees[0].state, "idle");
    }

    /// **A worktree or `.git` the box made a link to elsewhere is not followed**: the box's
    /// checkout and lane records are its own word, and a link is how one box's word would name
    /// another box's checkout, of another repo, into its repo's view.
    ///
    /// Fails if `worktrees` or `lanes` follows a link out of the box's own directory. Watched:
    /// with `held` following a link on any path under the box, the linked worktree pointing
    /// into `api-a`'s checkout was listed with `api-a`'s branch, and this failed.
    #[test]
    fn a_link_out_of_the_box_is_not_followed() {
        let f = Fleet::new();
        f.add("web-a");
        f.add("api-a");
        let theirs = f.worktree("api-a", "secret-feature", "lane/secret-feature");
        // web-a's own worktree entry whose directory is a link to api-a's worktree.
        let tree = f.box_dir("web-a").join("tree");
        let at = tree.join(".worktrees/peek");
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&theirs, &at).unwrap();
        let meta = tree.join(".git/worktrees/peek");
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(meta.join("gitdir"), format!("{}/.git\n", at.display())).unwrap();
        std::fs::write(meta.join("HEAD"), "ref: refs/heads/lane/secret-feature\n").unwrap();
        // And a lanes directory that is a link to api-a's.
        f.lane("api-a", "secret", "API-9", &theirs);
        std::fs::create_dir_all(f.box_dir("web-a").join("home/.local/state")).unwrap();
        std::os::unix::fs::symlink(
            f.box_dir("api-a").join("home/.local/state/skein"),
            f.box_dir("web-a").join("home/.local/state/skein"),
        )
        .unwrap();

        f.tick(
            &["web-a"],
            &[("web-a", "web")],
            &[("web-a", true)],
            &crate::jobs::Queue::default(),
            &[],
        )
        .unwrap();
        let text = std::fs::read_to_string(view_path(&f.state("web-a"))).unwrap();
        let v = f.view("web-a").unwrap();
        assert_eq!(v.boxes[0].worktrees.len(), 1, "{text}");
        assert!(!text.contains("secret"), "{text}");
        assert!(!text.contains("API-9"), "{text}");
    }

    /// **A path the box spells under `/var/tmp` or its HOME is read in the box's own directory**,
    /// where `skein_lane` makes its worktrees (`/var/tmp/skein-lanes`). Fails if those spellings
    /// are read at the sandbox's own `/var/tmp` or HOME, or a `..` is let through.
    #[test]
    fn a_boxs_own_spellings_are_read_in_its_directory() {
        let b = Path::new("/fleet/web-a");
        let home = Some("/home/agent");
        assert_eq!(
            fleet_path(b, home, "/var/tmp/skein-lanes/pay"),
            Some(PathBuf::from("/fleet/web-a/vartmp/skein-lanes/pay"))
        );
        assert_eq!(
            fleet_path(b, home, "/home/agent/wt"),
            Some(b.join("home").join("wt"))
        );
        assert_eq!(
            fleet_path(b, home, "/fleet/web-a/tree/.worktrees/x"),
            Some(PathBuf::from("/fleet/web-a/tree/.worktrees/x"))
        );
        assert_eq!(fleet_path(b, home, "/fleet/web-a/../api-a/tree"), None);
        assert_eq!(fleet_path(b, home, "/fleet/api-a/tree"), None);
        assert_eq!(fleet_path(b, None, "/home/agent/wt"), None);
    }

    /// **The real tick, over a registry of two repos, shows each box its own repo's boxes only**
    /// (SKEIN-1871). The test above hands `write_views` a lookup it made up; this one runs
    /// [`super::super::write_every_box`], the resource tick itself, so the repo each box is put in
    /// is the one `repos::repo_for_box` gives from the registry and the fleet's repo records.
    ///
    /// Repos `web` and `api` are registered. `web-a` and `web-b` are `web`'s by their names;
    /// `api-a` is `api`'s by its name; `web-c` was made in `api`, so its record outranks the
    /// prefix and it is `api`'s. `api-a` has a worktree on `lane/secret-feature` and a job `j-api`
    /// in the queue, neither of which a `web` box may be shown; `web-a` has `lane/pay` and `j-web`,
    /// which an `api` box may not.
    ///
    /// What would make it fail: `repo_for_box` putting every box in one repo (each view then lists
    /// all four boxes and the other repo's worktree and job), or the tick asking another lookup
    /// than `repo_for_box` (`web-c`, by its prefix, then lands in `web`). Watched: with
    /// `repo_for_box` made to return the first registered repo for every box, `web-a`'s view
    /// listed `api-a` and this failed; with the fleet's repo record ignored, `web-a`'s view listed
    /// `web-c` and this failed. The test above passed under both. And a box that is only a state
    /// directory not said to be destroyed, or one with its reports said to be; or a file written for
    /// that box, which nobody reads (SKEIN-2151).
    #[test]
    fn the_tick_over_two_registered_repos_shows_each_box_its_own_repos_boxes() {
        let _lock = crate::testutil::env_lock();
        let f = Fleet::new();
        let home = f.dir.join("home");
        let fleet = f.root();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        env.set("SKEIN_TEST_CGROUP_ROOT", "/nonexistent/cgroup");
        env.set("SKEIN_WARDEN", "127.0.0.1:1");
        // The fleet's memory and disk reading answers nothing: the view does not use it.
        let _crossing = crate::place::seam::expecting(&[crate::testutil::crossings::READINGS]);

        let repo = |id: &str| {
            let store = home.join("stores").join(id);
            std::fs::create_dir_all(&store).unwrap();
            crate::repos::Repo {
                id: id.into(),
                source: format!("https://example.com/{id}.git"),
                store: store.to_string_lossy().into_owned(),
                ..Default::default()
            }
        };
        crate::repos::save_repos(&[repo("web"), repo("api")]).unwrap();
        crate::fleet::record_repo("web-c", "api").unwrap();

        // Each box: a state directory where the tick finds it, its reports as its launcher makes
        // them, and a checkout in the fleet. `web-gone` was destroyed: its state directory is all
        // that is left.
        std::fs::create_dir_all(crate::state::boxes::of_box(&home, "web-gone")).unwrap();
        let boxes = ["web-a", "web-b", "web-c", "api-a"];
        for b in boxes {
            std::fs::create_dir_all(crate::reports::box_reports_dir(b)).unwrap();
            std::fs::create_dir_all(crate::state::boxes::of_box(&home, b)).unwrap();
            let git = f.box_dir(b).join("tree/.git");
            std::fs::create_dir_all(&git).unwrap();
            std::fs::write(git.join("HEAD"), "ref: refs/heads/master\n").unwrap();
        }
        let web_wt = f.worktree("web-a", "pay", "lane/pay");
        let api_wt = f.worktree("api-a", "secret-feature", "lane/secret-feature");
        crate::jobs::write_json(
            &crate::jobs::queue_path(),
            &crate::jobs::Queue {
                schema: 1,
                jobs: vec![
                    job("web-a", "j-web", "waiting", &web_wt),
                    job("api-a", "j-api", "waiting", &api_wt),
                ],
            },
        )
        .unwrap();

        let written = super::super::write_every_box().expect("the tick writes every box");
        assert_eq!(written, boxes.len(), "the boxes that are there");
        let left = std::fs::read_dir(crate::state::boxes::of_box(&home, "web-gone")).unwrap();
        let left: Vec<_> = left.flatten().map(|e| e.path()).collect();
        assert!(left.is_empty(), "written for a box that is gone: {left:?}");

        // The tick lists boxes in the state directory's order, so the names are compared sorted.
        let sorted = |v: &RepoView| -> Vec<String> {
            let mut n: Vec<String> = names(v).into_iter().map(str::to_string).collect();
            n.sort();
            n
        };
        let view = |b: &str| -> (RepoView, String) {
            let text = std::fs::read_to_string(view_path(&crate::state::boxes::of_box(&home, b)))
                .unwrap_or_else(|e| panic!("{b} has no view: {e}"));
            (serde_json::from_str(&text).unwrap(), text)
        };
        for b in ["web-a", "web-b"] {
            let (v, text) = view(b);
            assert_eq!((v.repo.as_str(), v.box_name.as_str()), ("web", b), "{v:?}");
            assert_eq!(sorted(&v), vec!["web-a", "web-b", "web-gone"], "{v:?}");
            let destroyed: Vec<&str> = (v.boxes.iter())
                .filter(|b| b.destroyed)
                .map(|b| b.name.as_str())
                .collect();
            assert_eq!(destroyed, ["web-gone"], "which boxes are gone: {v:?}");
            for other in ["api-a", "web-c", "secret-feature", "j-api"] {
                assert!(!text.contains(other), "{b}'s view names {other}: {text}");
            }
        }
        for b in ["api-a", "web-c"] {
            let (v, text) = view(b);
            assert_eq!((v.repo.as_str(), v.box_name.as_str()), ("api", b), "{v:?}");
            assert_eq!(sorted(&v), vec!["api-a", "web-c"], "{v:?}");
            for other in ["web-a", "web-b", "lane/pay", "j-web"] {
                assert!(!text.contains(other), "{b}'s view names {other}: {text}");
            }
        }

        // The same tick with a queue it cannot read (SKEIN-2044).
        std::fs::write(crate::jobs::queue_path(), "{\"jobs\": [").unwrap();
        super::super::write_every_box().expect("the tick writes every box");
        let (v, _) = view("web-a");
        assert_eq!(v.unread, crate::jobs::UNREAD_IN_A_BOX, "{v:?}");
        assert!(v.boxes.iter().all(|b| b.jobs_unread), "{v:?}");
    }
}

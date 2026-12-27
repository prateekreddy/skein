//! What no box owns: running containers that carry no box's label, or a gone box's, and the
//! cgroups of boxes that no longer exist.
//!
//! **The containers are reported and never touched.** skein did not start them, or started them
//! for a box that is gone, and it cannot tell a forgotten database from one somebody is using.
//! The owner decides (box-plugin.md, question 6): the report offers `docker stop` and
//! `docker rm -f` as commands to copy, and nothing here runs either. The only docker verbs this
//! file sends are `ps` and `inspect`, which
//! `the_reconciler_asks_docker_questions_and_never_stops_or_removes_anything` holds it to.
//!
//! **A gone box's cgroup is removed only once it is empty.** An empty cgroup costs nothing and is
//! safe to remove. If a box is later given the same name, it would otherwise start under the old
//! box's limits. A cgroup that still holds processes is never touched. It goes on the report,
//! with the command that shows what is in it and the one that would end it, both for a person to
//! run.
//!
//! One pass every [`RECONCILE_EVERY`], on the server's `unowned` reconciler ([`reconcile_unowned`]). The health
//! report reads what the last pass found ([`unowned_report`]), because it is polled and a polled
//! endpoint must not spawn `docker`, and leaves out what has ended since ([`Found::still`]), which
//! a few reads of `/proc` and the cgroup tree say.

use super::*;
use crate::place::Way;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// How often the pass runs. A leftover container or cgroup is a slow leak and not an emergency, so
/// ten minutes is soon enough. `docker inspect --size` walks each container's writable layer, which
/// is not something to do every few seconds.
pub const RECONCILE_EVERY: Duration = Duration::from_secs(10 * 60);

/// One running container, as `docker inspect` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    /// Its name, without docker's leading `/`.
    pub name: String,
    /// The [`CONTAINER_LABEL`] it carries, or `None` for none, or for one no box can be named by:
    /// whoever starts a container writes its labels, and this one is said to the person.
    pub label: Option<String>,
    /// Its init process, which is how its cgroup, and so its memory, is found.
    pub pid: u32,
    /// Its writable layer (`SizeRw`), in bytes: what removing it would free on disk.
    pub disk_bytes: u64,
}

/// A running container that belongs to no box, and what it is using.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unowned {
    pub name: String,
    /// The box its label names, when that box no longer exists. `None` for a container with no
    /// label at all.
    pub gone_box: Option<String>,
    /// `memory.current` of its cgroup, or `None` when that could not be read.
    pub memory_bytes: Option<u64>,
    pub disk_bytes: u64,
    /// Its init process and what `/proc/<pid>/cgroup` said of it, which is how it is later seen to
    /// have ended; a number used again is in another cgroup. `None` when that could not be read.
    pub init: Option<(u32, String)>,
}

/// A gone box's cgroup that still holds processes, so it was left where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleCgroup {
    /// The box it was made for.
    pub owner: String,
    /// Where it is in the sandbox, as a person would type it: under `/sys/fs/cgroup`.
    pub path: String,
    /// Processes in it and in every cgroup under it.
    pub procs: usize,
    /// Its `memory.current`, which counts everything under it, or `None` when that could not be
    /// read.
    pub memory_bytes: Option<u64>,
}

/// What one pass found and left as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// `Err` when docker did not answer.
    pub containers: Result<Vec<Unowned>, String>,
    pub held: Vec<StaleCgroup>,
}

impl Found {
    /// What of this still runs, by reading and by nothing else: no question to docker, and nothing
    /// removed. What began since is for the next pass to find.
    pub fn still(mut self, cgroup_root: &Path, proc_root: &Path) -> Found {
        if let Ok(containers) = &mut self.containers {
            containers.retain(|c| {
                c.init
                    .as_ref()
                    .is_none_or(|(pid, was)| membership(*pid, proc_root).as_ref() == Some(was))
            });
        }
        self.held.retain_mut(|stale| {
            let rel = stale.path.trim_start_matches("/sys/fs/cgroup/");
            let dir = cgroup_root.join(rel);
            if !dir.is_dir() {
                return false;
            }
            stale.procs = procs_in(&dir);
            stale.memory_bytes = memory_current(&dir);
            stale.procs > 0
        });
        self
    }

    /// [`unowned_said`] of it.
    fn said(&self) -> Vec<Said> {
        unowned_said(&self.containers, &self.held, &fleet_sandbox())
    }
}

/// What one pass did to the cgroups of gone boxes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reclaimed {
    /// Removed, because they were empty. As paths under `/sys/fs/cgroup`.
    pub removed: Vec<String>,
    /// Left in place, because they still hold processes.
    pub held: Vec<StaleCgroup>,
}

/// One thing a pass found, as the Fleet page (`leftRunning`, cockpit/src/leftrunning.mjs) and
/// `skein doctor` ([`unowned_printed`]) say it, and the commands that go under it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<Offer>,
}

/// A command for a person to copy. **There is no button for any of these**: the owner declined
/// one, and this file never runs what it offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    /// The words before the command, ending in a colon.
    pub lead: String,
    pub command: String,
    /// Running it destroys something, which is said beside it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destructive: bool,
}

/// Ask docker something: its arguments in, its stdout out.
pub type Docker<'a> = &'a mut dyn FnMut(&[&str]) -> Result<String, String>;

/// Remove one cgroup directory, and say whether it went.
pub type Rmdir<'a> = &'a mut dyn FnMut(&Path) -> bool;

/// Every running container, with what the report needs of each. Two questions to docker, `ps`
/// and `inspect`, and nothing else.
///
/// Each field is printed as JSON, so a name or label containing a tab or a quote cannot shift the
/// columns. `--size` is what fills in `SizeRw`.
pub fn running_containers(docker: Docker) -> Result<Vec<Container>, String> {
    let ids = docker(&["ps", "-q", "--no-trunc"])?;
    let ids: Vec<&str> = ids.split_whitespace().collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let format = format!(
        "{{{{json .Name}}}} {{{{json (index .Config.Labels \"{CONTAINER_LABEL}\")}}}} \
         {{{{json .State.Pid}}}} {{{{json .SizeRw}}}}"
    );
    let mut args = vec!["inspect", "--size", "--format", format.as_str()];
    args.extend(ids);
    Ok(parse_inspect(&docker(&args)?))
}

/// Read what [`running_containers`]' `inspect` printed: one line per container, four JSON values.
/// A line that does not read is skipped. That is a container that exited between the two
/// questions, and there is nothing left of it to report.
fn parse_inspect(text: &str) -> Vec<Container> {
    text.lines()
        .filter_map(|line| {
            let values: Vec<serde_json::Value> = serde_json::Deserializer::from_str(line)
                .into_iter::<serde_json::Value>()
                .collect::<Result<_, _>>()
                .ok()?;
            let [name, label, pid, size] = values.as_slice() else {
                return None;
            };
            Some(Container {
                name: name.as_str()?.trim_start_matches('/').to_string(),
                label: label
                    .as_str()
                    .map(str::trim)
                    .filter(|l| valid_name(l))
                    .map(str::to_string),
                pid: pid.as_u64()? as u32,
                disk_bytes: size.as_u64().unwrap_or(0),
            })
        })
        .collect()
}

/// A process's memory, read from the cgroup it is in: `/proc/<pid>/cgroup` names it, and its
/// `memory.current` counts it. This works wherever the container's cgroup is, whichever parent it
/// asked for, which is why the path is not worked out from the container's id.
pub fn container_memory(pid: u32, proc_root: &Path, cgroup_root: &Path) -> Option<u64> {
    let membership = membership(pid, proc_root)?;
    let path = membership
        .lines()
        .find_map(|l| l.strip_prefix("0::"))?
        .trim()
        .trim_start_matches('/');
    memory_current(&cgroup_root.join(path))
}

/// `/proc/<pid>/cgroup`, or `None` for a process that is not there.
fn membership(pid: u32, proc_root: &Path) -> Option<String> {
    std::fs::read_to_string(proc_root.join(pid.to_string()).join("cgroup")).ok()
}

fn memory_current(dir: &Path) -> Option<u64> {
    std::fs::read_to_string(dir.join("memory.current"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// The running containers that belong to no box: no label, or a label naming a box that is not
/// in `live`.
pub fn unowned_containers(
    running: Vec<Container>,
    live: &BTreeSet<String>,
    memory: impl Fn(u32) -> Option<u64>,
    membership: impl Fn(u32) -> Option<String>,
) -> Vec<Unowned> {
    running
        .into_iter()
        .filter(|c| !c.label.as_ref().is_some_and(|b| live.contains(b)))
        .map(|c| Unowned {
            memory_bytes: memory(c.pid),
            init: membership(c.pid).map(|said| (c.pid, said)),
            gone_box: c.label,
            name: c.name,
            disk_bytes: c.disk_bytes,
        })
        .collect()
}

/// Is this directory name one docker made for a container, rather than one made for a box?
///
/// `cgroupfs` names a container's cgroup after its 64-hex id and `systemd` after
/// `docker-<id>.scope`. Those are docker's to create and remove, and a container being started has
/// an empty one for a moment, so removing it would break the start. A box's cgroup under
/// `containers` is named after the box by the docker shim's `--cgroup-parent`.
fn made_by_docker(name: &str) -> bool {
    let hex = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    hex(name) || name.ends_with(".scope") || name.ends_with(".slice")
}

/// Every cgroup skein made for a box, whether the box exists or not: `skein/<box>` and
/// `skein/containers/<box>`, with the box each belongs to.
fn box_cgroups(cgroup_root: &Path) -> Vec<(String, PathBuf)> {
    let dirs = |at: PathBuf| -> Vec<(String, PathBuf)> {
        std::fs::read_dir(&at)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| Some((e.file_name().to_str()?.to_string(), e.path())))
            .collect()
    };
    let skein = cgroup_root.join("skein");
    let boxes = cgroup_root.join(boxes_cgroup_rel());
    let mut found: Vec<(String, PathBuf)> = dirs(boxes)
        .into_iter()
        .filter(|(name, _)| name != "containers")
        .chain(
            dirs(skein.join("containers"))
                .into_iter()
                .filter(|(name, _)| !made_by_docker(name)),
        )
        .filter(|(name, _)| valid_name(name))
        .collect();
    // A rootless daemon's: each box's slice under agent's user manager's skein-containers.slice
    // (SKEIN-2016), named for the box as `container_cgroup_parent` escapes it.
    if docker_rootless() {
        let slices = cgroup_root.join(containers_cgroup_rel_for(true));
        found.extend(dirs(slices).into_iter().filter_map(|(dir, path)| {
            let name = systemd_unescape(
                dir.strip_prefix("skein-containers-")?
                    .strip_suffix(".slice")?,
            )?;
            valid_name(&name).then_some((name, path))
        }));
    }
    found.sort();
    found
}

/// A cgroup and every cgroup under it, the deepest first, which is the order `rmdir` needs.
fn subtree_deepest_first(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            out.extend(subtree_deepest_first(&entry.path()));
        }
    }
    out.push(dir.to_path_buf());
    out
}

/// How many processes are in a cgroup and every cgroup under it. An unreadable `cgroup.procs`
/// counts as one process, so a cgroup skein cannot see into is one it leaves alone.
fn procs_in(dir: &Path) -> usize {
    subtree_deepest_first(dir)
        .iter()
        .map(|d| match std::fs::read_to_string(d.join("cgroup.procs")) {
            Ok(text) => text.lines().filter(|l| !l.trim().is_empty()).count(),
            Err(_) => 1,
        })
        .sum()
}

/// Remove the cgroups of gone boxes that are empty, and report the ones that are not.
///
/// **Empty means no process anywhere in the subtree.** The kernel refuses to `rmdir` a populated
/// cgroup anyway. The check is here as well because the kernel refuses only the cgroup it is
/// given: a subtree whose leaves are empty and whose middle is not would lose its leaves before
/// the refusal. And because a cgroup holding processes is the one the owner needs to hear about.
/// Children go first, since a cgroup with a child cannot be removed.
pub fn reclaim(cgroup_root: &Path, live: &BTreeSet<String>, rmdir: Rmdir) -> Reclaimed {
    let mut out = Reclaimed::default();
    for (owner, dir) in box_cgroups(cgroup_root) {
        if live.contains(&owner) {
            continue;
        }
        let shown = format!(
            "/sys/fs/cgroup/{}",
            dir.strip_prefix(cgroup_root).unwrap_or(&dir).display()
        );
        let procs = procs_in(&dir);
        if procs > 0 {
            out.held.push(StaleCgroup {
                memory_bytes: memory_current(&dir),
                owner,
                path: shown,
                procs,
            });
            continue;
        }
        if subtree_deepest_first(&dir).iter().all(|d| rmdir(d)) {
            out.removed.push(shown);
        }
    }
    out
}

/// Memory as it is said: `210M` under a gigabyte, `1.4G` from one up, and `?` when it could not be
/// read.
fn memory(bytes: Option<u64>) -> String {
    match bytes.map(|b| b / (1024 * 1024)) {
        None => "?".into(),
        Some(mib) if mib < 1024 => format!("{mib}M"),
        Some(mib) => gib(mib),
    }
}

/// Disk as it is said, `0.4G`.
fn disk(bytes: u64) -> String {
    gib(bytes / (1024 * 1024))
}

/// MiB as `3.2G`, the form `health::gib` prints for the fleet disk row. Written out here rather
/// than called, because `fleet` does not depend on `health` (docs/modules.toml), and one line is
/// not worth a new edge.
fn gib(mib: u64) -> String {
    format!("{:.1}G", mib as f64 / 1024.0)
}

/// `a`, `a and b`, `a, b and c`.
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// A container name as a shell word. Docker allows only `[a-zA-Z0-9][a-zA-Z0-9_.-]*`, so this
/// quotes nothing in practice; it is here so a name docker did not check cannot become two words.
fn word(name: &str) -> String {
    match valid_name(name) {
        true => name.to_string(),
        false => sh_quote(name),
    }
}

/// The command that shows the processes in a gone box's cgroup **and every cgroup under it**,
/// which is what the count beside it counts ([`procs_in`]): each one's number and command line.
///
/// The cgroup's own `cgroup.procs` is not enough: the launcher puts a box's processes in the leaf
/// `<box>/box` and a granted job's in `<box>/job-<id>` (SKEIN-1419), so the box's own file is empty
/// (SKEIN-1427), and under `skein/containers/<box>` docker and the containers make their own, so the
/// depth is not skein's to know and `find` reads every one. When the last has ended by itself, `ps`
/// is given no number and says so.
///
/// **A command line is written by whoever ran it**, a box included, so it is shown only here, in the
/// person's own terminal, by a `ps` that passes no control character on. skein never reads one
/// for the page or for doctor.
///
/// Quoted as [`end_procs`] is, for the same two shells.
fn see_procs(path: &str) -> String {
    let script = format!(
        "ps -o pid,args -p $(find {} -name cgroup.procs -exec cat {{}} +)",
        path_word(path)
    );
    format!("sh -c {}", sh_quote(&script))
}

/// The command that ends every process the count beside it counts: `1` written to the gone box's
/// own `cgroup.kill`. On cgroup v2 that kills the cgroup **and every cgroup under it**, `box/`,
/// `job-<id>/` and a container's nested cgroups alike, so one write covers the whole subtree that
/// [`procs_in`] counts, and the kernel deals with forks made while it runs.
///
/// `sudo`, because `cgroup.kill` is root's. [`stale_offers`] puts the way in from the host before it,
/// because the cgroup is in the sandbox and the person reading this is not. The redirect needs a shell, so there are two to quote for:
/// the path is one word for the `sh -c` run as root ([`path_word`]), and that whole script is one
/// word for the person's shell. A path made of box names is quoted by neither, so the command
/// reads as it always has; any other path can no longer split, or leave the quotes, as root
/// (SKEIN-1849).
fn end_procs(path: &str) -> String {
    let script = format!("echo 1 > {}", path_word(&format!("{path}/cgroup.kill")));
    format!("sudo sh -c {}", sh_quote(&script))
}

/// The commands under a gone box's cgroup. With no way into the machine from the host, as with
/// skein's VM, there is nothing to look with, and what ends the processes is a restart of the whole
/// machine: a box cannot do either, since its namespace hides every other's cgroup.
fn stale_offers(way: &Way, sandbox: &str, stale: &StaleCgroup) -> Vec<Offer> {
    let one = stale.procs == 1;
    let Some(exec) = way.exec else {
        return vec![Offer {
            lead: format!(
                "restarting the {} ends {}, and everything running in every box:",
                way.machine,
                if one { "it" } else { "them" }
            ),
            command: (way.restart)(sandbox),
            destructive: true,
        }];
    };
    vec![
        Offer {
            lead: format!("see {}:", if one { "it" } else { "them" }),
            command: exec(sandbox, &see_procs(&stale.path)),
            destructive: false,
        },
        Offer {
            lead: match one {
                true => "if it is yours to end:".into(),
                false => "if they are yours to end:".into(),
            },
            command: exec(sandbox, &end_procs(&stale.path)),
            destructive: true,
        },
    ]
}

/// A path as one shell word: as it is when it holds only the characters a cgroup path made of box
/// names has, and quoted when it holds anything else.
fn path_word(path: &str) -> String {
    let plain = !path.is_empty()
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'));
    match plain {
        true => path.to_string(),
        false => sh_quote(path),
    }
}

/// What one pass found, empty when it found nothing. `containers` is `Err` when docker did not
/// answer, which is said: it is not the same as finding none.
pub fn unowned_said(
    containers: &Result<Vec<Unowned>, String>,
    held: &[StaleCgroup],
    sandbox: &str,
) -> Vec<Said> {
    let way = Way::here();
    let mut said = match containers {
        Err(_) => vec![Said {
            text: "docker did not answer, so skein cannot say which containers belong to no box"
                .into(),
            offers: Vec::new(),
        }],
        Ok(found) if found.is_empty() => Vec::new(),
        Ok(found) => containers_said(found, way, sandbox),
    };
    for stale in held {
        let (run, count) = match stale.procs {
            1 => ("1 of its processes still runs".to_string(), "It counts"),
            n => (format!("{n} of its processes still run"), "They count"),
        };
        said.push(Said {
            text: format!(
                "{} no longer exists, but {run}, using {} of memory. {count} against the fleet's \
                 memory.",
                stale.owner,
                memory(stale.memory_bytes),
            ),
            offers: stale_offers(way, sandbox, stale),
        });
    }
    said
}

/// What a pass found, as `skein doctor` prints it: each thing under a `!`, never a ✗, because
/// nothing here is broken, with its commands on lines of their own. `None` is that no pass has been
/// made, and is said as that.
pub fn unowned_printed(said: Option<&[Said]>) -> String {
    const LABEL: &str = "left running ";
    let pad = " ".repeat(14);
    let Some(said) = said else {
        return format!("\x1b[2m·\x1b[0m {LABEL} skein has not looked for this yet");
    };
    if said.is_empty() {
        return format!(
            "\x1b[32m✓\x1b[0m {LABEL} every running container belongs to a box, and no deleted \
             box's processes still run"
        );
    }
    let mut lines = Vec::new();
    for Said { text, offers } in said {
        lines.push(format!("\x1b[33m!\x1b[0m {LABEL} {text}"));
        for o in offers {
            lines.push(format!("\x1b[2m{pad}→ {}\x1b[0m", o.lead));
            lines.push(format!("{pad}  {}", o.command));
            if o.destructive {
                lines.push(format!("\x1b[2m{pad}  {DESTROYS}\x1b[0m"));
            }
        }
    }
    lines.join("\n")
}

/// What is said beside a command that destroys something, here and on the Fleet page.
const DESTROYS: &str = "destroys something — copy it and run it yourself";

/// The paragraphs about containers that belong to no box, and the two commands under them.
fn containers_said(found: &[Unowned], way: &Way, sandbox: &str) -> Vec<Said> {
    let items: Vec<String> = found
        .iter()
        .enumerate()
        .map(|(i, u)| match i {
            0 => format!(
                "{} ({} memory, {} on disk)",
                u.name,
                memory(u.memory_bytes),
                disk(u.disk_bytes)
            ),
            _ => format!(
                "{} ({}, {})",
                u.name,
                memory(u.memory_bytes),
                disk(u.disk_bytes)
            ),
        })
        .collect();
    let first = match found.len() {
        1 => format!(
            "1 container belongs to no box skein can name: {}. Stopping or destroying a box never \
             stops it, and what it uses counts against every box.",
            items[0]
        ),
        n => format!(
            "{n} containers belong to no box skein can name: {}, {} memory and {} disk in all. \
             Stopping or destroying a box never stops them, and what they use counts against \
             every box.",
            and_list(&items),
            // Unknown if any one of them is: a total that left one out would be a smaller number
            // than the truth, printed as though it were the truth.
            memory(found.iter().map(|u| u.memory_bytes).sum()),
            disk(found.iter().map(|u| u.disk_bytes).sum()),
        ),
    };
    let names = found
        .iter()
        .map(|u| word(&u.name))
        .collect::<Vec<_>>()
        .join(" ");
    let one = found.len() == 1;
    // Every box shares the one daemon, so with no way in from the host a box's own shell reaches
    // these; the variable is what its `docker` asks for before touching a container that is not the
    // box's (`docker-shim.sh`).
    let place = match way.exec {
        Some(_) => "",
        None => " in any box's Shell tab",
    };
    let run = |docker: String| match way.exec {
        Some(exec) => exec(sandbox, &docker),
        None => format!("SKEIN_DOCKER_ANY_BOX=1 {docker}"),
    };
    let offers = vec![
        Offer {
            lead: match one {
                true => format!("stopping keeps it and frees its memory{place}:"),
                false => format!("stopping keeps them and frees their memory{place}:"),
            },
            command: run(format!("docker stop {names}")),
            destructive: false,
        },
        Offer {
            lead: match one {
                true => "skein did not start it and does not remove it; if it is yours to delete:"
                    .into(),
                false => "skein did not start them and does not remove them; if they are yours \
                          to delete:"
                    .into(),
            },
            command: run(format!("docker rm -f {names}")),
            destructive: true,
        },
    ];
    let gone: Vec<String> = found
        .iter()
        .filter_map(|u| {
            let owner = u.gone_box.as_ref()?;
            Some(format!(
                "{} was started by {owner}, which no longer exists.",
                u.name
            ))
        })
        .collect();
    match gone.is_empty() {
        true => vec![Said {
            text: first,
            offers,
        }],
        false => vec![
            Said {
                text: first,
                offers: Vec::new(),
            },
            Said {
                text: format!(
                    "A container whose label names a gone box: {}",
                    gone.join(" ")
                ),
                offers,
            },
        ],
    }
}

/// One whole pass against the cgroup tree and `/proc` it is given: remove what is empty, and find
/// what is left. The set of live boxes is [`live_box_names`], which reads `$SKEIN_FLEET_ROOT` and
/// `$SKEIN_HOME/places`. A test pins both and hands in a scratch tree, and never reaches the live
/// `/sys/fs/cgroup/skein`.
///
/// **Nothing is removed when the fleet root or `places` cannot be read.** Every box would then look
/// gone, so the pass says why and removes nothing, and the report keeps whatever the previous pass
/// found.
pub fn reconcile_under(
    cgroup_root: &Path,
    proc_root: &Path,
    docker: Docker,
    rmdir: Rmdir,
) -> Result<Found, String> {
    // An absent fleet root is no boxes to `live_box_names`, and here it is a fleet that cannot be
    // seen: every cgroup would read as gone. So it is asked first, as it always was.
    let fleet = fleet_root();
    std::fs::read_dir(&fleet).map_err(|e| format!("{fleet} could not be listed: {e}"))?;
    // Either register unreadable stops the pass the same way (SKEIN-360): a box missing from
    // `live` reads as gone, and its cgroup would be reclaimed.
    let live = super::disk::live_box_names()?;
    let reclaimed = reclaim(cgroup_root, &live, rmdir);
    let containers = running_containers(docker).map(|running| {
        unowned_containers(
            running,
            &live,
            |pid| container_memory(pid, proc_root, cgroup_root),
            |pid| membership(pid, proc_root),
        )
    });
    Ok(Found {
        containers,
        held: reclaimed.held,
    })
}

/// What the last pass found, or `None` before the first one.
static LAST: std::sync::Mutex<Option<Found>> = std::sync::Mutex::new(None);

/// What the last pass found and still runs, for the health report. **Reads only**: the report is
/// polled, and a polled endpoint must not spawn `docker`. `None` until a pass has run.
pub fn unowned_report() -> Option<Vec<Said>> {
    let found = LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    let root = PathBuf::from(crate::util::cgroup_root());
    Some(found.still(&root, Path::new("/proc")).said())
}

/// The real `docker` ([`docker_program`], which refuses a test that has not named a fake), bounded,
/// because a wedged daemon is one of the things this reports on and must not hang the pass. A
/// non-zero exit that still printed something is kept: `inspect` exits 1 when one container of many
/// has just gone, and prints the rest.
fn real_docker(args: &[&str]) -> Result<String, String> {
    let out = crate::util::output_with_timeout_why(
        std::process::Command::new(docker_program()).args(args),
        Duration::from_secs(60),
    )?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    match out.status.success() || !stdout.trim().is_empty() {
        true => Ok(stdout),
        false => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

/// `rmdir` on cgroupfs, with `sudo` when skein is not allowed to itself. The launcher made these
/// cgroups with `sudo mkdir`, so they are root's.
fn real_rmdir(dir: &Path) -> bool {
    if std::fs::remove_dir(dir).is_ok() {
        return true;
    }
    crate::util::output_with_timeout(
        std::process::Command::new("sudo")
            .args(["-n", "rmdir"])
            .arg(dir),
        Duration::from_secs(15),
    )
    .is_some_and(|out| out.status.success())
}

/// One pass of the server's loop, against the cgroup root [`crate::util::cgroup_root`] chooses.
///
/// **Through the guard, because this pass removes cgroups** (SKEIN-1840). It took
/// `/sys/fs/cgroup` as a literal, so a test `skein-server` ran it against the machine's real tree
/// with the test fleet's empty box list: every real box's empty cgroup read as a gone box's and was
/// handed to `sudo -n rmdir`. A test now pins a scratch tree or a path where nothing is, and one
/// that pins nothing is refused before the tree is read.
///
/// `rmdir` is a parameter so a test can watch what would be removed; the server passes the real one.
fn live_pass(rmdir: Rmdir) -> Result<Option<Found>, String> {
    let root = PathBuf::from(crate::util::cgroup_root());
    if !root.join(boxes_cgroup_rel()).is_dir() {
        return Ok(None);
    }
    reconcile_under(&root, Path::new("/proc"), &mut real_docker, rmdir).map(Some)
}

/// One pass, as the server's `unowned` reconciler runs it now and every [`RECONCILE_EVERY`]
/// (`crate::reconcile`, SKEIN-1516), what it found kept for [`unowned_report`]. A sandbox with no
/// `/sys/fs/cgroup/skein` has no boxes' cgroups and no fleet to reconcile, so the pass does nothing
/// there and the report has nothing. `Err` is why the boxes could not be listed.
pub fn reconcile_unowned() -> Result<(), String> {
    if let Some(found) = live_pass(&mut real_rmdir)? {
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
    }
    Ok(())
}

/// A look that removes nothing, for `skein doctor` with no server to ask.
pub fn look_for_unowned() -> Option<Vec<Said>> {
    let found = live_pass(&mut |_| false).ok()??;
    Some(found.said())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    const MIB: u64 = 1024 * 1024;
    const PG_ID: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const SCRATCH_ID: &str = "2222222222222222222222222222222222222222222222222222222222222222";
    const THING_ID: &str = "3333333333333333333333333333333333333333333333333333333333333333";

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A cgroup directory with a `cgroup.procs`, as cgroupfs always has one.
    fn cgroup(root: &Path, rel: &str, procs: &str) -> PathBuf {
        let dir = root.join(rel);
        write(&dir.join("cgroup.procs"), procs);
        dir
    }

    /// The tree every test here starts from, and what it is meant to show:
    ///
    /// * `skein/box-a`: a live box's cgroup, empty. Kept, because its box exists.
    /// * `skein/box-old`: a gone box's cgroup still holding three processes. Kept and reported.
    /// * `skein/box-gone` with a child, and `skein/containers/box-gone`: a gone box's, empty.
    ///   Removed, child first.
    /// * `skein/containers/<id>`: docker's own cgroups for three running containers, which are
    ///   docker's to remove and never skein's, even when empty.
    fn fleet_tree(root: &Path) {
        cgroup(root, "skein/box-a", "");
        let old = cgroup(root, "skein/box-old", "11\n12\n13\n");
        write(&old.join("memory.current"), &(180 * MIB).to_string());
        cgroup(root, "skein/box-gone", "");
        cgroup(root, "skein/box-gone/sub", "");
        cgroup(root, "skein/containers/box-gone", "");
        for (id, bytes) in [
            (PG_ID, 1_503_238_554u64),
            (SCRATCH_ID, 210 * MIB),
            (THING_ID, 64 * MIB),
        ] {
            let dir = cgroup(root, &format!("skein/containers/{id}"), "");
            write(&dir.join("memory.current"), &bytes.to_string());
        }
    }

    /// `/proc/<pid>/cgroup` for each container's init.
    fn proc_tree(root: &Path) {
        for (pid, id) in [(101, PG_ID), (102, SCRATCH_ID), (103, THING_ID)] {
            write(
                &root.join(pid.to_string()).join("cgroup"),
                &format!("0::/skein/containers/{id}\n"),
            );
        }
    }

    /// A docker that answers `ps` and `inspect` for three running containers and writes down
    /// every question it was asked:
    ///
    /// * `pg-scratch`, whose label names `box-old`, a box that no longer exists;
    /// * `a3f9c01e`, with no label at all;
    /// * `thing`, labelled for `box-a`, which exists. Never reported.
    fn fake_docker(
        asked: &mut Vec<Vec<String>>,
    ) -> impl FnMut(&[&str]) -> Result<String, String> + '_ {
        move |args: &[&str]| {
            asked.push(args.iter().map(|a| a.to_string()).collect());
            match args.first() {
                Some(&"ps") => Ok(format!("{PG_ID}\n{SCRATCH_ID}\n{THING_ID}\n")),
                Some(&"inspect") => Ok(format!(
                    "\"/pg-scratch\" \"box-old\" 101 {}\n\
                     \"/a3f9c01e\" \"\" 102 {}\n\
                     \"/thing\" \"box-a\" 103 {}\n",
                    3_435_973_837u64,
                    429_496_730u64,
                    5 * MIB
                )),
                _ => Err(format!(
                    "this fake docker answers ps and inspect, not {args:?}"
                )),
            }
        }
    }

    /// A stand-in for `rmdir` on cgroupfs, where a cgroup's own files go with it. It writes down
    /// what it removed.
    fn fake_rmdir(removed: &mut Vec<PathBuf>) -> impl FnMut(&Path) -> bool + '_ {
        move |dir: &Path| {
            removed.push(dir.to_path_buf());
            std::fs::remove_dir_all(dir).is_ok()
        }
    }

    /// A fleet with `box-a` in it and nothing else, pinned so nothing here reads the live one.
    /// The pins are undone when what this returns is dropped, a failing assertion included.
    fn pinned_fleet(home: &Path) -> EnvPins {
        let mut env = env_pins();
        env.set("SKEIN_HOME", home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        // With a tree: an empty directory is not a box (SKEIN-1242), and `box-a` is the live one.
        std::fs::create_dir_all(home.join("fleet/box-a/tree")).unwrap();
        save_config(&Config {
            fleet_sandbox: "example".into(),
            ..Config::default()
        })
        .unwrap();
        env
    }

    /// A gone box's cgroup is removed when it is empty, and one still holding processes is not.
    ///
    /// What makes it fail: dropping the `procs > 0` check sends `skein/box-old` to `rmdir` (the
    /// "holding processes" assertion). Dropping the `live` check removes `skein/box-a`. Treating
    /// docker's own id-named cgroups as a box's removes the empty container cgroup.
    #[test]
    fn an_empty_cgroup_of_a_gone_box_is_removed_and_one_still_holding_processes_is_kept() {
        let dir = tempdir();
        let root = dir.join("cgroup");
        fleet_tree(&root);
        cgroup(&root, &format!("skein/containers/{}", "4".repeat(64)), "");
        let live: BTreeSet<String> = ["box-a".to_string()].into();
        let mut removed = Vec::new();
        let got = reclaim(&root, &live, &mut fake_rmdir(&mut removed));

        assert!(
            !removed.contains(&root.join("skein/box-old")) && root.join("skein/box-old").is_dir(),
            "a cgroup still holding processes was removed: {removed:?}"
        );
        assert!(
            root.join("skein/box-a").is_dir(),
            "a live box's cgroup was removed: {removed:?}"
        );
        assert!(
            root.join("skein/containers").join("4".repeat(64)).is_dir(),
            "a cgroup docker made for a container was removed: {removed:?}"
        );
        assert_eq!(
            got.removed,
            vec![
                "/sys/fs/cgroup/skein/box-gone".to_string(),
                "/sys/fs/cgroup/skein/containers/box-gone".to_string(),
            ],
            "the empty cgroups of a gone box were not removed"
        );
        assert!(!root.join("skein/box-gone").exists());
        assert_eq!(
            removed.first(),
            Some(&root.join("skein/box-gone/sub")),
            "a cgroup's child has to go before it can"
        );
        assert_eq!(
            got.held,
            vec![StaleCgroup {
                owner: "box-old".into(),
                path: "/sys/fs/cgroup/skein/box-old".into(),
                procs: 3,
                memory_bytes: Some(180 * MIB),
            }],
            "the cgroup left in place is not the one reported"
        );
    }

    /// A cgroup skein cannot see into is one it leaves alone: a gone box's cgroup whose child has
    /// no readable `cgroup.procs` is kept, and reported as held, never removed as empty.
    ///
    /// What makes it fail: counting an unreadable `cgroup.procs` as no processes (`Err(_) => 0` in
    /// `procs_in`), after which the cgroup reads as empty and goes to `rmdir`.
    #[test]
    fn a_gone_boxs_cgroup_skein_cannot_see_into_is_kept_and_reported() {
        let dir = tempdir();
        let root = dir.join("cgroup");
        cgroup(&root, "skein/box-blind", "");
        // A child with no `cgroup.procs` at all: the simplest unreadable one on a fake tree.
        std::fs::create_dir_all(root.join("skein/box-blind/sub")).unwrap();
        let live: BTreeSet<String> = ["box-a".to_string()].into();
        let mut removed = Vec::new();
        let got = reclaim(&root, &live, &mut fake_rmdir(&mut removed));

        assert!(
            removed.is_empty() && root.join("skein/box-blind/sub").is_dir(),
            "a cgroup skein could not see into was removed as empty: {removed:?}"
        );
        assert_eq!(
            got.held
                .iter()
                .map(|h| h.owner.as_str())
                .collect::<Vec<_>>(),
            vec!["box-blind"],
            "a cgroup skein could not see into was not reported as held"
        );
    }

    /// **The command offered to see a gone box's processes shows every one the row counts**,
    /// run with real `sh` against a tree laid out as the launcher lays it out (SKEIN-1419): the
    /// box's own cgroup empty, its processes in the leaf `box` and a job's in `job-<id>`, and a
    /// container's cgroup with one of its own beneath it under `containers/<box>`. The fixture's
    /// root has a space and a `'` in it, so the command's quoting is run as well as read. A fake
    /// `sbx` on `PATH` runs what follows `exec <sandbox>`, as the real one does inside the sandbox.
    ///
    /// What makes it fail: reading only the box's own `cgroup.procs` (the command before
    /// SKEIN-1427), which prints nothing for the launcher's box and so fails "showed none of the
    /// processes it counts"; a glob one level down, which misses the container's nested cgroup and
    /// fails the same assertion for `containers/box-new`; or an unquoted path, which `sh` splits at
    /// the space.
    #[test]
    fn the_command_to_see_a_gone_boxs_processes_lists_every_cgroup_under_it() {
        let dir = tempdir();
        let root = dir.join("cg root's");
        // Four that run, each told apart by its command line.
        struct Sleeps(Vec<std::process::Child>);
        impl Drop for Sleeps {
            fn drop(&mut self) {
                for child in &mut self.0 {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        let mut sleeps = Sleeps(Vec::new());
        for secs in ["3101", "3102", "3201", "3301"] {
            let mut sleep = std::process::Command::new("sleep");
            sleeps.0.push(sleep.arg(secs).spawn().unwrap());
        }
        let pid = |n: usize| sleeps.0[n].id();
        cgroup(&root, "skein/box-new", "");
        let two = format!("{}\n{}\n", pid(0), pid(1));
        cgroup(&root, "skein/box-new/box", &two);
        cgroup(&root, "skein/box-new/job-7", &format!("{}\n", pid(2)));
        cgroup(&root, "skein/containers/box-new", "");
        let ctr = format!("skein/containers/box-new/{}", "5".repeat(64));
        cgroup(&root, &ctr, "");
        cgroup(
            &root,
            &format!("{ctr}/init.scope"),
            &format!("{}\n", pid(3)),
        );

        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        crate::testutil::write_executable(
            bin.join("sbx"),
            "#!/bin/sh\n[ \"$1\" = exec ] || exit 64\nshift 2\nexec \"$@\"\n",
        );
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );

        let got = reclaim(&root, &BTreeSet::new(), &mut |_: &Path| false);
        let counted: Vec<(&str, usize)> = got
            .held
            .iter()
            .map(|h| (h.path.as_str(), h.procs))
            .collect();
        assert_eq!(
            counted,
            vec![
                ("/sys/fs/cgroup/skein/box-new", 3),
                ("/sys/fs/cgroup/skein/containers/box-new", 1),
            ],
            "the fixture is not the one this test means: the counts are the premise"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("skein/box-new/cgroup.procs")).unwrap(),
            "",
            "the box's own cgroup.procs is meant to be empty, as the launcher leaves it"
        );

        for stale in &got.held {
            let rel = stale.path.strip_prefix("/sys/fs/cgroup/").unwrap();
            let here = StaleCgroup {
                path: root.join(rel).display().to_string(),
                ..stale.clone()
            };
            let row = unowned_said(&Ok(Vec::new()), std::slice::from_ref(&here), "example");
            let see = &row[0].offers[0];
            assert!(see.lead.starts_with("see "), "{see:?}");
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(&see.command)
                .env("PATH", &path)
                .output()
                .unwrap();
            // Under a heading, each line a number and a command line.
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let mut shown: Vec<String> = text
                .lines()
                .skip(1)
                .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                .collect();
            let mut want: Vec<String> = match rel {
                "skein/box-new" => vec![(0, "3101"), (1, "3102"), (2, "3201")],
                _ => vec![(3, "3301")],
            }
            .into_iter()
            .map(|(n, secs)| format!("{} sleep {secs}", pid(n)))
            .collect();
            shown.sort();
            want.sort();
            assert_eq!(
                shown,
                want,
                "the command showed none of the processes it counts, or not all of them, for {}: \
                 `{}` (status {}, stderr {})",
                stale.path,
                see.command,
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(
                shown.len(),
                stale.procs,
                "shown and counted differ: {}",
                stale.path
            );
        }
    }

    /// **The command offered to end a gone box's processes ends every one the row counts, and no
    /// other**, run with real `sh` against the launcher's layout (SKEIN-1849): the box's own cgroup
    /// empty, its processes in `box` and `job-<id>`, and a container's cgroup with one of its own
    /// beneath it under `containers/<box>`. The fixture's root has a space and a `'` in it, so both
    /// shells' quoting is run: the person's, and the `sh -c` that `sudo` runs. Fakes on `PATH`
    /// stand in for `sbx` (runs what follows `exec <sandbox>`), `sudo` (writes down what it was
    /// asked to run, then runs it) and `kill` (writes down its arguments). What the command ended
    /// is read back as the kernel would act on it: every pid handed to `kill`, and every process
    /// in the subtree of a cgroup whose `cgroup.kill` was written `1`, since on cgroup v2 that file
    /// kills the cgroup and all its descendants. The pids are above 2^22, the most Linux allows,
    /// so a `kill` that reached the real one could signal nothing.
    ///
    /// What makes it fail: the path unquoted inside `sh -c '…'` (the command before SKEIN-1849),
    /// whose `'` ends the person's quotes so nothing is ended; or a command that ends only what is
    /// one level down, which misses the container's nested cgroup and its process.
    #[test]
    fn the_command_to_end_a_gone_boxs_processes_ends_every_one_it_counts() {
        let dir = tempdir();
        let root = dir.join("cg root's");
        cgroup(&root, "skein/box-new", "");
        cgroup(&root, "skein/box-new/box", "9000101\n9000102\n");
        cgroup(&root, "skein/box-new/job-7", "9000201\n");
        cgroup(&root, "skein/containers/box-new", "");
        let ctr = format!("skein/containers/box-new/{}", "5".repeat(64));
        cgroup(&root, &ctr, "");
        cgroup(&root, &format!("{ctr}/init.scope"), "9000301\n");

        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let sudo_log = dir.join("sudo.log");
        let kill_log = dir.join("kill.log");
        for (name, body) in [
            (
                "sbx",
                "#!/bin/sh\n[ \"$1\" = exec ] || exit 64\nshift 2\nexec \"$@\"\n".to_string(),
            ),
            (
                "sudo",
                format!(
                    "#!/bin/sh\nprintf '%s\\n' \"$1\" >> {}\nexec \"$@\"\n",
                    sh_quote(&sudo_log.display().to_string())
                ),
            ),
            (
                "kill",
                format!(
                    "#!/bin/sh\nfor a; do printf '%s\\n' \"$a\"; done >> {}\n",
                    sh_quote(&kill_log.display().to_string())
                ),
            ),
        ] {
            crate::testutil::write_executable(bin.join(name), &body);
        }
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );

        // Every pid in a cgroup's subtree, as the kernel's recursive `cgroup.kill` reaches them.
        fn pids_under(dir: &Path) -> Vec<String> {
            subtree_deepest_first(dir)
                .iter()
                .flat_map(|d| {
                    std::fs::read_to_string(d.join("cgroup.procs"))
                        .unwrap_or_default()
                        .split_whitespace()
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .collect()
        }

        let got = reclaim(&root, &BTreeSet::new(), &mut |_: &Path| false);
        let counted: Vec<(&str, usize)> = got
            .held
            .iter()
            .map(|h| (h.path.as_str(), h.procs))
            .collect();
        assert_eq!(
            counted,
            vec![
                ("/sys/fs/cgroup/skein/box-new", 3),
                ("/sys/fs/cgroup/skein/containers/box-new", 1),
            ],
            "the fixture is not the one this test means: the counts are the premise"
        );

        for stale in &got.held {
            let rel = stale.path.strip_prefix("/sys/fs/cgroup/").unwrap();
            let here = StaleCgroup {
                path: root.join(rel).display().to_string(),
                ..stale.clone()
            };
            let row = unowned_said(&Ok(Vec::new()), std::slice::from_ref(&here), "example");
            let end = &row[0].offers[1];
            assert!(end.lead.contains("yours to end"), "{end:?}");
            for log in [&sudo_log, &kill_log] {
                let _ = std::fs::remove_file(log);
            }
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(&end.command)
                .env("PATH", &path)
                .output()
                .unwrap();

            let mut ended: Vec<String> = std::fs::read_to_string(&kill_log)
                .unwrap_or_default()
                .lines()
                .filter(|a| !a.starts_with('-'))
                .map(str::to_string)
                .collect();
            let mut written = Vec::new();
            for d in subtree_deepest_first(&root) {
                let kill = d.join("cgroup.kill");
                if let Ok(text) = std::fs::read_to_string(&kill) {
                    std::fs::remove_file(&kill).unwrap();
                    written.push(d.strip_prefix(&root).unwrap().display().to_string());
                    if text.trim() == "1" {
                        ended.extend(pids_under(&d));
                    }
                }
            }
            ended.sort();
            ended.dedup();
            let want: Vec<&str> = match rel {
                "skein/box-new" => vec!["9000101", "9000102", "9000201"],
                _ => vec!["9000301"],
            };
            assert_eq!(
                ended,
                want,
                "the command did not end exactly the processes the row counts for {}: `{}` \
                 (status {}, stderr {}, cgroup.kill written in {written:?})",
                stale.path,
                end.command,
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(ended.len(), stale.procs, "ended and counted differ");
            assert_eq!(
                std::fs::read_to_string(&sudo_log).unwrap_or_default(),
                "sh\n",
                "the ending did not run as root, through one `sudo sh`: `{}`",
                end.command
            );
        }
    }

    /// The row says what the owner approved, word for word, about the fixture above: the example
    /// in the approved wording, built for real from a fake docker, `/proc` and cgroupfs.
    ///
    /// What makes it fail: a container labelled for a live box being reported (`thing` would
    /// appear), a size read from the wrong place, or any change to the approved words.
    #[test]
    fn the_row_says_what_the_owner_approved_about_what_no_box_owns() {
        let _g = env_lock();
        let home = tempdir();
        let _env = pinned_fleet(&home);
        let root = home.join("cgroup");
        let proc_root = home.join("proc");
        fleet_tree(&root);
        proc_tree(&proc_root);
        let mut asked = Vec::new();
        let mut removed = Vec::new();
        let row = reconcile_under(
            &root,
            &proc_root,
            &mut fake_docker(&mut asked),
            &mut fake_rmdir(&mut removed),
        )
        .expect("a pinned fleet root reads, so the pass runs")
        .said();

        let offer = |lead: &str, command: &str, destructive: bool| Offer {
            lead: lead.into(),
            command: command.into(),
            destructive,
        };
        assert_eq!(
            row,
            vec![
                Said {
                    text: "2 containers belong to no box skein can name: pg-scratch (1.4G \
                               memory, 3.2G on disk) and a3f9c01e (210M, 0.4G), 1.6G memory and \
                               3.6G disk in all. Stopping or destroying a box never stops them, \
                               and what they use counts against every box."
                        .into(),
                    offers: vec![],
                },
                Said {
                    text: "A container whose label names a gone box: pg-scratch was started \
                               by box-old, which no longer exists."
                        .into(),
                    offers: vec![
                        offer(
                            "stopping keeps them and frees their memory:",
                            "sbx exec example docker stop pg-scratch a3f9c01e",
                            false,
                        ),
                        offer(
                            "skein did not start them and does not remove them; if they are \
                                 yours to delete:",
                            "sbx exec example docker rm -f pg-scratch a3f9c01e",
                            true,
                        ),
                    ],
                },
                Said {
                    text: "box-old no longer exists, but 3 of its processes still run, using \
                               180M of memory. They count against the fleet's memory."
                        .into(),
                    offers: vec![
                        offer(
                            "see them:",
                            "sbx exec example sh -c 'ps -o pid,args -p $(find \
                                 /sys/fs/cgroup/skein/box-old -name cgroup.procs -exec cat {} +)'",
                            false
                        ),
                        offer(
                            "if they are yours to end:",
                            "sbx exec example sudo sh -c 'echo 1 > \
                                 /sys/fs/cgroup/skein/box-old/cgroup.kill'",
                            true,
                        ),
                    ],
                },
            ]
        );
        assert!(
            !root.join("skein/box-gone").exists() && root.join("skein/box-a").is_dir(),
            "the pass did not reclaim against the pinned fleet's own boxes: {removed:?}"
        );
    }

    /// **What a person ended is not said again, and what still runs is** (SKEIN-2135), before another
    /// pass and with nothing asked of docker or removed.
    ///
    /// What would make it fail: a container whose init is gone, or whose number another process has
    /// now, still named; a cgroup with nothing in it, or removed, still said; a count from the pass;
    /// or one that could not be read at the pass taken for ended.
    #[test]
    fn what_has_ended_since_the_pass_is_not_said() {
        let _g = env_lock();
        let home = tempdir();
        let _env = pinned_fleet(&home);
        let (root, proc_root) = (home.join("cgroup"), home.join("proc"));
        fleet_tree(&root);
        proc_tree(&proc_root);
        let (mut asked, mut removed) = (Vec::new(), Vec::new());
        let mut found = reconcile_under(
            &root,
            &proc_root,
            &mut fake_docker(&mut asked),
            &mut fake_rmdir(&mut removed),
        )
        .unwrap();
        found.containers.as_mut().unwrap().push(Unowned {
            name: "unseen".into(),
            gone_box: None,
            memory_bytes: None,
            disk_bytes: 0,
            init: None,
        });
        let names = |found: &Found| -> Vec<String> {
            let containers = found.containers.as_ref().unwrap().iter();
            containers.map(|c| c.name.clone()).collect()
        };
        let still = || found.clone().still(&root, &proc_root);
        assert_eq!(still(), found, "nothing ended and something went");

        std::fs::remove_dir_all(proc_root.join("101")).unwrap();
        write(&root.join("skein/box-old/cgroup.procs"), "12\n");
        let one = still();
        assert_eq!(names(&one), ["a3f9c01e", "unseen"]);
        assert_eq!(one.held[0].procs, 1);

        write(&proc_root.join("102/cgroup"), "0::/user.slice\n");
        write(&root.join("skein/box-old/cgroup.procs"), "");
        let none = still();
        assert_eq!((names(&none), none.held), (vec!["unseen".into()], vec![]));
        assert!(root.join("skein/box-old").is_dir(), "a look removed it");
        std::fs::remove_dir_all(root.join("skein/box-old")).unwrap();
        assert_eq!(still().held, []);
    }

    /// **In skein's VM, where the host has no way in, what no box owns is acted on from a box's
    /// shell or by a restart** (SKEIN-2079). What would make it fail: `sbx exec` offered there; a
    /// container command `docker-shim.sh` refuses; or the restart not marked as ending work.
    #[test]
    fn a_vm_fleet_is_offered_what_it_can_run_about_what_no_box_owns() {
        let found = [Unowned {
            name: "pg-scratch".into(),
            gone_box: None,
            memory_bytes: None,
            disk_bytes: 0,
            init: None,
        }];
        let stale = StaleCgroup {
            owner: "box-old".into(),
            path: "/sys/fs/cgroup/skein/box-old".into(),
            procs: 3,
            memory_bytes: None,
        };
        let vm = &crate::place::OWN_VM;
        let mut offers: Vec<Offer> = containers_said(&found, vm, "example")
            .into_iter()
            .flat_map(|said| said.offers)
            .collect();
        offers.extend(stale_offers(vm, "example", &stale));
        let commands: Vec<(&str, bool)> = offers
            .iter()
            .map(|o| (o.command.as_str(), o.destructive))
            .collect();
        assert_eq!(
            commands,
            [
                ("SKEIN_DOCKER_ANY_BOX=1 docker stop pg-scratch", false),
                ("SKEIN_DOCKER_ANY_BOX=1 docker rm -f pg-scratch", true),
                ("skein-fleet stop && skein-fleet start", true),
            ]
        );
        assert!(offers[0].lead.contains("Shell tab"), "{}", offers[0].lead);
    }

    /// **On an Incus fleet each command reaches the program it names, whole** (SKEIN-2126): run here
    /// through stand-ins for `incus`, `docker`, `sudo`, `find` and `ps` that say what they were given.
    ///
    /// What would make it fail: a command put after what [`Way::exec`] returns rather than into it.
    /// `su -c` takes one word, so `docker` ran alone, and nothing was stopped.
    #[test]
    fn an_incus_fleets_commands_arrive_whole() {
        let dir = tempdir();
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // `incus exec <name> -- su - agent -c <command>`, as `su` runs it.
        crate::testutil::write_executable(
            bin.join("incus"),
            "#!/bin/sh\nshift 7\nexec sh -c \"$@\"\n",
        );
        for program in ["docker", "sudo", "find", "ps"] {
            let says = format!("#!/bin/sh\necho {program} \"$@\"\n");
            crate::testutil::write_executable(bin.join(program), &says);
        }
        let found = ["pg-scratch", "a3f9c01e"].map(|name| Unowned {
            name: name.into(),
            gone_box: None,
            memory_bytes: None,
            disk_bytes: 0,
            init: None,
        });
        let stale = StaleCgroup {
            owner: "box-old".into(),
            path: "/sys/fs/cgroup/skein/box-old".into(),
            procs: 3,
            memory_bytes: None,
        };
        let incus = &crate::place::INCUS;
        let said = containers_said(&found, incus, "example");
        let mut offers: Vec<Offer> = said.into_iter().flat_map(|s| s.offers).collect();
        offers.extend(stale_offers(incus, "example", &stale));
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let ran: Vec<String> = offers
            .iter()
            .map(|o| {
                let out = std::process::Command::new("sh")
                    .args(["-c", &o.command])
                    .env("PATH", &path)
                    .output()
                    .unwrap();
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            })
            .collect();
        assert_eq!(
            ran,
            [
                "docker stop pg-scratch a3f9c01e",
                "docker rm -f pg-scratch a3f9c01e",
                "ps -o pid,args -p find /sys/fs/cgroup/skein/box-old -name cgroup.procs -exec cat {} +",
                "sudo sh -c echo 1 > /sys/fs/cgroup/skein/box-old/cgroup.kill",
            ],
            "{offers:?}"
        );
    }

    /// **The reconciler never calls `docker stop` or `docker rm`**, or anything else that
    /// changes a container. The owner declined a Stop button so that this could stay true.
    ///
    /// Every question the pass asks docker is written down by the fake, and each one's verb has
    /// to be `ps` or `inspect`. What makes it fail: any call to `docker stop`, `rm`, `kill`,
    /// `pause` or `update` anywhere in the pass, which is the named assertion below.
    #[test]
    fn the_reconciler_asks_docker_questions_and_never_stops_or_removes_anything() {
        let _g = env_lock();
        let home = tempdir();
        let _env = pinned_fleet(&home);
        let root = home.join("cgroup");
        let proc_root = home.join("proc");
        fleet_tree(&root);
        proc_tree(&proc_root);
        let mut asked = Vec::new();
        let mut removed = Vec::new();
        reconcile_under(
            &root,
            &proc_root,
            &mut fake_docker(&mut asked),
            &mut fake_rmdir(&mut removed),
        )
        .unwrap();
        assert!(
            asked.iter().any(|a| a[0] == "inspect"),
            "the pass never asked docker anything, so this proves nothing: {asked:?}"
        );
        for call in &asked {
            assert!(
                matches!(call[0].as_str(), "ps" | "inspect"),
                "the reconciler changed a container rather than asking about it: docker {}",
                call.join(" ")
            );
        }
        assert!(
            removed.iter().all(|d| d.starts_with(&root)),
            "an rmdir outside the cgroup tree it was given: {removed:?}"
        );
    }

    /// Nothing is removed when the fleet root cannot be read: every box would look gone.
    ///
    /// What makes it fail: taking out the `read_dir(fleet_root())` guard, after which `box-a`,
    /// empty and apparently gone, is removed.
    #[test]
    fn a_fleet_whose_boxes_cannot_be_listed_has_nothing_removed() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = pinned_fleet(&home);
        env.set("SKEIN_FLEET_ROOT", home.join("no-such-fleet"));
        let root = home.join("cgroup");
        fleet_tree(&root);
        let mut asked = Vec::new();
        let mut removed = Vec::new();
        let row = reconcile_under(
            &root,
            &home.join("proc"),
            &mut fake_docker(&mut asked),
            &mut fake_rmdir(&mut removed),
        );
        let why = row.expect_err("a pass that could not list the boxes was taken for a good one");
        assert!(why.contains("no-such-fleet"), "{why}");
        assert!(
            removed.is_empty() && root.join("skein/box-a").is_dir(),
            "cgroups were removed on a fleet whose boxes could not be listed: {removed:?}"
        );
    }

    /// **The server's own pass reads the cgroup tree the test pinned, and only that one**
    /// (SKEIN-1840). A test `skein-server` ran this pass against the machine's real
    /// `/sys/fs/cgroup/skein` with the test fleet's empty box list, so every real box's empty cgroup
    /// was a candidate for `sudo -n rmdir`.
    ///
    /// What makes it fail: [`live_pass`] taking its root from anywhere but
    /// [`crate::util::cgroup_root`] — the fixture's gone box is then never seen, and its cgroup is
    /// still there (the sabotage that was run: the root replaced by a literal path).
    #[test]
    fn the_servers_pass_reclaims_under_the_pinned_cgroup_root_and_nowhere_else() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = pinned_fleet(&home);
        let root = home.join("cgroup");
        fleet_tree(&root);
        env.set("SKEIN_TEST_CGROUP_ROOT", &root);
        // Docker where nothing is: the pass asks it, and this test is about the cgroups.
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        let mut removed = Vec::new();
        let row = live_pass(&mut fake_rmdir(&mut removed));
        assert!(
            removed.iter().all(|dir| dir.starts_with(&root)),
            "the pass offered cgroups outside the pinned root to rmdir: {removed:?}"
        );
        assert!(
            matches!(row, Ok(Some(_))),
            "the pass did not run against the pinned tree, which has a `skein` directory"
        );
        assert!(
            !root.join("skein/box-gone").exists(),
            "the gone box's empty cgroup under the PINNED root was not reclaimed, so the pass read \
             a cgroup tree other than the one the test pinned"
        );
        assert!(
            root.join("skein/box-a").is_dir(),
            "a live box's cgroup was removed"
        );
    }

    /// Nothing is said when there is nothing to say, and a docker that did not answer is said, in
    /// the approved words.
    ///
    /// What makes it fail: an unanswered docker read as nothing found, or a stale cgroup left out
    /// when the containers are all accounted for.
    #[test]
    fn nothing_unowned_says_nothing_and_a_silent_docker_is_said() {
        let none = unowned_said(&Ok(Vec::new()), &[], "example");
        assert_eq!(none, []);
        assert!(unowned_printed(Some(&none)).contains("every running container belongs to a box"));
        assert!(unowned_printed(None).contains("has not looked"));

        let silent = unowned_said(&Err("Cannot connect".into()), &[], "example");
        assert_eq!(
            silent.first().map(|s| s.text.as_str()),
            Some("docker did not answer, so skein cannot say which containers belong to no box"),
            "docker not answering was read as nothing unowned"
        );
        assert!(!unowned_printed(Some(&silent)).contains('✓'));

        let stale = StaleCgroup {
            owner: "box-old".into(),
            path: "/sys/fs/cgroup/skein/box-old".into(),
            procs: 2,
            memory_bytes: Some(3 * 1024 * MIB),
        };
        let held = unowned_said(&Ok(Vec::new()), std::slice::from_ref(&stale), "example");
        assert!(
            held[0]
                .text
                .contains("2 of its processes still run, using 3.0G"),
            "{held:?}"
        );
        // Both stale-cgroup commands run in the sandbox, where the cgroup is, and the kill as root,
        // because `cgroup.kill` is root's. What makes it fail: either command losing its
        // `sbx exec <sandbox>` prefix (it would then read the host's own `/sys`), or the kill losing
        // its `sudo` (the write is refused).
        let [see, end] = held[0].offers.as_slice() else {
            panic!("a stale cgroup offers two commands: {:?}", held[0].offers);
        };
        for offer in [see, end] {
            assert!(
                offer.command.starts_with("sbx exec example "),
                "a stale-cgroup command would run on the host, not in the sandbox: {}",
                offer.command
            );
        }
        assert!(
            end.command
                .starts_with("sbx exec example sudo sh -c 'echo 1 > ")
                && end.command.ends_with("/cgroup.kill'"),
            "the kill is not written as root: {}",
            end.command
        );

        // A memory skein could not read is `?`, and so is any total it would have been part of.
        // What makes it fail: summing only the known ones, which prints a total smaller than the
        // truth as though it were the truth.
        let unread = |name: &str, memory_bytes| Unowned {
            name: name.into(),
            gone_box: None,
            memory_bytes,
            disk_bytes: 0,
            init: None,
        };
        let partly = unowned_said(
            &Ok(vec![unread("box-a-db", Some(MIB)), unread("thing", None)]),
            &[],
            "example",
        );
        assert!(
            partly[0]
                .text
                .contains("thing (?, 0.0G), ? memory and 0.0G disk in all"),
            "an unread memory was left out of the total: {}",
            partly[0].text
        );
    }

    /// `inspect` output is read for what it says, a line that does not read is skipped rather than
    /// guessed at, and a label that names no box is not passed on: whoever starts a container writes
    /// it, and the name is said on the page and in a terminal.
    #[test]
    fn a_container_is_read_from_inspect_and_a_torn_line_is_skipped() {
        let got = parse_inspect(
            "\"/pg-scratch\" \"box-old\" 101 3435973837\n\
             \"/a3f9c01e\" \"\" 102 null\n\
             \"/odd\" \"a box, says \\u001b[31mthis\" 103 0\n\
             \"/half\n",
        );
        assert_eq!(
            got,
            vec![
                Container {
                    name: "pg-scratch".into(),
                    label: Some("box-old".into()),
                    pid: 101,
                    disk_bytes: 3_435_973_837,
                },
                Container {
                    name: "a3f9c01e".into(),
                    label: None,
                    pid: 102,
                    disk_bytes: 0,
                },
                Container {
                    name: "odd".into(),
                    label: None,
                    pid: 103,
                    disk_bytes: 0,
                },
            ]
        );
    }
}

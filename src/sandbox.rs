//! The `sbx` seam: everything skein does *to* a sandbox.
//!
//! The launch/attach argv builders and the lifecycle commands live here. Running something inside
//! a box does not: that is `crate::place::located(name)?.exec(..)` (or `.write`, `.bytes`), so what
//! backs a box is a change to `place` rather than to every feature that touches one.

use crate::fleet::box_root;
use crate::kit::ensure_store;
use crate::place::{forget_place, place_of, sandbox_itself, shared_record};
use crate::repos::{agent_for_box, repo_for_box, write_launch_spec_for_agent, Repo};
use crate::runtime::*;
use crate::sbx::{box_liveness, not_up, Liveness, NotUp};
use crate::util::valid_name;
use crate::util::*;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// The host shell command that creates a box for `branch`. Override with
/// $SKEIN_LAUNCH_CMD (a template; `{branch}` and `{name}` are substituted). The repo's configured
/// agent is the default; the New box dialog passes the one it was given.
pub fn launch_command_as(name: &str, branch: &str, agent: Option<&str>) -> String {
    if let Ok(t) = env::var("SKEIN_LAUNCH_CMD") {
        if !t.is_empty() {
            return t
                .replace("{branch}", &sh_quote(branch))
                .replace("{name}", &sh_quote(name));
        }
    }
    native_launch_command(name, branch, agent)
}

/// skein's own launch command, used when `$SKEIN_LAUNCH_CMD` is unset.
///
/// A box belongs to a **registered repo** — that is the only shape there is. It used to be possible to
/// create one outside repos.json, from a `sandboxes.json` and a handful of environment variables
/// (retired since, and held unread by `tools/env-lock-check.py`'s rule four), and that path created
/// the box as its own microVM: `sbx create --clone …`. Both went together, because a box
/// in the shared sandbox is built by a sequence of steps that needs a repo to clone from and a store to
/// mount, and the env-var mode supplied neither in a form skein could resolve per box.
///
/// So an unregistered name is refused here, in the command itself, where the message reaches the
/// terminal that asked. `skein add` is the whole of the fix.
pub(crate) fn native_launch_command(
    name: &str,
    branch: &str,
    agent_override: Option<&str>,
) -> String {
    match repo_for_box(name) {
        Ok(Some(repo)) => repo_launch_command_as(name, &repo, branch, agent_override),
        Err(why) => format!(
            "echo {} >&2; exit 1",
            sh_quote(&format!("skein: {why}, so {name} was not started."))
        ),
        Ok(None) => format!(
            "echo 'skein: {} belongs to no registered repo, so there is nothing to create it from. \
             Register its repository with Add a repo, in the cockpit.' >&2; exit 1",
            name
        ),
    }
}

pub(crate) fn repo_launch_command_as(
    name: &str,
    repo: &Repo,
    branch: &str,
    agent_override: Option<&str>,
) -> String {
    // The branch comes from the caller or not at all. Empty is the ordinary case now: a box is made
    // on its repo's base branch (rebuild 0.3), and its name says nothing about a branch, so there is
    // nothing to fall back to and nothing is guessed.
    let branch = branch.trim().to_string();
    if let Err(e) = ensure_store(Path::new(&repo.store)) {
        eprintln!("skein: ensure_store: {e}");
    }
    let agent = agent_override
        .map(str::to_string)
        .unwrap_or_else(crate::runtime::fleet_default_runtime);
    if let Err(e) = write_launch_spec_for_agent(name, &branch, &agent) {
        eprintln!("skein: write_launch_spec: {e}");
    }
    // One sandbox hosts every box, so there is no `sbx create` for a box at all. Bringing one up is a
    // sequence of round-trips into that sandbox, each consuming the last one's side effects (see
    // `fleet::start_box`) — not something a single shell line can express, and not worth open-coding
    // into one. The launcher runs `skein start`; `skein attach` then does the full agent setup in the
    // same tmux server the box is anchored to.
    format!(
        "{} start {} --branch {} --agent {}",
        skein_exe(),
        sh_quote(name),
        sh_quote(&branch),
        sh_quote(&agent),
    )
}

/// How to spell `skein` in a command the server hands to `sh -c`.
///
/// Bare `skein` assumes an install on `$PATH`, and the cockpit is normally run straight out of a
/// build — `cargo run --bin skein-server`, where nothing named `skein` is on `$PATH` at all. So
/// creating a box in the fleet died on `sh: skein: command not found`, and the terminal then
/// reconnected onto `sbx exec` for a sandbox that was never made: `no sandbox named …`, forever.
///
/// The sibling of the running executable is the right answer and needs no configuration: the two
/// binaries are built and installed together, so whichever `skein-server` is running, the `skein`
/// beside it is the matching build. Falls back to the bare name when there is no sibling — an
/// installed-on-PATH layout, which is exactly when bare works.
pub(crate) fn skein_exe() -> String {
    match skein_cli() {
        SkeinCli::Beside(path) => sh_quote(&path),
        SkeinCli::OnPath => "skein".into(),
    }
}

/// Which of [`skein_exe`]'s two answers was used — kept, because a shell that cannot find the
/// program reports both as the same `not found` and they have opposite cures.
///
/// A bare name the shell could not find is a question about the `$PATH` the server was started
/// with, and the reader's own shell will contradict the message. An absolute sibling path the shell
/// could not find is a build that no longer ships both binaries — `$PATH` had no part in it, and
/// naming it sends the reader to check something that is fine. `util::spawn_failure` draws that same
/// line one layer down, for a failed `exec` rather than a shell's refusal.
enum SkeinCli {
    /// The `skein` beside the running executable — this build's matching CLI, by absolute path.
    Beside(String),
    /// No sibling, so the bare name, resolved on the server's `$PATH`.
    OnPath,
}

fn skein_cli() -> SkeinCli {
    env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("skein")))
        .filter(|p| p.is_file())
        .map(|p| SkeinCli::Beside(p.to_string_lossy().into_owned()))
        .unwrap_or(SkeinCli::OnPath)
}

/// Why a launch ended without `skein` ever running — or `None` when it ran.
///
/// **The exit code is the whole of the evidence, and only two values of it mean this.** A launch is
/// a command line handed to `sh -c`, so a program it cannot start is reported by the *shell*, not by
/// skein and not by the OS: 127 is "not found" and 126 is "found, and could not be executed". Every
/// other code — including 0 — comes from `skein start` itself, which keeps its own reason in
/// `starts/<box>.err`; answering for those would replace what happened with a paraphrase of it.
///
/// The `not-found`-on-`$PATH` sentence is [`crate::util::spawn_failure`]'s and is called rather than
/// copied (SKEIN-429): skein says one thing about a program it could not start.
pub fn launch_never_ran(name: &str, code: u32) -> Option<String> {
    never_ran(name, code, skein_cli())
}

/// [`launch_never_ran`] with the resolution supplied, so both arms can be read without arranging a
/// server that has a sibling binary and one that does not.
fn never_ran(name: &str, code: u32, cli: SkeinCli) -> Option<String> {
    let said = match (code, &cli) {
        // Exactly the fault `spawn_failure` describes, so it says it: the name was resolved on a
        // `$PATH`, and the one that matters is the server's rather than the reader's.
        (127, SkeinCli::OnPath) => crate::util::spawn_failure(
            &Command::new("skein"),
            &std::io::Error::from(std::io::ErrorKind::NotFound),
        ),
        (127, SkeinCli::Beside(path)) => format!(
            "`{path}` is gone. That is the `skein` beside the running `skein-server`, and it was \
             there when this command was built — install or rebuild both binaries together."
        ),
        // Not phrased as an OS error: the OS never returned one. The shell found the file and
        // declined to run it, and inventing an `os error 13` would cite evidence skein does not have.
        (126, cli) => {
            let exe = match cli {
                SkeinCli::Beside(path) => path.clone(),
                SkeinCli::OnPath => "skein".to_string(),
            };
            format!(
                "the shell found `{exe}` and could not execute it — a mode bit, or a script whose \
                 interpreter line is broken. Check `ls -l {exe}`, and reinstall it if it is not a \
                 working binary."
            )
        }
        _ => return None,
    };
    Some(format!(
        "box {name} was never started: its launch runs under `sh -c`, and {said}"
    ))
}

/// Keep why a launch never reached `skein`, where the terminal that reconnects will read it.
///
/// **A surface outside `skein` has to do this, because everything that records a failed start is
/// inside the binary that never started.** `fleet::start_box` writes `starts/<box>.err`, and
/// `skein start` writes it for the failures that come before `start_box` is reached — both from
/// inside `skein`. So the one failure that record-keeping cannot see is `skein` not running at all,
/// and `absent_box_reason` answered the person who had just pressed Launch with "There is no record
/// of a start having been attempted" (SKEIN-589).
///
/// Returns the sentence it wrote, or `None` when `skein` did run: it keeps its own reason, which is
/// specific, and this one is not.
pub fn remember_launch_never_ran(name: &str, code: u32) -> Option<String> {
    let why = launch_never_ran(name, code)?;
    crate::fleet::remember_start_failure(name, &why);
    Some(why)
}

/// A fresh drop-batch id: millis-since-epoch + a process-local counter (no collisions within a run).
pub(crate) fn next_drop_id() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{ms}-{n}")
}

/// Where a dropped file lands in the box: `(dir, path)` under `/tmp/skein-drop-<batch>/`. `rel` is
/// the client's name for it and may carry subdirectories (a dropped folder arrives one file at a
/// time, each with its path relative to the folder); every component is sanitised, so the result is
/// always inside the batch dir. An empty/unusable `batch` gets a fresh id.
pub fn drop_dest(batch: &str, rel: &str) -> Result<(String, String), String> {
    // The batch id is skein's own (the UI mints `<millis>-<n>` in base36), so it's held to a stricter
    // alphabet than a user's filename: no dots at all, which keeps the drop root a plain single name.
    let batch: String = batch
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(40)
        .collect();
    let batch = if batch.trim_matches(['-', '_']).is_empty() {
        next_drop_id()
    } else {
        batch
    };
    let mut parts: Vec<String> = rel
        .split(['/', '\\'])
        .map(safe_component)
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() > 24 {
        return Err("drop path too deep".into());
    }
    let file = parts.pop().unwrap_or_default();
    let file = if file.is_empty() {
        "file".to_string()
    } else {
        file
    };
    let mut dir = format!("/tmp/skein-drop-{batch}");
    for p in &parts {
        dir.push('/');
        dir.push_str(p);
    }
    let path = format!("{dir}/{file}");
    if path.len() > 512 {
        return Err("drop path too long".into());
    }
    Ok((dir, path))
}

/// The argv that streams stdin into `path` inside box `name`, creating `dir` first (that's how a
/// folder drop recreates its tree). `-i` and *not* `-t`: a pty would mangle the binary bytes.
///
/// Through the box's **placement**, because a fleet box is not a sandbox: `sbx exec -i <box>` names
/// something sbx has never heard of, and every paste, drop and file pick into a fleet box failed
/// with `no sandbox named …` reported to the browser as "attach failed".
///
/// Returns the full argv including `sbx`, since where a box lives decides the program as well as its
/// arguments — a legacy box is still `sbx exec`, a fleet box is `sbx exec … nsenter …`.
pub fn box_write_argv(name: &Name, dir: &str, path: &str) -> Result<Vec<String>, String> {
    // A name that could never be a box was refused where it entered, by `Name`'s mint; what is left
    // to say here is the other problem, a valid name with no placement.
    let place = place_of(name)
        .ok_or_else(|| format!("no box named {name}: the rail lists the boxes there are"))?;
    Ok(place.write_argv(&box_write_script(dir, path)))
}

/// The script both write paths run, so the two cannot drift into writing different files.
fn box_write_script(dir: &str, path: &str) -> String {
    format!("mkdir -p {} && cat > {}", sh_quote(dir), sh_quote(path))
}

/// Stop a box: end every process in it. The box stays listed (it goes stale until resumed) — this
/// only frees the compute, it does not delist or destroy.
///
/// **Only a box skein placed.** There used to be a second way through, `$SKEIN_STOP_CMD`, for a
/// name with no placement record: its default was `sbx stop <name>` from the per-VM model, and once
/// that went it survived only as the seam this crate's tests stopped a box through. That made stop
/// two mechanisms, the real one untested; the tests now place the box and stand in for the
/// crossing with `place::seam`, so they run the path a person's Stop runs (SKEIN-1200).
///
/// **`why` is said in the box's launch record once the stop has run** (SKEIN-2008,
/// `reports::write_stopped`), so the row says who stopped it. A stop that did not run, or that
/// left the session running, says nothing, and a record that could not be written does not make the stop fail: the box is
/// stopped either way, and the log says the record is missing.
pub fn stop_box(name: &Name, why: crate::reports::StopReason) -> Result<(), String> {
    crate::fleet::performing(crate::operation::BoxLifecycle::Stop, || {
        stop_box_inner(name)
    })?;
    crate::fleet::say_stopped(name, why);
    Ok(())
}

/// [`stop_box`] for a person's Stop, which also stops a box that is still starting: the start is
/// ended first, at whatever step it is (SKEIN-2066), and the box is a stopped one.
///
/// A start that got to its end before it was told is a box that is up, and is stopped as one. Every
/// other caller of [`stop_box`] stops a box it knows is up, or is itself the start.
pub fn stop_box_or_its_start(name: &Name, why: crate::reports::StopReason) -> Result<(), String> {
    // Nothing is left behind for a name that has no box.
    if !crate::fleet::box_is_here(name) && !crate::fleet::start_in_progress(name) {
        return stop_box(name, why);
    }
    let _held = crate::fleet::hold_to_stop(name)?;
    let stopped = match crate::fleet::first_start_stopped(name) {
        true => Ok(()),
        false => stop_box(name, why),
    };
    crate::fleet::stop_is_done(name);
    // Deleted while this waited for it.
    if !crate::fleet::box_is_here(name) {
        let asked = crate::state::starts::stop_asked(&crate::config::skein_home(), name);
        let _ = fs::remove_file(asked);
    }
    stopped
}

fn stop_box_inner(name: &Name) -> Result<(), String> {
    // A shared box has no sandbox of its own to stop. `sbx stop <box>` would either fail or — worse
    // — stop an unrelated sandbox that happens to carry the same name. Killing its tmux server ends
    // every process in the box, which frees the namespace, and leaves the tree for a later restart.
    if let Some(rec) = shared_record(name) {
        // The tmux server IS this box's liveness, so killing it makes the sweep's picture wrong
        // rather than merely old — and the gate serves its last good answer while it refreshes.
        // Settled by the wrapper above, on this branch and on the one below it: the invalidation
        // used to live here, and the `sbx stop` path underneath returned without one.
        return crate::fleet::end_session(&sandbox_itself(&rec.sandbox), name, &rec);
    }
    // No placement record, and so no box of skein's to stop. The answer is the one
    // `absent_box_reason` gives every other surface asked about a name skein has not placed: it
    // distinguishes a start that failed from a sandbox somebody else made, which "stop failed" did
    // not. `None` from it means "cannot tell", which here is still not a box this can stop.
    Err(crate::fleet::absent_box_reason(name).unwrap_or_else(|| crate::place::unplaced(name)))
}

/// The shell that destroys a shared box: the same ending, and then the box itself.
///
/// **The ending is the stop's, and like it runs no tmux client** (ISO-6, `fleet::stop`'s
/// `stop_script`): the box's socket is in the box's own writable root, and its server and every
/// pane are in the cgroup and the mount namespace that are ended here. A session that outlives
/// that ends the script before anything of the box is deleted (SKEIN-2062): deleting its root would
/// leave it running with no box, and nothing left to find it by.
///
/// The cgroup is removed after the tree, and `rmdir` refuses one that still holds processes — which
/// used to be a race it could simply lose, because nothing had killed them. It is retried briefly
/// rather than once: `cgroup.kill` signals, and the members are reaped a moment later. Left behind,
/// every destroyed box accumulates an empty cgroup, and a box later given the same name inherits the
/// old one's limits instead of the current settings. Its children go first, the leaf the box's own
/// processes are in and each job's (`jobs::cgroup`), because a cgroup with a child cannot be removed.
///
/// **What could not be removed is said, with [`LEFT`]** ([`all_removed`] reads it). A container that
/// wrote into the box's checkout leaves files skein's own user cannot delete, so what is left after
/// `rm` is tried by the two that can: `sudo` where the containers' root is the sandbox's, and a user
/// namespace of skein's own subordinate uids where Docker is rootless and it is one of those.
pub(crate) fn destroy_script(name: &Name, rec: &crate::place::PlaceRecord) -> String {
    format!(
        "{ending}; {containers}; {remove}; \
         for _ in 1 2 3 4 5; do sh -c 'for c in \"$1\"/*/; do [ -d \"$c\" ] && rmdir \"$c\"; done; \
         rmdir \"$1\"' _ {cgroup} 2>/dev/null && break; \
         sudo sh -c 'for c in \"$1\"/*/; do [ -d \"$c\" ] && rmdir \"$c\"; done; \
         rmdir \"$1\"' _ {cgroup} 2>/dev/null && break; sleep 0.2; done; \
         rmdir {containers_cgroup} 2>/dev/null || sudo rmdir {containers_cgroup} 2>/dev/null; exit 0",
        ending = crate::fleet::session_ending(name, rec),
        containers = crate::fleet::box_containers_remove(name),
        remove = root_removal(&box_root(name)),
        cgroup = sh_quote(&crate::fleet::box_cgroup(name)),
        containers_cgroup = sh_quote(&crate::fleet::box_container_cgroup(name)),
    )
}

/// What [`destroy_script`] prints before each line `rm` gave for what it could not remove, and once
/// alone when it gave none.
const LEFT: &str = "SKEIN_LEFT";

/// The shell that removes a box's `root`, and says what is left of it: the first lines `rm` gives,
/// and how many more there are. A line is one path and why, and `rm` writes a newline in a name as
/// an escape, so a box's file names cannot make a line of their own.
fn root_removal(root: &str) -> String {
    format!(
        "rm -rf {root} 2>/dev/null; \
         for as in 'sudo -n' 'unshare --user --map-root-user --map-auto'; do \
           [ -e {root} ] || break; $as rm -rf {root} >/dev/null 2>&1; \
         done; \
         if [ -e {root} ]; then \
           why=\"$(LC_ALL=C rm -rf {root} 2>&1 | awk '/^rm: / {{ if (++n <= 3) print }} \
             END {{ if (n > 3) print \"and \" n - 3 \" more\" }}')\"; \
           [ -e {root} ] && printf '%s\\n' \"$why\" | sed 's/^/{LEFT} /'; \
         fi",
        root = sh_quote(root),
    )
}

/// `Err` with what is left of box `name` and why, when [`destroy_script`]'s output, `said`, has it.
fn all_removed(name: &Name, said: &str) -> Result<(), String> {
    let left: Vec<&str> = said
        .lines()
        .filter_map(|l| l.trim().strip_prefix(LEFT))
        .map(|l| l.trim().trim_start_matches("rm: "))
        .collect();
    if left.is_empty() {
        return Ok(());
    }
    let why = left
        .iter()
        .filter(|l| !l.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("; ");
    let why = match why.is_empty() {
        true => format!("{} is still there", box_root(name)),
        false => why,
    };
    Err(format!(
        "{name} was stopped and most of it may be gone, but not all of its files could be deleted: \
         {why}. It stays on the board, with its settings and what it was allowed, until they are. \
         Remove what is named, or give it to the user skein runs as, and delete {name} again"
    ))
}

/// File what outlives a box that is going, its journal and a line saying it was destroyed, into its
/// repo's directory ([`crate::state::runs`]): **the box's own repo** ([`crate::repos::repo_for_box`]).
/// Before what skein keeps for the box is removed, since both are read there.
pub(crate) fn file_last_run(name: &Name) -> Result<(), String> {
    match crate::repos::repo_for_box(name)? {
        // A visiting box's repo is another machine's, and has no directory here to keep a record in.
        Some(repo) if repo.store.is_empty() => Ok(()),
        Some(repo) => {
            let home = crate::config::skein_home();
            crate::reports::file_run(&home, &repo.id, name)
                .and(crate::reports::file_destroyed(&home, &repo.id, name))
        }
        None => Err(format!(
            "{name} matches no repo in `skein repos`, so no repo keeps the record of its run"
        )),
    }
}

/// What destroying a box would take with it (SKEIN-1596), read before the person is asked to type
/// its name.
#[derive(Debug, Clone, PartialEq)]
pub enum Loss {
    /// Counted: by the box itself when it is running, or from its checkout when it is stopped.
    Known {
        unpushed: crate::diff::Unpushed,
        from: LossFrom,
    },
    /// skein could not read it, and why. Never folded into "nothing to lose": a destroy in front
    /// of a wrong zero is the one answer that cannot be taken back.
    Unknown { why: String },
}

/// Where a [`Loss`] was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LossFrom {
    /// Asked of the running box, in its own namespace ([`crate::diff::box_unpushed`]).
    Box,
    /// Read from the stopped box's checkout on the fleet's side, without its git config
    /// ([`crate::diff::checkout_unpushed_script`]).
    Checkout,
    /// Read from nowhere: the box was never made ([`crate::fleet::never_made`]), or what its start
    /// left has no checkout in it yet.
    Nothing,
    /// Not read, since it is not removed: the box was never made, and what is under its name is not
    /// known to be skein's ([`crate::fleet::Leftover::NotKnown`]).
    Kept,
}

impl LossFrom {
    pub fn as_str(self) -> &'static str {
        match self {
            LossFrom::Box => "box",
            LossFrom::Checkout => "checkout",
            LossFrom::Nothing => "nothing",
            LossFrom::Kept => "kept",
        }
    }
}

/// [`Loss`] for `name`, running or stopped.
///
/// A running box is asked itself. A stopped one cannot be, so its checkout, which a destroy
/// removes (`destroy_script`'s `rm -rf` of the box's root), is read from the sandbox it is placed
/// in. Only a box that the sweep calls stopped is read that way: a box that may be running is one
/// whose files could change under the copy, and "could not tell whether it is running" is said as
/// that.
///
/// A box whose create did not finish has its checkout read the same way, where its start got as far as
/// one (SKEIN-2180).
pub fn destroy_loss(name: &Name) -> Loss {
    let unknown = |why: String| Loss::Unknown { why };
    let none = |from| Loss::Known {
        unpushed: crate::diff::Unpushed {
            commits: 0,
            changes: 0,
            stashes: 0,
        },
        from,
    };
    match box_liveness(name) {
        Liveness::Running => match crate::diff::box_unpushed(name) {
            Some(unpushed) => Loss::Known {
                unpushed,
                from: LossFrom::Box,
            },
            None => unknown(format!("{name} is running, but git in it did not answer")),
        },
        Liveness::Stopped => match shared_record(name).filter(|r| !r.tree.is_empty()) {
            Some(rec) => checkout_loss(name, &rec.sandbox, &rec.tree),
            None => unknown(format!("skein has no record of where {name}'s checkout is")),
        },
        Liveness::Unknown if crate::fleet::never_made(name) => none(LossFrom::Nothing),
        Liveness::Unknown if crate::fleet::first_start_ended(name) && never_placed(name) => {
            match crate::fleet::leftover(name) {
                crate::fleet::Leftover::Nothing => none(LossFrom::Nothing),
                crate::fleet::Leftover::NotKnown(_) => none(LossFrom::Kept),
                crate::fleet::Leftover::Made(_) => match left_checkout(name) {
                    Some(tree) => checkout_loss(name, &crate::place::fleet_sandbox(), &tree),
                    None => none(LossFrom::Nothing),
                },
            }
        }
        Liveness::Unknown if shared_record(name).is_none() => unknown(format!(
            "skein has not placed {name}, so it holds no checkout skein can read. Destroying it \
             forgets the record of its start and touches nothing in the fleet"
        )),
        Liveness::Unknown => unknown(format!(
            "skein could not tell whether {name} is running, so it did not read its work"
        )),
    }
}

/// Whether the box has no placement record at all: not one that is there and cannot be read.
fn never_placed(name: &Name) -> bool {
    shared_record(name).is_none() && crate::place::record_unread(name).is_none()
}

/// The checkout in the folder a create that did not finish made, once it is there whole: a clone is
/// made beside it and put there when it is done (`fleet::checkout`).
fn left_checkout(name: &Name) -> Option<String> {
    match crate::fleet::leftover(name) {
        crate::fleet::Leftover::Made(root) => Some(root.join("tree"))
            .filter(|tree| fs::symlink_metadata(tree).is_ok())
            .map(|tree| tree.to_string_lossy().into_owned()),
        _ => None,
    }
}

/// The folder that deleting a box whose create did not finish removes, or finds and leaves
/// ([`LossFrom::Kept`]). `None` for a box that is placed, and where there is none.
pub fn left_folder(name: &Name) -> Option<String> {
    if !never_placed(name) {
        return None;
    }
    match crate::fleet::leftover(name) {
        crate::fleet::Leftover::Nothing => None,
        crate::fleet::Leftover::Made(at) | crate::fleet::Leftover::NotKnown(at) => {
            Some(at.to_string_lossy().into_owned())
        }
    }
}

/// [`destroy_loss`] of a box that is not running, from its checkout `tree` in `sandbox`.
fn checkout_loss(name: &Name, sandbox: &str, tree: &str) -> Loss {
    let read = sandbox_itself(sandbox)
        .exec(
            &crate::diff::checkout_unpushed_script(tree),
            Duration::from_secs(30),
        )
        .and_then(|out| {
            let lines: Vec<String> = out
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect();
            crate::diff::parse_unpushed(&lines)
                .ok_or_else(|| "git did not answer with three counts".to_string())
        });
    match read {
        Ok(unpushed) => Loss::Known {
            unpushed,
            from: LossFrom::Checkout,
        },
        Err(why) => Loss::Unknown {
            why: format!("skein could not read {name}'s checkout: {}", why.trim()),
        },
    }
}

/// A box's branches that no remote has, as one git bundle: "Download", offered beside a
/// box's Delete and beside each box in a repo's Remove (SKEIN-1658). A one-off file handed to the
/// browser at the moment of removal, not a backup: skein keeps no copy, and nothing waits on it.
#[derive(Debug)]
pub struct Bundle {
    /// The file's bytes, which open with `git clone <file>`.
    pub bytes: Vec<u8>,
    /// The branches it holds, read back from its own header.
    pub branches: Vec<String>,
}

/// How long a bundle may take. A whole history is packed, so this is minutes rather than the
/// seconds a count takes.
const BUNDLE_TIMEOUT: Duration = Duration::from_secs(300);

/// [`Bundle`] for box `name`, read where [`destroy_loss`] reads what it would lose: asked of a
/// running box inside it, and from a stopped one's checkout through a scratch repository that
/// never reads the box's own git config (`diff::checkout_bundle_script`). What comes back is
/// checked to be a bundle that names a branch and needs nothing it does not carry, so a crossing
/// that printed something else is a refusal rather than a file that will not open.
pub fn bundle_box(name: &Name) -> Result<Bundle, String> {
    let of_checkout = |sandbox: &str, tree: &str| {
        sandbox_itself(sandbox).bytes(&crate::diff::checkout_bundle_script(tree), BUNDLE_TIMEOUT)
    };
    let raw = match box_liveness(name) {
        Liveness::Running => {
            crate::place::located(name)?.bytes(&crate::diff::bundle_script(), BUNDLE_TIMEOUT)
        }
        Liveness::Stopped => match shared_record(name).filter(|r| !r.tree.is_empty()) {
            Some(rec) => of_checkout(&rec.sandbox, &rec.tree),
            None => return Err(format!("skein has no record of where {name}'s checkout is")),
        },
        Liveness::Unknown => match left_checkout(name)
            .filter(|_| crate::fleet::first_start_ended(name) && never_placed(name))
        {
            Some(tree) => of_checkout(&crate::place::fleet_sandbox(), &tree),
            None => {
                return Err(format!(
                "skein could not tell whether {name} is running, so it did not read its branches"
            ))
            }
        },
    }
    .map_err(|why| format!("skein could not save {name}'s branches: {}", why.trim()))?;
    let branches = crate::diff::bundle_branches(&raw)
        .ok_or_else(|| format!("what {name} answered is not a git bundle that opens on its own"))?;
    Ok(Bundle {
        bytes: raw,
        branches,
    })
}

/// The destroy route's guard: the person typed the box's own name (SKEIN-1596). Surrounding
/// whitespace is forgiven, case and every other character are not.
pub fn destroy_typed_name(name: &str, typed: Option<&str>) -> Result<(), String> {
    match typed.map(str::trim) {
        Some(t) if t == name => Ok(()),
        None | Some("") => Err(format!("type the box's name, {name}, to destroy it")),
        Some(t) => Err(format!(
            "{t:?} is not {name}: type the box's name exactly to destroy it"
        )),
    }
}

/// Destroy a box: end it, then delist it. The teardown must succeed before we delist, so a failed
/// teardown leaves the box on the board to retry rather than orphaning a box you can no longer see.
/// Destructive — the box's tree goes with it.
///
/// `Ok(Some(warning))` is a box that is gone whose work-tracking token could not be revoked: said to
/// the person who destroyed it, because a bearer token outlives the box (SKEIN-1333). skein goes on
/// trying where trying can help, and the warning says which (`tracking::DestroyedToken`, SKEIN-1351).
///
/// **Held from before the teardown until skein has forgotten the box** ([`crate::fleet::hold_start`],
/// SKEIN-2065): a terminal left open on it finds it down and would start it again. While a start of
/// it is under way it is refused, taking nothing away, after a short wait
/// ([`crate::fleet::hold_to_delete`]). A box still being made for the first time is refused at once,
/// as [`crate::fleet::forget_failed_start`] refuses it. The tracker is
/// asked after, since it can take many seconds and a new box of the name need not wait for it.
pub fn destroy_box(name: &Name) -> Result<Option<String>, String> {
    // Asked before, because afterwards there is no placement either way, and the log must not say
    // a checkout went when there never was a placed one to remove (SKEIN-1627).
    let placed = shared_record(name).is_some();
    // Its disk as well as its liveness, as `BoxLifecycle::Destroy` declares: the tree is gone.
    let first_start = match placed {
        true => Ok(()),
        false => crate::fleet::refuse_while_first_starting(name),
    };
    let gone = first_start
        .and_then(|()| {
            let _one = crate::fleet::hold_to_delete(name)?;
            // Another delete had it, and what was asked for is done.
            if placed && shared_record(name).is_none() {
                return Ok(None);
            }
            crate::fleet::performing(crate::operation::BoxLifecycle::Destroy, || {
                destroy_box_inner(name).map(Some)
            })
        })
        .map(|gone| {
            let (token, kept) = gone?;
            match (token.revoke(name), kept) {
                (Some(a), Some(b)) => Some(format!("{a}. {b}")),
                (a, b) => a.or(b),
            }
        });
    // Into the log skein does not own (docs/decisions/the-warden-is-a-separate-host-service.md, R6). This is the most consequential thing skein does
    // without asking the warden to do it — a box and every uncommitted thing in it — and the whole
    // point of a host-side log is that a skein which later goes wrong cannot edit the line saying
    // what it did. Reported after, with the outcome, because "it was destroyed" can be checked
    // against a box that is gone and "it is about to be" can be checked against nothing.
    crate::warden_client::reported(
        &format!("destroy-box-{name}"),
        "destroyed a box",
        &match &gone {
            Ok(_) if placed => format!("{name} and its checkout are gone"),
            Ok(_) => format!("{name} was never placed; what skein made for it is removed"),
            Err(why) => format!("{name} was not destroyed: {why}"),
        },
    );
    gone
}

/// Save the login of `name` before it goes, when it is the only box and has the login that works
/// ([`crate::fleet::keep_login_of`]). One that cannot be saved refuses the delete the first time, in
/// words; asked again, the delete goes on without it.
fn keep_login_or_say(name: &Name) -> Result<(), String> {
    static SAID: std::sync::Mutex<Vec<Name>> = std::sync::Mutex::new(Vec::new());
    let kept = crate::fleet::keep_login_of(name);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    let before = said.iter().any(|n| n == name);
    said.retain(|n| n != name);
    match kept {
        Err(why) if !before => {
            said.push(name.clone());
            Err(format!(
                "skein could not save the Claude login in {name}, which may be the only one that \
                 works: {}. Nothing was deleted. Delete {name} again to go on without it; you may \
                 then have to sign in to Claude again",
                why.trim().trim_end_matches('.')
            ))
        }
        Err(_) => {
            eprintln!("skein: deleting {name} though its Claude login could not be saved");
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

/// [`destroy_box`] up to the box being forgotten, for a caller holding [`crate::fleet::hold_start`]:
/// the box's token, still to be revoked, and what is left of it that the person may want to know.
fn destroy_box_inner(
    name: &Name,
) -> Result<(crate::tracking::DestroyedToken, Option<String>), String> {
    // **Nothing of the box is taken away before its teardown succeeds** (SKEIN-2064). A teardown can
    // be refused, and the box then goes on running and needs all it had.
    if let Some(rec) = shared_record(name) {
        keep_login_or_say(name)?;
        // Same reasoning as stop_box, and this one REMOVES — `sbx rm -f <box>` aimed at a sandbox
        // that shares the box's name would destroy someone else's work, which is why there is no
        // longer a default that could. End its processes, then the tree: the checkout lives in the
        // box, so this is the destructive step, aimed at the right thing.
        let said = sandbox_itself(&rec.sandbox)
            .exec(&destroy_script(name, &rec), Duration::from_secs(120))
            // The removal is in the same time limit as the rest, and a large box can outlast it.
            .map_err(|why| {
                format!(
                    "{}. {name} stays on the board: delete it again to go on from there",
                    why.trim().trim_end_matches('.')
                )
            })?;
        crate::fleet::ended(name, &said)?;
        // Before anything of it is forgotten: while its files are there its name is taken, and a
        // box that is off the board cannot be deleted again.
        all_removed(name, &said)?;
        // A bearer token outlives the filesystem it was written to, so it is revoked too. Read here,
        // while skein still knows the box, and revoked last, because the tracker can take many
        // seconds to answer.
        let token = crate::tracking::destroyed_token(name);
        forget_place(name);
        // Same reason as `stop_box`, and worse here: the box is not merely stopped, it is gone, and
        // a sweep serving its last good answer would keep a destroyed box on the board.
        //
        // BEFORE the sweep below, because the sweep removes the box's recorded repo and this finds
        // the repo to keep its record in through `repos::repo_for_box`, which reads that record
        // first. After it, the record of a box `api-x` of repo `web` (key `web-api-x`) would go to
        // repo `web-api` by its name's prefix (SKEIN-1649).
        if let Err(e) = file_last_run(name) {
            eprintln!("skein: destroyed {name}, but the record of its run was not all kept: {e}");
        }
        // AFTER `forget_place`, and the ordering is what makes it safe rather than tidy: the
        // placement record is one of the two registers `fleet::presence` reads, and the sweep
        // refuses a name that still reads as live.
        //
        // Said and not returned: the box itself is gone, so failing here would leave a box on the
        // board that no longer exists.
        if let Err(why) = crate::fleet::forget_departed_box(name) {
            eprintln!(
                "skein: destroyed {name}, but not all skein kept for it is gone, so a box made \
                 later under the name could inherit it, `privileged` included, which skips every \
                 isolation bind. Remove it by hand: {why}"
            );
        }
        return Ok((token, None));
    }
    // A record that is there and cannot be read is a box that was placed, not a start that failed.
    if let Some(why) = crate::place::record_unread(name) {
        return Err(why);
    }
    // **A create that did not finish is removed with what it left** (SKEIN-2180), and its name can be
    // used again. Its row is on the board because of its start records
    // (`fleet::boxes_with_start_records`), so they go last. Asked again whether a start of it runs,
    // now that no other can begin.
    crate::fleet::refuse_while_first_starting(name)?;
    if crate::fleet::first_start_ended(name) {
        let left = crate::fleet::leftover(name);
        if let crate::fleet::Leftover::Made(_) = left {
            let script = destroy_script(name, &crate::fleet::unrecorded(name));
            let said = sandbox_itself(&crate::place::fleet_sandbox())
                .exec(&script, Duration::from_secs(120))
                .map_err(|why| {
                    format!(
                        "{}. {name} stays on the board: delete it again to go on from there",
                        why.trim().trim_end_matches('.')
                    )
                })?;
            crate::fleet::ended(name, &said)?;
            all_removed(name, &said)?;
        }
        crate::fleet::forget_failed_start(name)?;
        let token = crate::tracking::destroyed_token(name);
        // A folder skein did not make for the box is left, and holds the name.
        if let crate::fleet::Leftover::NotKnown(at) = left {
            let kept = format!(
                "the folder {} is still there: skein has no record that it made it, so it left it \
                 alone. Remove it yourself before you make another box called {name}",
                at.display()
            );
            return Ok((token, Some(kept)));
        }
        if let Err(why) = crate::fleet::forget_departed_box(name) {
            eprintln!("skein: {why}");
        }
        return Ok((token, None));
    }
    // Same as `stop_box`: no placement record means there is no box here to tear down, and the
    // refusal says which of the two reasons it is rather than reporting a teardown that failed.
    // `$SKEIN_DESTROY_CMD` used to be a second way through for such a name — `sbx rm -f <name>` by
    // default, until that default went, and then only a test seam (SKEIN-1200).
    Err(crate::fleet::absent_box_reason(name).unwrap_or_else(|| crate::place::unplaced(name)))
}

// ---------- work tracking: wiring a box to the sync gateway ----------
// Boxes share a backlog through `sync` — Plane as the system of record, behind a gateway that adds
// the one thing Plane cannot do: an atomic claim, so two boxes never work the same item. An agent
// reaches it as an MCP server, which needs two values: the gateway URL and an agent token.
//
// The token is per box, and what that buys is the LEASE, not Plane attribution. The gateway stores
// the minter's Plane token against each agent, so every box provisioned from one PAT writes to Plane
// as that human — `<owner>/<agent>` is the gateway's holder string, not a Plane user. What one token
// per box gives you is a distinct *holder*: with a shared token two boxes would both hold every item
// they claimed, which is precisely the failure the gateway exists to prevent. It also makes
// revocation per box, so retiring one box does not disarm the fleet.
//
// A box is never handed the Plane PAT itself: that would let it set `assignees` directly and walk
// around the claim.
//
// Nothing here runs on a tick. Provisioning is an explicit act (`sync_provision_box`), for the same
// reason verification is: it spends a network round trip and mints a real credential.

// ---------- transcript: the conversation as the RECORD has it, not as the screen had it ----------
// A box's rendered terminal is the most fragile copy of its conversation: it dies with the browser
// tab, with a skein-server restart, with the tmux session, and silently with the scrollback limit.
// On 2026-07-31 a box rebooted, `claude --continue` restored the conversation from disk, and the
// screen came back with `history_size 0` — the agent remembered everything, the human could read
// none of it. The runtimes already keep the real record as JSONL inside the box; this reads that.
//
// Discovery is by mtime rather than a probe-recorded path deliberately: it works on a box whose
// probes were never installed, and needs no reattach to start working.

/// The `sbx` argv (sans the leading `sbx`, which the server prepends) that opens box `name`'s agent
/// terminal. `_dir` is unused for the default invocation but kept so the `{dir}` override stays uniform.
///
/// The agent runs inside a persistent `skein-agent` tmux session so its live process survives a
/// browser disconnect — sbx has no live-process attach of its own, so without this a closed tab kills
/// the agent mid-turn. A has-session → detached-create → configure → attach sequence is the seam: it
/// reattaches when alive and creates with the adapter's resume command only when missing. Detached
/// creation lets Skein hide tmux chrome and configure scrolling before the browser attaches. The
/// resume command is per-agent: claude → `claude --continue` (picks the
/// transcript back up). If the tmux process is still alive, this command
/// is not run at all — the client attaches directly to the in-progress process.
/// A missing tmux is a broken Skein box contract, not a reason to start a second direct process.
/// Mirror of [`shell_argv`], which backs the shell tab the same way. Override wholesale with
/// `$SKEIN_ATTACH_CMD`.
pub fn attach_argv(name: &Name, _dir: &str) -> Vec<String> {
    let agent = agent_for_box(name);
    attach_argv_as(name, _dir, &agent)
}

/// Attach using an explicit runtime. Normal operation uses the configured runtime in `skein-agent`.
/// A different runtime gets a session of its own.
pub fn attach_argv_as(name: &Name, _dir: &str, agent: &str) -> Vec<String> {
    let runtime = resolve_runtime(agent);
    let agent = runtime.info.id;
    let tmux_name = agent_session_name(name, agent);
    agent_attach_argv(name, runtime, &tmux_name, runtime.interactive_resume, false)
}

/// The first agent attach after a box is created. It deliberately uses the same primary tmux
/// session name as all future reconnects, but starts a new native conversation instead of asking
/// the provider to resume some unrelated prior transcript.
///
/// Always a new one. A box rebuilt from a takeover's snapshot used to continue the conversation the
/// snapshot carried, read from the `handoff` its launch spec named; nothing has written a snapshot
/// since the takeover went (SKEIN-1511), and the kit restores none (SKEIN-1513).
pub fn initial_attach_argv_as(name: &Name, agent: &str) -> Vec<String> {
    let runtime = resolve_runtime(agent);
    agent_attach_argv(
        name,
        runtime,
        "skein-agent",
        runtime.interactive_start,
        true,
    )
}

/// The most a first task may be, in bytes as a shell is given it ([`first_task_bytes`]). It reaches
/// the agent through tmux, which refuses a command of more than some 16,300 bytes (tried on tmux
/// 3.6: `MAX_IMSGSIZE` is 16,384, with the message's own header in it), and [`first_task_command`]
/// has it once, beside some 4,000 of its own. The add dialog's 2000 characters are never more.
pub const FIRST_TASK_MAX_BYTES: usize = 8000;

/// How long `task` is in the session's command: its bytes, with a `'` as the four that quoting makes
/// of it.
fn first_task_bytes(task: &str) -> usize {
    sh_quote(task).len() - 2
}

/// Where a first task waits for the box's agent to start: under skein's own home, which no box
/// reads, so one box cannot put words in another's first prompt.
fn first_task_path(name: &str) -> PathBuf {
    crate::state::home::first_task(&crate::config::skein_home(), name)
}

/// Why `task` cannot be a first task, or `Ok` when it can: at most [`FIRST_TASK_MAX_BYTES`] once
/// trimmed, and no NUL, which no command line can carry. Asked before a box is admitted, so a task
/// refused makes no box.
pub fn first_task_fits(task: &str) -> Result<(), String> {
    let task = task.trim();
    let bytes = first_task_bytes(task);
    if bytes > FIRST_TASK_MAX_BYTES {
        return Err(format!(
            "the first task is {bytes} bytes, and a first task can be at most \
             {FIRST_TASK_MAX_BYTES}. Shorten it, or put the detail in a file in the repo and name \
             the file there. No box was made."
        ));
    }
    if task.contains('\0') {
        return Err("the first task has a NUL character in it. No box was made. Take it out and make the box \
             again.".into());
    }
    Ok(())
}

/// Keep what the owner typed as box `name`'s first task, for its agent to open on (SKEIN-1675):
/// the add dialog's first box. Empty forgets any task a box of that name was given before.
pub fn give_first_task(name: &str, task: &str) -> Result<(), String> {
    if !valid_name(name) {
        return Err(crate::util::box_name_refusal(name));
    }
    first_task_fits(task)?;
    let task = task.trim();
    let path = first_task_path(name);
    if task.is_empty() {
        let _ = fs::remove_file(&path);
        return Ok(());
    }
    let dir = path.parent().ok_or("no directory for first tasks")?;
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    write_atomic(&path, dir, task.as_bytes())
}

/// Box `name`'s first task, if it has one, **left where it is** (SKEIN-1694). Read when a session's
/// shell is built, on the host, and that is not when the agent starts: the shell may find no agent
/// CLI and drop to bash, or the attach may fail before `new-session`. Taken there, a task was gone
/// before any agent saw it. So the host keeps it, every shell built carries it, and the box decides
/// in [`first_task_command`] whether it is still to be given. It goes with the box
/// ([`crate::fleet::forget_departed_box`]).
fn pending_first_task(name: &str) -> Option<String> {
    if !valid_name(name) {
        return None;
    }
    let task = fs::read_to_string(first_task_path(name)).ok()?;
    Some(task).filter(|t| !t.trim().is_empty())
}

/// The box-side record that `task` was given to an agent: a file in the box's own home, named for
/// the task, so a later box of the same name given another task is not taken to have had it. Beside
/// it, `<this>.due` is there from the first start that gives the task until the agent takes it.
fn first_task_marker(task: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(task.as_bytes());
    let hex: String = hash.finish()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("\"$HOME/.skein-first-task-{hex}\"")
}

/// The first task, as the commands of [`FirstTask`] name it.
const FIRST_TASK_WORDS: &str = "\"$skein_words\"";

/// What the session's shell runs while a first task is pending. A command that says the task reads
/// it from [`FIRST_TASK_WORDS`].
struct FirstTask {
    /// The start that opens a new conversation on the task.
    first: String,
    /// The start that puts the task to the conversation an earlier start left.
    again: String,
    /// The start of a box whose task is settled.
    otherwise: String,
    /// What is said when an agent did not start, so the task is still to give.
    kept: String,
    /// What is said when the task is given up on.
    given_up: String,
}

/// The command a session is made with while a first task is pending: the first-task start when the
/// box has no [`first_task_marker`] yet, and `otherwise` when it has.
///
/// **The task is given once the agent says it took it** (SKEIN-2130). The box's own prompt hook does
/// (`probe/box-status.sh working`): it is handed each prompt as the agent takes it, before any work on
/// it, and one that is this task, word for word, makes the due file the marker. A session killed before
/// that leaves the task for the next start, however long it sat at a sign-in or a trust screen, and
/// one killed after it does not. A prompt the person typed is another text, and settles nothing.
///
/// **An agent that never says so is given it [`FIRST_TASK_GIVEN`] times** and then no more: its hooks
/// are off, or the task is a command its CLI answers by itself, for which no hook runs. Only a start
/// that ran [`FIRST_TASK_TAKES_SECS`], or ended well before that, is one of them. One that failed
/// sooner did not start its agent, and `kept` is said (SKEIN-2082). From the second on, the task goes
/// into the conversation the earlier start left, so an agent that had begun it sees that it did.
///
/// The task itself is in the command once, however often it is used: tmux takes a command only up to
/// a length ([`FIRST_TASK_MAX_BYTES`], SKEIN-2164).
///
/// The wait is a child of the session's shell with none of its streams, so it holds no terminal
/// open, and it counts nothing once that shell is gone (SKEIN-2097). This ends with the agent's own
/// status, which the launch guard reads.
fn first_task_command(task: &str, start: &FirstTask) -> String {
    let marker = first_task_marker(task);
    let FirstTask {
        first,
        again,
        otherwise,
        kept,
        given_up,
    } = start;
    format!(
        "skein_words={words}; skein_task={marker}; skein_runs=$(cat \"$skein_task.due\" 2>/dev/null); \
         if [ ! -e \"$skein_task\" ] && [ \"${{#skein_runs}}\" -ge {FIRST_TASK_GIVEN} ]; then \
         {given_up}; mv \"$skein_task.due\" \"$skein_task\"; fi; \
         if [ -e \"$skein_task\" ]; then {otherwise}; else \
         skein_at=$(date +%s); skein_soon() {{ [ $(($(date +%s) - skein_at)) -lt {FIRST_TASK_TAKES_SECS} ]; }}; \
         skein_first=1; [ -e \"$skein_task.due\" ] && skein_again=1 || skein_again=0; : >>\"$skein_task.due\"; \
         (sleep {FIRST_TASK_TAKES_SECS}; kill -0 $$ && [ -e \"$skein_task.due\" ] && \
         printf %s \"${{skein_runs}}x\" >\"$skein_task.due\") </dev/null >/dev/null 2>&1 & \
         skein_wait=$!; if [ \"$skein_again\" = 1 ]; then {again}; skein_first=$?; fi; \
         if [ \"$skein_first\" != 0 ] && [ ! -e \"$skein_task\" ] && skein_soon; then {first}; skein_first=$?; fi; \
         kill \"$skein_wait\" 2>/dev/null; if [ ! -e \"$skein_task\" ]; then \
         if [ \"$skein_first\" != 0 ] && skein_soon; then printf %s \"$skein_runs\" >\"$skein_task.due\"; {kept}; \
         else printf %s \"${{skein_runs}}x\" >\"$skein_task.due\"; fi; fi; (exit \"$skein_first\"); fi",
        words = sh_quote(task),
    )
}

/// How soon an agent given a first task must have failed, or its session been killed, for that start
/// not to count as one that gave it.
const FIRST_TASK_TAKES_SECS: u32 = 10;

/// How many starts give a first task to an agent that never says it took it. More than one, since a
/// box can sit at a sign-in or a trust screen, where no hook runs, and be started again.
const FIRST_TASK_GIVEN: usize = 3;

pub(crate) fn agent_attach_argv(
    name: &Name,
    runtime: &RuntimeAdapter,
    tmux_name: &str,
    command: &str,
    wait_for_setup: bool,
) -> Vec<String> {
    let Some(place) = place_of(name) else {
        return refusal_argv(name);
    };
    let shell = agent_session_shell(
        &place,
        name,
        runtime,
        tmux_name,
        command,
        wait_for_setup,
        OnceCreated::Attach,
    );
    place.interactive_argv(&shell)
}

/// What [`agent_session_shell`] does once the agent's session exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OnceCreated {
    /// Become a tmux client of it — the cockpit's terminal, which is the attach every reconnect makes.
    Attach,
    /// Leave it running with nobody attached, and exit with whether it is there
    /// ([`reopen_agent_session`], SKEIN-1071). There is no terminal on the other end of this one,
    /// so a missing CLI exits with its message instead of handing an interactive shell to nobody.
    Leave,
}

use crate::runtime::AGENT_CLI_WAIT_SECS;

/// The shell that finds or creates a box's agent session — **one spelling for the attach and for
/// the reopen**, so a session the Update pane reopens is started exactly as a reconnect would start
/// it: the same resume command, the same instruction refresh and the same tmux settings. Two copies of this would be two places for "how an agent session starts" to disagree.
fn agent_session_shell(
    place: &crate::place::Place,
    name: &str,
    runtime: &RuntimeAdapter,
    tmux_name: &str,
    command: &str,
    wait_for_setup: bool,
    then: OnceCreated,
) -> String {
    let agent = runtime.info.id;
    let executable = runtime.info.executable;
    let setup_wait = if wait_for_setup {
        crate::fleet::initial_setup_wait()
    } else {
        String::new()
    };
    let plugin = crate::runtime::box_plugin();
    let instruction = agent_instruction_setup(
        runtime,
        &plugin,
        &crate::runtime::box_guide_under(&crate::util::fleet_root()),
    );
    // **A first task is the first session's prompt and no other's** (SKEIN-1675). Substituted
    // by the variable that holds the words typed, so nothing the owner typed is read as `{box}`,
    // `{plugin}` or shell. Every session is made with it until the agent
    // says it took it, which the box records ([`first_task_command`]).
    let task = pending_first_task(name);
    let kept = format!(
        "echo 'skein: the first task this box was given has not reached {agent} yet. It is kept, and {agent} opens on it the next time it starts here.'"
    );
    let otherwise = crate::runtime::for_box_with(command, name, &plugin);
    let command = match &task {
        Some(task) => {
            let on_task = |command| {
                crate::runtime::for_box_with(command, name, &plugin)
                    .replace("{prompt}", FIRST_TASK_WORDS)
            };
            let given_up = format!(
                "printf '%s%s\\n' {} {FIRST_TASK_WORDS}",
                sh_quote(&format!(
                    "skein: {agent} was started on the first task this box was given \
                     {FIRST_TASK_GIVEN} times and never said that it took it, so it is not given \
                     again. If it is not done, send it yourself: "
                ))
            );
            let start = FirstTask {
                first: on_task(runtime.interactive_first_task),
                again: on_task(runtime.interactive_first_task_again),
                otherwise,
                kept: kept.clone(),
                given_up,
            };
            first_task_command(task, &start)
        }
        None => otherwise,
    };
    // A box that drops to bash with its first task not yet given says so, and that it is kept.
    let task_kept = match &task {
        Some(task) => format!(
            "[ -e {marker} ] || {kept}; ",
            marker = first_task_marker(task)
        ),
        None => String::new(),
    };
    // Single-quoted: tmux's shell is given the guard as written, `$?` and all, and the attach
    // shell expands nothing in it, nor in a first task.
    let command = sh_quote(&guarded_agent_command(agent, &command));
    // Every `tmux` below is this box's server, socket-qualified because the sandbox is shared: session
    // names are identical across boxes, so without the socket two boxes would both find a live
    // `skein-agent` on the sandbox's one server and attach to each other's.
    let tmux = place.tmux();
    let configure = TMUX_CONFIGURE.replace("tmux ", &format!("{tmux} "));
    // **A missing CLI is waited for before it is called missing** (SKEIN-1413). Every box runs the
    // sandbox's one copy, and an install into it (`skein_npm_install`) can leave it missing for a
    // moment; on 2026-10-31, before installs were staged, it was missing for seconds while skein
    // restarted, and three boxes started in that window dropped to bash. Polled once a second, so
    // a CLI that comes back is used the moment it does, and a box with no CLI at all waits this
    // long and no longer.
    let cli_wait = format!(
        "skein_cli_wait=0; while ! command -v {executable} >/dev/null 2>&1 && [ \"$skein_cli_wait\" -lt {AGENT_CLI_WAIT_SECS} ]; do \
         [ \"$skein_cli_wait\" = 0 ] && echo 'skein: waiting for {agent}, which may be being installed'; \
         sleep 1; skein_cli_wait=$((skein_cli_wait + 1)); done; "
    );
    // A CLI still missing is said into the launch record before the shell gives up (SKEIN-1685):
    // no guard runs in this branch, so nothing else would say why this box has no agent.
    let missing = crate::runtime::agent_cli_missing_note(agent, executable, AGENT_CLI_WAIT_SECS);
    let (no_cli, last) = match then {
        OnceCreated::Attach => (
            "exec bash -li".to_string(),
            format!("exec {tmux} -u attach-session -t {tmux_name}"),
        ),
        OnceCreated::Leave => (
            "exit 1".to_string(),
            format!("{tmux} has-session -t {tmux_name}"),
        ),
    };
    format!(
        "{setup_wait}{cli_wait}if ! command -v {executable} >/dev/null 2>&1; then echo 'skein: {agent} is not on this box after {AGENT_CLI_WAIT_SECS} s. An install of the agent CLI may be in progress: stop and start the box to try again. If this sandbox has no {agent}, create a {agent} box, or install and authenticate the CLI here to take over.'; {missing}; {task_kept}{no_cli}; fi; \
         if ! command -v tmux >/dev/null 2>&1; then echo 'skein: tmux is required for durable sessions but is missing; recreate this box or install tmux'; exit 1; fi; \
         created=0; if ! {tmux} has-session -t {tmux_name} 2>/dev/null; then {instruction}; {tmux} new-session -d -s {tmux_name} {command}; created=1; fi; \
         if [ \"$created\" = 1 ]; then {tmux} set-option -t {tmux_name} @skein-agent-contract {TMUX_AGENT_CONTRACT}; fi; \
         {configure}{last}"
    )
}

/// Stop one runtime's persistent tmux process without touching the sandbox or another provider's
/// native session. Reattaching recreates it through that adapter's native resume command.
///
/// **Its scope is the agent's session and nothing else, deliberately.** This and [`stop_box`] read
/// like the same act and are not: the box keeps running here, and everything else in it keeps
/// running with it — the box's own shell, another runtime's session, and whatever the agent left in
/// the background. A `kill-session` that also swept the box's mount namespace would take a dev
/// server somebody deliberately left up, on a button whose label is "restart the agent".
///
/// The other act has a name now: `skein restart <box>` stops the box — every process in it — and
/// starts it again, which is also what rebuilds its isolation from the current launcher. So the two
/// are distinguishable by what the person asked for rather than by what a signal happens to reach,
/// which is what they were not when this only ever ended the pane's process group.
pub fn restart_agent_session(name: &Name, runtime: Option<&str>) -> Result<(), String> {
    let runtime = runtime
        .map(str::to_string)
        .unwrap_or_else(|| agent_for_box(name));
    let runtime = runtime.as_str();
    if !valid_runtime(runtime) {
        return Err(crate::runtime::runtime_refusal(runtime));
    }
    match not_up(name) {
        None => {}
        Some(NotUp::NotRunning) => {
            return Err(format!(
                "box {name:?} is not running: opening its Agent tab starts it again"
            ))
        }
        Some(NotUp::CannotTell) => {
            return Err(format!(
                "skein could not tell whether box {name:?} is running, so it restarted nothing. \
                 Try again"
            ))
        }
    }
    let session = agent_session_name(name, runtime);
    let place = crate::place::located(name)?;
    // `session` is built from a validated box name and a validated runtime, so it is safe to spell
    // into a shell string here — and going through the place is what aims kill-session at this
    // box's own server rather than whichever one answers on the sandbox's default socket.
    // Through `spawning` for the reason `Place::command` goes through it: the line below runs this
    // argv, and a test that reached here without a stand-in would kill a tmux session on the
    // owner's live fleet (SKEIN-764). `run_capture` rather than `Place::exec` because this caller
    // wants stdout, stderr and the code kept apart, which `exec` folds together.
    let argv =
        place.spawning(place.exec_argv(&format!("{} kill-session -t {session}", place.tmux())));
    let args: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
    let (out, err, code) = run_capture(&argv[0], &args)?;
    // No such session is one already ended: a box just started has only its shell's (SKEIN-2067).
    // tmux's own words for it, so that a server that did not answer is still a failure.
    if code == 0 || err.trim() == format!("can't find session: {session}") {
        Ok(())
    } else {
        let detail = if err.trim().is_empty() { out } else { err };
        Err(if detail.trim().is_empty() {
            format!("could not restart {runtime} session")
        } else {
            detail.trim().to_string()
        })
    }
}

/// What a box is started from: its registered repository, and the branch it is on — `branch`
/// when the caller names one, else the branch its probe or launch spec recorded, else empty for
/// the repo's base branch.
///
/// Shared by `skein start`, `skein restart` and the cockpit's whole-box restart, so a box that
/// cannot be started is refused in the same words wherever it was asked from — and, for a restart,
/// refused *before* anything is stopped.
pub fn start_target(name: &str, branch: Option<&str>) -> Result<(Repo, String), String> {
    // `skein start` of a box that is not on disk yet makes one, so it is refused as the create
    // route is on a machine set to hold no repos. A box already here is left to the rules below.
    //
    // A census that failed is read as a box not here yet (SKEIN-360): the refusal is then the
    // cautious answer, and it says that skein could not tell.
    match crate::fleet::name_taken(name) {
        Ok(true) => {}
        Ok(false) => {
            if let Some(why) = crate::config::holds_refusal() {
                return Err(why);
            }
        }
        Err(census) => {
            if let Some(why) = crate::config::holds_refusal() {
                return Err(format!(
                    "{why}\n(skein could not tell whether {name} is already here: {census})"
                ));
            }
        }
    }
    // **Not answerable with `--uncovered`, and saying so is the point.** A box whose name matches
    // no repository is uncovered (`fleet::refuse_if_uncovered`), but that is the smaller half of
    // what is missing here: there is no remote to clone from and no store to link, so there is no
    // box to start however exposed anyone is willing to have it. The step that works is the name or
    // the registration, and this says both rather than leaving `skein repos` to be interpreted.
    let repo = repo_for_box(name)?.ok_or_else(|| {
        format!(
            "no registered repo for box {name}, so skein has nothing to clone it from, no store \
             to link into it, and no mounts it could name as the box's own.\n\
             The rail lists the repos skein knows — a box whose name starts with one of their ids \
             is matched with no further ceremony.\n\
             Add a repo registers a repository skein does not have yet."
        )
    })?;
    // Here and not only in `fleet::start_box`, so a restart of an archived repo's box is refused
    // before anything is stopped (SKEIN-1657).
    crate::repos::refuse_if_archived(&repo.id, name)?;
    // Empty is an answer, not a refusal: the base branch. A caller that passes one — the create
    // route's launch passes `--branch ''` for a new box — is taken at its word. Otherwise the branch
    // the box was last recorded on, from its probe or its launch spec, and never one read out of
    // its name: a box made on the base is not named after a branch, and its name read as one is a
    // branch nobody made. (`repos::branch_of` gives the same answer for a repo box now, SKEIN-1649,
    // but it falls back to host git for a box of no repo, which this cannot reach.) A restart
    // of a box whose branch nothing recorded keeps its tree — the branch is only read when there is
    // no tree to keep (`clone_script`).
    let branch = match branch {
        Some(b) => b.trim().to_string(),
        None => crate::registry::registry_entry_for_box(name)
            .map(|b| b.branch)
            .filter(|b| !b.is_empty() && b != "?")
            .or_else(|| crate::repos::launch_spec_branch(name))
            .unwrap_or_default(),
    };
    Ok((repo, branch))
}

/// Stop a box and start it again through the launcher this skein installs — `skein restart <box>`,
/// and the cockpit's Restart for a box that started under an older launcher (SKEIN-1326). One path
/// for both, so the button does exactly what the command the health line names does.
///
/// **The whole box, not the agent**, which is [`restart_agent_session`]'s job and the reason this
/// exists beside it: a box keeps the mount namespace it was born with, and everything
/// `box-session.sh` builds — its binds, its isolation, the `~/shared` link's target — is built only
/// here, at start. So this ends every process in the box, the box's own shell and anything left
/// running in the background included. Its tree, its private home and its conversation are on disk
/// and are kept.
///
/// Everything that can refuse the start is asked before anything is stopped: that the box has a
/// repository to start from, and what the start itself asks before its stop
/// ([`crate::fleet::StartStep`]). A restart that stopped a box it then could not start would leave
/// somebody with less than they pressed the button on. And that there is a box: a name with nothing
/// of one here, a box deleted since its page was drawn, is refused rather than made (SKEIN-2065).
///
/// The stop itself is best-effort, deliberately: a box whose session is already gone must still be
/// startable, and refusing would leave the case people most want this for — a half-dead box — with
/// nothing to press. The start is not: when it fails, the error says whether the box was stopped,
/// because that is what the person now has.
///
/// **Its failures are kept for the board and the terminal that asks later, whoever pressed it**
/// (SKEIN-1932): a refusal before the start, here, and the start's own, which keeps its reason and
/// the step it stopped at and drops both when it succeeds. Here rather than in each caller because the callers are a terminal, the
/// cockpit's route and the update pane, and only the terminal's once kept them.
///
/// Answers the branch the box was started on and what the start handed back for the person
/// ([`Restarted`]).
///
/// `why` is what the stop says stopped the box ([`stop_box`]): the person's restart, or skein's
/// rollout.
///
/// **Held from before the stop until the box is up** ([`crate::fleet::hold_start`], SKEIN-2059), so
/// a terminal that finds the box down meanwhile waits for this rather than starting it too.
pub fn restart_box(
    name: &Name,
    branch: Option<&str>,
    why: crate::reports::StopReason,
) -> Result<Restarted, String> {
    let _one =
        crate::fleet::hold_start_unless_deleted(name, &mut |said| eprintln!("skein: {said}"))?;
    restart_box_held(name, branch, why)
}

/// [`restart_box`] on the branch the box was on, then its agent reopened on its conversation
/// ([`reopen_agent_session`]), for a restart nobody has a terminal waiting on. Under the one hold:
/// a terminal let in between the two would start the agent itself, and the reopen would end it.
///
/// `Err` is a box that was not restarted. `Ok(Some)` is one that was, and is up without its agent,
/// saying why and what to do: its restart ended whatever it was running all the same.
pub fn restart_box_and_reopen(
    name: &Name,
    why: crate::reports::StopReason,
) -> Result<Option<String>, String> {
    let _one =
        crate::fleet::hold_start_unless_deleted(name, &mut |said| eprintln!("skein: {said}"))?;
    let restarted = restart_box_held(name, None, why)?;
    for warning in &restarted.warnings {
        eprintln!("{warning}");
    }
    Ok(reopen_agent_session(name).err().map(|why| {
        format!(
            "the box is up, but its agent was not reopened ({why}). Open its Agent tab to start it"
        )
    }))
}

/// [`restart_box`] for a caller holding [`crate::fleet::hold_start`].
fn restart_box_held(
    name: &Name,
    branch: Option<&str>,
    why: crate::reports::StopReason,
) -> Result<Restarted, String> {
    // Before anything that would make it: a page with an old row can ask for the restart of a box
    // that has been deleted (SKEIN-2065). Not kept as a failed start, which would be a row of its own.
    if !crate::fleet::box_is_here(name) {
        return Err(format!(
            "there is no box called {name}, so there is nothing to restart. It may have been deleted"
        ));
    }
    let (repo, branch) = start_target(name, branch).inspect_err(|why| {
        crate::fleet::remember_start_failure(name, why);
    })?;
    let warnings =
        crate::fleet::start_box_again(name, &repo, &branch, shared_record(name), &|| {
            stop_box(name, why)
        })?;
    Ok(Restarted { branch, warnings })
}

/// A restart that brought the box up ([`restart_box`]).
#[derive(Debug)]
pub struct Restarted {
    /// The branch the box was started on, empty for its repo's base branch.
    pub branch: String,
    /// What the person who asked must be shown, which the start did not print
    /// ([`crate::fleet::start_box`]'s answer): an uncapped box's warning.
    pub warnings: Vec<String>,
}

/// **Bring a box up as `skein start` does**, a manual box on `branch`, or on the branch it was last
/// on when the caller names none ([`start_target`]). Answers the branch it was started on and what
/// the start handed back for the person ([`crate::fleet::start_box`]).
///
/// The one way in for a start that is not a restart or a terminal's: `skein start`, which is also
/// what the cockpit's create runs, and a moved repo's boxes ([`start_arrived_repo`]). **Under
/// [`crate::fleet::hold_start`]** (SKEIN-2063), so one that finds the box being restarted waits for
/// that, and what the box is started from is read once it is held: the restart may have been given
/// another branch.
pub fn bring_box_up(name: &Name, branch: Option<&str>) -> Result<(String, Vec<String>), String> {
    let _one =
        crate::fleet::hold_start_unless_deleted(name, &mut |said| eprintln!("skein: {said}"))?;
    let (repo, branch) = start_target(name, branch)?;
    let warnings = crate::fleet::start_box(
        name,
        &repo,
        &branch,
        "exec bash -l",
        crate::place::Purpose::Manual,
    )?;
    Ok((branch, warnings))
}

/// **Start a repo moved here, given the machine it left's answer** (`docs/designs/move-a-repo.md`
/// §6): [`crate::repos::finish_arrival`], each box it names started as `skein start` starts one,
/// a manual box on its recorded branch. One function for `skein unarchive <id> --arrived <code>`
/// and the repo page's field, so the two start the same boxes the same way.
pub fn start_arrived_repo(id: &str, code: &str) -> Result<crate::repos::Arrived, String> {
    crate::repos::finish_arrival(id, code, start_arrived_box)
}

/// Start the boxes of a repo moved here that [`start_arrived_repo`] was stopped before, and say how
/// each went. Nothing while they are being started.
pub fn start_the_rest_of(id: &str) -> Result<Vec<String>, String> {
    let ended = crate::repos::start_the_rest(id, start_arrived_box)?;
    let (started, warnings) = ended.unwrap_or_default();
    let started = started.into_iter().map(|name| {
        format!("started {name}, which was running when {id} was moved here and was still to start")
    });
    Ok(started.chain(warnings).collect())
}

fn start_arrived_box(name: &str) -> Result<(), String> {
    let (_, warnings) = bring_box_up(&Name::checked(name)?, None)?;
    // Printed, as the start printed it before it handed it back: what is answered names boxes,
    // not what each start said.
    for warning in warnings {
        eprintln!("{warning}");
    }
    Ok(())
}

/// **Delete the copy a move left here** (design, "On the source, afterwards"):
/// [`crate::repos::delete_copy`] over `boxes`, the repo's boxes on this fleet
/// (`volume::repo_boxes`), each deleted as a box's own Delete deletes it ([`destroy_box`]). A box
/// never placed here has nothing in the sandbox to tear down, and its files go with the rest of the
/// copy. No tracker token is revoked, since the boxes there may be using it, and what may be left of
/// one is said ([`crate::tracking::left_by_move`]). One function for `skein delete-copy` and the repo page's Delete the copy here.
pub fn delete_copy_left_behind(
    id: &str,
    boxes: &[String],
    only_here: &[String],
    typed: Option<&str>,
) -> Result<crate::repos::DeletedCopy, String> {
    let gone = crate::tracking::others_with_tokens(id, boxes);
    let mut deleted = crate::repos::delete_copy(id, boxes, only_here, typed, |name| {
        if shared_record(name).is_none() {
            return Ok(crate::tracking::let_go_of_deleted(name));
        }
        destroy_box(&Name::checked(name)?)
    })?;
    let left = gone
        .iter()
        .filter_map(|name| crate::tracking::let_go_of_deleted(name));
    deleted.warnings.extend(left);
    Ok(deleted)
}

/// Restart a box's agent onto whatever CLI the sandbox now has, and **reopen its conversation
/// without sending it anything** — the Update pane's per-box press (SKEIN-1071).
///
/// Two steps, and the second is the whole reason this exists beside [`restart_agent_session`]:
///
/// 1. [`restart_agent_session`] ends the agent's tmux session. That alone leaves the box with no
///    agent until somebody opens its terminal, which is what the board's own restart relies on — it
///    reconnects the terminal right after. The Update pane has no terminal to reconnect.
/// 2. The session is created again, detached, by the same shell a reconnect runs
///    ([`agent_session_shell`]) with the runtime's `interactive_resume`, `claude --continue`,
///    which reopens the conversation and waits at its prompt.
///
/// **Never a headless `--print` with a prompt.** That SENDS a turn (the old page's Continue did,
/// "Yes, please proceed.", until it went, SKEIN-1735). The offer this backs says "nothing is sent
/// to it", and a restart that started a turn would make it false on a box the person was told is
/// waiting for them.
///
/// **What the first step stops**, measured with tmux 3.6 on 2026-09-24: `kill-session` hangs up
/// the pane, so the agent and whatever it runs in the foreground or as an ordinary background job
/// stop with it. A process that ignores SIGHUP (`nohup`, a `trap '' HUP`) or left the session
/// (`setsid`) keeps running, as [`restart_agent_session`]'s own note says of what the agent "left
/// in the background".
///
/// One box per call, by its signature. The caller re-checks the turn state; this does not know it.
pub fn reopen_agent_session(name: &Name) -> Result<(), String> {
    restart_agent_session(name, None)?;
    let runtime = resolve_runtime(&agent_for_box(name));
    let session = agent_session_name(name, runtime.info.id);
    let place = crate::place::located(name)?;
    let shell = agent_session_shell(
        &place,
        name,
        runtime,
        &session,
        runtime.interactive_resume,
        false,
        OnceCreated::Leave,
    );
    place.exec(&shell, Duration::from_secs(60)).map(|_| ())
}

/// The shell command that (re)starts an agent, resuming prior history when the runtime supports it —
/// run inside the `skein-agent` tmux session by [`attach_argv`] (the per-runtime seam). Claude uses
/// `--continue`; a future runtime adds its command in the adapter table.
#[cfg(test)]
pub(crate) fn agent_resume_cmd(agent: &str) -> String {
    runtime_adapter(agent)
        .map(|runtime| runtime.interactive_resume.to_string())
        .unwrap_or_else(|| agent.to_string())
}

/// What to run instead of an attach when the box has no placement record.
///
/// A terminal has to be handed *something*, and every alternative is worse: an empty argv leaves a
/// blank pane, and addressing `sbx exec <name>` states as fact that skein owns a sandbox it may never
/// have made. This prints one line and exits, so the pane carries the reason.
fn refusal_argv(name: &str) -> Vec<String> {
    vec![
        "sh".into(),
        "-c".into(),
        format!(
            "echo 'skein: {name} has no placement record, so skein does not know where it runs. \
             If its start failed, it needs starting again. A sandbox you made yourself is \
             not one skein can reach.' >&2; exit 1"
        ),
    ]
}

/// `sbx` argv for an interactive *shell* in the box — a plain terminal to run commands in, separate
/// from the agent session. Uses a persistent `skein-shell` tmux session when tmux is present (so this
/// terminal survives reconnects). tmux is part of the managed-box contract; refusing to open a
/// direct shell avoids presenting a terminal whose process dies on reload. Override the whole
/// command with $SKEIN_SHELL_CMD (`sh -c`).
pub fn shell_argv(name: &Name) -> Vec<String> {
    // No placement ⇒ not a box skein made. Refusing in-band rather than addressing a sandbox named
    // after the box: that guess is what turned "your start failed" into sbx's `no sandbox named …`,
    // arriving from the wrong layer. `absent_box_reason` says the same thing earlier and better; this
    // is the backstop for any path that reaches here without asking it.
    let Some(place) = place_of(name) else {
        return refusal_argv(name);
    };
    let tmux = place.tmux();
    let configure = TMUX_CONFIGURE.replace("tmux ", &format!("{tmux} "));
    place.interactive_argv(&format!(
        "if ! command -v tmux >/dev/null 2>&1; then echo 'skein: tmux is required for durable sessions but is missing; recreate this box or install tmux'; exit 1; fi; if ! {tmux} has-session -t skein-shell 2>/dev/null; then {tmux} new-session -d -s skein-shell; fi; {configure}exec {tmux} -u attach-session -t skein-shell"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{load_config, save_config, Config};
    use crate::place::{record_place, PlaceRecord};
    use crate::repos::save_repos;
    use crate::testutil::*;

    /// **At server start, the tracker token on record for a box that is gone, or has only settings
    /// left, is queued to be revoked, and a live box keeps its own** (SKEIN-1351, SKEIN-2145).
    ///
    /// What would make it fail: `departed_box_names` leaving out the box with settings, or not subtracting the live boxes (the live box's
    /// token is queued, and its record goes), or `queue_departed_tokens` keeping the departed box's
    /// record (its connection cannot be removed), or forgetting a token it did not queue.
    #[test]
    fn at_start_only_a_departed_boxs_tracker_token_is_queued() {
        let _g = env_lock();
        let (home, fleet) = (tempdir(), tempdir());
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        fs::create_dir_all(fleet.join("web-main/tree")).unwrap();
        crate::tracking::upsert_connection(Some("old"), "old", "http://127.0.0.1:1", None).unwrap();
        let record = |name: &str| crate::state::boxes::tracking_minted(&home, name);
        for (name, at) in [
            ("web-asked", "old"),
            ("web-main", "old"),
            ("web-gone", "old"),
            ("web-odd", "vanished"),
        ] {
            fs::create_dir_all(record(name).parent().unwrap()).unwrap();
            fs::write(record(name), at).unwrap();
        }

        crate::state::declared::turn(&home, "web-asked", "nap", true).unwrap();

        let gone = crate::fleet::departed_box_names().unwrap();
        assert_eq!(gone, ["web-asked", "web-gone", "web-odd"]);
        let said = crate::tracking::queue_departed_tokens(&gone);
        assert_eq!(said.len(), 3, "{said:?}");
        assert!(
            said[2].contains("Revoke the agent web-odd"),
            "a token nothing here can revoke was not handed on: {said:?}"
        );
        assert_eq!(
            crate::tracking::pending_revocations().unwrap(),
            ["web-asked", "web-gone"].map(|name| crate::tracking::Waiting {
                name: name.into(),
                connection: "old".into(),
                agent: name.into(),
            })
        );
        assert!(!record("web-gone").exists() && !record("web-asked").exists());
        assert!(record("web-main").exists() && record("web-odd").exists());
        // The live box still holds the connection, and the departed one no longer does.
        let held = crate::tracking::remove_connection("old").unwrap_err();
        assert!(
            held.contains("web-main") && !held.contains("web-gone"),
            "{held}"
        );
    }

    #[test]
    fn repo_launch_command_uses_skein_kit_and_persistent_session() {
        let _g = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);
        // This is the sandbox-per-box path, which is now the opt-in one.
        save_config(&Config {
            fleet_sandbox: String::new(),
            ..Config::default()
        })
        .unwrap();
        let store = home.join("st").join(".claude");
        let repo = Repo {
            id: "thing".into(),
            source: "s".into(),
            store: store.to_string_lossy().into_owned(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        };
        // box name is the slug `thing-feat-auth`; the REAL branch (with the slash) is feat/auth.
        let cmd = repo_launch_command_as("thing-feat-auth", &repo, "feat/auth", None);
        // `skein start`, not `sbx create`: a box is assembled inside the shared sandbox by a sequence
        // of round-trips, which no single shell line can express.
        assert!(
            cmd.contains(" start 'thing-feat-auth' --branch 'feat/auth' --agent 'claude'"),
            "the launcher carries the real branch and the runtime: {cmd}"
        );
        // the launch spec carries the real branch (feat/auth) for the kit to check out — not the slug
        let spec = crate::repos::launch_spec_path("thing-feat-auth");
        let txt = fs::read_to_string(&spec).unwrap();
        assert!(txt.contains("\"branch\": \"feat/auth\""), "spec was: {txt}");
        env::remove_var("SKEIN_HOME");
    }

    // A box belongs to a registered repo, and there is no other way to make one. The env-var mode
    // (a `sandboxes.json` and the variables `tools/env-lock-check.py` now holds unread) built a box
    // as its own microVM via `sbx create`; both went at once, because a box in the shared sandbox is
    // assembled from a repo to clone and a store to mount, and that mode supplied neither per box.
    //
    // What matters is that the refusal is *legible*: this string is run by `sh -c` in a terminal, so
    // an unregistered name has to explain itself there rather than fail somewhere in sbx.
    #[test]
    fn a_box_outside_a_registered_repo_is_refused_with_the_fix_in_the_message() {
        let _g = env_lock();
        env::set_var("SKEIN_HOME", tempdir());
        env::remove_var("SKEIN_LAUNCH_CMD");
        let cmd = launch_command_as("nobody-x", "x", None);
        assert!(
            cmd.contains("belongs to no registered repo") && cmd.contains("with Add a repo"),
            "the terminal must be told what to do about it, and with the argument that command \
             actually takes: {cmd}"
        );
        // And never a path (SKEIN-588). `registrable_source` accepts https/http and
        // nothing else, so `skein add <git-url|path>` — which this said until then — sent the one
        // reader who is already stuck to the one source `add_repo` is certain to refuse. Matched on
        // the usage slot rather than on the word "path", so a sentence that happens to mention one
        // is still allowed; offering one in the command is not.
        assert!(
            !cmd.contains("|path") && !cmd.contains("<path"),
            "the fix printed to the terminal must not offer a local path: {cmd}"
        );
        assert!(
            cmd.contains("exit 1") && !cmd.contains(" start "),
            "and nothing may be created: {cmd}"
        );

        // $SKEIN_LAUNCH_CMD still wins outright, with {branch}/{name} substituted + shell-quoted.
        // It is the seam for anyone driving box creation themselves, and it never consulted repos.
        env::set_var("SKEIN_LAUNCH_CMD", "setup.sh {branch} {name}");
        assert_eq!(
            launch_command_as("thing-x", "x", None),
            "setup.sh 'x' 'thing-x'"
        );
        env::remove_var("SKEIN_LAUNCH_CMD");
        env::remove_var("SKEIN_HOME");
    }

    // Every box is brought up by `skein start` inside the shared sandbox. This used to be one of two
    // shapes, chosen by whether `fleet_sandbox` was named; clearing it gave each box its own microVM.
    // That model is gone — reservations sum, and eight of them do not fit on one machine — so the
    // remaining job of this test is that the launcher skein hands to `sh -c` is actually runnable.
    #[test]
    fn a_box_is_brought_up_by_skein_rather_than_by_sbx_create() {
        let _g = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);
        env::remove_var("SKEIN_LAUNCH_CMD");
        save_repos(&[Repo {
            id: "web".into(),
            source: "git@github.com:o/web.git".into(),
            store: crate::state::home::repo_store(&home, "web")
                .join(".claude")
                .to_string_lossy()
                .into(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        }])
        .unwrap();

        let fleet = launch_command_as("web-feat-x", "feat/x", None);
        assert!(
            fleet.contains(" start 'web-feat-x' --branch 'feat/x' --agent 'claude'"),
            "a box is brought up by skein, not by `sbx create`: {fleet}"
        );
        // Runnable, not merely correct. The cockpit is normally run straight out of a build, where
        // nothing called `skein` is on $PATH — creating a box died on `sh: skein: command not found`
        // and then reconnected forever onto a sandbox that was never made.
        let launcher = fleet.split_whitespace().next().unwrap();
        assert!(
            launcher.ends_with("skein") || launcher.ends_with("skein'"),
            "the launcher must name the skein binary: {fleet}"
        );
        if launcher != "skein" {
            assert!(
                std::path::Path::new(launcher.trim_matches('\'')).is_file(),
                "an absolute launcher must exist, or `sh -c` cannot run it: {launcher}"
            );
        }
        env::remove_var("SKEIN_HOME");
    }

    /// **A new box's first attach starts the runtime fresh, even when its launch spec still names a
    /// takeover's handoff** (SKEIN-1513). Nothing writes a snapshot any more and the kit restores
    /// none, so there is no conversation to continue.
    ///
    /// What would make it fail: the first attach reading the spec's `handoff` again and starting
    /// with `--continue` (the second assertion).
    #[test]
    fn a_first_attach_starts_fresh_whatever_the_launch_spec_names() {
        let _g = env_lock();
        // The agent's command names skein's plugin under the fleet root (SKEIN-1056).
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", "/fleet-root-example");
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);
        env::remove_var("SKEIN_LAUNCH_CMD");
        placed("web-feat-x");
        let repo = Repo {
            id: "web".into(),
            source: "git@github.com:o/web.git".into(),
            store: crate::state::home::repo_store(&home, "web")
                .join(".claude")
                .to_string_lossy()
                .into(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        };
        save_repos(std::slice::from_ref(&repo)).unwrap();

        write_launch_spec_for_agent("web-feat-x", "feat/x", "claude").unwrap();
        let fresh =
            initial_attach_argv_as(&crate::util::Name::new("web-feat-x").unwrap(), "claude")
                .join(" ");
        assert!(
            fresh.contains("claude --name") && !fresh.contains("--continue"),
            "an ordinary new box has nothing to continue: {fresh}"
        );

        // A spec the removed takeover wrote, naming the snapshot the box was rebuilt from.
        fs::write(
            crate::repos::launch_spec_path("web-feat-x"),
            r#"{"branch":"feat/x","agent":"claude",
                "handoff":{"source":"web-feat-x","dir":"handoff/r1"}}"#,
        )
        .unwrap();
        let named =
            initial_attach_argv_as(&crate::util::Name::new("web-feat-x").unwrap(), "claude")
                .join(" ");
        assert!(
            !named.contains("--continue"),
            "the first attach still reads a handoff from the launch spec: {named}"
        );
        env::remove_var("SKEIN_HOME");
    }

    /// A placement standing only for its socket — the anchor deliberately unverifiable, so the
    /// namespace sweep skips itself and what is left under test is the cgroup half.
    ///
    /// Empty `generation` is not a shortcut: it is the shape of every record written before the
    /// stamp existed, and [`crate::fleet::namespace_kill`] treats it as "cannot be checked", which
    /// is the only safe reading. A test that handed it a *verifiable* anchor would be a test that
    /// sweeps this machine's own namespace.
    fn placed_at(sock: &std::path::Path) -> crate::place::PlaceRecord {
        crate::place::PlaceRecord {
            sock: sock.to_string_lossy().into_owned(),
            ..Default::default()
        }
    }

    /// Run the stop script for real, and watch it reach a process that left the tmux tree.
    ///
    /// The cgroup step is pointed at a scratch directory, because **a box cannot make a real
    /// cgroup** — `sudo` inside one is a user namespace mapping a single uid, and refuses by design.
    /// So what is proved here is the half a test can prove: the script writes `1` to *this box's*
    /// `cgroup.kill` and to nothing else. That the write kills every member is the kernel's
    /// contract, and it is the contract precisely because membership is not something a process can
    /// shed by forking — which is what `tmux kill-server` could not say.
    ///
    /// `sudo` is shimmed to run its argument, the same way the launcher's ceiling test does.
    /// A docker that writes each call it is given to `<dir>/docker.log` and answers `ps --format`
    /// with one unlabelled container, for the scripts to run instead of this machine's daemon
    /// (SKEIN-1408). Pinned as `$SKEIN_TEST_DOCKER`, which `fleet::docker_program` refuses a test
    /// without.
    fn recording_docker(
        dir: &std::path::Path,
        pins: &mut crate::testutil::EnvPins,
    ) -> crate::testutil::DockerStandIn {
        let docker = dir.join("docker");
        pins.set("SKEIN_TEST_DOCKER", &docker);
        crate::testutil::docker_stand_in(
            &docker,
            &format!(
                "echo \"$*\" >> {log}\n\
                 case \"$*\" in \"ps --format \"*) echo stray-db ;; \
                 \"ps --filter label=\"* | \"ps -q --filter label=\"* | \"ps -aq --filter label=\"*) ;; *) not_told ;; esac",
                log = sh_quote(&dir.join("docker.log").to_string_lossy()),
            ),
        )
    }

    /// **What failed SKEIN-1408 is the last assertion**: the stop's docker calls reach the fixture,
    /// so the orphan report names the fixture's `stray-db` rather than this machine's containers.
    /// Broken by a bare `docker` in `unattributed_containers` (the sabotage that was run: the log
    /// has no `ps --format` line, and the real containers are listed on stderr again).
    #[test]
    fn stopping_a_box_reaches_the_processes_that_left_its_tmux_tree() {
        let _g = env_lock();
        let mut pins = crate::testutil::env_pins();
        let dir = tempdir();
        let _docker = recording_docker(&dir, &mut pins);
        pins.set("SKEIN_TEST_CGROUP_ROOT", dir.join("cgroup"));
        let cg = dir.join("cgroup/skein/thing-x");
        fs::create_dir_all(&cg).unwrap();
        fs::write(cg.join("cgroup.kill"), "").unwrap();
        let sock = dir.join("session.sock");
        fs::write(&sock, "").unwrap();

        let ran = run_as_root(
            &crate::fleet::stop_script("thing-x", &placed_at(&sock)),
            &dir,
        );
        assert_eq!(ran, 0, "stopping a box must not fail on the way out");
        assert_eq!(
            fs::read_to_string(cg.join("cgroup.kill")).unwrap().trim(),
            "1",
            "nothing ended the processes that had been reparented out of the tmux tree"
        );
        assert!(
            !sock.exists(),
            "the socket is what liveness reads, so a stop has to remove it"
        );

        // A box with no cgroup at all — delegation missing, which the launcher records as
        // `uncapped no-cgroup-delegation` — must still stop exactly the way it did before.
        let bare = tempdir();
        pins.set("SKEIN_TEST_CGROUP_ROOT", bare.join("cgroup"));
        let bare_sock = bare.join("session.sock");
        fs::write(&bare_sock, "").unwrap();
        assert_eq!(
            run_as_root(
                &crate::fleet::stop_script("thing-x", &placed_at(&bare_sock)),
                &bare
            ),
            0,
            "a box without a cgroup must stop rather than report an error"
        );
        assert!(!bare_sock.exists());

        let asked = fs::read_to_string(dir.join("docker.log")).unwrap_or_default();
        for call in [
            "ps -q --filter label=skein.box=thing-x",
            "ps --filter label=skein.box --format {{.Names}}",
            "ps --format {{.Names}}",
        ] {
            assert!(
                asked.lines().any(|l| l == call),
                "the stop did not ask the test's docker `{call}`, so it asked another one — the \
                 machine's own daemon, if it has one. The test's docker was asked:\n{asked}"
            );
        }
    }

    /// **A stop takes away the box's socket only once nothing answers it** (SKEIN-2062), and says
    /// so when something still does. A link is taken away whatever is at its other end: a box can
    /// put one there, to a server that is not its own.
    ///
    /// What would make it fail: the script's `rm` with no question before it (the listening socket
    /// goes and the stop answers success); the link followed.
    #[test]
    fn a_stop_keeps_a_socket_that_still_answers_and_says_so() {
        let _g = env_lock();
        let mut pins = crate::testutil::env_pins();
        let dir = tempdir();
        let _docker = recording_docker(&dir, &mut pins);
        pins.set("SKEIN_TEST_CGROUP_ROOT", dir.join("cgroup"));
        let stop = |sock: &std::path::Path| {
            let script = crate::fleet::stop_script("thing-x", &placed_at(sock));
            let ran = std::process::Command::new("bash")
                .arg("-c")
                .arg(format!("sudo() {{ \"$@\"; }}\n{script}\n"))
                .output()
                .expect("run the stop script");
            assert!(ran.status.success());
            String::from_utf8_lossy(&ran.stdout).trim().to_string()
        };
        let sock = dir.join("session.sock");
        let listening = std::os::unix::net::UnixListener::bind(&sock).expect("a listener");
        let link = dir.join("link.sock");
        std::os::unix::fs::symlink(&sock, &link).unwrap();

        assert_eq!(stop(&sock), "SKEIN_STILL_RUNNING");
        assert!(sock.exists(), "a live session lost its socket");
        assert_eq!(stop(&link), "");
        assert!(!link.is_symlink(), "a link kept the box from starting");

        crate::testutil::close_listener(listening);
        assert!(sock.exists());
        assert_eq!(stop(&sock), "");
        assert!(!sock.exists(), "a dead session's socket was kept");

        assert_eq!(stop(Path::new("")), "", "a record that names no socket");

        // One skein may not ask is not one nothing answers (SKEIN-2095). Root may ask any.
        // SAFETY: takes nothing and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            crate::testutil::skip("root may connect to any socket");
            return;
        }
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &std::path::Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap()
        };
        let shut = dir.join("shut");
        fs::create_dir(&shut).unwrap();
        let hidden = shut.join("session.sock");
        let _listening = std::os::unix::net::UnixListener::bind(&hidden).unwrap();
        mode(&shut, 0o000);
        let said = stop(&hidden);
        mode(&shut, 0o700);
        assert_eq!(said, "SKEIN_CANNOT_TELL");
        assert!(crate::fleet::ended("thing-x", &said).is_err());
        assert!(
            hidden.exists(),
            "a session that may be live lost its socket"
        );
        // A box that took the permission off its own socket still stops, and is still seen to run.
        mode(&hidden, 0o000);
        assert_eq!(stop(&hidden), "SKEIN_STILL_RUNNING");
        let barred = dir.join("barred.sock");
        drop(std::os::unix::net::UnixListener::bind(&barred).unwrap());
        mode(&barred, 0o000);
        assert_eq!(stop(&barred), "");
        assert!(!barred.exists());
    }

    /// Destroying does the same and then some, and a cgroup that will not go away is not a failure.
    ///
    /// The scratch cgroup here holds a real file, so `rmdir` cannot succeed — which is the point:
    /// the retry gives up and the destroy still reports success, because the box's tree is gone and
    /// that is what destroying it means. A leftover cgroup is untidy; a destroy that reports failure
    /// leaves the box on the board.
    #[test]
    fn destroying_a_box_ends_it_and_survives_a_cgroup_that_will_not_go() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = crate::testutil::env_pins();
        let _docker = recording_docker(&dir, &mut pins);
        pins.set("SKEIN_TEST_CGROUP_ROOT", dir.join("cgroup"));
        env::set_var("SKEIN_FLEET_ROOT", crate::testutil::fleet_root_beside(&dir));
        let cg = dir.join("cgroup/skein/thing-x");
        fs::create_dir_all(&cg).unwrap();
        fs::write(cg.join("cgroup.kill"), "").unwrap();
        let tree = std::path::PathBuf::from(crate::fleet::box_root(
            &crate::util::Name::new("thing-x").unwrap(),
        ));
        fs::create_dir_all(tree.join("tree")).unwrap();
        let sock = dir.join("session.sock");
        fs::write(&sock, "").unwrap();

        let ran = run_as_root(
            &destroy_script(
                &crate::util::Name::new("thing-x").unwrap(),
                &placed_at(&sock),
            ),
            &dir,
        );
        env::remove_var("SKEIN_FLEET_ROOT");
        assert_eq!(
            ran, 0,
            "a cgroup that will not rmdir must not fail the destroy"
        );
        assert_eq!(
            fs::read_to_string(cg.join("cgroup.kill")).unwrap().trim(),
            "1",
            "a destroyed box left processes running"
        );
        assert!(
            !tree.exists(),
            "the box's tree survived its own destruction"
        );
    }

    /// **A delete whose files could not all be removed says which and why, and keeps the box and
    /// everything skein decided about it; pressed again once they can be, it finishes.** The teardown
    /// is the real script, over a made-up fleet, with a `sudo` and an `unshare` that refuse. The file
    /// that cannot go is one in a directory that cannot be written.
    ///
    /// What would make it fail: the script not saying what is left, or `destroy_box_inner` not
    /// reading it: the delete answers that it worked, and the box is off the board with its files
    /// still in the fleet.
    #[test]
    fn a_delete_that_left_files_says_so_and_keeps_the_box_until_it_is_pressed_again() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid cannot fail and touches no memory.
        assert_ne!(unsafe { libc::geteuid() }, 0, "root can remove anything");
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", &fleet)
            .set("SKEIN_TEST_DOCKER", "/dev/null/docker")
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        register_store(&home, &["thing"]);
        let name = crate::util::Name::new("thing-x").unwrap();
        let kept = fleet.join("thing-x/tree/pgdata");
        fs::create_dir_all(&kept).unwrap();
        fs::write(kept.join("base"), "").unwrap();
        placed("thing-x");
        crate::fleet::set_box_privileged(&name, true).unwrap();
        let bin = home.join("bin");
        fs::create_dir_all(&bin).unwrap();
        for refuses in ["sudo", "unshare"] {
            crate::testutil::write_executable(bin.join(refuses), "#!/bin/sh\nexit 1\n");
        }
        let _crossing = crate::place::seam::install(Box::new(move |argv: &[String]| {
            let script = argv.last().cloned().unwrap_or_default();
            let path = format!("PATH={}:$PATH", sh_quote(&bin.to_string_lossy()));
            Some(vec!["sh".into(), "-c".into(), format!("{path}\n{script}")])
        }));

        fs::set_permissions(&kept, fs::Permissions::from_mode(0o555)).unwrap();
        let refused = destroy_box(&name);
        let still = (
            shared_record("thing-x").is_some(),
            crate::fleet::box_is_privileged(&name),
        );
        fs::set_permissions(&kept, fs::Permissions::from_mode(0o755)).unwrap();
        let why = refused.expect_err("a delete that left files said that it worked");
        assert!(
            why.contains("tree/pgdata/base") && why.contains("ermission denied"),
            "it does not say what is left and why: {why}"
        );
        assert_eq!(still, (true, true), "the box was forgotten: {why}");

        assert_eq!(destroy_box(&name), Ok(None));
        assert!(!fleet.join("thing-x").exists());
        assert!(shared_record("thing-x").is_none());
        assert!(!crate::fleet::box_is_privileged(&name));
    }

    /// **A destroy removes the box's leaf and its job cgroups**, the children that would otherwise
    /// stop the box's own cgroup being removed at all (SKEIN-1419).
    ///
    /// The scratch box cgroup itself keeps the `cgroup.kill` file the kill writes, so it cannot go,
    /// and that is the earlier test's case; the empty children here can, and must.
    ///
    /// What would make it fail: the destroy's `rmdir` given the box's cgroup alone (the sabotage
    /// that was run: `box` and `job-j-1` are still there).
    #[test]
    fn destroying_a_box_removes_its_leaf_and_job_cgroups() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = crate::testutil::env_pins();
        let _docker = recording_docker(&dir, &mut pins);
        pins.set("SKEIN_TEST_CGROUP_ROOT", dir.join("cgroup"));
        env::set_var("SKEIN_FLEET_ROOT", crate::testutil::fleet_root_beside(&dir));
        let cg = dir.join("cgroup/skein/thing-x");
        for child in ["box", "job-j-1"] {
            fs::create_dir_all(cg.join(child)).unwrap();
        }
        let sock = dir.join("session.sock");
        fs::write(&sock, "").unwrap();
        let ran = run_as_root(
            &destroy_script(
                &crate::util::Name::new("thing-x").unwrap(),
                &placed_at(&sock),
            ),
            &dir,
        );
        env::remove_var("SKEIN_FLEET_ROOT");
        assert_eq!(ran, 0);
        for child in ["box", "job-j-1"] {
            assert!(
                !cg.join(child).exists(),
                "{child} was left under the box's cgroup"
            );
        }
    }

    /// Run a launcher-side script, built with the cgroup root pinned at `<root>/cgroup`, with `sudo`
    /// made harmless.
    ///
    /// The root is the test's through `util::cgroup_root`, whose `$SKEIN_TEST_CGROUP_ROOT` is read
    /// only in a test process (SKEIN-1840). It used to be a rewrite of the literal
    /// `/sys/fs/cgroup/` here; the scripts now carry no such literal, and this refuses one that
    /// does, since with `sudo` shimmed it would be written as whoever runs the test.
    fn run_as_root(script: &str, root: &std::path::Path) -> i32 {
        assert!(
            !script.contains("/sys/fs/cgroup"),
            "the script names the machine's cgroup tree rather than the pinned root under {}:\n{script}",
            root.display()
        );
        let harness = format!("sudo() {{ \"$@\"; }}\n{script}\n");
        std::process::Command::new("bash")
            .arg("-c")
            .arg(&harness)
            .status()
            .expect("run the stop script")
            .code()
            .unwrap_or(-1)
    }

    /// **A destroyed box's record goes to its own repo's directory, nothing of it is left behind or
    /// put in the repo's store, and a record that cannot be kept does not stop the cleanup**
    /// (SKEIN-1083).
    ///
    /// Made to fail by: the filing left out of `file_last_run` (no journal, no counts, no line); the
    /// filing after `fleet::forget_departed_box` (the same, since the reports are gone); the repo found any
    /// way but `repo_for_box`; the row of the reports dropped from `state::belongs`; the cleanup put behind the
    /// filing's error (the second box's files stay); a line appended to the store's `history.jsonl`.
    #[test]
    fn a_destroyed_boxs_record_is_kept_in_its_repo_and_its_files_go() {
        use crate::reports::*;
        use crate::state::runs;
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home);
        pins.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let store = crate::state::home::repo_store(&home, "demo").join("data");
        fs::create_dir_all(&store).unwrap();
        register_store(&store, &["demo"]);
        fs::create_dir_all(
            crate::state::home::launch_spec(&home, "x")
                .parent()
                .unwrap(),
        )
        .unwrap();
        let files = |name: &str| {
            fs::create_dir_all(box_reports_dir(name)).unwrap();
            [
                HOOK_LOG,
                DIFF,
                JOURNAL,
                JOURNAL_WHOLE,
                REGISTRY,
                BOOT,
                // SKEIN-1856: a later box of the same name reads it as its own last words.
                SESSION,
                // SKEIN-1862: a later box of the same name reads it as what it is doing now.
                TASK,
                TURN,
                ENGINE,
                LAUNCH,
                SUBAGENTS,
            ]
            .map(|file| report(name, file))
            .into_iter()
            .chain([crate::repos::launch_spec_path(name)])
            .collect::<Vec<_>>()
        };
        let plant = |name: &str| {
            for f in files(name) {
                fs::write(&f, "{}").unwrap();
            }
            fs::write(
                report(name, TASK),
                format!(r#"{{"task":"wiring the reducer","box":"{name}"}}"#),
            )
            .unwrap();
            fs::write(report(name, JOURNAL_WHOLE), "did x\n").unwrap();
            fs::write(report(name, REGISTRY), r#"{"branch":"topic"}"#).unwrap();
        };
        let named = |n: &str| crate::util::Name::new(n).unwrap();
        plant("demo-task");
        assert_eq!(
            crate::signals::Reports::read("demo-task").doing.as_deref(),
            Some("wiring the reducer"),
            "the planted task is not read as the box's task, so its absence below would prove nothing"
        );

        placed("web-other");
        file_last_run(&named("demo-task")).expect("the record is kept");
        crate::fleet::forget_departed_box(&named("demo-task")).expect("it is gone");
        for f in files("demo-task") {
            assert!(!f.exists(), "a destroyed box left {} behind", f.display());
        }
        assert_eq!(
            crate::signals::Reports::read("demo-task").doing,
            None,
            "a later box named demo-task would show the destroyed box's last task as its own"
        );
        let kept = |p: PathBuf| fs::read_to_string(p).unwrap_or_default();
        assert_eq!(kept(runs::journal(&home, "demo", "demo-task")), "did x\n");
        let line: serde_json::Value =
            serde_json::from_str(kept(runs::destroyed(&home, "demo")).trim()).unwrap();
        assert_eq!(line["name"], "demo-task");
        assert_eq!(line["branch"], "topic");
        assert!(line["archivedAt"].is_string(), "{line}");
        assert_eq!(
            fs::read_dir(&store).unwrap().count(),
            0,
            "a destroy wrote into the repo's store"
        );

        // A journal that is a link to somewhere else is refused, and that is said; the box's files
        // go all the same, and what it points at is neither copied nor touched.
        plant("demo-link");
        let elsewhere = home.join("elsewhere");
        fs::write(&elsewhere, "not a journal").unwrap();
        fs::remove_file(report("demo-link", JOURNAL_WHOLE)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, report("demo-link", JOURNAL_WHOLE)).unwrap();
        let why = file_last_run(&named("demo-link")).expect_err("a linked journal was filed");
        crate::fleet::forget_departed_box(&named("demo-link")).expect("it is gone");
        assert!(why.contains("its journal"), "{why}");
        assert!(!runs::journal(&home, "demo", "demo-link").exists());
        assert_eq!(kept(elsewhere), "not a journal");
        for f in files("demo-link") {
            assert!(
                fs::symlink_metadata(&f).is_err(),
                "a record that could not be kept skipped the cleanup: {}",
                f.display()
            );
        }
    }

    /// The crossing a placed box's stop or destroy runs through, stood in for: `answer` runs in its
    /// place, and every argv that reached it is kept for the test to read. How these tests stop and
    /// destroy a box since `$SKEIN_STOP_CMD` and `$SKEIN_DESTROY_CMD` went (SKEIN-1200): through the
    /// path a person's button takes, with only the last hop replaced.
    ///
    /// `acts` are the commands it answers for ([`crate::place::seam::expecting`]).
    fn crossing_answering(
        acts: &'static [&'static [&'static str]],
        answer: &str,
    ) -> (
        crate::place::seam::Installed,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = seen.clone();
        let answer = answer.to_string();
        let guard = crate::place::seam::install(Box::new(move |argv: &[String]| {
            kept.lock().unwrap().push(argv.join(" "));
            crate::place::seam::asks(argv, acts)
                .then(|| vec!["sh".into(), "-c".into(), answer.clone()])
        }));
        (guard, seen)
    }

    /// **A box of an archived repo is not restarted, and is refused before it is stopped**
    /// (SKEIN-1657). What would make this fail: `start_target` not asking
    /// `repos::refuse_if_archived` (the restart goes on to the stop, which is the argv `seen` holds,
    /// and then to a start the archive forbids).
    #[test]
    fn restarting_a_box_of_an_archived_repo_is_refused_before_anything_is_stopped() {
        let _g = env_lock();
        let dir = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir).set("SKEIN_FLEET_ROOT", &fleet);
        save_repos(&[Repo {
            id: "thing".into(),
            source: "https://example.com/thing.git".into(),
            store: dir.join("store").to_string_lossy().into(),
            archived: true,
            ..Default::default()
        }])
        .unwrap();
        placed("thing-x");
        let (_crossing, seen) = crossing_answering(&[], ":");
        let why = restart_box(
            &crate::util::Name::new("thing-x").unwrap(),
            None,
            crate::reports::StopReason::Restart,
        )
        .expect_err("an archived repo's box was restarted");
        assert!(why.contains("thing, which is archived"), "{why}");
        assert_eq!(
            seen.lock().unwrap().clone(),
            Vec::<String>::new(),
            "the restart crossed into the sandbox before refusing"
        );
    }

    /// **`skein start` of a box not yet on disk is refused on a machine set to hold no repos, and
    /// a box already there is not refused for it** (SKEIN-1739). What would make it fail:
    /// `start_target` not asking `config::holds_refusal` (the new box is given its repo), or
    /// asking it for every box (the one on disk is refused with the switch's sentence).
    #[test]
    fn starting_a_new_box_is_refused_while_holds_is_off_and_an_existing_one_is_not() {
        let _g = env_lock();
        let dir = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir).set("SKEIN_FLEET_ROOT", &fleet);
        save_repos(&[Repo {
            id: "thing".into(),
            source: "https://github.com/o/thing.git".into(),
            store: dir.join("store/.claude").to_string_lossy().into(),
            ..Default::default()
        }])
        .unwrap();
        std::fs::write(crate::state::home::config(&dir), r#"{"holds_repos":false}"#).unwrap();
        let said = crate::config::holds_refusal().expect("the switch is off");
        assert_eq!(start_target("thing-new", None).err(), Some(said.clone()));
        std::fs::create_dir_all(fleet.join("thing-old/tree")).unwrap();
        assert!(
            crate::fleet::name_taken("thing-old").unwrap(),
            "the fixture box is not on disk"
        );
        assert_ne!(start_target("thing-old", None).err(), Some(said));
    }

    /// **`fleet::start_box` itself refuses a box of an archived repo before it crosses into the
    /// sandbox** (SKEIN-1657), for a caller that did not come through `start_target`. What would
    /// make this fail: a start not asking `repos::refuse_if_archived` (the start goes on
    /// to the fleet step, whose commands are what `seen` holds).
    #[test]
    fn starting_a_box_of_an_archived_repo_is_refused_before_the_fleet_is_touched() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let dir = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir).set("SKEIN_FLEET_ROOT", &fleet);
        let repo = Repo {
            id: "thing".into(),
            source: dir.join("no-such-remote").to_string_lossy().into(),
            store: dir.join("store/.claude").to_string_lossy().into(),
            archived: true,
            ..Default::default()
        };
        save_repos(std::slice::from_ref(&repo)).unwrap();
        let (_crossing, seen) = crossing_answering(&[], "cat >/dev/null; echo ok");
        let why = crate::fleet::start_box(
            &crate::util::Name::new("thing-x").unwrap(),
            &repo,
            "",
            "exec bash -l",
            crate::place::Purpose::Manual,
        )
        .expect_err("an archived repo's box was started");
        assert!(why.contains("thing, which is archived"), "{why}");
        assert_eq!(
            seen.lock().unwrap().clone(),
            Vec::<String>::new(),
            "the start crossed into the sandbox before refusing"
        );
    }

    /// **A whole-box restart that cannot start the box again does not stop it** (SKEIN-1326).
    ///
    /// A placed box whose name no registered repository claims: there is nothing to start it from,
    /// so the restart is refused in `start_target`'s words, and nothing crossed into the sandbox —
    /// the stop script included. What would make this fail: `restart_box` stopping first and
    /// asking for the repository afterwards, the order `skein restart` had before it (the stop
    /// script is then the argv `seen` holds, and the person is left with a stopped box).
    #[test]
    fn a_restart_that_could_not_start_the_box_again_does_not_stop_it() {
        let _g = env_lock();
        let dir = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir).set("SKEIN_FLEET_ROOT", &fleet);
        placed("thing-x");
        let (_crossing, seen) = crossing_answering(&[crate::testutil::crossings::STOP], ":");
        let why = restart_box(
            &crate::util::Name::new("thing-x").unwrap(),
            None,
            crate::reports::StopReason::Restart,
        )
        .expect_err("no repository, so no restart");
        assert!(
            why.starts_with("no registered repo for box thing-x"),
            "the refusal is not the one every start gives: {why}"
        );
        assert_eq!(
            seen.lock().unwrap().clone(),
            Vec::<String>::new(),
            "the restart crossed into the sandbox before finding it could not start the box again"
        );
    }

    /// **A restart whose start failed says the box was stopped** (SKEIN-1326), because that is
    /// what the person who pressed Restart now has — the reason alone reads as though nothing
    /// happened. The crossing answers each command and does nothing, so the stop "succeeds" and
    /// the start fails at the first thing it needed the launcher to say.
    ///
    /// What would make this fail: returning `start_box`'s error bare.
    #[test]
    fn a_restart_whose_start_failed_says_the_box_was_stopped() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let dir = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir).set("SKEIN_FLEET_ROOT", &fleet);
        // Docker is not what this asserts, and the stop/destroy script names it (SKEIN-1408).
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        crate::config::save_config(&crate::config::Config {
            fleet_sandbox: "skein-fleet".into(),
            ..Default::default()
        })
        .unwrap();
        save_repos(&[Repo {
            id: "thing".into(),
            source: "git@github.com:o/thing.git".into(),
            store: dir.join("store/.claude").to_string_lossy().into(),
            ..Default::default()
        }])
        .unwrap();
        // Past the fleet step, which is before the stop.
        crate::testutil::plant_claude_rollout();
        placed("thing-x");
        let (_crossing, seen) = crossing_answering(
            &[
                crate::testutil::crossings::STOP,
                crate::testutil::crossings::FLEET,
                crate::testutil::crossings::INSTALL,
                crate::testutil::crossings::START,
            ],
            "cat >/dev/null; echo ok",
        );
        let why = restart_box(
            &crate::util::Name::new("thing-x").unwrap(),
            Some("feat/x"),
            crate::reports::StopReason::Restart,
        )
        .expect_err("the launcher said nothing");
        assert!(
            why.starts_with("thing-x was stopped, and starting it again failed: "),
            "a failed start after a stop does not say the box is now stopped: {why}"
        );
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|argv| argv.contains("/boxes/thing-x/session.sock")),
            "the restart never stopped the box, so this is not the case it claims: {:?}",
            seen.lock().unwrap()
        );
    }

    /// A fleet of one covered box, `thing-x`, whose crossings are stood in for: a stop ends its
    /// session, a launch starts one and reports its anchor, and a launch over a session is refused
    /// as the launcher refuses it. `stopped` is run at each stop, once it has ended the session if
    /// it does, inside the stand-in, which answers one crossing at a time: it must not wait for
    /// another's.
    struct OneBox {
        name: crate::util::Name,
        repo: Repo,
        /// Which thread each launch that started the box ran on.
        launched_by: std::sync::Arc<std::sync::Mutex<Vec<std::thread::ThreadId>>>,
        /// While set, a start looking for the box's session is told there is none: it looked before
        /// another start brought the box up.
        unseen: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// While set, a stop fails and ends nothing.
        unstoppable: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// While set, no agent session can be made.
        agentless: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// While set, the fleet cannot see the repo's store.
        storeless: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// While set, the repo is archived as the box comes up.
        archives: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// While set, a launch cannot give the box the GitHub broker, and routes it direct.
        routeless: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// The command that holds these words runs this instead, once.
        instead: std::sync::Arc<std::sync::Mutex<Vec<(&'static str, String)>>>,
        _crossing: crate::place::seam::Installed,
        _env: crate::testutil::EnvPins,
        _home: TempDir,
        _fleet: TempDir,
    }

    fn one_box(up: bool, stopped: impl Fn() + Send + Sync + 'static) -> OneBox {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        let home = tempdir();
        let fleet = tempdir();
        let mut env = crate::testutil::no_warden();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", &fleet)
            .set("SKEIN_TEST_DOCKER", "/dev/null/docker")
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        save_config(&Config {
            fleet_sandbox: "skein-fleet".into(),
            ..Default::default()
        })
        .unwrap();
        let repo = Repo {
            id: "thing".into(),
            source: home.join("no-such-remote").to_string_lossy().into(),
            store: home.join("store/.claude").to_string_lossy().into(),
            ..Default::default()
        };
        save_repos(std::slice::from_ref(&repo)).unwrap();
        crate::testutil::plant_claude_rollout();
        fs::create_dir_all(fleet.join("thing-x/tree")).unwrap();
        placed("thing-x");
        // What the liveness sweep asks of a box stamped in another boot: whether its socket answers.
        let sock = fleet.join("thing-x/session.sock");
        let listen = move || {
            let _ = fs::remove_file(&sock);
            std::os::unix::net::UnixListener::bind(&sock).expect("a listener")
        };
        let session = Arc::new(Mutex::new(up.then(&listen)));
        let launched_by = Arc::new(Mutex::new(Vec::new()));
        let unseen = Arc::new(AtomicBool::new(false));
        let unstoppable = Arc::new(AtomicBool::new(false));
        let (by, blind) = (launched_by.clone(), unseen.clone());
        let stuck = unstoppable.clone();
        let agentless = Arc::new(AtomicBool::new(false));
        let no_agent = agentless.clone();
        let storeless = Arc::new(AtomicBool::new(false));
        let no_store = storeless.clone();
        let routeless = Arc::new(AtomicBool::new(false));
        let no_route = routeless.clone();
        let archives = Arc::new(AtomicBool::new(false));
        let archive = archives.clone();
        let at = home.to_path_buf();
        let instead = Arc::new(Mutex::new(Vec::<(&'static str, String)>::new()));
        let once = instead.clone();
        let crossing = crate::place::seam::install(Box::new(move |argv: &[String]| {
            let all = argv.join(" ");
            let mut once = once.lock().unwrap();
            if let Some(at) = once.iter().position(|(words, _)| all.contains(words)) {
                return Some(vec!["sh".into(), "-c".into(), once.remove(at).1]);
            }
            // First, since a crossing into the box also names its anchor's `/proc/<pid>/stat`.
            let answer = if all.contains("new-session -d -s skein-agent")
                && no_agent.load(Ordering::SeqCst)
            {
                "echo 'no agent here' >&2; exit 1".into()
            } else if all.contains("tree=0; sess=0") {
                let seen = session.lock().unwrap().is_some() && !blind.load(Ordering::SeqCst);
                let tree = Path::new(&crate::util::fleet_root()).join("thing-x/tree");
                format!("echo {}{}", u8::from(tree.exists()), u8::from(seen))
            } else if all.contains("SKEIN_LOGIN_ROOT=") {
                "true".into()
            } else if all.contains("cgroup.kill") {
                let stuck = stuck.load(Ordering::SeqCst);
                if !stuck {
                    *session.lock().unwrap() = None;
                }
                stopped();
                match stuck {
                    true => "echo 'the sandbox is busy' >&2; exit 1".into(),
                    false => "echo ok".into(),
                }
            } else if all.contains(" --launch ") {
                let mut session = session.lock().unwrap();
                match session.is_some() {
                    true => "echo 'skein: box thing-x is already running; open it with: skein \
                             attach thing-x' >&2; exit 4"
                        .into(),
                    false => {
                        // As a launch leaves it: by what it is told, whatever was expected of it.
                        let name = crate::util::Name::new("thing-x").unwrap();
                        let direct = crate::fleet::gh_broker(&name).is_empty()
                            || no_route.load(Ordering::SeqCst);
                        let route = crate::state::boxes::gh_broker_route(&at, "thing-x");
                        fs::create_dir_all(route.parent().unwrap()).unwrap();
                        fs::write(route, if direct { "direct\n" } else { "broker\n" }).unwrap();
                        *session = Some(listen());
                        if archive.load(Ordering::SeqCst) {
                            crate::repos::archive_repo("thing", &[], &[], |_| Ok(())).unwrap();
                        }
                        by.lock().unwrap().push(std::thread::current().id());
                        format!(
                            "echo 'SKEIN_LAUNCHER {}'; echo 'SKEIN_ANCHOR 5001'",
                            crate::fleet::launcher_revision()
                        )
                    }
                }
            } else if all.contains("/proc/5001/stat") {
                // Gone once the box's record names another session's anchor.
                match shared_record("thing-x").is_some_and(|r| r.ns_pid == 5002) {
                    true => String::new(),
                    false => "echo 'SKEIN_BELONGS own 901'; echo 'boot-b 901'".into(),
                }
            } else if all.contains("/proc/5002/stat") {
                "echo 'boot-b 902'".into()
            } else if all.contains("printf %s \"$HOME\"") {
                "printf %s /home/agent".into()
            } else if all.contains("test -d ") {
                match no_store.load(Ordering::SeqCst) {
                    true => "echo no".into(),
                    false => "echo ok".into(),
                }
            } else {
                return crate::place::seam::nothing(
                    argv,
                    &[
                        crate::testutil::crossings::FLEET,
                        crate::testutil::crossings::INSTALL,
                        crate::testutil::crossings::START,
                        crate::testutil::crossings::REOPEN,
                    ],
                );
            };
            Some(vec![
                "sh".into(),
                "-c".into(),
                format!("cat >/dev/null; {answer}"),
            ])
        }));
        OneBox {
            name: crate::util::Name::new("thing-x").unwrap(),
            repo,
            launched_by,
            unseen,
            unstoppable,
            agentless,
            storeless,
            archives,
            routeless,
            instead,
            _crossing: crossing,
            _env: env,
            _home: home,
            _fleet: fleet,
        }
    }

    impl OneBox {
        fn start(&self) -> Result<Vec<String>, String> {
            crate::fleet::start_box(
                &self.name,
                &self.repo,
                "",
                "exec bash -l",
                crate::place::Purpose::Manual,
            )
        }
    }

    /// **A terminal opened while its box is being restarted waits for the restart, and the box is
    /// started once** (SKEIN-2059). The terminal is what the server's terminal route and `skein
    /// attach` run, `ensure_box_session_telling`, opened the moment the restart's stop has ended
    /// the session, which is when it read the box as one to start.
    ///
    /// What would make it fail: `restart_box_and_reopen` not taking `fleet::hold_start` (the
    /// terminal is never told to wait, and its start and the restart's both go to the launcher),
    /// or `ensure_box_session_telling` not taking it.
    #[test]
    fn a_terminal_opened_during_a_restart_waits_for_it_and_the_box_starts_once() {
        let _g = env_lock();
        let (stopped, on_stop) = std::sync::mpsc::channel::<()>();
        let stopped = std::sync::Mutex::new(stopped);
        let fleet = one_box(true, move || {
            let _ = stopped.lock().unwrap().send(());
        });
        let name = fleet.name.clone();
        let terminal = std::thread::spawn(move || {
            on_stop
                .recv_timeout(std::time::Duration::from_secs(60))
                .expect("the restart never stopped the box");
            let mut told = Vec::new();
            let opened = crate::fleet::ensure_box_session_telling(&name, &mut |said| {
                told.push(said.to_string())
            });
            (opened, told)
        });
        let restarted = restart_box_and_reopen(&fleet.name, crate::reports::StopReason::Restart);
        let (opened, told) = terminal.join().unwrap();
        assert_eq!(
            fleet.launched_by.lock().unwrap().clone(),
            vec![std::thread::current().id()],
            "the box was not started once, by its restart; the terminal was told {told:?}"
        );
        assert_eq!(restarted, Ok(None));
        opened.expect("the terminal");
        assert_eq!(
            crate::fleet::last_start_failure("thing-x"),
            None,
            "a restart that worked left a failed start on the board"
        );
    }

    /// **What a terminal is told of the relaunch it made**: that the box was restarted, and what
    /// provisioning it installs, which is the kit and hooks (the approved packages are the fleet's,
    /// installed before any box launches), and that the box has no memory ceiling when the launcher
    /// gave it none, as the person who starts or restarts a box is told.
    ///
    /// What would make it fail: any of the three not handed to the terminal, or the provisioning said
    /// to install packages.
    #[test]
    fn a_terminal_is_told_what_its_relaunch_did() {
        let _g = env_lock();
        let fleet = one_box(false, || {});
        let left = crate::state::boxes::limits_state(&fleet._home, "thing-x");
        fs::create_dir_all(left.parent().unwrap()).unwrap();
        fs::write(&left, "uncapped no-limit-computed\n").unwrap();
        let mut told = Vec::new();
        crate::fleet::ensure_box_session_telling(&fleet.name, &mut |said| {
            told.push(said.to_string())
        })
        .expect("the relaunch");
        let uncapped = told.pop().expect("nothing was told");
        assert!(
            uncapped.starts_with("thing-x is running WITHOUT a memory ceiling (no-limit-computed)"),
            "{uncapped}"
        );
        for line in [
            "thing-x had no live session, so it was restarted (its work is untouched)",
            "provisioning thing-x (kit and hooks) — up to 15 minutes",
        ] {
            assert!(
                told.iter().any(|t| t == line),
                "not told {line:?}: {told:?}"
            );
        }
    }

    /// **A restart whose agent did not reopen is a restart, and says so** (SKEIN-2082): its callers
    /// tell a restarted box what the restart ended, and tell one that was not restarted nothing.
    ///
    /// What would make it fail: `restart_box_and_reopen` answering `Err` for a box that is up, or
    /// dropping why its agent is not.
    #[test]
    fn a_restart_whose_agent_did_not_reopen_is_still_a_restart() {
        let _g = env_lock();
        let fleet = one_box(true, || {});
        fleet
            .agentless
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let why = restart_box_and_reopen(&fleet.name, crate::reports::StopReason::Restart)
            .expect("the box was restarted")
            .expect("its agent was not reopened");
        assert_eq!(fleet.launched_by.lock().unwrap().len(), 1);
        assert!(
            why.contains("the box is up") && why.contains("no agent here"),
            "{why}"
        );
    }

    /// **A box whose repo is archived while it starts does not come up** (SKEIN-2164), nor one whose
    /// repo began to move, which archives it: not launched when the archive came before that, and
    /// ended when it came as the box did. The archive itself passed over it, as a box not running.
    ///
    /// What would make it fail: the flag not asked again before the launch, or not once the box is up.
    #[test]
    fn a_box_whose_repo_is_archived_while_it_starts_does_not_come_up() {
        use crate::fleet::steps::in_place::with_one_first;
        let _g = env_lock();
        let archived = |why: String| assert!(why.contains("thing, which is archived"), "{why}");

        let fleet = one_box(false, || {});
        let first = crate::fleet::StartStep {
            key: "made-up",
            doing: "Doing what a test made up",
            what_to_do: "Nothing.",
            up: false,
            before_stop: true,
            not_for: &[],
            run: |_| crate::repos::archive_repo("thing", &[], &[], |_| Ok(())).map(drop),
        };
        archived(with_one_first(first, || fleet.start()).expect_err("archived before the launch"));
        assert!(fleet.launched_by.lock().unwrap().is_empty());
        drop(fleet);

        let fleet = one_box(false, || {});
        fleet
            .archives
            .store(true, std::sync::atomic::Ordering::SeqCst);
        archived(fleet.start().expect_err("archived as it came up"));
        assert_eq!(fleet.launched_by.lock().unwrap().len(), 1);
        assert_eq!(crate::fleet::is_up("thing-x"), Some(false), "it runs on");
    }

    impl OneBox {
        /// The box as it is before its first start.
        fn not_made_yet(&self) {
            crate::place::forget_place("thing-x");
            fs::remove_dir_all(self._fleet.join("thing-x")).unwrap();
        }

        /// Start the box in a thread, as `skein start` does, and wait until the command that holds
        /// `words` runs `then` in its place. Answers the start, and the pid of that command.
        fn starting_at(&self, words: &'static str, then: &str) -> (Starting, u32) {
            let at = self._home.join("reached");
            let _ = fs::remove_file(&at);
            let reached = crate::util::sh_quote(at.to_str().unwrap());
            self.instead.lock().unwrap().push((
                words,
                format!("echo $$ > {reached}.new; mv {reached}.new {reached}; {then}"),
            ));
            let name = self.name.clone();
            let start = std::thread::spawn(move || bring_box_up(&name, None));
            let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !at.exists() {
                assert!(
                    !start.is_finished() && std::time::Instant::now() < until,
                    "the start never got to {words:?}"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let pid = fs::read_to_string(&at).unwrap().trim().parse().unwrap();
            (start, pid)
        }

        /// The board's row of the box: its state, whether it failed, and whether it was never made.
        fn row(&self) -> (String, Option<String>, bool) {
            let row = crate::board::load_views()
                .into_iter()
                .find(|v| v.name == "thing-x")
                .expect("a row");
            (row.state, row.failure, row.unmade)
        }
    }

    type Starting = std::thread::JoinHandle<Result<(String, Vec<String>), String>>;

    const BY: crate::reports::StopReason = crate::reports::StopReason::Cockpit;
    /// Far less than the commands below would take, and room for a slow machine.
    const SOON: std::time::Duration = std::time::Duration::from_secs(30);

    /// **A stop ends a start in the middle of its clone, its launch or its provisioning, and the box
    /// is a stopped one, not a failed one** (SKEIN-2066). The command that ran is ended with it, and
    /// the box can be started again.
    ///
    /// What would make it fail: the stop waiting for the command to end, which is five minutes here;
    /// the start kept as a failed one; or a box that was never placed having no row, or one that
    /// nothing can start.
    #[test]
    fn a_stop_ends_a_start_at_any_step_and_leaves_a_stopped_box() {
        let _g = env_lock();
        for (step, words, made) in [
            ("the clone", "remote.origin.fetch", false),
            ("the launch", " --launch ", false),
            ("the provisioning", "SKEIN_PROVISION=1", true),
        ] {
            let fleet = one_box(false, || {});
            fleet.not_made_yet();
            let (start, pid) = fleet.starting_at(words, "exec sleep 300");
            assert_eq!(fleet.row(), ("starting".into(), None, false), "{step}");
            let asked = std::time::Instant::now();
            stop_box_or_its_start(&fleet.name, BY).expect(step);
            let why = start.join().unwrap().expect_err(step);
            assert!(asked.elapsed() < SOON, "{step}: {:?}", asked.elapsed());
            assert_eq!(why, crate::fleet::stopped_meanwhile("thing-x"), "{step}");
            assert!(
                !Path::new(&format!("/proc/{pid}")).exists(),
                "{step}: its command runs on"
            );
            assert_eq!(fleet.row(), ("stale".into(), None, !made), "{step}");
            assert_eq!(crate::fleet::start_failure_now("thing-x"), None, "{step}");
            assert_eq!(shared_record("thing-x").is_some(), made, "{step}");
            if !made {
                crate::fleet::admit_again("thing-x").map(drop).expect(step);
            }

            bring_box_up(&fleet.name, None).expect(step);
            let (state, failure, unmade) = fleet.row();
            assert!(
                state != "stale" && failure.is_none() && !unmade,
                "{step}: {state}"
            );
        }
    }

    /// **What a start shares with other boxes' starts is not ended with it** (SKEIN-2066): the stop
    /// is answered while bringing the fleet into line goes on, and that gets to its end.
    ///
    /// What would make it fail: ending every command of the start, or the stop waiting for this one.
    #[test]
    fn a_stop_leaves_what_the_start_shares_with_others_to_finish() {
        let _g = env_lock();
        let fleet = one_box(false, || {});
        fleet.not_made_yet();
        let go = fleet._home.join("go");
        let done = fleet._home.join("done");
        let script = format!(
            "while [ ! -e {} ]; do sleep 0.05; done; echo ok > {}",
            crate::util::sh_quote(go.to_str().unwrap()),
            crate::util::sh_quote(done.to_str().unwrap()),
        );
        let (start, _) = fleet.starting_at("SKEIN_APPROVED_APT=", &script);
        let stopped = stop_box_or_its_start(&fleet.name, BY);
        let why = start.join().unwrap().expect_err("stopped");
        let early = done.exists();
        fs::write(&go, "").unwrap();
        crate::fleet::finish_shared_steps();
        stopped.expect("the stop");
        assert_eq!(why, crate::fleet::stopped_meanwhile("thing-x"));
        assert!(!early, "the stop waited for the shared step");
        assert!(done.exists(), "the shared step was ended with the start");
        assert_eq!(fleet.row(), ("stale".into(), None, true));
    }

    /// **A stop asked for as a start does its last step ends in a stopped box** (SKEIN-2066): the
    /// start is not cut short, and what it brought up is then stopped.
    ///
    /// What would make it fail: the stop not looking again once the start has let the box go.
    #[test]
    fn a_stop_that_comes_as_the_start_ends_stops_the_box_it_brought_up() {
        use crate::fleet::steps::in_place::with_one_more;
        static STOP: std::sync::Mutex<Option<std::thread::JoinHandle<Result<(), String>>>> =
            std::sync::Mutex::new(None);
        let _g = env_lock();
        let fleet = one_box(false, || {});
        let last = crate::fleet::StartStep {
            key: "made-up",
            doing: "Doing what a test made up",
            what_to_do: "Nothing.",
            up: true,
            before_stop: false,
            not_for: &[],
            run: |_| {
                let name = crate::util::Name::new("thing-x").unwrap();
                let asked = crate::state::starts::stop_asked(&crate::config::skein_home(), &name);
                *STOP.lock().unwrap() =
                    Some(std::thread::spawn(move || stop_box_or_its_start(&name, BY)));
                let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
                while !asked.exists() && std::time::Instant::now() < until {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Ok(())
            },
        };
        with_one_more(last, || fleet.start()).expect("the start had done all it does");
        let stop = STOP.lock().unwrap().take().unwrap();
        stop.join().unwrap().expect("the stop");
        assert_eq!(crate::fleet::is_up("thing-x"), Some(false), "it runs on");
        assert_eq!(fleet.row(), ("stale".into(), None, false));
    }

    /// **Whoever waited for the box while it was being stopped does not start it** (SKEIN-2066): a
    /// terminal left open on it, `skein start`, and a restart.
    ///
    /// What would make it fail: a start that waited not asking whether the box was stopped meanwhile.
    #[test]
    fn a_start_that_waited_behind_a_stop_does_not_start_the_box() {
        type Start = fn(&crate::util::Name) -> Result<(), String>;
        let starts: [(&str, Start); 3] = [
            ("a terminal", |name| {
                crate::fleet::ensure_box_session_telling(name, &mut |_| {}).map(drop)
            }),
            ("skein start", |name| bring_box_up(name, None).map(drop)),
            ("a restart", |name| restart_box(name, None, BY).map(drop)),
        ];
        let _g = env_lock();
        for (case, asked) in starts {
            let (stopping, on_stop) = std::sync::mpsc::channel::<()>();
            let stopping = std::sync::Mutex::new(stopping);
            let fleet = one_box(true, move || {
                let _ = stopping.lock().unwrap().send(());
                // Long enough for the start to be waiting for the box.
                std::thread::sleep(std::time::Duration::from_secs(1));
            });
            let name = fleet.name.clone();
            let second = std::thread::spawn(move || {
                on_stop.recv_timeout(SOON).expect("the stop never came");
                asked(&name)
            });
            stop_box_or_its_start(&fleet.name, BY).expect(case);
            let why = second.join().unwrap().expect_err(case);
            assert_eq!(why, crate::fleet::stopped_meanwhile("thing-x"), "{case}");
            assert!(fleet.launched_by.lock().unwrap().is_empty(), "{case}");
            assert_eq!(fleet.row(), ("stale".into(), None, false), "{case}");
        }
    }

    /// **A create that did not finish is deleted with everything it left, and a box of the name can be
    /// made again** (SKEIN-2180), whatever it left: nothing, an empty folder, a clone cut off, a whole
    /// checkout, or the leavings of a start the person stopped.
    ///
    /// What would make it fail: the folder left, which holds the name; the start's records, what was
    /// chosen for the box or which folder was made left for the next box of the name; or the work in
    /// the checkout or the folder not said before the delete.
    #[test]
    fn a_create_that_did_not_finish_is_deleted_whole_and_its_name_made_again() {
        const CLONE: &str = "remote.origin.fetch";
        let _g = env_lock();
        for left in ["nothing", "empty", "cut off", "checkout", "stopped"] {
            let fleet = one_box(false, || {});
            fleet.not_made_yet();
            let root = fleet._fleet.join("thing-x");
            let in_root = |path: &str| crate::util::sh_quote(root.join(path).to_str().unwrap());
            let instead = |words, run: String| fleet.instead.lock().unwrap().push((words, run));
            let chosen = crate::state::declared::of_box(&fleet._home, "thing-x").join("privileged");
            fs::create_dir_all(chosen.parent().unwrap()).unwrap();
            fs::write(&chosen, "0").unwrap();
            match left {
                "nothing" => instead("test -d ", "echo no".into()),
                "empty" => instead(CLONE, "exit 1".into()),
                "cut off" => instead(
                    CLONE,
                    format!("mkdir -p {}; exit 1", in_root("tree.new/.git")),
                ),
                _ => {
                    instead(CLONE, format!("mkdir -p {}", in_root("tree/.git")));
                    if left == "checkout" {
                        instead(" --launch ", "echo 'no namespace' >&2; exit 1".into());
                    }
                }
            }
            if left == "stopped" {
                let (start, _) = fleet.starting_at(" --launch ", "exec sleep 300");
                let why = destroy_box(&fleet.name).expect_err("it is being made");
                assert!(why.contains("Stop it, or wait for it to finish"), "{why}");
                assert!(
                    root.join("tree").exists(),
                    "a refused delete took its files"
                );
                stop_box_or_its_start(&fleet.name, BY).expect("the stop");
                start.join().unwrap().expect_err("stopped");
            } else {
                bring_box_up(&fleet.name, None).expect_err(left);
            }
            assert!(shared_record("thing-x").is_none(), "{left}: it was placed");
            assert_eq!(root.exists(), left != "nothing", "{left}");

            let folder = (root.exists()).then(|| root.to_string_lossy().into_owned());
            assert_eq!(left_folder(&fleet.name), folder, "{left}");
            let has_checkout = root.join("tree").exists();
            if has_checkout {
                instead("GIT_CONFIG_NOSYSTEM", "printf '2\\n1\\n0\\n'".into());
            }
            let (commits, changes, from) = match has_checkout {
                true => (2, 1, LossFrom::Checkout),
                false => (0, 0, LossFrom::Nothing),
            };
            assert_eq!(
                destroy_loss(&fleet.name),
                Loss::Known {
                    unpushed: crate::diff::Unpushed {
                        commits,
                        changes,
                        stashes: 0
                    },
                    from
                },
                "{left}"
            );

            if folder.is_some() {
                // One that could not be removed keeps the box, to delete again.
                instead(
                    "SKEIN_LEFT",
                    "echo 'SKEIN_LEFT rm: cannot remove it'".into(),
                );
                destroy_box(&fleet.name).expect_err("its folder is still there");
                assert_eq!(left_folder(&fleet.name), folder, "{left}");
                fleet.row();
                instead("SKEIN_LEFT", format!("rm -rf {}", in_root("")));
            }
            assert_eq!(destroy_box(&fleet.name), Ok(None), "{left}");
            assert!(!root.exists(), "{left}: its folder is still there");
            assert!(
                crate::fleet::boxes_with_start_records().is_empty(),
                "{left}"
            );
            assert!(
                !chosen.exists(),
                "{left}: what was chosen for it is still there"
            );
            let made = crate::state::boxes::folder(&fleet._home, "thing-x");
            assert!(!made.exists(), "{left}: the folder's record is still there");
            let why = destroy_box(&fleet.name).expect_err("it is gone");
            assert!(why.contains("box thing-x does not exist"), "{left}: {why}");

            crate::fleet::admit_new_box("thing-x", "thing")
                .map(drop)
                .unwrap_or_else(|why| panic!("{left}: the name is still taken: {why:?}"));
            bring_box_up(&fleet.name, None).expect(left);
        }
    }

    /// **A folder skein did not make for the box is not removed with it** (SKEIN-2180): one that was
    /// there before the create, and one put there since in place of skein's. The delete says where it
    /// is, and the page is told that it stays.
    ///
    /// What would make it fail: a delete taking whatever is under the box's name.
    #[test]
    fn a_folder_skein_did_not_make_is_left_by_a_delete() {
        let _g = env_lock();
        for case in ["there before", "put there since"] {
            let ended = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = ended.clone();
            let fleet = one_box(false, move || {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            });
            fleet.not_made_yet();
            let root = fleet._fleet.join("thing-x");
            let own = root.join("notes.txt");
            let put = || {
                fs::create_dir_all(&root).unwrap();
                fs::write(&own, "mine").unwrap();
            };
            if case == "there before" {
                put();
            }
            (fleet.instead.lock().unwrap()).push(("remote.origin.fetch", "exit 1".into()));
            bring_box_up(&fleet.name, None).expect_err(case);
            if case == "put there since" {
                // Beside the old one until it is there, so it is another folder for certain.
                let new = fleet._fleet.join("new");
                fs::create_dir(&new).unwrap();
                fs::remove_dir_all(&root).unwrap();
                fs::rename(&new, &root).unwrap();
                put();
            }
            assert!(
                matches!(
                    destroy_loss(&fleet.name),
                    Loss::Known {
                        from: LossFrom::Kept,
                        ..
                    }
                ),
                "{case}: {:?}",
                destroy_loss(&fleet.name)
            );
            assert_eq!(left_folder(&fleet.name).as_deref(), root.to_str(), "{case}");
            let said = destroy_box(&fleet.name).expect(case).expect("a warning");
            assert!(said.contains(root.to_str().unwrap()), "{case}: {said}");
            assert_eq!(fs::read_to_string(&own).unwrap(), "mine", "{case}");
            assert_eq!(ended.load(std::sync::atomic::Ordering::SeqCst), 0, "{case}");
            assert!(
                crate::fleet::boxes_with_start_records().is_empty(),
                "{case}"
            );
        }
    }

    /// A stop of a name that has no box says so, and leaves nothing under that name.
    #[test]
    fn a_stop_of_a_name_with_no_box_is_refused_and_keeps_nothing() {
        let _g = env_lock();
        let fleet = one_box(true, || {});
        let name = crate::util::Name::new("thing-never").unwrap();
        stop_box_or_its_start(&name, BY).expect_err("there is no such box");
        assert!(!crate::state::starts::stop_asked(&fleet._home, "thing-never").exists());
    }

    /// **A start asked for while its box is being restarted waits for the restart, and the box is
    /// started once** (SKEIN-2063), for both callers of [`bring_box_up`]: what `skein start` and
    /// the cockpit's create run, and a moved repo's boxes. The restart is on another branch, and
    /// the start that waited is on that one: it looked at the box after the restart, not before.
    ///
    /// What would make it fail: either caller starting its box without `fleet::hold_start` (its start
    /// is on record while the restart has the box), or `bring_box_up` reading the branch before it holds
    /// the box (it answers the base branch).
    #[test]
    fn a_start_asked_for_during_a_restart_waits_for_it_and_the_box_starts_once() {
        type Start = fn(&crate::util::Name) -> Result<Option<String>, String>;
        const BUNDLE: &str = "0123456789abcdef0123456789abcdef";
        let start: Start = |name| bring_box_up(name, None).map(|(branch, _)| Some(branch));
        let arrival: Start = |_| {
            let done = start_arrived_repo("thing", &crate::repos::arrived_code(BUNDLE))?;
            match done.warnings.is_empty() && done.started == ["thing-x"] {
                true => Ok(None),
                false => Err(format!("{:?} {:?}", done.started, done.warnings)),
            }
        };
        let _g = env_lock();
        for (case, asked) in [("skein start", start), ("a moved repo", arrival)] {
            let fleet = one_box(false, || {});
            if case == "a moved repo" {
                save_repos(&[Repo {
                    archived: true,
                    arrival: Some(crate::repos::Arrival {
                        bundle: BUNDLE.into(),
                        checked_at: String::new(),
                        start: vec!["thing-x".into()],
                    }),
                    ..fleet.repo.clone()
                }])
                .unwrap();
            }
            // The restart, from before its stop.
            let held = crate::fleet::hold_start(&fleet.name, &mut |_| {}).expect("the hold");
            let name = fleet.name.clone();
            let second = std::thread::spawn(move || asked(&name));
            // A start that does not wait is on record at once, and stays there for its steps.
            let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while std::time::Instant::now() < until {
                assert!(
                    !crate::fleet::start_in_progress("thing-x"),
                    "{case}: the box was being started while a restart had it"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(
                !crate::repos::load_repos().unwrap()[0].archived,
                "{case}: it never got to its box"
            );
            restart_box_held(
                &fleet.name,
                Some("feat/y"),
                crate::reports::StopReason::Restart,
            )
            .expect("the restart");
            drop(held);
            let on = second.join().unwrap().expect(case);
            assert_eq!(
                fleet.launched_by.lock().unwrap().clone(),
                vec![std::thread::current().id()],
                "{case}: the box was not started once, by its restart"
            );
            if let Some(on) = on {
                assert_eq!(on, "feat/y", "{case}: read before the restart");
            }
        }
    }

    /// **While a box whose last start failed is started again, its row says starting and nothing of
    /// that failure, and a start that fails too is on the row with its own reason** (SKEIN-2134), for
    /// each way a start begins: `skein start`, a terminal opened on the box, its Restart, and the
    /// restart that Restart all and an update make.
    ///
    /// A first step stands in for a start's work: it reads the row, and fails or goes on.
    ///
    /// What would make it fail: any of them running with no start record (the row says failed, and
    /// the old reason), or its failure not kept (the row goes back to the old reason).
    #[test]
    fn a_box_started_again_after_a_failed_start_never_shows_the_old_reason() {
        use crate::fleet::steps::in_place::with_one_first;
        type Way = fn(&crate::util::Name) -> Result<(), String>;
        type Row = (String, Option<String>);
        const WHY: crate::reports::StopReason = crate::reports::StopReason::Restart;
        static DURING: std::sync::Mutex<Vec<Row>> = std::sync::Mutex::new(Vec::new());
        fn row() -> Row {
            let rows = crate::board::load_views();
            let row = rows
                .into_iter()
                .find(|v| v.name == "thing-x")
                .expect("a row");
            (row.state, row.failure)
        }
        let ways: [(&str, Way); 4] = [
            ("skein start", |name| bring_box_up(name, None).map(drop)),
            ("a terminal", |name| {
                crate::fleet::ensure_box_session(name).map(drop)
            }),
            ("Restart", |name| restart_box(name, None, WHY).map(drop)),
            ("Restart all and an update", |name| {
                restart_box_and_reopen(name, WHY).map(drop)
            }),
        ];
        let first = |run| crate::fleet::StartStep {
            key: "made-up",
            doing: "Doing what a test made up",
            what_to_do: "Nothing.",
            up: false,
            before_stop: true,
            not_for: &[],
            run,
        };
        let _g = env_lock();
        let mut wrong = Vec::new();
        for (way, start) in ways {
            let fleet = one_box(false, || {});
            // Coarse file clocks: the failure is visibly later than the box's placement.
            std::thread::sleep(std::time::Duration::from_millis(30));
            crate::fleet::remember_start_failure("thing-x", "the old reason");
            assert_eq!(row(), ("failed".into(), Some("the old reason".into())));

            let refused = first(|_| {
                DURING.lock().unwrap().push(row());
                Err("the new reason".into())
            });
            with_one_first(refused, || start(&fleet.name)).expect_err(way);
            let starting: Row = ("starting".into(), None);
            let during = DURING.lock().unwrap().remove(0);
            if during != starting {
                wrong.push(format!("{way}, while it is started again: {during:?}"));
            }
            if row() != ("failed".into(), Some("the new reason".into())) {
                wrong.push(format!("{way}, once that has failed: {:?}", row()));
            }

            let goes_on = first(|_| {
                DURING.lock().unwrap().push(row());
                Ok(())
            });
            with_one_first(goes_on, || start(&fleet.name)).expect(way);
            let during = DURING.lock().unwrap().remove(0);
            if during != starting {
                wrong.push(format!(
                    "{way}, while it is started a third time: {during:?}"
                ));
            }
            let up = row();
            if up.0 == "failed" || up.1.is_some() {
                wrong.push(format!("{way}, once it is up: {up:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// **A box being deleted stays gone, whatever start of it was asked for meanwhile**
    /// (SKEIN-2065): a terminal left open on it, `skein start`, and both restarts. Each was asked for
    /// while the teardown ran, so it had read the box as there, and each says the box was deleted. No
    /// failed start is left on the board, and a new box of the name can be made at once.
    ///
    /// What would make it fail: `destroy_box` not taking `fleet::hold_start`, or letting it go before
    /// the box is forgotten (each start launches the box); a start not looking again after its wait
    /// (a restart and `skein start` make the box anew, and the terminal answers that it is up); or
    /// the refusal kept as a failed start.
    #[test]
    fn a_box_being_deleted_is_not_started_by_what_was_asked_for_meanwhile() {
        type Start = fn(&crate::util::Name) -> Result<(), String>;
        let starts: [(&str, Start); 4] = [
            ("a terminal", |name| {
                crate::fleet::ensure_box_session_telling(name, &mut |_| {}).map(drop)
            }),
            ("skein start", |name| bring_box_up(name, None).map(drop)),
            ("a restart", |name| {
                restart_box(name, None, crate::reports::StopReason::Restart).map(drop)
            }),
            ("a restart that reopens", |name| {
                restart_box_and_reopen(name, crate::reports::StopReason::Restart).map(drop)
            }),
        ];
        let _g = env_lock();
        for (case, asked) in starts {
            let (torn, on_teardown) = std::sync::mpsc::channel::<()>();
            let (asking, on_asking) = std::sync::mpsc::channel::<()>();
            let ends = std::sync::Mutex::new((torn, on_asking));
            let first = std::sync::atomic::AtomicBool::new(true);
            let fleet = one_box(true, move || {
                // Only the delete's own teardown waits: a restart let in would stop the box too.
                if first.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    let ends = ends.lock().unwrap();
                    // Its root is left empty, which is no box, for the launch of the new one below.
                    let root = Path::new(&crate::util::fleet_root()).join("thing-x");
                    fs::remove_dir_all(&root).unwrap();
                    fs::create_dir_all(&root).unwrap();
                    let _ = ends.0.send(());
                    let _ = ends.1.recv_timeout(std::time::Duration::from_secs(60));
                    // Long enough for the start to have read the box's record.
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
            });
            let name = fleet.name.clone();
            let start = std::thread::spawn(move || {
                on_teardown
                    .recv_timeout(std::time::Duration::from_secs(60))
                    .expect("the delete never tore the box down");
                asking.send(()).unwrap();
                asked(&name)
            });
            let deleted = destroy_box(&fleet.name);
            let started = start.join().unwrap();
            assert!(
                fleet.launched_by.lock().unwrap().is_empty(),
                "{case}: the box was started again while it was being deleted: {started:?}"
            );
            assert_eq!(deleted, Ok(None), "{case}");
            assert_eq!(
                started,
                Err("thing-x was deleted, so it was not started".to_string()),
                "{case}"
            );
            assert!(shared_record("thing-x").is_none(), "{case}");
            assert!(
                crate::fleet::boxes_with_start_records().is_empty(),
                "{case}: a deleted box was left on the board as a failed start"
            );

            bring_box_up(&fleet.name, None).unwrap_or_else(|why| panic!("{case}: {why}"));
            assert_eq!(fleet.launched_by.lock().unwrap().len(), 1, "{case}");
        }
    }

    /// **A delete waits a moment for whoever has its box, and is refused when a start keeps it**
    /// (SKEIN-2065): nothing of the box is taken away, and it says what has the box and what to do.
    /// Without a start's record it could be another delete, and the words are true of both. A box still being made for the first time has nothing to delete yet, and is
    /// refused at once rather than after the minutes its start can take.
    ///
    /// What would make it fail: `destroy_box` tearing the box down while it is held, waiting for as
    /// long as the start has it, or waiting for the hold before it refuses the first start; or a
    /// delete that waited for another one failing over a box that is gone.
    #[test]
    fn a_delete_waits_a_moment_and_is_refused_by_a_start_that_goes_on() {
        let _g = env_lock();
        let torn = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let tearing = torn.clone();
        let fleet = one_box(true, move || {
            tearing.store(true, std::sync::atomic::Ordering::SeqCst)
        });
        let delete = |name: crate::util::Name| std::thread::spawn(move || destroy_box(&name));
        let ends = |delete: std::thread::JoinHandle<Result<Option<String>, String>>| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while !delete.is_finished() {
                assert!(
                    std::time::Instant::now() < until,
                    "it waits as long as the start"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            delete.join().unwrap()
        };
        let record = crate::state::starts::starting(&crate::config::skein_home(), "thing-x");
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        let starting = || {
            fs::write(&record, crate::state::starts::Starting::here().render()).unwrap();
        };

        let held = crate::fleet::hold_start(&fleet.name, &mut |_| {}).expect("the hold");
        starting();
        assert_eq!(
            ends(delete(fleet.name.clone())),
            Err(
                "thing-x is being started or restarted now, so it was not deleted. Stop it, \
                 or wait for that to finish, then delete it"
                    .to_string()
            )
        );
        fs::remove_file(&record).unwrap();
        assert_eq!(
            ends(delete(fleet.name.clone())),
            Err(
                "thing-x is already being started, restarted or deleted, so this did not delete \
                 it. Wait for that to finish, then delete it if it is still there"
                    .to_string()
            )
        );
        assert!(
            !torn.load(std::sync::atomic::Ordering::SeqCst) && shared_record("thing-x").is_some(),
            "a refused delete took something away"
        );

        let waiting = delete(fleet.name.clone());
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert!(
            !waiting.is_finished() && !torn.load(std::sync::atomic::Ordering::SeqCst),
            "the box was deleted under a start of it"
        );
        let second = delete(fleet.name.clone());
        std::thread::sleep(std::time::Duration::from_millis(500));
        drop(held);
        assert_eq!(waiting.join().unwrap(), Ok(None));
        assert_eq!(
            second.join().unwrap(),
            Ok(None),
            "the box is gone, as asked"
        );
        assert!(shared_record("thing-x").is_none());

        let _held = crate::fleet::hold_start(&fleet.name, &mut |_| {}).expect("the hold");
        starting();
        let asked = std::time::Instant::now();
        let why = ends(delete(fleet.name.clone())).unwrap_err();
        assert!(why.contains("a start of thing-x is running now"), "{why}");
        assert!(
            asked.elapsed() < std::time::Duration::from_secs(5),
            "it waited for a first start"
        );
    }

    /// **A restart of a box that is not there is refused, and makes nothing** (SKEIN-2065): a page
    /// with an old row can ask for one after the box was deleted. A box whose first start failed has
    /// no placement either, and is still restarted into being.
    ///
    /// What would make it fail: `restart_box_held` starting any name it has no record of (the box
    /// is launched), its refusal kept as a failed start (the deleted box is back on the board), or a
    /// placement asked for (the box whose start failed is refused).
    #[test]
    fn a_restart_of_a_deleted_box_does_not_make_it_again() {
        type Restart = fn(&crate::util::Name) -> Result<(), String>;
        const WHY: crate::reports::StopReason = crate::reports::StopReason::Restart;
        let whole: Restart = |name| restart_box(name, None, WHY).map(drop);
        let reopened: Restart = |name| restart_box_and_reopen(name, WHY).map(drop);
        let _g = env_lock();
        for restart in [whole, reopened] {
            let fleet = one_box(true, || {
                let root = Path::new(&crate::util::fleet_root()).join("thing-x");
                fs::remove_dir_all(&root).unwrap();
                fs::create_dir_all(&root).unwrap();
            });
            assert_eq!(destroy_box(&fleet.name), Ok(None));
            let why = restart(&fleet.name).expect_err("a deleted box was restarted");
            assert_eq!(
                why,
                "there is no box called thing-x, so there is nothing to restart. It may have been \
                 deleted"
            );
            assert!(fleet.launched_by.lock().unwrap().is_empty());
            assert!(crate::fleet::boxes_with_start_records().is_empty());
        }

        let fleet = one_box(false, || {});
        crate::place::forget_place("thing-x");
        fs::remove_dir_all(Path::new(&crate::util::fleet_root()).join("thing-x")).unwrap();
        fs::create_dir_all(Path::new(&crate::util::fleet_root()).join("thing-x")).unwrap();
        crate::fleet::remember_start_failure("thing-x", "the mirror could not be read");
        whole(&fleet.name).expect("a box whose first start failed");
        assert_eq!(fleet.launched_by.lock().unwrap().len(), 1);
    }

    /// **A start of a box that is already running leaves its record as it is** (SKEIN-2061): it
    /// launched nothing, so what the record says the box was started with is still so, whichever
    /// launcher that was.
    ///
    /// What would make it fail: a start writing the record over for a session it kept
    /// (its launcher and spec go empty, and a current box reads as out of date).
    #[test]
    fn a_start_of_a_running_box_keeps_what_its_record_says_it_was_started_with() {
        let _g = env_lock();
        let fleet = one_box(false, || {});
        fleet.start().expect("the start that brings the box up");
        let made = shared_record("thing-x").expect("a started box has a record");
        assert!(crate::fleet::cover_is_current("thing-x", &made));
        let older = PlaceRecord {
            launcher: "an-older-launcher".into(),
            ..made.clone()
        };
        for record in [made, older] {
            record_place("thing-x", &record).unwrap();
            fleet.start().expect("a start of a running box");
            assert_eq!(
                serde_json::to_value(shared_record("thing-x")).unwrap(),
                serde_json::to_value(&record).unwrap(),
                "a start that launched nothing changed the box's record"
            );
        }
        assert_eq!(fleet.launched_by.lock().unwrap().len(), 1);
    }

    /// **A start refused because another start brought the box up meanwhile has what it asked for**
    /// (SKEIN-2059): it answers success, keeps the other start's record, which says which launcher
    /// the box is on, and leaves no failure on the board. A box up on an older launcher is not
    /// what was asked for, so that start fails as the launcher said.
    ///
    /// What would make it fail: a start handing the launcher's refusal on whatever the
    /// box is (the first start fails); recording the box over again (its launcher goes empty, which
    /// reads as out of date); or taking any running box for the one it would have made (the second
    /// start succeeds).
    #[test]
    fn a_start_that_finds_its_box_up_on_the_current_launcher_succeeds_and_on_an_older_one_fails() {
        let _g = env_lock();
        let fleet = one_box(false, || {});
        fleet.start().expect("the start that brings the box up");
        let made = shared_record("thing-x").expect("a started box has a record");
        assert!(
            crate::fleet::cover_is_current("thing-x", &made),
            "the box is not current to begin with: {:?}",
            crate::fleet::why_cover_is_stale("thing-x", &made)
        );
        fleet
            .unseen
            .store(true, std::sync::atomic::Ordering::SeqCst);

        fleet
            .start()
            .expect("the box was up on the current launcher, and its start was called a failure");
        assert_eq!(fleet.launched_by.lock().unwrap().len(), 1);
        assert_eq!(
            serde_json::to_value(shared_record("thing-x")).unwrap(),
            serde_json::to_value(&made).unwrap(),
            "the record of the start that made the box was written over"
        );
        assert_eq!(crate::fleet::last_start_failure("thing-x"), None);

        record_place(
            "thing-x",
            &PlaceRecord {
                launcher: "an-older-launcher".into(),
                ..made
            },
        )
        .unwrap();
        let why = fleet
            .start()
            .expect_err("a box still on an older launcher was taken for a finished start");
        assert!(why.contains("is already running"), "{why}");
    }

    /// **A restart whose stop failed is not a restart while the session from before it is the one
    /// running** (SKEIN-2059): it fails, says the box could not be stopped, why, and that it is
    /// still running as it was, and leaves the box's record alone. That is so whether the start
    /// after the stop sees the session or is refused by the launcher over it, and whatever launcher
    /// the box is on. When what is running is another start's session, the box was restarted.
    ///
    /// What would make it fail: a start not comparing the session it keeps with the one
    /// from before the stop, where it sees one, or where the launcher refused it (a restart that
    /// restarted nothing answers success, or says only that the box is already running); or
    /// handing on why the session has no address, which is what a start says of it; or
    /// comparing no anchor, so that any session found fails the restart.
    #[test]
    fn a_restart_that_could_not_stop_the_box_fails_while_the_same_session_runs() {
        use std::sync::atomic::Ordering;
        let _g = env_lock();
        let another = std::sync::Arc::new(std::sync::Mutex::new(None::<PlaceRecord>));
        let starts = another.clone();
        let fleet = one_box(false, move || {
            if let Some(record) = starts.lock().unwrap().take() {
                record_place("thing-x", &record).unwrap();
            }
        });
        fleet.start().expect("the start that brings the box up");
        let made = shared_record("thing-x").expect("a started box has a record");
        fleet.unstoppable.store(true, Ordering::SeqCst);
        let restart = || restart_box(&fleet.name, None, crate::reports::StopReason::Restart);
        let told = |record: &PlaceRecord| serde_json::to_value(record).unwrap();

        let older = PlaceRecord {
            launcher: "an-older-launcher".into(),
            ..made.clone()
        };
        // A record that does not address the session, which is then adopted by no start.
        let unaddressed = PlaceRecord {
            ns_start: 800,
            ..made.clone()
        };
        for (unseen, record) in [
            (false, &made),
            (true, &made),
            (false, &older),
            (true, &older),
            (false, &unaddressed),
        ] {
            record_place("thing-x", record).unwrap();
            fleet.unseen.store(unseen, Ordering::SeqCst);
            let case = format!("unseen {unseen}, launcher {}", record.launcher);
            let why = restart().map(|r| r.branch).expect_err(&case);
            assert!(
                why.starts_with("thing-x could not be stopped, so it is still running as it was: ")
                    && why.contains("the sandbox is busy"),
                "{case}: {why}"
            );
            assert_eq!(
                told(&shared_record("thing-x").unwrap()),
                told(record),
                "{case}: a restart that did nothing changed the box's record"
            );
            assert_eq!(
                crate::fleet::last_start_failure("thing-x"),
                None,
                "{case}: kept as a failed start, which the row says once this session ends"
            );
        }

        *another.lock().unwrap() = Some(PlaceRecord {
            ns_pid: 5002,
            ns_start: 902,
            ..made
        });
        restart().expect("another start's session is running, so the box was restarted");
        assert_eq!(fleet.launched_by.lock().unwrap().len(), 1);
    }

    /// **A running box is not stopped for a restart that could not start it again** (SKEIN-2105):
    /// what a start asks of the fleet before it touches the box, here whether the repo's store can be
    /// seen, is asked first. The box runs on, on its record, with no failed start on its row for when
    /// its session ends by itself; one that is not running keeps the failure.
    ///
    /// What would make it fail: the fleet step not run before the stop, the answer saying the box was
    /// stopped, or the failure kept for a box that is up.
    #[test]
    fn a_restart_that_cannot_start_the_box_again_leaves_it_running() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let _g = env_lock();
        for up in [true, false] {
            let stops = std::sync::Arc::new(AtomicUsize::new(0));
            let counted = stops.clone();
            let fleet = one_box(up, move || {
                counted.fetch_add(1, Ordering::SeqCst);
            });
            crate::fleet::settle(crate::operation::BoxLifecycle::Start);
            fleet.storeless.store(true, Ordering::SeqCst);
            let before = serde_json::to_value(shared_record("thing-x")).unwrap();
            let why = restart_box(&fleet.name, None, crate::reports::StopReason::Restart)
                .map(|r| r.branch)
                .expect_err("the store cannot be seen");
            assert!(
                why.starts_with("thing-x was not restarted, and nothing in it was stopped: ")
                    && why.contains("cannot see"),
                "{why}"
            );
            assert_eq!(stops.load(Ordering::SeqCst), 0, "the box was stopped");
            assert_eq!(
                serde_json::to_value(shared_record("thing-x")).unwrap(),
                before
            );
            let kept = crate::fleet::last_failed_step("thing-x").map(|s| s.key);
            assert_eq!(kept, (!up).then_some("fleet"), "with the box up: {up}");
        }
    }

    /// **A step added in the one list is a step of every way of starting a box** (SKEIN-2105), but
    /// for those its record leaves out. The four ways are the four functions a box is started
    /// through, run whole.
    ///
    /// What would make it fail: a way of starting that does not walk the list (it runs no made-up
    /// step), one walking it as another kind, or `not_for` not read (the last step runs for a visiting
    /// box).
    #[test]
    fn a_step_added_in_one_place_is_run_by_every_way_of_starting() {
        use crate::fleet::steps::{in_place::with_one_more, Kind};
        static RAN: std::sync::Mutex<Vec<Kind>> = std::sync::Mutex::new(Vec::new());
        const WHY: crate::reports::StopReason = crate::reports::StopReason::Restart;
        let made_up = |not_for| crate::fleet::StartStep {
            key: "made-up",
            doing: "Doing what a test made up",
            what_to_do: "Nothing.",
            up: true,
            before_stop: false,
            not_for,
            run: |start| {
                RAN.lock().unwrap().push(start.kind);
                Ok(())
            },
        };
        let start_each = || {
            RAN.lock().unwrap().clear();
            let fleet = one_box(false, || {});
            bring_box_up(&fleet.name, None).expect("a start");
            restart_box(&fleet.name, None, WHY)
                .map(drop)
                .expect("a restart");
            stop_box(&fleet.name, WHY).expect("a stop");
            crate::fleet::ensure_box_session(&fleet.name).expect("a terminal's");
            stop_box(&fleet.name, WHY).expect("a stop");
            let v =
                crate::repos::visiting::ensure(&fleet._home, "f1ee7abc", "m3-max", "web", "web-a")
                    .unwrap();
            crate::fleet::start_visiting_box(&v).expect("another machine's job's");
            assert_eq!(fleet.launched_by.lock().unwrap().len(), 4);
            RAN.lock().unwrap().clone()
        };
        let _g = env_lock();
        assert_eq!(
            with_one_more(made_up(&[]), start_each),
            [Kind::Asked, Kind::Restart, Kind::Reopened, Kind::Visiting]
        );
        assert_eq!(
            with_one_more(made_up(&[(Kind::Visiting, "a test says so")]), start_each),
            [Kind::Asked, Kind::Restart, Kind::Reopened]
        );
    }

    /// **No way of starting a box gives it a GitHub identity, or a kind of token, that a start asked
    /// for would not** (SKEIN-2116), and a box opened again is on its new route at once, with the
    /// kind of token that works there. What the owner may have changed in between is
    /// `gitgate::mint`'s to test, case by case; here it is the four ways of starting, run whole.
    ///
    /// What would make it fail: a relaunch not saying its route before the launch, or not placing
    /// what the box holds again (it keeps its token behind the broker, or a placeholder on the direct
    /// route), before the launch or after one that went another way; or the credentials step run for
    /// a visiting box.
    #[test]
    fn no_way_of_starting_gives_a_box_more_of_github_than_an_asked_for_start() {
        use std::sync::atomic::Ordering;
        const WHY: crate::reports::StopReason = crate::reports::StopReason::Restart;
        const TOKEN: &str = "skein-test-pat-write";
        let _g = env_lock();
        let fleet = one_box(false, || {});
        let home = &fleet._home;
        // A box of a repo of this machine alone, given an identity and write access to `a/one`.
        crate::gitgate::set_write_credential("mine", "one repo", &["a/one".into()]).unwrap();
        crate::gitgate::set_credential_token("mine", TOKEN).unwrap();
        let mine = crate::gitgate::identity_of_credential("mine").expect("an identity");
        crate::repos::update_repos(|repos| {
            repos[0].machine_only = true;
            repos[0].identity = Some(mine);
            Ok(())
        })
        .unwrap();
        // Its one copy, which a start of its box looks for.
        let made = std::process::Command::new("git")
            .args(["init", "-q", "--bare"])
            .arg(crate::state::home::repo_master(home, "thing"))
            .status();
        assert!(made.unwrap().success());
        crate::state::access::update_grants(&crate::state::access::grants_path(home), |all| {
            all.push(crate::state::access::Grant {
                box_name: "thing-x".into(),
                repo: "a/one".into(),
                made: crate::state::declared::made(home, "thing-x"),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        crate::ghbroker::ca::Ca::in_dir(&crate::ghbroker::book::dir(home)).unwrap();
        let listen = crate::ghbroker::listen_path(home);
        fs::write(listen, format!("4321 {}\n", std::process::id())).unwrap();

        let switch = |on: bool| crate::ghbroker::set_for(home, &fleet.name, on).unwrap();
        // The route the box is on, and what is in its file for `a/one`.
        let has = || {
            let route = crate::state::boxes::gh_broker_route(home, "thing-x");
            let file = crate::gitgate::token_file(&fleet.name, "a/one");
            let [route, held] = [route.as_path(), Path::new(&file)].map(|at| {
                fs::read_to_string(at)
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            });
            match crate::ghbroker::book::is_placeholder(&held) {
                true => (route, "a placeholder".to_string()),
                false => (route, held),
            }
        };
        let reopen = || {
            stop_box(&fleet.name, WHY).expect("a stop");
            assert_eq!(
                crate::fleet::ensure_box_session(&fleet.name),
                Ok(crate::fleet::Opened::Again)
            );
            has()
        };
        let direct = ("direct".to_string(), TOKEN.to_string());
        let brokered = ("broker".to_string(), "a placeholder".to_string());

        fleet.start().expect("a start");
        assert_eq!(has(), direct, "asked for");
        switch(true);
        assert_eq!(reopen(), brokered, "opened again, the switch on");
        restart_box(&fleet.name, None, WHY).expect("a restart");
        assert_eq!(has(), brokered, "restarted");
        switch(false);
        assert_eq!(reopen(), direct, "opened again, the switch off");
        switch(true);
        fleet.routeless.store(true, Ordering::SeqCst);
        assert_eq!(reopen(), direct, "opened again, and not given the broker");

        stop_box(&fleet.name, WHY).expect("a stop");
        let v = crate::repos::visiting::ensure(home, "f1ee7abc", "m3-max", "web", "web-a").unwrap();
        crate::fleet::start_visiting_box(&v).expect("another machine's job's");
        let tokens = crate::state::boxes::git_tokens(home, &v.box_name);
        assert!(!tokens.exists(), "a visiting box was given tokens");
    }

    /// **A box opened again has the standing rules it was not given before** (SKEIN-2116), as one
    /// that is started has, by the time it is up.
    ///
    /// What would make it fail: the credentials step left out for a relaunch.
    #[test]
    fn a_box_opened_again_has_the_rules_set_since_it_was_last_started() {
        let _g = env_lock();
        let fleet = one_box(false, || {});
        fleet.start().expect("a start");
        stop_box(&fleet.name, crate::reports::StopReason::Restart).expect("a stop");
        crate::box_rules::change_box_rules(
            &fleet.name,
            &crate::box_rules::Change {
                action: "add".into(),
                text: "every thing box".into(),
                scope: "repo".into(),
                ..Default::default()
            },
        )
        .unwrap();
        // The copy the box reads, as it is when the rule could not be copied into it then.
        let record = crate::box_rules::owner_record(&fleet.name);
        fs::remove_file(&record).unwrap();
        crate::fleet::ensure_box_session(&fleet.name).expect("a terminal's");
        let rules = fs::read_to_string(&record).unwrap_or_default();
        assert!(rules.contains("every thing box"), "{rules:?}");
    }

    #[test]
    fn stop_box_runs_command_without_delisting() {
        let _g = env_lock();
        let dir = tempdir();
        let fleet = tempdir();
        // Pinned, because `config::skein_home` refuses an unpinned test rather than answering
        // with the real `~/.skein` — where this fixture's state would otherwise land (SKEIN-626).
        // And the fleet root, which the stop script names.
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir).set("SKEIN_FLEET_ROOT", &fleet);
        // Docker is not what this asserts, and the stop/destroy script names it (SKEIN-1408).
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let marker = dir.join("stopped");
        use crate::reports::{report, JOURNAL_WHOLE, REGISTRY};
        fs::create_dir_all(crate::reports::box_reports_dir("thing-x")).unwrap();
        fs::write(report("thing-x", REGISTRY), "{}").unwrap();
        fs::write(report("thing-x", JOURNAL_WHOLE), "did x\n").unwrap();
        let filed = crate::state::runs::journal(&dir, "thing", "thing-x");
        register_store(&dir, &["thing"]);
        placed("thing-x");

        // a failed stop surfaces an error and changes nothing.
        {
            let (_crossing, _) = crossing_answering(&[crate::testutil::crossings::STOP], "false");
            assert!(stop_box(
                &crate::util::Name::new("thing-x").unwrap(),
                crate::reports::StopReason::Cockpit
            )
            .is_err());
        }
        assert!(!filed.exists(), "a stop that failed filed the box's run");

        // a successful stop runs the box's stop script but leaves the box listed (stop ≠ delist).
        let (_crossing, seen) = crossing_answering(
            &[crate::testutil::crossings::STOP],
            &format!("touch {}", sh_quote(marker.to_str().unwrap())),
        );
        stop_box(
            &crate::util::Name::new("thing-x").unwrap(),
            crate::reports::StopReason::Cockpit,
        )
        .unwrap();
        assert!(marker.exists());
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|argv| argv.contains("/boxes/thing-x/session.sock")),
            "what crossed was not the box's stop script: {:?}",
            seen.lock().unwrap()
        );
        assert!(
            report("thing-x", REGISTRY).exists(),
            "a stop delisted the box"
        );
        // And its journal is in its repo's directory, not left to go with the sandbox
        // (SKEIN-1083). What would make this fail: `say_stopped` not filing the run.
        assert_eq!(fs::read_to_string(&filed).unwrap(), "did x\n");
    }

    /// **A stop says who stopped the box, in the box's launch record, and only once it has run**
    /// (SKEIN-2008). The row then reads it: the launch record decides the box's turn, and its line
    /// is skein's words for the reason.
    ///
    /// What would make it fail: `stop_box` not writing the record (the record still says
    /// `started` after the stop, which is what the owner's stopped boxes said); writing it before
    /// the stop has run (the failed stop below would then leave `stopped` on a running box); the
    /// reason not carried (`Command` read back as another); the reader not parsing `stopped`, or
    /// taking a `by` skein does not write.
    #[test]
    fn a_stop_says_who_stopped_the_box_once_it_has_run() {
        use crate::reports::StopReason;
        use crate::signals::{launch_line, LaunchEvent, Reports, StatusFrom};
        let agent_launch = |name: &str| Reports::read(name).launch;
        let _g = env_lock();
        let dir = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir).set("SKEIN_FLEET_ROOT", &fleet);
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        register_store(&dir, &["thing"]);
        placed("thing-x");
        let record = crate::reports::report("thing-x", crate::reports::LAUNCH);
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        // What `probe/box-launch.sh` wrote when the box's agent started.
        let started = format!(
            r#"{{"box":"thing-x","from":"launch","agent":"{}","event":"started","code":null,"pid":7,"ts":"2026-12-21T11:16:11Z"}}"#,
            crate::repos::agent_for_box("thing-x")
        );
        fs::write(&record, &started).unwrap();
        let name = crate::util::Name::new("thing-x").unwrap();

        {
            let (_crossing, _) = crossing_answering(&[crate::testutil::crossings::STOP], "false");
            assert!(stop_box(&name, StopReason::Command).is_err());
        }
        assert_eq!(
            agent_launch("thing-x").map(|l| l.event),
            Some(LaunchEvent::Started),
            "a stop that did not run said the box was stopped"
        );

        let (_crossing, _) = crossing_answering(&[crate::testutil::crossings::STOP], ":");
        stop_box(&name, StopReason::Command).unwrap();
        let launch = agent_launch("thing-x").expect("the record reads after the stop");
        assert_eq!(launch.event, LaunchEvent::Stopped(StopReason::Command));
        assert_eq!(
            launch_line(StatusFrom::Launcher, Some(&launch)).as_deref(),
            Some("Stopped with skein stop. Open the box's terminal to start it again.")
        );

        // A `by` skein never writes is no record at all, so a box cannot make its row say words
        // that are not skein's.
        fs::write(
            &record,
            fs::read_to_string(&record)
                .unwrap()
                .replace(r#""by":"command""#, r#""by":"the owner, honest""#),
        )
        .unwrap();
        assert_eq!(agent_launch("thing-x"), None);
    }

    /// With nothing placed and no override, stopping or destroying a box REFUSES — it does not
    /// reach for `sbx`.
    ///
    /// `stop_box` used to fall back to `sbx stop <name>` and `destroy_box` to `sbx rm -f <name>`:
    /// the per-VM model by definition, a box being a sandbox named after it. Nothing resolves to
    /// that shape any more, in-fleet there is no `sbx` on `$PATH` at all, and `sbx rm -f` aimed at
    /// a name skein does not own is a destructive command pointed at somebody else's sandbox. So
    /// the default is gone and what is left is the refusal `absent_box_reason` already gives every
    /// other surface, which says WHICH of the two reasons applies rather than "stop failed".
    #[test]
    fn stopping_or_destroying_an_unplaced_box_refuses_instead_of_running_sbx() {
        let _g = env_lock();
        // Pinned where nothing listens, because this reaches `warden_client`: it refuses a
        // test process that has not said which warden to ask rather than opening a connection
        // to whatever warden the machine running the suite can reach (SKEIN-762).
        let _warden = crate::testutil::no_warden();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);
        for why in [
            stop_box(
                &crate::util::Name::new("web-main").unwrap(),
                crate::reports::StopReason::Cockpit,
            )
            .unwrap_err(),
            destroy_box(&crate::util::Name::new("web-main").unwrap()).unwrap_err(),
        ] {
            assert!(
                why.contains("box web-main does not exist"),
                "the refusal does not say the box is not there: {why}"
            );
        }

        env::remove_var("SKEIN_HOME");
    }

    /// **The destroy route's guard takes the box's own name and nothing else** (SKEIN-1596). What
    /// would make this fail: a guard that passes an empty or missing name (the old confirm-free
    /// path), one that compares without case, or one that refuses a name typed with a trailing
    /// space, which a person cannot see.
    #[test]
    fn destroying_takes_the_box_s_own_name_typed() {
        assert_eq!(destroy_typed_name("web-main", Some("web-main")), Ok(()));
        assert_eq!(destroy_typed_name("web-main", Some(" web-main\n")), Ok(()));
        for typed in [None, Some(""), Some("  ")] {
            assert_eq!(
                destroy_typed_name("web-main", typed),
                Err("type the box's name, web-main, to destroy it".into()),
                "{typed:?}"
            );
        }
        for typed in ["Web-Main", "web-mai", "web-main2", "web"] {
            let refused = destroy_typed_name("web-main", Some(typed)).unwrap_err();
            assert!(refused.contains("is not web-main"), "{typed}: {refused}");
        }
    }

    /// **What a destroy would lose is read for a stopped box too, from its checkout, and an
    /// unreadable one is "could not tell", never zero** (SKEIN-1596).
    ///
    /// The box is placed, and stopped by the sweep's own reading: its directory is there with no
    /// server on its socket. What would make this fail: a stopped box answered `Unknown` because it
    /// cannot be asked (the old `box_unpushed`); its checkout read with the in-box script, which runs
    /// the box's git config (the argv is checked for the scratch repository's isolation); a
    /// crossing that failed or answered nonsense read as nothing to lose; a running box read from
    /// its checkout rather than asked; a box with no placement said to be unreadable rather than
    /// that a destroy of it touches nothing; a box that never started said to be unreadable, or one
    /// whose failed start left something said to hold nothing.
    #[test]
    fn what_a_destroy_would_lose_is_read_for_a_stopped_box_from_its_checkout() {
        let _g = env_lock();
        let dir = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir).set("SKEIN_FLEET_ROOT", &fleet);
        save_config(&Config {
            fleet_sandbox: "skein-fleet".into(),
            ..Default::default()
        })
        .unwrap();
        placed("thing-x");
        fs::create_dir_all(fleet.join("thing-x")).unwrap();
        assert_eq!(box_liveness("thing-x"), Liveness::Stopped);

        {
            let (_crossing, seen) =
                crossing_answering(&[&["g=\"$t/.git\""]], "printf '3\\n2\\n1\\n'");
            assert_eq!(
                destroy_loss(&crate::util::Name::new("thing-x").unwrap()),
                Loss::Known {
                    unpushed: crate::diff::Unpushed {
                        commits: 3,
                        changes: 2,
                        stashes: 1
                    },
                    from: LossFrom::Checkout
                }
            );
            let seen = seen.lock().unwrap();
            assert!(
                seen.iter().any(|argv| argv.contains("/boxes/thing-x/tree")
                    && argv.contains("GIT_CONFIG_NOSYSTEM=1")
                    && argv.contains("alternates")),
                "what crossed was not the checkout read from outside the box: {seen:?}"
            );
        }
        for answer in [
            "echo 'its HEAD names no commit skein can read' >&2; exit 1",
            "echo 0",
        ] {
            let (_crossing, _) = crossing_answering(&[&["g=\"$t/.git\""]], answer);
            match destroy_loss(&crate::util::Name::new("thing-x").unwrap()) {
                Loss::Unknown { why } => assert!(
                    why.starts_with("skein could not read thing-x's checkout: "),
                    "{answer}: {why}"
                ),
                known => panic!("{answer} was read as {known:?}"),
            }
        }
        {
            let (_crossing, _) = crossing_answering(
                &[&["g=\"$t/.git\""]],
                "echo 'its HEAD names no commit skein can read' >&2; exit 1",
            );
            assert_eq!(
                destroy_loss(&crate::util::Name::new("thing-x").unwrap()),
                Loss::Unknown {
                    why: "skein could not read thing-x's checkout: its HEAD names no commit skein \
                          can read"
                        .into()
                },
                "the reason the checkout could not be read is not passed on whole"
            );
        }

        // Running: asked of the box itself, never read from outside it.
        let sock = fleet.join("thing-x/session.sock");
        let _server = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        assert_eq!(box_liveness("thing-x"), Liveness::Running);
        {
            let (_crossing, seen) = crossing_answering(
                &[crate::testutil::crossings::UNPUSHED],
                "printf '0\\n0\\n0\\n'",
            );
            assert_eq!(
                destroy_loss(&crate::util::Name::new("thing-x").unwrap()),
                Loss::Known {
                    unpushed: crate::diff::Unpushed {
                        commits: 0,
                        changes: 0,
                        stashes: 0
                    },
                    from: LossFrom::Box
                }
            );
            assert!(
                !seen
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|a| a.contains("GIT_CONFIG_NOSYSTEM")),
                "a running box's checkout was read from outside it"
            );
        }

        let (_crossing, seen) = crossing_answering(&[], "printf '0\\n0\\n0\\n'");
        match destroy_loss(&crate::util::Name::new("thing-never").unwrap()) {
            Loss::Unknown { why } => assert!(
                why.contains("skein has not placed thing-never")
                    && why.contains("touches nothing in the fleet"),
                "{why}"
            ),
            known => panic!("a box nothing placed was read as {known:?}"),
        }
        // A box whose first start failed before it made anything holds nothing; one that left
        // anything under its name is not known to (SKEIN-2149).
        let failed = crate::util::Name::new("thing-failed").unwrap();
        crate::fleet::remember_start_failure(&failed, "the clone was refused");
        assert_eq!(
            destroy_loss(&failed),
            Loss::Known {
                unpushed: crate::diff::Unpushed {
                    commits: 0,
                    changes: 0,
                    stashes: 0
                },
                from: LossFrom::Nothing
            }
        );
        // Nobody knows who made this one, so a delete leaves it.
        fs::create_dir_all(fleet.join("thing-failed/tree")).unwrap();
        let left = destroy_loss(&failed);
        assert!(
            matches!(
                left,
                Loss::Known {
                    from: LossFrom::Kept,
                    ..
                }
            ),
            "a folder skein did not make was said to go: {left:?}"
        );
        assert!(
            seen.lock().unwrap().is_empty(),
            "a box nothing placed was crossed into"
        );
    }

    #[test]
    fn destroy_box_runs_teardown_then_delists() {
        let _g = env_lock();
        // Pinned where nothing listens, because this reaches `warden_client`: it refuses a
        // test process that has not said which warden to ask rather than opening a connection
        // to whatever warden the machine running the suite can reach (SKEIN-762).
        let _warden = crate::testutil::no_warden();
        let dir = tempdir();
        // Pinned, because `config::skein_home` refuses an unpinned test rather than answering
        // with the real `~/.skein` — where this fixture's state would otherwise land (SKEIN-626).
        // And the fleet root, since SKEIN-736: a destroy now asks `fleet::presence` whether
        // the box is really gone before removing what skein decided about it, and `util::fleet_root`
        // refuses an unpinned test rather than answering with `/boxes` — the owner's live fleet.
        // Pinned through `env_pins` so it goes back on a failing assertion too (SKEIN-696).
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir).set("SKEIN_FLEET_ROOT", &fleet);
        // Docker is not what this asserts, and the stop/destroy script names it (SKEIN-1408).
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let marker = dir.join("torn-down");
        let turn = crate::reports::report("thing-x", crate::reports::TURN);
        fs::create_dir_all(turn.parent().unwrap()).unwrap();
        fs::write(&turn, "{}").unwrap();
        let destroyed = crate::state::runs::destroyed(&dir, "thing");
        register_store(&dir, &["thing"]);
        placed("thing-x");

        // failed teardown must NOT delist — the box stays on the board to retry.
        {
            let (_crossing, _) = crossing_answering(&[crate::testutil::crossings::DELETE], "false");
            assert!(destroy_box(&crate::util::Name::new("thing-x").unwrap()).is_err());
        }
        assert!(turn.exists(), "a failed teardown delisted the box");
        assert!(
            !destroyed.exists(),
            "a failed teardown was recorded as a destroy"
        );
        assert!(
            shared_record("thing-x").is_some(),
            "a failed teardown forgot where the box is, so nothing can retry it"
        );

        // successful teardown runs the box's destroy script, then delists.
        let (_crossing, seen) = crossing_answering(
            &[crate::testutil::crossings::DELETE],
            &format!("touch {}", sh_quote(marker.to_str().unwrap())),
        );
        destroy_box(&crate::util::Name::new("thing-x").unwrap()).unwrap();
        assert!(marker.exists()); // teardown ran
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|argv| argv.contains(&format!(
                    "rm -rf {}",
                    sh_quote(&box_root(&crate::util::Name::new("thing-x").unwrap()))
                ))),
            "what crossed was not the box's destroy script: {:?}",
            seen.lock().unwrap()
        );
        assert!(!turn.exists(), "the destroyed box was not delisted");
        assert!(fs::read_to_string(&destroyed).unwrap().contains("thing-x"));

        // The name guard is the type now, so it runs before any teardown command can be built.
        assert!(crate::util::Name::new("../escape").is_none());
    }

    /// **A destroyed box's record goes to the repo it was made in, not the one its name's prefix
    /// points at** (SKEIN-1649, SKEIN-1083).
    ///
    /// Repos `web` and `web-api`, and a box `api-x` of `web`, keyed `web-api-x`. The destroy sweeps
    /// the box's recorded repo along with everything else skein decided about it, and the delist
    /// finds the repo through `repos::repo_for_box` — so run after the sweep it asks the prefix,
    /// gets `web-api`, and files `web`'s box in another repo's directory.
    ///
    /// What would make it fail: `file_last_run` moved back after `fleet::forget_departed_box`.
    #[test]
    fn a_destroyed_box_is_delisted_from_the_repo_it_was_made_in() {
        let _g = env_lock();
        let _warden = crate::testutil::no_warden();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        // Docker is not what this asserts, and the stop/destroy script names it (SKEIN-1408).
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let repo = |id: &str| {
            let store = home.join("stores").join(id).join(".claude");
            fs::create_dir_all(&store).unwrap();
            crate::repos::Repo {
                id: id.into(),
                source: format!("https://example.com/{id}.git"),
                store: store.to_string_lossy().into_owned(),
                ..Default::default()
            }
        };
        let (web, web_api) = (repo("web"), repo("web-api"));
        crate::repos::save_repos(&[web.clone(), web_api]).unwrap();
        crate::fleet::record_repo("web-api-x", "web").unwrap();
        crate::repos::write_launch_spec_for_agent("web-api-x", "", "claude").unwrap();
        let spec = crate::repos::launch_spec_path("web-api-x");
        assert!(spec.exists(), "the fixture never wrote the launch spec");

        placed("web-api-x");
        let (_crossing, _) = crossing_answering(
            &[crate::testutil::crossings::DELETE],
            &format!(
                "rm -rf {}",
                sh_quote(&fleet.join("web-api-x").display().to_string())
            ),
        );
        destroy_box(&crate::util::Name::new("web-api-x").unwrap()).unwrap();
        assert!(
            !spec.exists(),
            "the destroyed box's launch spec was left for the next box of its name"
        );
        assert!(
            crate::state::runs::destroyed(&home, "web").exists()
                && !crate::state::runs::destroyed(&home, "web-api").exists(),
            "the destroy was not recorded in the repo the box was made in"
        );
        assert!(
            !crate::fleet::box_declared(&crate::util::Name::new("web-api-x").unwrap()).exists(),
            "the sweep did not run, so this test did not exercise the order it is about"
        );
    }

    /// **A box created with a destroyed box's name inherits nothing skein decided about the box
    /// that had it** (SKEIN-736).
    ///
    /// That sentence is the property; removing three directories is only how it is reached, which
    /// is why the assertion below is on `fleet::box_is_privileged` and not on a path. Three answers
    /// live in `fleet::box_declared` — `privileged`, `disk`, `identity` — and every one
    /// of them used to survive a destroy under a name anybody may create a box with again.
    /// `privileged` is the one with teeth: `box-session.sh` skips every isolation bind for the
    /// workshop box and leaves the fleet agent's token readable, so a box created through the
    /// ordinary route came up able to read every other box's credentials because a file four
    /// directories away still said `1`.
    ///
    /// **What makes this fail**: dropping the row of `declared/` from `state::belongs`, or not
    /// calling `fleet::forget_departed_box` from `destroy_box_inner` at all. Both were tried before
    /// this was believed; the first reports *"a box created with a destroyed box's name came up
    /// PRIVILEGED"* and the second the same.
    ///
    /// The three `assert!`s taken **before** the destroy are not decoration. An absence that was
    /// never a presence proves nothing (CONTRIBUTING, "Before you change anything", rule 3), and a
    /// fixture that quietly failed to write `privileged` would let every assertion below pass over
    /// a box that had never been privileged at all.
    #[test]
    fn a_box_created_with_a_destroyed_boxs_name_inherits_none_of_its_decisions() {
        let _g = env_lock();
        // Pinned where nothing listens, because this reaches `warden_client`: it refuses a
        // test process that has not said which warden to ask rather than opening a connection
        // to whatever warden the machine running the suite can reach (SKEIN-762).
        let _warden = crate::testutil::no_warden();
        let home = tempdir();
        let fleet = tempdir();
        // BOTH, always. `util::fleet_root` falls back to `/boxes` — the owner's live fleet — and
        // this test destroys things (SKEIN-530, SKEIN-626, SKEIN-685).
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        // Docker is not what this asserts, and the stop/destroy script names it (SKEIN-1408).
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        register_store(&home, &["web"]);
        fs::write(
            home.join("sandboxes.json"),
            r#"{"web-main":{"branch":"x","lastSeen":"2026-01-01T00:00:00Z","status":""}}"#,
        )
        .unwrap();

        // A box exists: its tree in the fleet root is one of the two registers
        // `fleet::presence` reads.
        fs::create_dir_all(fleet.join("web-main/tree")).unwrap();
        // It is the workshop box, and it has asked both queues for something — the drop-boxes the
        // launcher makes outside its namespace at every start (`src/box-session.sh`, the
        // `for asking in substrate gitgate` loop).
        crate::fleet::set_box_privileged(&crate::util::Name::new("web-main").unwrap(), true)
            .unwrap();
        for asking in ["substrate", "gitgate"] {
            let drop = fleet.join(format!(".skein/{asking}/requests/web-main"));
            fs::create_dir_all(&drop).unwrap();
            fs::write(drop.join("ask.json"), "{}").unwrap();
        }
        assert!(
            crate::fleet::box_is_privileged(&crate::util::Name::new("web-main").unwrap()),
            "the fixture never made the box privileged, so nothing below is a test of anything"
        );
        for asking in ["substrate", "gitgate"] {
            assert!(
                fleet
                    .join(format!(".skein/{asking}/requests/web-main/ask.json"))
                    .exists(),
                "the fixture never made the {asking} drop-box"
            );
        }

        // Destroyed through the path a person's Destroy takes, with the crossing stood in for by
        // what a real teardown does to the register above: `destroy_script`'s
        // `rm -rf <fleet root>/<box>`.
        placed("web-main");
        let (_crossing, _) = crossing_answering(
            &[crate::testutil::crossings::DELETE],
            &format!(
                "rm -rf {}",
                sh_quote(&fleet.join("web-main").display().to_string())
            ),
        );
        destroy_box(&crate::util::Name::new("web-main").unwrap()).unwrap();
        assert!(
            !fleet.join("web-main").exists(),
            "the teardown did not remove the box's tree, so this test is asserting against a box \
             that is still live and the sweep is right to refuse it"
        );

        // The property. A box of the same name, created now, is NOT the workshop box.
        assert!(
            !crate::fleet::box_is_privileged(&crate::util::Name::new("web-main").unwrap()),
            "a box created with a destroyed box's name came up PRIVILEGED — every isolation bind \
             skipped, off a decision made about a box that no longer exists"
        );
        assert!(
            !crate::fleet::box_declared(&crate::util::Name::new("web-main").unwrap()).exists(),
            "the destroyed box's declared answers are still on disk at {}",
            crate::fleet::box_declared(&crate::util::Name::new("web-main").unwrap()).display()
        );
        for asking in ["substrate", "gitgate"] {
            let drop = fleet.join(format!(".skein/{asking}/requests/web-main"));
            assert!(
                !drop.exists(),
                "the destroyed box's {asking} drop-box outlived it: {}",
                drop.display()
            );
        }
        // And the queue roots themselves are untouched — the sweep is per box, not per queue.
        for asking in ["substrate", "gitgate"] {
            assert!(
                fleet.join(format!(".skein/{asking}/requests")).exists(),
                "the sweep took the whole {asking} queue with it, not one box's drop-box"
            );
        }
    }

    /// **A box whose run cannot be filed is destroyed all the same**: its teardown is done by then,
    /// and a failure would leave a box that is gone on the board.
    ///
    /// What would make it fail: `destroy_box_inner` handing on what `file_last_run` could not keep.
    #[test]
    fn a_box_no_repo_keeps_a_record_for_is_destroyed_all_the_same() {
        let _g = env_lock();
        // Pinned where nothing listens, because this reaches `warden_client`: it refuses a
        // test process that has not said which warden to ask rather than opening a connection
        // to whatever warden the machine running the suite can reach (SKEIN-762).
        let _warden = crate::testutil::no_warden();
        let dir = tempdir();
        // Pinned, because `config::skein_home` refuses an unpinned test rather than answering
        // with the real `~/.skein` — where this fixture's state would otherwise land (SKEIN-626).
        // The fleet root too, since SKEIN-736 — see `destroy_box_runs_teardown_then_delists`.
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &dir).set("SKEIN_FLEET_ROOT", &fleet);
        // Docker is not what this asserts, and the stop/destroy script names it (SKEIN-1408).
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let name = crate::util::Name::new("thing-x").unwrap();
        assert!(
            file_last_run(&name).is_err(),
            "a repo keeps this box's record, so the destroy below has nothing to fail on"
        );
        placed("thing-x");
        let (_crossing, _) = crossing_answering(&[crate::testutil::crossings::DELETE], "true"); // teardown "succeeds"
        assert_eq!(destroy_box(&name), Ok(None));
        assert!(shared_record("thing-x").is_none());
    }

    // A box in a shared sandbox is attached to through its namespace, and every tmux call names its
    // own server. Both matter for the same reason: session names are identical across boxes, so a
    // bare `tmux has-session -t skein-agent` on the sandbox's default socket would find a NEIGHBOUR's
    // agent and attach the user straight into someone else's turn.
    // The three lifecycle calls that used to name a SANDBOX after the box. For a shared box no such
    // sandbox exists, so `sbx ls` reported it dead, `sbx stop` missed, and `sbx rm -f` would have
    // aimed a destructive command at whatever sandbox happened to share the name.
    //
    // **Driven against a fleet root of its own, with a real socket.** The three states used to come
    // from a fake `sbx` on `$PATH`, standing in for the sweep's `sbx exec` hop. There is no hop
    // (SKEIN-576), so that fake was bypassed and `local_liveness` read the REAL root — `/boxes` by
    // default, which on a developer machine is somebody's live fleet (SKEIN-530). Pinning
    // `$SKEIN_FLEET_ROOT` fixes the aim, and binding an actual listener is a better oracle than the
    // fake ever was: the question the sweep asks is whether something accepts on that socket, and
    // this answers it by being the thing that accepts.
    #[test]
    fn a_shared_boxs_lifecycle_never_names_a_sandbox_after_the_box() {
        let _g = env_lock();
        let dir = tempdir();
        env::set_var("SKEIN_HOME", &dir);
        let root = crate::testutil::fleet_root_beside(&dir);
        env::set_var("SKEIN_FLEET_ROOT", &root);
        fs::create_dir_all(root.join("thing-x")).unwrap();
        let sock = root.join("thing-x/session.sock");

        record_place(
            "thing-x",
            &PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 4242,
                home: "/home/agent".into(),
                tree: "/boxes/thing-x/tree".into(),
                sock: sock.to_string_lossy().into_owned(),
                // A generation that is not this boot, deliberately: it sends the sweep down the
                // socket path, which is the half this test is about. The anchor half has its own
                // test (`place::the_sweep_verifies_the_anchor_and_falls_back_only_when_it_cannot`).
                generation: "test-boot".into(),
                ns_start: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let mut config = load_config();
        config.fleet_sandbox = "skein-fleet".into();
        save_config(&config).unwrap();

        // Running: something accepts on the box's own socket, which is exactly what its tmux server
        // does and exactly what no `sbx ls` row can tell you — no sandbox carries this box's name.
        let listening = std::os::unix::net::UnixListener::bind(&sock).expect("a listener");
        assert_eq!(
            box_liveness("thing-x"),
            Liveness::Running,
            "the box's own tmux server IS its liveness — sbx ls knows nothing about a shared box"
        );

        // Dead session: stopped, not missing. The tree is still there to restart from — and the
        // socket FILE is still there too, which is the case that has to be told apart from a live
        // one. Closing the listener leaves the file behind; a connect to it now refuses — shut down
        // first, because a sibling test's spawn can hold a copy of a dropped one open (SKEIN-1900).
        crate::testutil::close_listener(listening);
        assert!(
            sock.exists(),
            "the stale socket file is the whole subject here"
        );
        assert_eq!(box_liveness("thing-x"), Liveness::Stopped);

        // Nothing to answer for: unknown, which must not be reported as stopped. Reporting a box
        // skein cannot see as gone invites somebody to start a second one over its work.
        fs::remove_dir_all(root.join("thing-x")).unwrap();
        assert_eq!(box_liveness("thing-x"), Liveness::Unknown);

        forget_place("thing-x");
        env::remove_var("SKEIN_FLEET_ROOT");
        env::remove_var("SKEIN_HOME");
    }

    #[test]
    fn a_shared_box_is_attached_through_its_namespace_and_its_own_tmux_server() {
        let _g = env_lock();
        // The agent's command names skein's plugin under the fleet root (SKEIN-1056).
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", "/fleet-root-example");
        env::set_var("SKEIN_HOME", tempdir());
        record_place(
            "thing-x",
            &PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: std::process::id(), // alive, so the record is followed
                home: "/boxes/thing-x/home".into(),
                tree: "/boxes/thing-x/tree".into(),
                sock: "/boxes/thing-x/session.sock".into(),
                generation: "test-boot".into(),
                ns_start: 1,
                ..Default::default()
            },
        )
        .unwrap();

        for argv in [
            attach_argv(&crate::util::Name::new("thing-x").unwrap(), "/d"),
            shell_argv(&crate::util::Name::new("thing-x").unwrap()),
        ] {
            // The whole argv, program included: it is not `sbx` at all, so a builder that returned
            // arguments for a program it did not name could not say so. This used to open with
            // `sbx exec -it skein-fleet` — the host's hop, with the pty flags on it. Skein is
            // inside that sandbox now (SKEIN-576) and the argv starts at the crossing; the pty is
            // the caller's, since the caller is a terminal either way.
            assert!(
                !argv.iter().any(|a| a == "sbx"),
                "a hop into the sandbox came back, and there is no sbx here to run it: {argv:?}"
            );
            // **The PATH is pinned before anything runs** (ISO-1, SKEIN-832). An attach is the
            // start path that makes this matter most: `skein attach <box>` is spawned by
            // `run_attach` with `Command::new(program)` (in `src/bin/skein.rs`), so without the
            // pin the outer `bash` and the `nsenter` below resolve from the PATH of the person who
            // typed it — `~/.local/bin` at its head, and bound read-write into every box.
            assert_eq!(
                argv[0], "env",
                "an attach no longer pins PATH before it crosses: {argv:?}"
            );
            // `-u BASH_ENV -u ENV` sits between the two (SKEIN-1491), so the PATH is the sixth.
            assert!(
                argv[5].starts_with("PATH="),
                "an attach's pin is not a PATH: {argv:?}"
            );
            assert_eq!(
                &argv[6..8],
                ["bash", "-c"],
                "the attach begins with the shell that checks the anchor before it crosses"
            );
            assert!(
                argv.iter().any(|a| a.contains("--preserve-credentials")),
                "the attach itself runs in the namespace — its setup writes the box's HOME and tree"
            );
            // The crossing is a shell now, so the flag is inside an argument rather than being one:
            // the anchor check has to run in the process that execs `nsenter`, one line before it.
            assert!(
                argv.iter().any(|a| a.contains("skein_start=")),
                "and it proves the anchor is still this box before entering it: {argv:?}"
            );
            let shell = argv.last().unwrap();
            assert!(
                shell.contains("export HOME='/boxes/thing-x/home'"),
                "nsenter carries the CALLER's environment in, so HOME must be set explicitly"
            );
            // Every tmux call, not just the attach: has-session, new-session, set-option and the
            // server-global configuration all have to land on this box's server.
            for call in shell.match_indices("tmux ").map(|(i, _)| &shell[i..]) {
                assert!(
                    call.starts_with("tmux -S '/boxes/thing-x/session.sock'")
                        || call.starts_with("tmux is required")
                        || call.starts_with("tmux >/dev/null"),
                    "a tmux call went to the default socket: {call:.60}"
                );
            }
        }

        forget_place("thing-x");
        env::remove_var("SKEIN_HOME");
    }

    #[test]
    fn shell_and_attach_argv_differ() {
        let _g = env_lock();
        // The agent's command names skein's plugin under the fleet root (SKEIN-1056).
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", "/fleet-root-example");
        // empty home ⇒ repo_for_box finds nothing ⇒ the default agent (claude) → `--continue`.
        pins.set("SKEIN_HOME", tempdir());
        // Placed, because an unplaced box has no argv: it is addressed through the record, and there
        // is no longer a fallback that treats the name as a sandbox.
        placed("thing-x");
        // attach opens the agent inside a persistent `skein-agent` tmux session so the live process
        // survives a disconnect; `claude --continue` is the (re)create command.
        let a = attach_argv(&crate::util::Name::new("thing-x").unwrap(), "/d");
        // No hop in front of the crossing (SKEIN-576) — asserted as an absence, because an index
        // that shifted back would pass a prefix check while the hop was back.
        assert!(!a.iter().any(|x| x == "sbx"), "{a:?}");
        assert!(a.last().unwrap().contains("new-session -d -s skein-agent"));
        assert!(a.last().unwrap().contains("claude --name"));
        assert!(a.last().unwrap().contains("--continue"));
        // **Starting an agent reaches for nothing over the network** (SKEIN-403). This used to run
        // `claude update` first, on every session start: measured 1.9-3.2s, and it FAILED every
        // time — the CLI is root-owned in the sandbox and a box maps only its own uid, so npm
        // cannot write it, and the `|| echo` on the same line swallowed the error. A newer version
        // reaches a box by rollout instead (`fleet::versions`, SKEIN-1617). Asserted as an absence
        // because that is what the cost was: nobody would notice this coming back except by timing
        // a box.
        assert!(
            !a.last().unwrap().contains("claude update"),
            "starting an agent runs an update first — that is two seconds of network on every \
             session start, and inside a box it can only ever fail: {}",
            a.last().unwrap()
        );
        assert!(a.last().unwrap().contains("tmux is required"));
        assert!(a.last().unwrap().contains("-u attach-session"));
        assert!(!a.last().unwrap().contains("else exec bash"));
        let first = initial_attach_argv_as(&crate::util::Name::new("thing-x").unwrap(), "claude");
        assert!(first
            .last()
            .unwrap()
            .contains("new-session -d -s skein-agent"));
        // A fresh start, guarded — and carrying THIS box's name, resolved on the host. A leftover
        // `{box}` or a `$SKEIN_BOX` for the attach shell to expand would both name every box in the
        // sandbox the same thing, which is the failure `for_box` exists to prevent.
        assert!(first.last().unwrap().contains(
            r#"skein_launch started claude $$; claude --name '\''thing-x'\'' --plugin-dir "#
        ));
        assert!(!first.last().unwrap().contains("{box}"));
        assert!(!first.last().unwrap().contains("--continue"));
        // a start that fails outright holds the session open as a shell instead of vanishing and
        // leaving the next attach to die on tmux's "can't find session".
        for cmd in [a.last().unwrap(), first.last().unwrap()] {
            assert!(cmd.contains("keeping this session as a shell"));
        }
        // the guard reads the status its command returned, so it is embedded single-quoted in the
        // outer shell: that shell must expand nothing in it before tmux's shell sees it.
        let guard = guarded_agent_command("claude", "claude --continue");
        assert!(
            guard.contains("; claude --continue; skein_rc=$?; "),
            "{guard}"
        );
        for cmd in [a.last().unwrap(), first.last().unwrap()] {
            assert!(
                cmd.contains(r#"skein_rc=$?; skein_launch exited claude "$skein_rc"; "#)
                    && cmd.contains(r#"echo '\''skein: claude could not start"#),
                "the guard is not embedded single-quoted, so the attach shell expands its \
                 variables before tmux's shell is given them: {cmd}"
            );
        }
        assert!(first.last().unwrap().contains("waiting for box setup"));
        assert!(!a.last().unwrap().contains("waiting for box setup"));
        // claude resumes its transcript; a non-claude agent starts bare (its binary name).
        // It falls back to a fresh conversation: a cleared box has no
        // transcript, and without the fallback "No conversation found" killed the session on attach.
        // The raw template, `{box}` unresolved — `for_box` fills it in at the call sites above,
        // where the name is known. Asserted as a template on purpose: the placeholder being here is
        // what gives `for_box` something to do, and its absence would silently un-name every box.
        // What the fallback says when it runs is `runtime`'s
        // `a_failed_continue_says_so_in_the_pane_and_to_the_new_session`.
        // The first claude it runs is the resume, and only its failure starts the second: before
        // the resume there is only the clock its 15 s window is read against (SKEIN-1892), which
        // runs no claude.
        let resume = agent_resume_cmd("claude");
        let (before, fallback) = resume
            .split_once("claude --name '{box}' --plugin-dir {plugin} --continue || ")
            .unwrap_or_else(|| panic!("no `claude … --continue ||` in {resume}"));
        assert!(
            !before.contains("claude"),
            "a claude runs before the resume: {resume}"
        );
        assert!(
            fallback.contains("claude --name '{box}' --plugin-dir {plugin} --append-system-prompt"),
            "the resume's failure starts no claude: {resume}"
        );
        assert_eq!(agent_resume_cmd("shell"), "shell");
        // shell requires the same durable-session substrate; it never opens a reload-fragile shell.
        let sh = shell_argv(&crate::util::Name::new("thing-x").unwrap());
        assert!(!sh.iter().any(|x| x == "sbx"), "{sh:?}");
        assert!(sh.last().unwrap().contains("new-session -d -s skein-shell"));
        assert!(sh.last().unwrap().contains("tmux is required"));
        assert!(sh.last().unwrap().contains("-u attach-session"));
        assert!(!sh.last().unwrap().contains("exec bash -li"));
    }

    #[test]
    fn drop_dest_keeps_names_and_stays_inside_the_batch_dir() {
        let (dir, path) = drop_dest("b1", "notes.pdf").unwrap();
        assert_eq!(dir, "/tmp/skein-drop-b1");
        assert_eq!(path, "/tmp/skein-drop-b1/notes.pdf"); // real filename survives
                                                          // a dropped folder keeps its structure under the batch dir
        let (dir, path) = drop_dest("b1", "corpus/2026/deed.docx").unwrap();
        assert_eq!(dir, "/tmp/skein-drop-b1/corpus/2026");
        assert_eq!(path, "/tmp/skein-drop-b1/corpus/2026/deed.docx");
        // traversal, absolute paths, separators and shell metacharacters can't escape or inject
        for rel in [
            "../../etc/passwd",
            "/etc/passwd",
            "..\\..\\win.ini",
            "a b; rm -rf ~/'x'.mp4",
        ] {
            let (_, p) = drop_dest("b1", rel).unwrap();
            assert!(
                p.starts_with("/tmp/skein-drop-b1/") && !p.contains("..") && !p.contains('\''),
                "{rel} → {p}"
            );
        }
        // an unusable batch id still yields a usable (generated) one
        for batch in ["", "../..", "..", "-"] {
            let (dir, _) = drop_dest(batch, "x.txt").unwrap();
            assert!(
                dir.starts_with("/tmp/skein-drop-") && !dir.contains("..") && dir.len() > 16,
                "batch {batch:?} → {dir}"
            );
        }
        assert!(drop_dest("b1", &"d/".repeat(30)).is_err()); // depth-capped
    }

    #[test]
    fn box_write_argv_creates_the_dir_and_avoids_a_pty() {
        let _g = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);

        // An unplaced name is refused rather than addressed. It used to build `sbx exec -i thing-x`,
        // which is a sandbox name — true only under the per-VM model, and a guess for anything else.
        assert!(
            box_write_argv(
                &crate::util::Name::new("thing-x").unwrap(),
                "/tmp/x",
                "/tmp/x/y"
            )
            .is_err(),
            "a box skein has not placed has nowhere for a write to land"
        );

        // A box is NOT a sandbox: it lives inside the shared one, so the write has to enter its
        // namespace. Addressing `sbx exec -i <box>` made every paste, drop and file pick fail with
        // "no sandbox named …" — surfaced in the browser as "attach failed", which points at the
        // terminal rather than at the upload.
        record_place(
            "thing-x",
            &PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 4242,
                home: "/boxes/thing-x/home".into(),
                tree: "/boxes/thing-x/tree".into(),
                sock: "/boxes/thing-x/session.sock".into(),
                generation: "test-boot".into(),
                ns_start: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let argv = box_write_argv(
            &crate::util::Name::new("thing-x").unwrap(),
            "/tmp/skein-drop-b1",
            "/tmp/skein-drop-b1/a b.pdf",
        )
        .unwrap();
        // It used to open `sbx exec -i skein-fleet`; there is no hop to carry the `-i` (SKEIN-576)
        // and the pipe is the spawning process's own. What still has to be true is the next line.
        assert!(
            !argv.iter().any(|a| a == "sbx"),
            "a hop into the sandbox came back: {argv:?}"
        );
        assert!(
            argv.iter().any(|a| a.contains("nsenter")),
            "the write has to land in the box's namespace, not the sandbox's: {argv:?}"
        );
        assert!(
            argv.last()
                .unwrap()
                .contains("mkdir -p '/tmp/skein-drop-b1' && cat > '/tmp/skein-drop-b1/a b.pdf'"),
            "a space in the name must survive quoting: {argv:?}"
        );
        forget_place("thing-x");
        env::remove_var("SKEIN_HOME");
    }

    /// Restart-the-agent-session builds its argv here and spawns it itself, so it goes through the
    /// seam too (SKEIN-764).
    ///
    /// It cannot use `Place::command`: [`restart_agent_session`] wants stdout, stderr and the exit
    /// code kept apart, which `Place::exec` folds together. So it took the argv from
    /// [`crate::place::Place::exec_argv`] and spawned it past both halves of the seam — no
    /// substitution and no refusal — which in a test process is a `kill-session` on the owner's
    /// live fleet. (The headless resume did the same, until it went with the old page's Continue,
    /// SKEIN-1735.)
    ///
    /// **Both directions.** With a stand-in the crossing is answered by it and the call succeeds;
    /// with none it is refused. A test that only checked the refusal would still pass with
    /// `spawning` wired in *instead of* the builder rather than around it.
    ///
    /// **What makes it fail:** taking `place.spawning(..)` back off the call site. The
    /// `catch_unwind` then comes back `Ok` — having run the real command.
    #[test]
    fn restarting_a_box_goes_through_the_seam() {
        let _g = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);
        let root = home.join("fleet");
        env::set_var("SKEIN_FLEET_ROOT", &root);
        // `fleet_liveness` answers nothing at all when no fleet sandbox is configured, and the
        // call below refuses a box it cannot call running — before it ever builds a crossing.
        save_config(&Config {
            fleet_sandbox: "skein-fleet".into(),
            ..Config::default()
        })
        .unwrap();
        // A running box, said the way `place::local_liveness` reads one: a directory under the
        // fleet root with something listening on its `session.sock`. (The anchor half of that
        // function is skipped here — `placed` stamps a generation that is not this boot's — which
        // is what leaves the socket as the answer.)
        fs::create_dir_all(root.join("thing-x")).unwrap();
        let _listening =
            std::os::unix::net::UnixListener::bind(root.join("thing-x").join("session.sock"))
                .unwrap();
        placed("thing-x");
        assert_eq!(
            box_liveness("thing-x"),
            Liveness::Running,
            "the fixture box does not read as running, so the call below reaches no crossing"
        );

        // Answered by the stand-in.
        {
            let _stood_in = crate::place::seam::expecting(&[crate::testutil::crossings::REOPEN]);
            restart_agent_session(&crate::util::Name::new("thing-x").unwrap(), None)
                .expect("the stand-in answered the restart");
        }

        // And refused with none installed.
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let restarted = std::panic::catch_unwind(|| {
            restart_agent_session(&crate::util::Name::new("thing-x").unwrap(), None)
        });
        std::panic::set_hook(hook);
        forget_place("thing-x");
        env::remove_var("SKEIN_HOME");
        env::remove_var("SKEIN_FLEET_ROOT");

        let said = match restarted {
            Ok(outcome) => panic!(
                "restart with no stand-in installed ran the real crossing instead of being \
                 refused: {outcome:?}"
            ),
            Err(e) => e
                .downcast_ref::<String>()
                .cloned()
                .unwrap_or_else(|| "<not a string>".into()),
        };
        assert!(
            said.contains("no stand-in is installed"),
            "restart's refusal has to say what is missing, or it tells a contributor nothing: \
             {said}"
        );
    }

    /// **The Update pane's restart reopens the conversation and sends it nothing** (SKEIN-1071).
    ///
    /// Every crossing [`reopen_agent_session`] makes is recorded through the seam, which is the one
    /// place a fleet-scope command becomes a process, so nothing it runs can go unseen here.
    ///
    /// **What makes it fail:** restarting through a headless resume — the path the design first
    /// named — which runs `--print` with "Yes, please proceed.": the `--print` assertion fails. Dropping the second step, so the session is only killed, fails the
    /// `new-session` one; creating it with `interactive_start` instead of `interactive_resume`
    /// fails the `--continue` one; and ordering the kill after the create fails the order check.
    #[test]
    fn reopening_an_agent_session_kills_it_then_resumes_it_without_a_prompt() {
        let _g = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);
        let root = home.join("fleet");
        env::set_var("SKEIN_FLEET_ROOT", &root);
        save_config(&Config {
            fleet_sandbox: "skein-fleet".into(),
            ..Config::default()
        })
        .unwrap();
        fs::create_dir_all(root.join("thing-x")).unwrap();
        let _listening =
            std::os::unix::net::UnixListener::bind(root.join("thing-x").join("session.sock"))
                .unwrap();
        placed("thing-x");
        assert_eq!(
            box_liveness("thing-x"),
            Liveness::Running,
            "the fixture box does not read as running, so the restart would refuse before crossing"
        );

        let ran = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let outcome = {
            let ran = ran.clone();
            let _stood_in = crate::place::seam::install(Box::new(move |argv: &[String]| {
                ran.lock().unwrap().push(argv.join(" "));
                crate::place::seam::nothing(argv, &[crate::testutil::crossings::REOPEN])
            }));
            reopen_agent_session(&crate::util::Name::new("thing-x").unwrap())
        };
        forget_place("thing-x");
        env::remove_var("SKEIN_HOME");
        env::remove_var("SKEIN_FLEET_ROOT");
        outcome.expect("the stand-in answered both crossings");
        let ran = ran.lock().unwrap().clone();

        // First, because it is the promise the offer makes: "nothing is sent to it".
        for said in &ran {
            assert!(
                !said.contains("--print") && !said.contains("Yes, please proceed."),
                "a prompt was sent to the agent — this is the headless resume, which starts a \
                 turn: {said}"
            );
            assert!(
                !said.contains("attach-session"),
                "nothing attaches here; the session is left for the terminal to find: {said}"
            );
        }
        let killed = ran
            .iter()
            .position(|a| a.contains("kill-session -t skein-agent"));
        let created = ran
            .iter()
            .position(|a| a.contains("new-session -d -s skein-agent"));
        assert!(
            killed.is_some(),
            "the agent's session was never ended: {ran:#?}"
        );
        assert!(
            created.is_some(),
            "the session was ended and never created again, so the box has no agent until \
             somebody opens its terminal: {ran:#?}"
        );
        assert!(
            killed < created,
            "the session has to be ended BEFORE it is created, or the create finds the old one \
             alive and does nothing: {ran:#?}"
        );
        let create = &ran[created.unwrap()];
        assert!(
            create.contains("--continue"),
            "the conversation is not reopened — the create does not carry the resume command: \
             {create}"
        );
    }

    /// **A box with no agent session gets one** (SKEIN-2067): a box just started has only its
    /// shell's, and every restart that reopens the agent comes here right after the start. The kill
    /// is answered by a real tmux with only that session, since what it says is the point.
    ///
    /// What would make it fail: a session tmux cannot find read as a failed kill (nothing is
    /// created, and the box is left without its agent), or any failed kill read as a session
    /// already gone (the second half).
    #[test]
    fn a_box_with_no_agent_session_has_one_opened() {
        struct Server(std::path::PathBuf);
        impl Server {
            fn run(&self, args: &[&str]) -> bool {
                std::process::Command::new("tmux")
                    .arg("-S")
                    .arg(&self.0)
                    .args(["-f", "/dev/null"])
                    .args(args)
                    .status()
                    .is_ok_and(|s| s.success())
            }
        }
        impl Drop for Server {
            fn drop(&mut self) {
                self.run(&["kill-server"]);
            }
        }
        let _g = env_lock();
        let home = tempdir();
        let root = home.join("fleet");
        let mut env = crate::testutil::no_warden();
        env.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &root);
        save_config(&Config {
            fleet_sandbox: "skein-fleet".into(),
            ..Config::default()
        })
        .unwrap();
        fs::create_dir_all(root.join("thing-x")).unwrap();
        let server = Server(root.join("thing-x/session.sock"));
        assert!(
            server.run(&["new-session", "-d", "-s", "skein-shell", "sleep 300"]),
            "no tmux server for the box"
        );
        placed("thing-x");
        let name = crate::util::Name::new("thing-x").unwrap();
        // Reopen the box's agent with the kill answered by `kill`: what came of it, and whether
        // the session was created.
        let reopen = |kill: Vec<String>| {
            let created = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let made = created.clone();
            let _stood_in = crate::place::seam::install(Box::new(move |argv: &[String]| {
                let all = argv.join(" ");
                if all.contains("kill-session -t skein-agent") {
                    return Some(kill.clone());
                }
                if all.contains("new-session -d -s skein-agent") {
                    made.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                crate::place::seam::nothing(argv, &[crate::testutil::crossings::REOPEN])
            }));
            let out = reopen_agent_session(&name);
            (out, created.load(std::sync::atomic::Ordering::SeqCst))
        };
        let words = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        let sock = server.0.display().to_string();
        let real = reopen(words(&[
            "tmux",
            "-S",
            &sock,
            "kill-session",
            "-t",
            "skein-agent",
        ]));
        let failed = reopen(words(&["sh", "-c", "echo 'no server running' >&2; exit 1"]));
        forget_place("thing-x");
        assert_eq!(real, (Ok(()), true), "the box was left without its agent");
        assert_eq!(failed, (Err("no server running".to_string()), false));
    }

    /// A launch that never reached `skein` says which program the shell could not run, and where it
    /// looked — and does not answer for a launch that *did* run.
    ///
    /// **The failure worth checking is not an ENOENT.** It is the day the two resolutions
    /// [`skein_exe`] can produce are collapsed into one sentence: a bare name and an absolute
    /// sibling path both come back from the shell as `not found`, and their cures are opposite — one
    /// is the `$PATH` the server was started with, the other is a build missing half its binaries.
    /// Naming `$PATH` for the second sends the reader to check something that is fine, which is the
    /// mistake `act`'s own not-started test guards in the other direction.
    ///
    /// The `$PATH` arm asserts the sentence still ENDS in `util::spawn_failure`'s, whatever that has
    /// become — the SKEIN-429 rule: one thing said about a program skein could not start, in one
    /// place. Checked against a resolution supplied by hand rather than a real failed launch,
    /// because arranging one means a server with no sibling binary and no `skein` on `$PATH`.
    #[test]
    fn a_launch_that_never_reached_skein_names_the_program_and_where_the_shell_looked() {
        let _env = env_lock();

        let bare = never_ran("web-main", 127, SkeinCli::OnPath)
            .expect("a 127 from the launcher is a launch that never ran");
        assert!(
            bare.starts_with("box web-main was never started: its launch runs under `sh -c`, and"),
            "the reader is not told which box, or what its launch runs under: {bare}"
        );
        assert!(
            bare.ends_with(&crate::util::spawn_failure(
                &Command::new("skein"),
                &std::io::Error::from(std::io::ErrorKind::NotFound)
            )),
            "sandbox has gone back to writing its own version of util's sentence: {bare}"
        );
        // The PATH itself. By the time the reader goes to look, they are looking at their own
        // shell's, which is the one that works — so it cannot be recovered afterwards.
        let path = env::var("PATH").unwrap_or_default();
        assert!(
            !path.is_empty() && bare.contains(&path),
            "the message never says which PATH the launch looked on: {bare}"
        );

        // A sibling that is gone is not a PATH problem, and reporting it as one sends the reader to
        // the wrong file entirely.
        let beside = never_ran("web-main", 127, SkeinCli::Beside("/opt/skein/skein".into()))
            .expect("a 127 is a launch that never ran however `skein` was spelled");
        assert!(
            beside.contains("/opt/skein/skein") && !beside.contains("PATH"),
            "a launch that named an absolute binary was reported as a missing PATH entry: {beside}"
        );

        // 126 is a file the shell FOUND. Saying it was not found sends the reader to install
        // something they already have.
        let denied = never_ran("web-main", 126, SkeinCli::OnPath)
            .expect("126 is the shell declining to execute what it found");
        assert!(
            denied.contains("found") && !denied.contains("os error"),
            "the shell's refusal was dressed up as an error the OS never returned: {denied}"
        );

        // Everything else is `skein start` reporting on itself, and it keeps its own reason.
        for ran in [0, 1, 2, 130, 255] {
            assert_eq!(
                never_ran("web-main", ran, SkeinCli::OnPath),
                None,
                "exit {ran} came from `skein start`, and answering for it hides what it said"
            );
        }
    }

    /// The reason survives the terminal, and does not overwrite the one `skein` wrote for itself.
    ///
    /// Both halves are the bug. `absent_box_reason` reads `starts/<box>.err` and is the only thing a
    /// reconnecting terminal has to go on; when the launch could not run `skein` at all, nothing
    /// wrote that file and the person who had just pressed Launch was told "There is no record of a
    /// start having been attempted" (SKEIN-589). And the reverse, once something outside `skein`
    /// writes there: a generic sentence landing on top of the specific one `skein start` recorded
    /// would replace the answer with a summary of it.
    #[test]
    fn a_launch_that_never_ran_is_recorded_and_leaves_skeins_own_reason_alone() {
        let _env = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);

        let wrote = remember_launch_never_ran("web-main", 127).expect("127 is recorded");
        let kept = crate::fleet::last_start_failure("web-main")
            .expect("the reconnect has something to read");
        assert!(
            kept.contains("web-main") && kept.contains("never started"),
            "what a reconnecting terminal reads does not name the box or say it never started: {kept}"
        );
        assert!(
            wrote.starts_with(&kept[..40]),
            "the sentence handed back is not the one that was kept: {wrote} / {kept}"
        );

        // `skein` ran and said why it failed. Nothing here may stand on top of that.
        crate::fleet::remember_start_failure("web-main", "no registered repo for box web-main");
        assert_eq!(
            remember_launch_never_ran("web-main", 1),
            None,
            "a launch whose `skein` ran was answered for by the layer above it"
        );
        assert_eq!(
            crate::fleet::last_start_failure("web-main").as_deref(),
            Some("no registered repo for box web-main"),
            "the reason `skein start` recorded was overwritten by a generic one"
        );

        env::remove_var("SKEIN_HOME");
    }

    /// **An agent CLI that is missing for a moment is waited for, and the agent still starts**
    /// (SKEIN-1413).
    ///
    /// On 2026-10-31 boxes that started while the sandbox's claude-code was being reinstalled
    /// found no `claude`, printed "not installed" and dropped to bash. This runs the real shell
    /// [`agent_session_shell`] builds, with `claude` absent when it starts and put back three
    /// seconds later — a fake install's window — and a stub `tmux` that records what it is asked.
    ///
    /// **What makes it fail:** setting [`AGENT_CLI_WAIT_SECS`] to 0, or dropping `cli_wait` from
    /// the shell: it then says the CLI is missing at once, exits 1, and no session is created.
    #[test]
    fn an_agent_cli_missing_for_a_few_seconds_is_waited_for_and_the_agent_starts() {
        let _g = env_lock();
        let dir = tempdir();
        env::set_var("SKEIN_HOME", &*dir);
        let root = dir.join("fleet");
        env::set_var("SKEIN_FLEET_ROOT", &root);
        let runtime = resolve_runtime("claude");
        let shell = agent_session_shell(
            &sandbox_itself("thing-x"),
            "thing-x",
            runtime,
            "skein-agent",
            runtime.interactive_start,
            false,
            OnceCreated::Leave,
        );
        env::remove_var("SKEIN_HOME");
        env::remove_var("SKEIN_FLEET_ROOT");
        assert!(
            shell.contains("An install of the agent CLI may be in progress")
                && shell.contains("stop and start the box"),
            "the refusal no longer says an install may be in progress, or how to retry: {shell}"
        );

        let bin = dir.join("bin");
        let home = dir.join("home");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&home).unwrap();
        let script = |path: &Path, body: &str| {
            crate::testutil::write_executable(path, format!("#!/bin/sh\n{body}\n"));
        };
        let asked = dir.join("tmux-asked");
        let made = dir.join("session-made");
        script(
            &bin.join("tmux"),
            &format!(
                "echo \"$*\" >>'{asked}'\ncase \"$1\" in\n  has-session) [ -e '{made}' ] ;;\n  \
                 new-session) : >'{made}' ;;\n  *) exit 0 ;;\nesac",
                asked = asked.display(),
                made = made.display()
            ),
        );
        // The fake install: no `claude` at first, then one, renamed into place whole.
        let back = {
            let bin = bin.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(3));
                let staged = bin.join(".claude.new");
                crate::testutil::write_executable(&staged, "#!/bin/sh\nexit 0\n");
                fs::rename(&staged, bin.join("claude")).unwrap();
            })
        };
        let began = std::time::Instant::now();
        let out = Command::new("bash")
            .arg("-c")
            .arg(&shell)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("HOME", &home)
            .env("SKEIN_FLEET_ROOT", &root)
            .current_dir(&home)
            .output()
            .unwrap();
        back.join().unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        let asked = fs::read_to_string(&asked).unwrap_or_default();
        assert!(
            out.status.success() && asked.contains("new-session -d -s skein-agent"),
            "the agent did not start once its CLI came back. It said:\n{said}\n{}\ntmux was \
             asked:\n{asked}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            began.elapsed() >= Duration::from_secs(3) && said.contains("waiting for claude"),
            "the shell never saw the CLI missing, so this did not test the wait: {said}"
        );
    }

    /// **An agent that exits says so through the shell that ran it, with its exit status, and one
    /// that is running is on record as started** (SKEIN-1678).
    ///
    /// The real shell [`agent_session_shell`] builds, run with a stub `tmux` whose `new-session`
    /// runs the command it is given the way tmux does, through `sh -c`, and a stub `claude`. The
    /// two helpers are the plugin's own bytes, installed where the guard looks for them, and the
    /// store is found the way a box finds it, through the checkout's `.claude/skein` link.
    ///
    /// **What makes it fail:** the guard embedded double-quoted again (`{command:?}` in the
    /// shell: the attach shell expands `$?` and `$skein_rc` itself, so the status written is the
    /// attach shell's and the record says 0, or nothing); `skein_launch exited` dropped from
    /// [`guarded_agent_command`] (the record still says `started` after the agent is gone);
    /// `skein_launch started` dropped (nothing is on record while the agent runs);
    /// `box-launch.sh` writing under another name than `<box>.agent.json`; its `started` record not
    /// saying, by name and 0/1, whether the agent's environment sets `CLAUDE_CODE_SANDBOXED` and
    /// `CLAUDE_CODE_IGNORE_PERSISTED_TRUST` (SKEIN-1705), or saying anything else of that
    /// environment; or its lock taken in a fixed `/tmp` rather than `$TMPDIR`, which leaves it on
    /// the machine (SKEIN-1710).
    #[test]
    fn an_agent_that_exits_is_recorded_by_the_shell_that_ran_it() {
        let _g = env_lock();
        let dir = tempdir();
        // Where `box_shell` points the script's world: its fleet root and its checkout.
        let fleet = dir.join(".box-script/fleet");
        let project = dir.join(".box-script/project");
        env::set_var("SKEIN_HOME", &*dir);
        env::set_var("SKEIN_FLEET_ROOT", &fleet);
        let runtime = resolve_runtime("claude");
        let shell = agent_session_shell(
            &sandbox_itself("thing-x"),
            "thing-x",
            runtime,
            "skein-agent",
            runtime.interactive_start,
            false,
            OnceCreated::Leave,
        );
        env::remove_var("SKEIN_HOME");
        env::remove_var("SKEIN_FLEET_ROOT");

        let script = |path: &Path, body: &str| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            crate::testutil::write_executable(path, body);
        };
        // The two helpers the guard runs, and no more of the plugin.
        let probe = fleet.join(".skein/plugin-turn-state/probe");
        script(&probe.join("box-launch.sh"), crate::probes::PROBE_LAUNCH_SH);
        script(&probe.join("box-self.sh"), crate::probes::BOX_SELF_SH);
        let store = dir.join("store");
        fs::create_dir_all(store.join("skein")).unwrap();
        fs::create_dir_all(project.join(".claude")).unwrap();
        std::os::unix::fs::symlink(store.join("skein"), project.join(".claude/skein")).unwrap();
        // The box's own reports, which the launcher makes (SKEIN-1896).
        let record = fleet.join(".skein/reports/thing-x/agent.json");
        fs::create_dir_all(record.parent().unwrap()).unwrap();

        let bin = dir.join("bin");
        let made = dir.join("session-made");
        let during = dir.join("record-while-running");
        script(
            &bin.join("tmux"),
            &format!(
                "#!/bin/sh\ncase \"$1\" in\n  has-session) [ -e '{made}' ] ;;\n  \
                 new-session) : >'{made}'; for last; do :; done; sh -c \"$last\" </dev/null ;;\n  \
                 *) exit 0 ;;\nesac\n",
                made = made.display()
            ),
        );
        // Nothing written reads as null, and every line below is checked before the test fails.
        let read = |path: &Path| -> serde_json::Value {
            fs::read_to_string(path)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or(serde_json::Value::Null)
        };
        let mut wrong: Vec<String> = Vec::new();
        // The agent's environment: one of the two trust variables set in each run, and a value
        // that must never be written anywhere in the record.
        for (code, sandboxed, ignore) in [(3, Some("1"), None), (0, Some("0"), Some("1"))] {
            let _ = fs::remove_file(&made);
            let _ = fs::remove_file(&record);
            let _ = fs::remove_file(&during);
            // The agent: it copies what is on record about it while it runs, then exits.
            script(
                &bin.join("claude"),
                &format!(
                    "#!/bin/sh\ncat '{}' >'{}' 2>/dev/null\nexit {code}\n",
                    record.display(),
                    during.display()
                ),
            );
            let mut run = box_shell(&dir);
            run.arg("-c")
                .arg(&shell)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("SKEIN_BOX", "thing-x")
                .env("SKEIN_NOT_FOR_THE_RECORD", "hunter2-value");
            for (name, value) in [
                ("CLAUDE_CODE_SANDBOXED", sandboxed),
                ("CLAUDE_CODE_IGNORE_PERSISTED_TRUST", ignore),
            ] {
                match value {
                    Some(v) => run.env(name, v),
                    None => run.env_remove(name),
                };
            }
            let out = run.output().unwrap();
            let said = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(made.exists(), "no agent session was made:\n{said}");
            let running = read(&during);
            if (
                running["event"].as_str(),
                running["code"].is_null(),
                running["box"].as_str(),
                running["agent"].as_str(),
            ) != (Some("started"), true, Some("thing-x"), Some("claude"))
            {
                wrong.push(format!(
                    "while the agent that exits {code} ran, the record was: {running}"
                ));
            }
            let flag = |v: Option<&str>| i64::from(v == Some("1"));
            let said_env = serde_json::json!({
                "CLAUDE_CODE_SANDBOXED": flag(sandboxed),
                "CLAUDE_CODE_IGNORE_PERSISTED_TRUST": flag(ignore),
            });
            if running["env"] != said_env || running.to_string().contains("hunter2") {
                wrong.push(format!(
                    "the started record should say the environment as {said_env}, and only \
                     that, and said: {running}"
                ));
            }
            let after = read(&record);
            if (
                after["event"].as_str(),
                after["code"].as_i64(),
                after["box"].as_str(),
                after["agent"].as_str(),
                after["from"].as_str(),
            ) != (
                Some("exited"),
                Some(code),
                Some("thing-x"),
                Some("claude"),
                Some("launch"),
            ) {
                wrong.push(format!(
                    "once the agent exited {code}, the record was: {after}"
                ));
            }
            // And the shell it leaves is as it was: kept, with the reason, only for a failure.
            if said.contains("claude could not start") != (code != 0) {
                wrong.push(format!("an exit of {code} left the wrong shell behind"));
            }
            if !wrong.is_empty() {
                wrong.push(format!("the shell said:\n{said}"));
            }
        }
        // The record's lock is taken in the temp directory `box_shell` gives the script, so the
        // run leaves nothing on the machine's /tmp (SKEIN-1710).
        let lock = dir.join(".box-script/tmp/skein-launch.thing-x.lock");
        if !lock.exists() {
            wrong.push(format!(
                "the launch record's lock was not taken in the test's own temp directory, {}",
                lock.display()
            ));
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// **An agent CLI never found is said into the launch record, naming what was looked for**
    /// (SKEIN-1685).
    ///
    /// The real shell [`agent_session_shell`] builds, for the attach and for the reopen, run with
    /// no `claude` anywhere on PATH, a stub `tmux` that records what it is asked, and a stub
    /// `sleep` that returns at once, so the shell's whole wait of [`AGENT_CLI_WAIT_SECS`] polls
    /// runs in no time. The two helpers are the plugin's own bytes, where the shell looks for them,
    /// and the store is found the way a box finds it.
    ///
    /// **What makes it fail:** `{missing}` dropped from the shell's no-CLI branch (no record);
    /// [`crate::runtime::agent_cli_missing_note`] naming another event, or not the executable or
    /// the wait (the record is refused by `box-launch.sh`, or says the wrong thing); or the
    /// `missing` case dropped from `box-launch.sh`.
    #[test]
    fn an_agent_cli_never_found_is_recorded_by_the_attach_shell() {
        let _g = env_lock();
        let dir = tempdir();
        let fleet = dir.join(".box-script/fleet");
        let project = dir.join(".box-script/project");
        env::set_var("SKEIN_HOME", &*dir);
        env::set_var("SKEIN_FLEET_ROOT", &fleet);
        let runtime = resolve_runtime("claude");
        let shells: Vec<(OnceCreated, String)> = [OnceCreated::Leave, OnceCreated::Attach]
            .into_iter()
            .map(|then| {
                let shell = agent_session_shell(
                    &sandbox_itself("thing-x"),
                    "thing-x",
                    runtime,
                    "skein-agent",
                    runtime.interactive_start,
                    false,
                    then,
                );
                (then, shell)
            })
            .collect();
        env::remove_var("SKEIN_HOME");
        env::remove_var("SKEIN_FLEET_ROOT");

        let script = |path: &Path, body: &str| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            crate::testutil::write_executable(path, body);
        };
        let probe = fleet.join(".skein/plugin-turn-state/probe");
        script(&probe.join("box-launch.sh"), crate::probes::PROBE_LAUNCH_SH);
        script(&probe.join("box-self.sh"), crate::probes::BOX_SELF_SH);
        let store = dir.join("store");
        fs::create_dir_all(store.join("skein")).unwrap();
        fs::create_dir_all(project.join(".claude")).unwrap();
        std::os::unix::fs::symlink(store.join("skein"), project.join(".claude/skein")).unwrap();
        // The box's own reports, which the launcher makes (SKEIN-1896).
        let record = fleet.join(".skein/reports/thing-x/agent.json");
        fs::create_dir_all(record.parent().unwrap()).unwrap();

        let bin = dir.join("bin");
        let asked = dir.join("tmux-asked");
        script(
            &bin.join("tmux"),
            &format!("#!/bin/sh\necho \"$*\" >>'{}'\nexit 0\n", asked.display()),
        );
        script(&bin.join("sleep"), "#!/bin/sh\nexit 0\n");
        let path = format!("{}:/usr/bin:/bin", bin.display());
        // Looked for the way `command -v` would, without starting a shell outside `box_shell`.
        let found: Vec<PathBuf> = path
            .split(':')
            .map(|d| Path::new(d).join("claude"))
            .filter(|c| c.exists())
            .collect();
        assert!(
            found.is_empty(),
            "this machine has a claude on {path}, so the shell would find one and this tests \
             nothing: {found:?}"
        );

        let mut wrong: Vec<String> = Vec::new();
        for (then, shell) in &shells {
            let _ = fs::remove_file(&record);
            let _ = fs::remove_file(&asked);
            let out = box_shell(&dir)
                .arg("-c")
                .arg(shell)
                .env("PATH", &path)
                .env("SKEIN_BOX", "thing-x")
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            let said = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let v: serde_json::Value = fs::read_to_string(&record)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or(serde_json::Value::Null);
            if (
                v["box"].as_str(),
                v["from"].as_str(),
                v["agent"].as_str(),
                v["event"].as_str(),
                v["code"].is_null(),
                v["cli"].as_str(),
                v["waited"].as_u64(),
            ) != (
                Some("thing-x"),
                Some("launch"),
                Some("claude"),
                Some("missing"),
                true,
                Some("claude"),
                Some(u64::from(AGENT_CLI_WAIT_SECS)),
            ) {
                wrong.push(format!("{then:?}: the record was {v}"));
            }
            // And the shell is as it was: it said so, and made no session.
            let asked = fs::read_to_string(&asked).unwrap_or_default();
            if !said.contains("claude is not on this box") || asked.contains("new-session") {
                wrong.push(format!(
                    "{then:?}: the shell changed. It said:\n{said}\ntmux was asked:\n{asked}"
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// What Claude Code does with a prompt it takes, in `sh`: skein's own hook on it. `$1` is the
    /// prompt.
    fn takes_a_prompt() -> String {
        format!(
            "skein_takes() {{ jq -n --arg p \"$1\" '{{prompt: $p}}' | bash '{}/src/probe/box-status.sh' working; }}",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    /// Whether this machine has what the hook reads a prompt with, as every box does.
    fn reads_a_prompt() -> bool {
        Command::new("sh")
            .args(["-c", "command -v jq && command -v sha256sum"])
            .output()
            .is_ok_and(|out| out.status.success())
    }

    /// **A first task is the first agent session's prompt, exactly as typed, and no later
    /// session's** (SKEIN-1675).
    ///
    /// Runs the real shell [`agent_session_shell`] builds, with a stub `tmux` that runs the
    /// command it is given under `sh -c`, as tmux does, and a stub `claude` that writes down its
    /// argv. The task carries what a shell would act on: a command substitution, a backquote,
    /// both quotes, a newline, a leading `-`, and skein's own placeholders.
    ///
    /// Planted and watched to fail it, one at a time: `agent_session_shell` quoting the command
    /// for `new-session` as `{command:?}` again (the substitution runs and the newline arrives as
    /// `\n`); the task put in without `sh_quote` (the shell splits it); `interactive_first_task`
    /// without its `--` (the task is not after one); and `first_task_command` not checking its
    /// marker (the second session opens on it too). The hook reading the prompt as anything but the
    /// words typed fails it the same way.
    #[test]
    fn a_first_task_is_the_first_sessions_prompt_as_typed_and_no_later_ones() {
        if !reads_a_prompt() {
            return crate::testutil::skip(
                "no jq or sha256sum for the prompt hook to read a prompt with",
            );
        }
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &*dir);
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let bin = dir.join("bin");
        let home = dir.join("home");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&home).unwrap();
        let script = |path: &Path, body: &str| {
            crate::testutil::write_executable(path, format!("#!/bin/sh\n{body}\n"));
        };
        let argv = dir.join("claude-argv");
        script(
            &bin.join("tmux"),
            "case \"$1\" in\n  has-session) exit 1 ;;\n  new-session) sh -c \"$5\" ;;\n  *) exit 0 ;;\nesac",
        );
        script(
            &bin.join("claude"),
            &format!(
                "printf '%s\\0' \"$@\" >'{}'\nfor last; do :; done\n{}\nskein_takes \"$last\"",
                argv.display(),
                takes_a_prompt()
            ),
        );
        let run = |shell: &str| {
            let _ = fs::remove_file(&argv);
            let out = crate::testutil::box_shell(&dir)
                .arg("-c")
                .arg(shell)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("HOME", &home)
                .current_dir(&home)
                .output()
                .unwrap();
            let said = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let args: Vec<String> = fs::read(&argv)
                .unwrap_or_else(|_| panic!("claude was never started. The shell said:\n{said}"))
                .split(|b| *b == 0)
                .filter(|a| !a.is_empty())
                .map(|a| String::from_utf8_lossy(a).into_owned())
                .collect();
            args
        };
        let runtime = resolve_runtime("claude");
        let shell = || {
            agent_session_shell(
                &sandbox_itself("thing-x"),
                "thing-x",
                runtime,
                "skein-agent",
                runtime.interactive_resume,
                false,
                OnceCreated::Leave,
            )
        };

        let typed =
            "- fix the \"$(touch pwned)\" bug in `touch pwned2`,\nit's {box} and {plugin} \\n";
        give_first_task("thing-x", &format!("\n {typed} \n")).unwrap();
        let first = run(&shell());
        assert_eq!(
            first.last().map(String::as_str),
            Some(typed),
            "the first session did not open on the task as typed: {first:?}"
        );
        assert_eq!(
            first.get(first.len() - 2).map(String::as_str),
            Some("--"),
            "the task is not after `--`, so a task starting with `-` is read as an option: {first:?}"
        );
        assert!(
            !home.join("pwned").exists() && !home.join("pwned2").exists(),
            "a shell ran what the task said"
        );
        assert!(
            !first.iter().any(|a| a == "--continue"),
            "a new box's first session continued something: {first:?}"
        );

        let later = run(&shell());
        assert!(
            !later.iter().any(|a| a.contains("fix the")),
            "a later session opened on the first task again: {later:?}"
        );
    }

    /// **The longest first task there can be reaches its agent, whatever it is written in**
    /// (SKEIN-2164): at the first start, at one that puts it to the conversation there is, and when it
    /// is given up on, where the person is told it. One byte more is refused.
    ///
    /// Runs the real shell against a `tmux` that refuses a command as long as the real one does, and
    /// names a box as long as a name can be. Characters of three and of four bytes, and quotes, each
    /// of which a shell needs four bytes for.
    ///
    /// What would make it fail: the task in the command more than once, or its limit counted in
    /// characters or without what quoting adds.
    #[test]
    fn the_longest_first_task_is_not_too_long_for_tmux() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &*dir);
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        // What tmux 3.6 takes: 16,384 bytes with its header, each argument and its end.
        crate::testutil::write_executable(
            bin.join("tmux"),
            "#!/bin/bash\nLC_ALL=C\ncase \"$1\" in\n  has-session) exit 1 ;;\n  new-session)\n    \
             n=0; for a; do n=$((n + ${#a} + 1)); done\n    \
             [ $n -le 16364 ] || { echo 'command too long' >&2; exit 1; }\n    \
             exec sh -c \"$5\" ;;\nesac\n",
        );
        crate::testutil::write_executable(
            bin.join("claude"),
            format!(
                "#!/bin/sh\nfor last; do :; done\nprintf %s \"$last\" >'{}'\n",
                dir.join("given").display()
            ),
        );
        let name = format!("thing-{}", "x".repeat(50));
        let runtime = resolve_runtime("claude");
        for one in ["中", "🙂", "'", "a"] {
            let home = dir.join(format!("home-{}", one.len() + usize::from(one == "'")));
            fs::create_dir_all(&home).unwrap();
            let task = one.repeat(FIRST_TASK_MAX_BYTES / first_task_bytes(one));
            assert!(first_task_fits(&format!("{task}{one}")).is_err(), "{one}");
            give_first_task(&name, &task).unwrap();
            for start in 0..=FIRST_TASK_GIVEN {
                let _ = fs::remove_file(dir.join("given"));
                let shell = agent_session_shell(
                    &sandbox_itself(&name),
                    &name,
                    runtime,
                    "skein-agent",
                    runtime.interactive_resume,
                    false,
                    OnceCreated::Leave,
                );
                let out = crate::testutil::box_shell(&dir)
                    .arg("-c")
                    .arg(shell)
                    .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                    .env("HOME", &home)
                    .current_dir(&home)
                    .output()
                    .unwrap();
                let said = String::from_utf8_lossy(&out.stdout).into_owned();
                let given = fs::read_to_string(dir.join("given")).unwrap_or_else(|_| {
                    panic!(
                        "{one}, start {start}: the agent never started: {}",
                        String::from_utf8_lossy(&out.stderr)
                    )
                });
                match start < FIRST_TASK_GIVEN {
                    true => assert!(given == task, "{one}, start {start}: another prompt"),
                    false => assert!(
                        said.contains(&format!("send it yourself: {task}\n")),
                        "{one}: the task given up on is not said"
                    ),
                }
            }
        }
    }

    /// **A refused box name or runtime says what to do next** (SKEIN-752): the name's grammar and
    /// `skein ls`, and the runtimes there are.
    ///
    /// What fails it: either going back to the bare "invalid box name" or "unsupported runtime"
    /// each once was.
    #[test]
    fn a_refused_box_name_or_runtime_names_the_next_step() {
        let _g = env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        // A bad name is refused where it is minted, in the words every guard before it used.
        let bad = crate::util::Name::checked("../etc").unwrap_err();
        assert!(
            bad.contains("may not begin with") && bad.contains("The rail lists the boxes"),
            "{bad}"
        );
        let runtime =
            restart_agent_session(&crate::util::Name::new("acme-main").unwrap(), Some("nope"))
                .unwrap_err();
        assert!(
            runtime.contains("unsupported runtime \"nope\"; available: ")
                && runtime.contains("claude"),
            "{runtime}"
        );
    }

    /// **A first task survives a first session that never started the agent** (SKEIN-1694).
    ///
    /// Runs the real shell [`agent_session_shell`] builds four times on one box home, with a stub
    /// `tmux` that runs the command it is given and a stub `sleep` so the CLI wait is instant: first
    /// with no `claude` on `PATH` (the shell drops out, as a box whose CLI is missing does), then with
    /// a stub `claude` that fails at once (SKEIN-2082), then with one that takes the task, twice. The
    /// third start opens on the task, exactly once, after it found no conversation to put it to; the
    /// fourth does not.
    ///
    /// Planted and watched to fail it, one at a time: `pending_first_task` removing the file as it
    /// reads it, as it did before (the second start opens idle); `task_kept` empty (nothing in the
    /// box says the task is kept).
    #[test]
    fn a_first_task_is_kept_until_an_agent_starts_with_it() {
        if !reads_a_prompt() {
            return crate::testutil::skip(
                "no jq or sha256sum for the prompt hook to read a prompt with",
            );
        }
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &*dir);
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let bin = dir.join("bin");
        let home = dir.join("home");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&home).unwrap();
        let script = |path: &Path, body: &str| {
            crate::testutil::write_executable(path, format!("#!/bin/sh\n{body}\n"));
        };
        script(
            &bin.join("tmux"),
            "case \"$1\" in\n  has-session) exit 1 ;;\n  new-session) sh -c \"$5\" ;;\n  *) exit 0 ;;\nesac",
        );
        script(
            &bin.join("sleep"),
            &format!("[ \"$1\" != {FIRST_TASK_TAKES_SECS} ] || exec /bin/sleep 2"),
        );
        let argv = dir.join("claude-argv");
        let run = |shell: &str| {
            let out = crate::testutil::box_shell(&dir)
                .arg("-c")
                .arg(shell)
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("HOME", &home)
                .current_dir(&home)
                .output()
                .unwrap();
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        };
        // Every start of the stub since the last look, one line each, its arguments between bars.
        let starts = || -> Vec<String> {
            let all = fs::read_to_string(&argv).unwrap_or_default();
            let _ = fs::remove_file(&argv);
            all.lines().map(str::to_string).collect()
        };
        let runtime = resolve_runtime("claude");
        let shell = || {
            agent_session_shell(
                &sandbox_itself("thing-x"),
                "thing-x",
                runtime,
                "skein-agent",
                runtime.interactive_resume,
                false,
                OnceCreated::Leave,
            )
        };
        give_first_task("thing-x", "fix the login bug").unwrap();

        let said = run(&shell());
        assert!(
            said.contains("is not on this box") && starts().is_empty(),
            "the first shell was meant to find no claude, so this tested nothing: {said}"
        );
        assert!(
            said.contains("has not reached claude yet. It is kept"),
            "a box whose first task was not given does not say it is kept: {said}"
        );

        // `then` is what a start that has a conversation, or needs none, goes on to do.
        let claude = |then: &str| {
            script(
                &bin.join("claude"),
                &format!(
                    "printf '|%s' \"$@\" >>'{0}'; echo '|' >>'{0}'\nfor last; do\n\
                     [ \"$last\" != --continue ] || exit 1\ndone\n{1}\n{then}",
                    argv.display(),
                    takes_a_prompt()
                ),
            );
        };
        claude("exit 3");
        let said = run(&shell());
        let first = starts();
        assert!(
            first.len() == 1
                && first[0].ends_with("|--|fix the login bug|")
                && said.contains("could not start"),
            "the agent was meant to fail at once on the task, so this tested nothing: {first:?}\n{said}"
        );
        assert!(
            said.contains("has not reached claude yet. It is kept"),
            "a box whose agent failed at once does not say its first task is kept: {said}"
        );

        claude("skein_takes \"$last\"");
        let said = run(&shell());
        let second = starts();
        assert!(
            second.len() == 2
                && second[0].contains("|--continue|--|fix the login bug|")
                && !second[1].contains("--continue")
                && second[1].ends_with("|--|fix the login bug|"),
            "the start after one whose agent failed did not open on the first task: \
             {second:?}; the shell said:\n{said}"
        );

        let said = run(&shell());
        let third = starts();
        assert!(
            !third.is_empty() && !third.iter().any(|a| a.contains("fix the login bug")),
            "a start after the task was taken opened on it again, or never started: {third:?}\n{said}"
        );
    }

    /// A box's home for [`first_task_command`] alone, and its sessions: `agent` is what an agent
    /// started on the task does, in `sh`, with the task in `$task` and `skein_takes` to take a prompt.
    struct TaskBox {
        dir: crate::testutil::TempDir,
        task: &'static str,
    }

    impl TaskBox {
        fn new() -> TaskBox {
            let dir = tempdir();
            fs::create_dir_all(dir.join("bin")).unwrap();
            fs::create_dir_all(dir.join("home")).unwrap();
            // The wait after which a start counts, over once `over` is there.
            crate::testutil::write_executable(
                dir.join("bin/sleep"),
                format!(
                    "#!/bin/sh\ni=0; until [ -e '{0}/over' ] || [ $i = 500 ]; do /bin/sleep 0.02; \
                     i=$((i + 1)); done\n: >'{0}/waited'\n",
                    dir.display()
                ),
            );
            TaskBox {
                dir,
                task: "fix it, \"all\" of it",
            }
        }

        /// One start: it says `first`, `again`, `kept`, `given up` or `later` as it does each.
        fn session(&self, agent: &str) -> Command {
            let on = |word: &str| {
                format!(
                    "echo {word}; (task={}; {}; {agent})",
                    sh_quote(self.task),
                    takes_a_prompt()
                )
            };
            let command = first_task_command(
                self.task,
                &FirstTask {
                    first: on("first"),
                    again: on("again"),
                    otherwise: "echo later".into(),
                    kept: "echo kept".into(),
                    given_up: "echo given up".into(),
                },
            );
            // `exec`, so the session's shell is the child a test kills.
            let mut sh = crate::testutil::box_shell(&self.dir);
            sh.args(["-c", "exec sh -c \"$1\"", "session", &command])
                .env(
                    "PATH",
                    format!("{}:/usr/bin:/bin", self.dir.join("bin").display()),
                )
                .env("HOME", self.dir.join("home"))
                .current_dir(&*self.dir);
            sh
        }

        fn says(&self, agent: &str) -> String {
            let _ = fs::remove_file(self.dir.join("over"));
            let out = self.session(agent).output().unwrap();
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .replace('\n', ", ")
        }

        fn until(&self, file: &str) {
            let from = std::time::Instant::now();
            while !self.dir.join(file).exists() {
                assert!(from.elapsed().as_secs() < 10, "no agent was started on the task, or it did not get as far: there is no {file}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        /// A start whose session is killed, as no shell can act on, once its agent has made `up`.
        /// Its agent outlives it, and would hold this test's output open.
        fn killed(&self, agent: &str, after: &str) {
            for file in ["up", "over", "waited"] {
                let _ = fs::remove_file(self.dir.join(file));
            }
            let mut session = self
                .session(&format!("{agent}; : >up; exec /bin/sleep 3"))
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            self.until("up");
            if after == "a while" {
                fs::write(self.dir.join("over"), "").unwrap();
                self.until("waited");
                std::thread::sleep(Duration::from_millis(200));
            }
            session.kill().unwrap();
            session.wait().unwrap();
        }
    }

    /// **A first task goes to the next start until the agent said it took it, and to none after**
    /// (SKEIN-2130), whenever the session was killed. What the agent says is skein's own prompt hook,
    /// run on the prompt as Claude Code runs it.
    ///
    /// What would make it fail: the task counted as given by the time an agent has had it (the start
    /// after a kill at once is given it twice, the one after a while at a sign-in screen never); any
    /// prompt taken for the task (what the person typed first loses it).
    #[test]
    fn a_first_task_is_given_until_its_agent_says_it_took_it() {
        if !reads_a_prompt() {
            return crate::testutil::skip(
                "no jq or sha256sum for the prompt hook to read a prompt with",
            );
        }
        let taken = "skein_takes \"$task\"";

        let thing = TaskBox::new();
        thing.killed(taken, "at once");
        assert_eq!(thing.says(taken), "later", "a task taken was given again");

        let thing = TaskBox::new();
        thing.killed(":", "at once");
        thing.killed("skein_takes 'look at the README'", "at once");
        thing.killed(":", "a while");
        assert_eq!(
            thing.says(taken),
            "again",
            "a task no agent took was not given to the next"
        );
        assert_eq!(thing.says(taken), "later", "a task taken was given again");

        // It took the task and failed at once: it is not to do it twice.
        let thing = TaskBox::new();
        assert_eq!(thing.says(&format!("{taken}; exit 3")), "first");
        assert_eq!(thing.says(taken), "later");
    }

    /// **An agent that never says it took its first task is given it [`FIRST_TASK_GIVEN`] times, and
    /// then the person is told** (SKEIN-2130). A start whose agent failed at once is not one of them.
    ///
    /// What would make it fail: no end to it; a start that failed at once counted; the start after a
    /// failed one not opening a new conversation when there is none to go on with; it said again at
    /// every start.
    #[test]
    fn a_first_task_no_agent_says_it_took_is_not_given_for_ever() {
        let thing = TaskBox::new();
        assert_eq!(thing.says("exit 3"), "first, kept");
        assert_eq!(thing.says("exit 3"), "again, first, kept");
        assert_eq!(thing.says(":"), "again");
        thing.killed(":", "a while");
        assert_eq!(thing.says("exit 3"), "again, first, kept");
        assert_eq!(thing.says(":"), "again");
        assert_eq!(thing.says(":"), "given up, later");
        assert_eq!(thing.says(":"), "later");
    }

    /// **The add dialog's field takes nothing the server refuses**: as many characters as the page's
    /// bundle gives the first-task field, asked of the bundle in node, are never more bytes than
    /// `FIRST_TASK_MAX_BYTES`, at the four that the longest character and a quote each are.
    ///
    /// What would make it fail: `ADD_REPO_FIRST_TASK_MAX` raised, or `FIRST_TASK_MAX_BYTES` lowered,
    /// alone.
    #[test]
    fn the_add_dialog_takes_no_first_task_the_server_refuses() {
        let Some(page) = crate::cockpit::bundle_says("ADD_REPO_FIRST_TASK_MAX") else {
            crate::testutil::skip("no node on this machine to run the cockpit bundle");
            return;
        };
        assert_eq!(
            page.parse().ok().map(|chars: usize| chars * 4),
            Some(FIRST_TASK_MAX_BYTES),
            "the add dialog's first-task field stops at a length the server does not"
        );
    }
}

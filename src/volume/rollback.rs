//! `skein migrate rollback <fleet-id>`: run on the fleet a move arrived at, it sets aside the work
//! done here since the move and gives the volume back to the fleet the move came from.
//!
//! **What changed since cutover** is read against the record `receive` leaves in the restored
//! fleet, `fleet/.skein/arrived.json`: for each box, a digest of its checkout's refs, stash log and
//! worktree heads, and for each repo, a digest of its store. Both are read off the files, never by
//! running git, which reads a config a box can write. A box or store whose digest differs now, or
//! a box the record does not name, changed. Only what a backup carries is digested, so a
//! credential a restore left behind does not read as a change. A box with files changed since and
//! not committed changed too ([`super::uncommitted`]), and how many each has is said before the
//! work is set aside.
//!
//! **The work goes aside in the format `send` writes**, through the same [`write_bundle`], so
//! `skein migrate receive` restores it and there is no second format. It is written on the volume,
//! under `rollback/`, which is where the fleet the volume goes back to reads.
//!
//! **The target is stopped first** (SKEIN-1936), as the design's rollback says: [`quiesce`] waits
//! for the running boxes to be idle, or with `--now` does not wait, then refuses box starts here
//! and stops what runs, with the stop a repo's move stops its boxes with. A box still running
//! could otherwise write after its work was read and before the volume went back, and that work
//! would be in neither place.
//!
//! **Each box's journal goes back on the volume** ([`file_runs`]): the one a box wrote here is in
//! this fleet's reports, which nobody reads once the volume is another fleet's.
//!
//! **Safe to kill and run again.** The bundle is written beside its name and renamed into it, so a
//! kill leaves nothing under the name and the rerun writes it again. Beside it is the reading it
//! was written from; a rerun that reads the fleet differently writes it again, and the fleet is
//! read once more just before the flip, so a write after the reading is set aside or refused,
//! never lost. The volume is given back only after that, by the same flip as any claim, so a fleet
//! that has given it back has set its work aside first, and a rerun after the flip finds the flip
//! done. A kill during the stop leaves starts held, and the rerun stops what is left.

use super::bundle::{set_mtime, DockerNote, LeftOut};
use super::plan::never_moves;
use super::send::{
    box_caches, of_the_work, real_dir, sorted_names, tar_path, write_bundle, Root, Unit,
};
use super::uncommitted::{since, Since, Uncommitted};
use crate::config::skein_home;
use crate::fence::{self, FlipError, Owner};
use crate::fleet::idle::Idle;
use crate::util::{fleet_root, write_atomic, Sha256};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Inside a restored fleet's `.skein`: what it held when it arrived.
const ARRIVED: &str = "arrived.json";
/// On the volume: the bundles rollbacks set aside.
const ROLLBACK_DIR: &str = "rollback";

/// A fleet's work as digests: per box, its checkout's refs and stashes; per repo, its store.
#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
pub(super) struct Stock {
    boxes: BTreeMap<String, String>,
    stores: BTreeMap<String, String>,
    /// The boxes with files changed since a move arrived and not committed. Only a rollback's
    /// reading holds any ([`stock_since`]): an arrival is what it compares with.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    uncommitted: BTreeMap<String, Uncommitted>,
}

/// Feed one file to `hash`: its name, then its bytes, each with its length, or a mark that it is
/// absent, so no two different sets of files can feed the same bytes.
fn feed(hash: &mut Sha256, rel: &[u8], body: Option<&[u8]>) {
    hash.update(&(rel.len() as u64).to_be_bytes());
    hash.update(rel);
    match body {
        Some(body) => {
            hash.update(&[1]);
            hash.update(&(body.len() as u64).to_be_bytes());
            hash.update(body);
        }
        None => hash.update(&[0]),
    }
}

/// Feed everything under `dir`, in name order, leaving out what `skip` names.
fn feed_tree(hash: &mut Sha256, dir: &Path, rel: &[u8], skip: &dyn Fn(&OsStr, &Path) -> bool) {
    for name in sorted_names(dir).unwrap_or_default() {
        if skip(&name, dir) {
            continue;
        }
        let path = dir.join(&name);
        let mut child = rel.to_vec();
        child.push(b'/');
        child.extend_from_slice(name.as_bytes());
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => {
                feed(hash, &child, Some(b"dir"));
                feed_tree(hash, &path, &child, skip);
            }
            Ok(meta) if meta.is_file() => {
                feed(hash, &child, Some(&fs::read(&path).unwrap_or_default()))
            }
            Ok(meta) if meta.file_type().is_symlink() => {
                let target = fs::read_link(&path).unwrap_or_default();
                feed(hash, &child, Some(target.as_os_str().as_bytes()));
            }
            _ => {}
        }
    }
}

/// A checkout's refs, stash log and worktree heads, as one digest.
fn git_digest(git: &Path) -> String {
    let mut hash = Sha256::new();
    for rel in ["HEAD", "packed-refs", "logs/refs/stash"] {
        feed(
            &mut hash,
            rel.as_bytes(),
            fs::read(git.join(rel)).ok().as_deref(),
        );
    }
    feed_tree(&mut hash, &git.join("refs"), b"refs", &|_, _| false);
    for name in sorted_names(&git.join("worktrees")).unwrap_or_default() {
        let mut rel = b"worktrees/".to_vec();
        rel.extend_from_slice(name.as_bytes());
        rel.extend_from_slice(b"/HEAD");
        let head = fs::read(git.join("worktrees").join(&name).join("HEAD")).ok();
        feed(&mut hash, &rel, head.as_deref());
    }
    super::bundle::hex(&hash.finish())
}

/// The work of the fleet at `fleet` and the volume at `home`, as [`Stock`].
pub(super) fn take_stock(fleet: &Path, home: &Path) -> Stock {
    let mut stock = Stock::default();
    for name in sorted_names(fleet).unwrap_or_default() {
        let Some(text) = name.to_str().filter(|t| !t.starts_with('.')) else {
            continue;
        };
        let git = fleet.join(&name).join("tree/.git");
        if real_dir(&git) {
            stock.boxes.insert(text.to_string(), git_digest(&git));
        }
    }
    let repos = crate::state::home::repos_dir(home);
    for name in sorted_names(&repos).unwrap_or_default() {
        let store = repos.join(&name).join("store");
        if let (Some(id), true) = (name.to_str(), real_dir(&store)) {
            let mut hash = Sha256::new();
            feed_tree(&mut hash, &store, b"store", &|name, parent| {
                never_moves(name, parent)
            });
            stock
                .stores
                .insert(id.to_string(), super::bundle::hex(&hash.finish()));
        }
    }
    stock
}

/// [`take_stock`], with each box's files changed after the move recorded at `record` arrived and
/// not committed.
fn stock_since(fleet: &Path, home: &Path, record: &Path) -> Result<Stock, String> {
    let arrived = Since::of(record)?;
    let mut stock = take_stock(fleet, home);
    for name in stock.boxes.keys() {
        if let Some(found) = since(&fleet.join(name), &arrived) {
            stock.uncommitted.insert(name.clone(), found);
        }
    }
    Ok(stock)
}

/// The boxes whose files changed here and are in no commit, as the lines a rollback says first.
fn uncommitted_text(stock: &Stock) -> Vec<String> {
    let mut said = Vec::new();
    let counted: Vec<String> = stock
        .uncommitted
        .iter()
        .filter(|(_, found)| found.files > 0)
        .map(|(name, found)| format!("{} in box {name}", found.files))
        .collect();
    if !counted.is_empty() {
        said.push(format!(
            "Files changed here since the move and not committed: {}. They are set aside with \
             the box.",
            joined(&counted)
        ));
    }
    for (name, found) in &stock.uncommitted {
        if let Some(why) = &found.unread {
            said.push(format!(
                "Whether box {name} has files changed and not committed could not be read \
                 ({why}), so the whole box is set aside."
            ));
        }
    }
    said
}

/// What a rollback says when it sets nothing aside.
const NOTHING_CHANGED: &str = "No box's refs, stashes or uncommitted files and no repo's store \
                               changed here since the move, so nothing was set aside. Not looked \
                               at, and still on this fleet: files that git ignores, what is \
                               outside a box's checkouts, such as its home, and boxes with no git \
                               checkout.";

/// Record what a restore holds, in its fleet's `.skein`, for a rollback to compare against.
///
/// Dated by the backup it describes rather than by the clock, so a restore resumed later writes
/// the same file a restore run once does.
pub(super) fn record_arrival(
    fleet: &Path,
    home: &Path,
    created: &str,
    sandbox: Option<&str>,
) -> Result<(), String> {
    let dot = fleet.join(".skein");
    fs::create_dir_all(&dot).map_err(|e| format!("creating {}: {e}", dot.display()))?;
    let stock = take_stock(fleet, home);
    let json = serde_json::to_vec(&stock).map_err(|e| e.to_string())?;
    let path = dot.join(ARRIVED);
    write_atomic(&path, &dot, &json)?;
    // Which backup this is, for a move's cutover to match against the one its source wrote after
    // stopping its boxes (`fence::ensure_moved_out`). Dated the same way, or a resumed restore
    // would differ from one run once by when it ran.
    let from = dot.join(fence::ARRIVED_FROM);
    write_atomic(&from, &dot, created.as_bytes())?;
    let when = created
        .split(' ')
        .next()
        .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
        .map_or(0, |t| u64::try_from(t.timestamp()).unwrap_or(0));
    for path in [&path, &from] {
        set_mtime(path, when).map_err(|e| format!("dating {}: {e}", path.display()))?;
    }
    // The sbx sandbox the backup came from, which the cutover offers to remove once it has taken
    // the volume (`fence::claim`). Absent when the source was not in sbx.
    let sandbox_file = dot.join(fence::ARRIVED_SANDBOX);
    match sandbox {
        Some(name) => {
            write_atomic(&sandbox_file, &dot, name.as_bytes())?;
            set_mtime(&sandbox_file, when)
                .map_err(|e| format!("dating {}: {e}", sandbox_file.display()))?;
        }
        None => match fs::remove_file(&sandbox_file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("clearing {}: {e}", sandbox_file.display())),
        },
    }
    Ok(())
}

/// `a`, `a and b`, `a, b and c`.
fn joined(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Write `units` to `bundle` by way of a file beside it, so the name only ever holds a whole one.
fn set_aside(bundle: &Path, units: &[Unit]) -> Result<LeftOut, String> {
    let dir = bundle.parent().unwrap_or(Path::new("/"));
    fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let name = bundle.file_name().unwrap_or_default().to_string_lossy();
    let part = dir.join(format!(".{name}.part"));
    // What a killed run left. It is this rollback's own, never a finished bundle.
    let _ = fs::remove_file(&part);
    let docker = DockerNote {
        included: false,
        answered: false,
        why_unknown: "a rollback carries only the boxes and stores that changed".into(),
        volumes: Vec::new(),
        images: Vec::new(),
    };
    let written = write_bundle(&part, units, LeftOut::default(), false, docker, None)?;
    fs::rename(&part, bundle).map_err(|e| format!("naming {}: {e}", bundle.display()))?;
    if let Ok(handle) = fs::File::open(dir) {
        let _ = handle.sync_all();
    }
    Ok(written.closing.left_out)
}

/// Where this fleet's hold on the volume began, and the claim before it: the fleet a rollback
/// gives the volume back to.
fn hold_of(home: &Path, mine: &str) -> Result<(Owner, Option<Owner>), String> {
    let claims = fence::claims(home)?;
    let last = claims
        .iter()
        .rposition(|c| c.fleet_id == mine)
        .ok_or_else(|| {
            format!(
                "this fleet ({mine}) has never owned the volume at {}, so there is no move to \
                 roll back. Nothing changed.",
                home.display()
            )
        })?;
    let mut first = last;
    while first > 0 && claims[first - 1].fleet_id == mine {
        first -= 1;
    }
    let before = first.checked_sub(1).map(|i| claims[i].clone());
    Ok((claims[first].clone(), before))
}

/// The new fleet's boxes, as a rollback stops them: the reading and the stop every other surface
/// uses, behind one seam so the wait and the stop are tested without a running box. The CLI
/// supplies the fleet's own, as it supplies `send-repo` its stop (`repos::archive_for_move`).
pub trait Boxes {
    /// The boxes running now.
    fn running(&self) -> Result<Vec<String>, String>;
    /// Whether `name` is between turns with nothing open (`fleet::idle::idle`).
    fn idle(&self, name: &str) -> Idle;
    /// End every process in `name`, as a box's own Stop does (`sandbox::stop_box`).
    fn stop(&self, name: &str) -> Result<(), String>;
    /// Refuse box starts here from now on (`fence::hold_starts`).
    fn hold_starts(&self, to: &str) -> Result<(), String>;
    /// Between two readings while waiting.
    fn pause(&self);
    /// A line for the person running it, before the rollback ends.
    fn say(&self, line: &str);
}

/// `box a`, `boxes a and b`.
fn boxes_named(names: &[String]) -> String {
    match names {
        [one] => format!("box {one}"),
        _ => format!("boxes {}", joined(names)),
    }
}

/// What [`quiesce`] says, for the verb it stops a fleet for: a rollback, or the source of a move
/// (`super::send::migrate_send_for_move`).
pub(super) struct Stopping<'a> {
    /// Handed to [`Boxes::hold_starts`].
    pub hold: &'a str,
    /// The command that stops them without waiting, as the wait names it.
    pub now: &'a str,
    /// What did not happen, when a box does not stop.
    pub not_done: &'a str,
    /// What nothing may write during, once they are stopped.
    pub during: &'a str,
}

/// **Stop the fleet** (the design's quiesce step, which both a rollback and a move's source take):
/// wait until every running box is idle, unless `now`, the owner's Stop now; then refuse starts,
/// and stop what runs with the stop a repo's move stops its boxes with. Returns what it says it
/// did.
///
/// Starts are held before the stop, so a box cannot start between the two; and the running boxes
/// are read again after it, so one that did not stop is a refusal rather than a box writing after
/// its work was read.
pub(super) fn quiesce(
    boxes: &impl Boxes,
    words: &Stopping,
    now: bool,
) -> Result<Vec<String>, String> {
    if !now {
        let mut told = Vec::new();
        loop {
            let busy: Vec<String> = boxes
                .running()?
                .into_iter()
                .filter(|name| boxes.idle(name) != Idle::Idle)
                .collect();
            if busy.is_empty() {
                break;
            }
            if busy != told {
                boxes.say(&format!(
                    "waiting for {} to finish {} turn before stopping {}. Ctrl-C leaves \
                     everything as it is; `{}` stops them mid-turn.",
                    boxes_named(&busy),
                    if busy.len() == 1 { "its" } else { "their" },
                    if busy.len() == 1 { "it" } else { "them" },
                    words.now,
                ));
                told = busy;
            }
            boxes.pause();
        }
    }
    boxes.hold_starts(words.hold)?;
    let running = boxes.running()?;
    for name in &running {
        boxes.stop(name).map_err(|why| {
            format!(
                "box {name} did not stop ({why}), so {}. Stop it, then run this again.",
                words.not_done
            )
        })?;
    }
    let still = boxes.running()?;
    if !still.is_empty() {
        return Err(format!(
            "{} still running after being stopped, so {}. Stop {}, then run this again.",
            boxes_named(&still),
            words.not_done,
            if still.len() == 1 { "it" } else { "them" }
        ));
    }
    Ok(match running.len() {
        0 => Vec::new(),
        _ => vec![format!(
            "Stopped {}, so nothing writes here while {}.",
            boxes_named(&running),
            words.during
        )],
    })
}

/// What changed between two readings of a fleet's work, as a sentence names it.
pub(super) fn differences(was: &Stock, now: &Stock) -> (Vec<String>, Vec<String>) {
    let changed = |a: &BTreeMap<String, String>, b: &BTreeMap<String, String>| {
        let mut names: Vec<String> = b
            .iter()
            .filter(|(name, digest)| a.get(*name) != Some(digest))
            .map(|(name, _)| name.clone())
            .chain(a.keys().filter(|name| !b.contains_key(*name)).cloned())
            .collect();
        names.sort();
        names.dedup();
        names
    };
    let mut boxes = changed(&was.boxes, &now.boxes);
    boxes.extend(
        now.uncommitted
            .iter()
            .filter(|(name, found)| was.uncommitted.get(*name) != Some(found))
            .map(|(name, _)| name.clone()),
    );
    boxes.extend(
        was.uncommitted
            .keys()
            .filter(|name| !now.uncommitted.contains_key(*name))
            .cloned(),
    );
    boxes.sort();
    boxes.dedup();
    (boxes, changed(&was.stores, &now.stores))
}

/// `box a and the store of repo p`, as one phrase.
pub(super) fn what_of(boxes: &[String], stores: &[String]) -> String {
    let mut what = Vec::new();
    if !boxes.is_empty() {
        what.push(boxes_named(boxes));
    }
    match stores.len() {
        0 => {}
        1 => what.push(format!("the store of repo {}", stores[0])),
        _ => what.push(format!("the stores of repos {}", joined(stores))),
    }
    joined(&what)
}

/// Write what changed since `arrived` as `now` reads it into `bundle`, or, when nothing did,
/// remove a bundle an earlier reading wrote. Returns what it says.
fn set_aside_changes(
    fleet: &Path,
    home: &Path,
    arrived: &Stock,
    now: &Stock,
    bundle: &Path,
    back_to: &str,
) -> Result<Vec<String>, String> {
    let (boxes, stores) = differences(arrived, now);
    let boxes: Vec<String> = boxes
        .into_iter()
        .filter(|b| now.boxes.contains_key(b))
        .collect();
    let stores: Vec<String> = stores
        .into_iter()
        .filter(|s| now.stores.contains_key(s))
        .collect();
    if boxes.is_empty() && stores.is_empty() {
        let _ = fs::remove_file(bundle);
        return Ok(vec![NOTHING_CHANGED.to_string()]);
    }
    let mut units = Vec::new();
    for name in &boxes {
        let dir = fleet.join(name);
        let mut unit = Unit::new(format!("box:{name}"));
        unit.caches = box_caches(&dir);
        unit.roots.push(Root {
            source: dir,
            tar: tar_path("fleet", OsStr::new(name)),
        });
        units.push(unit);
    }
    for id in &stores {
        let mut unit = Unit::new(format!("store:{id}"));
        let mut tar = tar_path("home/repos", OsStr::new(id));
        tar.extend_from_slice(b"/store");
        unit.roots.push(Root {
            source: crate::state::home::repo_store(home, id),
            tar,
        });
        units.push(unit);
    }
    let left = of_the_work(&set_aside(bundle, &units)?);
    let stays = match left.is_empty() {
        true => String::new(),
        false => format!(
            " Of the work these were left out, so they are only on this fleet: {}.",
            crate::repos::cut_short(left).join(", ")
        ),
    };
    Ok(vec![
        format!(
            "Set aside what changed on this fleet since the move arrived, in {}, as {}. It is on \
             the volume, where fleet {back_to} can read it. Credentials were left out, as in any \
             backup.{stays} Of the other boxes, these were not looked at, and are still on this \
             fleet: files that git ignores, what is outside a box's checkouts, such as its home, \
             and boxes with no git checkout.",
            what_of(&boxes, &stores),
            bundle.display()
        ),
        how_to_apply(bundle, back_to),
    ])
}

/// Set aside the work done on this fleet since a move arrived here, then give the volume back to
/// `back_to`, the fleet it came from. See the module's own words for how and why.
///
/// `boxes` is this fleet's own, and `stop_now` the owner's Stop now: stop them without waiting for
/// their turns to end.
pub fn migrate_rollback(
    back_to: &str,
    boxes: &impl Boxes,
    stop_now: bool,
) -> Result<String, String> {
    let home = skein_home();
    let fleet = PathBuf::from(fleet_root());
    let mine = fence::fleet_id_here()?.ok_or_else(|| {
        "this fleet has no id, so no move arrived at it and there is nothing to roll back. \
         Nothing changed."
            .to_string()
    })?;
    let record = fleet.join(".skein").join(ARRIVED);
    let arrived: Stock = fs::read(&record)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .ok_or_else(|| {
            format!(
                "{} holds no record of a move arriving, so there is no move to roll back here. \
                 Nothing changed. Run this on the fleet a move restored with `skein migrate \
                 receive`.",
                fleet.display()
            )
        })?;
    let (taken, before) = hold_of(&home, &mine)?;
    let from = before.filter(|b| b.fleet_id == back_to).ok_or_else(|| {
        format!(
            "the volume did not come to this fleet from {back_to}, so nothing changed. Name \
                 the fleet it came from: `skein fleet-owner` on that fleet prints its id."
        )
    })?;
    let owner = fence::read_owner(&home)?.ok_or("the volume has no owner. Nothing changed.")?;
    let due = if owner.fleet_id == mine {
        true
    } else if owner.fleet_id == back_to && owner.epoch > taken.epoch {
        false
    } else {
        return Err(format!(
            "the volume now belongs to {}, not this fleet or {back_to}, so nothing changed.",
            owner.fleet_id
        ));
    };

    let bundle = home
        .join(ROLLBACK_DIR)
        .join(format!("{mine}-epoch-{}.bundle", taken.epoch));
    // What the bundle was read from: its record, beside it. A rerun sets the work aside again
    // when the fleet no longer reads the same, so work done after a reading is never lost to it.
    let read_from = bundle.with_file_name(format!(".{mine}-epoch-{}.stock.json", taken.epoch));
    if !due {
        fence::release_starts();
        let mut said = Vec::new();
        if bundle.exists() {
            said.push(format!(
                "The work done here since the move was already set aside in {}.",
                bundle.display()
            ));
            said.push(how_to_apply(&bundle, back_to));
        }
        said.push(format!(
            "Fleet {back_to} already owned the volume again, so the owner did not change."
        ));
        return Ok(said.join("\n"));
    }

    let now_line = format!("skein migrate rollback {back_to} --now");
    let words = Stopping {
        hold: back_to,
        now: &now_line,
        not_done: "the volume was not given back",
        during: "the work is set aside",
    };
    let mut said = quiesce(boxes, &words, stop_now)?;
    // From here starts are held, which a refusal must say, or the person meets it at `start`.
    let held = |why: String| {
        format!(
            "{why}\nBoxes do not start on this fleet until the rollback finishes: run `skein \
             migrate rollback {back_to}` again."
        )
    };
    let read = stock_since(&fleet, &home, &record).map_err(held)?;
    // Said now, not with the rest at the end: nothing has been set aside or given back yet.
    for line in uncommitted_text(&read) {
        boxes.say(&line);
    }
    let recorded: Option<Stock> = fs::read(&read_from)
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok());
    if recorded.as_ref() == Some(&read) {
        if bundle.exists() {
            said.push(format!(
                "The work done here since the move was already set aside in {}.",
                bundle.display()
            ));
            said.push(how_to_apply(&bundle, back_to));
        } else {
            said.push(NOTHING_CHANGED.to_string());
        }
    } else {
        said.extend(
            set_aside_changes(&fleet, &home, &arrived, &read, &bundle, back_to).map_err(held)?,
        );
        let json = serde_json::to_vec(&read).map_err(|e| e.to_string())?;
        let dir = read_from.parent().unwrap_or(Path::new("/"));
        // Not there yet when nothing was set aside.
        fs::create_dir_all(dir).map_err(|e| held(format!("creating {}: {e}", dir.display())))?;
        write_atomic(&read_from, dir, &json).map_err(held)?;
    }
    // The last reading before the flip: a write since the one set aside is refused, and the rerun
    // the refusal asks for sets it aside.
    let now = stock_since(&fleet, &home, &record).map_err(held)?;
    let (boxes_since, stores_since) = differences(&read, &now);
    if !boxes_since.is_empty() || !stores_since.is_empty() {
        return Err(held(format!(
            "{} changed here while the work was being set aside, so the volume was not given \
             back. Run this again: it sets aside what is there now.",
            what_of(&boxes_since, &stores_since)
        )));
    }

    for why in file_runs(&home) {
        said.push(format!(
            "What a box wrote in its journal here could not be put on the volume, so fleet \
             {back_to} does not have it. {why}"
        ));
    }

    let now = fence::flip(&home, Some(&owner), back_to, &from.machine).map_err(|e| {
        held(match e {
            FlipError::Lost(Some(held)) => format!(
                "fleet {} claimed the volume first, so it was not given back",
                held.fleet_id
            ),
            FlipError::Lost(None) => "the volume no longer has an owner".to_string(),
            FlipError::Failed(why) => why,
        })
    })?;
    fence::release_starts();
    said.push(format!(
        "Fleet {back_to} owns the volume again, at epoch {}, and this fleet is refused from \
         here on. Start the boxes on fleet {back_to}.",
        now.epoch
    ));
    Ok(said.join("\n"))
}

/// File the run of every box with reports on this fleet ([`crate::reports::file_run`]), before its
/// volume goes to another. A box stopped by [`quiesce`] has filed its own; one that ended with its
/// machine has not. Returns what could not be filed.
fn file_runs(home: &Path) -> Vec<String> {
    let mut failed = Vec::new();
    for name in sorted_names(Path::new(&crate::reports::reports_dir())).unwrap_or_default() {
        let Some(name) = name.to_str().and_then(crate::util::Name::new) else {
            continue;
        };
        // A visiting box's repo is another machine's, and has no directory here.
        let filed = crate::repos::repo_for_box(name.as_str()).and_then(|repo| {
            match repo.filter(|r| !r.store.is_empty()) {
                Some(r) => crate::reports::file_run(home, &r.id, &name),
                None => Ok(()),
            }
        });
        if let Err(why) = filed {
            failed.push(format!("{name}: {why}"));
        }
    }
    failed
}

/// How to bring set-aside work back, for the person on the fleet it goes back to.
fn how_to_apply(bundle: &Path, back_to: &str) -> String {
    format!(
        "To bring it back, run this on fleet {back_to}: skein migrate receive {} --into \
         <empty-dir>\nEach box's checkout is then at <empty-dir>/fleet/<box>/tree, with its \
         commits, stashes and uncommitted files, and a repo's store is under home/repos in \
         <empty-dir>. Fetch a box's commits and stashes into it with: git \
         fetch <empty-dir>/fleet/<box>/tree 'refs/*:refs/rollback/*'",
        bundle.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A rollback's words, as `migrate_rollback` hands them.
    const BACK: Stopping = Stopping {
        hold: "fleet-old",
        now: "skein migrate rollback fleet-old --now",
        not_done: "the volume was not given back",
        during: "the work is set aside",
    };

    /// A fleet of named boxes: each busy for a number of readings, and stopping or not.
    #[derive(Default)]
    struct Fake {
        up: RefCell<Vec<String>>,
        busy_for: RefCell<BTreeMap<String, u32>>,
        stuck: Vec<String>,
        log: RefCell<Vec<String>>,
    }

    impl Fake {
        fn with(up: &[(&str, u32)]) -> Fake {
            let fake = Fake::default();
            for (name, busy) in up {
                fake.up.borrow_mut().push(name.to_string());
                fake.busy_for.borrow_mut().insert(name.to_string(), *busy);
            }
            fake
        }
        fn log(&self) -> Vec<String> {
            self.log.borrow().clone()
        }
    }

    impl Boxes for Fake {
        fn running(&self) -> Result<Vec<String>, String> {
            Ok(self.up.borrow().clone())
        }
        fn idle(&self, name: &str) -> Idle {
            let mut busy = self.busy_for.borrow_mut();
            let left = busy.get_mut(name).unwrap();
            if *left == 0 {
                Idle::Idle
            } else {
                *left -= 1;
                Idle::Busy("turn".into())
            }
        }
        fn stop(&self, name: &str) -> Result<(), String> {
            self.log.borrow_mut().push(format!("stop {name}"));
            if self.stuck.iter().any(|s| s == name) {
                return Ok(());
            }
            self.up.borrow_mut().retain(|n| n != name);
            Ok(())
        }
        fn hold_starts(&self, to: &str) -> Result<(), String> {
            self.log.borrow_mut().push(format!("hold {to}"));
            Ok(())
        }
        fn pause(&self) {
            self.log.borrow_mut().push("pause".into());
        }
        fn say(&self, line: &str) {
            self.log.borrow_mut().push(format!("say {line}"));
        }
    }

    /// Fails if the rollback stops a box mid-turn when it was not told to, stops before starts are
    /// held, or leaves a running box unstopped.
    #[test]
    fn the_target_waits_for_idle_then_holds_starts_then_stops_every_running_box() {
        let fake = Fake::with(&[("busy-one", 2), ("calm-one", 0)]);
        let said = quiesce(&fake, &BACK, false).unwrap();
        let log = fake.log();
        let waits = log.iter().filter(|l| *l == "pause").count();
        assert_eq!(waits, 2, "it did not wait out the turn: {log:?}");
        let told: Vec<&String> = log.iter().filter(|l| l.starts_with("say ")).collect();
        assert_eq!(
            told.len(),
            1,
            "the wait is said once, not per reading: {log:?}"
        );
        assert!(
            told[0].contains("box busy-one") && told[0].contains("--now"),
            "{told:?}"
        );
        let hold = log.iter().position(|l| l == "hold fleet-old").unwrap();
        let first_stop = log.iter().position(|l| l.starts_with("stop ")).unwrap();
        assert!(
            hold < first_stop,
            "a box was stopped before starts were held: {log:?}"
        );
        assert!(
            log.contains(&"stop busy-one".to_string())
                && log.contains(&"stop calm-one".to_string())
        );
        assert!(fake.running().unwrap().is_empty());
        assert_eq!(
            said,
            ["Stopped boxes busy-one and calm-one, so nothing writes here while the work is set aside."]
        );
    }

    /// Fails if Stop now still waits for a turn to end.
    #[test]
    fn stop_now_does_not_wait() {
        let fake = Fake::with(&[("busy-one", 5)]);
        quiesce(&fake, &BACK, true).unwrap();
        assert_eq!(fake.log(), ["hold fleet-old", "stop busy-one"]);
    }

    /// Fails if a box that is still running after its stop lets the rollback go on.
    #[test]
    fn a_box_that_does_not_stop_is_refused() {
        let mut fake = Fake::with(&[("stuck-one", 0)]);
        fake.stuck.push("stuck-one".into());
        let why = quiesce(&fake, &BACK, false).unwrap_err();
        assert!(
            why.contains("box stuck-one still running") && why.contains("not given back"),
            "{why}"
        );
    }
}

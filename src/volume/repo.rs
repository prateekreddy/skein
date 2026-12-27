//! One repo moved to another machine: packed with its boxes, rules and memories into a bundle, and
//! imported from that bundle into a running skein (`docs/designs/move-a-repo.md` §3 and §5).
//!
//! The bundle is the whole skein's format (`super::bundle`), written by the same scan and writer
//! (`super::send::write_bundle`) and read by the same unit loop and receipt
//! (`super::receive::walk_units`). What differs is which units there are and where they land:
//!
//! - `repo:<id>`, the repo's directory under skein's home: mirror, store with its shared folder and
//!   memory files, and a machine-only repo's master copy. Its download cache, beside the store,
//!   stays behind unless asked for.
//! - `repo-state:<id>`, the repo-wide rules and the memory history, which live outside that
//!   directory because a box can write the store.
//! - per box, `box-state:<key>` (its transcripts, its owner rules and permission answers, the copy
//!   of its repo record, and its declared files) and `box:<key>` (its root under the fleet:
//!   checkout, home; and what of its reports travels, `crate::reports::travels`).
//! - the repo's one row of `repos.json`, in the manifest, written last on the target; and there
//!   too, each box's tracker choice, branch, agent and unbegun first task ([`BoxNote`]).
//!
//! Which paths those are, and why each other one stays, is `crate::state::belongs`.
//!
//! Each unit is wholly under `home/` or wholly under `fleet/`, so an import stages it on the disk
//! it lands on and placing it is a rename. Placement records never travel: they name a sandbox and
//! a namespace's pid on this machine, and a box with none is started afresh by `fleet::start_box`,
//! which writes one.

use super::bundle::{
    hex, BoxNote, BundleReader, DockerNote, LeftOut, Manifest, RepoNote, Stop, FORMAT,
    KIND_MANIFEST,
};
use super::plan::{never_moves, plain};
use super::receive::{clear_stage, parse, walk_units, write_receipt, Landing, Receipt};
use super::send::{
    box_build_output, box_caches, box_reports, check_destination, is_git_dir, left_out_text,
    of_the_work, real_dir, sorted_names, tar_path, write_bundle, Root, Unit, Written, GIT_NAMED,
};
use super::{available_kb, below, human, moved_to, room_asked, schema_of, SCHEMA};
use crate::boxgit::{rewrite_config, CHECKOUT_CONFIG};
use crate::config::skein_home;
use crate::repos::{
    arrival_code, cut_short, load_repos, repo_for_box, update_repos, Arrival, Repo,
};
use crate::state::belongs::{self, Moves, Part, Whose};
use crate::state::locks;
use crate::util::{fleet_root, output_while_heard, resolved, valid_name, write_atomic};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Where an import keeps its receipt and stages, under skein's home and under the fleet root. A
/// leading dot, so nothing that lists boxes reads it as one (`fleet::live_box_names`).
const IMPORT_DIR: &str = ".skein-import";

/// The unit of a repo's bundle that row `part` is in, up to the name after the colon.
fn unit_of(part: &Part) -> &'static str {
    match (part.whose, part.in_home()) {
        (Whose::Home, _) => "",
        (Whose::Box, true) => "box-state",
        (Whose::Box, false) => "box",
        (Whose::Repo, _) if part.path == "home/repos/{}" => "repo",
        (Whose::Repo, _) => "repo-state",
    }
}

/// What one repo's send was asked to do beyond the default.
#[derive(Default)]
pub struct RepoSendOptions {
    /// Carry the download caches: the repo's shared one and each box's own. They rebuild by
    /// themselves, so they stay behind unless asked for.
    pub with_caches: bool,
    /// Leave out `target`, `.target` and `node_modules` where a box's own git ignores them.
    pub leave_out_build_output: bool,
    /// Carry on past files this user cannot read, and name them, instead of refusing.
    pub skip_unreadable: bool,
}

/// The boxes of repo `id` on this fleet, by key: each directory under the fleet root whose repo,
/// read as every start reads it ([`repo_for_box`]), is this one.
///
/// `Err` when that cannot be told of one of them: a move that went by a short list would leave a box
/// behind, or read its files while it runs.
pub fn repo_boxes(id: &str) -> Result<Vec<String>, String> {
    let names = sorted_names(Path::new(&fleet_root()))?
        .into_iter()
        .filter_map(|name| name.into_string().ok())
        .filter(|name| !name.starts_with('.') && valid_name(name))
        .filter(|name| real_dir(&Path::new(&fleet_root()).join(name)));
    let mut keys = Vec::new();
    for name in names {
        if repo_for_box(&name)?.is_some_and(|repo| repo.id == id) {
            keys.push(name);
        }
    }
    keys.sort();
    Ok(keys)
}

/// The branch heads of the checkout whose git directory is `git_dir`, by ref (`refs/heads/…`),
/// read off its ref files: `packed-refs`, then the loose refs, which win. Never by running git,
/// since a box can write its checkout and the config git would read with it.
pub(super) fn branch_heads(git_dir: &Path) -> BTreeMap<String, String> {
    let mut heads = BTreeMap::new();
    let is_sha = |s: &str| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit());
    if let Ok(text) = fs::read_to_string(git_dir.join("packed-refs")) {
        for line in text.lines() {
            if let Some((sha, name)) = line.split_once(' ') {
                if is_sha(sha) && name.starts_with("refs/heads/") {
                    heads.insert(name.to_string(), sha.to_string());
                }
            }
        }
    }
    fn loose(
        dir: &Path,
        name: &str,
        heads: &mut BTreeMap<String, String>,
        is_sha: &dyn Fn(&str) -> bool,
    ) {
        for entry in sorted_names(dir).unwrap_or_default() {
            let path = dir.join(&entry);
            let name = format!("{name}/{}", entry.to_string_lossy());
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => loose(&path, &name, heads, is_sha),
                Ok(meta) if meta.is_file() => {
                    let text = fs::read_to_string(&path).unwrap_or_default();
                    let sha = text.trim();
                    if is_sha(sha) {
                        heads.insert(name, sha.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    let refs = git_dir.join("refs/heads");
    if real_dir(&refs) {
        loose(&refs, "refs/heads", &mut heads, &is_sha);
    }
    heads
}

/// The id of the bundle at `file`: the SHA-256 of its manifest frame, in hex, which the import
/// reads the same way.
fn bundle_id_of(file: &Path) -> Result<String, String> {
    let opened = fs::File::open(file).map_err(|e| format!("opening {}: {e}", file.display()))?;
    let flatten = |stop: Stop| match stop {
        Stop::Cut(why) | Stop::Bad(why) => format!("{}: {why}", file.display()),
    };
    let mut reader = BundleReader::open(BufReader::new(opened)).map_err(flatten)?;
    let (_, digest) = reader
        .frame(KIND_MANIFEST, "the manifest")
        .map_err(flatten)?;
    Ok(hex(&digest))
}

fn root(source: PathBuf, tar: &str) -> Root {
    Root {
        source,
        tar: tar.as_bytes().to_vec(),
    }
}

/// Every unit of repo `repo`'s bundle, and what was left behind on purpose.
fn plan_repo_units(
    repo: &Repo,
    boxes: &[String],
    options: &RepoSendOptions,
    left: &mut LeftOut,
) -> Vec<Unit> {
    let home = skein_home();
    let fleet = PathBuf::from(fleet_root());
    let id = &repo.id;
    let mut units = Vec::new();

    let repo_dir = crate::state::home::repo(&home, id);
    let mut whole = Unit::new(format!("repo:{id}"));
    if real_dir(&repo_dir) {
        whole
            .roots
            .push(root(repo_dir.clone(), &format!("home/repos/{id}")));
        // The repo's shared download cache, beside its store (`kit::repo_cache_dir`).
        // Spelled under `repo_dir` as the walk reaches it, whichever way the row spells the store.
        let cache = crate::kit::repo_cache_dir(Path::new(&repo.store))
            .and_then(|c| below(&c.to_string_lossy(), &repo_dir.to_string_lossy()))
            .map(|rest| repo_dir.join(rest.trim_start_matches('/')));
        if let Some(cache) = cache.filter(|c| !options.with_caches && real_dir(c)) {
            whole.caches.insert(cache);
        }
    }
    units.push(whole);

    let mut state = Unit::new(format!("repo-state:{id}"));
    for part in belongs::of(Whose::Repo).filter(|part| part.with_repo == Moves::Goes) {
        let source = belongs::at(&home, &fleet, part, id);
        let there = fs::symlink_metadata(&source).is_ok_and(|m| !m.is_symlink());
        if there && source != repo_dir {
            state.roots.push(root(source, &part.tar(id)));
        }
    }
    units.push(state);

    // The repo's tools area is the launcher's, made again at a box's first start there.
    if real_dir(&fleet.join(".repo-tools").join(id)) {
        left.tool_caches
            .push(format!("fleet/.repo-tools/{}", plain(id)));
    }

    // By why it stays, so a repo of many boxes still has each reason in the report.
    let mut stays: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for key in boxes {
        let mut held = Unit::new(format!("box-state:{key}"));
        for part in belongs::of(Whose::Box) {
            let source = belongs::at(&home, &fleet, part, key);
            if fs::symlink_metadata(&source).is_err() {
                continue;
            }
            match part.with_repo {
                Moves::Goes if part.in_home() => held.roots.push(root(source, &part.tar(key))),
                // Its root and its reports, below; and what the manifest says of it ([`told_of`]).
                Moves::Goes | Moves::Told | Moves::Here => {}
                Moves::Stays(why) => stays.entry(why).or_default().push(plain(&part.tar(key))),
            }
        }
        units.push(held);
        // What is beside them that no row knows; `stays_here` names a saved copy.
        let own = crate::state::boxes::of_box(&home, key);
        for name in sorted_names(&own).unwrap_or_default() {
            let name = name.to_string_lossy();
            let known = |part: &Part| part.in_box_dir() == Some(name.as_ref());
            if !name.ends_with(".tar") && !belongs::of(Whose::Box).any(known) {
                (left.not_on_allow_list).push(plain(&format!("home/boxes/{key}/{name}")));
            }
        }

        let path = fleet.join(key);
        let mut unit = Unit::new(format!("box:{key}"));
        if !options.with_caches {
            unit.caches = box_caches(&path);
        }
        if options.leave_out_build_output {
            if real_dir(&path.join("tree")) {
                unit.build = box_build_output(&path.join("tree"), left);
            }
            unit.build.extend(
                super::plan::declared_output(&path)
                    .into_iter()
                    .map(|rel| path.join(rel)),
            );
        }
        unit.roots.push(Root {
            source: path,
            tar: tar_path("fleet", OsStr::new(key)),
        });
        box_reports(key, &mut unit, left);
        units.push(unit);
    }
    for (why, paths) in stays {
        left.on_purpose
            .push(format!("{} ({why})", super::send::listed(&paths)));
    }
    let here = stays_here(repo, boxes);
    if !here.grants.is_empty() {
        left.on_purpose.push(format!(
            "access to other repos: {} (given on this machine: a box can ask again there)",
            super::send::listed(&here.grants)
        ));
    }
    if !here.talks.is_empty() {
        left.on_purpose.push(format!(
            "the conversations of its deleted boxes: {} (they stay on this machine)",
            super::send::listed(&here.talks)
        ));
    }
    if !here.copies.is_empty() {
        left.on_purpose.push(format!(
            "{} (copies saved when this fleet was rebuilt)",
            super::send::listed(&here.copies)
        ));
    }
    units.retain(|unit| !unit.roots.is_empty());
    units
}

/// What of a repo stays on this machine and is in no row of `state::belongs`, being in one file with
/// every box's or under no fixed name.
pub(super) struct StaysHere {
    /// The access to other repositories given to its boxes: which to which, and whether to read only.
    pub grants: Vec<String>,
    /// The copies of its boxes a fleet's rebuild saved ([`crate::state::boxes::archive`]), as a
    /// bundle would name them.
    pub copies: Vec<String>,
    /// Its boxes that were deleted and whose conversations are kept here, by name.
    pub talks: Vec<String>,
}

pub(super) fn stays_here(repo: &Repo, boxes: &[String]) -> StaysHere {
    let mut grants = Vec::new();
    match crate::gitgate::grants_on_record() {
        Some(all) => {
            let now = chrono::Utc::now();
            let live = |g: &&crate::gitgate::Grant| boxes.contains(&g.box_name) && g.is_live(now);
            for g in all.iter().filter(live) {
                let only = if g.reads_only { ", to read only" } else { "" };
                grants.push(format!("{} to {}{only}", g.box_name, plain(&g.repo)));
            }
        }
        None => grants.push("what each box was given, which could not be read".into()),
    }
    if let Some(slug) = crate::gitgate::repo_slug(repo) {
        if crate::gitgate::pair_grants_unread().is_some() {
            grants.push("what every box of it was given, which could not be read".into());
        }
        for pair in crate::gitgate::pair_grants() {
            if crate::gitgate::pair_covers(&pair, &slug, &pair.repo) {
                grants.push(format!("every box of {slug} to {}", plain(&pair.repo)));
            }
        }
    }
    let mut copies = Vec::new();
    for key in boxes {
        for name in
            sorted_names(&crate::state::boxes::of_box(&skein_home(), key)).unwrap_or_default()
        {
            let name = name.to_string_lossy();
            if name.ends_with(".tar") {
                copies.push(plain(&format!("home/boxes/{key}/{name}")));
            }
        }
    }
    let mut talks = crate::repos::boxes_with_conversations(&repo.id);
    talks.retain(|name| !boxes.contains(name));
    let talks = talks.iter().map(|name| plain(name)).collect();
    StaysHere {
        grants,
        copies,
        talks,
    }
}

/// What the manifest says of box `key` ([`BoxNote`]), for the import to write in that machine's
/// terms ([`write_told`]).
///
/// `Err` when its tracker choice, or the connection it names, cannot be read: left unsaid, it would arrive following its repo's.
fn told_of(key: &str) -> Result<BoxNote, String> {
    // A connection that is not configured claims nothing, as none does.
    let gateway = |id: String| {
        let found = crate::tracking::connection_called(&id)?;
        Ok::<_, String>(found.map(|c| c.gateway_url).unwrap_or_default())
    };
    let own = crate::util::Name::new(key)
        .map_or(Ok(None), |name| crate::tracking::box_tracking(&name))?;
    Ok(BoxNote {
        tracker: own.map(gateway).transpose()?,
        launch: crate::state::launch::read(&skein_home(), key),
        first_task: fs::read_to_string(crate::state::home::first_task(&skein_home(), key)).ok(),
    })
}

/// The connection of this machine for the tracker at `gateway`, by id. `Err` while this machine's
/// cannot be read: arriving as one with none, the repo would claim no work here.
fn connection_for(gateway: &str) -> Result<Option<String>, String> {
    use crate::tracking::gateway_base;
    if gateway.is_empty() {
        return Ok(None);
    }
    Ok(crate::tracking::load_connections()?
        .into_iter()
        .find(|c| gateway_base(&c.gateway_url) == gateway_base(gateway))
        .map(|c| c.id))
}

/// Write what the manifest told of each box ([`told_of`]). The answer is what to say of a box set to
/// a tracker this machine has no connection for: it claims no work, rather than its repo's.
fn write_told(note: &RepoNote, import: &Import) -> Result<String, String> {
    let put = |path: PathBuf, text: &str| {
        let dir = path.parent().unwrap_or(Path::new("/"));
        fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        write_atomic(&path, dir, text.as_bytes())
    };
    let mut said = String::new();
    for (key, told) in &note.told {
        if !import.boxes.contains(key) {
            continue;
        }
        if let Some(gateway) = &told.tracker {
            let here = connection_for(gateway)?;
            if here.is_none() && !gateway.is_empty() {
                said.push_str(&format!(
                    " {key} claimed its work at {} there and no connection here is for that \
                     gateway, so it claims none until it is given one on its page.",
                    plain(gateway)
                ));
            }
            put(
                crate::state::boxes::tracking(&import.home, key),
                &here.unwrap_or_default(),
            )?;
        }
        if let Some(launch) = &told.launch {
            crate::state::launch::write(&import.home, key, launch)?;
        }
        if let Some(task) = &told.first_task {
            put(crate::state::home::first_task(&import.home, key), task)?;
        }
    }
    Ok(said)
}

/// **Pack repo `id` into `file`, with its boxes, rules and memories and nothing of any other repo**
/// (`docs/designs/move-a-repo.md` §3). `file` must not exist yet.
///
/// Only a repo stopped for a move is packed: archived, with its move recorded
/// ([`crate::repos::archive_for_move`]), so no box of it runs while it is read and none starts
/// after. Credentials never travel, as for the whole skein's send, and a password inside a git
/// remote's URL refuses the whole send.
pub fn send_repo(id: &str, file: &str, options: &RepoSendOptions) -> Result<String, String> {
    if let Some(moved) = moved_to() {
        return Err(format!(
            "this installation was moved to {moved}, so what is here is the old copy. Set \
             SKEIN_HOME to it and run this again. Nothing was written."
        ));
    }
    if crate::state::home::migrating(&skein_home()).exists() {
        return Err(format!(
            "{} holds a half-finished move of the whole skein. Nothing was written. Delete it \
             and move again, or remove {} if you know the copy completed.",
            skein_home().display(),
            crate::state::home::migrating(&skein_home()).display()
        ));
    }
    let repo = load_repos()?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| format!("{}. Nothing was written.", crate::repos::no_such_repo(id)))?;
    if !repo.archived || !repo.moving.as_ref().is_some_and(|m| !m.arrived) {
        return Err(format!(
            "{id} is not stopped for a move, so it was not packed: a box of it could be running \
             while its files are read. Move to another machine…, on its page, stops it first. \
             Nothing was written."
        ));
    }
    let home = resolved(&skein_home().to_string_lossy());
    let repo_dir = format!("{home}/repos/{id}");
    if below(&repo.store, &repo_dir).is_none() {
        return Err(format!(
            "{id}'s store is at {}, outside {repo_dir}, so a move would leave it behind. Nothing \
             was written.",
            plain(&repo.store)
        ));
    }
    // Skein's own folder for moves is inside its home, which a whole-skein send reads and so
    // refuses; a repo's send reads none of it (`super::carry::moves_dir`).
    let target = match super::carry::in_moves_dir(Path::new(file))? {
        Some(target) => target,
        None => check_destination(Path::new(file))?,
    };
    let boxes = repo_boxes(id)?;
    let heads = boxes
        .iter()
        .map(|key| {
            let git = Path::new(&fleet_root()).join(key).join("tree/.git");
            let found = if real_dir(&git) {
                branch_heads(&git)
            } else {
                BTreeMap::new()
            };
            (key.clone(), found)
        })
        .collect();
    let mut planned = LeftOut::default();
    let units = plan_repo_units(&repo, &boxes, options, &mut planned);
    let gateway = crate::tracking::connection_called(&repo.sync_connection)
        .map_err(|why| format!("{why}. Nothing was written."))?
        .map(|c| c.gateway_url)
        .unwrap_or_default();
    let told = boxes
        .iter()
        .map(|key| Ok((key.clone(), told_of(key)?)))
        .collect::<Result<_, String>>()
        .map_err(|why| format!("{why}. Nothing was written."))?;
    let mut row = repo.clone();
    // What an earlier pack of this move left is this machine's to say, and a skein that does not
    // know the field would refuse the bundle ([`said_and_not_known`]).
    if let Some(on) = row.moving.as_mut() {
        on.left = None;
    }
    let note = RepoNote {
        row,
        boxes: boxes.clone(),
        home: home.clone(),
        fleet_root: resolved(&fleet_root()),
        gateway,
        home_spelled: skein_home().to_string_lossy().into_owned(),
        heads,
        told,
    };
    let docker = DockerNote {
        included: false,
        answered: false,
        why_unknown: "a repo's move carries no Docker containers or volumes".into(),
        volumes: Vec::new(),
        images: Vec::new(),
    };
    let Written {
        space,
        written,
        closing,
        ..
    } = write_bundle(
        &target,
        &units,
        planned,
        options.skip_unreadable,
        docker,
        Some(note),
    )?;
    // The bundle's id beside the move, so only this bundle's arrival is recorded here
    // (`crate::repos::confirm_arrival`).
    let bundle = bundle_id_of(&target)?;
    let at = repo.moving.map(|m| m.at).unwrap_or_default();
    let left = of_the_work(&closing.left_out);
    let left = left
        .iter()
        .map(|tar| path_here(&home, tar).display().to_string());
    let left = cut_short(left.collect());
    crate::repos::update_move(id, &at, |on| (on.bundle, on.left) = (bundle, Some(left)))?;
    let boxes_said = match boxes.len() {
        0 => "no boxes".to_string(),
        n => format!("{n} box(es): {}", boxes.join(", ")),
    };
    Ok(format!(
        "Packed {id} into {}\n{space}\nWritten: {}, {} unit(s), each checked by SHA-256.\n\n\
         Included: {boxes_said}, with their checkouts, branches, uncommitted files, homes, \
         conversations, permission answers and journals; the repo's mirror, store and shared folder; its rules and memory history; \
         its settings.\n\nNOT included:\n  Tokens and logins, which never travel. Docker \
         containers and volumes of its boxes.\n{}\nThis file is NOT encrypted: seal it with \
         `skein migrate seal` before carrying it. Import it on the other machine with: skein \
         receive-repo <file>\n{id} stays here, archived, until you delete it or bring it back.",
        target.display(),
        human(written.div_ceil(1024)),
        closing.units.len(),
        left_out_text(&closing.left_out),
    ))
}

/// Where what a bundle names `tar` is on this machine, whose home is `home`.
fn path_here(home: &str, tar: &str) -> PathBuf {
    match tar.split_once('/') {
        Some(("fleet", rest)) => Path::new(&fleet_root()).join(rest),
        Some(("home", rest)) => Path::new(home).join(rest),
        _ => PathBuf::from(tar),
    }
}

/// **What of the work of `id`, a repo moved from here, did not go with it**, by its path here
/// ([`crate::repos::Move::left`]), so that the person has it before the copy here is deleted. A skein
/// that did not write that left behind, in silence, whatever [`never_moves`] names: that is looked
/// for in each of `boxes`' checkouts and in the repo's store.
pub fn only_here(id: &str, boxes: &[String]) -> Result<Vec<String>, String> {
    let fleet = PathBuf::from(fleet_root());
    let Some(repo) = load_repos()?.into_iter().find(|r| r.id == id) else {
        return Ok(Vec::new());
    };
    let left = match repo.moving.and_then(|on| on.left) {
        Some(left) => left,
        None => {
            let mut found = Vec::new();
            for key in boxes {
                named_as_credentials(&fleet.join(key).join("tree"), false, &mut found);
            }
            named_as_credentials(Path::new(&repo.store), false, &mut found);
            cut_short(found)
        }
    };
    // A deletion that stopped partway took whole boxes.
    let stands = |path: &String| match Path::new(path).strip_prefix(&fleet) {
        Ok(rest) => (rest.components().next()).is_none_or(|key| fleet.join(key).exists()),
        Err(_) => true,
    };
    Ok(left.into_iter().filter(stands).collect())
}

/// Every path under `dir` that [`never_moves`] names, but for what the person names in git's own
/// directories.
fn named_as_credentials(dir: &Path, by_git: bool, found: &mut Vec<String>) {
    let git_dir = is_git_dir(dir);
    for name in sorted_names(dir).unwrap_or_default() {
        let path = dir.join(&name);
        let by_git = by_git || (git_dir && GIT_NAMED.iter().any(|dir| name == OsStr::new(dir)));
        if !by_git && never_moves(&name, dir) {
            found.push(plain(&path.to_string_lossy()));
        } else if real_dir(&path) {
            named_as_credentials(&path, by_git, found);
        }
    }
}

/// **What the manifest `payload` says of its repo and boxes that `note`, read from it, does not
/// hold** (SKEIN-2103), by its place in the manifest: a field another skein writes and this one has
/// no place for. `None` when there is none. One that says nothing (empty, `false`, `null`) is no
/// loss.
fn said_and_not_known(payload: &[u8], note: &RepoNote) -> Option<String> {
    use serde_json::Value;
    fn compare(said: &Value, held: &Value, at: &str, missing: &mut Vec<String>) {
        let Value::Object(fields) = said else {
            return;
        };
        for (name, value) in fields {
            let at = match at {
                "" => plain(name),
                at => format!("{at}.{}", plain(name)),
            };
            let nothing = match value {
                Value::Null | Value::Bool(false) => true,
                Value::String(s) => s.is_empty(),
                Value::Array(a) => a.is_empty(),
                Value::Object(o) => o.is_empty(),
                _ => false,
            };
            match held.get(name) {
                _ if nothing => {}
                Some(held) => compare(value, held, &at, missing),
                None => missing.push(at),
            }
        }
    }
    let said: Value = serde_json::from_slice(payload).ok()?;
    let mut missing = Vec::new();
    let held = serde_json::to_value(note).ok()?;
    compare(&said["repo"], &held, "", &mut missing);
    (!missing.is_empty()).then(|| super::send::listed(&missing))
}

/// Where an import lands each unit: on the disk it belongs to, and nowhere a unit of another repo
/// or another box would be.
struct Import {
    home: PathBuf,
    fleet: PathBuf,
    id: String,
    boxes: Vec<String>,
}

impl Import {
    /// The import of repo `id` with `boxes` on this machine.
    fn here(id: &str, boxes: &[String]) -> Import {
        Import {
            home: PathBuf::from(resolved(&skein_home().to_string_lossy())),
            fleet: PathBuf::from(fleet_root()),
            id: id.to_string(),
            boxes: boxes.to_vec(),
        }
    }
    fn work_home(&self) -> PathBuf {
        crate::state::home::imports(&self.home).join(&self.id)
    }
    fn work_fleet(&self) -> PathBuf {
        self.fleet.join(IMPORT_DIR).join(&self.id)
    }
    fn receipt(&self) -> PathBuf {
        crate::state::home::import_receipt(&self.home, &self.id)
    }
    /// Whether an earlier import here stopped part-way ([`Import::stands`]). A receipt that cannot
    /// be read counts: it does not say the import finished.
    fn unfinished(&self) -> bool {
        match fs::read(self.receipt()) {
            Ok(text) => !serde_json::from_slice::<Receipt>(&text)
                .is_ok_and(|receipt| !self.stands(&receipt)),
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        }
    }

    /// Whether `receipt` is of an import still to finish: not complete, and it has just begun or
    /// something it placed is here. One whose files are all gone has nothing to finish: the import
    /// ended after it wrote the repo's row and before it marked its receipt, and the repo has since
    /// left (SKEIN-2094).
    fn stands(&self, receipt: &Receipt) -> bool {
        let of_receipt = Import {
            home: self.home.clone(),
            fleet: self.fleet.clone(),
            id: self.id.clone(),
            // The boxes that import brought, which may not be this one's.
            boxes: (receipt.done.iter())
                .filter_map(|d| Some(d.name.split_once(':')?.1.to_string()))
                .collect(),
        };
        let placed = |name: &str| {
            (of_receipt.placed_by(name).iter()).any(|path| fs::symlink_metadata(path).is_ok())
        };
        !receipt.complete
            && (receipt.done.is_empty()
                || receipt.publishing.is_some()
                || receipt.done.iter().any(|d| placed(&d.name)))
    }

    /// The paths unit `name` places when it lands: what [`already_here`] finds before an import
    /// begins, and what [`discard`] takes back when one fails. None for a name not of this repo.
    fn placed_by(&self, name: &str) -> Vec<PathBuf> {
        self.parts_of(name)
            .map(|(part, of)| belongs::at(&self.home, &self.fleet, part, of))
            .collect()
    }

    /// The rows unit `name` lands, what the manifest tells of a box with its state's, and the box
    /// or repo they are of. None for a name not of this repo.
    fn parts_of<'a>(&self, name: &'a str) -> impl Iterator<Item = (&'static Part, &'a str)> {
        let (unit, of) = name.split_once(':').unwrap_or_default();
        let ours = match unit {
            "repo" | "repo-state" => of == self.id,
            _ => self.boxes.iter().any(|b| b == of),
        };
        belongs::all()
            .filter(move |part| ours && unit_of(part) == unit)
            .filter(|part| !matches!(part.with_repo, Moves::Stays(_)))
            .map(move |part| (part, of))
    }

    /// Every unit name a bundle of this repo holds.
    fn unit_names(&self) -> Vec<String> {
        let id = &self.id;
        let mut names = vec![format!("repo:{id}"), format!("repo-state:{id}")];
        for key in &self.boxes {
            names.push(format!("box:{key}"));
            names.push(format!("box-state:{key}"));
        }
        names
    }

    /// The paths, under the stage, a unit of this name may hold, or why the name is not one of
    /// this repo's units.
    fn allowed(&self, name: &str) -> Result<Vec<PathBuf>, String> {
        let paths: Vec<PathBuf> = self
            .parts_of(name)
            .filter(|(part, _)| part.with_repo == Moves::Goes)
            // All of a box's own directory: another skein may send more of it than this one knows.
            .map(|(part, of)| match part.in_box_dir() {
                Some(_) => PathBuf::from(format!("home/boxes/{of}")),
                None => PathBuf::from(part.tar(of)),
            })
            .collect();
        match paths.is_empty() {
            true => Err(format!(
                "the unit {} is not one of {}'s",
                plain(name),
                self.id
            )),
            false => Ok(paths),
        }
    }
}

/// Whether everything under `stage` is one of `allowed` or inside one, reached only through the
/// directories that lead to them.
fn confined(stage: &Path, at: &Path, allowed: &[PathBuf]) -> Result<(), String> {
    for name in sorted_names(&stage.join(at))? {
        let rel = at.join(&name);
        if allowed.contains(&rel) {
            continue;
        }
        let leads_on = allowed.iter().any(|a| a.starts_with(&rel) && a != &rel);
        if leads_on && real_dir(&stage.join(&rel)) {
            confined(stage, &rel, allowed)?;
            continue;
        }
        return Err(format!(
            "it holds {}, which is not this unit's to write",
            plain(&rel.to_string_lossy())
        ));
    }
    Ok(())
}

impl Landing for Import {
    fn stage(&self, name: &str) -> PathBuf {
        if name.starts_with("box:") {
            self.work_fleet().join("stage")
        } else {
            self.work_home().join("stage")
        }
    }
    fn root(&self, top: &str) -> Option<PathBuf> {
        match top {
            "home" => Some(self.home.clone()),
            "fleet" => Some(self.fleet.clone()),
            _ => None,
        }
    }
    fn admit(&self, name: &str, stage: &Path) -> Result<(), String> {
        let allowed = self.allowed(name)?;
        confined(stage, Path::new(""), &allowed)
            .map_err(|why| format!("the unit {} was refused: {why}", plain(name)))
    }
    fn save(&self, receipt: &Receipt) -> Result<(), String> {
        fs::create_dir_all(self.work_home())
            .map_err(|e| format!("creating {}: {e}", self.work_home().display()))?;
        write_receipt(&self.receipt(), receipt)
    }
}

/// **Why this machine would refuse to import repo `id` with `boxes`, before a byte of it is sent**
/// (`docs/designs/move-a-repo.md` §1): its Holds repos and boxes switch is off, it already has the
/// repo or files of it or its boxes, its boxes cannot land here ([`cannot_land`], `their_root` their
/// fleet root), or the disk either half lands on has less free than that half needs. The same checks [`receive_repo`] makes once the bundle is here, asked by the machine it
/// leaves so that a refusal stops nothing there. `None` when it would go ahead.
pub fn import_refusal(
    id: &str,
    boxes: &[String],
    their_root: &str,
    home_bytes: u64,
    fleet_bytes: u64,
) -> Option<String> {
    if let Some(why) = crate::config::holds_refusal() {
        return Some(format!("{why}, then move {id} again."));
    }
    let machine = crate::fence::machine_name();
    if !valid_name(id) || boxes.iter().any(|key| !valid_name(key)) {
        return Some(format!(
            "{machine} was asked to take a repo whose name it cannot use."
        ));
    }
    // A machine that does not say its fleet root is refused by the import, as it was.
    if !their_root.is_empty() {
        if let Some(why) = cannot_land(id, boxes, their_root) {
            return Some(format!("{why} So {id} was not moved to {machine}."));
        }
    }
    let repos = match load_repos() {
        Ok(repos) => repos,
        Err(why) => return Some(format!("On {machine}, {why}, so {id} was not moved.")),
    };
    if repos.iter().any(|r| r.id == id) {
        return Some(format!(
            "{machine} already has a repo called {id}, so it was not moved: importing it under a \
             second name would rename every box. Remove it there first, then move it again."
        ));
    }
    let import = Import::here(id, boxes);
    // Only an import kept for a rerun of the same file leaves an unfinished receipt: every other
    // failure takes back what it placed ([`discard`]), and so does [`take_back_import`] for one that
    // was cut off with skein. A finished one says nothing of the next.
    if import.unfinished() {
        if matches!(importing_alone(&import), Ok(None)) {
            return Some(format!(
                "{machine} is importing {id} now, so it was not moved. Wait until that import has \
                 ended."
            ));
        }
        return Some(format!(
            "{machine} holds part of an earlier import of {id}, kept so that importing the \
             same file there again finishes it, so it was not moved. Finish \
             that import there, or remove {} there, then move it again.",
            kept_import(&import)
        ));
    }
    let found = already_here(&import);
    if !found.is_empty() {
        return Some(format!(
            "{machine} already has files of {id} or of its boxes, so it was not moved: {}.{} \
             Remove them there first, then move it again.",
            super::send::listed(&found),
            crate::repos::whose_files(id)
        ));
    }
    for (dir, bytes) in room_asked(&import.home, home_bytes, &import.fleet, fleet_bytes) {
        let need = bytes.div_ceil(1024);
        match available_kb(dir) {
            Some(free) if free >= need => {}
            Some(free) => {
                return Some(format!(
                    "{machine} has {} free and {id} needs about {}, so it was not moved. Free \
                     room there, then move it again.",
                    human(free),
                    human(need)
                ))
            }
            None => {
                return Some(format!(
                    "{machine} could not read how much room it has, so {id} was not moved."
                ))
            }
        }
    }
    None
}

/// Why `boxes`, which ran under the fleet root `their_root`, can never be boxes of `id` here, however
/// they are carried: one that is not named as a box of `id`, or a fleet root that is not this one's.
fn cannot_land(id: &str, boxes: &[String], their_root: &str) -> Option<String> {
    let of_id = |key: &str| valid_name(key) && key.starts_with(&format!("{id}-"));
    if let Some(key) = boxes.iter().find(|key| !of_id(key)) {
        return Some(format!(
            "{:?} is not the name of a box of {id}, which begins with {id}-.",
            plain(key)
        ));
    }
    let fleet = fleet_root();
    // A repo with no boxes places nothing under the fleet root, so where the two machines keep
    // their boxes does not matter to it.
    (!boxes.is_empty() && resolved(&fleet) != resolved(their_root)).then(|| {
        format!(
            "{id}'s boxes ran under {} and this machine's boxes run under {fleet}. A box's checkout \
             must land at the path it had, or its git worktrees point at nothing. Run both \
             machines with the same fleet root.",
            plain(their_root)
        )
    })
}

/// Why the row `note` brings can never be a repo's here: its store is not the one skein makes for
/// that repo, which goes with it, or its address is a path, which was one on the machine it left.
fn row_cannot_land(note: &RepoNote) -> Option<String> {
    let id = &note.row.id;
    let own = below(&note.row.store, &note.home).and_then(|rest| {
        let name = rest.strip_prefix(&format!("/repos/{id}/store/"))?;
        (!name.contains('/') && !matches!(name, "" | "." | "..")).then_some(())
    });
    if own.is_none() {
        return Some(format!(
            "{id}'s store is said to be at {:?}, which is not where skein keeps the store of {id}.",
            plain(&note.row.store)
        ));
    }
    let source = note.row.source.trim();
    let path = !note.row.machine_only && !source.is_empty() && !crate::repos::is_address(source);
    path.then(|| {
        format!(
            "{id} is said to come from {:?}, which is not a repository's address, so nothing here \
             could fetch it. Remove it there and add it by its https:// address, then move it.",
            plain(source)
        )
    })
}

/// Why a directory of repo `row`'s that skein mounts or runs git in is not one here: a link in its
/// place would be another's.
fn not_its_own_dir(row: &Repo, import: &Import) -> Option<String> {
    let own = crate::state::home::repo(&import.home, &import.id);
    let store = crate::state::home::repo_store(&import.home, &import.id);
    let mirror = crate::state::home::repo_mirror(&import.home, &import.id);
    let master = crate::state::home::repo_master(&import.home, &import.id);
    let data = Path::new(&row.store)
        .file_name()
        .map(|name| store.join(name));
    [Some(own), Some(store), data, Some(mirror), Some(master)]
        .into_iter()
        .flatten()
        .find(|at| fs::symlink_metadata(at).is_ok() && !real_dir(at))
        .map(|at| format!("{} is not a directory", plain(&at.to_string_lossy())))
}

/// What of repo `id` or its boxes is already on this machine, said as the refusal says it.
fn already_here(import: &Import) -> Vec<String> {
    let mut paths: Vec<PathBuf> = import
        .unit_names()
        .iter()
        .flat_map(|name| import.placed_by(name))
        .collect();
    // A placement record never travels, but one here means a box of that key runs here.
    for key in &import.boxes {
        paths.push(crate::state::places::record(&import.home, key));
    }
    paths
        .into_iter()
        .filter(|path| fs::symlink_metadata(path).is_ok())
        .map(|path| path.display().to_string())
        .collect()
}

/// What a person removes to clear an import of `id` that was kept for a rerun to finish: its work
/// folders and what it placed, said as a refusal lists them.
fn kept_import(import: &Import) -> String {
    let mut paths: Vec<String> = [import.work_home(), import.work_fleet()]
        .into_iter()
        .filter(|path| fs::symlink_metadata(path).is_ok())
        .map(|path| path.display().to_string())
        .collect();
    paths.extend(already_here(import));
    super::send::listed(&paths)
}

/// **Take back what a failed import placed**, so this machine can take the next move of the repo
/// (SKEIN-1833): each unit the receipt says was placed or was being placed, then both work folders,
/// which hold the stages and the receipt. Every path it removes was missing when the import began,
/// which [`already_here`] checked before the first receipt was written. Answers the sentence the
/// refusal ends with: what was removed, or what could not be and must go by hand.
fn discard(import: &Import, manifest: &Manifest, receipt: &Receipt) -> String {
    let id = &import.id;
    let mut names: Vec<&str> = receipt.done.iter().map(|d| d.name.as_str()).collect();
    if let Some(line) = receipt
        .publishing
        .and_then(|index| manifest.units.get(index as usize))
    {
        names.push(&line.name);
    }
    let mut paths: Vec<PathBuf> = names
        .iter()
        .flat_map(|name| import.placed_by(name))
        .collect();
    paths.push(import.work_home());
    paths.push(import.work_fleet());
    let mut left = Vec::new();
    let mut first = String::new();
    for path in paths {
        if let Err(why) = crate::fleet::depot::remove_tree(&path) {
            if first.is_empty() {
                first = why;
            }
            left.push(path.display().to_string());
        }
    }
    // A box's folder under the home that its state unit made, now empty; one holding anything else
    // was not this import's and stays.
    for key in &import.boxes {
        let _ = fs::remove_dir(crate::state::boxes::of_box(&import.home, key));
    }
    if left.is_empty() {
        return format!(
            " What of {id} had been placed here was removed, so {id} can be moved here again."
        );
    }
    format!(
        " What of {id} had been placed here was removed, except {}, which could not be ({}): \
         remove it here before {id} is moved here again.",
        super::send::listed(&left),
        plain(&first)
    )
}

/// The row as this machine keeps it: archived, with no move of its own, its paths under the home
/// it left rewritten for this one, the identity here that reaches it, if exactly one does
/// ([`crate::gitgate::identity_on_arrival`]), and the tracker connection this machine has for the
/// same gateway, or that gateway kept for its page to offer when it has none. Asks GitHub.
fn row_for_here(note: &RepoNote, home: &Path, bundle: &str) -> Result<Repo, String> {
    let mut row = note.row.clone();
    row.archived = true;
    row.moving = None;
    row.to_start.clear();
    // Started on arrival: the boxes that were running when the move began, and are in the bundle.
    let start = note
        .row
        .moving
        .as_ref()
        .map(|m| m.running.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|key| note.boxes.contains(key))
        .collect();
    row.arrival = Some(Arrival {
        bundle: bundle.to_string(),
        checked_at: chrono::Utc::now().to_rfc3339(),
        start,
    });
    let here = home.to_string_lossy().into_owned();
    if let Some(rest) = below(&row.store, &note.home) {
        row.store = format!("{here}{rest}");
    }
    // Its identity there is that machine's: chosen here as an add chooses one (SKEIN-1751).
    crate::gitgate::identity_on_arrival(&mut row);
    row.sync_connection = connection_for(&note.gateway)?.unwrap_or_default();
    // Tracked there at a gateway no connection here is for: kept, so its page offers to connect one.
    row.tracker_gateway = match row.sync_connection.is_empty() {
        true => note.gateway.clone(),
        false => String::new(),
    };
    Ok(row)
}

/// **Import the repo in the bundle at `file` into this running skein, archived until it is
/// checked** (`docs/designs/move-a-repo.md` §5).
///
/// Refused, with nothing written, when the bundle is not one repo's, comes from another format or
/// volume schema, left a different fleet root, or names a repo or a box this machine already has.
/// Each unit is staged on the disk it lands on, checked by its hash and by the paths it may write,
/// then moved into place, with a receipt so a rerun continues. The repo's row is written last and
/// archived, so nothing of it can start while it is half here.
///
/// An import that fails once it has begun takes back what it placed ([`discard`]), so the next move
/// of the repo is taken, except where a rerun of this same file finishes it: a file cut short, or
/// this machine set to hold no repos while it ran. Those keep their receipt, and the refusal of the
/// next move names the rerun and the paths ([`import_refusal`]).
pub fn receive_repo(file: &str) -> Result<String, String> {
    receive(file, Rerun::SameFile)
}

/// **Import a bundle that is removed once the import ends**, as the link between machines does
/// with what it was sent (`src/bin/skein-server/repomove.rs`): nothing can run it again, so every
/// failure takes back what it placed, the cut file and the switch included.
pub fn receive_repo_once(file: &str) -> Result<String, String> {
    receive(file, Rerun::Never)
}

/// The manifest of the bundle at `file` and its digest, which is what names the bundle.
fn manifest_of(file: &Path) -> Option<(Manifest, String)> {
    let bundle = fs::File::open(file).ok()?;
    let mut reader = BundleReader::open(BufReader::new(bundle)).ok()?;
    let (payload, digest) = reader.frame(KIND_MANIFEST, "the manifest").ok()?;
    Some((parse(&payload, "the manifest").ok()?, hex(&digest)))
}

/// The id of the repo in the bundle at `file`.
pub fn repo_in_bundle(file: &Path) -> Option<String> {
    Some(manifest_of(file)?.0.repo?.row.id)
}

/// **Take back what an import of the bundle at `file` placed before it was cut off with the program
/// that ran it** (SKEIN-2081), as one that failed takes it back ([`discard`]), so the repo's next
/// move is taken. Only for a bundle nothing imports now. `None` when there is nothing to take back:
/// the import never began, or its repo is registered here, which it is only once it is whole.
pub fn take_back_import(file: &Path) -> Option<String> {
    let (manifest, digest) = manifest_of(file)?;
    let note = manifest.repo.as_ref()?;
    let id = &note.row.id;
    let named = std::iter::once(id).chain(&note.boxes);
    // A list that cannot be read may hold the repo.
    let registered = crate::repos::read_repos_or_why().map(|all| all.iter().any(|r| r.id == *id));
    if !named.into_iter().all(|name| valid_name(name)) || registered != Ok(false) {
        return None;
    }
    let import = Import::here(id, &note.boxes);
    let _alone = importing_alone(&import).ok()??;
    let receipt: Receipt = serde_json::from_slice(&fs::read(import.receipt()).ok()?).ok()?;
    if receipt.bundle != digest || receipt.complete {
        return None;
    }
    Some(format!(
        "an import of {id} was cut off when skein stopped here.{}",
        discard(&import, &manifest, &receipt)
    ))
}

/// The lock one import of `import`'s repo holds from its first look at what is here to its end;
/// `None` while another holds it.
fn importing_alone(import: &Import) -> Result<Option<locks::Held>, String> {
    locks::take_within(
        &locks::repo_import(&import.home, &import.id),
        Duration::ZERO,
    )
}

/// Whether the file an import reads can be imported again to finish it.
#[derive(Clone, Copy, PartialEq)]
enum Rerun {
    SameFile,
    Never,
}

/// Why an import that had begun stopped, and whether what it placed stays. A plain `String` error
/// converts to [`Unlanded::Discard`], so a return added later takes back what it placed unless it
/// says otherwise.
enum Unlanded {
    /// Kept for a rerun of the same file, or because it is a registered repo's.
    Kept(String),
    /// Taken back by [`discard`].
    Discard(String),
}

impl From<String> for Unlanded {
    fn from(why: String) -> Self {
        Unlanded::Discard(why)
    }
}

fn receive(file: &str, rerun: Rerun) -> Result<String, String> {
    // Before anything is read or staged, and again where the row is recorded, under the repo
    // list's lock, so a switch turned off during the import refuses the record ([`record_row`]).
    if let Some(why) = crate::config::holds_refusal() {
        return Err(why);
    }
    if super::seal::is_sealed(Path::new(file)) {
        return Err(format!(
            "{file} is sealed, so nothing was imported: run `skein migrate unseal <sealed-file> \
             <bundle>` and import the bundle it writes."
        ));
    }
    let bundle = fs::File::open(file).map_err(|e| format!("opening {file}: {e}"))?;
    let flatten = |stop: Stop| match stop {
        Stop::Cut(why) | Stop::Bad(why) => format!("{file}: {why}. Nothing was imported."),
    };
    let mut reader =
        BundleReader::open(BufReader::with_capacity(64 * 1024, bundle)).map_err(flatten)?;
    let (payload, digest) = reader
        .frame(KIND_MANIFEST, "the manifest")
        .map_err(flatten)?;
    let manifest: Manifest = parse(&payload, "the manifest").map_err(flatten)?;
    if manifest.format != FORMAT
        || manifest.volume_schema != schema_of(&crate::config::canonical_home()).unwrap_or(SCHEMA)
    {
        return Err(format!(
            "{file} was written by a skein whose bundle format is {} and volume schema {}, and \
             this one reads format {FORMAT} and schema {SCHEMA}. Update the older machine first, \
             then pack the repo again. Nothing was imported.",
            manifest.format, manifest.volume_schema
        ));
    }
    let Some(note) = manifest.repo.clone() else {
        return Err(format!(
            "{file} holds a whole skein, not one repo, so nothing was imported: a whole skein \
             is restored into an empty home, not imported into a running one."
        ));
    };
    if let Some(why) = said_and_not_known(&payload, &note) {
        return Err(format!(
            "{file} says {why} of its repo, which this skein does not know, so nothing was \
             imported: it would have been lost. Update the older of the two machines, then pack \
             the repo again."
        ));
    }
    let id = note.row.id.clone();
    if !valid_name(&id) {
        return Err(format!(
            "{file} names the repo {:?}, which is not a usable id. Nothing was imported. Pack \
             the repo again on the machine it left, with Move to another machine… on its page, \
             and import that file.",
            plain(&id)
        ));
    }
    if let Some(why) =
        cannot_land(&id, &note.boxes, &note.fleet_root).or_else(|| row_cannot_land(&note))
    {
        return Err(format!("{file}: {why} Nothing was imported."));
    }
    let import = Import::here(&id, &note.boxes);
    // Until this returns: two imports would share the receipt and the stage, and one that fails
    // takes back what the other placed.
    let Some(_alone) = importing_alone(&import)? else {
        return Err(format!(
            "{id} is being imported here already, so nothing more was imported. Wait until that \
             import has ended."
        ));
    };
    let bundle_id = hex(&digest);
    let registered = load_repos()?.iter().any(|r| r.id == id);

    let held: Option<Receipt> = match fs::read(import.receipt()) {
        Ok(text) => Some(serde_json::from_slice(&text).map_err(|_| {
            format!(
                "{} cannot be read, so nothing was imported. Move it aside to start the \
                 import again.",
                import.receipt().display()
            )
        })?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("reading {}: {e}", import.receipt().display())),
    };
    // A receipt of a repo that is here answers only for its own file, and one of a repo that is not
    // only while it still has something to finish. The repo may have moved on since and be coming
    // back (SKEIN-2075).
    let held = held.filter(|r| match registered {
        true => r.bundle == bundle_id,
        false => import.stands(r),
    });
    let (mut receipt, fresh) = match held {
        Some(receipt) => {
            if receipt.bundle != bundle_id {
                return Err(format!(
                    "{} holds part of an import of {id} from another file, so nothing was \
                     imported. Finish that one by importing that file again, or remove {}, then \
                     import again.",
                    import.work_home().display(),
                    kept_import(&import)
                ));
            }
            if receipt.complete {
                return Err(format!(
                    "{id} was already imported from {file}. It is on the repo page, archived."
                ));
            }
            (receipt, false)
        }
        None => {
            if registered {
                return Err(format!(
                    "{id} is already a repo on this machine, so nothing was imported: importing it \
                     under a second name would rename every box. Remove it here first, then \
                     import again."
                ));
            }
            let found = already_here(&import);
            if !found.is_empty() {
                return Err(format!(
                    "this machine already has files of {id} or of its boxes, so nothing was \
                     imported: {}.{} Remove those files here first, then import again.",
                    super::send::listed(&found),
                    crate::repos::whose_files(&id)
                ));
            }
            let (mut home_kb, mut fleet_kb) = (0u64, 0u64);
            for line in &manifest.units {
                let kb = line.bytes.div_ceil(1024);
                if line.name.starts_with("box:") {
                    fleet_kb += kb;
                } else {
                    home_kb += kb;
                }
            }
            for (dir, need) in room_asked(&import.home, home_kb, &import.fleet, fleet_kb) {
                match available_kb(dir) {
                    Some(free) if free >= need => {}
                    Some(free) => {
                        return Err(format!(
                            "importing {id} needs {} on the disk of {} and it has {} free. Free \
                             room there, then import again. Nothing was imported.",
                            human(need),
                            dir.display(),
                            human(free)
                        ))
                    }
                    None => {
                        return Err(format!(
                            "the free space at {} could not be read. Nothing was imported. \
                             Check that it exists and its disk is mounted, then import again.",
                            dir.display()
                        ))
                    }
                }
            }
            let receipt = Receipt {
                bundle: bundle_id,
                ..Receipt::default()
            };
            (receipt, true)
        }
    };

    // From here the import has begun, and a failure takes back what it placed unless it is kept
    // (SKEIN-1833). A row already here is a rerun finishing a registered repo, whose files are that
    // repo's, so nothing is taken back then.
    let landed = land(
        file,
        &manifest,
        &note,
        &import,
        &mut reader,
        &mut receipt,
        fresh,
        registered,
        rerun,
    );
    match landed {
        Ok(said) => Ok(said),
        Err(Unlanded::Kept(why)) => Err(why),
        Err(Unlanded::Discard(why)) if registered => Err(why),
        Err(Unlanded::Discard(why)) => {
            Err(format!("{why}{}", discard(&import, &manifest, &receipt)))
        }
    }
}

/// The import from its first receipt on: each unit into place, the remotes, the check, the row.
#[allow(clippy::too_many_arguments)]
fn land<R: std::io::Read + std::io::Seek>(
    file: &str,
    manifest: &Manifest,
    note: &RepoNote,
    import: &Import,
    reader: &mut BundleReader<R>,
    receipt: &mut Receipt,
    fresh: bool,
    registered: bool,
    rerun: Rerun,
) -> Result<String, Unlanded> {
    let id = &import.id;
    if fresh {
        import.save(receipt)?;
    }
    let total = manifest.units.len();
    let mut finished = 0;
    let outcome = match walk_units(reader, manifest, import, receipt, &mut finished) {
        Ok(outcome) => outcome,
        Err(Stop::Cut(why)) if rerun == Rerun::SameFile => {
            return Err(Unlanded::Kept(format!(
                "{file} is incomplete: {why}. {finished} of {total} unit(s) are checked and in \
                 place. Run this again with a complete copy of the same file and it continues \
                 from there. {id} is not registered here until every unit is."
            )))
        }
        Err(Stop::Cut(why)) => {
            return Err(Unlanded::Discard(format!(
                "the repo arrived incomplete: {why}. {id} is not registered here."
            )))
        }
        Err(Stop::Bad(why)) => {
            return Err(Unlanded::Discard(format!(
                "refused: {why}. {id} is not registered here. Pack it again on the machine it \
                 left, with Move to another machine… on its page, and import that file."
            )))
        }
    };

    // Its remotes for this home, then the check, both before the row: a copy that does not check
    // out is never registered, so nothing of it can start.
    let rewritten = rewrite_remotes(note, import)?;
    let checked = check_copy(note, import).map_err(|why| {
        format!(
            "{id} did not check out here: {why}. It is not registered, so nothing of it can \
             start. On the machine it left, Unarchive, on its page, calls the move off."
        )
    })?;

    // Last, and archived: nothing of the repo can start before every unit is here and checked,
    // nor before the machine it left has recorded the arrival (`crate::repos::finish_arrival`).
    let row = row_for_here(note, &import.home, &receipt.bundle)?;
    let code = arrival_code(&receipt.bundle);
    let start_said = match row.arrival.as_ref().map(|a| a.start.as_slice()) {
        Some([]) | None => "None of its boxes was running there, so none is started.".to_string(),
        Some(start) => format!("It starts {}, which were running there.", start.join(", ")),
    };
    let mut settled_said = arrival_settled(&row);
    // A rerun that finishes a registered repo finds what its owner chose since.
    if !registered {
        settled_said.push_str(&write_told(note, import)?);
    }
    record_row(row, registered, rerun)?;
    if !registered {
        // None was wired up here, and the token at its name is another machine's.
        for key in &import.boxes {
            crate::tracking::record_holds_none(key);
        }
    }
    // Registered now: what follows never takes back the repo's files.
    receipt.complete = true;
    import.save(receipt).map_err(Unlanded::Kept)?;
    clear_stage(&import.work_home().join("stage")).map_err(Unlanded::Kept)?;
    clear_stage(&import.work_fleet()).map_err(Unlanded::Kept)?;

    let boxes_said = match note.boxes.len() {
        0 => "no boxes".to_string(),
        n => format!("{n} box(es): {}", note.boxes.join(", ")),
    };
    let remotes_said = match rewritten {
        0 => String::new(),
        n => format!(" {n} git config file(s) had their remotes pointed at this home."),
    };
    Ok(format!(
        "Imported {id} with {boxes_said}.\n{total} of {total} unit(s) checked by SHA-256 ({} \
         placed now, {} already in place); {checked}.{remotes_said}\nIt is archived here until \
         the machine it left records the move. On that machine, type this code into Record the \
         arrival, on {id}'s page:\n  {code}\nIt answers with a code, which Start it here, on \
         {id}'s page here, takes.\n{start_said} {settled_said} Tokens and logins never travel.\n{}",
        outcome.taken,
        outcome.skipped,
        left_out_text(&outcome.closing.left_out),
    ))
}

/// What the import chose here for the identity and the tracker of `row`, and what it left for its
/// page to ask (SKEIN-1751), in the sentences the import ends with.
fn arrival_settled(row: &Repo) -> String {
    let identity = match (&row.identity, row.identity_note.trim()) {
        (Some(chosen), _) => {
            format!("It acts as {chosen} here, the one identity here that reaches it.")
        }
        (None, "") if row.no_identity => {
            "It is set to No identity, as it was there, so its boxes get no GitHub token."
                .to_string()
        }
        (None, "") => {
            "It acts as no GitHub identity here until one is given it on its page.".to_string()
        }
        (None, note) => format!(
            "{note} Pick one on its page, or No identity; until then its boxes get no GitHub token."
        ),
    };
    let tracker = match (row.sync_connection.trim(), row.tracker_gateway.trim()) {
        ("", "") => String::new(),
        ("", gateway) => format!(
            " Its work was tracked at {gateway} there and no connection here is for that gateway, \
             so its boxes claim no work until one is connected on its page."
        ),
        (conn, _) => format!(
            " Its work is tracked here through {conn}, the connection for the same gateway."
        ),
    };
    format!("{identity}{tracker}")
}

/// Write the imported repo's row, under the repo list's lock, unless this machine was set to hold
/// no repos while the import ran (`repos::unless_holding` takes the same lock, so the switch and
/// the row cannot both land) or another add took the id. `registered` says the row was already
/// here when the import began, a rerun that finishes one. The switch keeps the files for the same
/// file to finish when it can be run again; another add of the id keeps them always, since its
/// repo may now hold the same paths.
fn record_row(row: Repo, registered: bool, rerun: Rerun) -> Result<(), Unlanded> {
    let id = row.id.clone();
    let mut refused = None;
    update_repos(|repos| {
        if let Some(why) = crate::config::holds_refusal() {
            refused = Some(match rerun {
                Rerun::SameFile => Unlanded::Kept(format!(
                    "{why}. {id}'s files are in place and it is not registered here: turn the \
                     switch back on and import the same file again to finish it."
                )),
                Rerun::Never => Unlanded::Discard(format!("{why}. {id} is not registered here.")),
            });
            return Err(String::new());
        }
        if repos.iter().any(|r| r.id == id) {
            if registered {
                return Ok(());
            }
            refused = Some(Unlanded::Kept(format!(
                "{id} was registered here while it was being imported, so its row was not \
                 written. Its files are in place."
            )));
            return Err(String::new());
        }
        repos.push(row);
        Ok(())
    })
    .map_err(|why| refused.unwrap_or(Unlanded::Discard(why)))
}

/// A config value that names `old`'s mirror or master copy, said for `here` instead; `None` for any
/// other value, which is left exactly alone.
fn moved_url(value: &str, olds: &[String], here: &str) -> Option<String> {
    let bare = value.trim_end_matches('/');
    olds.iter().find_map(|old| {
        ["mirror", "master"]
            .into_iter()
            .find(|part| bare == format!("{old}/{part}"))
            .map(|part| format!("{here}/{part}"))
    })
}

/// `text`, a git config, with every `url` or `pushurl` that names the old home's mirror or master
/// copy of the repo rewritten for this home, and how many were.
pub(super) fn rewrite_urls(text: &str, olds: &[String], here: &str) -> (String, usize) {
    let mut count = 0;
    let out = text
        .split_inclusive('\n')
        .map(|line| {
            let Some((key, value)) = line.split_once('=') else {
                return line.to_string();
            };
            let key_word = key.trim();
            if !key_word.eq_ignore_ascii_case("url") && !key_word.eq_ignore_ascii_case("pushurl") {
                return line.to_string();
            }
            match moved_url(value.trim(), olds, here) {
                Some(new) => {
                    count += 1;
                    let end = &line[line.trim_end_matches(['\n', '\r']).len()..];
                    format!("{key}= {new}{end}")
                }
                None => line.to_string(),
            }
        })
        .collect();
    (out, count)
}

/// **Point the moved repo's git remotes at this home** (SKEIN-1755): each box's checkout names the
/// mirror as `local` and, for a machine-only repo, the master copy as `origin`, both by the path
/// they had under the home it left; and a machine-only repo's mirror fetches from its master copy
/// by that path too. Rewritten as text and never by running git, since a box can write its own
/// config. Only a value that is exactly one of those paths changes, so a remote somebody pointed
/// elsewhere is left alone. Answers how many files changed; running it again changes none.
fn rewrite_remotes(note: &RepoNote, import: &Import) -> Result<usize, String> {
    let id = &import.id;
    let here = format!(
        "{}/repos/{id}",
        skein_home().to_string_lossy().trim_end_matches('/')
    );
    let mut olds: Vec<String> = Vec::new();
    for home in [&note.home, &note.home_spelled] {
        let old = format!("{}/repos/{id}", home.trim_end_matches('/'));
        if !home.is_empty() && old != here && !olds.contains(&old) {
            olds.push(old);
        }
    }
    if olds.is_empty() {
        return Ok(0);
    }
    let mut files = vec![(crate::state::home::repo(&import.home, id), "mirror/config")];
    let boxes = import.boxes.iter();
    files.extend(boxes.map(|key| (import.fleet.join(key), CHECKOUT_CONFIG)));
    let mut changed = 0;
    for (from, file) in files {
        let count = rewrite_config(&from, file, true, |text| rewrite_urls(text, &olds, &here))?;
        changed += usize::from(count > 0);
    }
    Ok(changed)
}

/// **Check the copy here before it is registered** (`docs/designs/move-a-repo.md` §6): every unit
/// was checked by its hash as it landed; then every object of the mirror, which is skein's own
/// repository and is made so first ([`crate::repos::settle_arrived_mirror`]), read by git, and every
/// box's branch heads against those the bundle recorded. Answers what was
/// checked, as the import's report says it.
fn check_copy(note: &RepoNote, import: &Import) -> Result<String, String> {
    let mirror = crate::state::home::repo_mirror(&import.home, &import.id);
    if let Some(why) = not_its_own_dir(&note.row, import) {
        return Err(why);
    }
    crate::repos::settle_arrived_mirror(&note.row, &mirror)?;
    let fsck = if mirror.join("HEAD").is_file() && mirror.join("objects").is_dir() {
        // Every object its refs reach, read and hashed. Not `git fsck`, which also fails a commit
        // of long ago that was written badly, though git clones and fetches it (SKEIN-2159).
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(&mirror)
            .args(["rev-list", "--all", "--objects", "--verify-objects"])
            .args(["--quiet", "--progress=Checking"])
            .env("GIT_TERMINAL_PROMPT", "0");
        // It says how far it is, so a mirror of any size has the time it takes.
        let out = output_while_heard(&mut command, Duration::from_secs(600))?;
        if !out.status.success() {
            let said = String::from_utf8_lossy(&out.stderr);
            // Its progress is on the same stream, each step of it after a carriage return.
            let first: Vec<&str> = said
                .split(['\n', '\r'])
                .filter(|l| !l.trim().is_empty() && !l.starts_with("Checking"))
                .take(3)
                .collect();
            return Err(format!(
                "git found its mirror damaged ({})",
                plain(&first.join("; "))
            ));
        }
        "git read every object of its mirror and found nothing wrong"
    } else {
        "it has no mirror to check, and its first box start makes one"
    };
    let mut count = 0;
    for key in &note.boxes {
        let packed = note.heads.get(key).cloned().unwrap_or_default();
        let git = import.fleet.join(key).join("tree/.git");
        let here = if real_dir(&git) {
            branch_heads(&git)
        } else {
            BTreeMap::new()
        };
        let names: std::collections::BTreeSet<&String> = packed.keys().chain(here.keys()).collect();
        for name in names {
            let (was, is) = (packed.get(name), here.get(name));
            if was != is {
                let branch = name.trim_start_matches("refs/heads/");
                let say = |sha: Option<&String>| match sha {
                    Some(sha) => format!("at {}", &sha[..sha.len().min(12)]),
                    None => "missing".to_string(),
                };
                return Err(format!(
                    "{key}'s branch {} is {} here and was {} when it was packed",
                    plain(branch),
                    say(is),
                    say(was)
                ));
            }
        }
        count += packed.len();
    }
    Ok(format!(
        "{fsck}, and the {count} branch head(s) of its boxes are as they were packed"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::tempdir;

    /// **A unit may write only its own paths, reached through real directories.**
    ///
    /// What fails it: [`confined`] accepting a sibling of an allowed path (a box's unit writing
    /// another box's state), an ancestor's loose file (`home/repos.json`), or a link standing where
    /// a directory on the way should be.
    #[test]
    fn a_unit_may_write_only_its_own_paths() {
        let stage = tempdir();
        let allowed = [
            PathBuf::from("home/boxes/web-one"),
            PathBuf::from("home/declared/web-one"),
        ];
        fs::create_dir_all(stage.join("home/boxes/web-one/claude-projects")).unwrap();
        fs::write(stage.join("home/boxes/web-one/rules.jsonl"), "").unwrap();
        assert!(confined(&stage, Path::new(""), &allowed).is_ok());

        fs::create_dir_all(stage.join("home/boxes/web-two")).unwrap();
        let why = confined(&stage, Path::new(""), &allowed).unwrap_err();
        assert!(why.contains("home/boxes/web-two"), "{why}");
        fs::remove_dir(stage.join("home/boxes/web-two")).unwrap();

        fs::write(stage.join("home/repos.json"), "[]").unwrap();
        assert!(confined(&stage, Path::new(""), &allowed).is_err());
        fs::remove_file(stage.join("home/repos.json")).unwrap();

        fs::remove_dir_all(stage.join("home/boxes")).unwrap();
        std::os::unix::fs::symlink("/elsewhere", stage.join("home/declared")).unwrap();
        assert!(confined(&stage, Path::new(""), &allowed).is_err());
    }

    /// **A pack refused for the state of the whole installation names what to do about it**
    /// (SKEIN-752): set `SKEIN_HOME` to where it moved, or clear the half-finished move.
    ///
    /// What fails it: either refusal stopping at "Nothing was written", as both once did.
    #[test]
    fn a_pack_refused_for_the_installation_names_the_next_step() {
        let _g = crate::testutil::env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let options = RepoSendOptions::default();
        fs::write(crate::state::home::migrating(&home), "").unwrap();
        let half = send_repo("acme", "/nowhere/acme.skein", &options).unwrap_err();
        assert!(
            half.contains("Delete it and move again")
                && half.contains(&crate::state::home::migrating(&home).display().to_string()),
            "{half}"
        );
        fs::remove_file(crate::state::home::migrating(&home)).unwrap();
        fs::write(crate::state::home::moved_to(&home), "/elsewhere/skein").unwrap();
        let moved = send_repo("acme", "/nowhere/acme.skein", &options).unwrap_err();
        assert!(
            moved.contains("Set SKEIN_HOME to it and run this again"),
            "{moved}"
        );
    }

    /// **A switch turned off while an import ran refuses its row with the switch's sentence, and
    /// writes nothing to the repo list** (SKEIN-1758).
    ///
    /// What fails it: [`record_row`] not asking `config::holds_refusal` (the row is written over
    /// the switch).
    #[test]
    fn a_row_is_refused_on_a_machine_set_to_hold_no_repos() {
        let _g = crate::testutil::env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        fs::write(
            crate::state::home::config(&home),
            r#"{"holds_repos":false}"#,
        )
        .unwrap();
        let said = crate::config::holds_refusal().expect("the switch is off");
        let row = Repo {
            id: "web".into(),
            archived: true,
            ..Default::default()
        };
        let Err(Unlanded::Kept(why)) = record_row(row.clone(), false, Rerun::SameFile) else {
            panic!("recorded over the switch, or its files not kept for the same file");
        };
        assert!(why.starts_with(&said), "{why}");
        assert!(why.contains("not registered here"), "{why}");
        assert!(
            load_repos().unwrap().is_empty(),
            "the row was written over the switch"
        );

        fs::write(crate::state::home::config(&home), r#"{"holds_repos":true}"#).unwrap();
        assert!(
            record_row(row, false, Rerun::SameFile).is_ok(),
            "refused with the switch on"
        );
        assert_eq!(load_repos().unwrap().len(), 1);
    }

    /// **A machine that once took a repo, and no longer has it, is asked to take it again and
    /// does; one that holds part of an import does not** (SKEIN-2075).
    ///
    /// What fails it: [`import_refusal`] taking any receipt for an import that stopped part-way.
    #[test]
    fn a_finished_import_does_not_refuse_the_next_move_of_the_repo() {
        let _g = crate::testutil::env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        let import = Import {
            home: PathBuf::from(resolved(&home.to_string_lossy())),
            fleet: PathBuf::from(fleet_root()),
            id: "web".into(),
            boxes: vec!["web-one".into()],
        };
        let mut receipt = Receipt {
            bundle: "the first move's".into(),
            complete: true,
            ..Receipt::default()
        };
        import.save(&receipt).unwrap();
        assert_eq!(import_refusal("web", &import.boxes, "", 0, 0), None);

        receipt.complete = false;
        import.save(&receipt).unwrap();
        let why =
            import_refusal("web", &import.boxes, "", 0, 0).expect("part of an import is here");
        assert!(why.contains("holds part of an earlier import"), "{why}");
        // While it still runs, nothing of it is to be removed.
        let _runs = locks::take(&locks::repo_import(&import.home, "web")).unwrap();
        let why = import_refusal("web", &import.boxes, "", 0, 0).expect("an import runs here");
        assert!(why.contains("is importing web now"), "{why}");
    }

    /// **A machine whose home and boxes share a disk is asked for room for both halves at once.**
    ///
    /// What fails it: [`room_asked`] asking each half of the disk as if the other did not land there.
    #[test]
    fn two_halves_on_one_disk_need_room_together() {
        let _g = crate::testutil::env_lock();
        let dir = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", dir.join("home"));
        env.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        env.set("SKEIN_TEST_DISK", "100 90 10");
        let ask = |mib: u64| import_refusal("web", &[], "", mib << 20, mib << 20);
        assert_eq!(ask(5), None);
        let why = ask(6).expect("12 MiB were let onto a disk with 10");
        assert!(why.contains("needs about"), "{why}");
    }

    /// **Boxes that can never land here are refused before anything is sent** (SKEIN-2159), by the
    /// check the import makes.
    ///
    /// What fails it: [`import_refusal`] not asking [`cannot_land`]: each is taken, and refused
    /// once the whole repo has been sent.
    #[test]
    fn boxes_that_cannot_land_here_are_refused_before_they_are_sent() {
        let _g = crate::testutil::env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        let ask = |key: &str, root: &str| import_refusal("web", &[key.into()], root, 0, 0);
        let here = fleet.to_string_lossy().into_owned();
        assert_eq!(ask("web-one", &here), None);
        assert_eq!(import_refusal("web", &[], "/elsewhere", 0, 0), None);
        let why = ask("web-one", "/elsewhere").expect("another fleet root was taken");
        assert!(why.contains("same fleet root"), "{why}");
        let why = ask("other-one", &here).expect("a box of another repo was taken");
        assert!(why.contains("is not the name of a box of web"), "{why}");
    }

    /// **The row lands archived, with no move of its own, its store under this home, and no
    /// identity from the other machine.**
    ///
    /// What fails it: the store left as it was, a store outside the old home rewritten, the move
    /// record or the identity carried over, or the row left unarchived.
    #[test]
    fn the_row_lands_archived_with_its_store_under_this_home() {
        let _g = crate::testutil::env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let mut row = Repo {
            id: "web".into(),
            store: "/old/skein/repos/web/store/data".into(),
            identity: Some("work".into()),
            archived: true,
            moving: Some(crate::repos::Move {
                to: crate::repos::MoveTo::File("/x".into()),
                at: String::new(),
                running: vec!["web-one".into(), "web-gone".into()],
                ..Default::default()
            }),
            ..Default::default()
        };
        let note = |row: &Repo| RepoNote {
            row: row.clone(),
            home: "/old/skein".into(),
            fleet_root: "/boxes".into(),
            gateway: String::new(),
            home_spelled: String::new(),
            heads: BTreeMap::new(),
            told: BTreeMap::new(),
            boxes: vec!["web-one".into()],
        };
        let here = home.join("skein");
        let landed = row_for_here(&note(&row), &here, "b").unwrap();
        assert_eq!(
            landed.store,
            format!("{}/repos/web/store/data", here.display())
        );
        assert!(landed.archived && landed.moving.is_none() && landed.identity.is_none());
        let arrival = landed
            .arrival
            .expect("the row landed with no arrival waiting");
        assert_eq!(arrival.bundle, "b");
        assert_eq!(
            arrival.start,
            ["web-one"],
            "a box not in the bundle, or none, is started"
        );

        row.store = "/somewhere/else/store".into();
        assert_eq!(
            row_for_here(&note(&row), &here, "b").unwrap().store,
            "/somewhere/else/store"
        );
    }

    /// **A repo moved here is tracked through the connection here for the gateway it was tracked
    /// at there, and keeps that gateway for its page to offer when there is none; and its identity
    /// there is never carried** (SKEIN-1751). What fails it: matching no connection, or another
    /// one; dropping the gateway when none matched, or keeping it when one did; and keeping the
    /// identity, or the note it had there, instead of the question asked here.
    #[test]
    fn the_row_takes_the_connection_for_its_gateway_and_asks_its_identity_here() {
        let _g = crate::testutil::env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        crate::tracking::upsert_connection(Some("other"), "other", "https://other.example", None)
            .unwrap();
        crate::tracking::upsert_connection(Some("ours"), "ours", "https://plane.example/", None)
            .unwrap();
        let row = Repo {
            id: "web".into(),
            source: "https://github.com/acme/web.git".into(),
            store: "/old/skein/repos/web/store/data".into(),
            identity: Some("work".into()),
            identity_note: "from there".into(),
            sync_connection: "theirs".into(),
            ..Default::default()
        };
        let note = |gateway: &str| RepoNote {
            row: row.clone(),
            home: "/old/skein".into(),
            fleet_root: "/boxes".into(),
            gateway: gateway.into(),
            home_spelled: String::new(),
            heads: BTreeMap::new(),
            told: BTreeMap::new(),
            boxes: Vec::new(),
        };
        let here = home.join("skein");

        let matched = row_for_here(&note("https://plane.example"), &here, "b").unwrap();
        assert_eq!(
            (
                matched.sync_connection.as_str(),
                matched.tracker_gateway.as_str()
            ),
            ("ours", "")
        );
        assert_eq!(matched.identity, None);
        assert_eq!(matched.identity_note, "No identity here can reach web.");

        let unmatched = row_for_here(&note("https://elsewhere.example"), &here, "b").unwrap();
        assert_eq!(
            (
                unmatched.sync_connection.as_str(),
                unmatched.tracker_gateway.as_str()
            ),
            ("", "https://elsewhere.example")
        );
        let said = arrival_settled(&unmatched);
        assert!(
            said.contains("tracked at https://elsewhere.example there"),
            "{said}"
        );

        let untracked = row_for_here(&note(""), &here, "b").unwrap();
        assert_eq!(
            (
                untracked.sync_connection.as_str(),
                untracked.tracker_gateway.as_str()
            ),
            ("", "")
        );

        // Connections that cannot be read are not none, but a repo tracked nowhere needs none.
        std::fs::write(crate::tracking::connections_json(), "[{").unwrap();
        let why = row_for_here(&note("https://plane.example"), &here, "b").unwrap_err();
        assert!(why.contains("cannot read your work-tracking"), "{why}");
        assert!(row_for_here(&note(""), &here, "b").is_ok());
    }

    /// **Only a remote that names the old home's mirror or master copy of this repo is rewritten,
    /// and the rest of the config is left byte for byte.**
    ///
    /// What fails it: [`rewrite_urls`] rewriting another repo's path, a remote somebody pointed
    /// elsewhere, or a key that is not a URL; or losing the line's indent or ending.
    #[test]
    fn only_the_old_homes_mirror_and_master_are_rewritten() {
        let olds = vec!["/old/skein/repos/web".to_string()];
        let text = "[core]\n\tbare = false\n[remote \"origin\"]\n\turl = /old/skein/repos/web/master\n\
                    [remote \"local\"]\n\turl = /old/skein/repos/web/mirror/\n\
                    [remote \"fork\"]\n\turl = /old/skein/repos/web-api/mirror\n\
                    \tpushurl = /old/skein/repos/web/elsewhere\n[skein]\n\tbase = /old/skein/repos/web/mirror\n";
        let (out, count) = rewrite_urls(text, &olds, "/new/skein/repos/web");
        assert_eq!(count, 2, "{out}");
        assert_eq!(
            out,
            text.replace(
                "url = /old/skein/repos/web/master",
                "url = /new/skein/repos/web/master"
            )
            .replace(
                "url = /old/skein/repos/web/mirror/",
                "url = /new/skein/repos/web/mirror"
            )
        );
    }

    /// **A checkout's git config is read and rewritten in that checkout and nowhere else**
    /// (SKEIN-2039): with a link at any part of the way to it, and with one put there between the
    /// read and the write.
    ///
    /// **What would make it fail**: reaching the config by its path.
    #[test]
    fn a_checkouts_config_is_rewritten_only_in_that_checkout() {
        use crate::boxfile::swap::{link_at, tree};
        let how = |text: &str| {
            (
                text.replace("/old/", "/new/"),
                text.matches("/old/").count(),
            )
        };
        for swapped in [None, Some("reading"), Some("writing")] {
            for part in ["tree", "tree/.git", CHECKOUT_CONFIG] {
                let dir = crate::testutil::tempdir();
                let (own, beside) = (dir.join("own"), dir.join("beside"));
                for at in [&own, &beside] {
                    fs::create_dir_all(at.join("tree/.git")).unwrap();
                    fs::write(at.join(CHECKOUT_CONFIG), "url = /old/x\n").unwrap();
                }
                let before = tree(&beside);
                let swapping =
                    swapped.map(|stage| link_at(stage, own.join(part), beside.join(part)));
                if swapped.is_none() {
                    fs::rename(own.join(part), own.join("aside")).unwrap();
                    std::os::unix::fs::symlink(beside.join(part), own.join(part)).unwrap();
                }
                let count = rewrite_config(&own, CHECKOUT_CONFIG, true, how);
                drop(swapping);
                assert_eq!(tree(&beside), before, "{part}, {swapped:?}");
                if swapped.is_none() {
                    assert_eq!(count, Ok(0), "{part}: read through a link");
                }
            }
        }
        let dir = crate::testutil::tempdir();
        fs::create_dir_all(dir.join("tree/.git")).unwrap();
        fs::write(dir.join(CHECKOUT_CONFIG), "url = /old/x\n").unwrap();
        assert_eq!(rewrite_config(&dir, CHECKOUT_CONFIG, false, how), Ok(1));
        assert_eq!(rewrite_config(&dir, CHECKOUT_CONFIG, true, how), Ok(1));
        let now = fs::read_to_string(dir.join(CHECKOUT_CONFIG)).unwrap();
        assert_eq!(now, "url = /new/x\n");
    }

    /// **Branch heads are read off the ref files, loose ones over packed, and nothing else.**
    ///
    /// What fails it: [`branch_heads`] missing packed refs, nested branch names, or the loose ref
    /// that overrides a packed one; or taking tags, peeled lines or a symbolic ref.
    #[test]
    fn branch_heads_are_read_off_the_ref_files() {
        let git = tempdir();
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let c = "c".repeat(40);
        fs::write(
            git.join("packed-refs"),
            format!("# pack-refs with: peeled\n{a} refs/heads/main\n{a} refs/tags/v1\n^{b}\n{a} refs/heads/old\n"),
        )
        .unwrap();
        fs::create_dir_all(git.join("refs/heads/lane")).unwrap();
        fs::write(git.join("refs/heads/main"), format!("{b}\n")).unwrap();
        fs::write(git.join("refs/heads/lane/one"), format!("{c}\n")).unwrap();
        fs::write(git.join("refs/heads/sym"), "ref: refs/heads/main\n").unwrap();
        let heads = branch_heads(&git);
        let want: BTreeMap<String, String> = [
            ("refs/heads/lane/one", c),
            ("refs/heads/main", b),
            ("refs/heads/old", a),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        assert_eq!(heads, want);
    }
}

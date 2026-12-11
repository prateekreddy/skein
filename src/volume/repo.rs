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
//! - per box, `box-state:<key>` (its transcripts, its owner rules, the copy of its repo record,
//!   and its declared files) and `box:<key>` (its root under the fleet: checkout, home).
//! - the repo's one row of `repos.json`, in the manifest, written last on the target.
//!
//! Each unit is wholly under `home/` or wholly under `fleet/`, so an import stages it on the disk
//! it lands on and placing it is a rename. Placement records never travel: they name a sandbox and
//! a namespace's pid on this machine, and a box with none is started afresh by `fleet::start_box`,
//! which writes one.

use super::bundle::{
    hex, BundleReader, DockerNote, LeftOut, Manifest, RepoNote, Stop, FORMAT, KIND_MANIFEST,
};
use super::plan::plain;
use super::receive::{clear_stage, parse, walk_units, write_receipt, Landing, Receipt};
use super::send::{
    box_build_output, box_caches, check_destination, left_out_text, real_dir, sorted_names,
    tar_path, write_bundle, Root, Unit, Written,
};
use super::{available_kb, below, human, migrating_path, moved_to, schema_of, SCHEMA};
use crate::config::skein_home;
use crate::repos::{load_repos, repo_for_box, update_repos, Repo};
use crate::util::{fleet_root, resolved, valid_name};
use std::ffi::OsStr;
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};

/// Where an import keeps its receipt and stages, under skein's home and under the fleet root. A
/// leading dot, so nothing that lists boxes reads it as one (`fleet::live_box_names`).
const IMPORT_DIR: &str = ".skein-import";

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
pub fn repo_boxes(id: &str) -> Vec<String> {
    let mut keys: Vec<String> = sorted_names(Path::new(&fleet_root()))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|name| name.into_string().ok())
        .filter(|name| !name.starts_with('.') && valid_name(name))
        .filter(|name| real_dir(&Path::new(&fleet_root()).join(name)))
        .filter(|name| repo_for_box(name).is_some_and(|repo| repo.id == id))
        .collect();
    keys.sort();
    keys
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

    let repo_dir = home.join("repos").join(id);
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
    let rules = home.join("rules").join(format!("{id}.jsonl"));
    if fs::symlink_metadata(&rules).is_ok_and(|m| m.is_file()) {
        state
            .roots
            .push(root(rules, &format!("home/rules/{id}.jsonl")));
    }
    let history = home.join("memory-history").join(id);
    if real_dir(&history) {
        state
            .roots
            .push(root(history, &format!("home/memory-history/{id}")));
    }
    units.push(state);

    // The repo's tools area is the launcher's, made again at a box's first start there.
    if real_dir(&fleet.join(".repo-tools").join(id)) {
        left.tool_caches
            .push(format!("fleet/.repo-tools/{}", plain(id)));
    }

    for key in boxes {
        let mut held = Unit::new(format!("box-state:{key}"));
        let state_dir = home.join("boxes").join(key);
        for part in ["claude-projects", "rules.jsonl", "repo-id"] {
            if fs::symlink_metadata(state_dir.join(part)).is_ok() {
                held.roots.push(root(
                    state_dir.join(part),
                    &format!("home/boxes/{key}/{part}"),
                ));
            }
        }
        let declared = home.join("declared").join(key);
        if real_dir(&declared) {
            held.roots
                .push(root(declared, &format!("home/declared/{key}")));
        }
        units.push(held);
        if fs::symlink_metadata(home.join("places").join(format!("{key}.json"))).is_ok() {
            left.not_on_allow_list
                .push(format!("home/places/{}.json", plain(key)));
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
        units.push(unit);
    }
    units.retain(|unit| !unit.roots.is_empty());
    units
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
            "this installation was moved to {moved}, so what is here is the old copy. Nothing \
             was written."
        ));
    }
    if migrating_path(&skein_home()).exists() {
        return Err(format!(
            "{} holds a half-finished move of the whole skein. Nothing was written.",
            skein_home().display()
        ));
    }
    let repo = load_repos()
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| format!("no repo with id {id:?}. Nothing was written."))?;
    if !repo.archived || !repo.moving.as_ref().is_some_and(|m| !m.arrived) {
        return Err(format!(
            "{id} is not stopped for a move, so it was not packed: a box of it could be running \
             while its files are read. `skein send-repo {id} <file>` stops it first. Nothing was \
             written."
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
    let target = check_destination(Path::new(file))?;
    let boxes = repo_boxes(id);
    let mut planned = LeftOut::default();
    let units = plan_repo_units(&repo, &boxes, options, &mut planned);
    let gateway = crate::tracking::load_connections()
        .into_iter()
        .find(|c| !repo.sync_connection.is_empty() && c.id == repo.sync_connection)
        .map(|c| c.gateway_url)
        .unwrap_or_default();
    let note = RepoNote {
        row: repo.clone(),
        boxes: boxes.clone(),
        home,
        fleet_root: resolved(&fleet_root()),
        gateway,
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
    } = write_bundle(
        &target,
        &units,
        planned,
        options.skip_unreadable,
        docker,
        Some(note),
    )?;
    let boxes_said = match boxes.len() {
        0 => "no boxes".to_string(),
        n => format!("{n} box(es): {}", boxes.join(", ")),
    };
    Ok(format!(
        "Packed {id} into {}\n{space}\nWritten: {}, {} unit(s), each checked by SHA-256.\n\n\
         Included: {boxes_said}, with their checkouts, branches, uncommitted files, homes and \
         conversations; the repo's mirror, store and shared folder; its rules and memory history; \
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

/// Where an import lands each unit: on the disk it belongs to, and nowhere a unit of another repo
/// or another box would be.
struct Import {
    home: PathBuf,
    fleet: PathBuf,
    id: String,
    boxes: Vec<String>,
}

impl Import {
    fn work_home(&self) -> PathBuf {
        self.home.join(IMPORT_DIR).join(&self.id)
    }
    fn work_fleet(&self) -> PathBuf {
        self.fleet.join(IMPORT_DIR).join(&self.id)
    }
    fn receipt(&self) -> PathBuf {
        self.work_home().join("receipt.json")
    }

    /// The paths, under the stage, a unit of this name may hold, or why the name is not one of
    /// this repo's units.
    fn allowed(&self, name: &str) -> Result<Vec<PathBuf>, String> {
        let id = &self.id;
        let of_box = |key: &str| self.boxes.iter().any(|b| b == key);
        let paths: Vec<String> = match name.split_once(':') {
            Some(("repo", rest)) if rest == id => vec![format!("home/repos/{id}")],
            Some(("repo-state", rest)) if rest == id => vec![
                format!("home/rules/{id}.jsonl"),
                format!("home/memory-history/{id}"),
            ],
            Some(("box-state", key)) if of_box(key) => {
                vec![format!("home/boxes/{key}"), format!("home/declared/{key}")]
            }
            Some(("box", key)) if of_box(key) => vec![format!("fleet/{key}")],
            _ => return Err(format!("the unit {} is not one of {id}'s", plain(name))),
        };
        Ok(paths.into_iter().map(PathBuf::from).collect())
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

/// What of repo `id` or its boxes is already on this machine, said as the refusal says it.
fn already_here(import: &Import) -> Vec<String> {
    let id = &import.id;
    let home = &import.home;
    let mut found = Vec::new();
    for path in [
        home.join("repos").join(id),
        home.join("rules").join(format!("{id}.jsonl")),
        home.join("memory-history").join(id),
    ] {
        if fs::symlink_metadata(&path).is_ok() {
            found.push(path.display().to_string());
        }
    }
    for key in &import.boxes {
        let mut paths = vec![
            import.fleet.join(key),
            home.join("places").join(format!("{key}.json")),
            home.join("declared").join(key),
        ];
        for part in ["claude-projects", "rules.jsonl", "repo-id"] {
            paths.push(home.join("boxes").join(key).join(part));
        }
        for path in paths {
            if fs::symlink_metadata(&path).is_ok() {
                found.push(path.display().to_string());
            }
        }
    }
    found
}

/// The row as this machine keeps it: archived, with no move of its own, its paths under the home
/// it left rewritten for this one, no identity until one is chosen here, and the tracker
/// connection this machine has for the same gateway, if it has one.
fn row_for_here(note: &RepoNote, home: &Path) -> Repo {
    let mut row = note.row.clone();
    row.archived = true;
    row.moving = None;
    let here = home.to_string_lossy().into_owned();
    if let Some(rest) = below(&row.store, &note.home) {
        row.store = format!("{here}{rest}");
    }
    row.identity = None;
    row.identity_candidates = Vec::new();
    row.identity_reads_only = false;
    row.identity_note =
        "It was moved here from another machine, so it has no identity here yet.".to_string();
    row.sync_connection = if note.gateway.is_empty() {
        String::new()
    } else {
        crate::tracking::load_connections()
            .into_iter()
            .find(|c| c.gateway_url == note.gateway)
            .map(|c| c.id)
            .unwrap_or_default()
    };
    row
}

/// **Import the repo in the bundle at `file` into this running skein, archived until it is
/// checked** (`docs/designs/move-a-repo.md` §5).
///
/// Refused, with nothing written, when the bundle is not one repo's, comes from another format or
/// volume schema, left a different fleet root, or names a repo or a box this machine already has.
/// Each unit is staged on the disk it lands on, checked by its hash and by the paths it may write,
/// then moved into place, with a receipt so a rerun continues. The repo's row is written last and
/// archived, so nothing of it can start while it is half here.
pub fn receive_repo(file: &str) -> Result<String, String> {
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
        || manifest.volume_schema != schema_of(&skein_home()).unwrap_or(SCHEMA)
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
            "{file} holds a whole skein, not one repo, so nothing was imported. Restore it with \
             `skein migrate receive {file} --into <empty-dir>`."
        ));
    };
    let id = note.row.id.clone();
    if !valid_name(&id) {
        return Err(format!(
            "{file} names the repo {:?}, which is not a usable id. Nothing was imported.",
            plain(&id)
        ));
    }
    if let Some(key) = note
        .boxes
        .iter()
        .find(|key| !valid_name(key) || !key.starts_with(&format!("{id}-")))
    {
        return Err(format!(
            "{file} names the box {:?}, which is not a box of {id}. Nothing was imported.",
            plain(key)
        ));
    }
    let fleet = fleet_root();
    if resolved(&fleet) != resolved(&note.fleet_root) {
        return Err(format!(
            "{id}'s boxes ran under {} and this machine's boxes run under {fleet}. A box's checkout \
             must land at the path it had, or its git worktrees point at nothing, so nothing was \
             imported. Run both machines with the same fleet root.",
            plain(&note.fleet_root)
        ));
    }
    let home = PathBuf::from(resolved(&skein_home().to_string_lossy()));
    let import = Import {
        home: home.clone(),
        fleet: PathBuf::from(&fleet),
        id: id.clone(),
        boxes: note.boxes.clone(),
    };
    let bundle_id = hex(&digest);
    let registered = load_repos().iter().any(|r| r.id == id);

    let mut receipt = match fs::read(import.receipt()) {
        Ok(text) => {
            let receipt: Receipt = serde_json::from_slice(&text).map_err(|_| {
                format!(
                    "{} cannot be read, so nothing was imported. Move it aside to start the \
                     import again.",
                    import.receipt().display()
                )
            })?;
            if receipt.bundle != bundle_id {
                return Err(format!(
                    "{} holds part of an import of {id} from another file, so nothing was \
                     imported. Finish that one, or remove {} and {} and what it placed.",
                    import.work_home().display(),
                    import.work_home().display(),
                    import.work_fleet().display()
                ));
            }
            if receipt.complete {
                return Err(format!(
                    "{id} was already imported from {file}. It is on the repo page, archived."
                ));
            }
            receipt
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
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
                     imported: {}. Remove {id} here first, then import again.",
                    super::send::listed(&found)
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
            for (dir, need) in [(&import.home, home_kb), (&import.fleet, fleet_kb)] {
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
                            "the free space at {} could not be read. Nothing was imported.",
                            dir.display()
                        ))
                    }
                }
            }
            let receipt = Receipt {
                bundle: bundle_id,
                ..Receipt::default()
            };
            import.save(&receipt)?;
            receipt
        }
        Err(e) => return Err(format!("reading {}: {e}", import.receipt().display())),
    };

    let total = manifest.units.len();
    let mut finished = 0;
    let outcome = match walk_units(&mut reader, &manifest, &import, &mut receipt, &mut finished) {
        Ok(outcome) => outcome,
        Err(Stop::Cut(why)) => {
            return Err(format!(
                "{file} is incomplete: {why}. {finished} of {total} unit(s) are checked and in \
                 place. Run this again with a complete copy of the same file and it continues \
                 from there. {id} is not registered here until every unit is."
            ))
        }
        Err(Stop::Bad(why)) => {
            return Err(format!(
                "refused: {why}. {finished} of {total} unit(s) before it are checked and in \
                 place; the refused unit was discarded. {id} is not registered here."
            ))
        }
    };

    // Last, and archived: nothing of the repo can start before every unit is here and checked.
    record_row(row_for_here(&note, &home), registered)?;
    receipt.complete = true;
    import.save(&receipt)?;
    clear_stage(&import.work_home().join("stage"))?;
    clear_stage(&import.work_fleet())?;

    let boxes_said = match note.boxes.len() {
        0 => "no boxes".to_string(),
        n => format!("{n} box(es): {}", note.boxes.join(", ")),
    };
    Ok(format!(
        "Imported {id} with {boxes_said}.\n{total} of {total} unit(s) checked by SHA-256 ({} \
         placed now, {} already in place).\nIt is archived here, so none of its boxes starts \
         until it is checked and unarchived. No identity here is chosen for it yet, and tokens \
         and logins never travel.\n{}",
        outcome.taken,
        outcome.skipped,
        left_out_text(&outcome.closing.left_out),
    ))
}

/// Write the imported repo's row, under the repo list's lock, unless this machine was set to hold
/// no repos while the import ran (`repos::unless_holding` takes the same lock, so the switch and
/// the row cannot both land) or another add took the id. `registered` says the row was already
/// here when the import began, a rerun that finishes one.
fn record_row(row: Repo, registered: bool) -> Result<(), String> {
    let id = row.id.clone();
    update_repos(|repos| {
        if let Some(why) = crate::config::holds_refusal() {
            return Err(format!(
                "{why}. {id}'s files are in place and it is not registered here: turn the switch \
                 back on and import the same file again to finish it."
            ));
        }
        if repos.iter().any(|r| r.id == id) {
            if registered {
                return Ok(());
            }
            return Err(format!(
                "{id} was registered here while it was being imported, so its row was not \
                 written. Its files are in place."
            ));
        }
        repos.push(row);
        Ok(())
    })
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
        fs::write(home.join("config.json"), r#"{"holds_repos":false}"#).unwrap();
        let said = crate::config::holds_refusal().expect("the switch is off");
        let row = Repo {
            id: "web".into(),
            archived: true,
            ..Default::default()
        };
        let why = record_row(row.clone(), false).expect_err("recorded over the switch");
        assert!(why.starts_with(&said), "{why}");
        assert!(why.contains("not registered here"), "{why}");
        assert!(
            load_repos().is_empty(),
            "the row was written over the switch"
        );

        fs::write(home.join("config.json"), r#"{"holds_repos":true}"#).unwrap();
        record_row(row, false).expect("recorded with the switch on");
        assert_eq!(load_repos().len(), 1);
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
                arrived: false,
            }),
            ..Default::default()
        };
        let note = |row: &Repo| RepoNote {
            row: row.clone(),
            boxes: Vec::new(),
            home: "/old/skein".into(),
            fleet_root: "/boxes".into(),
            gateway: String::new(),
        };
        let here = home.join("skein");
        let landed = row_for_here(&note(&row), &here);
        assert_eq!(
            landed.store,
            format!("{}/repos/web/store/data", here.display())
        );
        assert!(landed.archived && landed.moving.is_none() && landed.identity.is_none());

        row.store = "/somewhere/else/store".into();
        assert_eq!(
            row_for_here(&note(&row), &here).store,
            "/somewhere/else/store"
        );
    }
}

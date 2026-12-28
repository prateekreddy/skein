//! `skein migrate receive`: restore a backup into an empty directory, resuming if run again.
//!
//! Each unit is extracted into a stage inside the target and moved into place only after its hash
//! holds. The receipt records finished units, each once it is on the disk, so a rerun steps over
//! them without reading them.

use super::bundle::{
    extract, hex, set_mtime, BundleReader, Closing, DirMeta, Manifest, Stop, Trailer, UnitHead,
    UnitLine, FORMAT, KIND_END, KIND_MANIFEST, KIND_UNIT,
};
use super::plan::plain;
use super::send::{docker_text, left_out_text};
use super::{available_kb, SCHEMA};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufReader, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Where a restore keeps its own state, beside `fleet/` and `home/`.
const WORK_DIR: &str = ".skein-receive";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(super) struct Done {
    pub index: u64,
    pub name: String,
    pub sha256: String,
}

#[derive(Serialize, Deserialize, Default, Debug)]
pub(super) struct Receipt {
    pub bundle: String,
    pub done: Vec<Done>,
    /// The unit being moved into place, so a crash there can finish it on the next run.
    pub publishing: Option<u64>,
    pub complete: bool,
}

/// Where a unit is staged and where it lands: an empty directory for the whole skein's receive,
/// and a running skein's own home and fleet root for one repo's import (`super::repo`).
pub(super) trait Landing {
    /// The directory unit `name` is extracted into. Cleared before and after.
    fn stage(&self, name: &str) -> PathBuf;
    /// Where the staged top-level directory `top` (`fleet` or `home`) is merged into, or `None`
    /// when nothing of this bundle may land there.
    fn root(&self, top: &str) -> Option<PathBuf>;
    /// Refuse a staged unit before anything of it is placed. Every unit is admitted by default.
    fn admit(&self, _name: &str, _stage: &Path) -> Result<(), String> {
        Ok(())
    }
    /// Write the receipt where the next run finds it.
    fn save(&self, receipt: &Receipt) -> Result<(), String>;
    /// Whether what this bundle holds under `top` is checked and then dropped rather than placed:
    /// a move onto the very volume the bundle was written from takes only the fleet's half.
    fn discards(&self, _top: &str) -> bool {
        false
    }
}

/// The whole skein's receive: everything lands in the one directory it was given.
struct Restore<'a> {
    into: &'a Path,
}

impl Landing for Restore<'_> {
    fn stage(&self, _name: &str) -> PathBuf {
        self.into.join(WORK_DIR).join("stage")
    }
    fn root(&self, top: &str) -> Option<PathBuf> {
        Some(self.into.join(top))
    }
    fn save(&self, receipt: &Receipt) -> Result<(), String> {
        save_receipt(self.into, receipt)
    }
}

fn receipt_path(into: &Path) -> PathBuf {
    into.join(WORK_DIR).join("receipt.json")
}

fn save_receipt(into: &Path, receipt: &Receipt) -> Result<(), String> {
    write_receipt(&receipt_path(into), receipt)
}

/// Write a receipt beside itself and rename it into place, so a crash leaves the old one whole.
/// Flushed before and after the rename, so a power cut leaves the old one or this one, and what is
/// placed after it is never there without it.
pub(super) fn write_receipt(path: &Path, receipt: &Receipt) -> Result<(), String> {
    let failed = |at: &Path, e: std::io::Error| format!("writing {}: {e}", at.display());
    let next = path.with_extension("json.next");
    let text = serde_json::to_vec(receipt).map_err(|e| e.to_string())?;
    fs::File::create(&next)
        .and_then(|mut file| file.write_all(&text).and_then(|()| file.sync_all()))
        .map_err(|e| failed(&next, e))?;
    fs::rename(&next, path).map_err(|e| failed(path, e))?;
    fs::File::open(path.parent().unwrap_or(Path::new("/")))
        .and_then(|dir| dir.sync_all())
        .map_err(|e| failed(path, e))
}

/// Flush everything written to the disk `dir` is on, or say it could not be written. One call for a
/// whole unit: flushing each of a checkout's files by itself is minutes.
fn flush_disk_of(dir: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("flushing the disk of {}: {e}", dir.display());
    let held = fs::File::open(dir).map_err(failed)?;
    // SAFETY: the descriptor is open for as long as `held` is.
    match unsafe { libc::syncfs(held.as_raw_fd()) } {
        0 => Ok(()),
        _ => Err(failed(std::io::Error::last_os_error())),
    }
}

/// A restore killed before its first receipt reached its name leaves only its own directory, and
/// at most that unfinished receipt. Nothing of the backup is in place, so it starts again.
fn never_started(into: &Path) -> bool {
    let names = |dir: &Path| -> Option<Vec<std::ffi::OsString>> {
        fs::read_dir(dir)
            .ok()?
            .map(|entry| entry.ok().map(|e| e.file_name()))
            .collect()
    };
    let work = into.join(WORK_DIR);
    let unfinished = receipt_path(into).with_extension("json.next");
    names(into).is_some_and(|found| found == [WORK_DIR])
        && fs::symlink_metadata(&work).is_ok_and(|m| m.is_dir())
        && names(&work).is_some_and(|found| {
            found
                .iter()
                .all(|name| Some(name.as_os_str()) == unfinished.file_name())
        })
}

/// The receipt to continue from, after refusing a target this bundle did not start.
fn open_target(into: &Path, bundle: &str) -> Result<Receipt, String> {
    match fs::symlink_metadata(into) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return Err(format!(
                "{} is not a plain directory, so nothing was restored.",
                into.display()
            ))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(into).map_err(|e| format!("creating {}: {e}", into.display()))?;
        }
        Err(e) => return Err(format!("reading {}: {e}", into.display())),
    }
    let empty = fs::read_dir(into)
        .map_err(|e| format!("listing {}: {e}", into.display()))?
        .next()
        .is_none();
    if empty || never_started(into) {
        if empty {
            fs::create_dir(into.join(WORK_DIR))
                .map_err(|e| format!("preparing the target: {e}"))?;
        }
        let receipt = Receipt {
            bundle: bundle.to_string(),
            ..Receipt::default()
        };
        save_receipt(into, &receipt)?;
        return Ok(receipt);
    }
    let not_ours = || {
        format!(
            "{} is not empty and holds no restore of this backup, so nothing was restored. Name \
             an empty directory.",
            into.display()
        )
    };
    if !fs::symlink_metadata(into.join(WORK_DIR)).is_ok_and(|m| m.is_dir()) {
        return Err(not_ours());
    }
    let text = fs::read(receipt_path(into)).map_err(|_| not_ours())?;
    let receipt: Receipt = serde_json::from_slice(&text).map_err(|_| not_ours())?;
    if receipt.bundle != bundle {
        return Err(format!(
            "{} holds part of a different backup, so nothing was restored. Name an empty \
             directory.",
            into.display()
        ));
    }
    Ok(receipt)
}

/// Move a staged tree into the target. `again` allows replacing what an interrupted publish of
/// this same unit already moved.
pub(super) fn merge(from: &Path, to: &Path, again: bool) -> Result<(), String> {
    let from_meta =
        fs::symlink_metadata(from).map_err(|e| format!("reading {}: {e}", from.display()))?;
    let to_meta = match fs::symlink_metadata(to) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return fs::rename(from, to).map_err(|e| format!("placing {}: {e}", to.display()));
        }
        Err(e) => return Err(format!("reading {}: {e}", to.display())),
    };
    if from_meta.is_dir() && to_meta.is_dir() {
        if again {
            let mode = to_meta.permissions().mode() | 0o700;
            fs::set_permissions(to, fs::Permissions::from_mode(mode))
                .map_err(|e| format!("reopening {}: {e}", to.display()))?;
        }
        let names = fs::read_dir(from).map_err(|e| format!("listing {}: {e}", from.display()))?;
        for name in names {
            let name = name
                .map_err(|e| format!("listing {}: {e}", from.display()))?
                .file_name();
            merge(&from.join(&name), &to.join(&name), again)?;
        }
        return Ok(());
    }
    if again && !from_meta.is_dir() && !to_meta.is_dir() {
        return fs::rename(from, to).map_err(|e| format!("placing {}: {e}", to.display()));
    }
    Err(format!(
        "refused {}: two units of this backup claim it",
        to.display()
    ))
}

fn apply_dirs(landing: &dyn Landing, mut dirs: Vec<DirMeta>) -> Result<(), String> {
    dirs.sort_by_key(|dir| std::cmp::Reverse(dir.path.components().count()));
    for dir in dirs {
        let mut parts = dir.path.components();
        let top = parts
            .next()
            .map(|c| c.as_os_str().to_string_lossy().into_owned());
        if top.as_deref().is_some_and(|top| landing.discards(top)) {
            continue;
        }
        let Some(root) = top.as_deref().and_then(|top| landing.root(top)) else {
            return Err(format!(
                "{} lands nowhere this restore writes",
                dir.path.display()
            ));
        };
        let path = root.join(parts.as_path());
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            return Err(format!("{} is no longer a directory", path.display()));
        }
        set_mtime(&path, dir.mtime).map_err(|e| format!("restoring {}: {e}", path.display()))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(dir.mode))
            .map_err(|e| format!("restoring {}: {e}", path.display()))?;
    }
    Ok(())
}

pub(super) fn clear_stage(stage: &Path) -> Result<(), String> {
    match fs::remove_dir_all(stage) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("clearing {}: {e}", stage.display())),
    }
}

/// Take one unit from the bundle into the target.
fn take_unit<R: Read + Seek>(
    reader: &mut BundleReader<R>,
    landing: &dyn Landing,
    index: u64,
    name: &str,
    what: &str,
    receipt: &mut Receipt,
) -> Result<Trailer, Stop> {
    let stage = landing.stage(name);
    clear_stage(&stage).map_err(Stop::Bad)?;
    fs::create_dir_all(&stage).map_err(|e| Stop::Bad(format!("preparing the stage: {e}")))?;
    let mut data = reader.unit(what);
    let extracted = extract(&mut data, &stage, what);
    let (entries, dirs) = match extracted {
        Ok(done) => done,
        Err(stop) => {
            let _ = clear_stage(&stage);
            return Err(stop);
        }
    };
    let trailer = match data.verify(entries) {
        Ok(trailer) => trailer,
        Err(stop) => {
            let _ = clear_stage(&stage);
            return Err(stop);
        }
    };
    if let Err(why) = landing.admit(name, &stage) {
        let _ = clear_stage(&stage);
        return Err(Stop::Bad(why));
    }
    let again = receipt.publishing == Some(index);
    receipt.publishing = Some(index);
    landing.save(receipt).map_err(Stop::Bad)?;
    let mut placed_in = Vec::new();
    for top in ["fleet", "home"] {
        let staged = stage.join(top);
        if landing.discards(top) {
            continue;
        }
        if fs::symlink_metadata(&staged).is_ok() {
            let root = landing.root(top).ok_or_else(|| {
                Stop::Bad(format!("{what} holds {top}/, which nothing here takes"))
            })?;
            merge(&staged, &root, again).map_err(Stop::Bad)?;
            placed_in.push(root);
        }
    }
    apply_dirs(landing, dirs).map_err(Stop::Bad)?;
    // Before the receipt says it is done: a rerun steps over a done unit without looking at it, so
    // one whose files a power cut emptied would stay that way (SKEIN-2075).
    for root in &placed_in {
        flush_disk_of(root).map_err(Stop::Bad)?;
    }
    clear_stage(&stage).map_err(Stop::Bad)?;
    receipt.publishing = None;
    receipt.done.push(Done {
        index,
        name: name.to_string(),
        sha256: trailer.sha256.clone(),
    });
    landing.save(receipt).map_err(Stop::Bad)?;
    Ok(trailer)
}

pub(super) fn parse<T: serde::de::DeserializeOwned>(payload: &[u8], what: &str) -> Result<T, Stop> {
    serde_json::from_slice(payload).map_err(|_| Stop::Bad(format!("{what} cannot be read")))
}

pub(super) struct Outcome {
    pub taken: usize,
    pub skipped: usize,
    pub closing: Closing,
}

/// Take every unit of the bundle in order, stepping over those the receipt holds, then check the
/// closing manifest against them. The one unit loop both the whole skein's receive and a repo's
/// import run.
pub(super) fn walk_units<R: Read + Seek>(
    reader: &mut BundleReader<R>,
    manifest: &Manifest,
    landing: &dyn Landing,
    receipt: &mut Receipt,
    finished: &mut usize,
) -> Result<Outcome, Stop> {
    let (mut taken, mut skipped) = (0, 0);
    let mut seen = Vec::new();
    for (index, line) in manifest.units.iter().enumerate() {
        let index = index as u64;
        let what = format!("unit {} ({})", index + 1, plain(&line.name));
        let (payload, _) = reader.frame(KIND_UNIT, &what)?;
        let head: UnitHead = parse(&payload, &what)?;
        if head.index != index || head.name != line.name {
            return Err(Stop::Bad(format!("{what} is out of place in this file")));
        }
        let held = receipt.done.iter().find(|d| d.index == index).cloned();
        let trailer = if let Some(held) = held {
            let trailer = reader.skip_unit(&what)?;
            if held.sha256 != trailer.sha256 || held.name != line.name {
                return Err(Stop::Bad(format!(
                    "{what} differs from the copy already restored"
                )));
            }
            skipped += 1;
            trailer
        } else {
            let trailer = take_unit(reader, landing, index, &line.name, &what, receipt)?;
            taken += 1;
            trailer
        };
        *finished += 1;
        seen.push((line.name.clone(), trailer));
    }
    let (payload, _) = reader.frame(KIND_END, "the closing manifest")?;
    let closing: Closing = parse(&payload, "the closing manifest")?;
    let agrees = closing.units.len() == seen.len()
        && closing.units.iter().zip(&seen).all(|(unit, (name, t))| {
            unit.name == *name
                && unit.sha256 == t.sha256
                && unit.files == t.files
                && unit.bytes == t.bytes
        });
    if !agrees {
        return Err(Stop::Bad(
            "the closing manifest disagrees with the units in this file".into(),
        ));
    }
    Ok(Outcome {
        taken,
        skipped,
        closing,
    })
}

/// A restored volume belongs to no fleet until a person takes it over. It gets a new cockpit token
/// of its own, because the old one is never in a backup and a take-over needs a signed-in page.
fn prepare_for_take_over(home: &Path) -> Result<(), String> {
    fs::create_dir_all(home).map_err(|e| format!("creating {}: {e}", home.display()))?;
    crate::fence::mark_restored(home)?;
    crate::apiauth::mint_at(home)
}

/// Record on a restored volume the path the volume it came from was at, as that skein's own
/// `written-at` said it, so the fleet that takes it over can point what it records about itself
/// where it is (`volume::settle_here`). `only_if_absent` on a volume shared with the fleet the
/// bundle came from, whose own record is already the truth when it has one.
fn record_written_at(home: &Path, source_home: &str, only_if_absent: bool) -> Result<(), String> {
    let path = crate::state::home::written_at(home);
    if source_home.is_empty() || (only_if_absent && fs::symlink_metadata(&path).is_ok()) {
        return Ok(());
    }
    crate::util::write_atomic(&path, home, format!("{source_home}\n").as_bytes())
}

/// A whole skein's bundle, opened and its manifest read and checked.
struct Opened {
    reader: BundleReader<BufReader<fs::File>>,
    manifest: Manifest,
    /// The opening manifest's hash, which names this bundle in a receipt.
    id: String,
    size: u64,
}

fn open_bundle(file: &str) -> Result<Opened, String> {
    if super::seal::is_sealed(Path::new(file)) {
        return Err(format!(
            "{file} is sealed, so nothing was restored: run `skein migrate unseal <sealed-file> \
             <bundle>` and receive the bundle it writes."
        ));
    }
    let bundle = fs::File::open(file).map_err(|e| format!("opening {file}: {e}"))?;
    let size = bundle.metadata().map_or(0, |m| m.len());
    let flatten = |stop: Stop| match stop {
        Stop::Cut(why) | Stop::Bad(why) => format!("{file}: {why}. Nothing was restored."),
    };
    let mut reader =
        BundleReader::open(BufReader::with_capacity(64 * 1024, bundle)).map_err(flatten)?;
    let (payload, digest) = reader
        .frame(KIND_MANIFEST, "the manifest")
        .map_err(flatten)?;
    let manifest: Manifest = parse(&payload, "the manifest").map_err(flatten)?;
    if let Some(repo) = &manifest.repo {
        return Err(format!(
            "{file} holds one repo, {}, not a whole skein, so nothing was restored. Import it into \
             a running skein with `skein receive-repo {file}`.",
            plain(&repo.row.id)
        ));
    }
    if manifest.format != FORMAT {
        return Err(format!(
            "{file}: its manifest says format {} and this skein reads format {FORMAT}. Nothing \
             was restored.",
            manifest.format
        ));
    }
    // Before a byte is placed: a volume this skein does not open would be no use once restored.
    if !super::reads_schema(manifest.volume_schema) {
        return Err(format!(
            "{file} holds volume schema {}, and this skein opens {SCHEMA}. Nothing was restored. \
             Restore it with the skein that wrote it, or one that opens that schema.",
            manifest.volume_schema
        ));
    }
    Ok(Opened {
        reader,
        manifest,
        id: hex(&digest),
        size,
    })
}

/// Refuse a restore that would not fit at `probe`, before its first unit.
fn check_room(probe: &Path, size: u64) -> Result<(), String> {
    let need_kb = size.div_ceil(1024);
    match available_kb(probe) {
        Some(free) if free < need_kb => Err(format!(
            "restoring needs about {need_kb} KB and {} has {free} KB free. Nothing was restored.",
            probe.display()
        )),
        Some(_) => Ok(()),
        None => Err(format!(
            "the free space at {} could not be read. Nothing was restored.",
            probe.display()
        )),
    }
}

/// Restore the backup at `file` into `into`, which must be empty or hold this backup's own
/// unfinished restore.
pub fn migrate_receive(file: &str, into: &str) -> Result<String, String> {
    let into = Path::new(into);
    let Opened {
        mut reader,
        manifest,
        id,
        size,
    } = open_bundle(file)?;
    let parent = into
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let probe = if into.exists() { into } else { parent };
    let mut receipt = open_target(into, &id)?;
    if receipt.done.is_empty() {
        check_room(probe, size)?;
    }

    // Before the first unit lands, so a restore killed partway is never a volume a fleet adopts.
    prepare_for_take_over(&into.join("home"))?;

    let total = manifest.units.len();
    let mut finished = 0;
    match walk_units(
        &mut reader,
        &manifest,
        &Restore { into },
        &mut receipt,
        &mut finished,
    ) {
        Ok(outcome) => {
            // Once: a finished restore run again finds what was done since, which did not arrive.
            if !receipt.complete {
                record_written_at(&into.join("home"), &manifest.source_home, false)?;
                // What arrived, for a rollback to tell the work done after it from what came.
                super::rollback::record_arrival(
                    &into.join("fleet"),
                    &into.join("home"),
                    &manifest.created,
                    manifest.source_sandbox.as_deref(),
                )?;
            }
            receipt.complete = true;
            save_receipt(into, &receipt)?;
            Ok(format!(
                "Restored into {}\n{total} of {total} unit(s) verified by SHA-256 ({} restored \
                 now, {} already done).\nThe restored fleet is in fleet/ and skein's state in \
                 home/. It was not started, and nothing outside this directory was written.\n\
                 A fleet started on it waits for you to press Take over in its cockpit, so only do \
                 that once the fleet it came from is stopped.\n\
                 Git worktrees here still point at their original paths, so do not run git \
                 inside one until it is back at that path: it would act on the original.\n\n\
                 NOT in this backup:\n  {}\n{}Credentials were never in it, so sign in again \
                 after moving to it.",
                into.display(),
                outcome.taken,
                outcome.skipped,
                docker_text(&manifest.docker),
                left_out_text(&outcome.closing.left_out),
            ))
        }
        Err(Stop::Cut(why)) => Err(format!(
            "{file} is incomplete: {why}. {finished} of {total} unit(s) are verified and in \
             place in {}. Run this again with a complete copy of the same backup and it \
             continues from there.\n{}",
            into.display(),
            docker_text(&manifest.docker),
        )),
        Err(Stop::Bad(why)) => Err(format!(
            "refused: {why}. {finished} of {total} unit(s) before it are verified and in place in \
             {}. The damaged unit was discarded.",
            into.display()
        )),
    }
}

/// What may stand in a fleet root before a move lands in it: this fleet's own install, which
/// bootstrap makes in receive mode before there is a skein to receive with; this restore's own
/// work; and the directory ext4 makes on the disk skein's own VM mounts there.
const FLEET_BEFORE_A_MOVE: &[&str] = &[".skein", WORK_DIR, "lost+found"];

/// `skein migrate receive <file> --here`: a move landing on this fleet, whatever it runs on.
///
/// The fleet's half lands in this fleet's root, beside the install bootstrap left there, which
/// must hold no box, except on the volume the bundle was written from, where a fleet that held
/// the volume before has its boxes from then set aside ([`set_aside_before`]). skein's half lands
/// in this fleet's volume, which is one of two things:
///
/// - **the volume the bundle was written from**, seen by both fleets, as on one Mac when sbx gives
///   way to skein's own VM: it holds the record its source wrote when it stopped for this move
///   (`fence::record_move_backup`) naming this very bundle. Then skein's half is checked and
///   dropped, because the volume already holds it, and so keeps every login and token it held.
///   This fleet is put in receive mode first ([`crate::fence::mark_receiving`]), so the cutover
///   checks the source stopped for this very backup, and the volume is refused if this fleet's
///   skein could not read it;
/// - **an empty volume**, as on another machine: skein's half lands there, waiting for a take-over
///   like any restore, and credentials, which a bundle never holds, are signed in again.
///
/// Each half is staged on its own disk, so neither rename crosses a file system.
struct Here {
    fleet: PathBuf,
    home: PathBuf,
    shared: bool,
}

impl Here {
    fn work(&self) -> PathBuf {
        self.fleet.join(WORK_DIR)
    }
    fn lands_in_home(name: &str) -> bool {
        !(name.starts_with("box:") || name == "fleet-state" || name == "fleet-files")
    }
    /// What `units` need of which disk. skein's half is not placed on a volume both fleets share, but
    /// each unit of it is staged beside the fleet to be checked, one at a time.
    fn room(&self, units: &[UnitLine]) -> Vec<(&Path, u64)> {
        let half = |home: bool| {
            let of = move |unit: &&UnitLine| Here::lands_in_home(&unit.name) == home;
            units.iter().filter(of).map(|unit| unit.bytes)
        };
        let fleet: u64 = half(false).sum();
        match self.shared {
            true => vec![(self.fleet.as_path(), fleet + half(true).max().unwrap_or(0))],
            false => super::room_asked(&self.home, half(true).sum(), &self.fleet, fleet),
        }
    }
}

impl Landing for Here {
    fn stage(&self, name: &str) -> PathBuf {
        if Here::lands_in_home(name) && !self.shared {
            self.home.join(WORK_DIR).join("stage")
        } else {
            self.work().join("stage")
        }
    }
    fn root(&self, top: &str) -> Option<PathBuf> {
        match top {
            "fleet" => Some(self.fleet.clone()),
            "home" => Some(self.home.clone()),
            _ => None,
        }
    }
    fn save(&self, receipt: &Receipt) -> Result<(), String> {
        write_receipt(&self.work().join("receipt.json"), receipt)
    }
    fn discards(&self, top: &str) -> bool {
        self.shared && top == "home"
    }
}

/// Give each box that arrived in `fleet` its project quota now (`fleet::quota::adopt_box`), as its
/// first start would, so the fleet reads its disk use from the volume from the moment it lands
/// rather than walking it. The sentence for the receive's report: empty where the volume keeps no
/// projects (a fleet root on sbx's or a test's disk), and the reason where a box could not be given
/// one, which its start tries again.
fn adopt_boxes(fleet: &Path) -> Result<String, String> {
    let mut placed = Vec::new();
    let mut walked = Vec::new();
    let listing = fs::read_dir(fleet).map_err(|e| format!("listing {}: {e}", fleet.display()))?;
    for entry in listing.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let dir = entry.path();
        if FLEET_BEFORE_A_MOVE.contains(&name.as_str())
            || !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir())
        {
            continue;
        }
        let name = plain(&name);
        match crate::fleet::quota::adopt_box(&dir) {
            crate::fleet::quota::Adopted::Quota { .. } => placed.push(name),
            crate::fleet::quota::Adopted::Unsupported => {}
            crate::fleet::quota::Adopted::Walked(why) => walked.push(format!("{name}: {why}")),
        }
    }
    let mut said = String::new();
    if !placed.is_empty() {
        said.push_str(&format!(
            "Each is in a project quota of its own: {}. ",
            super::send::listed(&placed)
        ));
    }
    if !walked.is_empty() {
        said.push_str(&format!(
            "These could not be given a project quota, and are measured by walking them until \
             their next start tries again: {}. ",
            walked.join("; ")
        ));
    }
    Ok(said)
}

/// Inside a fleet's `.skein`: what a move onto it set aside of what the fleet held before, one
/// directory per backup, named by the backup.
const SET_ASIDE: &str = "set-aside";

/// **A move back onto a fleet that held this volume before** (`skein-fleet migrate --back`) finds
/// that fleet's boxes from before the volume left it: copies that stopped when the move away
/// stopped them, older than the ones arriving, which hold everything done since. They are set
/// aside whole into `aside`, by rename, as is the fleet state the backup brings a newer copy of,
/// so the newer copies land where they were and nothing of the old ones is deleted. So is what a move
/// onto this fleet that was given up had placed. Each moves by one rename, so a kill leaves every name
/// either still in place or set aside, and the rerun sets aside what is left.
fn set_aside_before(fleet: &Path, aside: &Path) -> Result<(), String> {
    let dot = fleet.join(".skein");
    let mut moving = Vec::new();
    let listing = match fs::read_dir(fleet) {
        Ok(listing) => listing,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("listing {}: {e}", fleet.display())),
    };
    for entry in listing.flatten() {
        let name = entry.file_name();
        if !FLEET_BEFORE_A_MOVE.contains(&name.to_string_lossy().as_ref()) {
            moving.push((fleet.join(&name), aside.join(&name)));
        }
    }
    for name in super::send::fleet_state() {
        if fs::symlink_metadata(dot.join(name)).is_ok() {
            moving.push((dot.join(name), aside.join(".skein").join(name)));
        }
    }
    for (from, to) in moving {
        let parent = to.parent().unwrap_or(aside);
        fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
        if fs::symlink_metadata(&to).is_ok() {
            return Err(format!(
                "{} and {} are both here, so nothing more was set aside or restored. Keep the one \
                 you want, move the other away, and run this again.",
                from.display(),
                to.display()
            ));
        }
        fs::rename(&from, &to)
            .map_err(|e| format!("setting {} aside as {}: {e}", from.display(), to.display()))?;
    }
    Ok(())
}

/// The receive's sentence for what [`set_aside_before`] set aside: empty when it set aside nothing.
fn set_aside_text(aside: &Path) -> Result<String, String> {
    let names = other_names(aside, &[".skein"])?;
    if names.is_empty() && !aside.join(".skein").exists() {
        return Ok(String::new());
    }
    let what = if names.is_empty() {
        "its fleet state".to_string()
    } else {
        format!("its copies of {}", super::send::listed(&names))
    };
    Ok(format!(
        "What this fleet held from before this move, {what}, is set aside in {} as it was: \
         what is placed now is newer and holds everything done since. Delete it once you no \
         longer want it: rm -rf {}\n",
        aside.display(),
        crate::util::paste_word(&aside.to_string_lossy())
    ))
}

/// Names in `dir` other than `allowed`, sorted; none for a directory that is not there.
fn other_names(dir: &Path, allowed: &[&str]) -> Result<Vec<String>, String> {
    let listing = match fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("listing {}: {e}", dir.display())),
    };
    let mut names: Vec<String> = listing
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !allowed.contains(&name.as_str()))
        .map(|name| plain(&name))
        .collect();
    names.sort();
    Ok(names)
}

/// Whether `home` is the volume `created`'s bundle was written from for a move.
fn written_from_here(home: &Path, created: &str) -> bool {
    fs::read(crate::fence::moving_out_path(home))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<crate::fence::MovingOut>(&bytes).ok())
        .is_some_and(|out| out.backup.as_deref() == Some(created))
}

/// Restore the backup at `file` onto this fleet: its root and its volume ([`Here`]).
pub fn migrate_receive_here(file: &str) -> Result<String, String> {
    let fleet = PathBuf::from(crate::util::fleet_root());
    let home = crate::config::skein_home();
    let Opened {
        mut reader,
        manifest,
        id,
        ..
    } = open_bundle(file)?;
    let shared = written_from_here(&home, &manifest.created);
    let landing = Here {
        fleet: fleet.clone(),
        home: home.clone(),
        shared,
    };
    let receipt_file = landing.work().join("receipt.json");
    let aside = fleet
        .join(".skein")
        .join(SET_ASIDE)
        .join(id.get(..16).unwrap_or(&id));
    let held = match fs::read(&receipt_file) {
        Ok(text) => Some(serde_json::from_slice::<Receipt>(&text).map_err(|_| {
            format!(
                "{} cannot be read, so nothing was restored. Remove {} and run this again.",
                receipt_file.display(),
                landing.work().display()
            )
        })?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("reading {}: {e}", receipt_file.display())),
    };
    // On a volume both fleets share, one of another backup is of a move before this one: it was given
    // up half way, or the volume has gone back since. What it placed is older than what arrives now.
    let mut receipt = match held.filter(|held| !shared || held.bundle == id) {
        Some(receipt) => {
            if receipt.bundle != id {
                return Err(format!(
                    "{} holds part of a different backup, so nothing was restored. Restore that \
                     one, or remove {} and what it placed.",
                    fleet.display(),
                    landing.work().display()
                ));
            }
            receipt
        }
        None => {
            if shared {
                // Before anything of this fleet changes: a volume the fleet's own skein cannot
                // read would be no use to it once it owns it.
                crate::volume::refuse_unusable(&home)?;
                crate::fence::mark_receiving(&home)?;
                set_aside_before(&fleet, &aside)?;
            }
            let boxes = other_names(&fleet, FLEET_BEFORE_A_MOVE)?;
            if !boxes.is_empty() {
                return Err(format!(
                    "{} already holds {}, so nothing was restored. A move lands only on a fleet \
                     with no boxes yet.",
                    fleet.display(),
                    super::send::listed(&boxes)
                ));
            }
            if !shared {
                let held = other_names(&home, &[WORK_DIR])?;
                if !held.is_empty() {
                    return Err(format!(
                        "{} already holds a skein ({}), and not the one this backup was written \
                         from for a move, so nothing was restored. On one machine, write the \
                         backup with `skein migrate send <file> --stop` on the fleet that owns \
                         this volume; on another, give this fleet an empty volume.",
                        home.display(),
                        super::send::listed(&held)
                    ));
                }
            }
            for (disk, need) in landing.room(&manifest.units) {
                check_room(disk, need)?;
            }
            fs::create_dir_all(landing.work())
                .map_err(|e| format!("creating {}: {e}", landing.work().display()))?;
            let receipt = Receipt {
                bundle: id.clone(),
                ..Receipt::default()
            };
            landing.save(&receipt)?;
            receipt
        }
    };
    if !shared {
        // As for a restore into a directory: a volume killed partway is never one a fleet adopts.
        prepare_for_take_over(&home)?;
    }

    let total = manifest.units.len();
    let mut finished = 0;
    match walk_units(
        &mut reader,
        &manifest,
        &landing,
        &mut receipt,
        &mut finished,
    ) {
        Ok(outcome) => {
            let quotas = adopt_boxes(&fleet)?;
            let before = set_aside_text(&aside)?;
            // Once, as for a restore into a directory.
            if !receipt.complete {
                record_written_at(&home, &manifest.source_home, shared)?;
                super::rollback::record_arrival(
                    &fleet,
                    &home,
                    &manifest.created,
                    manifest.source_sandbox.as_deref(),
                )?;
            }
            clear_stage(&home.join(WORK_DIR))?;
            receipt.complete = true;
            landing.save(&receipt)?;
            let volume = if shared {
                format!(
                    "skein's settings, repos, conversations, rules, logins and tokens stayed where \
                     they are: {} is the volume this backup was written from, which both fleets \
                     share, so its copy in the backup was checked and not placed.",
                    home.display()
                )
            } else {
                format!(
                    "skein's settings, repos, conversations and rules are in {}. Credentials were \
                     never in the backup: sign in to Claude again and paste each identity's \
                     GitHub token back once this fleet has taken over.\n\nNOT in this \
                     backup:\n  {}\n{}",
                    home.display(),
                    docker_text(&manifest.docker),
                    left_out_text(&outcome.closing.left_out)
                )
            };
            // The owner the volume names now: the fleet it came from on a shared volume, and the
            // restore's placeholder on a new one.
            let claim = crate::fence::read_owner(&home)
                .ok()
                .flatten()
                .map_or_else(|| "<owner-id>".to_string(), |owner| owner.fleet_id);
            Ok(format!(
                "Moved onto this fleet: {total} of {total} unit(s) verified by SHA-256 ({} placed \
                 now, {} already done).\nEvery box is in {} at the path it had, with its branch, \
                 uncommitted work and worktrees. {quotas}Nothing was started, and nothing of the \
                 fleet it came from was changed.\n{before}{volume}\n\nTo finish the move, take the volume \
                 over: skein fleet-owner claim {claim}",
                outcome.taken,
                outcome.skipped,
                fleet.display(),
            ))
        }
        Err(Stop::Cut(why)) => Err(format!(
            "{file} is incomplete: {why}. {finished} of {total} unit(s) are verified and in \
             place. Run this again with a complete copy of the same backup and it continues from \
             there."
        )),
        Err(Stop::Bad(why)) => Err(format!(
            "refused: {why}. {finished} of {total} unit(s) before it are verified and in place. \
             The damaged unit was discarded."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A move onto this fleet asks each disk for what lands on it**: on a volume both fleets
    /// share, room for the fleet's half and the one unit of skein's half being checked; else for
    /// both halves, of the one disk they share.
    ///
    /// What fails it: [`Here::room`] asking the fleet's disk for the whole bundle on a shared volume,
    /// or leaving skein's half out where it is placed.
    #[test]
    fn each_disk_is_asked_for_what_lands_on_it() {
        let dir = crate::testutil::tempdir();
        let units: Vec<UnitLine> = [
            ("settings", 1),
            ("repo:web", 40),
            ("transcripts", 30),
            ("fleet-state", 2),
            ("box:web-one", 100),
        ]
        .map(|(name, bytes)| UnitLine {
            name: name.into(),
            files: 1,
            bytes,
            sha256: String::new(),
        })
        .to_vec();
        let mut here = Here {
            fleet: dir.join("fleet"),
            home: dir.join("home"),
            shared: true,
        };
        assert_eq!(here.room(&units), [(here.fleet.as_path(), 142)]);
        here.shared = false;
        assert_eq!(here.room(&units), [(here.fleet.as_path(), 173)]);
    }
}

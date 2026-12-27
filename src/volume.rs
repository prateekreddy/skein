//! The durable volume — its schema version, and moving one.
//!
//! §2.1 of `docs/architecture.md`: the volume is the only thing that persists, and everything else is
//! reconstructible. `$SKEIN_HOME` was already a single relocatable root, which is what makes the
//! move itself close to a mount and an environment variable. This module is the rest of it — the
//! part that is not the move.
//!
//! **What the version covers, and what it deliberately does not.** `VERSION` is a statement about
//! the volume's *declared* files — `config.json`, `repos.json`, `places/`, `declared/`, the grants
//! and the package manifest. It is **not** a statement about the recorded ones: per-box status and
//! pane JSON are written by shell probes generated from the binary, so versioning those would tie
//! probe version to volume schema to binary version, three things that would then have to move
//! together. A probe writing a shape the reader does not know is already handled where it belongs,
//! by readers that treat an unparseable observation as absent.
//!
//! **The direction that matters is forward.** A volume written by a *newer* skein is refused
//! outright: half-reading it is how a fleet loses the fields it does not understand at the next
//! write. A volume written by an older one is adopted — there has only ever been one schema, so
//! the older-than branch is written for the day there are two.

use crate::config::skein_home;
use crate::util::write_atomic;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

mod bundle;
mod carry;
pub mod jobfiles;
#[cfg(test)]
mod kept;
mod plan;
mod receive;
mod repo;
mod rollback;
mod seal;
mod send;
mod uncommitted;
pub use carry::{
    move_plan, move_refusal, moves_dir, outgoing_bundle, receive_repo_file, send_repo_sealed,
    sweep_moves, BoxPart, MovePlan, Part, WRONG_PASSPHRASE,
};
pub use plan::migrate_plan;
pub use receive::{migrate_receive, migrate_receive_here};
pub use repo::{
    import_refusal, only_here, receive_repo, receive_repo_once, repo_boxes, repo_in_bundle,
    send_repo, take_back_import, RepoSendOptions,
};
pub use rollback::{migrate_rollback, Boxes as RollbackBoxes};
pub use seal::{
    migrate_seal, migrate_seal_command, migrate_unseal, migrate_unseal_command, PassphraseFrom,
};
pub use send::{migrate_send, migrate_send_for_move, SendOptions};

/// The volume schema this build writes until its update is sealed, and so the one the build before
/// it reads.
///
/// **The sealing rule** (TARGET.md 1c): a new build writes only what the previous build reads, so
/// the doorway's fall-back and a person's Roll back both land on a volume they can open. A change
/// to a declared file's shape, or to a box's layout on the volume, is a [`Migration`] in
/// [`PENDING`]; it runs, and `VERSION` moves past this number, only when the owner seals the
/// update from the Update pane. This number moves to the last sealed `to` in a later build, once
/// the build before that one is no longer something to roll back to.
pub const SCHEMA: u32 = 1;

/// One schema change this build carries and holds until the owner seals the update.
pub struct Migration {
    /// The schema the volume is at once this has run: one more than the entry before it, and
    /// [`SCHEMA`] + 1 for the first.
    pub to: u32,
    /// What it changes, as a phrase the Update pane lists.
    pub what: &'static str,
    /// The change itself, run once at sealing, before `VERSION` moves to `to`.
    pub run: fn(&Path) -> Result<(), String>,
}

/// The pending markers: one per migration this build holds, oldest first. Empty while there is
/// nothing to seal.
pub const PENDING: &[Migration] = &[];

/// The newest schema a build with `pending` reads: [`SCHEMA`], or the last pending `to`.
fn newest(pending: &[Migration]) -> u32 {
    pending.last().map_or(SCHEMA, |m| m.to)
}

/// Whether this build opens a volume at `schema`, as [`refuse_schema`] decides it.
fn reads_schema(schema: u32) -> bool {
    (SCHEMA..=newest(PENDING)).contains(&schema)
}

/// The migrations this volume has not had yet: what sealing would run. Empty once sealed, and on a
/// build with nothing pending.
pub fn unsealed(home: &Path) -> Vec<&'static Migration> {
    unsealed_in(home, PENDING)
}

fn unsealed_in<'a>(home: &Path, pending: &'a [Migration]) -> Vec<&'a Migration> {
    let at = schema_of(home).unwrap_or(SCHEMA);
    pending.iter().filter(|m| m.to > at).collect()
}

/// Why a seal did nothing.
#[derive(Debug, PartialEq, Eq)]
pub enum NotSealed {
    /// `to` is not what this build would seal to: the page read another build's answer.
    Moved,
    /// A migration or the write of `VERSION` failed. `VERSION` names the last step that finished.
    Failed(String),
}

/// Seal the update: run every pending migration this volume has not had, moving `VERSION` after
/// each, and answer the schema it is at. One way: after it, a build that reads only [`SCHEMA`]
/// refuses this volume. `to` is the schema the Update pane offered, so a stale page cannot seal
/// something it was not shown. Sealing a volume already at `to` does nothing.
pub fn seal_update(home: &Path, to: u32) -> Result<u32, NotSealed> {
    seal_in(home, PENDING, to)
}

fn seal_in(home: &Path, pending: &[Migration], to: u32) -> Result<u32, NotSealed> {
    if pending.is_empty() || to != newest(pending) {
        return Err(NotSealed::Moved);
    }
    refuse_schema(home, pending).map_err(NotSealed::Failed)?;
    // A number nobody can read is no reason to run every change again on a volume that had them.
    schema_or_why(home).map_err(NotSealed::Failed)?;
    for m in unsealed_in(home, pending) {
        (m.run)(home).map_err(|e| NotSealed::Failed(format!("{}: {e}", m.what)))?;
        write_atomic(
            &crate::state::home::version(home),
            home,
            format!("{}\n", m.to).as_bytes(),
        )
        .map_err(NotSealed::Failed)?;
    }
    Ok(schema_of(home).unwrap_or(SCHEMA))
}

/// The path this volume believes it lives at, canonical, or `None` on a volume from before the
/// marker existed.
pub fn written_at(home: &Path) -> Option<String> {
    fs::read_to_string(crate::state::home::written_at(home))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// This process's volume path in the form the marker is compared against.
///
/// Canonical, so `/home/x/.skein`, `/home/x/./.skein` and a symlinked parent are one answer rather
/// than three ways to be told a volume has moved when it has not.
pub fn here() -> PathBuf {
    crate::config::canonical_home()
}

/// Where this installation says it moved to, if it did.
pub fn moved_to() -> Option<String> {
    fs::read_to_string(crate::state::home::moved_to(&skein_home()))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The volume's schema version. `None` when there is no `VERSION` file — which is every
/// installation made before this existed, not an error.
pub fn schema_of(home: &Path) -> Option<u32> {
    schema_or_why(home).ok().flatten()
}

/// [`schema_of`], with a `VERSION` that is there and cannot be read, or holds no number, kept apart
/// from none: `Err` in the words `state::locks::unreadable_refusal` gives.
fn schema_or_why(home: &Path) -> Result<Option<u32>, String> {
    let path = crate::state::home::version(home);
    let why = match fs::read_to_string(&path) {
        Ok(text) => match text.trim().parse() {
            Ok(n) => return Ok(Some(n)),
            Err(e) => format!("{:?} is not a volume schema: {e}", text.trim()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => e.to_string(),
    };
    Err(crate::state::locks::unreadable_refusal(&path, &why))
}

/// Check the volume this process is about to use, and adopt it if it predates versioning.
///
/// Called once at startup by both binaries. Every refusal names the fix, because each of them is a
/// state somebody can be in for a perfectly good reason.
pub fn ensure_volume() -> Result<(), String> {
    let home = skein_home();
    refuse_unusable(&home)?;
    crate::fence::ensure_owner(&home, true)?;
    ensure_volume_unfenced()
}

/// [`ensure_volume`] without the owner check, for the commands a fenced fleet must still run.
pub fn ensure_volume_unfenced() -> Result<(), String> {
    let home = skein_home();
    refuse_unusable(&home)?;
    // What follows stamps the volume, which is its owner's to do, once that can be told.
    if matches!(
        crate::fence::standing(&home),
        crate::fence::Standing::Fenced(_)
            | crate::fence::Standing::Receiving
            | crate::fence::Standing::Unreadable(_)
    ) {
        return Ok(());
    }
    match schema_of(&home) {
        Some(_) => opened_where_it_was_written(&home),
        // No VERSION: an installation made before versioning existed. Adopting it is the whole of
        // the upgrade — nothing about its layout differs from schema 1, which is what schema 1 was
        // defined to be.
        None => {
            if !home.is_dir() {
                return Ok(()); // nothing here yet; the first write makes it
            }
            stamp(&home)
        }
    }
}

/// Every refusal [`ensure_volume`] makes without writing anything.
pub fn refuse_unusable(home: &Path) -> Result<(), String> {
    if let Some(target) = moved_to() {
        return Err(format!(
            "this installation was moved to {target}, and $SKEIN_HOME still points at {}.\n\
             Set it and try again:  export SKEIN_HOME={target}\n\
             Or, if you meant to keep using this one:  rm {}",
            home.display(),
            crate::state::home::moved_to(home).display()
        ));
    }
    if crate::state::home::migrating(home).exists() {
        return Err(format!(
            "{} holds a half-finished move: something copied into it and did not finish, so what \
             is there is not a whole installation.\n\
             Delete it and move again, or remove {} if you know the copy completed.",
            home.display(),
            crate::state::home::migrating(home).display()
        ));
    }
    refuse_schema(home, PENDING)
}

/// The schema half of [`refuse_unusable`], for a build holding `pending`: it reads [`SCHEMA`] and
/// every pending `to`, sealed or not.
fn refuse_schema(home: &Path, pending: &[Migration]) -> Result<(), String> {
    let newest = newest(pending);
    match schema_of(home) {
        Some(found) if found > newest => Err(format!(
            "{} was written by a newer skein (volume schema {found}; this one understands {newest}).\n\
             Upgrade skein, or point $SKEIN_HOME at another volume. Reading it anyway would drop \
             every field this binary does not know at the next write.",
            home.display()
        )),
        // Unreachable while there is one schema, and written for the day there are two: an older
        // volume needs a migration to run, and inventing one is worse than saying there is none.
        Some(found) if found < SCHEMA => Err(format!(
            "{} is volume schema {found} and this skein wants {SCHEMA}, with no migration between \
             them. Use a skein that understands {found}.",
            home.display()
        )),
        _ => Ok(()),
    }
}

/// Is this volume being opened at the path it was written at — and if not, does that matter yet?
///
/// **The failure it closes is silent, which is the only reason it is a refusal.** `repos.json` holds
/// each repo's `store`, and its `source` where that is a path, as absolute paths *under the volume*. Copy
/// a `.skein` somewhere else and point `$SKEIN_HOME` at the copy and it works perfectly — reading
/// and writing the **old** one, which the copy is quietly no longer. Everything looks healthy right
/// up until somebody deletes the original. Verified before this existed: a byte-identical copy
/// reported its store under the source path and `skein repos` said nothing.
///
/// Setting `$SKEIN_HOME` rewrites nothing, and `skein repoint` does ([`repoint`]).
///
/// **Nothing stale is repaired rather than refused.** A volume with no repos registered, or whose
/// repos all keep their stores elsewhere on purpose, has nothing pointing at the old path — so the
/// marker is simply wrong and gets corrected. Refusing there would be stopping somebody over a fact
/// with no consequence, which is how a check earns the reputation that gets it switched off.
fn opened_where_it_was_written(home: &Path) -> Result<(), String> {
    let here = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    let Some(recorded) = written_at(home) else {
        // A volume from before this marker. Adopting it is the whole of the upgrade, exactly as it
        // is for a volume with no VERSION — and there is nothing to compare against on one, so
        // treating its absence as suspicious would refuse every volume in existence.
        return remember_here(home);
    };
    // Resolved on both sides: a marker written by an older skein that recorded the literal path,
    // opened through a symlinked component, describes this very directory and would otherwise read
    // as a volume that had moved.
    if crate::util::resolved(&recorded) == crate::util::resolved(&here.to_string_lossy()) {
        return Ok(());
    }
    // Not known is not none: the marker is what makes this ask again, so it stays as it is.
    let stale = repoint(Path::new(&recorded), &here, false).map_err(|why| {
        format!(
            "this volume was written at {recorded} and $SKEIN_HOME points at {}, and skein could \
             not check whether what it records still names {recorded}: {why}.\n\
             Nothing was changed. If it does, skein here would read and write the volume over \
             there.\n\
             If you moved or copied it here:   put that file right, or move it out of the way, \
             and start skein again\n\
             If you meant the original:        export SKEIN_HOME={recorded}",
            here.display()
        )
    })?;
    if stale == 0 {
        return remember_here(home);
    }
    Err(format!(
        "this volume was written at {recorded} and $SKEIN_HOME points at {}.\n\
         {stale} path(s) it records still name {recorded}, so skein here would read and write the \
         volume over there — and everything would look fine until that one was deleted.\n\
         If you moved or copied it here:   skein repoint\n\
         If you meant the original:        export SKEIN_HOME={recorded}",
        here.display()
    ))
}

/// `skein repoint` — make a volume that was moved by hand consistent with where it now is.
///
/// The repair half of [`opened_where_it_was_written`]: the copying already happened, by whatever
/// means somebody used, and what is left is the paths the volume records about itself
/// ([`repoint`]).
///
/// **Only paths under the recorded home are touched.** A store deliberately kept elsewhere — another
/// disk, a shared location — is not this command's business, and rewriting it would move somebody's
/// data in a way they did not ask for. That rule is [`repoint`]'s and is why this reuses it rather
/// than doing its own walk.
pub fn repoint_here() -> Result<String, String> {
    let home = skein_home();
    let here = home.canonicalize().unwrap_or_else(|_| home.clone());
    if !here.is_dir() {
        return Err(format!("there is no volume at {}", here.display()));
    }
    let Some(recorded) = written_at(&home) else {
        remember_here(&home)?;
        return Ok(format!(
            "{} did not say where it was written; it does now, and nothing needed repointing",
            here.display()
        ));
    };
    if crate::util::resolved(&recorded) == crate::util::resolved(&here.to_string_lossy()) {
        return Ok(format!(
            "{} is already where it says it was written; nothing to repoint",
            here.display()
        ));
    }
    let moved = repoint(Path::new(&recorded), &here, true)?;
    remember_here(&home)?;
    Ok(format!(
        "{moved} path(s) repointed from {recorded} to {}.\n\
         The volume at {recorded} is untouched — nothing was deleted, and it is still a whole \
         installation if you want to go back to it.",
        here.display()
    ))
}

/// Write the schema version onto a volume: [`SCHEMA`], never a pending one, which only
/// [`seal_update`] writes. A volume already sealed past it keeps its number, so a move does not
/// unseal it, and one whose number cannot be read keeps that file as it is: skein starts, and says so.
pub fn stamp(home: &Path) -> Result<(), String> {
    fs::create_dir_all(home).map_err(|e| format!("mkdir {}: {e}", home.display()))?;
    match schema_or_why(home) {
        Ok(at) => write_atomic(
            &crate::state::home::version(home),
            home,
            format!("{}\n", at.map_or(SCHEMA, |n| n.max(SCHEMA))).as_bytes(),
        )?,
        Err(why) => eprintln!("skein: carrying on without this volume's schema number: {why}"),
    }
    remember_here(home)
}

/// Record the path this volume is at, so opening it from anywhere else is answerable.
///
/// Written beside `VERSION` and for the same reason: a volume that cannot say anything about itself
/// leaves every question about it to be inferred, and the inference here — comparing the absolute
/// paths in `repos.json` — has nothing to work with on a volume with no repos yet.
pub fn remember_here(home: &Path) -> Result<(), String> {
    let canonical = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    write_atomic(
        &crate::state::home::written_at(home),
        home,
        format!("{}\n", canonical.display()).as_bytes(),
    )
}

/// Kilobytes available on the filesystem holding `dir`, and kilobytes `dir` itself occupies.
///
/// `df`/`du` rather than `statvfs`: skein has no libc dependency and this is the whole of what would
/// be used from one. `None` when the tool cannot answer, which is treated as "cannot check" rather
/// than as "there is room" — docs/decisions/the-volume-is-the-only-thing-that-persists.md asks for a free-space precondition on every write, and a
/// precondition that passes when it could not be evaluated is not one.
pub fn available_kb(dir: &Path) -> Option<u64> {
    // A test's paths are on the real disk, so its plan and its send's floor read that machine's
    // free space unless it pinned one (SKEIN-1632).
    if let Some((_, _, avail_mib)) = crate::util::test_disk() {
        return Some(avail_mib * 1024);
    }
    let out = Command::new("df").arg("-Pk").arg(dir).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // `Filesystem 1024-blocks Used Available Capacity Mounted on` — the last line, 4th column.
    text.lines().nth(1)?.split_whitespace().nth(3)?.parse().ok()
}

/// What to ask of which disk for `home_need` under `home` and `fleet_need` under `fleet`: each its
/// own, or both of the one they share.
pub(crate) fn room_asked<'a>(
    home: &'a Path,
    home_need: u64,
    fleet: &'a Path,
    fleet_need: u64,
) -> Vec<(&'a Path, u64)> {
    use std::os::unix::fs::MetadataExt;
    let disk = |at: &Path| {
        std::fs::metadata(nearest_existing(at))
            .map(|m| m.dev())
            .ok()
    };
    match disk(home) == disk(fleet) {
        true => vec![(fleet, home_need + fleet_need)],
        false => vec![(home, home_need), (fleet, fleet_need)],
    }
}

/// The deepest ancestor of `path` that exists — the filesystem that will hold it.
pub(crate) fn nearest_existing(path: &Path) -> PathBuf {
    let mut walk = path.to_path_buf();
    loop {
        if walk.exists() {
            return walk;
        }
        match walk.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => walk = parent.to_path_buf(),
            _ => return PathBuf::from("/"),
        }
    }
}

/// Is `value` at or under `base`, and if so, what is below it?
///
/// Compared with [`resolved`] on both sides, so the two ways of spelling one directory match. The
/// suffix comes back from the RESOLVED value, which is what makes the rewritten path absolute and
/// unambiguous rather than half one spelling and half the other.
///
/// `starts_with` on the base plus a separator, never on the base alone: a sibling directory called
/// `~/.skein-old` shares the prefix and is a different installation.
fn below(value: &str, base: &str) -> Option<String> {
    let value = crate::util::resolved(value);
    let base = crate::util::resolved(base);
    if value == base {
        return Some(String::new());
    }
    value
        .strip_prefix(&format!("{base}/"))
        .map(|rest| format!("/{rest}"))
}

/// Rewrite the paths a moved installation records about itself.
///
/// **The failure this prevents is silent, which is why it is here and not a note.** `repos.json`
/// holds each repo's store as an *absolute* path under the volume — `~/.skein/repos/<id>/store/…` —
/// so a copied installation goes on reading and writing the **old** one. It works perfectly, for as
/// long as the old volume exists, and the new volume's copy of the store quietly stops being the one
/// anybody uses. Then somebody deletes the old volume, as the report above tells them to.
///
/// Only paths **under the old home** are touched. A store somebody deliberately put elsewhere — on
/// another disk, in a shared location — is not this move's business, and rewriting it would move
/// their data in a way nobody asked for.
///
/// `apply` is what makes this answerable *before* it is done. [`ensure_volume`] needs the count and
/// must not write — a volume that turns out to have nothing stale is one it repairs quietly, and a
/// volume that does is one it refuses. Two walks would be two things to keep in step, and the one
/// that only counted would be the one nobody exercised.
fn repoint(source: &Path, target: &Path, apply: bool) -> Result<usize, String> {
    let old = source.to_string_lossy().to_string();
    let new = target.to_string_lossy().to_string();
    let point = |repos: &mut Vec<crate::state::repos::Repo>| {
        let mut moved = 0usize;
        for repo in repos.iter_mut() {
            for value in [&mut repo.store, &mut repo.source] {
                let Some(rest) = below(value, &old) else {
                    continue;
                };
                *value = format!("{new}{rest}");
                moved += 1;
            }
        }
        let ids: Vec<String> = repos.iter().map(|repo| repo.id.clone()).collect();
        (moved, ids)
    };
    // Written under the list's lock, so a repo added or changed meanwhile is not written over.
    let (moved, ids) = match apply {
        true => crate::repos::update_repos_at(target, |repos| {
            let (moved, ids) = point(repos);
            Ok((moved > 0, (moved, ids)))
        })?,
        false => point(&mut crate::state::repos::read(target)?),
    };
    Ok(moved + repoint_remotes(&old, &new, target, &ids, apply)?)
}

/// The git remotes that name a repo's mirror or master copy under the old home, rewritten for the
/// new one: each box checkout's under this fleet root, and each repo's own mirror's (a repo that
/// lives on this machine only fetches its mirror from its master copy by path). A box clones from
/// the mirror and keeps it as `local` (`fleet::clone_script`), by the path the volume had then, so
/// a volume seen at another path leaves every `git fetch local` failing. Rewritten as text and
/// never by running git, as one repo's import does it (`repo::rewrite_urls`). Answers how many
/// values name the old home.
fn repoint_remotes(
    old: &str,
    new: &str,
    target: &Path,
    ids: &[String],
    apply: bool,
) -> Result<usize, String> {
    if ids.is_empty() {
        return Ok(0);
    }
    // Each file with the directory it is reached from, which no box can change.
    let mut files: Vec<(PathBuf, &str)> = ids
        .iter()
        .map(|id| (crate::state::home::repo_mirror(target, id), "config"))
        .collect();
    let root = PathBuf::from(crate::util::fleet_root());
    let unlisted = |e: std::io::Error| format!("listing {}: {e}", root.display());
    match fs::read_dir(&root) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(unlisted)?;
                if !entry.file_name().to_string_lossy().starts_with('.')
                    && entry.file_type().is_ok_and(|t| t.is_dir())
                {
                    files.push((entry.path(), crate::boxgit::CHECKOUT_CONFIG));
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(unlisted(e)),
    }
    let old = old.trim_end_matches('/');
    let new = new.trim_end_matches('/');
    let mut count = 0;
    for (from, file) in files {
        count += crate::boxgit::rewrite_config(&from, file, apply, |text| {
            let mut text = text.to_string();
            let mut changed = 0;
            for id in ids {
                let (rewritten, n) = repo::rewrite_urls(
                    &text,
                    &[format!("{old}/repos/{id}")],
                    &format!("{new}/repos/{id}"),
                );
                text = rewritten;
                changed += n;
            }
            (text, changed)
        })?;
    }
    Ok(count)
}

/// **After this fleet took the volume over, make what the volume records name where this fleet
/// sees it** (SKEIN-2003). A move's cutover (`fence::claim`) and a restore's take-over are the
/// moments a person says this is the volume now, and a fleet of another kind sees the same volume
/// at another path: sbx mounts it at the host's own path (`/Users/<you>/.skein`), skein's own VM at
/// `/mnt/host/.skein`, an Incus container wherever its disk device says, and a restore lands it
/// wherever it was received. What it records about its path — the stores in `repos.json` and the
/// boxes' git remotes ([`repoint`]) — is pointed here, and `written-at` with it, so the refusal in
/// [`opened_where_it_was_written`] does not stand between the person and the fleet they just took.
/// A fleet taking a volume back (a rollback) points it back the same way. `None` when there was
/// nothing to point; the sentence to show otherwise.
pub fn settle_here() -> Result<Option<String>, String> {
    let home = skein_home();
    let here = home.canonicalize().unwrap_or_else(|_| home.clone());
    // A volume that never recorded its path has nothing to point; its next open records it.
    let Some(recorded) = written_at(&home) else {
        return Ok(None);
    };
    if crate::util::resolved(&recorded) == crate::util::resolved(&here.to_string_lossy()) {
        return Ok(None);
    }
    let moved = repoint(Path::new(&recorded), &here, true)?;
    remember_here(&home)?;
    Ok(Some(format!(
        "The volume was last used at {recorded} and this fleet sees it at {}, so {moved} recorded \
         path(s) and git remote(s) now name {}.",
        here.display(),
        here.display()
    )))
}

/// Kilobytes as something a person reads.
pub(crate) fn human(kb: u64) -> String {
    match kb {
        k if k >= 1024 * 1024 => format!("{:.1} GB", k as f64 / (1024.0 * 1024.0)),
        k if k >= 1024 => format!("{:.1} MB", k as f64 / 1024.0),
        k => format!("{k} KB"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// Every file a fresh store is built with, so a path into the volume cannot hide in one.
    fn every_file(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match path.is_dir() {
                true => every_file(&path, out),
                false => out.push(path),
            }
        }
    }

    /// The other half of a move, and the one that would have broken quietly.
    ///
    /// `repos.json` records where each store is, and [`repoint`] rewrites those. This asks the
    /// opposite question: can a store hold a path back into the volume it was written on? If it can,
    /// a moved installation reads the OLD volume from inside a store that travelled correctly — and
    /// a hook command is the worst case, because a stale entry sits *beside* the working one, so the
    /// box comes up fine and announces a hook failure at every start, which reads as noise.
    ///
    /// Established by building a store and searching it, rather than by reading the writers and
    /// concluding: the writers are `kit::ensure_store` and `probes::ensure_probe_in` between them,
    /// and a claim about what they emit is exactly the kind that drifts. This is why no rewriter was
    /// written — the store holds no hook command, its default status line names
    /// `${SKEIN_FLEET_ROOT:-/boxes}/.skein/…`, resolved inside the box at run time, and the only
    /// absolute path in the whole store is the one this test would catch if somebody added it.
    #[test]
    fn a_store_holds_no_path_into_the_volume_it_was_written_on() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        let store = crate::state::home::repo_store(&home, "demo").join(".claude");
        let made = crate::kit::ensure_store(&store);
        std::env::remove_var("SKEIN_HOME");
        made.expect("a store is built");

        let volume = home.to_string_lossy().into_owned();
        let mut files = Vec::new();
        every_file(&store, &mut files);
        assert!(
            files.len() > 10,
            "the store came up nearly empty: {files:?}"
        );
        let mut naming: Vec<String> = Vec::new();
        for file in &files {
            let Ok(body) = fs::read(file) else { continue };
            if String::from_utf8_lossy(&body).contains(&volume) {
                naming.push(file.strip_prefix(&store).unwrap().display().to_string());
            }
        }
        assert!(
            naming.is_empty(),
            "these files name the volume they were written on, so a moved installation would read \
             the old one from inside a store that travelled correctly: {naming:?}\n\
             a path a box needs belongs under $CLAUDE_PROJECT_DIR, which is resolved inside the box"
        );
    }

    /// A populated volume: enough shapes that a copy which skipped one would be caught.
    fn populate(home: &Path) {
        fs::create_dir_all(crate::state::boxes::of_box(home, "web-main")).unwrap();
        fs::create_dir_all(crate::state::declared::of_box(home, "web-main")).unwrap();
        fs::create_dir_all(crate::state::home::repo_mirror(home, "web")).unwrap();
        fs::write(crate::state::home::config(home), "{}").unwrap();
        fs::write(crate::state::home::repos(home), "[]").unwrap();
        fs::write(
            crate::state::boxes::of_box(home, "web-main").join("conversation.jsonl"),
            "{}",
        )
        .unwrap();
        fs::write(
            crate::state::declared::of_box(home, "web-main").join("privileged"),
            "1",
        )
        .unwrap();
        // A symlink, because the volume is full of them — a store reached through one, a kit file
        // linked rather than copied — and a copy that turned links into duplicates would look
        // perfectly correct until something followed one out of the volume.
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "../repos/web/mirror",
            crate::state::boxes::of_box(home, "web-main").join("mirror"),
        )
        .unwrap();
        fs::create_dir_all(crate::state::home::private(home)).unwrap();
        let token = crate::state::home::private(home).join("api-token");
        fs::write(&token, "secret").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    /// `df` answers about a real filesystem, and a size is written as a person reads it. What would
    /// make it fail: a `df` whose output moved a column, which reads as no answer.
    #[test]
    fn free_space_is_measured_and_said() {
        let dir = tempdir();
        let free = available_kb(&dir).expect("df could not answer about a real filesystem");
        assert!(free > 0, "a writable filesystem reported no room at all");
        assert_eq!(human(1536), "1.5 MB");
        assert_eq!(human(2 * 1024 * 1024), "2.0 GB");
    }

    /// A volume from a newer skein is refused, not half-read.
    ///
    /// The direction is the point. Reading a newer volume anyway works right up until the first
    /// write, which drops every field this binary does not know about — and the field it drops
    /// silently is as likely to be a grant or a placement as a cosmetic setting.
    #[test]
    fn a_volume_from_a_newer_skein_is_refused() {
        let _g = env_lock();
        let home = tempdir();
        // Bound after the directory above, so the pin goes back before the directory it
        // names is removed — and from `Drop`, so it goes back on the failing path too.
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        populate(&home);

        fs::write(
            crate::state::home::version(&home),
            format!("{}\n", SCHEMA + 1),
        )
        .unwrap();
        let why = ensure_volume().unwrap_err();
        assert!(why.contains("newer skein"), "{why}");
        assert!(
            why.contains("Upgrade skein"),
            "the refusal must name the fix: {why}"
        );

        // And an installation from before versioning is adopted rather than refused: nothing about
        // its layout differs from schema 1, which is what schema 1 was defined to be.
        fs::remove_file(crate::state::home::version(&home)).unwrap();
        ensure_volume().unwrap();
        assert_eq!(schema_of(&home), Some(SCHEMA));
    }

    /// **A schema number skein cannot read is kept: skein starts without it, and nothing is
    /// sealed.** What would make it fail: `stamp` writing [`SCHEMA`] over it, which unseals a sealed
    /// volume so that a build that cannot read it opens it; or a seal running every change again.
    #[test]
    fn a_schema_number_that_cannot_be_read_is_never_written_over() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        populate(&home);
        let file = crate::state::home::version(&home);
        fs::write(&file, "2 or so\n").unwrap();
        ensure_volume().expect("an unreadable number stopped skein starting");
        match seal_in(&home, HELD, SCHEMA + 1) {
            Err(NotSealed::Failed(why)) => {
                assert!(why.contains(&file.display().to_string()), "{why}")
            }
            other => panic!("{other:?}"),
        }
        assert!(!home.join("layout-moved").exists(), "the change ran");
        assert_eq!(fs::read_to_string(&file).unwrap(), "2 or so\n");
    }

    /// A pending migration for the sealing tests: a box layout change, written as a marker file so
    /// the test can see whether it ran.
    fn moves_the_layout(home: &Path) -> Result<(), String> {
        fs::write(home.join("layout-moved"), "").map_err(|e| e.to_string())
    }
    const HELD: &[Migration] = &[Migration {
        to: SCHEMA + 1,
        what: "boxes keep their files in a new place",
        run: moves_the_layout,
    }];

    /// The sealing rule, unsealed (TARGET.md 1c): a build holding a schema change opens and stamps
    /// the volume without moving its number or running the change, so the build before it still
    /// opens the volume, which is what Roll back and the doorway's fall-back start.
    #[test]
    fn a_pending_schema_change_runs_unsealed_without_moving_the_number() {
        let home = tempdir();
        stamp(&home).unwrap();
        refuse_schema(&home, HELD).expect("the new build opens the volume");
        stamp(&home).unwrap();
        assert_eq!(schema_of(&home), Some(SCHEMA), "unsealed, the number moved");
        assert!(
            !home.join("layout-moved").exists(),
            "unsealed, the change ran"
        );
        assert_eq!(unsealed_in(&home, HELD).len(), 1);
    }

    /// Roll back before sealing: the build before, which holds nothing pending, opens and stamps
    /// the volume the new build ran on, and rolling forward again still has the seal to offer.
    #[test]
    fn rolling_back_before_sealing_opens_the_volume_and_leaves_the_seal_to_come() {
        let home = tempdir();
        stamp(&home).unwrap();
        refuse_schema(&home, HELD).unwrap();
        stamp(&home).unwrap();
        // The build before.
        refuse_schema(&home, &[]).expect("the build before refuses an unsealed volume");
        stamp(&home).unwrap();
        assert_eq!(schema_of(&home), Some(SCHEMA));
        // Forward again, and sealed.
        assert_eq!(unsealed_in(&home, HELD).len(), 1);
        assert_eq!(seal_in(&home, HELD, SCHEMA + 1), Ok(SCHEMA + 1));
    }

    /// Sealing runs the change and moves the number, once, and only to what the pane offered.
    /// After it the build before refuses the volume, which is why the card calls it one way.
    #[test]
    fn sealing_moves_the_number_and_the_build_before_refuses_the_volume() {
        let home = tempdir();
        stamp(&home).unwrap();
        assert_eq!(seal_in(&home, HELD, SCHEMA + 2), Err(NotSealed::Moved));
        assert_eq!(seal_in(&home, &[], SCHEMA + 1), Err(NotSealed::Moved));
        assert_eq!(
            schema_of(&home),
            Some(SCHEMA),
            "a refused seal moved the number"
        );

        assert_eq!(seal_in(&home, HELD, SCHEMA + 1), Ok(SCHEMA + 1));
        assert_eq!(schema_of(&home), Some(SCHEMA + 1));
        assert!(
            home.join("layout-moved").exists(),
            "sealing did not run the change"
        );
        assert!(unsealed_in(&home, HELD).is_empty());
        refuse_schema(&home, HELD).expect("the sealing build opens what it sealed");
        // A move stamps its copy; a sealed volume keeps its number.
        stamp(&home).unwrap();
        assert_eq!(
            schema_of(&home),
            Some(SCHEMA + 1),
            "stamping unsealed a sealed volume"
        );
        // Sealing again does nothing.
        fs::remove_file(home.join("layout-moved")).unwrap();
        assert_eq!(seal_in(&home, HELD, SCHEMA + 1), Ok(SCHEMA + 1));
        assert!(
            !home.join("layout-moved").exists(),
            "a second seal ran the change again"
        );

        let why = refuse_schema(&home, &[]).expect_err("the build before opened a sealed volume");
        assert!(why.contains("newer skein"), "{why}");
    }

    /// The shape [`seal_update`] relies on: pending numbers start one above [`SCHEMA`] and go up by
    /// one, so the last is what a seal moves to and the first is the one the build before refuses.
    #[test]
    fn pending_migrations_count_up_from_the_schema_this_build_writes() {
        for (i, m) in PENDING.iter().enumerate() {
            assert_eq!(m.to, SCHEMA + 1 + i as u32, "{}", m.what);
        }
    }

    /// A volume that was moved refuses to be used by the path that no longer holds it.
    #[test]
    fn the_volume_you_moved_away_from_does_not_quietly_get_used_again() {
        let _g = env_lock();
        let home = tempdir();
        // Bound after the directory above, so the pin goes back before the directory it
        // names is removed — and from `Drop`, so it goes back on the failing path too.
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        populate(&home);
        let elsewhere = tempdir();
        let target = elsewhere.join("volume");
        populate(&target);
        fs::write(
            crate::state::home::moved_to(&home),
            format!("{}\n", target.display()),
        )
        .unwrap();

        // Still pointed at the old path, which is the mistake everybody makes once.
        let why = ensure_volume().unwrap_err();
        assert!(
            why.contains(&target.display().to_string()),
            "the refusal does not name where the volume went: {why}"
        );
        assert!(why.contains("export SKEIN_HOME="), "{why}");

        // The new one is fine, and saying so is what makes the refusal above a signpost rather
        // than a wall.
        env.set("SKEIN_HOME", &target);
        ensure_volume().unwrap();

        // And the refusal is undoable by the sentence it prints.
        env.set("SKEIN_HOME", &home);
        fs::remove_file(crate::state::home::moved_to(&home)).unwrap();
        ensure_volume().unwrap();
    }

    /// The guard still fires when the volume is reached through a symlink.
    ///
    /// **Written because macOS is the ordinary case and this suite had never run there.** `/var` is
    /// a symlink to `/private/var` and `$TMPDIR` lives under it, so a volume's marker says
    /// `/private/var/…` while the store paths in its own `repos.json` say `/var/…` — one directory,
    /// two spellings, no shared prefix. Every `starts_with` in `repoint` answered "no", and the two
    /// consequences were the opposite of harmless: `skein repoint` reported "0 paths repointed" and
    /// rewrote nothing, and `ensure_volume` found nothing stale and quietly ADOPTED the copy. The
    /// one check standing between somebody and a copied volume that keeps writing to the original
    /// disarmed itself, silently, on the platform skein is mostly run on.
    ///
    /// Reproduced here on any unix by building the same shape by hand, because a bug that only
    /// appears on a machine the tests are not run on is a bug that comes back.
    #[cfg(unix)]
    #[test]
    fn a_volume_reached_through_a_symlink_is_still_told_apart_from_its_copy() {
        let _g = env_lock();
        let scratch = tempdir();
        let real = scratch.join("real");
        fs::create_dir_all(&real).unwrap();
        // The `/var` → `/private/var` shape: the volume is opened through `link`, and everything
        // that canonicalises sees `real`.
        std::os::unix::fs::symlink(&real, scratch.join("link")).unwrap();
        let home = scratch.join("link").join("vol");
        fs::create_dir_all(&home).unwrap();

        let fleet = scratch.join("fleet");
        fs::create_dir_all(&fleet).unwrap();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        populate(&home);
        // A store spelled the way somebody reached it — through the link — which is what
        // `skein add` records. The marker will be written canonically, and those two strings share
        // no prefix at all.
        fs::write(
            crate::state::home::repos(&home),
            serde_json::to_vec(&serde_json::json!([{
                "id": "inside",
                "source": "https://example.invalid/x.git",
                "source_tree": "",
                "store": crate::state::home::repo_store(&home, "inside").to_string_lossy(),
            }]))
            .unwrap(),
        )
        .unwrap();
        ensure_volume().unwrap();
        assert!(
            written_at(&home).is_some(),
            "the fixture never got a marker, so it proves nothing"
        );

        // Copied by hand, exactly as somebody backing up would.
        let copy = scratch.join("copy");
        let copied = std::process::Command::new("cp")
            .arg("-a")
            .arg(&home)
            .arg(&copy)
            .status()
            .expect("copy the volume");
        assert!(copied.success());

        env.set("SKEIN_HOME", &copy);
        let why = ensure_volume().expect_err(
            "a copy reached through a symlink was adopted as though it stood on its own \u{2014} \
             which is the whole failure, because it goes on writing to the original",
        );
        assert!(
            why.contains("skein repoint") && why.contains("export SKEIN_HOME="),
            "the refusal must name both intents: {why}"
        );

        // And the repair works from here, which is the half that reported "0 paths repointed".
        let said = repoint_here().unwrap();
        assert!(
            said.contains("1 path(s) repointed"),
            "the store under the volume was not repointed: {said}"
        );
        let after: Vec<serde_json::Value> =
            serde_json::from_str(&fs::read_to_string(crate::state::home::repos(&copy)).unwrap())
                .unwrap();
        let store = after[0]["store"].as_str().unwrap();
        assert!(
            crate::util::resolved(store)
                .starts_with(&crate::util::resolved(&copy.to_string_lossy())),
            "the copy's store still names the original: {store}"
        );
        ensure_volume().expect("a repointed copy stands on its own");
    }

    /// A half-finished copy is not an installation, and says so.
    #[test]
    fn a_half_copied_volume_is_refused_rather_than_read() {
        let _g = env_lock();
        let home = tempdir();
        // Bound after the directory above, so the pin goes back before the directory it
        // names is removed — and from `Drop`, so it goes back on the failing path too.
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        populate(&home);
        fs::write(crate::state::home::migrating(&home), "x").unwrap();
        let why = ensure_volume().unwrap_err();
        assert!(why.contains("half-finished move"), "{why}");
    }

    /// **A repo added while the volume's paths are being rewritten is kept, and named where the volume
    /// is now** (SKEIN-2142). What would make it fail: `repoint` reading and writing the list without
    /// its lock (it answers at once, and the add it did not see is written over).
    #[test]
    fn a_repo_added_during_a_repoint_is_not_lost() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let store = |id: &str| format!("/moved/from/repos/{id}/store");
        let list = |ids: &[&str]| {
            let repos: Vec<crate::state::repos::Repo> = ids
                .iter()
                .map(|id| crate::state::repos::Repo {
                    id: id.to_string(),
                    store: store(id),
                    ..Default::default()
                })
                .collect();
            crate::state::repos::write(&home, &repos).unwrap();
        };
        list(&["web"]);
        let held = crate::state::locks::take(&crate::state::locks::repos(&home)).unwrap();
        let at = home.to_path_buf();
        let going = std::thread::spawn(move || super::repoint(Path::new("/moved/from"), &at, true));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!going.is_finished(), "it did not wait for the list's lock");
        list(&["api", "web"]);
        drop(held);
        assert_eq!(going.join().unwrap(), Ok(2));
        let now: Vec<String> = crate::state::repos::read(&home)
            .unwrap()
            .into_iter()
            .map(|r| r.store)
            .collect();
        assert_eq!(
            now,
            ["api", "web"].map(|id| format!("{}/repos/{id}/store", home.display()))
        );
    }

    /// The failure this was written for, walked into on a real installation: a `.skein` copied
    /// somewhere else and opened there.
    ///
    /// It worked perfectly before this — reading and writing the volume it was copied *from*, with
    /// nothing said, right up until somebody deleted the original.
    #[test]
    fn a_volume_opened_where_it_was_not_written_refuses_and_says_which_thing_you_meant() {
        let _g = crate::testutil::env_lock();
        let old = crate::testutil::tempdir();
        let new = crate::testutil::tempdir();
        // The repoint reads the boxes' git remotes under the fleet root.
        let fleet = crate::testutil::tempdir();
        let store = crate::state::home::repo_store(&old, "demo");
        fs::create_dir_all(&store).unwrap();
        // The row carries `work`, a key no build reads any more, as a repos.json written before it
        // went still does: the volume opens with it, and repointing drops it rather than leave it
        // naming the original (asserted below, where the copy must not name the old volume).
        fs::write(
            crate::state::home::repos(&old),
            format!(
                r#"[{{"id":"demo","source":"{o}/repos/demo/master","store":"{s}","work":"{o}/repos/demo/work"}}]"#,
                o = old.display(),
                s = store.display()
            ),
        )
        .unwrap();

        // Opened where it was written: adopted, and it records where that is.
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", old.as_ref() as &Path);
        env.set("SKEIN_FLEET_ROOT", fleet.as_ref() as &Path);
        ensure_volume().expect("a volume opened in place is fine");
        assert_eq!(
            written_at(&old).map(PathBuf::from),
            Some(old.canonicalize().unwrap()),
            "the volume did not record where it lives, so nothing can tell later"
        );

        // Copied elsewhere, bit for bit, and opened there.
        let copied = std::process::Command::new("cp")
            .arg("-a")
            .arg(old.as_ref() as &Path)
            .arg(new.join("vol"))
            .status()
            .expect("copy the volume");
        assert!(copied.success());
        let there = new.join("vol");
        env.set("SKEIN_HOME", &there);
        let why = ensure_volume().expect_err(
            "a copy that still names the original was opened as though it stood on its own",
        );
        // Both intents, because both are real and they want opposite things.
        assert!(
            why.contains("skein repoint"),
            "the refusal does not say how to make this copy stand on its own: {why}"
        );
        assert!(
            why.contains(&format!(
                "export SKEIN_HOME={}",
                old.canonicalize().unwrap().display()
            )),
            "the refusal does not say how to get back to the original: {why}"
        );
        // And how much is actually at stake, rather than a bare "moved".
        assert!(why.contains("2 path(s)"), "{why}");

        // The repair, and then it stands on its own.
        let report = repoint_here().expect("repoint the copy");
        assert!(report.contains("2 path(s) repointed"), "{report}");
        ensure_volume().expect("a repointed volume opens");
        let repos = fs::read_to_string(crate::state::home::repos(&there)).unwrap();
        assert!(
            repos.contains(&there.canonicalize().unwrap().display().to_string()),
            "the copy still does not name itself: {repos}"
        );
        assert!(
            !repos.contains(&old.canonicalize().unwrap().display().to_string()),
            "the copy still names the volume it came from: {repos}"
        );

        // The original is untouched — nothing was moved, only copied, and it is still whole.
        //
        // Asserted as the property rather than as a substring: what matters is that the original's
        // stores still name the ORIGINAL, whichever way that path is spelled. A `contains` over the
        // raw JSON was really asking "is it written in the canonical form", which the original has
        // no reason to be — it was never rewritten, so it holds whatever `skein add` recorded.
        let source: Vec<serde_json::Value> =
            serde_json::from_str(&fs::read_to_string(crate::state::home::repos(&old)).unwrap())
                .unwrap();
        for repo in &source {
            for key in ["store", "source"] {
                let Some(path) = repo.get(key).and_then(|v| v.as_str()) else {
                    continue;
                };
                assert!(
                    crate::util::resolved(path)
                        .starts_with(&crate::util::resolved(&old.to_string_lossy())),
                    "repointing the copy edited the original: {key} is {path}"
                );
            }
        }
    }

    /// A wrong marker with nothing behind it is corrected, not thrown at somebody.
    ///
    /// A volume with no repos registered, or whose stores are all deliberately elsewhere, records a
    /// path that is merely out of date — there is no second copy for skein to read by mistake.
    /// Refusing there is stopping somebody over a fact with no consequence, which is how a check
    /// earns the reputation that gets it switched off.
    #[test]
    fn a_marker_that_is_wrong_about_nothing_is_fixed_rather_than_raised() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        fs::write(crate::state::home::version(&home), "1\n").unwrap();
        fs::write(
            crate::state::home::written_at(&home),
            "/somewhere/that/never/was\n",
        )
        .unwrap();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &Path);

        ensure_volume().expect("a volume with nothing stale must open");
        assert_eq!(
            written_at(&home).map(PathBuf::from),
            Some(home.canonicalize().unwrap()),
            "the stale marker was left in place, so this refuses again next time"
        );
    }

    /// **A check that could not be made is said, and is asked again at the next start**
    /// (SKEIN-2075). A copied volume names the original's stores, and one box's git config is not
    /// text, so how many paths name the original cannot be counted.
    ///
    /// What would make it fail: the count's error taken for none, which opens the copy on the
    /// original's stores and rewrites the marker, so nothing asks again.
    #[test]
    fn a_copy_whose_check_fails_is_refused_until_it_can_be_made() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let original = "/somewhere/else/.skein";
        fs::write(crate::state::home::version(&home), "1\n").unwrap();
        fs::write(
            crate::state::home::written_at(&home),
            format!("{original}\n"),
        )
        .unwrap();
        fs::write(
            crate::state::home::repos(&home),
            format!(r#"[{{"id":"demo","source":"","store":"{original}/repos/demo/store"}}]"#),
        )
        .unwrap();
        let config = fleet.join("demo-one").join(crate::boxgit::CHECKOUT_CONFIG);
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(&config, b"[user]\n\tname = \xff\xfe\n").unwrap();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &Path);
        env.set("SKEIN_FLEET_ROOT", fleet.as_ref() as &Path);

        let why = ensure_volume().expect_err("a copy that could not be checked was opened");
        assert!(
            why.contains("could not check") && why.contains(&config.display().to_string()),
            "{why}"
        );
        assert_eq!(
            written_at(&home).as_deref(),
            Some(original),
            "the marker was rewritten, so nothing asks again"
        );

        // Once it can be made, it says what it always said.
        fs::write(&config, "[user]\n\tname = t\n").unwrap();
        let why = ensure_volume().expect_err("the copy still names the original");
        assert!(why.contains("1 path(s)"), "{why}");
    }

    /// A volume from before the marker is adopted, exactly as one with no `VERSION` is.
    ///
    /// There is nothing to compare against on one, so treating the absence as suspicious would
    /// refuse every volume that exists today.
    #[test]
    fn a_volume_from_before_the_marker_is_adopted_rather_than_doubted() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        fs::write(crate::state::home::version(&home), "1\n").unwrap();
        fs::write(crate::state::home::config(&home), "{}").unwrap();
        assert!(written_at(&home).is_none(), "the fixture is not old enough");
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &Path);

        ensure_volume().expect("an installation from before the marker must open");
        assert_eq!(
            written_at(&home).map(PathBuf::from),
            Some(home.canonicalize().unwrap()),
            "adopting it is the whole of the upgrade, and it did not happen"
        );
    }
}

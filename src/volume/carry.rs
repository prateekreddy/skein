//! What moving one repo to another machine would carry, said before anything stops
//! (`docs/designs/move-a-repo.md`, "What the person sees and does", and move-a-repo.md §1 on the source): the
//! dialog's What goes, with sizes, read off the same places [`super::repo::send_repo`] packs.
//!
//! Nothing here writes. The sizes are the bytes on disk now, not following links; the bundle is
//! about as large, since its units are those directories as they are.

use super::available_kb;
use super::bundle::LeftOut;
use super::plan::{docker_names, plain};
use super::repo::{receive_repo, repo_boxes, send_repo, RepoSendOptions};
use super::seal::{is_sealed, migrate_seal, migrate_unseal, PassphraseFrom};
use super::send::{box_caches, box_reports, real_dir, Unit};
use crate::config::skein_home;
use crate::repos::{load_repos, move_to_text, sized, Stage};
use crate::state::belongs;
use crate::util::fleet_root;
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// A part of the repo the dialog ticks, with its size.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Part {
    pub bytes: u64,
    pub size: String,
}

impl Part {
    fn of(bytes: u64) -> Part {
        Part {
            bytes,
            size: sized(bytes),
        }
    }
}

/// One box of the repo, with what of it goes: its root under the fleet (checkout, home) without its
/// download caches, its state under skein's home (conversations, owner rules, declared files), and
/// what of its reports goes.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BoxPart {
    pub key: String,
    pub bytes: u64,
    pub size: String,
}

/// **What moving repo `id` would carry, and what it would not.** Refused, with the reason the
/// dialog says, for a repo that is not here to move: unknown, archived, already moving, or moved
/// here and not started.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MovePlan {
    pub id: String,
    pub boxes: Vec<BoxPart>,
    /// Every box together.
    pub boxes_total: Part,
    /// The repo's directory under skein's home: mirror, store, shared folder, a machine-only repo's
    /// master copy. Without its download cache.
    pub shared: Part,
    /// The repo's own rules and its memory history.
    pub memories: Part,
    /// The download caches, the repo's shared one and each box's own. Not ticked unless asked.
    pub caches: Part,
    /// What goes without the caches, and with them.
    pub total: Part,
    pub total_with_caches: Part,
    /// Free on the disk skein's home is on, when it can be read. A move by file writes the bundle
    /// and then its sealed copy beside it, so it needs about twice `total` while it is written.
    pub free: Option<Part>,
    /// What never travels.
    pub never_sent: String,
    /// What is not moved: Docker's volumes, named as `migrate send` names them, and what
    /// [`super::repo::stays_here`] finds.
    pub not_moved: String,
}

/// The bytes under `path`, not following links, leaving out anything under one of `skip`.
fn bytes_under(path: &Path, skip: &HashSet<PathBuf>) -> u64 {
    if skip.contains(path) {
        return 0;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    fs::read_dir(path)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| bytes_under(&entry.path(), skip))
                .sum()
        })
        .unwrap_or(0)
}

/// Why repo `id` is not one to move from here, or `None` when it is.
pub fn move_refusal(id: &str) -> Option<String> {
    let repos = match load_repos() {
        Ok(repos) => repos,
        Err(why) => return Some(format!("{why}, so {id} was not moved.")),
    };
    let Some(repo) = repos.into_iter().find(|r| r.id == id) else {
        return Some(format!("There is no repo called {id} here."));
    };
    if repo.arrival.is_some() {
        return Some(format!(
            "{id} was moved here and has not started yet, so it is not moved on from here."
        ));
    }
    if let Some(moving) = &repo.moving {
        let to = move_to_text(&moving.to);
        return Some(match moving.arrived {
            true => format!("{id} was already moved to {to}, so it is not moved again from here."),
            false => format!(
                "{id} is already moving to {to}. Unarchive it on its page to call that move off \
                 first."
            ),
        });
    }
    if repo.archived {
        return Some(format!(
            "{id} is archived. Unarchive it first, so what is moved is the repo as it runs."
        ));
    }
    None
}

/// **What moving repo `id` would carry**, as [`MovePlan`] says. Asks Docker for its volumes, so it
/// is run off the async threads.
pub fn move_plan(id: &str) -> Result<MovePlan, String> {
    if let Some(why) = move_refusal(id) {
        return Err(why);
    }
    let repo = load_repos()?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| format!("There is no repo called {id} here."))?;
    let fleet = PathBuf::from(fleet_root());

    let repo_dir = crate::state::home::repo(&skein_home(), id);
    let mut repo_cache = HashSet::new();
    if let Some(cache) = crate::kit::repo_cache_dir(Path::new(&repo.store)) {
        if cache.starts_with(&repo_dir) && real_dir(&cache) {
            repo_cache.insert(cache);
        }
    }
    let shared = bytes_under(&repo_dir, &repo_cache);
    let mut caches: u64 = repo_cache
        .iter()
        .map(|c| bytes_under(c, &HashSet::new()))
        .sum();
    let memories: u64 = belongs::of(belongs::Whose::Repo)
        .map(|part| crate::state::belongs::at(&skein_home(), &fleet, part, id))
        .filter(|at| *at != repo_dir)
        .map(|at| bytes_under(&at, &HashSet::new()))
        .sum();

    let mut boxes = Vec::new();
    for key in repo_boxes(id)? {
        let root = fleet.join(&key);
        let box_cache = box_caches(&root);
        caches += box_cache
            .iter()
            .map(|c| bytes_under(c, &HashSet::new()))
            .sum::<u64>();
        let held: u64 = belongs::of(belongs::Whose::Box)
            .filter(|part| part.in_home() && part.with_repo == belongs::Moves::Goes)
            .map(|part| {
                let at = crate::state::belongs::at(&skein_home(), &fleet, part, &key);
                bytes_under(&at, &HashSet::new())
            })
            .sum();
        let mut reports = Unit::new(String::new());
        box_reports(&key, &mut reports, &mut LeftOut::default());
        let reported: u64 = (reports.roots.iter())
            .map(|part| bytes_under(&part.source, &HashSet::new()))
            .sum();
        let bytes = bytes_under(&root, &box_cache) + held + reported;
        boxes.push(BoxPart {
            key,
            bytes,
            size: sized(bytes),
        });
    }
    let boxes_total: u64 = boxes.iter().map(|b| b.bytes).sum();
    let total = boxes_total + shared + memories;

    let mut not_moved = match docker_names() {
        Ok((volumes, _)) if volumes.is_empty() => {
            "Docker containers and volumes of its boxes stay on this machine. Docker here reports \
             no volumes."
                .to_string()
        }
        Ok((volumes, _)) => format!(
            "Docker containers and volumes of its boxes stay on this machine. Docker here has \
             these volumes, and none of them goes: {}.",
            volumes.join(", ")
        ),
        Err(why) => format!(
            "Docker containers and volumes of its boxes stay on this machine. Docker did not \
             answer ({}), so which volumes there are is not known.",
            plain(&why)
        ),
    };
    let keys: Vec<String> = boxes.iter().map(|b| b.key.clone()).collect();
    let here = super::repo::stays_here(&repo, &keys);
    if !here.grants.is_empty() {
        not_moved.push_str(&format!(
            " Write access you gave its boxes stays too, and a box can ask for it again there: {}.",
            super::send::listed(&here.grants)
        ));
    }
    if !here.talks.is_empty() {
        not_moved.push_str(&format!(
            " The conversations of its deleted boxes stay too: {}.",
            super::send::listed(&here.talks)
        ));
    }
    if !here.copies.is_empty() {
        not_moved.push_str(&format!(
            " So do the copies of its boxes saved when this fleet was rebuilt: {}.",
            super::send::listed(&here.copies)
        ));
    }
    Ok(MovePlan {
        id: id.to_string(),
        boxes,
        boxes_total: Part::of(boxes_total),
        shared: Part::of(shared),
        memories: Part::of(memories),
        caches: Part::of(caches),
        total: Part::of(total),
        total_with_caches: Part::of(total + caches),
        free: available_kb(&crate::config::canonical_home())
            .map(|kb| Part::of(kb.saturating_mul(1024))),
        never_sent: "Never sent: tokens and logins. On the other machine the repo uses the \
                     identity you choose there."
            .into(),
        not_moved,
    })
}

pub use crate::repos::{moves_dir, outgoing_bundle, sweep_moves};

/// `file`, when it is a new file directly in [`moves_dir`]; `None` for a file anywhere else, which
/// the send checks as every bundle's destination is checked.
pub(super) fn in_moves_dir(file: &Path) -> Result<Option<PathBuf>, String> {
    if file.parent() != Some(moves_dir().as_path()) {
        return Ok(None);
    }
    if fs::symlink_metadata(file).is_ok() {
        return Err(format!(
            "{} already exists, and a move never overwrites a file.",
            file.display()
        ));
    }
    fs::create_dir_all(moves_dir())
        .map_err(|e| format!("creating {}: {e}", moves_dir().display()))?;
    Ok(Some(file.to_path_buf()))
}

/// Where a sealed send keeps the plain bundle while it is sealed: beside the sealed file, hidden,
/// and removed whatever happens.
fn plain_beside(sealed: &Path) -> PathBuf {
    let name = sealed
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    sealed.with_file_name(format!(".{name}.unsealed.{}", std::process::id()))
}

/// **Pack repo `id` and seal it with a passphrase into `sealed`** (`docs/designs/move-a-repo.md`,
/// "By file", owner's answer 2): [`send_repo`] into a plain bundle beside it, then
/// [`migrate_seal`], then the plain bundle removed, sealed or not, so nothing readable is left.
/// The repo must already be stopped for the move, as for [`send_repo`]. `begins` is told each stage
/// before it begins, and may refuse it.
pub fn send_repo_sealed(
    id: &str,
    sealed: &Path,
    options: &RepoSendOptions,
    from: &PassphraseFrom,
    mut begins: impl FnMut(Stage) -> Result<(), String>,
) -> Result<String, String> {
    if fs::symlink_metadata(sealed).is_ok() {
        return Err(format!(
            "{} already exists, and a move never overwrites a file. Name a new one.",
            sealed.display()
        ));
    }
    let plain = plain_beside(sealed);
    let _ = fs::remove_file(&plain);
    begins(Stage::Pack)?;
    let packed = send_repo(id, &plain.to_string_lossy(), options);
    let sealed_said = packed.and_then(|_| {
        begins(Stage::Seal)?;
        migrate_seal(&plain, sealed, from)
    });
    let _ = fs::remove_file(&plain);
    sealed_said?;
    let bytes = fs::metadata(sealed).map(|m| m.len()).unwrap_or(0);
    let left = match super::repo::only_here(id, &repo_boxes(id)?)? {
        left if left.is_empty() => String::new(),
        left => format!("\nNot in the file, so only here: {}.", left.join(", ")),
    };
    Ok(format!(
        "Packed and sealed {id} into {} ({}). It was read back with the passphrase and matches. \
         Nothing readable of it is left beside it.\nCarry it to the other machine and import it \
         there: in its cockpit, Settings, Import a repo from a file. \
         The same passphrase opens it.{left}\n{id} stays here, archived, until you delete it or bring it \
         back.",
        sealed.display(),
        sized(bytes),
    ))
}

/// What a wrong passphrase is told, in the design's words (its failure table).
pub const WRONG_PASSPHRASE: &str = "That passphrase does not open this file. Nothing was imported.";

/// **Import the repo in a sealed file**: opened with the passphrase into a plain bundle under
/// skein's own home, where no box reads, imported by [`receive_repo`], and the plain bundle removed
/// whatever happens. A plain bundle is imported as it is.
pub fn receive_repo_file(file: &str, from: &PassphraseFrom) -> Result<String, String> {
    if !is_sealed(Path::new(file)) {
        return receive_repo(file);
    }
    if let Some(why) = crate::config::holds_refusal() {
        return Err(why);
    }
    let dir = crate::state::home::unsealed(&crate::config::skein_home());
    fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let plain = dir.join(format!("{}.bundle", std::process::id()));
    let _ = fs::remove_file(&plain);
    let opened = migrate_unseal(Path::new(file), &plain, from).map_err(|why| {
        if why.starts_with("refused: wrong passphrase") {
            WRONG_PASSPHRASE.to_string()
        } else {
            why.replace("Nothing was written.", "Nothing was imported.")
        }
    });
    let imported = opened.and_then(|_| receive_repo(&plain.to_string_lossy()));
    let _ = fs::remove_file(&plain);
    imported
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repos::{save_repos, Move, MoveTo, Repo};
    use crate::testutil::{env_lock, env_pins, tempdir};

    fn write(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'x'; bytes]).unwrap();
    }

    /// Broken by: the plan counting another repo's files, a box's download cache counted in what
    /// goes, or the repo's own cache counted as its shared folder.
    #[test]
    fn the_plan_sizes_only_this_repos_parts_and_keeps_the_caches_apart() {
        let _lock = env_lock();
        let dir = tempdir();
        let home = dir.join("home");
        let fleet = dir.join("fleet");
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &fleet);
        // The plan asks docker which volumes stay behind, and a docker that is not there is the
        // answer this test reads; the machine's own daemon is not this test's (SKEIN-1408).
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        fs::create_dir_all(&fleet).unwrap();
        fs::create_dir_all(&home).unwrap();
        let store = crate::state::home::repo_store(&home, "acme").join("data");
        save_repos(&[
            Repo {
                id: "acme".into(),
                source: "https://example.com/acme.git".into(),
                store: store.to_string_lossy().into_owned(),
                ..Default::default()
            },
            Repo {
                id: "other".into(),
                source: "https://example.com/other.git".into(),
                store: crate::state::home::repo_store(&home, "other")
                    .join("data")
                    .to_string_lossy()
                    .into_owned(),
                ..Default::default()
            },
        ])
        .unwrap();
        write(&store.join("notes.md"), 3000);
        write(
            &crate::state::home::repo_store(&home, "acme").join("cache/pip/blob"),
            5000,
        );
        write(
            &crate::state::home::repo_store(&home, "other").join("data/big"),
            70000,
        );
        write(&crate::state::home::repo_rules(&home, "acme"), 100);
        write(
            &crate::state::home::repo_memory_history(&home, "acme").join("1.json"),
            200,
        );

        let plan = move_plan("acme").expect("a plan");
        assert!(!plan.not_moved.contains("Write access"), "{plan:?}");
        assert_eq!(plan.shared.bytes, 3000);
        assert_eq!(plan.memories.bytes, 300);
        assert_eq!(plan.caches.bytes, 5000);
        assert_eq!(plan.total.bytes, 3300);
        assert_eq!(plan.total_with_caches.bytes, 8300);
        assert!(plan.boxes.is_empty());
        assert!(plan.not_moved.starts_with("Docker containers and volumes"));
        assert!(plan.never_sent.contains("tokens and logins"));
    }

    /// **The plan names the write access, the saved copies and the deleted boxes' conversations that
    /// stay** (SKEIN-2103): of this repo's boxes, and as given to every box of it; not another
    /// repo's, nor one that has ended.
    ///
    /// Broken by: [`super::super::repo::stays_here`] not asked, or not kept to this repo and to what
    /// is live.
    #[test]
    fn the_plan_names_the_write_access_and_copies_that_stay() {
        let _lock = env_lock();
        let dir = tempdir();
        let (home, fleet) = (dir.join("home"), dir.join("fleet"));
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &fleet);
        env.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        fs::create_dir_all(&home).unwrap();
        let repo = |id: &str| Repo {
            id: id.into(),
            source: format!("https://github.com/org/{id}.git"),
            store: crate::state::home::repo_store(&home, id)
                .join("data")
                .to_string_lossy()
                .into_owned(),
            ..Default::default()
        };
        save_repos(&[repo("acme"), repo("other")]).unwrap();
        for (name, id) in [("acme-one", "acme"), ("other-one", "other")] {
            write(&fleet.join(name).join("tree/f"), 1);
            let of = crate::state::declared::of_box(&home, name).join("repo");
            fs::create_dir_all(of.parent().unwrap()).unwrap();
            fs::write(of, id).unwrap();
            write(&crate::state::boxes::archive(&home, name, "resize-1"), 9);
        }
        fs::write(
            crate::state::access::grants_path(&home),
            r#"[{"box":"acme-one","repo":"org/lib","granted":"","expires":""},
                {"box":"acme-one","repo":"org/ended","granted":"","expires":"2020-01-01T00:00:00Z"},
                {"box":"other-one","repo":"org/theirs","granted":"","expires":""}]"#,
        )
        .unwrap();
        fs::write(
            crate::state::access::pair_grants_path(&home),
            r#"[{"from":"org/acme","repo":"org/docs","granted":""},
                {"from":"org/other","repo":"org/theirs","granted":""}]"#,
        )
        .unwrap();
        // Each has a deleted box whose conversations are kept.
        for id in ["acme", "other"] {
            let name = format!("{id}-gone");
            write(&crate::state::boxes::projects(&home, &name).join("s"), 1);
            fs::write(crate::state::boxes::repo_id(&home, &name), id).unwrap();
        }
        let said = move_plan("acme").expect("a plan").not_moved;
        assert!(
            said.contains(" The conversations of its deleted boxes stay too: acme-gone. "),
            "{said}"
        );
        assert!(
            said.contains("there: acme-one to org/lib, every box of org/acme to org/docs."),
            "{said}"
        );
        assert!(
            said.ends_with("rebuilt: home/boxes/acme-one/resize-1.tar."),
            "{said}"
        );
    }

    /// **The moves folder keeps a file exactly while its move is under way** (SKEIN-1806): the
    /// sealed file a move by file names and its partial copies beside it, and a move to a machine's
    /// bundle; removed once the arrival is recorded, once the move is called off, or when no move
    /// names it. Broken by: keeping a file whose move arrived (the arrived check dropped), keeping
    /// one no move names, or removing the file of a move still under way.
    #[test]
    fn the_moves_folder_keeps_a_file_only_while_its_move_is_under_way() {
        let _lock = env_lock();
        let dir = tempdir();
        let home = dir.join("home");
        fs::create_dir_all(dir.join("fleet")).unwrap();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let moves = crate::state::home::moves(&home);
        let file = |name: &str| moves.join(name).to_string_lossy().into_owned();
        let moving = |id: &str, to: MoveTo, arrived: bool| Repo {
            id: id.into(),
            source: format!("https://example.com/{id}.git"),
            store: "/s".into(),
            archived: true,
            moving: Some(Move {
                to,
                at: "2026-12-11T10:00:00Z".into(),
                bundle: "ab".repeat(32),
                arrived,
                outgoing: file(&format!(".{id}-1.outgoing")),
                ..Default::default()
            }),
            ..Default::default()
        };
        save_repos(&[
            moving("going", MoveTo::File(file("going-1.sealed")), false),
            moving("gone", MoveTo::File(file("gone-1.sealed")), true),
            moving("streaming", MoveTo::Machine("mac-studio".into()), false),
            moving("landed", MoveTo::Machine("mac-studio".into()), true),
        ])
        .unwrap();
        let kept = [
            "going-1.sealed",
            ".going-1.sealed.unsealed.42",
            ".going-1.sealed.partial.42.0",
            ".streaming-1.outgoing",
        ];
        let removed = [
            "gone-1.sealed",
            "nobody-1.sealed",
            ".gone-1.sealed.partial.42.0",
            ".landed-1.outgoing",
            ".streaming-0.outgoing",
        ];
        for name in kept.iter().chain(removed.iter()) {
            write(&moves.join(name), 10);
        }
        // A list that cannot be read is not one with no moves.
        let list = crate::state::home::repos(&home);
        let whole = fs::read(&list).unwrap();
        fs::write(&list, "[{").unwrap();
        assert_eq!(sweep_moves(), Vec::<String>::new());
        fs::write(&list, whole).unwrap();
        let mut said = sweep_moves();
        said.sort();
        let mut expected: Vec<String> = removed.iter().map(|n| n.to_string()).collect();
        expected.sort();
        assert_eq!(said, expected);
        for name in kept {
            assert!(moves.join(name).is_file(), "{name} was removed");
        }

        // Called off: unarchiving the repo whose file it was removes it, and its partial copies.
        crate::repos::set_archived("going", false).unwrap();
        assert!(!moves.join("going-1.sealed").exists());
        assert!(!moves.join(".going-1.sealed.partial.42.0").exists());
        assert!(moves.join(".streaming-1.outgoing").is_file());
    }

    /// Broken by: a repo already moving, archived, or moved here offered a second move.
    #[test]
    fn a_repo_not_running_here_is_not_planned() {
        let _lock = env_lock();
        let dir = tempdir();
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(dir.join("fleet")).unwrap();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let row = |id: &str| Repo {
            id: id.into(),
            source: format!("https://example.com/{id}.git"),
            store: "/s".into(),
            ..Default::default()
        };
        save_repos(&[
            Repo {
                archived: true,
                ..row("off")
            },
            Repo {
                archived: true,
                moving: Some(Move {
                    to: MoveTo::Machine("mac-studio".into()),
                    at: "2026-12-11T10:00:00Z".into(),
                    ..Default::default()
                }),
                ..row("going")
            },
        ])
        .unwrap();
        assert!(move_plan("off").unwrap_err().contains("is archived"));
        assert!(move_plan("going")
            .unwrap_err()
            .contains("already moving to mac-studio"));
        assert!(move_plan("nope")
            .unwrap_err()
            .contains("no repo called nope"));
    }
}

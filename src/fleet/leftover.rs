//! **What a create that did not finish leaves in the fleet**, so that deleting it can take it away
//! (SKEIN-2180): the box's folder, `<root>/<name>`, for a box with no placement record.
//!
//! Only a folder skein is known to have made for that box. A start that makes one keeps which folder
//! it is ([`crate::state::boxes::folder`]), and one that was there before the start, or that is
//! another folder at that path since, is not it.

use super::*;
use std::path::{Path, PathBuf};

/// What there is under the name of a box that has no placement record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Leftover {
    /// No folder, or an empty one that is not known to be skein's: nothing holds the name.
    Nothing,
    /// The folder a start of the box made.
    Made(PathBuf),
    /// Something skein has no record of making.
    NotKnown(PathBuf),
}

/// Which folder is at `at`: its inode, and when it was made where the filesystem says, since an inode
/// is given out again.
fn identity(at: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(at).ok()?;
    let made = meta.created().ok();
    let made = made.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok());
    let made = made.map_or("-".to_string(), |d| d.as_nanos().to_string());
    meta.is_dir().then(|| format!("{} {made}", meta.ino()))
}

/// Make the box's folder if it has none, and keep that skein made it. `None` when there is no folder
/// and none could be made.
pub(super) fn make_box_folder(name: &Name) -> Option<PathBuf> {
    let root = PathBuf::from(box_root(name));
    std::fs::create_dir_all(root.parent()?).ok()?;
    match std::fs::create_dir(&root) {
        Ok(()) => {
            let at = crate::state::boxes::folder(&skein_home(), name);
            let kept = identity(&root).zip(at.parent()).map(|(which, dir)| {
                std::fs::create_dir_all(dir)
                    .map_err(|e| e.to_string())
                    .and_then(|()| crate::util::write_atomic(&at, dir, which.as_bytes()))
            });
            if let Some(Err(why)) = kept {
                eprintln!(
                    "skein: that {} was made for {name} could not be kept ({why}), so a delete of \
                     {name} before it is up would leave it",
                    root.display()
                );
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return None,
    }
    Some(root)
}

/// What a create of `name` that did not finish left. Of a box with no placement record; a placed
/// one's folder is its record's to say.
pub fn leftover(name: &Name) -> Leftover {
    let root = PathBuf::from(box_root(name));
    match std::fs::symlink_metadata(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Leftover::Nothing,
        _ => {}
    }
    let kept = std::fs::read_to_string(crate::state::boxes::folder(&skein_home(), name)).ok();
    if kept.is_some() && kept == identity(&root) {
        return Leftover::Made(root);
    }
    let empty = std::fs::read_dir(&root).is_ok_and(|mut all| all.next().is_none());
    match empty {
        true => Leftover::Nothing,
        false => Leftover::NotKnown(root),
    }
}

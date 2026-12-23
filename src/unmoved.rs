//! Whether a place a loop reads has been written since the loop last read it, told by `lstat` alone
//! (SKEIN-2029).
//!
//! skein keeps its records, and the answers it writes the boxes, on the host's own disk. From inside
//! the fleet every open there is a round trip, and what is kept there only grows, so a loop that reads
//! it all every few seconds costs more each week with nothing changing. skein writes each such file
//! by renaming it into place, which moves its directory's times: a [`Look`] at the directories says
//! that nothing has changed, and [`Unmoved`] keeps what was found until one does.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What `lstat` says of one path that moves when it is written, or `None` when it is not there:
/// device, inode, size, and the modification and change times. A directory's moves when a name in it
/// is made, removed or renamed over, which is how skein writes each of its own files.
type Marks = Option<[i64; 7]>;

/// The state of the places a loop's answer comes from, to tell whether another pass could find
/// anything new without reading them (SKEIN-2029).
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Look(Vec<(PathBuf, Marks)>);

impl Look {
    /// Look at `path` too.
    pub(crate) fn at(mut self, path: impl Into<PathBuf>) -> Look {
        self.add(path.into());
        self
    }

    /// Look at `dir`, and at everything directly in it: for a directory somebody else writes, who
    /// may write a file in place. The directory is held open, so it cannot be swapped for a link.
    pub(crate) fn within(mut self, dir: &Path) -> Look {
        self.add(dir.to_path_buf());
        if let Ok(held) = crate::boxfile::Dir::open(dir) {
            let mut names: Vec<_> = fs::read_dir(held.path(""))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name())
                .collect();
            names.sort();
            for name in names {
                let marks = marks(&held.path(&name));
                self.0.push((dir.join(name), marks));
            }
        }
        self
    }

    fn add(&mut self, path: PathBuf) {
        let marks = marks(&path);
        self.0.push((path, marks));
    }

    /// Whether nothing looked at was written within two seconds of now. A second write inside one
    /// tick of the file system's clock leaves the same times, so a look this fresh proves nothing.
    fn settled(&self) -> bool {
        let now = chrono::Utc::now().timestamp();
        self.0
            .iter()
            .flat_map(|(_, m)| m)
            .all(|m| (now - m[3]).abs() > 2 && (now - m[5]).abs() > 2)
    }
}

fn marks(path: &Path) -> Marks {
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path).ok()?;
    Some([
        m.dev() as i64,
        m.ino() as i64,
        m.size() as i64,
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    ])
}

/// What was found at each place, kept while a [`Look`] at it says the same, and for
/// [`UNMOVED_FOR`] at most.
pub(crate) struct Unmoved<T>(
    std::sync::Mutex<std::collections::BTreeMap<String, (Look, std::time::Instant, T)>>,
);

/// How long [`Unmoved`] trusts a look. What it is used on is written by renaming a new file into
/// place, which a look sees at once; this is for an edit made in place by hand, which it may not.
const UNMOVED_FOR: Duration = Duration::from_secs(10 * 60);

impl<T: Clone> Unmoved<T> {
    pub(crate) const fn new() -> Self {
        Unmoved(std::sync::Mutex::new(std::collections::BTreeMap::new()))
    }

    /// What was kept for `key`, if `look` is the look it was kept with.
    pub(crate) fn get(&self, key: &str, look: &Look) -> Option<T> {
        let kept = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (was, at, found) = kept.get(key)?;
        (was == look && at.elapsed() < UNMOVED_FOR).then(|| found.clone())
    }

    /// Keep `found`, for a `look` taken before it was read.
    pub(crate) fn keep(&self, key: &str, look: Look, found: T) {
        let mut kept = self.0.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|_, (_, at, _)| at.elapsed() < UNMOVED_FOR);
        match look.settled() {
            true => kept.insert(key.to_string(), (look, std::time::Instant::now(), found)),
            false => kept.remove(key),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **What was found is kept until something is written, and never from a look taken as the
    /// writing went on.** What would make it fail: a rename into the directory, or a write in place
    /// under [`Look::within`], not seen; or a look seconds old at most trusted, which a second write
    /// in the same tick of the clock would leave looking the same.
    #[test]
    fn a_find_is_kept_until_something_is_written() {
        let dir = crate::testutil::tempdir();
        let dir: &Path = dir.as_ref();
        let file = dir.join("a.json");
        fs::write(&file, "one").unwrap();
        let old = |p: &Path| {
            let ago = std::time::SystemTime::now() - Duration::from_secs(60);
            fs::File::open(p).unwrap().set_modified(ago).unwrap();
        };
        let kept: Unmoved<u8> = Unmoved::new();
        let look = || Look::default().within(dir);
        kept.keep("k", look(), 1);
        assert_eq!(
            kept.get("k", &look()),
            None,
            "a look at a file just written"
        );

        // The change time cannot be set back, so it is waited out.
        old(&file);
        old(dir);
        std::thread::sleep(Duration::from_secs(4));
        kept.keep("k", look(), 1);
        assert_eq!(kept.get("k", &look()), Some(1));
        assert_eq!(kept.get("other", &look()), None);
        fs::write(&file, "two").unwrap();
        assert_eq!(kept.get("k", &look()), None, "a write in place");

        std::thread::sleep(Duration::from_secs(4));
        let by_dir = || Look::default().at(dir);
        kept.keep("k", by_dir(), 2);
        assert_eq!(kept.get("k", &by_dir()), Some(2));
        crate::util::write_atomic(&file, dir, b"six").unwrap();
        assert_eq!(kept.get("k", &by_dir()), None, "a rename over a file");
    }
}

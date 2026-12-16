//! A folder on its way to becoming a repo that lives only on this machine (SKEIN-1660,
//! SKEIN-1673): where its files are kept as they arrive, how much of it skein takes, which of its
//! files are made executable, and when an upload nobody finished is removed.
//!
//! The page sends the folder a file a request under a ticket of its own making; the add that
//! names the ticket reads the files once ([`LocalStart::Folder`]) and forgets them. Everything
//! here is under `~/.skein/repo-folders`, which is under neither directory a box is given: a
//! ticket's files in `<ticket>`, and each file while it is still arriving in `.parts-<ticket>`,
//! outside the folder, so a file cut short is never among the files a repo is made from.

use super::*;
use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::SystemTime;

/// The most files one uploaded folder may hold.
pub const FOLDER_MAX_FILES: u64 = 20_000;
/// The most bytes one uploaded folder may hold, all its files together.
pub const FOLDER_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// How long an upload nothing was added from is kept after its last file arrived.
pub const FOLDER_UPLOAD_KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// What a ticket holds so far: counted once from disk, then kept as its files arrive, since a
/// walk of the folder for every file of a large one is a walk of it thousands of times over.
#[derive(Clone, Copy, Default)]
struct Held {
    files: u64,
    bytes: u64,
}

/// Each ticket's count, and how many uploads and adds have the ticket in hand right now, both by
/// the ticket's directory. One lock for both, and [`sweep_folder_uploads`] removes under it, so a
/// ticket cannot be taken in hand between the sweep's look and its removal.
#[derive(Default)]
struct Tickets {
    held: HashMap<PathBuf, Held>,
    in_use: HashMap<PathBuf, usize>,
}

fn tickets() -> MutexGuard<'static, Tickets> {
    static TICKETS: OnceLock<Mutex<Tickets>> = OnceLock::new();
    TICKETS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn folder_root() -> PathBuf {
    crate::state::home::repo_folders(&skein_home())
}

/// Where a ticket's files are while they are still arriving. A ticket's name never starts with a
/// `.` ([`valid_name`]), so this is no ticket's own folder.
fn folder_parts_dir(ticket: &str) -> PathBuf {
    folder_root().join(format!(".parts-{ticket}"))
}

/// Where the files of a folder being handed to skein are kept until the repo is added from them:
/// `~/.skein/repo-folders/<ticket>`. `ticket` is a name the page made up for one upload.
pub fn folder_upload_dir(ticket: &str) -> Result<PathBuf, String> {
    match valid_name(ticket) {
        true => Ok(folder_root().join(ticket)),
        false => Err(format!("{ticket:?} is not a name an upload can go by")),
    }
}

/// Where one uploaded file of that folder goes, its directory made: `rel` is its path inside the
/// folder, as the browser gives it. Refused unless every part of it is a plain name: nothing
/// absolute, no `.` or `..`, and nothing named `.git` or under one, which is a history and not
/// the folder's files ([`LocalStart::Folder`] takes the files). Refused too when the way to it
/// goes through anything that is not a directory of this upload: a link standing where a
/// directory should be would have the file written wherever the link points.
pub fn folder_upload_file(ticket: &str, rel: &str) -> Result<PathBuf, String> {
    let dir = folder_upload_dir(ticket)?;
    let parts: Vec<&str> = rel.split('/').collect();
    let plain = |p: &&str| {
        !p.is_empty() && *p != "." && *p != ".." && !p.contains(['\\', '\0']) && p.len() <= 255
    };
    if rel.len() > 4096 || !parts.iter().all(plain) {
        return Err(format!(
            "{rel:?} is not a path inside the folder: skein takes a file whose every part is a \
             plain name, with no `\\`, and at most 255 bytes, 4096 in all. Nothing of it was \
             kept.\n  Rename it, or move it out of the folder, then choose the folder again."
        ));
    }
    if parts.iter().any(|p| p.eq_ignore_ascii_case(".git")) {
        return Err(format!(
            "{rel:?} is inside a .git directory: the folder's files are taken, not its history"
        ));
    }
    let mut way = dir.clone();
    for part in std::iter::once(&"").chain(&parts[..parts.len() - 1]) {
        if !part.is_empty() {
            way.push(part);
        }
        match fs::symlink_metadata(&way) {
            Ok(found) if !found.is_dir() => {
                return Err(format!(
                    "{rel:?} is not a path inside the folder: {} is not a directory of this \
                     upload",
                    way.display()
                ))
            }
            Ok(_) => {}
            // Nothing there yet, so nothing below it either: made just below.
            Err(_) => break,
        }
    }
    let at = parts.iter().fold(dir, |at, p| at.join(p));
    let parent = at.parent().ok_or("no directory to write into")?;
    fs::create_dir_all(parent).map_err(not_written)?;
    Ok(at)
}

/// A ticket in hand: an upload writing into it, or an add reading it. While one of these lives,
/// [`sweep_folder_uploads`] leaves the ticket alone however old its files are.
#[derive(Debug)]
pub struct FolderHold {
    dir: PathBuf,
}

impl FolderHold {
    /// The ticket's folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for FolderHold {
    fn drop(&mut self) {
        let mut all = tickets();
        if let Some(n) = all.in_use.get_mut(&self.dir) {
            *n -= 1;
            if *n == 0 {
                all.in_use.remove(&self.dir);
            }
        }
    }
}

/// Take `ticket` in hand for as long as the answer lives.
pub fn hold_folder_upload(ticket: &str) -> Result<FolderHold, String> {
    let dir = folder_upload_dir(ticket)?;
    *tickets().in_use.entry(dir.clone()).or_insert(0) += 1;
    Ok(FolderHold { dir })
}

/// The refusal of a folder over one of the two limits, in the words the add dialog also uses
/// before it sends anything (`addRepoFolderProblem`, cockpit/src/addrepo.mjs).
fn folder_too_big(what: &str) -> String {
    format!(
        "this folder {what}, and skein takes at most {FOLDER_MAX_FILES} files and {} MB for a \
         new repo, all its files together. No repo was added.\n  Choose a folder without what \
         need not be in the repo (build output, downloaded packages), or start the repo empty.",
        FOLDER_MAX_BYTES / (1024 * 1024)
    )
}

/// A file of the folder this machine could not write (SKEIN-752). Nothing of it is kept (a
/// [`FolderUpload`] dropped removes its part), and the files before it are, so the add dialog's
/// Carry on (`src/web/next/repo-add.js`) sends this one again and goes on from it.
fn not_written(e: std::io::Error) -> String {
    format!(
        "could not be written on this machine: {e}. Nothing of this file was kept, and the files \
         before it were.\n  When the reason is put right (a full disk is the usual one), press \
         Carry on in the add dialog: it sends this file again and goes on from there."
    )
}

/// How many files are under `dir`, their bytes, and the latest time anything there was written.
/// Nothing is followed: a link is counted as the link it is.
fn measure(dir: &Path, into: &mut (Held, Option<SystemTime>)) {
    let Ok(found) = fs::symlink_metadata(dir) else {
        return;
    };
    if let Ok(when) = found.modified() {
        into.1 = Some(into.1.map_or(when, |seen| seen.max(when)));
    }
    if !found.is_dir() {
        into.0.files += 1;
        into.0.bytes += found.len();
        return;
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        measure(&entry.path(), into);
    }
}

/// One file of a folder on its way in: begun with [`begin_folder_upload`], fed its bytes with
/// [`FolderUpload::write`], and put in the folder by [`FolderUpload::finish`]. Dropped before
/// that, it leaves nothing behind and counts for nothing.
#[derive(Debug)]
pub struct FolderUpload {
    hold: FolderHold,
    at: PathBuf,
    part: PathBuf,
    file: Option<fs::File>,
    /// The bytes of the file this one replaces, when the page sends a file again.
    prior: Option<u64>,
    /// How many bytes this file may be before the folder is over [`FOLDER_MAX_BYTES`].
    room: u64,
    taken: u64,
    /// The file's first two bytes, which say whether it is a script.
    head: Vec<u8>,
    done: bool,
}

/// Begin taking one file of `ticket`'s folder, at `rel` inside it ([`folder_upload_file`] says
/// which paths are taken). Refused when the folder already holds [`FOLDER_MAX_FILES`].
pub fn begin_folder_upload(ticket: &str, rel: &str) -> Result<FolderUpload, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // A folder is uploaded to be added as a repo, which this machine would refuse: refused before
    // any of it is written.
    if let Some(why) = crate::config::holds_refusal() {
        return Err(why);
    }
    let hold = hold_folder_upload(ticket)?;
    let at = folder_upload_file(ticket, rel)?;
    let parts = folder_parts_dir(ticket);
    fs::create_dir_all(&parts).map_err(|e| format!("mkdir {}: {e}", parts.display()))?;
    let part = parts.join(format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let prior = fs::symlink_metadata(&at)
        .ok()
        .filter(|found| found.is_file())
        .map(|found| found.len());
    let room = {
        let mut all = tickets();
        let held = all.held.entry(hold.dir.clone()).or_insert_with(|| {
            let mut found = (Held::default(), None);
            measure(&hold.dir, &mut found);
            found.0
        });
        if prior.is_none() {
            if held.files >= FOLDER_MAX_FILES {
                return Err(folder_too_big(&format!(
                    "has more than {FOLDER_MAX_FILES} files"
                )));
            }
            held.files += 1;
        }
        FOLDER_MAX_BYTES.saturating_sub(held.bytes.saturating_sub(prior.unwrap_or(0)))
    };
    // From here a failure drops `upload`, which gives the file's place in the count back.
    let mut upload = FolderUpload {
        hold,
        at,
        part,
        file: None,
        prior,
        room,
        taken: 0,
        head: Vec::new(),
        done: false,
    };
    let _ = fs::remove_file(&upload.part);
    upload.file = Some(
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&upload.part)
            .map_err(not_written)?,
    );
    Ok(upload)
}

impl FolderUpload {
    /// The next bytes of the file. Refused as they go past once the folder would be over
    /// [`FOLDER_MAX_BYTES`], so no more than that is ever written for one ticket.
    pub fn write(&mut self, chunk: &[u8]) -> Result<(), String> {
        self.taken += chunk.len() as u64;
        if self.taken > self.room {
            return Err(self.over());
        }
        let want = 2usize.saturating_sub(self.head.len()).min(chunk.len());
        self.head.extend_from_slice(&chunk[..want]);
        match self.file.as_mut() {
            Some(file) => file.write_all(chunk).map_err(not_written),
            None => Err("could not be written: the file is closed".into()),
        }
    }

    fn over(&self) -> String {
        folder_too_big(&format!(
            "is larger than {} MB",
            FOLDER_MAX_BYTES / (1024 * 1024)
        ))
    }

    /// The file is whole: put it in the folder and count it. Its bytes are the answer.
    ///
    /// **A file that starts with `#!` is made executable, and no other is.** A browser hands
    /// over a file's name and bytes and nothing of its mode, so which files were executable
    /// where they came from is not known here. A `#!` line is the one thing in the bytes that
    /// says a file is meant to be run, and it is what the kernel itself reads to run it; a
    /// compiled program carries no such line and arrives as an ordinary file, which the add
    /// dialog says.
    pub fn finish(mut self) -> Result<u64, String> {
        use std::os::unix::fs::PermissionsExt;
        let file = self.file.take().ok_or("could not be written")?;
        let mode = if self.head == b"#!" { 0o755 } else { 0o644 };
        file.set_permissions(fs::Permissions::from_mode(mode))
            .and_then(|()| file.sync_data())
            .map_err(not_written)?;
        drop(file);
        let mut all = tickets();
        let held = all.held.entry(self.hold.dir.clone()).or_default();
        // Asked again with the count as it stands: another file of this ticket may have landed
        // since this one began.
        let after = held.bytes.saturating_sub(self.prior.unwrap_or(0)) + self.taken;
        if after > FOLDER_MAX_BYTES {
            return Err(self.over());
        }
        fs::rename(&self.part, &self.at).map_err(not_written)?;
        held.bytes = after;
        self.done = true;
        Ok(self.taken)
    }
}

impl Drop for FolderUpload {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        self.file = None;
        let _ = fs::remove_file(&self.part);
        if self.prior.is_none() {
            if let Some(held) = tickets().held.get_mut(&self.hold.dir) {
                held.files = held.files.saturating_sub(1);
            }
        }
    }
}

/// Remove whatever is at `path`, a link as the link it is.
fn remove_whatever(path: &Path) {
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => {
            let _ = fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = fs::remove_file(path);
        }
        Err(_) => {}
    }
}

/// Forget an uploaded folder: once its repo is added, or when the add is given up.
pub fn discard_folder_upload(ticket: &str) {
    if let Ok(dir) = folder_upload_dir(ticket) {
        remove_whatever(&dir);
        remove_whatever(&folder_parts_dir(ticket));
        tickets().held.remove(&dir);
    }
}

/// Forget an uploaded folder the add dialog has given up on: closed, cancelled, refused, or
/// another folder chosen in its place (SKEIN-1690). Its files are removed at once rather than by
/// [`sweep_folder_uploads`] a day later. Refused while the ticket is in hand ([`FolderHold`]): an
/// add reading it, or a file of it still arriving, is not pulled from under. A ticket with
/// nothing uploaded is forgotten all the same, which is nothing to do.
pub fn forget_folder_upload(ticket: &str) -> Result<(), String> {
    let dir = folder_upload_dir(ticket)?;
    let mut all = tickets();
    if all.in_use.contains_key(&dir) {
        return Err(
            "this folder is still being used: a repo is being added from it, or a file of it is \
             still arriving. Nothing was removed; it is removed when the add ends, or a day after \
             its last file if no repo is made from it."
                .to_string(),
        );
    }
    remove_whatever(&dir);
    remove_whatever(&folder_parts_dir(ticket));
    all.held.remove(&dir);
    Ok(())
}

/// Remove every upload nothing was added from within [`FOLDER_UPLOAD_KEPT`] of its last file
/// arriving: a dialog closed part-way, or a folder chosen and then another. Each removal is
/// said, for the server's log. A ticket in hand ([`FolderHold`]) is never touched, whatever its
/// age. The server runs this on its five-minute tick.
pub fn sweep_folder_uploads() -> Vec<String> {
    sweep_folder_uploads_at(SystemTime::now())
}

fn sweep_folder_uploads_at(now: SystemTime) -> Vec<String> {
    let root = folder_root();
    let names: BTreeSet<String> = fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .map(|name| match name.strip_prefix(".parts-") {
            Some(ticket) => ticket.to_string(),
            None => name,
        })
        .collect();
    let mut said = Vec::new();
    for name in names {
        let dir = root.join(&name);
        let parts = root.join(format!(".parts-{name}"));
        let mut all = tickets();
        if all.in_use.contains_key(&dir) {
            continue;
        }
        let mut found = (Held::default(), None);
        measure(&dir, &mut found);
        measure(&parts, &mut found);
        let old = found
            .1
            .and_then(|last| now.duration_since(last).ok())
            .is_some_and(|age| age >= FOLDER_UPLOAD_KEPT);
        if !old {
            continue;
        }
        remove_whatever(&dir);
        remove_whatever(&parts);
        all.held.remove(&dir);
        said.push(format!(
            "an unfinished folder upload ({name}, {} files) was removed: no repo was added \
             from it within {} hours of its last file",
            found.0.files,
            FOLDER_UPLOAD_KEPT.as_secs() / 3600
        ));
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repos::testkit::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// A home of this test's own.
    fn home() -> (crate::testutil::TempDir, crate::testutil::EnvPins) {
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        (home, env)
    }

    /// Take `bytes` as the file `rel` of `ticket`, in two writes.
    fn take(ticket: &str, rel: &str, bytes: &[u8]) -> Result<u64, String> {
        let mut upload = begin_folder_upload(ticket, rel)?;
        let (first, rest) = bytes.split_at(bytes.len().min(1));
        upload.write(first)?;
        upload.write(rest)?;
        upload.finish()
    }

    /// Every file under `dir`, as paths inside it.
    fn files_under(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(at) = todo.pop() {
            for entry in fs::read_dir(&at).into_iter().flatten().flatten() {
                match entry.path().is_dir() {
                    true => todo.push(entry.path()),
                    false => out.push(
                        entry
                            .path()
                            .strip_prefix(dir)
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                    ),
                }
            }
        }
        out.sort();
        out
    }

    /// **A file the upload refuses says what to do next, in full** (SKEIN-752): a path that is not
    /// one inside the folder names the rule and the way round it, and a file this machine could not
    /// write names the dialog's Carry on, which sends it again. What would make it fail: either
    /// sentence going back to what it was ("is not a path inside the folder" alone, "could not be
    /// written: {e}"), or `folder_upload_file` refusing with any other words.
    #[test]
    fn a_refused_upload_says_what_to_do_next() {
        let _g = env_lock();
        let (_home, _env) = home();
        assert_eq!(
            folder_upload_file("t1", "a\\b").unwrap_err(),
            "\"a\\\\b\" is not a path inside the folder: skein takes a file whose every part is a \
             plain name, with no `\\`, and at most 255 bytes, 4096 in all. Nothing of it was \
             kept.\n  Rename it, or move it out of the folder, then choose the folder again."
        );
        assert_eq!(
            not_written(std::io::Error::other("No space left on device")),
            "could not be written on this machine: No space left on device. Nothing of this file \
             was kept, and the files before it were.\n  When the reason is put right (a full disk \
             is the usual one), press Carry on in the add dialog: it sends this file again and \
             goes on from there."
        );
    }

    /// **An uploaded file lands inside its own upload's folder or is refused.**
    ///
    /// Planted and watched to fail it, one at a time: `folder_upload_file` without the
    /// plain-name check (the climbing paths), without the `.git` check (the history paths), and
    /// without the walk that refuses what is not a directory (the two links).
    #[test]
    fn an_uploaded_file_lands_inside_its_upload_or_is_refused() {
        let _g = env_lock();
        let (home, _env) = home();
        let at = folder_upload_file("t1", "src/deep/main.rs").unwrap();
        assert_eq!(
            at,
            crate::state::home::repo_folders(&home).join("t1/src/deep/main.rs")
        );
        assert!(at.parent().unwrap().is_dir());
        for bad in [
            "../x",
            "a/../../x",
            "/etc/passwd",
            "a//b",
            "",
            "a/./b",
            "a\\b",
        ] {
            assert!(
                folder_upload_file("t1", bad).is_err(),
                "a path climbed out of the upload: {bad:?}"
            );
        }
        for history in [
            ".git/config",
            "sub/.git/HEAD",
            ".GIT/config",
            ".git",
            "sub/.Git",
        ] {
            assert!(
                folder_upload_file("t1", history).is_err(),
                "a history was taken: {history:?}"
            );
        }
        assert!(folder_upload_file("../t1", "a").is_err());
        assert!(folder_upload_dir("").is_err());

        // A link standing where a directory of the upload should be: nothing is written
        // through it.
        let elsewhere = home.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(
            &elsewhere,
            crate::state::home::repo_folders(&home).join("t1/out"),
        )
        .unwrap();
        let why = take("t1", "out/planted.txt", b"x").expect_err("written through a link");
        assert!(why.contains("not a directory of this upload"), "{why}");
        // And one standing where the ticket's own folder should be.
        std::os::unix::fs::symlink(
            &elsewhere,
            crate::state::home::repo_folders(&home).join("t2"),
        )
        .unwrap();
        take("t2", "planted.txt", b"x").expect_err("a ticket that is a link was written into");
        take("t2", "sub/planted.txt", b"x").expect_err("a ticket that is a link was written into");
        assert_eq!(
            files_under(&elsewhere),
            Vec::<String>::new(),
            "a file was written outside its upload"
        );

        discard_folder_upload("t1");
        assert!(!crate::state::home::repo_folders(&home).join("t1").exists());
    }

    /// **A script handed over in a folder is executable in the repo's first commit, and nothing
    /// else is** (SKEIN-1673): the browser sends no modes, so a `#!` line is what says it.
    ///
    /// Planted and watched to fail it: `FolderUpload::finish` giving every file 0644.
    #[test]
    fn a_script_in_an_uploaded_folder_is_executable_in_the_first_commit() {
        let _g = env_lock();
        let (home, mut env) = home();
        no_host_credential(&home, &mut env);
        take("t1", "run.sh", b"#!/bin/sh\necho hi\n").unwrap();
        take("t1", "notes.txt", b"# not a script\n").unwrap();
        take("t1", "bin/one", b"#").unwrap();
        take("t1", "empty", b"").unwrap();
        let folder = folder_upload_dir("t1").unwrap();
        add_machine_only_repo("site", LocalStart::Folder(&folder)).unwrap();
        let master = master_path("site");
        let tree = git(
            &master,
            &[
                "--git-dir",
                master.to_str().unwrap(),
                "ls-tree",
                "-r",
                "--format=%(objectmode) %(path)",
                "main",
            ],
        );
        let mut modes: Vec<&str> = tree.lines().collect();
        modes.sort();
        assert_eq!(
            modes,
            [
                "100644 bin/one",
                "100644 empty",
                "100644 notes.txt",
                "100755 run.sh"
            ]
        );
    }

    /// **A ticket takes [`FOLDER_MAX_BYTES`] and [`FOLDER_MAX_FILES`] and no more, and says what
    /// the limit is** (SKEIN-1673). A file sent again replaces itself and counts once.
    ///
    /// Planted and watched to fail it, one at a time: `FolderUpload::write` without its check
    /// (bytes past the limit written), `finish` without its second look (the two together),
    /// `begin_folder_upload` without its count check (the file refusal), `prior` always `None`
    /// (a file sent again), and `Drop` not giving the place back (the last file after one given
    /// up).
    #[test]
    fn a_ticket_takes_so_many_bytes_and_files_and_no_more() {
        let _g = env_lock();
        let (home, _env) = home();
        // A file of all but three bytes of the limit, which costs no disk: it has no blocks.
        let big = crate::state::home::repo_folders(&home).join("big");
        fs::create_dir_all(&big).unwrap();
        fs::File::create(big.join("video.bin"))
            .unwrap()
            .set_len(FOLDER_MAX_BYTES - 3)
            .unwrap();
        let why = take("big", "four.txt", b"1234").expect_err("a folder over the limit was taken");
        assert!(
            why.contains("is larger than 2048 MB")
                && why.contains("at most 20000 files and 2048 MB"),
            "{why}"
        );
        assert_eq!(files_under(&big), ["video.bin"], "a refused file was kept");
        assert_eq!(
            files_under(&crate::state::home::repo_folders(&home).join(".parts-big")),
            Vec::<String>::new(),
            "a refused file's bytes were kept"
        );
        // Refused as the bytes go past, before they are written, not only once the file is whole.
        let mut over = begin_folder_upload("big", "four.txt").unwrap();
        assert!(
            over.write(b"1234").is_err(),
            "bytes past the limit were written"
        );
        drop(over);
        // Two files arriving together, each within what was left when it began: the second to
        // be whole is the one refused.
        let mut first = begin_folder_upload("big", "first.txt").unwrap();
        let mut second = begin_folder_upload("big", "second.txt").unwrap();
        first.write(b"12").unwrap();
        second.write(b"12").unwrap();
        assert_eq!(first.finish(), Ok(2));
        second
            .finish()
            .expect_err("two files together took the folder past its limit");
        assert_eq!(take("big", "one.txt", b"1"), Ok(1));
        assert_eq!(
            take("big", "one.txt", b"z"),
            Ok(1),
            "a file sent again was counted twice"
        );
        take("big", "more.txt", b"1").expect_err("a full folder took another byte");
        assert_eq!(files_under(&big), ["first.txt", "one.txt", "video.bin"]);

        let many = crate::state::home::repo_folders(&home).join("many");
        fs::create_dir_all(many.join("d")).unwrap();
        for n in 0..FOLDER_MAX_FILES - 1 {
            fs::write(many.join("d").join(n.to_string()), "").unwrap();
        }
        // A refusal on the way in gives its place in the count back.
        drop(begin_folder_upload("many", "given-up").unwrap());
        assert_eq!(take("many", "last", b"x"), Ok(1));
        let why = take("many", "one-more", b"x").expect_err("a folder over the count was taken");
        assert!(
            why.contains("has more than 20000 files")
                && why.contains("at most 20000 files and 2048 MB"),
            "{why}"
        );
        assert!(!many.join("one-more").exists());
        assert_eq!(
            take("many", "last", b"y"),
            Ok(1),
            "a file sent again was refused as one more"
        );
    }

    /// **A file still arriving is not among the folder's files**, so one cut short, by a closed
    /// tab or a server stopped under it, is never in the first commit.
    ///
    /// Planted and watched to fail it: `folder_parts_dir` answering the ticket's own folder.
    #[test]
    fn a_file_still_arriving_is_outside_the_folder() {
        let _g = env_lock();
        let (home, _env) = home();
        let mut upload = begin_folder_upload("t1", "src/half.rs").unwrap();
        upload.write(b"fn ma").unwrap();
        assert_eq!(
            files_under(&crate::state::home::repo_folders(&home).join("t1")),
            Vec::<String>::new()
        );
        assert_eq!(
            files_under(&crate::state::home::repo_folders(&home).join(".parts-t1")).len(),
            1
        );
        drop(upload);
        assert_eq!(
            files_under(&crate::state::home::repo_folders(&home)),
            Vec::<String>::new(),
            "an upload given up left bytes behind"
        );
    }

    /// **An upload nothing was added from is removed a day after its last file, and a ticket in
    /// hand never is** (SKEIN-1673).
    ///
    /// Planted and watched to fail it, one at a time: the sweep's age test always false (the
    /// removal), always true (the ticket an hour short of the age), and the sweep without its
    /// look at `in_use` (the ticket in hand).
    #[test]
    fn an_unfinished_upload_is_removed_after_a_day_unless_it_is_in_hand() {
        let _g = env_lock();
        let (home, _env) = home();
        let root = crate::state::home::repo_folders(&home);
        take("left", "a/b.txt", b"x").unwrap();
        take("reading", "c.txt", b"x").unwrap();
        let arriving = begin_folder_upload("arriving", "d.txt").unwrap();
        let reading = hold_folder_upload("reading").unwrap();
        let hours = |n: u64| SystemTime::now() + Duration::from_secs(n * 3600);

        assert_eq!(sweep_folder_uploads_at(hours(23)), Vec::<String>::new());
        assert!(root.join("left/a/b.txt").is_file());

        let said = sweep_folder_uploads_at(hours(25));
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains("(left, 1 files)") && said[0].contains("within 24 hours"),
            "{said:?}"
        );
        assert!(!root.join("left").exists() && !root.join(".parts-left").exists());
        assert!(
            root.join("reading/c.txt").is_file() && root.join(".parts-arriving").is_dir(),
            "a ticket in hand was removed"
        );

        drop(reading);
        drop(arriving);
        assert_eq!(sweep_folder_uploads_at(hours(25)).len(), 2);
        assert_eq!(files_under(&root), Vec::<String>::new());
        // What was counted for a removed ticket went with it: the name starts again from none.
        assert_eq!(take("left", "again.txt", b"xy"), Ok(2));
    }

    /// **A ticket the dialog gives up on is removed at once, unless it is in hand** (SKEIN-1690).
    ///
    /// Planted and watched to fail it, one at a time: `forget_folder_upload` without its look at
    /// `in_use` (the add reading it), and without its removal of the ticket's `.parts-`
    /// directory (caught at once, by the first ticket's own `.parts-given-up`).
    #[test]
    fn a_ticket_given_up_is_removed_at_once_unless_it_is_in_hand() {
        let _g = env_lock();
        let (home, _env) = home();
        let root = crate::state::home::repo_folders(&home);
        take("given-up", "src/a.txt", b"x").unwrap();
        take("reading", "b.txt", b"x").unwrap();
        let reading = hold_folder_upload("reading").unwrap();
        let mut arriving = begin_folder_upload("arriving", "c.txt").unwrap();
        arriving.write(b"half").unwrap();

        assert_eq!(forget_folder_upload("given-up"), Ok(()));
        assert!(!root.join("given-up").exists() && !root.join(".parts-given-up").exists());
        // What was counted went with it: the name starts again from none.
        assert_eq!(take("given-up", "again.txt", b"xy"), Ok(2));

        let why = forget_folder_upload("reading").expect_err("a ticket an add reads was forgotten");
        assert!(
            why.contains("still being used") && why.contains("Nothing was removed"),
            "{why}"
        );
        assert!(
            root.join("reading/b.txt").is_file(),
            "a ticket an add reads was removed"
        );
        let why = forget_folder_upload("arriving")
            .expect_err("a ticket with a file arriving was forgotten");
        assert!(why.contains("still being used"), "{why}");
        assert!(
            root.join(".parts-arriving").is_dir(),
            "a file still arriving was removed"
        );

        drop(reading);
        drop(arriving);
        // A file cut short by a server stopped under it is left in `.parts-`, with no hold.
        take("cut", "whole.txt", b"x").unwrap();
        fs::write(root.join(".parts-cut/7-0"), b"half").unwrap();
        for ticket in ["given-up", "reading", "arriving", "cut"] {
            assert_eq!(forget_folder_upload(ticket), Ok(()), "{ticket}");
        }
        assert_eq!(
            files_under(&root),
            Vec::<String>::new(),
            "a ticket forgotten left bytes behind"
        );
        assert!(forget_folder_upload("../x").is_err());
        assert_eq!(forget_folder_upload("never-sent"), Ok(()));
    }

    /// **The add dialog's two limits are the server's**: it refuses a folder before sending any
    /// of it, in the server's numbers. The bundle's `addRepoFolderProblem` is run in node at each
    /// limit and one past it: silent at the limit, refusing past it.
    ///
    /// What would make it fail: `FOLDER_MAX_FILES` or `FOLDER_MAX_BYTES` changed without the page.
    #[test]
    fn the_add_dialog_states_the_limits_the_server_enforces() {
        let (files, bytes) = (FOLDER_MAX_FILES, FOLDER_MAX_BYTES);
        let Some(refused) = crate::cockpit::bundle_says(&format!(
            "JSON.stringify([[{files}, 0], [{files} + 1, 0], [0, {bytes}], [0, {bytes} + 1]]\
             .map(([n, b]) => addRepoFolderProblem({{ files: {{ length: n }}, bytes: b }}) !== \"\"))"
        )) else {
            crate::testutil::skip("no node on this machine to run the cockpit bundle");
            return;
        };
        assert_eq!(
            refused, "[false,true,false,true]",
            "the add dialog refuses a folder at a size the server takes, or takes one it refuses \
             (files at the limit, one past it; bytes at the limit, one past it)"
        );
    }
}

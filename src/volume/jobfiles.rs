//! A heavy job's files on their way to another machine (SKEIN-1743,
//! `docs/designs/jobs-on-another-machine.md`, "A job, end to end", steps 3 and 4).
//!
//! **Sending.** The box lists its checkout's files with `git ls-files -co --exclude-standard -z`
//! (it runs git, skein does not: a box controls its own `.git/config`), and skein reads the listed
//! files straight out of the checkout ([`listed`]). A listed path that steps outside the tree, has a
//! link on the way, or is not a file or a link, is left out and named; so is anything that never
//! travels in a bundle of a checkout ([`super::plan::stays_of_checkout`]). Each side then has a list of paths, sizes,
//! modification times and permission bits; the far side answers which it lacks ([`lacking`]); only those cross, as a
//! tar ([`write_tar`]), with their modification times, so cargo's freshness checks hold there and
//! a second run is incremental.
//!
//! **Receiving.** The tar is unpacked by the bundle's own extractor ([`super::bundle`]), which
//! trusts nothing it reads: nothing is created through a link and no set-uid or set-gid bit is
//! restored. It unpacks into a stage no box can see ([`stage`]), and each file is then put into the visiting
//! box's checkout ([`Staged::place`]) and the files gone since the last job are deleted there
//! ([`delete`]).
//!
//! **Every path in a box's checkout is walked one name at a time, never followed.** The checkout
//! is the box's to write, while skein reads and writes it from outside, as a process that can reach
//! what no box may. A check of a path followed by a use of the path lets the box swap a directory
//! for a link in between, and skein would then send a host file to another machine, or write one
//! where the box chose. So every directory on the way is opened with `O_NOFOLLOW` relative to the
//! last ([`Beneath`]), and the name at the end is read, made, replaced or removed relative to its
//! directory's descriptor: there is no moment at which a link is followed.

use super::bundle::{entry_cost, extract, write_entry_header, EntryKind, Stop};
use crate::boxfile::Beneath;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// The tar's entries are under this, because the bundle's extractor writes only under `fleet/` or
/// `home/`; it is taken off again as each file is put into the checkout.
const TOP: &str = "fleet/";

/// One file of a job, as the two machines compare them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Relative to the checkout, `/`-separated.
    pub path: String,
    pub size: u64,
    /// Unix seconds, and the nanoseconds past them: an edit that keeps a file's size may come within
    /// the second of the last one.
    pub mtime: u64,
    pub nanos: u32,
    /// The permission bits, set-uid and set-gid never among them.
    pub mode: u32,
    /// Where a link points, for a link; `None` for a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// What [`listed`] found in a box's checkout.
#[derive(Debug, Default)]
pub struct Listed {
    pub entries: Vec<Entry>,
    /// The listed paths that do not travel, and why, said in the job's first line.
    pub left_out: Vec<String>,
}

impl Listed {
    pub fn bytes(&self) -> u64 {
        self.entries.iter().map(|e| e.size).sum()
    }
}

/// `path` as plain names, or `None` when it is absolute, empty, or has `.`, `..` or an empty name
/// in it: such a path is not one the checkout holds.
fn names(path: &str) -> Option<Vec<&str>> {
    if path.is_empty() || path.starts_with('/') || path.contains('\0') {
        return None;
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return None;
    }
    Some(parts)
}

fn is_kind(st: &libc::stat, kind: libc::mode_t) -> bool {
    st.st_mode & libc::S_IFMT == kind
}

/// What `parts` names under `root`, as an [`Entry`], or why it does not travel.
fn entry_at(root: &Beneath, path: &str, parts: &[&str]) -> Result<Entry, &'static str> {
    let (dir, name) = root
        .parent_of(parts, false)
        .map_err(|_| "not there, or a link on the way")?;
    let st = dir.stat(name).map_err(|_| "not there")?;
    let mtime = st.st_mtime.max(0) as u64;
    let nanos = u32::try_from(st.st_mtime_nsec).unwrap_or(0);
    // `mode_t` is `u32` on Linux and `u16` on a Mac: the cast is the same type only here.
    #[allow(clippy::unnecessary_cast)]
    let mode = (st.st_mode & 0o777) as u32;
    if is_kind(&st, libc::S_IFREG) {
        Ok(Entry {
            path: path.to_string(),
            size: st.st_size.max(0) as u64,
            mtime,
            nanos,
            mode,
            link: None,
        })
    } else if is_kind(&st, libc::S_IFLNK) {
        let to = dir.read_link(name).map_err(|_| "an unreadable link")?;
        Ok(Entry {
            path: path.to_string(),
            size: to.len() as u64,
            mtime,
            nanos,
            mode: 0o777,
            link: Some(to),
        })
    } else {
        Err("not a file or a link")
    }
}

/// Whether the `.pem` that `parts` names under `root` holds nothing private: a link holds nothing.
fn public(root: &Beneath, path: &str, parts: &[&str]) -> bool {
    let read = || {
        let (dir, name) = root.parent_of(parts, false)?;
        let (file, meta) = dir.open_regular(name)?;
        if meta.len() > super::plan::PEM_CAP {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        let mut text = Vec::new();
        file.take(super::plan::PEM_CAP).read_to_end(&mut text)?;
        Ok(text)
    };
    entry_at(root, path, parts).is_ok_and(|e| e.link.is_some()) || super::plan::public_pem(read())
}

/// The files of a box's checkout `root`, which is at `at` in the box, that a job sends, from the
/// box's own NUL-separated list of them.
pub(crate) fn listed(root: &Beneath, at: &Path, list: &[u8]) -> Listed {
    let mut out = Listed::default();
    let mut seen = std::collections::BTreeSet::new();
    for raw in list.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let shown = String::from_utf8_lossy(raw).into_owned();
        let Ok(path) = std::str::from_utf8(raw) else {
            out.left_out.push(format!("{shown} (not UTF-8)"));
            continue;
        };
        let path = path.trim_end_matches('/');
        let Some(parts) = names(path) else {
            out.left_out.push(format!("{shown} (outside the checkout)"));
            continue;
        };
        if !seen.insert(path.to_string()) {
            continue;
        }
        let mut within = at.to_path_buf();
        let secret = parts.iter().enumerate().any(|(i, p)| {
            let public = || i + 1 < parts.len() || public(root, path, &parts);
            let stays = super::plan::stays_of_checkout(OsStr::new(p), &within, public);
            within.push(p);
            stays
        });
        if secret || parts[0] == ".git" {
            out.left_out
                .push(format!("{path} (never leaves this machine)"));
            continue;
        }
        match entry_at(root, path, &parts) {
            Ok(e) => out.entries.push(e),
            Err(why) => out.left_out.push(format!("{path} ({why})")),
        }
    }
    out
}

/// Which of `entries` the checkout `root` lacks: absent, or of another kind, size, modification
/// time or permission bits (a `chmod` changes nothing else), or a link to elsewhere. A path that is not one is lacked, and refused later.
pub(crate) fn lacking(root: &Beneath, entries: &[Entry]) -> Vec<String> {
    entries
        .iter()
        .filter(|want| {
            let Some(parts) = names(&want.path) else {
                return true;
            };
            entry_at(root, &want.path, &parts).map_or(true, |have| have != **want)
        })
        .map(|e| e.path.clone())
        .collect()
}

/// The tar of `entries`'s length in bytes, to the byte: what [`write_tar`] writes.
pub fn tar_len(entries: &[Entry]) -> u64 {
    entries
        .iter()
        .map(|e| {
            let link = e.link.as_ref().map_or(0, String::len);
            let size = if e.link.is_some() { 0 } else { e.size };
            entry_cost(TOP.len() + e.path.len(), link, size)
        })
        .sum::<u64>()
        + 1024
}

/// A listed file has fewer bytes than its entry says by the time it is sent, or cannot be read any
/// more: what [`write_tar`] stops at, since no job may run on a file nobody wrote.
#[derive(Debug)]
pub(crate) struct Shrank(String);

impl std::fmt::Display for Shrank {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "{} changed while this job's files were being sent",
            self.0
        )
    }
}

impl std::error::Error for Shrank {}

/// Write `entries` of the checkout `root` as a tar, each file at the size its entry says, so the
/// length is the one [`tar_len`] said. A file that grew is cut there, which is what one written on
/// at its end was when it was listed. One that shrank stops it with [`Shrank`], before the tar's
/// end, so the far side starts nothing on what it has.
pub(crate) fn write_tar(root: &Beneath, entries: &[Entry], out: &mut dyn Write) -> io::Result<()> {
    for e in entries {
        let parts = names(&e.path).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let name = format!("{TOP}{}", e.path);
        match &e.link {
            Some(to) => {
                let mut sink = OutRef(out);
                write_entry_header(
                    &mut sink,
                    name.as_bytes(),
                    &EntryKind::Symlink(to.as_bytes()),
                    0o777,
                    e.mtime,
                )?;
            }
            None => {
                let mut sink = OutRef(out);
                write_entry_header(
                    &mut sink,
                    name.as_bytes(),
                    &EntryKind::File(e.size),
                    e.mode,
                    e.mtime,
                )?;
                let (dir, last) = root.parent_of(&parts, false)?;
                let copied = match dir.open_file(last) {
                    Ok(f) if f.metadata().is_ok_and(|m| m.is_file()) => {
                        io::copy(&mut f.take(e.size), &mut OutRef(out))?
                    }
                    _ => 0,
                };
                if copied < e.size {
                    return Err(io::Error::other(Shrank(e.path.clone())));
                }
                zeros(out, e.size.next_multiple_of(512) - e.size)?;
            }
        }
    }
    zeros(out, 1024)
}

/// `&mut dyn Write` as a sized writer, for the bundle's functions that take `impl Write`.
struct OutRef<'a>(&'a mut dyn Write);

impl Write for OutRef<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn zeros(out: &mut dyn Write, mut n: u64) -> io::Result<()> {
    let block = [0u8; 4096];
    while n > 0 {
        let take = n.min(block.len() as u64) as usize;
        out.write_all(&block[..take])?;
        n -= take as u64;
    }
    Ok(())
}

/// A job's files as they arrived, in a directory of their own that no box can see, which goes with
/// this.
#[derive(Debug)]
pub struct Staged(PathBuf);

/// Unpack the whole of a job's tar into `at`, a directory this makes. A tar that is cut short
/// anywhere, its last bytes included, is refused.
pub fn stage(at: &Path, tar: &mut dyn Read) -> Result<Staged, String> {
    use std::os::unix::fs::DirBuilderExt;
    let _ = std::fs::remove_dir_all(at);
    let top = at.join(TOP);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&top)
        .map_err(|e| format!("making {}: {e}", top.display()))?;
    let staged = Staged(at.to_path_buf());
    extract(&mut ReadRef(tar), at, "the job's files").map_err(|stop| match stop {
        Stop::Cut(why) | Stop::Bad(why) => why,
    })?;
    // The extractor stops at the first of the tar's two closing blocks.
    let mut rest = Vec::new();
    ReadRef(tar)
        .take(513)
        .read_to_end(&mut rest)
        .map_err(|e| format!("the job's files ended early: {e}"))?;
    match rest.len() {
        512 => Ok(staged),
        _ => Err("the job's files did not end where they should".into()),
    }
}

impl Staged {
    /// Whether anything arrived.
    pub fn is_empty(&self) -> bool {
        std::fs::read_dir(self.0.join(TOP)).is_ok_and(|mut d| d.next().is_none())
    }

    /// Put every file into the checkout `root`, dated as the job's `entries` say, which name every
    /// one of them. Answers how many.
    pub(crate) fn place(&self, root: &Beneath, entries: &[Entry]) -> Result<u64, String> {
        let dated = entries
            .iter()
            .map(|e| (e.path.as_str(), (e.mtime, e.nanos)))
            .collect();
        let mut placed = 0;
        place_all(root, &self.0.join(TOP), "", &dated, &mut placed)?;
        Ok(placed)
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct ReadRef<'a>(&'a mut dyn Read);

impl Read for ReadRef<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

/// When each path of a job was last changed: seconds, and the nanoseconds past them.
type Dated<'a> = std::collections::HashMap<&'a str, (u64, u32)>;

/// Put every file and link under `staged` (the stage's own, made by the extractor and seen by no
/// box) into the checkout at the same relative path.
fn place_all(
    root: &Beneath,
    staged: &Path,
    rel: &str,
    dated: &Dated,
    placed: &mut u64,
) -> Result<(), String> {
    let unread = |e| format!("reading what arrived: {e}");
    for item in std::fs::read_dir(staged).map_err(unread)? {
        let item = item.map_err(unread)?;
        let Ok(name) = item.file_name().into_string() else {
            return Err("an unpacked name is not UTF-8".into());
        };
        let path = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        let meta = std::fs::symlink_metadata(item.path()).map_err(|e| e.to_string())?;
        if meta.is_dir() {
            place_all(root, &item.path(), &path, dated, placed)?;
            continue;
        }
        let at = *(dated.get(path.as_str()))
            .ok_or_else(|| format!("{path} arrived and is not in the job's list"))?;
        place(root, &item.path(), &path, &meta, at)
            .map_err(|e| format!("putting {path} in place: {e}"))?;
        *placed += 1;
    }
    Ok(())
}

/// One staged file or link into the checkout: made under a temporary name in its directory, given
/// its time, then renamed over whatever was there (a file or a link, never a directory).
fn place(
    root: &Beneath,
    staged: &Path,
    path: &str,
    meta: &std::fs::Metadata,
    (mtime, nanos): (u64, u32),
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let parts = names(path).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let (dir, name) = root.parent_of(&parts, true)?;
    if let Ok(st) = dir.stat(name) {
        if is_kind(&st, libc::S_IFDIR) {
            return Err(io::Error::other(
                "a folder is there that still holds files no job sent",
            ));
        }
    }
    let temp = format!(".skein-incoming-{}", std::process::id());
    let _ = dir.unlink(&temp);
    if meta.file_type().is_symlink() {
        dir.symlink(std::fs::read_link(staged)?.as_os_str(), &temp)?;
    } else {
        let mut file = dir.create_new(&temp)?;
        io::copy(&mut File::open(staged)?, &mut file)?;
        use std::os::unix::fs::PermissionsExt;
        // The extractor already took set-uid and set-gid off; this keeps it so.
        file.set_permissions(std::fs::Permissions::from_mode(meta.mode() & 0o777))?;
    }
    dir.set_mtime(&temp, mtime, nanos)?;
    dir.rename(&temp, name)
}

/// Delete `paths` from the checkout `root`: files and links only, never through a link, and a path
/// that is not there is already gone. A folder this empties goes too, so a file can take its place.
/// Answers how many files and links went.
pub(crate) fn delete(root: &Beneath, paths: &[String]) -> u64 {
    let mut gone = 0;
    for path in paths {
        let Some(parts) = names(path) else { continue };
        let Ok((dir, name)) = root.parent_of(&parts, false) else {
            continue;
        };
        let Ok(st) = dir.stat(name) else { continue };
        if is_kind(&st, libc::S_IFDIR) {
            continue;
        }
        if dir.unlink(name).is_err() {
            continue;
        }
        gone += 1;
        // The innermost first, until one still holds something.
        for depth in (1..parts.len()).rev() {
            let Ok((above, folder)) = root.parent_of(&parts[..depth], false) else {
                break;
            };
            if above.rmdir(folder).is_err() {
                break;
            }
        }
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn nul(paths: &[&str]) -> Vec<u8> {
        paths
            .iter()
            .flat_map(|p| [p.as_bytes(), b"\0"].concat())
            .collect()
    }

    /// **A job takes the checkout's work whatever its name, and none of its private keys**
    /// (SKEIN-2159). What would make it fail: `never_moves` asked here (`src/tokens/a` stays), a
    /// `.pem` sent unread (`server.pem` goes), or read through a link (`hidden.pem` tells what is
    /// outside).
    #[test]
    fn a_job_takes_work_named_as_a_credential_and_no_private_key() {
        let base = crate::testutil::tempdir();
        let tree = base.join("tree");
        for dir in ["src/tokens", "x.pem", ".skein/tokens"] {
            std::fs::create_dir_all(tree.join(dir)).unwrap();
        }
        let public = "-----BEGIN CERTIFICATE-----\n";
        let private = public.replace("CERTIFICATE", "PRIVATE KEY");
        for (path, text) in [
            ("src/tokens/a", "a"),
            ("x.pem/b", "b"),
            ("ca.pem", public),
            ("server.pem", private.as_str()),
            (".skein/tokens/acct", "t"),
            (".netrc", "t"),
        ] {
            std::fs::write(tree.join(path), text).unwrap();
        }
        std::fs::create_dir(base.join("outside")).unwrap();
        std::fs::write(base.join("outside/hidden.pem"), public).unwrap();
        symlink(base.join("outside"), tree.join("way")).unwrap();
        symlink("ca.pem", tree.join("link.pem")).unwrap();
        let list = nul(&[
            "src/tokens/a",
            "x.pem/b",
            "ca.pem",
            "link.pem",
            "server.pem",
            ".skein/tokens/acct",
            ".netrc",
            "way/hidden.pem",
        ]);
        let root = Beneath::root(&tree).unwrap();
        let got = listed(&root, Path::new("tree"), &list);
        let goes: Vec<&str> = got.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(goes, ["src/tokens/a", "x.pem/b", "ca.pem", "link.pem"]);
        assert_eq!(got.left_out.len(), 4, "{:?}", got.left_out);
        assert!(
            got.left_out[0].starts_with("server.pem (never leaves"),
            "{:?}",
            got.left_out
        );
    }

    /// **The listed files go, with their times; what is not the checkout's, or is a secret, does
    /// not; and a second send carries only what changed.** What would make it fail: following a
    /// link on the way to a listed path (the sender would read `outside/secret`), sending a
    /// `.credentials` file, a tar whose length is not the one announced, a receiver that keeps
    /// today's time on what it unpacks (every file then differs next time and is sent again), or
    /// one that writes through a link the receiving checkout holds.
    #[test]
    fn a_checkout_crosses_with_its_times_and_only_what_changed_crosses_again() {
        let base = crate::testutil::tempdir();
        let (from, to, stage) = (base.join("from"), base.join("to"), base.join("stage"));
        let outside = base.join("outside");
        std::fs::create_dir_all(from.join("src/deep")).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret"), "host secret").unwrap();
        std::fs::write(from.join("Cargo.toml"), "[package]\n").unwrap();
        std::fs::write(from.join("src/deep/lib.rs"), "fn main() {}\n").unwrap();
        std::fs::write(from.join("run.sh"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(from.join("run.sh"), std::fs::Permissions::from_mode(0o4755))
            .unwrap();
        std::fs::write(from.join(".credentials.json"), "token").unwrap();
        // Old times, so a receiver that kept today's time on what it unpacks is told apart.
        for f in ["Cargo.toml", "src/deep/lib.rs", "run.sh"] {
            std::fs::File::options()
                .write(true)
                .open(from.join(f))
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
                .unwrap();
        }
        symlink("Cargo.toml", from.join("link")).unwrap();
        symlink(&outside, from.join("escape")).unwrap();
        let (held_from, held_to) = (Beneath::root(&from).unwrap(), Beneath::root(&to).unwrap());
        let list = nul(&[
            "Cargo.toml",
            "src/deep/lib.rs",
            "run.sh",
            ".credentials.json",
            "link",
            "escape/secret",
            "../outside/secret",
            "/etc/passwd",
        ]);
        let got = listed(&held_from, Path::new("tree"), &list);
        let paths: Vec<&str> = got.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            paths,
            ["Cargo.toml", "src/deep/lib.rs", "run.sh", "link"],
            "{got:?}"
        );
        assert_eq!(got.left_out.len(), 4, "{:?}", got.left_out);
        assert!(got
            .left_out
            .iter()
            .any(|l| l.starts_with(".credentials.json")));
        assert!(got.left_out.iter().any(|l| l.starts_with("escape/secret")));

        // The receiving checkout holds a link where a directory will go: nothing may go through it.
        symlink(&outside, to.join("src")).unwrap();
        let wanted = lacking(&held_to, &got.entries);
        assert_eq!(wanted.len(), 4);
        let send: Vec<Entry> = got
            .entries
            .iter()
            .filter(|e| wanted.contains(&e.path))
            .cloned()
            .collect();
        let mut tar = Vec::new();
        write_tar(&held_from, &send, &mut tar).unwrap();
        assert_eq!(
            tar.len() as u64,
            tar_len(&send),
            "the announced length is the tar's"
        );
        let unpack = |mut tar: &[u8], entries: &[Entry]| {
            super::stage(&stage, &mut tar)?.place(&held_to, entries)
        };
        for cut in [tar.len() - 1, tar.len() - 512, tar.len() / 2] {
            assert!(
                unpack(&tar[..cut], &got.entries).is_err(),
                "taken cut at {cut}"
            );
        }
        let refused = unpack(&tar, &got.entries);
        assert!(
            refused.is_err(),
            "a link on the way in the receiving checkout is refused"
        );
        assert!(
            !outside.join("deep").exists(),
            "nothing was written through the link"
        );
        std::fs::remove_file(to.join("src")).unwrap();
        assert_eq!(unpack(&tar, &got.entries).unwrap(), 4);
        assert!(!stage.exists(), "the stage goes once used");
        assert_eq!(
            std::fs::read_to_string(to.join("src/deep/lib.rs")).unwrap(),
            "fn main() {}\n"
        );
        assert_eq!(
            std::fs::read_link(to.join("link")).unwrap(),
            Path::new("Cargo.toml")
        );
        let mode = std::fs::metadata(to.join("run.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o755, "no set-uid bit is restored");
        assert!(
            lacking(&held_to, &got.entries).is_empty(),
            "times were kept"
        );

        // A file made executable, which is no other change (SKEIN-2103): it crosses and lands so.
        std::fs::set_permissions(
            from.join("Cargo.toml"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let chmod = listed(&held_from, Path::new("tree"), &list);
        assert_eq!(lacking(&held_to, &chmod.entries), ["Cargo.toml"]);
        let mut tar = Vec::new();
        write_tar(&held_from, &chmod.entries[..1], &mut tar).unwrap();
        assert_eq!(unpack(&tar, &chmod.entries).unwrap(), 1);
        assert!(lacking(&held_to, &chmod.entries).is_empty());

        // A change, and a deletion.
        std::fs::write(from.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        let again = listed(&held_from, Path::new("tree"), &list);
        assert_eq!(lacking(&held_to, &again.entries), ["Cargo.toml"]);
        assert_eq!(
            delete(&held_to, &["run.sh".to_string(), "../x".to_string()]),
            1
        );
        assert!(!to.join("run.sh").exists());
    }

    /// One checkout sent whole into another as a job's is, whatever is there from the job before.
    fn send(from: &Path, to: &Path, gone: &[&str], paths: &[&str]) -> Result<Vec<String>, String> {
        let base = crate::testutil::tempdir();
        let (held_from, held_to) = (Beneath::root(from).unwrap(), Beneath::root(to).unwrap());
        let got = listed(&held_from, Path::new("tree"), &nul(paths)).entries;
        let lacks = lacking(&held_to, &got);
        let crossing: Vec<Entry> = (got.iter().filter(|e| lacks.contains(&e.path)))
            .cloned()
            .collect();
        let mut tar = Vec::new();
        write_tar(&held_from, &crossing, &mut tar).unwrap();
        let gone: Vec<String> = gone.iter().map(|p| p.to_string()).collect();
        delete(&held_to, &gone);
        super::stage(&base.join("stage"), &mut tar.as_slice())?.place(&held_to, &got)?;
        Ok(lacks)
    }

    /// **A folder that became a file, and a file that became a folder, cross; and a folder that
    /// still holds something no job sent is named.** What would make it fail: a folder the deletion
    /// emptied left there, or one that holds build output removed with it.
    #[test]
    fn a_folder_that_became_a_file_and_a_file_that_became_a_folder_cross() {
        let base = crate::testutil::tempdir();
        let (from, to) = (base.join("from"), base.join("to"));
        for dir in [&from.join("data/deep"), &to] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(from.join("data/deep/a"), "a").unwrap();
        std::fs::write(from.join("mod"), "m").unwrap();
        send(&from, &to, &[], &["data/deep/a", "mod"]).unwrap();

        std::fs::remove_dir_all(from.join("data")).unwrap();
        std::fs::remove_file(from.join("mod")).unwrap();
        std::fs::write(from.join("data"), "a file now").unwrap();
        std::fs::create_dir(from.join("mod")).unwrap();
        std::fs::write(from.join("mod/b"), "b").unwrap();
        send(&from, &to, &["data/deep/a", "mod"], &["data", "mod/b"]).unwrap();
        let read = |p: &str| std::fs::read_to_string(to.join(p)).unwrap();
        assert_eq!(
            (read("data"), read("mod/b")),
            ("a file now".into(), "b".into())
        );

        std::fs::write(to.join("mod/built"), "output").unwrap();
        std::fs::remove_dir_all(from.join("mod")).unwrap();
        std::fs::write(from.join("mod"), "a file again").unwrap();
        let why = send(&from, &to, &["mod/b"], &["data", "mod"]).unwrap_err();
        assert!(
            why.contains("mod in place: a folder is there that still holds"),
            "{why}"
        );
        assert_eq!(read("mod/built"), "output");
    }

    /// **An edit in the same second that keeps a file's size crosses, and lands with its own time.**
    /// What would make it fail: whole seconds compared, or put on the file that arrives (it would
    /// then cross again with every job).
    #[test]
    fn an_edit_of_the_same_size_in_the_same_second_crosses() {
        let base = crate::testutil::tempdir();
        let (from, to) = (base.join("from"), base.join("to"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        let edit = |what: &str, nanos: u32| {
            std::fs::write(from.join("a.rs"), what).unwrap();
            std::fs::File::options()
                .write(true)
                .open(from.join("a.rs"))
                .unwrap()
                .set_modified(
                    std::time::UNIX_EPOCH + std::time::Duration::new(1_000_000_000, nanos),
                )
                .unwrap();
        };
        edit("one", 5);
        assert_eq!(send(&from, &to, &[], &["a.rs"]).unwrap(), ["a.rs"]);
        edit("two", 6);
        assert_eq!(send(&from, &to, &[], &["a.rs"]).unwrap(), ["a.rs"]);
        assert_eq!(std::fs::read_to_string(to.join("a.rs")).unwrap(), "two");
        assert!(send(&from, &to, &[], &["a.rs"]).unwrap().is_empty());
    }
}

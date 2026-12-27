//! `skein-krun handoff`: the host's half of a move's folder, `<share>/.skein-move`.
//!
//! `skein-fleet migrate` passes the fleet's backup and a few short text files between the host and
//! the VM in that folder, and the VM can write everything in it. So nothing on the host opens it by
//! name: every read and write goes through here, which holds the folder open and works from that
//! descriptor.
//!
//! - The folder must be a directory of its own; a link there is refused.
//! - A file is read only when it is a regular file, and never through a link.
//! - A file is written under a new name nobody else made (`O_EXCL`), then renamed into place.
//! - Text is shown with its control characters taken out, since it is printed on the person's
//!   terminal.
//!
//! The share itself is the person's own path, which the VM cannot change, so it is opened as given.

use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The folder, in the share.
const FOLDER: &str = ".skein-move";
/// The most of a text file that is shown.
const TEXT_MAX: u64 = 1 << 20;

pub const USAGE: &str = "  skein-krun handoff open|clear --share DIR
  skein-krun handoff has|show|rm --share DIR NAME...
  skein-krun handoff current --share DIR NAME
  skein-krun handoff put|get --share DIR NAME -- COMMAND...
  skein-krun handoff clean";

fn cname(name: &str) -> Result<CString, String> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err(format!("{name:?} is not a plain file name"));
    }
    CString::new(name).map_err(|_| format!("{name:?} is not a plain file name"))
}

fn open_at(dir: &File, name: &str, flags: i32, mode: libc::c_uint) -> io::Result<File> {
    let name = cname(name).map_err(io::Error::other)?;
    // SAFETY: `dir` is open and `name` is a C string, both for the length of the call.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call above just made it, and nothing else has it.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn missing(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

/// A folder in the share, held open: the move's, or the one the machine port is asked for in
/// ([`crate::letin`]).
pub struct Folder {
    dir: File,
    path: PathBuf,
}

impl Folder {
    /// The folder in `share`: `None` when there is none, and an error when it is not a directory
    /// of its own.
    pub fn find(share: &Path) -> Result<Option<Folder>, String> {
        Folder::below(share, &[FOLDER])
    }

    /// The folder at `names`, one inside the other, below `share`: `None` when one is missing, and
    /// an error when one is not a directory of its own.
    pub fn below(share: &Path, names: &[&str]) -> Result<Option<Folder>, String> {
        let mut path = share.to_path_buf();
        let mut dir = File::open(share).map_err(|e| format!("{}: {e}", share.display()))?;
        for name in names {
            path.push(name);
            dir = match open_at(&dir, name, libc::O_RDONLY | libc::O_DIRECTORY, 0) {
                Ok(dir) => dir,
                Err(e) if missing(&e) => return Ok(None),
                Err(e) if matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
                    return Err(format!(
                        "{0} is not a folder: it is a link or a file, so nothing was read or \
                         written through it. Look at what it is, delete it, and run this again",
                        path.display()
                    ))
                }
                Err(e) => return Err(format!("{}: {e}", path.display())),
            };
        }
        Ok(Some(Folder { dir, path }))
    }

    /// The folder in `share`, made if it is not there, and closed to everyone but this user.
    pub fn make(share: &Path) -> Result<Folder, String> {
        let top = File::open(share).map_err(|e| format!("{}: {e}", share.display()))?;
        let name = cname(FOLDER)?;
        // SAFETY: `top` is open and `name` is a C string, both for the length of the call.
        if unsafe { libc::mkdirat(top.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(format!("mkdir {}: {e}", share.join(FOLDER).display()));
            }
        }
        let folder =
            Folder::find(share)?.ok_or_else(|| format!("{FOLDER} went away as it was made"))?;
        // SAFETY: the descriptor is open for the length of the call.
        if unsafe { libc::fchmod(folder.dir.as_raw_fd(), 0o700) } != 0 {
            let e = io::Error::last_os_error();
            return Err(format!("chmod 0700 {}: {e}", folder.path.display()));
        }
        Ok(folder)
    }

    /// The file `name`, open for reading: `None` when there is none, and an error when it is
    /// anything but a regular file.
    pub fn read(&self, name: &str) -> Result<Option<File>, String> {
        let at = self.path.join(name);
        let odd = || {
            format!(
                "{} is not an ordinary file, so it was not read. Look at what it is, delete it, \
                 and run this again",
                at.display()
            )
        };
        // Not blocking: the open of a FIFO would otherwise wait for a writer.
        match open_at(&self.dir, name, libc::O_RDONLY | libc::O_NONBLOCK, 0) {
            Ok(f) => match f.metadata() {
                Ok(m) if m.is_file() => Ok(Some(f)),
                Ok(_) => Err(odd()),
                Err(e) => Err(format!("{}: {e}", at.display())),
            },
            Err(e) if missing(&e) => Ok(None),
            // A link, or a socket, which has no open.
            Err(e) if matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENXIO)) => Err(odd()),
            Err(e) => Err(format!("{}: {e}", at.display())),
        }
    }

    /// Remove the name `name`, whatever it is but a directory.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        let c = cname(name)?;
        // SAFETY: the descriptor is open and `c` is a C string, both for the length of the call.
        if unsafe { libc::unlinkat(self.dir.as_raw_fd(), c.as_ptr(), 0) } != 0 {
            let e = io::Error::last_os_error();
            if !missing(&e) {
                return Err(format!("remove {}: {e}", self.path.join(name).display()));
            }
        }
        Ok(())
    }

    /// Write the file `name` as `fill` fills it. It is made new beside its name and renamed over
    /// it once `fill` has succeeded, so a half-written file is never found under `name`.
    pub fn write(
        &self,
        name: &str,
        fill: impl FnOnce(File) -> Result<(), String>,
    ) -> Result<(), String> {
        let part = format!("{name}.part");
        self.remove(&part)?;
        let new = open_at(
            &self.dir,
            &part,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            0o600,
        )
        .map_err(|e| format!("make {}: {e}", self.path.join(&part).display()))?;
        let placed = fill(new).and_then(|()| {
            let (from, to) = (cname(&part)?, cname(name)?);
            let fd = self.dir.as_raw_fd();
            // SAFETY: the descriptor is open and both names are C strings for the call's length.
            if unsafe { libc::renameat(fd, from.as_ptr(), fd, to.as_ptr()) } != 0 {
                let e = io::Error::last_os_error();
                return Err(format!("write {}: {e}", self.path.join(name).display()));
            }
            Ok(())
        });
        if placed.is_err() {
            let _ = self.remove(&part);
        }
        placed
    }
}

/// `text` as it may be printed on a terminal: without terminal sequences and control characters,
/// its lines and tabs kept.
pub fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            // The sequence's parameters, up to and with the one letter that ends it.
            while let Some(p) = chars.next_if(|p| (' '..='~').contains(p)) {
                if ('@'..='~').contains(&p) {
                    break;
                }
            }
        } else if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

fn show(from: impl Read) -> Result<(), String> {
    let mut bytes = Vec::new();
    from.take(TEXT_MAX)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("read: {e}"))?;
    io::stdout()
        .write_all(printable(&String::from_utf8_lossy(&bytes)).as_bytes())
        .map_err(|e| format!("write: {e}"))
}

/// Run `command` with one end of it on a file, and fail when it fails.
fn run(command: &[String], stdin: Option<File>, stdout: Option<File>) -> Result<(), String> {
    let (program, args) = command.split_first().ok_or("there is no command to run")?;
    let mut c = Command::new(program);
    c.args(args);
    if let Some(f) = stdin {
        c.stdin(Stdio::from(f));
    }
    if let Some(f) = stdout {
        c.stdout(Stdio::from(f));
    }
    match c.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{program} failed ({s})")),
        Err(e) => Err(format!("run {program}: {e}")),
    }
}

/// Whether the backup `name` is the one the volume names as the last written for a move: the fleet that
/// wrote it holds its boxes' starts for as long as that record is there (`fence::MovingOut`), so it has
/// all their work. The volume's `moving-out.json` and the backup's opening manifest (`bundle::Manifest`)
/// carry the same stamp. The receive checks the same again, and the rest of the file.
fn current(share: &Path, name: &str) -> Result<bool, String> {
    let read = |f: File, most: u64| {
        let mut bytes = Vec::new();
        f.take(most)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("read: {e}"))
            .map(|_| String::from_utf8_lossy(&bytes).into_owned())
    };
    let Some(backup) = Folder::find(share)?.map(|f| f.read(name)).transpose()? else {
        return Ok(false);
    };
    let volume = Folder::below(share, &[])?.map(|f| f.read("moving-out.json"));
    let (Some(backup), Some(Ok(Some(record)))) = (backup, volume) else {
        return Ok(false);
    };
    let record = read(record, 4096)?;
    // A date and hex digits (`send::created_stamp`), which JSON writes as they are.
    let stamp = record
        .split_once("\"backup\":\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map_or("", |(stamp, _)| stamp);
    let named = format!("\"created\":\"{stamp}\"");
    Ok(!stamp.is_empty() && read(backup, 64 * 1024)?.contains(&named))
}

/// The verbs. `has` and `show` exit 1 when the file is not there, `current` when the backup is not
/// that, and every verb fails when what is
/// there is not what it should be.
pub fn main(args: Vec<String>) -> Result<u8, String> {
    let mut args = args.into_iter();
    let verb = args.next().unwrap_or_default();
    let mut share = None;
    let mut names = Vec::new();
    let mut command = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--share" => share = Some(PathBuf::from(args.next().ok_or("--share needs a value")?)),
            "--" => command = args.by_ref().collect(),
            _ => names.push(a),
        }
    }
    if verb == "clean" {
        return show(io::stdin()).map(|()| 0);
    }
    let share = share.ok_or("--share is required")?;
    let one = || match names.as_slice() {
        [n] => Ok(n.as_str()),
        _ => Err(format!("handoff {verb} takes one name")),
    };
    match verb.as_str() {
        "open" => Folder::make(&share).map(|_| 0),
        "clear" => {
            // Never through a link: what is removed is the link, and std removes a tree from
            // descriptors it holds.
            let at = share.join(FOLDER);
            let done = match std::fs::symlink_metadata(&at) {
                Ok(m) if m.is_dir() => std::fs::remove_dir_all(&at),
                Ok(_) => std::fs::remove_file(&at),
                Err(e) => Err(e),
            };
            match done {
                Err(e) if !missing(&e) => Err(format!("remove {}: {e}", at.display())),
                _ => Ok(0),
            }
        }
        "has" => {
            let found = Folder::find(&share)?.map(|f| f.read(one()?)).transpose()?;
            Ok(u8::from(found.flatten().is_none()))
        }
        "show" => match Folder::find(&share)?.map(|f| f.read(one()?)).transpose()? {
            Some(Some(f)) => show(f).map(|()| 0),
            _ => Ok(1),
        },
        "rm" => {
            if let Some(f) = Folder::find(&share)? {
                for n in &names {
                    f.remove(n)?;
                }
            }
            Ok(0)
        }
        "current" => Ok(u8::from(!current(&share, one()?)?)),
        // On the disk before it has its name, as the copy it was made from is then deleted.
        "put" => Folder::make(&share)?
            .write(one()?, |new| {
                let kept = new.try_clone().map_err(|e| format!("write: {e}"))?;
                run(&command, None, Some(new))?;
                kept.sync_all().map_err(|e| format!("write: {e}"))
            })
            .map(|()| 0),
        "get" => {
            let name = one()?;
            let file = Folder::find(&share)?
                .map(|f| f.read(name))
                .transpose()?
                .flatten()
                .ok_or_else(|| {
                    format!("there is no {}", share.join(FOLDER).join(name).display())
                })?;
            run(&command, Some(file), None).map(|()| 0)
        }
        other => Err(format!("unknown handoff {other:?}\n{USAGE}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};

    /// A share, and beside it a folder of the host's own holding one file.
    struct Rig {
        top: PathBuf,
        share: PathBuf,
        own: PathBuf,
    }

    impl Rig {
        fn new(name: &str) -> Rig {
            let top =
                std::env::temp_dir().join(format!("skein-handoff-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&top);
            let share = top.join("share");
            fs::create_dir_all(&share).unwrap();
            fs::create_dir_all(top.join("host")).unwrap();
            let own = top.join("host/own");
            fs::write(&own, "the host's own\n").unwrap();
            Rig { top, share, own }
        }
        fn at(&self, name: &str) -> PathBuf {
            self.share.join(FOLDER).join(name)
        }
        fn untouched(&self) {
            assert_eq!(fs::read_to_string(&self.own).unwrap(), "the host's own\n");
            let names: Vec<_> = fs::read_dir(self.top.join("host"))
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(names, ["own"]);
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.top);
        }
    }

    fn text(s: &str) -> impl FnOnce(File) -> Result<(), String> + '_ {
        move |mut f| f.write_all(s.as_bytes()).map_err(|e| e.to_string())
    }

    /// What would make it fail: the folder opened without O_NOFOLLOW.
    #[test]
    fn a_folder_that_is_a_link_is_refused_and_what_it_points_at_is_untouched() {
        let r = Rig::new("folder");
        symlink(r.top.join("host"), r.share.join(FOLDER)).unwrap();
        let mode = || {
            fs::metadata(r.top.join("host"))
                .unwrap()
                .permissions()
                .mode()
        };
        let before = mode();
        assert!(Folder::make(&r.share).is_err());
        assert!(Folder::find(&r.share).is_err());
        assert_eq!(mode(), before);
        r.untouched();
        // Clearing takes the link away and nothing behind it.
        let args = ["clear", "--share", r.share.to_str().unwrap()];
        assert_eq!(main(args.map(String::from).to_vec()), Ok(0));
        assert!(fs::symlink_metadata(r.share.join(FOLDER)).is_err());
        r.untouched();
    }

    /// What would make it fail: the new file made without O_EXCL and O_NOFOLLOW after its name was
    /// cleared, or written in place of the rename.
    #[test]
    fn a_link_where_a_file_is_written_is_replaced_and_not_followed() {
        let r = Rig::new("write");
        let f = Folder::make(&r.share).unwrap();
        symlink(&r.own, r.at("back.request")).unwrap();
        symlink(&r.own, r.at("back.request.part")).unwrap();
        f.write("back.request", text("box\n")).unwrap();
        r.untouched();
        let m = fs::symlink_metadata(r.at("back.request")).unwrap();
        assert!(m.is_file());
        assert_eq!(m.permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_to_string(r.at("back.request")).unwrap(), "box\n");
    }

    /// What would make it fail: a read that follows a link, takes a FIFO (which would also wait for
    /// ever), or takes a directory.
    #[test]
    fn only_a_regular_file_is_read() {
        let r = Rig::new("read");
        let f = Folder::make(&r.share).unwrap();
        symlink(&r.own, r.at("back.bundle")).unwrap();
        fs::create_dir(r.at("status")).unwrap();
        let fifo = CString::new(r.at("result").to_str().unwrap()).unwrap();
        // SAFETY: a C string for the length of the call.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        for name in ["back.bundle", "status", "result"] {
            assert!(f.read(name).is_err(), "{name} was read");
        }
        assert!(f.read("move.bundle").unwrap().is_none());
        f.write("move.bundle", text("bytes")).unwrap();
        let mut got = String::new();
        f.read("move.bundle")
            .unwrap()
            .unwrap()
            .read_to_string(&mut got)
            .unwrap();
        assert_eq!(got, "bytes");
        assert!(f.read("../host/own").is_err());
    }

    /// What would make it fail: a command's failure not noticed, so a cut-off backup is taken for a
    /// whole one.
    #[test]
    fn a_command_that_fails_leaves_no_file() {
        let r = Rig::new("fails");
        let share = r.share.to_str().unwrap();
        let sh = |script: &str| {
            [
                "put",
                "--share",
                share,
                "move.bundle",
                "--",
                "sh",
                "-c",
                script,
            ]
            .map(String::from)
            .to_vec()
        };
        assert!(main(sh("echo half; exit 3")).is_err());
        assert_eq!(fs::read_dir(r.share.join(FOLDER)).unwrap().count(), 0);
        assert_eq!(main(sh("echo whole")), Ok(0));
        assert_eq!(fs::read_to_string(r.at("move.bundle")).unwrap(), "whole\n");
    }

    #[test]
    fn text_is_shown_without_what_would_steer_the_terminal() {
        assert_eq!(
            printable("a\tb\n\u{1b}[31mred\u{1b}[0m\r\u{7}\u{1b}]0;title\u{7}\u{9b}2J é\n"),
            "a\tb\nred]0;title2J é\n"
        );
    }

    /// What would make it fail: a backup of before the move was called off, or of another move, taken
    /// for the one whose fleet has been stopped since; a record that is a link read through.
    #[test]
    fn only_the_backup_the_volume_names_is_the_one_a_cut_move_goes_on_from() {
        let r = Rig::new("current");
        let asks = || {
            let args = [
                "current",
                "--share",
                r.share.to_str().unwrap(),
                "move.bundle",
            ];
            main(args.map(String::from).to_vec()).unwrap() == 0
        };
        let record = r.share.join("moving-out.json");
        let names = |stamp: &str| {
            fs::write(&record, format!("{{\"epoch\":1,\"backup\":{stamp}}}")).unwrap();
        };
        names("\"2026-12-27T10:00:00+00:00 0a1b2c3d\"");
        assert!(!asks(), "there is no backup");
        let head =
            "SKEINBDL..{\"os\":\"linux\",\"created\":\"2026-12-27T10:00:00+00:00 0a1b2c3d\"}";
        Folder::make(&r.share)
            .and_then(|f| f.write("move.bundle", text(head)))
            .unwrap();
        assert!(asks());
        names("\"2026-12-27T11:00:00+00:00 4e5f6071\"");
        assert!(!asks(), "another was written since");
        names("null");
        assert!(!asks(), "the one after the stop is not whole");
        fs::rename(&record, r.top.join("host/record")).unwrap();
        assert!(!asks(), "called off");
        symlink(r.top.join("host/record"), &record).unwrap();
        assert!(!asks());
    }
}

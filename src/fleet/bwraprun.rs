//! **bwrap, run again when a mount went away under it** (SKEIN-2139).
//!
//! `bwrap --dev-bind / /` copies every mount of the sandbox, reads the list of the copies, and then
//! sets each one's flags. One that is unmounted in between ends it, and nothing is wrong: the next
//! run copies what is there then. So that one cause, told by bwrap's own words ([`mount_went_away`]),
//! is tried again up to [`TRIES`] times, at once. Every other failure is the answer.
//!
//! **Only while nothing it was given has run.** A box's session starts a tmux server, and a second
//! one would strand the first. bwrap says on `--json-status-fd` how its command ended, and says it
//! only of a command it got as far as running, so a run with an `exit-code` there is never repeated,
//! whatever was written to its stderr, which the command shares.

use std::fs::File;
use std::io::{Error, Read as _, Result, Seek as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _};
use std::os::unix::process::ExitStatusExt as _;
use std::process::{Command, ExitStatus, Stdio};

/// How many times bwrap is run, the first included.
pub(super) const TRIES: usize = 5;

/// How the last run of bwrap ended.
#[derive(Debug)]
pub(super) struct Ended {
    pub status: ExitStatus,
    /// What it and its command wrote to stderr.
    pub said: String,
    /// bwrap ran its command.
    pub ran: bool,
    /// How many runs it took.
    pub tries: usize,
}

impl Ended {
    /// A mount went away in this run too, which is the last there will be.
    pub fn mount_went_away(&self) -> bool {
        !self.status.success() && !self.ran && mount_went_away(&self.said)
    }

    /// The code to end with in bwrap's place.
    pub fn code(&self) -> i32 {
        let signal = || 128 + self.status.signal().unwrap_or(0);
        self.status.code().unwrap_or_else(signal)
    }
}

/// Whether `said` is bwrap's line about a mount of `/` that was gone when it set its flags, and
/// nothing else. "Invalid argument" is what the kernel says of a path nothing is mounted at.
pub(super) fn mount_went_away(said: &str) -> bool {
    let said = said.trim_end();
    said.starts_with(
        "bwrap: Can't bind mount /oldroot/ on /newroot/: Unable to apply mount flags: remount \"",
    ) && said.ends_with("\": Invalid argument")
        && !said.contains('\n')
}

/// Run bwrap with `args`, which end in `--` and its command, on what `dress` makes of the rest of
/// the command. Descriptors named in `args` must read the same each time: a directory, or a file
/// with nothing in it.
///
/// What it and its command write to stderr goes to `pass` as it is written, by whole lines, so that a
/// start ended by its time limit has said where it was; but not the words of a run a mount going away
/// ended, which only the last of them is worth saying ([`Ended::said`] has them).
pub(super) fn run(
    args: &[String],
    dress: &dyn Fn(&mut Command),
    pass: &mut dyn FnMut(&str),
) -> Result<Ended> {
    run_as("bwrap", args, dress, pass)
}

fn run_as(
    bwrap: &str,
    args: &[String],
    dress: &dyn Fn(&mut Command),
    pass: &mut dyn FnMut(&str),
) -> Result<Ended> {
    let mut tries = 0;
    loop {
        tries += 1;
        let mut status_file = in_memory()?;
        let (reads, writes) = std::io::pipe()?;
        // SAFETY: a valid descriptor. Only this end: the command's own still waits for room.
        unsafe { libc::fcntl(reads.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
        let mut command = Command::new(bwrap);
        command
            .arg("--json-status-fd")
            .arg(status_file.as_raw_fd().to_string())
            .args(args);
        dress(&mut command);
        let mut child = command.stderr(Stdio::from(writes)).spawn()?;
        let mut heard = Heard::new(reads);
        // Until bwrap ends, and not until its stderr does: what its command leaves running may hold
        // that open for as long as it lives, and nobody waits for it.
        let status = loop {
            let ended = child.try_wait()?;
            heard.listen(pass);
            match ended {
                Some(status) => break status,
                None => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        };
        let ended = Ended {
            status,
            said: String::from_utf8_lossy(&heard.said).into_owned(),
            ran: whole(&mut status_file)?.contains("\"exit-code\""),
            tries,
        };
        if !ended.mount_went_away() {
            heard.pass_the_rest(pass);
            return Ok(ended);
        }
        if tries == TRIES {
            return Ok(ended);
        }
    }
}

/// The most kept of what one run writes to stderr. A box's own programs can write there, so what is
/// past this is read, to keep them going, and dropped.
const HEARD_MAX: usize = 64 * 1024;

/// What a run has written to stderr, and how much of it has been passed on.
struct Heard {
    from: std::io::PipeReader,
    said: Vec<u8>,
    passed: usize,
}

impl Heard {
    fn new(from: std::io::PipeReader) -> Heard {
        let (said, passed) = (Vec::new(), 0);
        Heard { from, said, passed }
    }

    /// Take what is there now, no more than [`HEARD_MAX`] of it at a time, and pass on the whole
    /// lines of it, unless they are so far only the words that another run may answer.
    fn listen(&mut self, pass: &mut dyn FnMut(&str)) {
        let mut some = [0u8; 8192];
        let mut taken = 0;
        while taken < HEARD_MAX {
            match self.from.read(&mut some) {
                Ok(n) if n > 0 => {
                    let room = HEARD_MAX - self.said.len();
                    self.said.extend_from_slice(&some[..n.min(room)]);
                    taken += n;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                _ => break,
            }
        }
        let lines = self
            .said
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |at| at + 1);
        if !mount_went_away(&String::from_utf8_lossy(&self.said[..lines])) {
            self.pass_to(lines, pass);
        }
    }

    fn pass_the_rest(&mut self, pass: &mut dyn FnMut(&str)) {
        self.pass_to(self.said.len(), pass);
    }

    fn pass_to(&mut self, end: usize, pass: &mut dyn FnMut(&str)) {
        if end > self.passed {
            pass(&String::from_utf8_lossy(&self.said[self.passed..end]));
            self.passed = end;
        }
    }
}

/// A file with no name, still open in bwrap, which closes it to the command it runs.
fn in_memory() -> Result<File> {
    // SAFETY: a literal name; the descriptor is checked, and owned by nothing else.
    unsafe {
        match libc::memfd_create(c"skein-bwrap".as_ptr(), 0) {
            -1 => Err(Error::last_os_error()),
            fd => Ok(File::from_raw_fd(fd)),
        }
    }
}

fn whole(file: &mut File) -> Result<String> {
    let mut bytes = Vec::new();
    file.rewind()?;
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GONE: &str = "bwrap: Can't bind mount /oldroot/ on /newroot/: Unable to apply mount \
                        flags: remount \"/newroot/mnt/x\": Invalid argument";

    /// Run a stand-in bwrap that counts its runs and then does `body`, with `$n` the run it is and
    /// `$fd` the status descriptor. Answers how it ended and how many runs there were.
    fn stood_in(body: &str) -> (Ended, usize) {
        let dir = crate::testutil::tempdir();
        let (at, runs) = (dir.join("bwrap"), dir.join("runs"));
        let script = format!(
            "#!/bin/bash\n[ \"$1\" = --json-status-fd ] || exit 99\nfd=$2\n\
             echo run >> '{runs}'; n=$(wc -l < '{runs}')\ngone='{gone}'\n{body}\n",
            runs = runs.display(),
            gone = GONE.replace('\'', "'\\''"),
        );
        crate::testutil::write_executable(&at, &script);
        let ended = run_as(
            at.to_str().unwrap(),
            &["--".into(), "true".into()],
            &|_| {},
            &mut |_| {},
        )
        .unwrap();
        let ran = std::fs::read_to_string(&runs).unwrap().lines().count();
        assert_eq!(ended.tries, ran);
        (ended, ran)
    }

    /// **bwrap is run again for a mount that went away, a fixed number of times, and for nothing
    /// else** (SKEIN-2139).
    ///
    /// What makes it fail, one assertion each: no second run; no end to them; a match on "Invalid
    /// argument", or on "Unable to apply mount flags", alone; and a run repeated though its command
    /// ran, which `exit-code` says and stderr cannot be trusted to.
    #[test]
    fn a_mount_that_went_away_is_tried_again_and_nothing_else_is() {
        let (ended, runs) = stood_in("[ $n = 1 ] && { echo \"$gone\" >&2; exit 1; }; exit 0");
        assert!(ended.status.success() && ended.said.is_empty(), "{ended:?}");
        assert_eq!(runs, 2, "said once");

        let (ended, runs) = stood_in("echo \"$gone\" >&2; exit 1");
        assert!(ended.mount_went_away(), "{ended:?}");
        assert_eq!((runs, ended.code()), (TRIES, 1), "said always");

        for other in [
            "bwrap: Can't make overlay mount on /newroot/x with options lowerdir=/x: Invalid argument",
            "bwrap: Can't bind mount /oldroot/ on /newroot/: Unable to apply mount flags: remount \
             \"/newroot/mnt/x\": Operation not permitted",
            "bwrap: Can't find source path /x: No such file or directory",
        ] {
            let (ended, runs) = stood_in(&format!("echo \"{}\" >&2; exit 3", other.replace('"', "\\\"")));
            assert_eq!((runs, ended.code()), (1, 3), "{other}");
            assert_eq!(ended.said.trim_end(), other);
            assert!(!ended.mount_went_away());
        }

        let ran = "echo '{ \"exit-code\": 1 }' >&$fd; echo \"$gone\" >&2; exit 1";
        let (ended, runs) = stood_in(ran);
        assert!(ended.ran && !ended.mount_went_away(), "{ended:?}");
        assert_eq!(runs, 1, "its command had run");
    }

    /// **The real bwrap says `exit-code` of a command it ran and not of one it never reached**, which
    /// is what the rule above rests on.
    #[test]
    fn bwrap_says_whether_its_command_ran() {
        if !crate::testutil::bwrap_works() {
            return crate::testutil::skip("bwrap cannot make a namespace here");
        }
        let run = |words: &[&str]| {
            let args: Vec<String> = words.iter().map(|w| w.to_string()).collect();
            run(&args, &|_| {}, &mut |_| {}).unwrap()
        };
        let said = run(&[
            "--dev-bind",
            "/",
            "/",
            "--",
            "sh",
            "-c",
            "echo no >&2; exit 7",
        ]);
        assert_eq!(
            (said.ran, said.code(), said.said.as_str()),
            (true, 7, "no\n")
        );
        let never = run(&[
            "--dev-bind",
            "/",
            "/",
            "--bind",
            "/nosuch",
            "/x",
            "--",
            "true",
        ]);
        assert!(!never.ran && never.code() == 1, "{never:?}");
    }

    /// **What a run says is passed on while it runs, whatever holds its stderr open keeps nobody
    /// waiting, and no more is kept than there is room for** (SKEIN-2143).
    ///
    /// What makes it fail, one assertion each: stderr passed on only once the run has ended; the pipe
    /// read to its end, which the process left behind holds open; no bound on what is kept, or a
    /// pipe left full, which the writer waits on for ever.
    #[test]
    fn what_a_run_says_is_passed_on_as_it_is_said() {
        let dir = crate::testutil::tempdir();
        let (at, heard) = (dir.join("bwrap"), dir.join("heard"));
        // Ends only once its first line has been heard.
        crate::testutil::write_executable(
            &at,
            format!(
                "#!/bin/bash\necho early >&2\nfor i in $(seq 500); do [ -e '{heard}' ] && break; \
                 sleep 0.02; done\n[ -e '{heard}' ] || echo unheard >&2\n\
                 sleep 60 & echo $! > '{left}'\n\
                 head -c 400000 /dev/zero | tr '\\0' x >&2\nexit 0\n",
                heard = heard.display(),
                left = dir.join("left").display(),
            ),
        );
        let began = std::time::Instant::now();
        let mut passed = String::new();
        let ended = run_as(at.to_str().unwrap(), &[], &|_| {}, &mut |said| {
            passed.push_str(said);
            std::fs::write(&heard, "").unwrap();
        })
        .unwrap();
        let left = std::fs::read_to_string(dir.join("left")).unwrap();
        // SAFETY: the pid this test's own stand-in started and nobody has reaped.
        let still = unsafe { libc::kill(left.trim().parse().unwrap(), libc::SIGKILL) } == 0;
        assert!(ended.status.success() && still, "{ended:?}");
        assert!(passed.starts_with("early\nxxx"), "{}", &passed[..40]);
        assert!(
            began.elapsed() < std::time::Duration::from_secs(30),
            "the run was waited for past its end"
        );
        assert_eq!((ended.said.len(), passed.len()), (HEARD_MAX, HEARD_MAX));
    }
}

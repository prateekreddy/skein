//! Small, dependency-free helpers shared across skein: shell quoting, atomic writes, bounded
//! subprocess capture, and string trimming.
//!
//! Nothing here knows what a box is. If a helper needs to know, it belongs in the module that
//! owns that concept — this one stays safe to call from anywhere.
//!
//! `valid_name` is the one that looks like an exception and is not: what it enforces is that a
//! string is safe to join onto a path, and every caller happens to be passing a box name. It lives
//! here so the check is available to code that must not depend on the registry to make it.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// The marker that says this process is a test run, and the reason it is an environment variable.
///
/// `cfg!(test)` is **false inside this library when it is linked into a `tests/*.rs` integration
/// binary** — the library is compiled once, without `--cfg test`, and every integration binary
/// links that build. So a `cfg!(test)` guard is absent from exactly the suites that drive the most
/// fleet machinery. (`fleet::fleet_disk_usage`'s `if cfg!(test)` already has that asymmetry, and
/// its cache is therefore live under every `tests/*.rs`.)
///
/// `.cargo/config.toml` sets it in the `[env]` table, so a plain `cargo test` in this tree carries
/// it with nothing to remember — which is the point, since the failure this guards was a `cargo
/// test` run by somebody who had not been told to export anything. `tests/harness.rs` asserts it
/// arrives in an integration binary, where `cfg!(test)` cannot.
///
/// It lives here rather than in `config`, where it was written, because [`fleet_root`] below needs
/// it and `config` is the module that depends on this one. The alternative was a second copy of
/// `cfg!(test) || env::var_os(..)` in this file, and the second implementation of a rule is the one
/// that goes wrong — so the predicate moved down to the module both guards can reach, and `config`
/// now reads it along the edge it already had (SKEIN-690).
pub const TEST_MARKER: &str = "SKEIN_TEST";

/// Is this a test process? [`TEST_MARKER`], or `cfg!(test)` for the crate's own unit tests, which
/// have it whether or not cargo was invoked from this tree.
pub fn in_test() -> bool {
    cfg!(test) || env::var_os(TEST_MARKER).is_some_and(|v| !v.is_empty())
}

/// Where a fleet lives when `$SKEIN_FLEET_ROOT` does not say: the shipped default, and on any
/// machine running skein the owner's LIVE fleet.
///
/// A constant, so a test that asserts the default's literal — the `.skein/private` that
/// box-session.sh's `--tmpfs` covers, the `-boxes-…` transcript slug, the root bootstrap.sh's kit
/// heredoc carries — compares against this without putting it in the environment. **Putting it in
/// the environment is refused in a test** ([`fleet_root`] below): that is the one rule for every
/// such site (SKEIN-676, SKEIN-789), and `docs/decisions/tests-never-reach-a-live-fleet.md` says
/// why it is a refusal rather than a comment.
pub const DEFAULT_FLEET_ROOT: &str = "/boxes";

/// Does `root` name the same directory as `default`?
///
/// By path components, so `/boxes/`, `//boxes` and `/boxes/.` are all the default; and by the
/// resolved path when both exist, so a symlink to the live fleet is the live fleet. `default` is a
/// parameter only so the symlink arm can be proved against a fixture on a machine with no `/boxes`.
fn names_the_fleet_root(root: &str, default: &Path) -> bool {
    if Path::new(root).components().eq(default.components()) {
        return true;
    }
    match (fs::canonicalize(root), fs::canonicalize(default)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The fleet root: `$SKEIN_FLEET_ROOT`, or [`DEFAULT_FLEET_ROOT`] — and **a test that has not
/// pinned it, or has pinned it AT the default, is refused rather than answered**, exactly as [`crate::config::skein_home`] refuses an unpinned
/// `$SKEIN_HOME` (SKEIN-626).
///
/// One definition, because there were two — this one and a byte-identical copy in `place`, which
/// derived the in-sandbox agent's socket from it — and two copies of a default is two places for it
/// to stop agreeing. `place` cannot reach `fleet`, which is why the shared one lives here.
///
/// **This doc used to argue the guard did not belong here**, on the ground that ~29 tests read the
/// root only to build a string they never act on and a panic would fail all of them for a hazard
/// none of them has. That premise did not survive being measured. The readers that never act on the
/// string are cheap to pin — `src/fleet/` alone already pins the variable in dozens of places — while
/// the ones that do act on it were found by damage, one at a time, six times: five tests installed
/// uncommitted code onto the owner's live fleet (SKEIN-530), `tests/server.rs` spawned a real
/// `skein-server` whose `main` runs `heal_fleet` against whatever root it resolves (SKEIN-685), and
/// `health::tests::a_missing_tool_is_one_fault_and_not_five` passed or failed on how full the real
/// machine's disk was, while its message accused the code (SKEIN-690). A pin that is merely
/// recommended is a pin that is sometimes missing, and the missing one is invisible: it matches no
/// grep, because the defect is the absence.
///
/// The refusal names both variables for the same reason `skein_home`'s does — a test that resolves
/// a fleet path usually needs the home as well, and being told about one variable at a time costs
/// two runs.
///
/// **Pinning the default is refused too** (SKEIN-676, SKEIN-789). Eleven unit tests, when this was
/// written, set `$SKEIN_FLEET_ROOT` to `/boxes` so they could assert the strings production builds
/// on a real fleet. None of them opened a path, and the only thing that kept it so was a comment saying
/// "nothing here opens a path" — so the ninth, copied from them, could stat or write the live fleet
/// and nothing would object. The rule chosen was the one that makes that impossible rather than
/// commented on: every fleet path skein opens is derived from this function, so refusing the
/// default HERE refuses it before any path-opening call can be reached, in this process and in any
/// `skein` or `skein-server` it spawns (they inherit `$SKEIN_TEST`). A marker that path-opening
/// calls checked was the alternative, and it is only as good as the list of calls that check it —
/// the defect would again be an absence. A test that wants the default's literal compares against
/// [`DEFAULT_FLEET_ROOT`]; everything else points at a fixture.
pub fn fleet_root() -> String {
    if let Some(root) = env::var("SKEIN_FLEET_ROOT").ok().filter(|v| !v.is_empty()) {
        assert!(
            !(in_test() && names_the_fleet_root(&root, Path::new(DEFAULT_FLEET_ROOT))),
            "$SKEIN_FLEET_ROOT is pinned at {root} in a test process (${TEST_MARKER}), which is \
             the shipped default and, on any machine running skein, the owner's LIVE fleet. A test \
             that resolves fleet paths there is one call away from reading or writing real boxes \
             (SKEIN-676, SKEIN-789). Pin it at this test's own temp directory, and compare against \
             `util::DEFAULT_FLEET_ROOT` where the default's literal is what is under test."
        );
        return root;
    }
    assert!(
        !in_test(),
        "$SKEIN_FLEET_ROOT is unset in a test process (${TEST_MARKER}). Refusing to fall back to \
         /boxes: on any machine running skein that is the owner's LIVE fleet, and a test that \
         resolves a fleet path there reads real boxes' state and disks — or writes to them, which \
         five tests did (SKEIN-530, SKEIN-685, SKEIN-690). Set $SKEIN_FLEET_ROOT to this test's \
         own temp directory — and $SKEIN_HOME with it, since anything resolving a fleet path \
         almost certainly resolves a home too."
    );
    DEFAULT_FLEET_ROOT.to_string()
}

/// Where the kernel's cgroup v2 file system is mounted: the root every cgroup path skein reads,
/// writes or puts in a script is built on — the boxes' `skein/<box>`, the containers' cgroups
/// beside them, a granted job's, and the pressure counters.
pub const DEFAULT_CGROUP_ROOT: &str = "/sys/fs/cgroup";

/// The cgroup root: [`DEFAULT_CGROUP_ROOT`] — and **in a test process, the fixture
/// `$SKEIN_TEST_CGROUP_ROOT` names, or a refusal** (SKEIN-1840), the rule [`fleet_root`] holds for
/// the fleet and `fleet::docker_program` for the docker daemon.
///
/// The cgroup tree is not under `$SKEIN_FLEET_ROOT`: it is the kernel's, one per machine, so
/// pinning the fleet root does nothing to keep a test off it. And a test reached it. A test
/// `skein-server`'s unowned pass (`fleet::reconcile_unowned`) read the machine's real
/// `/sys/fs/cgroup/skein` against the test fleet's empty box list, so every real box's empty cgroup
/// read as a gone box's and was handed to `sudo -n rmdir`. Only a `sudo` that refused kept that
/// from acting on the live fleet. The stop and destroy scripts a test server runs write
/// `cgroup.kill` under the box's name, and test boxes are given names real ones have.
///
/// So every cgroup path skein builds starts here. A test names a scratch tree, or a path where
/// nothing is (`/nonexistent/cgroup`) when cgroups are not what it asserts; one that names nothing
/// is refused before a path exists to act on. A pin AT the real mount is refused too, by the same
/// comparison [`fleet_root`] makes, so a test cannot satisfy the guard by naming what it guards.
///
/// **Outside a test the variable is not read at all.** It is a test seam: honouring it in
/// production would hand whoever sets the server's environment a way to point `cgroup.kill`
/// somewhere else.
pub fn cgroup_root() -> String {
    if !in_test() {
        return DEFAULT_CGROUP_ROOT.to_string();
    }
    match env::var("SKEIN_TEST_CGROUP_ROOT")
        .ok()
        .filter(|v| !v.is_empty())
    {
        Some(root) if names_the_fleet_root(&root, Path::new(DEFAULT_CGROUP_ROOT)) => panic!(
            "$SKEIN_TEST_CGROUP_ROOT is pinned at {root} in a test process (${TEST_MARKER}), which \
             is this machine's real cgroup mount: on a machine running skein, the live boxes' \
             cgroups are under it (SKEIN-1840). Pin it at this test's own scratch tree."
        ),
        Some(root) => root,
        None => panic!(
            "$SKEIN_TEST_CGROUP_ROOT is unset in a test process (${TEST_MARKER}). Refusing to use \
             {DEFAULT_CGROUP_ROOT}: on a machine running skein the live boxes' cgroups are under \
             it, and a test server's unowned pass offered every one of them to `rmdir` \
             (SKEIN-1840). Pin $SKEIN_TEST_CGROUP_ROOT to a scratch tree this test made, or to a \
             path where nothing is (`/nonexistent/cgroup`) if cgroups are not what is being \
             asserted."
        ),
    }
}

/// How long [`read_settled`] waits before it believes a file is missing.
pub(crate) const SETTLE: Duration = Duration::from_millis(2);

/// A file's text, read again once if it was missing.
///
/// On the virtiofs mount that holds skein's home and the stores, a file another process is
/// replacing by rename (as [`write_atomic`] does) can briefly fail to open with "not found":
/// spike 6 measured 5 in 24,653 opens, and content never tore (SKEIN-1552). A reader that takes
/// that miss as "nobody wrote it" acts on an empty answer: the token refresher read no grants and
/// deleted a box's push tokens. A file that is really absent costs one more look, [`SETTLE`] later.
///
/// Once: it is not waited for again while nothing has been made, replaced or removed in its
/// directory ([`GONE`]). A file being replaced was made after that look, which moved the
/// directory's stamp. Settings nobody has saved are asked for four times for each row of the board,
/// and waiting each time made one reading of it 219 ms where it is 8 (SKEIN-2146).
///
/// What is remembered only ever saves the wait: the file is opened first each time, so one that has
/// appeared is read at the next look whatever its directory's stamp says. A replacement the stamp
/// does not show, on a filesystem that keeps whole seconds or made from the other side of a mount
/// that has not passed the new stamp on yet, can be missed for the moment it takes, as any was
/// before there was a wait, and the look after that reads it.
pub fn read_settled(path: &Path) -> std::io::Result<String> {
    read_settled_with(path, || std::thread::sleep(SETTLE))
}

/// The files [`read_settled`] has found missing on its second look, each with its directory's stamp
/// from before that look.
static GONE: std::sync::Mutex<std::collections::BTreeMap<PathBuf, std::time::SystemTime>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// How old a directory's stamp must be to tell a later change from the one it is of: the kernel
/// stamps with the time of its last timer tick, so two changes within one have the same.
const STAMPS_APART: Duration = Duration::from_millis(50);

fn read_settled_with(path: &Path, between: impl FnOnce()) -> std::io::Result<String> {
    let missing = |read: &std::io::Result<String>| matches!(read, Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    let first = fs::read_to_string(path);
    if !missing(&first) {
        return first;
    }
    let stamp = path
        .parent()
        .and_then(|dir| fs::metadata(dir).ok()?.modified().ok());
    let gone = || GONE.lock().unwrap_or_else(|e| e.into_inner());
    if stamp.is_some() && gone().get(path) == stamp.as_ref() {
        return first;
    }
    let tells = stamp.filter(|at| at.elapsed().is_ok_and(|age| age > STAMPS_APART));
    between();
    let second = fs::read_to_string(path);
    match tells {
        Some(stamp) if missing(&second) => gone().insert(path.to_path_buf(), stamp),
        _ => gone().remove(path),
    };
    second
}

/// A JSON file's contents, with "not there" and "there and unreadable" kept apart.
///
/// The generic form of `repos::read_repos_or_why` and `tracking::read_connections`, and the one
/// distinction `fs::read_to_string(..).ok().and_then(|t| serde_json::from_str(&t).ok())` destroys:
/// it answers `None` to both, and a caller that then writes what it was handed replaces a file it
/// merely could not parse with a default nobody chose.
///
/// - `Ok(None)` — nobody has written this file yet. An empty opinion, and the one case where
///   `T::default()` is the truth.
/// - `Ok(Some(value))` — it is there and it parses.
/// - `Err(why)` — it is there and it could not be read: a read error, a parse error, or the
///   zero-length file a crash between [`write_atomic`]'s write and its rename used to leave behind.
///   Every entry somebody put in it is still on disk, and `why` names the file so the person told
///   about it can go and look.
pub fn read_json_or_why<T>(path: &Path) -> Result<Option<T>, String>
where
    T: serde::de::DeserializeOwned,
{
    let text = match read_settled(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("reading {}: {e}", path.display())),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| format!("parsing {}: {e}", path.display()))
}

/// A file's bytes, with "not there" and "there and unreadable" kept apart, as [`read_json_or_why`]
/// keeps them for JSON: `Ok(None)` for a file that is missing or empty, `Err` for one whose read
/// failed. For a key or certificate made once, where making another over one that merely could not
/// be read loses whatever trusts the first.
pub fn read_bytes_or_why(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes).filter(|b| !b.is_empty())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("reading {}: {e}", path.display())),
    }
}

/// Load a local `.env` (searched from the cwd upward) so the registry/repo paths and `*_CMD`
/// templates needn't be passed on every invocation. Variables already set in the real
/// environment win — dotenv never overrides — so a command-line `VAR=… skein …` still takes
/// precedence. A missing file is fine and silent; a *malformed* file is reported on stderr
/// rather than silently dropping every line after the bad one (which once made a quoting slip
/// look like a "command not found"). The binaries call this once at startup.
pub fn load_dotenv() {
    match dotenvy::dotenv() {
        Ok(_) => {}
        Err(e) if e.not_found() => {}
        Err(e) => eprintln!("skein: ignoring malformed .env — {e}"),
    }
}

/// Eight bytes nobody outside this process can predict: from `/dev/urandom`, or failing that the
/// clock's nanoseconds and the stack address mixed together — a weaker answer that still is not a
/// counter starting at 0.
pub(crate) fn unguessable() -> u64 {
    use std::io::Read;
    let mut b = [0u8; 8];
    if fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .is_ok()
    {
        return u64::from_ne_bytes(b);
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    nanos ^ (&b as *const _ as u64).rotate_left(32)
}

/// Write `bytes` to `path` atomically: a temp file in the same dir, then rename (POSIX-atomic),
/// so a concurrent reader sees either the old or the new whole file, never a truncated one. `dir`
/// must be `path`'s parent (same filesystem) for the rename to be atomic.
///
/// **Atomic against a crash too**: the bytes reach the disk before the rename. A rename journalled
/// while the data is still in the page cache can leave the renamed file present and zero-length
/// after a power loss or a hard kill on ext4, and every caller here parses JSON, so an empty file
/// reads as unparseable (SKEIN-347). Running the function cannot show that order,
/// so no test holds it.
///
/// The directory flush after the rename is best-effort. Without it the rename itself can be lost,
/// and the file that comes back is the whole OLD one — a write that did not happen, never a corrupt
/// one — so a filesystem that refuses to fsync a directory must not fail every write skein makes.
pub(crate) fn write_atomic(path: &Path, dir: &Path, bytes: &[u8]) -> Result<(), String> {
    placed(path, dir, bytes, true).map(|_| ())
}

/// Where FNV-1a starts.
pub(crate) const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a of `bytes`, going on from `h` ([`FNV_OFFSET`] to start). For a hash that is stored: it is
/// the same in every build, which `DefaultHasher` does not promise.
pub(crate) fn fnv1a_bytes(h: u64, bytes: &[u8]) -> u64 {
    let step = |h: u64, b: &u8| (h ^ *b as u64).wrapping_mul(0x0000_0100_0000_01b3);
    bytes.iter().fold(h, step)
}

/// [`write_atomic`] that **never replaces anything**: the first writer of `path` wins, and every
/// later one is told so with `Ok(false)` and leaves the file as the first wrote it (SKEIN-1564).
///
/// This is how an owner's decision is committed. A read of "nobody has answered" followed by a
/// rename was two steps, and two answers that both read before either renamed both counted, the
/// second written over the first. Here the commit is one step the kernel decides:
/// `renameat2(RENAME_NOREPLACE)`, which refuses an existing name, so of two answers exactly one
/// lands whatever the timing. The whole file is still written and flushed before it gets its name,
/// so a reader never sees half an answer. A filesystem without `RENAME_NOREPLACE` gets `link(2)`,
/// which refuses an existing name too.
pub(crate) fn write_once(path: &Path, dir: &Path, bytes: &[u8]) -> Result<bool, String> {
    placed(path, dir, bytes, false)
}

/// Move the temporary `from` to `to` unless something is already called `to`: `Ok(false)` then,
/// with `from` left for the caller to remove.
fn rename_once(from: &Path, to: &Path) -> std::io::Result<bool> {
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| {
        std::ffi::CString::new(p.as_os_str().as_bytes())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))
    };
    let (f, t) = (c(from)?, c(to)?);
    // SAFETY: both are valid NUL-terminated paths for the duration of the call.
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            f.as_ptr(),
            libc::AT_FDCWD,
            t.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc == 0 {
        return Ok(true);
    }
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EEXIST) => Ok(false),
        Some(libc::EINVAL) | Some(libc::ENOSYS) => match fs::hard_link(from, to) {
            Ok(()) => {
                let _ = fs::remove_file(from);
                Ok(true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        },
        _ => Err(e),
    }
}

/// The write [`write_atomic`] and [`write_once`] share; `replace` says whether it may replace a
/// file. `Ok(false)` only from [`write_once`], when `path` was already there.
fn placed(path: &Path, dir: &Path, bytes: &[u8], replace: bool) -> Result<bool, String> {
    placed_by(path, dir, bytes, replace, temp_name)
}

/// The name of a new temporary: pid + per-call counter, because a pid-only name let two threads of
/// the same process writing into the same dir clobber each other's temp mid-write and rename the
/// wrong bytes into place, and eight random bytes ([`placed_by`] says what for).
fn temp_name() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!(
        ".skein.tmp.{}.{n}.{:016x}",
        std::process::id(),
        unguessable()
    )
}

/// [`placed`], with each temporary named by `name`.
fn placed_by(
    path: &Path,
    dir: &Path,
    bytes: &[u8],
    replace: bool,
    mut name: impl FnMut() -> String,
) -> Result<bool, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    // **The temporary is a NEW file, never an existing one** (SKEIN-1320). Several callers write
    // into a directory a box can write (see that item's audit), and `File::create` on a guessable
    // name followed whatever link a box had put there, truncating and writing the file it named.
    // `create_new` refuses any existing name — a link included, which `O_NOFOLLOW` makes certain —
    // so a planted name costs a retry and never a write; and eight random bytes in the name make
    // the next one unguessable, so a box cannot plant them all. The mode is `File::create`'s own
    // (0666 less the umask): boxes read many of these files as another uid.
    let mut opened = None;
    for _ in 0..16 {
        let tmp = dir.join(name());
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)
        {
            Ok(f) => {
                opened = Some((f, tmp));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("writing temp: {e}")),
        }
    }
    let Some((mut f, tmp)) = opened else {
        return Err(format!(
            "writing temp: no free temporary name in {}",
            dir.display()
        ));
    };
    // The temp is removed on every failure below, not only on a failed rename: a half-written temp
    // left behind is a file nothing will ever rename into place and nothing will ever clean up.
    let flushed = (|| -> std::io::Result<()> {
        f.write_all(bytes)?;
        f.sync_all()
    })();
    drop(f);
    if let Err(e) = flushed {
        let _ = fs::remove_file(&tmp);
        return Err(format!("writing temp: {e}"));
    }
    let moved = match replace {
        true => fs::rename(&tmp, path).map(|()| true),
        false => rename_once(&tmp, path),
    };
    let moved = moved.map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("renaming into place: {e}")
    })?;
    if !moved {
        let _ = fs::remove_file(&tmp);
        return Ok(false);
    }
    let _ = fs::File::open(dir).and_then(|d| d.sync_all());
    Ok(true)
}

/// Run a command with a hard wall-clock bound: kill + reap on expiry, `None` on timeout/spawn
/// failure. Pipes are drained on their own threads so a chatty child can't fill the pipe buffer
/// and deadlock against the polling loop. Dependency-free; callers are all off the async runtime
/// (blocking pool / CLI).
///
/// Most callers only need "did it work", which is why this stays an `Option`. When the difference
/// between *not there* and *too slow* is the whole answer, ask [`output_with_timeout_why`].
pub(crate) fn output_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
) -> Option<std::process::Output> {
    output_with_timeout_why(cmd, timeout).ok()
}

/// The same run, saying which way it failed.
///
/// The two failures this separates are indistinguishable in an `Option` and want opposite responses
/// from a person: a binary that is not on **this process's** PATH is a launcher problem, and one
/// that ran out of time is a sick daemon. Collapsing them cost a real debugging session — `sbx ls`
/// worked in a terminal while the server said the fleet had not answered, and nothing skein printed
/// could tell those apart, because a server started from a desktop session or a unit file does not
/// have the PATH the shell that started it by hand does.
///
/// So the PATH is *in* the message. It is the fact that settles it, and the one thing the person
/// reading the message cannot look up afterwards — by the time they check, they are checking their
/// shell's PATH, which is the one that works.
pub(crate) fn output_with_timeout_why(
    cmd: &mut Command,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    output_or_what_it_said(cmd, timeout).map_err(|gave_up| gave_up.why)
}

/// The same run, whose failure also has what the command had said on stderr by then: of one that ran
/// out of time, that is what says where it was.
pub(crate) fn output_or_what_it_said(
    cmd: &mut Command,
    timeout: Duration,
) -> Result<std::process::Output, GaveUp> {
    run_bounded(cmd, None, Limit::Whole(timeout), None)
}

/// The same run, handing each line of the child's **stderr** to `line` as it arrives rather than
/// only at the end (SKEIN-409).
///
/// For a script that runs for minutes while a person watches: the lines are what it says it is
/// doing, and a caller that only sees them once the script has finished has nothing to show in the
/// meantime. `line` is called on this thread, from the loop that waits for the child, so it need not
/// be `Send`; every line is still in the returned `stderr`, so a failure's reason is unchanged.
pub(crate) fn output_with_timeout_watched(
    cmd: &mut Command,
    timeout: Duration,
    line: &mut dyn FnMut(&str),
) -> Result<std::process::Output, GaveUp> {
    run_bounded(cmd, None, Limit::Whole(timeout), Some(line))
}

/// The same run, with `feed` written to the child's stdin and the pipe then closed.
///
/// **This is how a payload too big for `execve` reaches a program** (SKEIN-684). Linux caps a
/// *single* argv element at `MAX_ARG_STRLEN` — 32 pages, independent of the much larger `ARG_MAX`
/// total: 524,288 bytes on a 16 KiB-page machine and 131,072 on a 4 KiB-page one, measured here by
/// spawning `/bin/true` with one argument of each length (524,287 ran, 524,288 was `E2BIG`, the
/// cap counting the terminating NUL, so the boundary is 32 pages exactly). Past
/// it the spawn fails before the program is reached, and it fails as "could not start", which is a
/// sentence about the binary rather than about the size. A pipe has no such ceiling.
///
/// It is also what keeps the payload out of `ps`: argv is `/proc/<pid>/cmdline`, readable by
/// anything that can see the process for as long as it runs, and stdin is not. SKEIN-516's rule —
/// no secret on argv or in a URL — was written about credentials, and a diff of a private
/// repository is the same class of thing.
///
/// **The write is on its own thread**, for the reason the two reads are: the child can fill the
/// stdout pipe while this side is still filling its stdin, and both sides blocking on a full pipe
/// is a deadlock neither timeout can see, because the child is alive and so is skein. A write that
/// ends in `EPIPE` — the child exited, or was killed on the timeout — is not an error here: what
/// the child did with what it was given is the caller's answer, and it is already in the exit code
/// and the two streams.
pub(crate) fn output_with_timeout_fed(
    cmd: &mut Command,
    feed: Vec<u8>,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    run_bounded(cmd, Some(feed), Limit::Whole(timeout), None).map_err(|gave_up| gave_up.why)
}

/// The same run for a command that says on **stderr** how far it is, with no bound on how long it
/// takes: it is killed once it has said nothing for `quiet` (SKEIN-2075). For work whose length is
/// the size of what it was given, where any total is too short for somebody's.
pub(crate) fn output_while_heard(
    cmd: &mut Command,
    quiet: Duration,
) -> Result<std::process::Output, String> {
    run_bounded(cmd, None, Limit::Quiet(quiet), None).map_err(|gave_up| gave_up.why)
}

/// Why a command has no answer, and what it had said on stderr by then: nothing, for one that did not
/// run.
#[derive(Debug)]
pub(crate) struct GaveUp {
    pub why: String,
    pub said: Vec<u8>,
    /// It ran, and was ended for the time it took.
    pub late: bool,
}

impl From<String> for GaveUp {
    fn from(why: String) -> GaveUp {
        let (said, late) = (Vec::new(), false);
        GaveUp { why, said, late }
    }
}

thread_local! {
    /// What [`ended_when`] was given, while it runs on this thread.
    static WANTED_NO_MORE: std::cell::RefCell<Option<Box<dyn Fn() -> bool>>> =
        const { std::cell::RefCell::new(None) };
}

/// How often a running command's [`ended_when`] is asked.
const WANTED_EVERY: Duration = Duration::from_millis(100);

/// Run `run`, whose commands are ended, each with what it started, once `no_more` says they are not
/// wanted (SKEIN-2066). **The commands of this thread alone**: what `run` leaves to another thread,
/// which others may be waiting on too, goes on.
pub(crate) fn ended_when<T>(no_more: impl Fn() -> bool + 'static, run: impl FnOnce() -> T) -> T {
    struct PutBack(Option<Box<dyn Fn() -> bool>>);
    impl Drop for PutBack {
        fn drop(&mut self) {
            WANTED_NO_MORE.set(self.0.take());
        }
    }
    let _was = PutBack(WANTED_NO_MORE.replace(Some(Box::new(no_more))));
    run()
}

fn wanted_no_more() -> bool {
    WANTED_NO_MORE.with_borrow(|no_more| no_more.as_ref().is_some_and(|no_more| no_more()))
}

/// When [`run_bounded`] gives a command up.
#[derive(Clone, Copy)]
enum Limit {
    /// This long after it started.
    Whole(Duration),
    /// This long after it last wrote to stderr, or started.
    Quiet(Duration),
}

/// The body both of the above share: spawn, drain, wait, kill on expiry.
///
/// `feed` decides what the child's stdin is — `None` is `/dev/null`, which is what every caller
/// but the model call wants, and `Some` is a pipe carrying exactly those bytes and then EOF.
/// `watch`, when given, is handed each stderr line as the drain reads it
/// ([`output_with_timeout_watched`]).
fn run_bounded(
    cmd: &mut Command,
    feed: Option<Vec<u8>>,
    limit: Limit,
    mut watch: Option<&mut dyn FnMut(&str)>,
) -> Result<std::process::Output, GaveUp> {
    use std::io::Write as _;
    use std::os::unix::process::CommandExt as _;
    use std::process::Stdio;
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(match feed {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        // Its own process group, which is what lets the four kills below end the WORK rather than
        // whichever process this side happens to hold a handle on. Nothing here runs a leaf
        // program — `sbx`, `curl` and a model CLI all start work of their own — and killing the
        // recorded pid left that work with `ppid` 1 and nothing that would reap it (SKEIN-912).
        // It has to be a NEW group: the child would otherwise inherit skein's, and a negative kill
        // against that is skein killing itself.
        //
        // **The cost this used to state is now paid rather than taken.** A child in its own group
        // no longer shares the terminal's foreground group, so the terminal's Ctrl-C reaches skein
        // and not the command — where before it reached both. That was written down here as a
        // trade accepted, on the grounds that a Ctrl-C leaves "a healthy short-lived command in
        // front of the person who typed it". It did not describe the call this path was written
        // for, a model call that ran for tens of seconds (gone since SKEIN-1802), and it does not
        // describe a long sandbox script either. So the group is registered below and a `SIGINT` handler forwards to it, and a
        // Ctrl-C now ends this group as surely as a deadline does — see [`forward_interrupts`],
        // which also says what is still left running by a `SIGKILL` at skein.
        .process_group(0)
        .spawn()
        .map_err(|e| GaveUp::from(spawn_failure(cmd, &e)))?;
    // Registered before this side can block on anything, so a Ctrl-C arriving between the spawn
    // and the first `try_wait` finds the group rather than an empty table.
    let forwarding = forwarding(child.id() as libc::pid_t);
    let (Some(out_pipe), Some(err_pipe)) = (child.stdout.take(), child.stderr.take()) else {
        end_group(&mut child);
        return Err(format!("{} started without pipes", program_of(cmd)).into());
    };
    if let Some(bytes) = feed {
        let Some(mut in_pipe) = child.stdin.take() else {
            end_group(&mut child);
            return Err(format!("{} started without a stdin pipe", program_of(cmd)).into());
        };
        let fed = start_thread(move || {
            let _ = in_pipe.write_all(&bytes);
            let _ = in_pipe.flush();
            // Dropped here rather than at the end of the closure only for emphasis: the child is
            // waiting for EOF, and EOF is this handle closing.
            drop(in_pipe);
        });
        if let Err(e) = fed {
            end_group(&mut child);
            return Err(no_thread(cmd, &e).into());
        }
    }
    // Line by line as well when somebody is watching: each line goes down the channel as it is read,
    // and the loop below hands it on.
    let (lines_tx, lines) = std::sync::mpsc::channel::<String>();
    let watched = watch.is_some();
    let start = std::time::Instant::now();
    // When stderr last said anything, in milliseconds since `start`. By what arrives and not by the
    // line: a command redraws its progress on one line.
    let heard = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let hears = heard.clone();
    let kept = || std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let (stdout, stderr) = (kept(), kept());
    let (keep_out, keep_err) = (stdout.clone(), stderr.clone());
    let keep = |kept: &std::sync::Mutex<Vec<u8>>, piece: &[u8]| {
        kept.lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(piece)
    };
    let drain = crate::drain::Drain::default();
    let mut cut = crate::drain::Lines::default();
    let read = drain
        .read(out_pipe, move |piece| keep(&keep_out, piece), start_thread)
        .and_then(|()| {
            let each = move |piece: &[u8]| {
                let now = start.elapsed().as_millis() as u64;
                hears.store(now, std::sync::atomic::Ordering::Relaxed);
                keep(&keep_err, piece);
                if watched {
                    cut.take(piece, |line| {
                        let line = String::from_utf8_lossy(line).trim_end().to_string();
                        let _ = lines_tx.send(line);
                    });
                }
            };
            drain.read(err_pipe, each, start_thread)
        });
    if let Err(e) = read {
        end_group(&mut child);
        return Err(no_thread(cmd, &e).into());
    }
    // Why it is given up now, if it is: `more` past what the caller allowed.
    let over = |more: Duration| match limit {
        Limit::Whole(timeout) => (start.elapsed() >= timeout + more)
            .then(|| format!("did not finish within {}", budget(timeout))),
        Limit::Quiet(quiet) => {
            let last = heard.load(std::sync::atomic::Ordering::Relaxed);
            (start.elapsed() >= Duration::from_millis(last) + quiet + more)
                .then(|| format!("made no progress for {}", budget(quiet)))
        }
    };
    let read = |kept: &std::sync::Mutex<Vec<u8>>| {
        std::mem::take(&mut *kept.lock().unwrap_or_else(|e| e.into_inner()))
    };
    let mut interrupted_at: Option<std::time::Instant> = None;
    let mut wanted_at = start;
    let status = loop {
        // The interrupt arm is checked first and deliberately does NOT call `try_wait`: the child's
        // pid is the name of the group still to be ended, and reaping the child frees that name.
        // The handler has already sent this group a `SIGINT`; [`INTERRUPT_GRACE`] is what it gets
        // to act on it before the group is ended outright.
        if interrupted_at.is_none() && INTERRUPTED.load(std::sync::atomic::Ordering::SeqCst) {
            interrupted_at = Some(std::time::Instant::now());
        }
        if let Some(since) = interrupted_at {
            if since.elapsed() >= INTERRUPT_GRACE {
                end_group(&mut child);
                // The caller will not see this: dropping `forwarding` on the way out finishes the
                // interrupt and skein exits as a process killed by `SIGINT`. It is written anyway,
                // because a message that exists only when somebody changes that is a message
                // nobody will write on the day they do.
                return Err(format!("{} was interrupted", program_of(cmd)).into());
            }
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        if let Some(see) = watch.as_mut() {
            for said in lines.try_iter() {
                see(&said);
            }
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if wanted_at.elapsed() >= WANTED_EVERY {
                    wanted_at = std::time::Instant::now();
                    if wanted_no_more() {
                        end_group(&mut child);
                        return Err(format!("{} was stopped", program_of(cmd)).into());
                    }
                }
                if let Some(over) = over(Duration::ZERO) {
                    end_group(&mut child);
                    // What it wrote before that is in its pipe, unless something it left behind goes
                    // on writing, which is waited for no longer than this.
                    let until = std::time::Instant::now() + Duration::from_millis(500);
                    drain.finish(|| until.checked_duration_since(std::time::Instant::now()));
                    return Err(GaveUp {
                        why: format!("{} {over} and was killed", program_of(cmd)),
                        said: read(&stderr),
                        late: true,
                    });
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                end_group(&mut child);
                return Err(format!("waiting for {}: {e}", program_of(cmd)).into());
            }
        }
    };
    // Dropped here rather than at the end of the scope: between the reap inside `try_wait` above
    // and this line the table still names a pid the kernel may now reuse, and the wait below is
    // not instant. See [`FORWARD_TO`].
    drop(forwarding);
    // The command has answered, and everything it wrote is in its pipes. What it left behind may
    // hold them open, and is waited for no longer than the command itself would have been: past that,
    // what was read is the answer (SKEIN-2120). It is not killed: its group's leader is reaped, so
    // the group's number may be another's by now.
    drain.finish(|| match over(crate::drain::DRAIN) {
        Some(_) => None,
        None => Some(Duration::from_millis(50)),
    });
    if let Some(see) = watch.as_mut() {
        for said in lines.try_iter() {
            see(&said);
        }
    }
    Ok(std::process::Output {
        status,
        stdout: read(&stdout),
        stderr: read(&stderr),
    })
}

/// `starttime` — field 22 of `/proc/<pid>/stat`, counted from after the final `)`.
///
/// Split on the last `)` rather than the first, and on `)` rather than on whitespace, because a
/// process's `comm` is arbitrary bytes in parens: a box named `foo bar)baz` would break every
/// simpler parse, and the failure would be a box reported dead while it ran.
pub(crate) fn parse_proc_starttime(stat: &str) -> Option<u64> {
    let after = stat.rsplit_once(')')?.1;
    // Field 22 overall is field 20 of what follows the comm — the probe's `cut -d' ' -f20`.
    after.split_whitespace().nth(19)?.parse().ok()
}

/// Which process `pid` is now: the boot it runs in and when in that boot it started, which no other
/// process has, where the pid alone is given out again. `None` when there is no such process.
pub(crate) fn process_now(pid: u64) -> Option<(String, u64)> {
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    Some((boot.trim().to_string(), parse_proc_starttime(&stat)?))
}

/// Whether the process `who` names ([`process_now`]) still runs. One that ended and nobody reaped
/// does not.
pub fn still_runs(who: &(u32, String, u64)) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", who.0)).unwrap_or_default();
    let ended = stat
        .rsplit_once(')')
        .is_none_or(|(_, rest)| rest.trim_start().starts_with('Z'));
    !ended && process_now(who.0.into()) == Some((who.1.clone(), who.2))
}

/// End the whole process group `child` leads, and reap `child`.
///
/// **Only sound for a child spawned with `process_group(0)`**, as everything in [`run_bounded`] is.
/// Its pgid is then its own pid, and an UNREAPED child's pid cannot be recycled — so the group
/// named here cannot have become somebody else's between the `try_wait` that said "still running"
/// and this line. Against a child that inherited the caller's group, this same call would signal
/// the caller: `skein` killing `skein`.
///
/// `SIGKILL` rather than `SIGTERM`: every caller reaches this having already decided the command is
/// not going to finish, so asking politely first is a second wait with nothing behind it.
///
/// **What still escapes, deliberately.** A process that moves ITSELF out of the group after exec —
/// `setsid`, or a daemon that double-forks — is no longer in the group and does not get the signal.
/// That is not a hole to plug: such a process is started that way *in order to* outlive the
/// command that starts it, and an act is allowed to leave a daemon behind. Catching those as well needs a cgroup or a pid namespace, which is a
/// sandbox rather than a timeout.
pub fn end_group(child: &mut std::process::Child) {
    let group = child.id() as libc::pid_t;
    // SAFETY: `kill` has no memory effects, and the argument is a pid this process owns and has not
    // reaped, so it can name this child's group and nothing else. A failure means the group is
    // already empty, which is the outcome being asked for.
    unsafe { libc::kill(-group, libc::SIGKILL) };
    // Reaped, or every timeout leaves a zombie behind on the path a sick fleet takes over and over.
    // This is NOT a wait for the command: `SIGKILL` cannot be caught, blocked or ignored, so the
    // child is already dead and this returns as fast as the kernel hands back its status. The
    // deadline the caller was promised still holds.
    let _ = child.wait();
}

// ──────────────────────────── Ctrl-C, and where it has to go ────────────────────────────
//
// [`run_bounded`] puts every child in a process group of its own, which is what lets a deadline end
// the WORK rather than the shell in front of it (SKEIN-912). The same move takes the child OUT of
// the terminal's foreground group, so the terminal stops delivering Ctrl-C to it: one leak closed
// on the deadline path and another opened on the path where a person is watching. What follows
// closes the second one rather than writing it down as a trade — the call it is worst for is the
// longest, a script that runs for tens of seconds while a person watches.
//
// **Why `main` installs this and not this module.** A signal disposition is a property of a
// PROCESS, and this file is linked into three kinds of them: `skein`, `skein-server`, and every
// test binary. A library that installs a handler on first use changes what its caller's process
// does with a signal the caller never considered, invisibly, at whatever moment the first bounded
// call happens to land. `skein-server` must not adopt it: it drains bounded children for several
// browser clients at once on threads of its own, a `SIGINT` arriving there is not addressed to any
// one of them, and a server is stopped by whatever supervises it rather than by somebody's
// keyboard. So the mechanism lives here, where the groups are known, and the policy — "this
// program's Ctrl-C means stop the command I am running" — is one line in `src/bin/skein.rs`.
//
// **What an async-signal-safe handler may do**, which is the shape of everything below: no
// allocation, no `Mutex`, no formatting, no `println!`. It reads lock-free atomics and calls
// `kill`, `signal` and `raise`, all three on POSIX's async-signal-safe list, and returns.
// Everything that has to wait, reap or decide is done by the thread inside [`run_bounded`], which
// is not in a handler and may do as it likes.
//
// **What a `SIGKILL` at skein leaves behind, said plainly.** Nothing here runs. `SIGKILL` cannot be
// caught, so `kill -9` of skein — or an OOM kill, or the box going away — leaves every bounded
// child's group running with `ppid` 1, exactly as it did before this file knew about signals. This
// closes the Ctrl-C path and the deadline path, and it does not make skein's children die with
// skein. Only a cgroup or a pid namespace would, and that is a sandbox rather than a timeout.

/// How many bounded children one process can have in flight and still have Ctrl-C reach all of them.
///
/// A fixed array rather than a `Vec`, because the handler reads it: a growable registry needs a
/// lock or an allocation and a handler may touch neither. Sixteen is far past what either binary
/// does — the CLI runs one bounded child at a time, and the server's ceiling is its blocking pool —
/// and the overflow behaviour is the honest one. A seventeenth child is simply not registered, so
/// Ctrl-C does not reach it and its deadline still does: that is this file's behaviour before the
/// handler existed, and not a wrong pid for anybody.
const FORWARD_SLOTS: usize = 16;

/// The process groups a Ctrl-C has to reach: one slot per live [`run_bounded`] child, `0` for free.
///
/// **A value here always names a child this process spawned and has NOT yet reaped**, which is what
/// makes signalling it safe — an unreaped child's pid cannot be handed to anybody else, so the
/// group cannot have become a stranger's between the store and the kill. The one window left is
/// between the kernel reaping the child (inside `try_wait`, or inside [`end_group`]'s `wait`) and
/// the store of `0` that follows it, which is a few instructions and no syscall. Widening that
/// window is the thing to avoid when editing below, and it is why [`run_bounded`] drops its guard
/// on the line after the loop rather than at the end of the scope.
static FORWARD_TO: [std::sync::atomic::AtomicI32; FORWARD_SLOTS] =
    [const { std::sync::atomic::AtomicI32::new(0) }; FORWARD_SLOTS];

/// Has a Ctrl-C arrived? Written by the handler, read by every [`run_bounded`] in flight.
///
/// Only [`on_interrupt`] sets it, and only [`forward_interrupts`] installs that — so a process that
/// never asked for any of this can never see it true, which is what lets [`Forwarding::drop`] end
/// the process on it.
static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How long an interrupted child is given before its group is `SIGKILL`ed.
///
/// A courtesy, so a command that cleans up after itself gets to. It is a FIXED wait rather than
/// "until the child exits", and that is easy to undo by accident: the child's own pid is the NAME
/// of the group still to be ended, and reaping the child frees that name. So the child is left
/// unreaped for the whole window and the group is ended at the end of it.
///
/// Leaving early would also be wrong about the case this exists for. POSIX has a non-interactive
/// shell set `SIGINT` to ignored in any job it backgrounds, so `sh -c 'work & wait'` — which is
/// every shell wrapper skein runs — dies of the forwarded signal itself and leaves the work
/// running. Waiting for the direct child proves nothing about the group.
const INTERRUPT_GRACE: Duration = Duration::from_millis(500);

/// Make a terminal's Ctrl-C reach the command skein is running, and not only skein.
///
/// Call this once, from the `main` of a program that is attached to a terminal —
/// `src/bin/skein.rs` — and never from a library path. The block above this argues why.
///
/// The first interrupt forwards `SIGINT` to every bounded child's group and then lets
/// [`run_bounded`] finish the job. A second one stops waiting: it `SIGKILL`s those groups and
/// leaves at once, so impatience costs the wait rather than leaving the work running. An interrupt
/// with nothing in flight is not slowed down by any of this — the handler restores the default
/// disposition and re-raises, so skein dies of `SIGINT` with the status a killed process should
/// have, exactly as it did with no handler at all.
///
/// Installed once however often it is called, because installing it twice would be harmless and
/// saying so is cheaper than relying on it.
pub fn forward_interrupts() {
    use std::sync::atomic::Ordering::SeqCst;
    static INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if INSTALLED.swap(true, SeqCst) {
        return;
    }
    // SAFETY: `sigaction` against a handler that touches nothing but lock-free atomics and three
    // async-signal-safe calls. `SA_RESTART` so that the only thing this signal does to the rest of
    // the process is what the handler does on purpose: without it every `read` on a drain thread
    // comes back `EINTR`, and skein would lose the output of commands nobody interrupted.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = on_interrupt as *const () as libc::sighandler_t;
        libc::sigemptyset(&mut action.sa_mask);
        action.sa_flags = libc::SA_RESTART;
        libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
    }
}

/// Take a free slot in `table` for `group`, or `None` when every slot is taken.
///
/// `compare_exchange` and not a lock: the table is read from a signal handler, so a writer that
/// could be interrupted mid-update while holding something would be a deadlock against itself.
fn claim_slot(table: &[std::sync::atomic::AtomicI32], group: libc::pid_t) -> Option<usize> {
    use std::sync::atomic::Ordering::SeqCst;
    table
        .iter()
        .position(|slot| slot.compare_exchange(0, group, SeqCst, SeqCst).is_ok())
}

/// Send `forward` to every group in `table`, and say whether there was one.
///
/// Async-signal-safe: a loop over lock-free atomics and `kill`, which is on POSIX's list.
///
/// **It takes the table rather than reaching for [`FORWARD_TO`]**, which is what makes the fan-out
/// assertable at all. Driving the real table from a test would signal whatever OTHER test in the
/// same process had a bounded child registered at that moment — measured, not feared: the first
/// version of the test below took two of its neighbours down with it.
fn signal_groups(table: &[std::sync::atomic::AtomicI32], forward: libc::c_int) -> bool {
    use std::sync::atomic::Ordering::SeqCst;
    let mut reached_a_group = false;
    for slot in table.iter() {
        let group = slot.load(SeqCst);
        if group > 0 {
            reached_a_group = true;
            // SAFETY: see [`FORWARD_TO`]. A positive value there is an unreaped child of this
            // process, so `-group` names that child's own group and can name nothing else. Never
            // `kill(0, ..)` and never a negative of anything this process did not spawn, which is
            // what keeps skein from signalling skein.
            unsafe { libc::kill(-group, forward) };
        }
    }
    reached_a_group
}

/// The handler. Async-signal-safe, and the doc block above says what that rules out.
extern "C" fn on_interrupt(signal: libc::c_int) {
    use std::sync::atomic::Ordering::SeqCst;
    let first = !INTERRUPTED.swap(true, SeqCst);
    // `SIGINT` the first time, so a command that traps it gets its chance; `SIGKILL` the second,
    // because by then the person has asked twice and the only thing left to settle is whether
    // skein leaves the work running behind it. It does not.
    let reached_a_group = signal_groups(
        &FORWARD_TO,
        if first { libc::SIGINT } else { libc::SIGKILL },
    );
    if first && reached_a_group {
        // The one path on which this handler returns. Something has to reap the group and only a
        // thread may, so [`run_bounded`] finishes the interrupt and the last one out leaves — see
        // [`Forwarding::drop`].
        return;
    }
    leave_as_interrupted(signal);
}

/// Restore the default disposition and deliver the signal to ourselves, so skein exits the way a
/// process killed by `SIGINT` exits rather than with a number somebody has to interpret.
///
/// Correct from inside the handler and from ordinary code, and it ends the process either way.
/// Inside the handler `SIGINT` is masked, so `raise` marks it pending and returns here — and the
/// kernel delivers it against `SIG_DFL` the instant the handler unwinds, which is the reason
/// nothing is done after the call. Outside a handler it is not masked and `raise` does not come
/// back at all.
fn leave_as_interrupted(signal: libc::c_int) {
    // SAFETY: no memory effects. The disposition being installed is the default one, and the signal
    // is the one already being handled.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

/// One bounded child's group, visible to [`on_interrupt`] for exactly as long as it is running.
pub struct Forwarding(Option<usize>);

/// Publish `group` where the handler will find it. `None` inside means the table was full — see
/// [`FORWARD_SLOTS`] for what that costs and why it is the right cost.
pub fn forwarding(group: libc::pid_t) -> Forwarding {
    Forwarding(claim_slot(&FORWARD_TO, group))
}

impl Drop for Forwarding {
    /// Take the group back out of the handler's reach — and, when it was the last one, finish the
    /// interrupt that has been waiting on it.
    ///
    /// **This ends the process from inside a library function**, which is not a thing to do
    /// lightly. It is the second half of a `SIGINT` this process chose to catch rather than die of,
    /// and it can only happen where [`forward_interrupts`] was called, because nothing else sets
    /// [`INTERRUPTED`]. The alternative — an `Err` for the caller to notice — is not reliable in
    /// the shape the callers actually have: [`output_with_timeout`] collapses the error into
    /// `Option`, so `skein doctor` would have carried on to its next check with the person's
    /// Ctrl-C absorbed as one failed probe.
    ///
    /// The LAST one out, not the first, because another bounded child may still be inside its
    /// grace window, and leaving while it is would strand exactly the work this file is about.
    fn drop(&mut self) {
        use std::sync::atomic::Ordering::SeqCst;
        if let Some(slot_index) = self.0 {
            FORWARD_TO[slot_index].store(0, SeqCst);
        }
        if !INTERRUPTED.load(SeqCst) {
            return;
        }
        if FORWARD_TO.iter().any(|slot| slot.load(SeqCst) != 0) {
            return;
        }
        leave_as_interrupted(libc::SIGINT);
    }
}

/// A timeout as a person would say it. Seconds read as "0s" below a second, which is the one case
/// where the number is the whole point of the sentence.
pub(crate) fn budget(timeout: Duration) -> String {
    match timeout.as_secs() {
        0 => format!("{}ms", timeout.as_millis()),
        60 => "1 minute".into(),
        secs if secs % 60 == 0 => format!("{} minutes", secs / 60),
        secs => format!("{secs}s"),
    }
}

/// Start `work` on a thread of its own, or say why the OS would not give it one.
///
/// **`std::thread::spawn` panics when the OS refuses a thread** (SKEIN-1823), and a machine whose
/// boxes have used up its processes refuses one. Every [`run_bounded`] call starts two or three,
/// so on a full machine a panic in the server's blocking task was the answer to the login share,
/// a box's crossing, anything that runs a command: a tokio `JoinError`, which says nothing of what
/// happened. `Builder::spawn` hands the refusal back as an error instead, and the caller says it.
fn start_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<T>> {
    #[cfg(test)]
    if REFUSE_THREADS.with(std::cell::Cell::get) {
        return Err(std::io::Error::from_raw_os_error(libc::EAGAIN));
    }
    std::thread::Builder::new().spawn(work)
}

#[cfg(test)]
thread_local! {
    /// For a test: [`start_thread`] on this thread refuses, as an OS out of threads does.
    static REFUSE_THREADS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What [`run_bounded`] says when the command started but a thread to drain it would not.
fn no_thread(cmd: &Command, e: &std::io::Error) -> String {
    format!(
        "{} was started, but this machine would not give skein a thread to read it ({e}), so it \
         was stopped. The machine is out of processes or threads; ask again once fewer are \
         running",
        program_of(cmd)
    )
}

/// How the command names itself in a failure message.
fn program_of(cmd: &Command) -> String {
    format!("`{}`", cmd.get_program().to_string_lossy())
}

/// Why a spawn failed, in terms of the thing the reader can act on.
///
/// `NotFound` gets the PATH spelled out, because that is the case where the reader's own shell will
/// contradict the message and they need to see *which* PATH skein had. Everything else (a permission
/// bit, a broken interpreter line) is reported as the OS put it.
///
/// **Shared, because skein should say one thing about a program it could not start.** `act::begin`
/// says it about the `sh` it runs a command under, and said it from a word-for-word copy of this
/// paragraph until SKEIN-429 — a copy is at best identical on the day it is made, and the next
/// person to improve the wording improves one of the two.
pub(crate) fn spawn_failure(cmd: &Command, e: &std::io::Error) -> String {
    let program = program_of(cmd);
    if e.kind() != std::io::ErrorKind::NotFound {
        return format!("{program} could not be started: {e}");
    }
    format!(
        "{program} is not on this process's PATH ({}). A shell you start by hand may well find it — \
         what matters is the PATH the server was started with.",
        std::env::var("PATH").unwrap_or_else(|_| "unset".into())
    )
}

/// [`spawn_failure`]'s sentence for a program spawned by something other than a
/// `std::process::Command` — the seam the server's terminal reaches it through (SKEIN-673), the way
/// `sandbox::launch_never_ran` lets the server say it about `skein`. `spawn_failure` stays
/// crate-private; this names the program by its argv[0] and says the same thing about it.
pub fn could_not_start(program: &str, e: &std::io::Error) -> String {
    spawn_failure(&Command::new(program), e)
}

/// SHA-256 over a stream, so a file of any size is hashed without holding it in memory.
pub(crate) struct Sha256 {
    state: [u32; 8],
    block: [u8; 64],
    filled: usize,
    total: u64,
}

impl Sha256 {
    pub(crate) fn new() -> Sha256 {
        Sha256 {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            block: [0; 64],
            filled: 0,
            total: 0,
        }
    }

    pub(crate) fn update(&mut self, mut data: &[u8]) {
        self.total = self.total.wrapping_add(data.len() as u64);
        if self.filled > 0 {
            let take = data.len().min(64 - self.filled);
            self.block[self.filled..self.filled + take].copy_from_slice(&data[..take]);
            self.filled += take;
            data = &data[take..];
            if self.filled < 64 {
                return;
            }
            let block = self.block;
            self.compress(&block);
            self.filled = 0;
        }
        let (blocks, rest) = data.as_chunks::<64>();
        for block in blocks {
            self.compress(block);
        }
        self.block[..rest.len()].copy_from_slice(rest);
        self.filled = rest.len();
    }

    pub(crate) fn finish(mut self) -> [u8; 32] {
        let bits = self.total.wrapping_mul(8);
        let mut pad = [0u8; 72];
        pad[0] = 0x80;
        let zeros = (119 - self.filled % 64) % 64;
        pad[zeros + 1..zeros + 9].copy_from_slice(&bits.to_be_bytes());
        self.update(&pad[..zeros + 9]);
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        #[rustfmt::skip]
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
            0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
            0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
            0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
            0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
            0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
            0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
        ];
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, add) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(add);
        }
    }
}

/// [`output_with_timeout_why`], its failure led by `label`: what the caller was doing.
///
/// **Which way it failed is the sentence, not "failed to start or exceeded the Ns timeout"**
/// (SKEIN-1903). That one sentence answered both a program that is not there and one that hung,
/// which want opposite things from the reader (install it, or look at what it waits on), so its
/// thirty-odd callers each reported a cause they had been told and then thrown away.
pub(crate) fn bounded_output(
    cmd: &mut Command,
    label: &str,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    output_with_timeout_why(cmd, timeout).map_err(|why| format!("{label}: {why}"))
}

/// Wrap a string for safe single-quoting in a POSIX shell. Used to quote every value substituted
/// into a `*_CMD` template before it reaches `sh -c`, so a branch/box name can't inject commands.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// `word` as it is put into a line a person is asked to paste: bare when no shell reads anything
/// into it, [`sh_quote`]d otherwise.
///
/// The bare characters are the ones neither a POSIX shell nor zsh treats specially anywhere in a
/// word. `=` and `%` are not among them: zsh reads a leading `=` as a command's path, and a leading
/// `%` can name a job. The word is an argument, after a command skein wrote: in first place a bare
/// `if` would be the shell's own.
///
/// For display. A script skein runs quotes every word, with [`sh_quote`].
pub fn paste_word(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./:,+@".contains(c);
    match !word.is_empty() && word.chars().all(plain) {
        true => word.to_string(),
        false => sh_quote(word),
    }
}

/// `words` as [`paste_word`] writes each, with a space between.
pub fn paste_words<S: AsRef<str>>(words: impl IntoIterator<Item = S>) -> String {
    let words: Vec<String> = words.into_iter().map(|w| paste_word(w.as_ref())).collect();
    words.join(" ")
}

// ───────────────────────────── skein-owned repo registry ─────────────────────────────
//
// skein is no longer single-repo. `~/.skein/repos.json` lists every repo skein manages; each box
// is `<repo-id>-<branch>` and maps back to its repo by id-prefix. This is skein's OWN config —
// distinct from the per-box `sandboxes.json` we dropped — and it's what makes "add a repo URL and
// go" work without the repo shipping anything for skein.

pub(crate) fn program_on_path(name: &str) -> bool {
    env::var_os("PATH").is_some_and(|path| program_in(&path, name))
}

/// [`program_on_path`] against a PATH the caller hands in rather than the process's own, so a test
/// can ask about a PATH with no shell on it without making that the PATH of every other test in
/// the process (SKEIN-428, SKEIN-437).
pub(crate) fn program_in(path: &std::ffi::OsStr, name: &str) -> bool {
    env::split_paths(path).any(|dir| {
        let candidate = dir.join(name);
        // Executable, not merely present. This decides which DIAGNOSIS a person is shown — "sbx
        // is installed" versus "sbx is not on this process's PATH" — so a non-executable file of
        // the right name reading as installed sends them to look for the wrong fault.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(&candidate)
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        }
        #[cfg(not(unix))]
        candidate.is_file()
    })
}

/// Expand a leading `~/` to `$HOME` (ssh-add doesn't do shell tilde expansion when called directly).
pub fn expand_tilde(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = env::var_os("HOME") {
            return Path::new(&home).join(rest).to_string_lossy().into_owned();
        }
    }
    p.to_string()
}

/// Sbx sandbox names can't carry every branch character (notably `/`), so the box name is a *slug* of
/// the branch: anything outside `[A-Za-z0-9._-]` becomes `-`, runs collapse, ends trimmed. The real
/// branch (`feat/auth`) is preserved separately (launch spec → `git checkout`); only the *name* is
/// slugged (`<repo>-feat-auth`). Same branch ⇒ same name (stable), so reconnect/lookup are consistent.
pub fn slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_dash = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            out.push(c);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

/// Host component of an SSH git URL (for the network-policy hint). `None` if unparseable.
pub(crate) fn host_of(url: &str) -> Option<&str> {
    if let Some(rest) = url.strip_prefix("git@") {
        return rest.split(':').next();
    }
    if let Some(rest) = url.strip_prefix("ssh://") {
        let rest = rest.split_once('@').map(|(_, h)| h).unwrap_or(rest);
        return rest.split(['/', ':']).next();
    }
    None
}

/// Run a program in this process's working directory; returns (stdout, stderr, exit-code).
pub(crate) fn run_capture(prog: &str, args: &[&str]) -> Result<(String, String, i32), String> {
    let timeout = env::var("SKEIN_ACTION_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or_else(|| Duration::from_secs(30));
    run_capture_for(prog, args, timeout)
}

/// Run a program with the terminal attached: the child owns stdin/stdout/stderr, and there is no
/// timeout. For steps that are interactive *and* slow — `sbx create` asks for confirmation and then
/// boots a microVM. Capturing its output closes stdin, so the prompt reads EOF and sbx aborts with
/// "user cancelled operation": a question nobody was shown, reported as a refusal.
pub(crate) fn run_attached(prog: &str, args: &[&str]) -> Result<i32, String> {
    run_attached_env(prog, args, &[])
}

/// [`run_attached`] with extra environment for the child.
///
/// Some of what sbx can be told is not a flag: the sandbox's disk sizes are read from the
/// environment (`DOCKER_SANDBOXES_ROOT_SIZE`), not from `sbx create`'s argv. Setting them in *this*
/// process instead would leak into every other child skein spawns for the rest of the run.
pub(crate) fn run_attached_env(
    prog: &str,
    args: &[&str],
    extra_env: &[(String, String)],
) -> Result<i32, String> {
    let mut c = Command::new(prog);
    c.args(args);
    c.envs(extra_env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let status = c
        .status()
        .map_err(|e| format!("{prog} failed to start: {e}"))?;
    Ok(status.code().unwrap_or(-1))
}

/// [`run_capture`] with the timeout named at the call site, for work the 30s action budget doesn't fit.
pub(crate) fn run_capture_for(
    prog: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<(String, String, i32), String> {
    run_capture_for_env(prog, args, timeout, &[])
}

/// [`run_capture_for`] with extra environment for the child — see [`run_attached_env`].
pub(crate) fn run_capture_for_env(
    prog: &str,
    args: &[&str],
    timeout: Duration,
    extra_env: &[(String, String)],
) -> Result<(String, String, i32), String> {
    let mut c = Command::new(prog);
    c.args(args);
    c.envs(extra_env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    // The classified runner, so "not installed" never reads as "timed out". Every tool skein drives
    // is one someone has to have — `gh`, `git`, `sbx`, `curl` — and a missing one reported as
    // "failed to start or exceeded the timeout" sends people looking at a network or a daemon for a
    // binary that is simply not there.
    let out = output_with_timeout_why(&mut c, timeout)?;
    Ok((
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    ))
}

// ───────────────────────── asking the sandbox without making it worse ─────────────────────────
//
// Everything skein knows about a *running* fleet it learns by spawning a subprocess: `sbx ls` for
// the sandboxes, `sbx exec` for the questions only the guest can answer. The board asks every 2s,
// per open tab, forever — so these are not occasional calls, they are a permanent load, and the way
// they were written turned a slow daemon into a stuck one.
//
// Two properties are missing from a plain "remember it for 1.5s", and both matter only when things
// are already going wrong, which is exactly when they matter:
//
// **Single flight.** Check-then-act means every caller that misses the cache together spawns its
// own subprocess, because the cache is only written when the first one *returns*. One browser tab
// was one call; five tabs were five simultaneous calls, every tick, and a sick daemon got five
// times the load a healthy one did.
//
// **Backoff.** On failure the old code re-armed at the same 1.5s and asked again — so a daemon that
// had gone slow was asked more often than it could answer, and every attempt was SIGKILLed at its
// timeout with the guest-side work left running. Nothing in that loop lets it recover; the only
// event that ever broke it was the user restarting the daemon, which is the one thing that makes
// these calls fail *fast*. Doubling the interval per consecutive failure lets a struggling daemon
// drain its backlog instead of being handed a fresh one every second and a half.

/// A path with every symlink in it resolved, as far as the filesystem can answer.
///
/// **Why any of this exists.** On macOS `/var` is a symlink to `/private/var`, and `$TMPDIR` lives
/// under it. So a volume whose marker was written canonically says `/private/var/…` while the store
/// paths in its own `repos.json` say `/var/…` — the same directory, sharing not one byte of prefix.
/// Every `starts_with` below then answers "no", and the consequences are the opposite of harmless:
/// `skein repoint` reports "0 paths repointed" and rewrites nothing, and `opened_where_it_was_written`
/// finds nothing stale and quietly ADOPTS the copy. The one check standing between somebody and a
/// copied volume that goes on writing to the original disarms itself.
///
/// Not macOS-only, and that is why this is a resolve rather than a special case: a `$SKEIN_HOME`
/// reached through any symlinked component — a home directory on another disk, a linked `~/work`,
/// `/tmp` on several systems — is the same shape.
///
/// **The deepest ancestor that exists is resolved, and the rest is kept verbatim.** A path under a
/// volume that has been moved away from no longer exists, and `canonicalize` on it fails outright —
/// which is exactly when a repoint needs to reason about it.
pub fn resolved(path: &str) -> String {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut at = Path::new(path);
    loop {
        if let Ok(real) = at.canonicalize() {
            let mut out = real;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return out.to_string_lossy().to_string();
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_os_string());
                at = parent;
            }
            // Nothing on this path exists, so there is nothing to resolve it against. The string
            // itself is the best available answer and is what the old code always used.
            _ => return path.to_string(),
        }
    }
}

/// A flag that says one piece of work is out, held for as long as that work runs.
///
/// Whatever ends the work lets go of the flag: its end, a panic in it, or a thread the OS would not
/// give it. A flag set before the work and cleared by its last line stays set after either of the
/// other two, and nothing starts that work again until the server restarts (SKEIN-2080).
pub struct Held<'a>(&'a std::sync::atomic::AtomicBool);

impl<'a> Held<'a> {
    /// Hold `flag`, or `None` while the work it stands for is already out. Move what this returns
    /// into the work.
    pub fn take(flag: &'a std::sync::atomic::AtomicBool) -> Option<Self> {
        // `then`, not `then_some`: a `Held` made for a take that is refused lets go of the flag as
        // it is dropped, while the work that holds it is still out.
        (!flag.swap(true, std::sync::atomic::Ordering::AcqRel)).then(|| Held(flag))
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// A remembered answer to a question only a subprocess can answer: fresh for a while, asked by one
/// caller at a time, and asked progressively less often while the answers keep failing.
pub struct Gate<T> {
    cell: std::sync::Mutex<Asked<T>>,
    /// Consecutive failures — the backoff exponent, reset by any success.
    fails: std::sync::atomic::AtomicU32,
    /// Held for the duration of an ask, so concurrent callers wait for that one answer instead of
    /// each starting their own.
    lane: std::sync::Mutex<()>,
    /// Set while a refresh runs behind a caller, so the ones arriving during it serve the remembered
    /// answer rather than each spawning a thread that would only queue on the lane.
    refreshing: std::sync::atomic::AtomicBool,
}

struct Asked<T> {
    /// When the last ask *finished*, successfully or not — the clock the interval runs against.
    at: Option<std::time::Instant>,
    /// The last answer actually obtained. Sticky across failures on purpose: it is what a caller
    /// gets while the sandbox is unreachable, so the board keeps its last picture of the fleet
    /// instead of blanking on one slow tick.
    good: Option<T>,
    /// Bumped by every [`Gate::invalidate`], and read by an ask before it starts. An ask begun under
    /// an older generation stores nothing (SKEIN-1883): clearing the clock alone was undone by a
    /// refresh already running behind another caller, which finished after the invalidate, re-armed
    /// the clock with a figure from before the change, and was then served to the caller waiting
    /// for the truth.
    generation: u64,
}

/// However bad it gets, keep asking this often — a daemon that came back must be noticed.
pub(crate) const GATE_MAX_INTERVAL: Duration = Duration::from_secs(30);

/// The longest [`paced`] waits, whatever a walk took: an hour.
pub(crate) const PACE_MAX: Duration = Duration::from_secs(60 * 60);

/// How long the answer of a walk that took `took` is kept: twenty times that, so the walk is at
/// most a twentieth of the time, but never under `floor` nor over [`PACE_MAX`]. A walk whose cost
/// is the size of the fleet and the state of the disk's cache has no fixed period that is right:
/// one that takes four minutes on a five-minute period is running nearly all day (SKEIN-2029).
pub(crate) fn paced(floor: Duration, took: Duration) -> Duration {
    took.saturating_mul(20).min(PACE_MAX).max(floor)
}

/// This thread's name as the kernel shows it (`/proc/<pid>/task/<tid>/comm`), put back when dropped.
pub struct ThreadNamed([u8; 16]);

/// Name this thread `name`, cut to the kernel's fifteen bytes, for as long as what is returned is
/// held: the server's work runs on a pool whose threads all share one name, and
/// `tools/server-cpu-sample.py` says which of them is busy by this one.
pub fn thread_named(name: &str) -> ThreadNamed {
    let mut was = [0u8; 16];
    #[cfg(target_os = "linux")]
    // SAFETY: both calls take a buffer of sixteen bytes, NUL included, which these are.
    unsafe {
        let mut now = [0u8; 16];
        let n = name.len().min(15);
        now[..n].copy_from_slice(&name.as_bytes()[..n]);
        libc::prctl(libc::PR_GET_NAME, was.as_mut_ptr());
        libc::prctl(libc::PR_SET_NAME, now.as_ptr());
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (name, &mut was);
    ThreadNamed(was)
}

impl Drop for ThreadNamed {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        // SAFETY: the sixteen bytes `PR_GET_NAME` wrote.
        unsafe {
            libc::prctl(libc::PR_SET_NAME, self.0.as_ptr());
        }
    }
}

impl<T: Clone> Gate<T> {
    pub(crate) const fn new() -> Self {
        Gate {
            cell: std::sync::Mutex::new(Asked {
                at: None,
                good: None,
                generation: 0,
            }),
            fails: std::sync::atomic::AtomicU32::new(0),
            lane: std::sync::Mutex::new(()),
            refreshing: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// The answer, asking `take` for a new one only when the remembered one has aged out.
    ///
    /// **A caller waits only when there is nothing to serve it.** Once the gate holds an answer,
    /// ageing out costs the caller nothing: it gets the remembered one immediately and the ask runs
    /// behind it, so the next caller finds a fresh one. That is the difference between a wedged
    /// subprocess making the cockpit *slightly stale* and making it *stop*: measured against a hung
    /// sbx daemon, a board refresh walked four gates in series and took 31 seconds, because each one
    /// made its caller sit out the full timeout before handing back the very answer it already had.
    /// Nothing about that wait improved the answer — the value returned was the remembered one
    /// either way.
    ///
    /// Waiting is still right in exactly two cases, and both are preserved:
    ///
    /// * **nothing remembered yet** — a cold gate has nothing to hand back, so the first caller has
    ///   to go and find out;
    /// * **[`invalidate`](Self::invalidate)d** — skein has just changed the thing being asked about
    ///   (started a box, stopped one) and *knows* the remembered answer is wrong. Serving it while a
    ///   refresh runs behind would show a box as stopped immediately after starting it.
    ///
    /// The two are one condition in the data: no clock (`at == None`) means either never asked or
    /// deliberately expired, and both must block. An aged-out clock means merely old, which must not.
    ///
    /// A `fresh` of zero disables the gate entirely — no remembering, no single flight. Unit tests
    /// swap the underlying command per case and run in parallel, so one test's fleet must never be
    /// served to another.
    pub(crate) fn get(
        &'static self,
        fresh: Duration,
        take: impl FnOnce() -> Option<T> + Send + 'static,
    ) -> Option<T>
    where
        T: Send + 'static,
    {
        if fresh.is_zero() {
            return take();
        }
        if let Some(remembered) = self.remembered(fresh) {
            return remembered;
        }
        if let Some(good) = self.servable_while_stale() {
            self.refresh_behind(fresh, take);
            return Some(good);
        }
        self.ask(fresh, take)
    }

    /// [`get`](Self::get), for a caller that shows the last answer rather than wait for one skein
    /// has [`invalidate`](Self::invalidate)d: the new one is asked for behind it. A gate that has
    /// never been answered is still waited on; [`get_known`](Self::get_known) does not wait then either.
    pub(crate) fn get_last(
        &'static self,
        fresh: Duration,
        take: impl FnOnce() -> Option<T> + Send + 'static,
    ) -> Option<T>
    where
        T: Send + 'static,
    {
        match self.last_good() {
            Some(_) => self.get_known(fresh, take),
            None => self.get(fresh, take),
        }
    }

    /// [`get_last`](Self::get_last), for a caller that waits for nothing: `None` while the question
    /// has never been answered, with the ask running behind it. **`None` is "not known yet"**, and
    /// the caller has to say or leave out that, never read it as an answer.
    pub(crate) fn get_known(
        &'static self,
        fresh: Duration,
        take: impl FnOnce() -> Option<T> + Send + 'static,
    ) -> Option<T>
    where
        T: Send + 'static,
    {
        if fresh.is_zero() {
            return take();
        }
        if let Some(remembered) = self.remembered(fresh) {
            return remembered;
        }
        self.refresh_behind(fresh, take);
        self.last_good()
    }

    fn last_good(&self) -> Option<T> {
        let cell = self.cell.lock().unwrap_or_else(|e| e.into_inner());
        cell.good.clone()
    }

    /// The remembered answer when it is merely old, or `None` when the caller must wait for a real
    /// one. See [`get`](Self::get) for why those are the same two cases.
    fn servable_while_stale(&self) -> Option<T> {
        let cell = self.cell.lock().unwrap_or_else(|e| e.into_inner());
        cell.at.and(cell.good.clone())
    }

    /// Run the ask on a thread of its own, at most one at a time.
    ///
    /// The flag rather than the lane: a caller that finds the lane held could simply return, but it
    /// would have paid for a thread to discover that. Since every caller arriving during a refresh
    /// takes this path, that is a thread per caller per tick against a daemon that is, by
    /// construction, already the slow thing.
    ///
    /// A thread the OS will not give is an ask that failed, so the answer being served reads as
    /// [`degraded`](Self::degraded) and the next ask waits out the backoff.
    fn refresh_behind(
        &'static self,
        fresh: Duration,
        take: impl FnOnce() -> Option<T> + Send + 'static,
    ) where
        T: Send + 'static,
    {
        let Some(held) = Held::take(&self.refreshing) else {
            return;
        };
        let began = self.generation();
        let started = start_thread(move || {
            let _held = held;
            self.ask(fresh, take);
        });
        if started.is_err() {
            self.settle(began, None);
        }
    }

    fn generation(&self) -> u64 {
        self.cell
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .generation
    }

    /// Ask, and remember the answer. Blocking, single-flighted, and the only writer of the clock.
    ///
    /// **Unless the gate was invalidated while the ask ran.** Then what it took may predate the
    /// change skein just made, so it is not remembered: the clock stays clear and the next caller
    /// asks again, after the change. The caller of this ask is still handed what it took, which is
    /// no worse than what it would have had if the invalidate had come a moment later. And where
    /// nothing was ever remembered it is kept as the last answer, with the clock still clear: a
    /// caller that takes the last one ([`get_known`](Self::get_known)) would otherwise have none for as
    /// long as each ask is overtaken by another change.
    ///
    /// A `take` that panics is an ask that failed: the panic is in the log, the last good answer
    /// is served as [`degraded`](Self::degraded), and the question is asked again.
    fn ask(&self, fresh: Duration, take: impl FnOnce() -> Option<T>) -> Option<T> {
        let _lane = self.lane.lock().unwrap_or_else(|e| e.into_inner());
        // Whoever held the lane may have just answered this for us while we waited.
        if let Some(remembered) = self.remembered(fresh) {
            return remembered;
        }
        let began = self.generation();
        let taken = std::panic::catch_unwind(std::panic::AssertUnwindSafe(take)).unwrap_or(None);
        self.settle(began, taken)
    }

    /// Remember how an ask begun at generation `began` ended, and hand back the standing answer.
    fn settle(&self, began: u64, taken: Option<T>) -> Option<T> {
        let mut cell = self.cell.lock().unwrap_or_else(|e| e.into_inner());
        // Whether the sandbox answered is true whatever was invalidated meanwhile.
        if taken.is_some() {
            self.fails.store(0, std::sync::atomic::Ordering::Relaxed);
        } else {
            self.fails
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if cell.generation != began {
            if cell.good.is_none() {
                cell.good = taken.clone();
            }
            return taken.or_else(|| cell.good.clone());
        }
        // A failed ask keeps the last good answer rather than reporting the fleet gone.
        if taken.is_some() {
            cell.good = taken;
        }
        // Re-armed either way — that is what makes the *next* ask the backed-off one.
        cell.at = Some(std::time::Instant::now());
        cell.good.clone()
    }

    /// How long the current answer stands: `fresh` while the sandbox is answering, doubling per
    /// consecutive failure up to [`GATE_MAX_INTERVAL`].
    pub(crate) fn interval(&self, fresh: Duration) -> Duration {
        let fails = self
            .fails
            .load(std::sync::atomic::Ordering::Relaxed)
            .min(16);
        fresh
            .saturating_mul(1u32 << fails)
            .clamp(fresh, GATE_MAX_INTERVAL.max(fresh))
    }

    /// The standing answer while it is still young enough to serve, or `None` meaning "go ask".
    /// Nested, because "we asked and got nothing" is itself an answer worth not re-asking for.
    fn remembered(&self, fresh: Duration) -> Option<Option<T>> {
        let interval = self.interval(fresh);
        let cell = self.cell.lock().unwrap_or_else(|e| e.into_inner());
        cell.at
            .filter(|at| at.elapsed() < interval)
            .map(|_| cell.good.clone())
    }

    /// Whether the last ask failed — so the cockpit can say it is showing a remembered answer
    /// rather than present stale data as live.
    pub(crate) fn degraded(&self) -> bool {
        self.fails.load(std::sync::atomic::Ordering::Relaxed) > 0
    }

    /// Expire the standing answer, so the next caller asks — and *waits* for the reply rather than
    /// being handed the old one while a refresh runs behind it. For the moments when skein itself
    /// has just changed the thing being asked about — started a box, stopped one — and therefore
    /// knows the remembered answer to be wrong, as opposed to merely old. Ageing out is the other
    /// case and is deliberately cheaper; see [`get`](Self::get).
    ///
    /// Expires the *clock*, not the last good answer: if the ask that follows fails, falling back
    /// to what was true a moment ago still beats reporting that the fleet has gone. And it leaves
    /// the failure count alone, because that records whether the sandbox is answering, which skein
    /// having changed something says nothing about. Any successful ask clears it.
    ///
    /// Bumps the generation too, so an ask already running when this is called — a refresh behind
    /// another caller — cannot re-arm the clock with what it took before the change (SKEIN-1883).
    pub(crate) fn invalidate(&self) {
        let mut cell = self.cell.lock().unwrap_or_else(|e| e.into_inner());
        cell.at = None;
        cell.generation = cell.generation.wrapping_add(1);
    }
}

// ───────────────────────────── attachments: paste / drop into a box ─────────────────────────────
//
// The agent runs *inside* the sandbox: it can't see the user's clipboard, their Downloads folder, or
// anything else on the host. Anything the user wants to hand it — a screenshot, a PDF, a video, a
// whole folder of samples — has to be copied into the box first, then referenced by its in-box path.
// One drop (paste, drag-and-drop, file picker) becomes one `/tmp/skein-drop-<batch>/` directory:
// per-batch so a folder keeps its structure and the agent can be handed the directory itself, and so
// same-named files from different drops never clobber each other.

/// Sanitise one browser-supplied path component into a plain, single-segment filename. Letters and
/// digits of any script are kept — `née deed.pdf` and CJK names stay readable rather than turning into
/// hyphen soup — and everything else collapses to `-`: no separator, quote, glob, space, or control
/// character survives, so the name is safe both as a path and as a bare token pasted into a prompt.
/// Leading dots are stripped (kills `..` and dotfiles that would hide the drop) and the name is capped
/// at 80 chars **keeping its extension**, since the suffix is what tells the agent it got an `.mp4`.
pub(crate) fn safe_component(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    while out.starts_with('.') {
        out.remove(0);
    }
    if out.chars().count() > 80 {
        let ext = out
            .rsplit_once('.')
            .map(|(_, e)| e)
            .filter(|e| !e.is_empty() && e.chars().count() <= 8)
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        // char-wise, not `truncate`: a multibyte name would panic on a byte boundary.
        let stem: String = out.chars().take(80 - ext.chars().count()).collect();
        out = stem + &ext;
    }
    out
}

/// Percent-decode a header value. Filenames are arbitrary UTF-8 (`née.pdf`, CJK, emoji) but HTTP
/// headers are ASCII, so the UI sends `encodeURIComponent(name)` and this reverses it. Invalid
/// escapes are left verbatim rather than erroring — `safe_component` sanitises whatever comes out.
pub fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// JSON-quote a string without building a Value for it.
pub(crate) fn json_str(s: &str) -> String {
    serde_json::Value::String(s.to_string()).to_string()
}

/// Cut a string to `max` chars on a char boundary, marking that it was cut.
pub(crate) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max).collect();
    format!("{kept}…")
}

/// [`clip`] from the other end: keep the **last** `max` chars, marking that the start was dropped.
///
/// For the sources where the news is at the end — a journal, a log tail — so the cap has to fall on
/// the part already read rather than the part just written.
///
/// Chars rather than bytes, and that is the whole reason this is a function rather than a slice.
/// `&s[s.len() - max..]` reads like a size budget and is a panic waiting for its first non-ASCII
/// character: it aborts the moment the cut lands inside one. It did — a box whose journal ran past
/// the cap and happened to contain an `…` took a server worker thread down with "byte index 18674
/// is not a char boundary", and every caller of the digest with it. A cap is a display concern and
/// must never be able to fail.
pub(crate) fn keep_tail(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let kept: String = text.chars().skip(count - max).collect();
    format!("…{kept}")
}

/// First non-empty line of `s`, whitespace-collapsed and capped — the inbox headline. None when
/// `s` is blank.
pub(crate) fn first_line(s: &str) -> Option<String> {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty())?;
    let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
    const CAP: usize = 120;
    let out = if collapsed.chars().count() > CAP {
        let mut t: String = collapsed.chars().take(CAP).collect();
        t.push('…');
        t
    } else {
        collapsed
    };
    Some(out).filter(|s| !s.is_empty())
}

pub fn shorten(p: &str) -> String {
    shorten_under(p, env::var("HOME").ok().as_deref())
}

/// [`shorten`] against a home it is handed rather than `$HOME`, so a test can name one without
/// moving `$HOME` under every other test in the process (SKEIN-1868).
fn shorten_under(p: &str, home: Option<&str>) -> String {
    match home
        .filter(|h| !h.is_empty())
        .and_then(|h| p.strip_prefix(h))
    {
        Some(rest) => format!("~{rest}"),
        None => p.to_string(),
    }
}

/// The message of a caught panic.
pub fn panic_said(panic: &(dyn std::any::Any + Send)) -> String {
    let said = panic.downcast_ref::<&str>().map(|s| s.to_string());
    said.or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".into())
}

/// A duration in seconds as the fleet says it: `12s ago`, `4m ago`, `3h ago`, `2d ago`.
///
/// One copy, because three had grown — the fleet row, the verify chip and now provenance — and
/// three spellings of "how old is this" is how two of them end up disagreeing about the same
/// moment. Negative input (a clock that moved) clamps to zero rather than rendering nonsense.
pub fn ago(secs: i64) -> String {
    match secs.max(0) {
        s if s < 60 => format!("{s}s ago"),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86400),
    }
}

/// A box name is a registry key, a path component **and a shell word**. It is the last of those
/// that this used to get wrong.
///
/// The old rule was "reject what could escape a filesystem join" — `..`, separators, NUL — which is
/// correct for a path and far too weak for a shell. A name is interpolated into generated scripts in
/// several places (`fleet::apply_box_limits`'s `sudo tee`, the several `echo 'skein: {name} …'`
/// refusals), and while most of those quote it, they did not all quote it, and the ones that did
/// not executed whatever a `"` or a `$(` opened. Proven with the box name `x"; id; echo "`, which
/// the old rule accepted.
///
/// The generator it was proven *through* — the fleet liveness sweep's shell — is gone (SKEIN-615),
/// deleted with the `sbx exec` deployment it belonged to. The proof moved; the exposure did not,
/// which is why this rule stays an allow-list rather than relaxing back to the path question.
///
/// **So the rule is now an allow-list, not a deny-list**, and it is deliberately the character class
/// [`slug`] already produces: a real box name is `<repo-id>-<slug(branch)>`, so every name skein has
/// ever made is inside it. Verified against a live fleet before narrowing — 16 box names, 30 state
/// directories and 8 repo ids, all already conforming.
///
/// A deny-list has to anticipate every metacharacter of every language a name is ever pasted into;
/// an allow-list is true for the ones nobody has thought of yet. That is the whole reason this is
/// the fix rather than quoting the nine sites: quoting is a discipline somebody must keep, and this
/// is a property the type system of the string enforces once.
///
/// Rejected beyond the class: a leading `-`, which argv-parses as a flag wherever a name reaches a
/// command; and a **leading dot**, which is three problems at once and used to be none of them
/// (SKEIN-742).
///
/// The leading-dot rule replaces a narrower one that rejected a name of *only* dots, on the grounds
/// that `Path::join(".")` resolves to the parent. That case is a subset of this one — a non-empty
/// all-dots name begins with a dot — so nothing it caught is let through, and `.` and `..` are
/// still refused for exactly the reason they always were.
///
/// What the narrower rule missed is that a leading dot is not only a path question. `.skein` is the
/// **substrate directory** in the fleet root, so a box of that name would be created at the path
/// skein keeps its own installation at. And the two places that tell boxes from substrate —
/// [`crate::fleet::local_disk_usage`] and [`crate::fleet::live_box_names`] — both drop a dotted
/// entry, because the `du -sxm <root>/*/` oracle the first reproduces is a shell glob and a glob
/// does not match a leading dot. So a box called `.anything` would be invisible to both: absent
/// from the disk map, and absent from the live-box list that `fleet::substrate_strays` subtracts to
/// decide what is unattributed — which would then offer the owner an `rm -rf` for a running box's
/// own directories.
///
/// Both of those filters used to carry a comment saying no box name may begin with a dot, citing
/// this function. That was false when written and stayed false for two releases; measuring it is
/// what produced this rule. The comments now cite the rule below, and the rule is now real.
/// **Whether `typed` is `name`, the name a press that deletes or forgets a stored key has to carry**
/// (SKEIN-1944): the cockpit's dialog sends what the person typed, and a call without it does
/// nothing. Spaces around it are forgiven, as the page forgives them. The refusal is one sentence
/// saying what is missing: `thing` is what the name is of ("the token's name") and `act` what the
/// press does ("remove it").
pub fn typed_confirmation(
    name: &str,
    typed: Option<&str>,
    thing: &str,
    act: &str,
) -> Result<(), String> {
    match typed.map(str::trim) {
        Some(t) if t == name => Ok(()),
        None | Some("") => Err(format!("Type {thing}, {name}, to {act}.")),
        Some(t) => Err(format!(
            "{t:?} is not {name}: type {thing} exactly to {act}."
        )),
    }
}

/// The refusal of a name [`valid_name`] rejects: the grammar, and where the names there are can be
/// read (SKEIN-752). It used to be "invalid box name" and nothing else, while the warden answered
/// the same input with its grammar spelled out.
pub fn box_name_refusal(name: &str) -> String {
    format!(
        "invalid box name {name:?}: a box name is at most 128 letters, digits, `.`, `_` and `-`, \
         and may not begin with `-` or `.` or hold `..`. The rail lists the boxes there are"
    )
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('-')
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// **A name [`valid_name`] has passed, as a type** (SKEIN-537).
///
/// `valid_name` is a `fn(&str) -> bool`, and a bool is something a caller has to remember to ask
/// for: the four write paths that once reached outside `$SKEIN_HOME` from an HTTP request were four
/// places that did not. A function that takes a `&Name` cannot be handed an unchecked string,
/// because the field is private and [`Name::new`] is the only way to make one — so the check
/// happens once, where the string enters, and every sink after it is safe by its signature.
///
/// Nothing outside this module can build one around a raw string:
///
/// ```compile_fail
/// let escape = skein::util::Name(String::from("../../etc"));
/// ```
///
/// It derefs to `str`, so a checked name still goes anywhere a `&str` does; only the reverse is
/// closed.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(String);

impl Name {
    /// `Some` exactly when [`valid_name`] accepts `name`. The one constructor.
    pub fn new(name: &str) -> Option<Name> {
        valid_name(name).then(|| Name(name.to_string()))
    }

    /// [`Name::new`], refused in [`box_name_refusal`]'s words: what a guard that answered a bad box
    /// name with that sentence becomes when it turns into the place the name is minted (SKEIN-1841).
    pub fn checked(name: &str) -> Result<Name, String> {
        Name::new(name).ok_or_else(|| box_name_refusal(name))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::ops::Deref for Name {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// **The disk a test says it has**, in place of the real `df` (SKEIN-1632).
///
/// Every disk reading skein takes is `df` on a path, and a test's paths are temp directories on the
/// real filesystem of whatever machine runs it. So the readings were that machine's: with the
/// fleet's shared disk at 85-91%, the disk check said "full" inside unit tests that wanted
/// "unmeasured", and a fixture server mailed a real fleet-disk warning into its fixture box. Nothing
/// in the code was wrong; the verdict was a reading of somebody else's free space.
///
/// `$SKEIN_TEST_DISK` is `<total> <used> <available>`, in MiB, and when it is set every reading
/// answers with it, about every path: [`crate::health`]'s volume disk, the fleet's own two
/// filesystems in [`crate::fleet::fleet_resources`] (through [`df_pm`]), and the free space a
/// migration measures (`volume::available_kb`). An environment variable rather than an in-process
/// stand-in like `place::seam`, because two of the three are read by a skein a test SPAWNS — the
/// `skein` binary under `tests/migrate_*.rs` and the `skein-server` of a browser suite.
///
/// **It can only lie about a reading, never choose what runs**, which is the line `place::seam`
/// draws for an environment hook. And a shipped skein cannot be told it at all: it needs
/// `debug_assertions`, which `bootstrap.sh`'s release build turns off, as well as the test
/// marker — so a box that sets both on a process of its own fools only a debug build it runs itself.
///
/// A value that does not read as three numbers with a non-zero total is a panic, not a fallback to
/// the real `df`: a test that pinned its disk and silently got the machine's is this defect again.
pub const TEST_DISK: &str = "SKEIN_TEST_DISK";

/// The disk [`TEST_DISK`] pins, as MiB `(total, used, available)`, or `None` when no test pinned
/// one and the real `df` answers.
pub fn test_disk() -> Option<(u64, u64, u64)> {
    if !cfg!(debug_assertions) || !in_test() {
        return None;
    }
    let said = env::var(TEST_DISK).ok()?;
    let nums: Vec<u64> = said
        .split_whitespace()
        .map(|n| n.parse::<u64>())
        .collect::<Result<_, _>>()
        .unwrap_or_default();
    match nums[..] {
        [total, used, avail] if total > 0 => Some((total, used, avail)),
        _ => panic!(
            "${TEST_DISK} is {said:?}; it must be `<total> <used> <available>` in MiB with a \
             non-zero total. Refusing to fall back to the real df, whose answer is the fullness of \
             the machine running this test (SKEIN-1632)."
        ),
    }
}

/// The shell words that print `df -Pm <path>`: the real command, or under [`TEST_DISK`] the same
/// two lines spelled from the pinned figures, so the awk that reads them is the production one.
pub fn df_pm(path: &str) -> String {
    match test_disk() {
        None => format!("df -Pm {}", sh_quote(path)),
        Some((total, used, avail)) => format!(
            "printf '%s\\n' 'Filesystem 1048576-blocks Used Available Capacity Mounted on' \
             {}",
            sh_quote(&format!(
                "skein-test-disk {total} {used} {avail} {}% {path}",
                used * 100 / total
            ))
        ),
    }
}

/// Reading the kernel's process table, for tests that assert a process is or is not there.
///
/// At file scope rather than inside `mod tests` because `act`'s tests need the same answer about
/// the same table, and two implementations of "is this pid alive" would disagree on the day one of
/// them is corrected — which is the day the correction matters. The warden has its own copy, and
/// that one is not duplication to be removed: docs/decisions/five-nouns-replace-the-primitives.md gives the warden an empty depends-on column on
/// purpose, and a shared test helper is still a shared crate.
#[cfg(test)]
pub(crate) mod probe {
    /// The pid a test script wrote down, once it has written all of it.
    ///
    /// A parse rather than a bare read, because the file exists from the instant the shell sets up
    /// the redirection and is empty until it writes — so reading once is a race that surfaces as an
    /// occasional unparseable empty string rather than as a wait.
    pub(crate) fn pid_in(path: &std::path::Path) -> Option<i32> {
        std::fs::read_to_string(path).ok()?.trim().parse().ok()
    }

    /// Is that pid a live process with this command name, right now?
    ///
    /// `/proc` rather than `kill(pid, 0)`: a killed process is a zombie until something reaps it,
    /// and `kill(pid, 0)` answers yes to a zombie — which would report a process the deadline had
    /// already ended as a survivor, for however long init took to get to it. The command name is
    /// checked from the same read, so a pid the kernel has since handed to something else reads as
    /// gone rather than as the process that is no longer there.
    pub(crate) fn alive_named(pid: i32, comm: &str) -> bool {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        // The comm field is parenthesised and may itself contain spaces or a `)`, so it is read
        // from the FIRST `(` to the LAST `)` — the one place splitting on whitespace is wrong.
        let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else {
            return false;
        };
        let state = stat[close + 1..].split_whitespace().next().unwrap_or("Z");
        &stat[open + 1..close] == comm && state != "Z"
    }

    /// Wait for a pid to BECOME a live `comm`, and say whether it did (SKEIN-967).
    ///
    /// The readiness half of the handshake with a script that does `sleep 30 & echo $! > pidfile`.
    /// `$!` names the forked shell, and the shell writes it without waiting for that fork to exec
    /// — so the pid can be read while its command name is still `sh`, and a single read of
    /// [`alive_named`] then calls a process that is moments from being the `sleep` "not a running
    /// sleep". Under load that was one alone run in two. The exec is the event the caller is
    /// waiting on, so this waits for the exec: the budget only bounds how long a process that never
    /// becomes `comm` is given before the caller says so.
    pub(crate) fn became_within(pid: i32, comm: &str, budget: std::time::Duration) -> bool {
        let since = std::time::Instant::now();
        while !alive_named(pid, comm) {
            if since.elapsed() >= budget {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        true
    }

    /// Wait for a pid to stop being a live `comm`, and say whether it did.
    ///
    /// Polled rather than read once, because a kill is a signal and the reaping is init's job. The
    /// budget is the caller's, so the sentence a failure prints is the caller's too.
    pub(crate) fn gone_within(pid: i32, comm: &str, budget: std::time::Duration) -> bool {
        let since = std::time::Instant::now();
        while alive_named(pid, comm) {
            if since.elapsed() >= budget {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        true
    }
}

/// Whether `dir`, or a file in it, was written at `since` or later. A file put in place by a rename
/// keeps its own older stamp and moves the directory's.
pub fn written_since(dir: &std::path::Path, since: std::time::SystemTime) -> bool {
    let later = |at: std::io::Result<std::fs::Metadata>| {
        at.and_then(|at| at.modified()).is_ok_and(|at| at >= since)
    };
    let within = |dir| std::fs::read_dir(dir).into_iter().flatten().flatten();
    later(dir.symlink_metadata()) || within(dir).any(|file| later(file.metadata()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, sb, secs_ago, tempdir};

    /// **A test cannot pin the live fleet root and be answered** (SKEIN-676, SKEIN-789). Fails if
    /// `fleet_root` stops checking a pinned value against the default — the shape eleven tests
    /// relied on a comment to keep safe — or checks it only by exact string, so `/boxes/` slips by.
    #[test]
    fn a_test_that_pins_the_default_fleet_root_is_refused() {
        let _g = env_lock();
        let fixture = tempdir();
        let mut env = env_pins();
        for spelling in [DEFAULT_FLEET_ROOT, "/boxes/", "//boxes", "/boxes/."] {
            env.set("SKEIN_FLEET_ROOT", spelling);
            let answer = std::panic::catch_unwind(fleet_root);
            assert!(
                answer.is_err(),
                "a test pinned $SKEIN_FLEET_ROOT at {spelling:?} and was answered {answer:?}"
            );
        }
        // Non-vacuity: the refusal is about the default, not about pinning.
        env.set("SKEIN_FLEET_ROOT", &fixture);
        assert_eq!(fleet_root(), fixture.to_str().unwrap());
    }

    /// A symlink to the live fleet is the live fleet. Proved against a fixture standing in for the
    /// default, so it holds on a machine with no `/boxes`. Fails if the resolved-path arm goes.
    #[test]
    fn a_link_to_the_default_fleet_root_names_it() {
        let scratch = tempdir();
        // state-paths: the default fleet root `/boxes`, spelled under a scratch directory
        let default = scratch.join("boxes");
        let other = scratch.join("elsewhere");
        fs::create_dir_all(&default).unwrap();
        fs::create_dir_all(&other).unwrap();
        let link = scratch.join("alias");
        std::os::unix::fs::symlink(&default, &link).unwrap();
        assert!(names_the_fleet_root(link.to_str().unwrap(), &default));
        assert!(!names_the_fleet_root(other.to_str().unwrap(), &default));
    }

    /// **A test cannot reach the machine's cgroup tree** (SKEIN-1840). Fails if `cgroup_root`
    /// answers an unpinned test with the real mount, or answers a pin AT the real mount.
    #[test]
    fn a_test_that_has_not_pinned_a_cgroup_root_is_refused() {
        let _g = env_lock();
        let fixture = tempdir();
        let mut env = env_pins();
        env.unset("SKEIN_TEST_CGROUP_ROOT");
        let unpinned = std::panic::catch_unwind(cgroup_root);
        assert!(
            unpinned.is_err(),
            "a test with no $SKEIN_TEST_CGROUP_ROOT was answered {unpinned:?}"
        );
        for spelling in [DEFAULT_CGROUP_ROOT, "/sys/fs/cgroup/", "//sys/fs/cgroup"] {
            env.set("SKEIN_TEST_CGROUP_ROOT", spelling);
            let answer = std::panic::catch_unwind(cgroup_root);
            assert!(
                answer.is_err(),
                "a test pinned $SKEIN_TEST_CGROUP_ROOT at {spelling:?} and was answered {answer:?}"
            );
        }
        // Non-vacuity: the refusal is about the real mount, not about pinning.
        env.set("SKEIN_TEST_CGROUP_ROOT", &fixture);
        assert_eq!(cgroup_root(), fixture.to_str().unwrap());
    }

    /// What would make it fail: `read_settled_with` answering the first miss, so a file that
    /// appears between the two looks (a rename finishing) reads as absent.
    #[test]
    fn a_file_missing_at_the_first_look_and_there_at_the_second_is_read() {
        let dir = std::env::temp_dir().join(format!("skein-settled-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("grants.json");
        let _ = fs::remove_file(&path);
        let got = read_settled_with(&path, || fs::write(&path, "[1]").unwrap()).unwrap();
        assert_eq!(got, "[1]");
        fs::remove_file(&path).unwrap();
        let mut looked = false;
        let gone = read_settled_with(&path, || looked = true).unwrap_err();
        assert!(looked, "a missing file was not looked at again");
        assert_eq!(gone.kind(), std::io::ErrorKind::NotFound);
        let _ = fs::remove_dir(&dir);
    }

    /// **A file found missing twice is not waited for again until its directory changes, and then it
    /// is** (SKEIN-2146).
    ///
    /// What would make it fail: a wait at every read of a file nobody has written; or a file made
    /// since, and missing for the moment it is being replaced, believed absent without one.
    #[test]
    fn a_missing_file_is_waited_for_once_and_again_after_its_directory_changes() {
        let dir = crate::testutil::tempdir();
        let path = dir.join("grants.json");
        let waits = || {
            let mut waited = false;
            read_settled_with(&path, || waited = true).unwrap_err();
            waited
        };
        assert!(waits(), "a first miss was believed");
        assert!(
            waits(),
            "a directory changed a moment ago was taken as one that has not changed since"
        );
        std::thread::sleep(STAMPS_APART * 2);
        assert!(
            waits(),
            "the first look at a settled directory was not made"
        );
        assert!(!waits(), "it waited again with nothing changed");
        // Made, then missing as a file being replaced is.
        fs::write(&path, "[1]").unwrap();
        let aside = dir.join("aside");
        fs::rename(&path, &aside).unwrap();
        let got = read_settled_with(&path, || fs::rename(&aside, &path).unwrap());
        assert_eq!(got.unwrap(), "[1]", "a file being replaced read as absent");
    }

    /// **A file remembered as missing is read as soon as it is there** (SKEIN-2146), also when its
    /// directory still has the stamp it was remembered with, as one whose stamps are too coarse to
    /// show the change has.
    ///
    /// What would make it fail: what is remembered being believed before the file is opened.
    #[test]
    fn a_file_remembered_as_missing_is_read_once_it_appears_whatever_the_directorys_stamp() {
        let dir = crate::testutil::tempdir();
        let stamp = || fs::metadata(&dir).unwrap().modified().unwrap();
        for same_stamp in [false, true] {
            let path = dir.join(format!("settings-{same_stamp}.json"));
            std::thread::sleep(STAMPS_APART * 2);
            read_settled(&path).unwrap_err();
            let waited = || panic!("it was not remembered as missing");
            read_settled_with(&path, waited).unwrap_err();
            let was = stamp();
            let made = dir.join("made");
            fs::write(&made, "[1]").unwrap();
            fs::rename(&made, &path).unwrap();
            if same_stamp {
                fs::File::open(&dir).unwrap().set_modified(was).unwrap();
                assert_eq!(stamp(), was);
            } else {
                assert_ne!(stamp(), was, "the directory's stamp did not move");
            }
            let got = read_settled(&path);
            assert_eq!(
                got.ok().as_deref(),
                Some("[1]"),
                "a file that is there read as missing"
            );
        }
    }

    /// A command that could not run says **which** way it could not run.
    ///
    /// Both of these arrive as `None` through [`output_with_timeout`], and a caller holding that
    /// `None` writes the same sentence for either — which is how "sbx did not answer" got printed on
    /// a machine whose `sbx ls` worked in a terminal. The two need opposite responses: a PATH the
    /// server was started with, or a daemon that has gone slow.
    #[test]
    fn a_command_that_could_not_run_says_which_way_it_failed() {
        let mut missing = Command::new("skein-no-such-program-1a2b3c");
        let why = output_with_timeout_why(&mut missing, Duration::from_secs(5))
            .expect_err("a program that does not exist cannot have run");
        // A PATH holding a directory this user cannot search turns the lookup's not-found into
        // EACCES (glibc's execvp keeps the last EACCES it met), which `spawn_failure` words as
        // "could not be started". That is a true answer about this machine's PATH, not a missing
        // sentence, so it is recognised; the slow half below does not depend on it and still runs.
        let missing_named = crate::testutil::pinned_refusal(
            &why,
            &["not on this process's PATH"],
            &[(
                "could not be started: Permission denied",
                "a directory on this process's PATH cannot be searched, so the lookup answered \
                 EACCES rather than not-found",
            )],
            "a missing program is named as missing",
        );
        // The PATH itself, because the reader's own shell will contradict the message and the only
        // thing that settles it is which PATH skein had. They cannot look it up afterwards.
        assert!(
            !missing_named || why.contains(&std::env::var("PATH").unwrap_or_default()),
            "the message never says which PATH: {why}"
        );

        let mut slow = Command::new("sleep");
        slow.arg("30");
        let why = output_with_timeout_why(&mut slow, Duration::from_millis(200))
            .expect_err("a 30s sleep cannot finish inside 200ms");
        assert!(why.contains("did not finish within 200ms"), "{why}");
        assert!(
            !why.contains("PATH"),
            "a slow command was reported as a missing one: {why}"
        );
    }

    /// **`bounded_output` says which way a command failed, as the runner beneath it does**
    /// (SKEIN-1903). It said "failed to start or exceeded the Ns timeout" for both, which sends the
    /// reader after a hang for a program that is not installed, and the other way round.
    ///
    /// What fails it: the old `output_with_timeout(..).ok_or_else(..)`, which drops the why.
    #[test]
    fn bounded_output_names_a_missing_program_and_a_slow_one_differently() {
        let mut missing = Command::new("skein-no-such-program-1a2b3c");
        let why = bounded_output(&mut missing, "checking", Duration::from_secs(5))
            .expect_err("a program that does not exist cannot have run");
        // The same EACCES as `a_command_that_could_not_run_says_which_way_it_failed`, for its reason.
        if crate::testutil::pinned_refusal(
            &why,
            &["checking: ", "not on this process's PATH"],
            &[(
                "could not be started: Permission denied",
                "a directory on this process's PATH cannot be searched, so the lookup answered \
                 EACCES rather than not-found",
            )],
            "a missing program is named as missing",
        ) {
            assert!(!why.contains("timeout"), "{why}");
        }

        let mut slow = Command::new("sleep");
        slow.arg("30");
        let why = bounded_output(&mut slow, "waiting", Duration::from_millis(200))
            .expect_err("a 30s sleep cannot finish inside 200ms");
        assert!(
            why.starts_with("waiting: ") && why.contains("did not finish within 200ms"),
            "{why}"
        );
        assert!(
            !why.contains("start"),
            "a slow command was reported as one that did not start: {why}"
        );
    }

    /// **A command that goes on saying how far it is is not cut off, and one that stops is**
    /// (SKEIN-2075). The first runs for twice the time it may be quiet, redrawing one line as git
    /// does.
    ///
    /// What would make it fail: a bound on the whole run (the first is killed), progress read by the
    /// line (it never ends one), or no bound at all (the second runs its 30 seconds and passes).
    #[test]
    fn a_command_is_cut_off_only_once_it_has_gone_quiet() {
        let quiet = Duration::from_secs(2);
        let mut moving = Command::new("sh");
        moving.args([
            "-c",
            "for i in 1 2 3 4 5 6 7 8; do printf 'at %s\\r' $i >&2; sleep 0.5; done; echo whole",
        ]);
        let out = output_while_heard(&mut moving, quiet).expect("it was moving all the time");
        assert_eq!(out.stdout, b"whole\n");
        assert!(out.stderr.ends_with(b"at 8\r"), "{:?}", out.stderr);

        let mut stalled = Command::new("sh");
        stalled.args(["-c", "printf 'at 1\\r' >&2; exec sleep 30"]);
        let why = output_while_heard(&mut stalled, quiet).expect_err("it stalled");
        assert_eq!(why, "`sh` made no progress for 2s and was killed");
    }

    /// **A command whose output something it left behind holds open still ends by its bound**, with
    /// what it said (SKEIN-2120). What would make this fail: the pipes waited for with no limit,
    /// which takes the thirty seconds the `sleep` lives.
    #[test]
    fn a_command_ends_by_its_bound_whatever_it_left_holding_its_output() {
        let dir = tempdir();
        let left = dir.join("left.pid");
        let mut sh = Command::new("sh");
        sh.arg("-c").arg(format!(
            "sleep 30 & echo $! > {}; echo said",
            left.display()
        ));
        let began = std::time::Instant::now();
        let ran = output_with_timeout_why(&mut sh, Duration::from_secs(1));
        let took = began.elapsed();
        let pid = probe::pid_in(&left).expect("the command wrote down what it left");
        assert!(probe::alive_named(pid, "sleep"), "nothing held the output");
        // SAFETY: `kill` has no memory effects, and the pid is the `sleep` this test started.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        assert!(took < Duration::from_secs(15), "it took {took:?}");
        assert_eq!(ran.unwrap().stdout, b"said\n");
    }

    /// **A machine that will not give skein a thread is an error, not a panic** (SKEIN-1823), and
    /// the command already started is stopped rather than left to run unread.
    ///
    /// `std::thread::spawn` panics on that refusal, and inside the server's blocking task the panic
    /// reached the person as a bare tokio `JoinError` — the post-login share's only way to fail
    /// that `share_outcome` does not word. The refusal is staged through [`REFUSE_THREADS`],
    /// because exhausting a real machine's threads takes the test runner down with it.
    ///
    /// What would make this fail: `start_thread(..)` answered with `.expect(..)` (the call panics
    /// and the test with it), the sentence losing its cause or its next step, or the `end_group`
    /// dropped from the refusal arm — then the script outlives the call and writes `done`.
    #[test]
    fn no_thread_to_read_a_command_is_said_and_the_command_is_stopped() {
        let dir = tempdir();
        let done = dir.join("done");
        let mut sh = Command::new("sh");
        sh.arg("-c")
            .arg(format!("sleep 1; touch {}", done.display()));
        REFUSE_THREADS.with(|r| r.set(true));
        let why = output_with_timeout_why(&mut sh, Duration::from_secs(30));
        REFUSE_THREADS.with(|r| r.set(false));
        let why = why.expect_err("no thread to read it with, so no output to return");
        assert!(why.contains("`sh` was started"), "{why}");
        assert!(
            why.contains(&std::io::Error::from_raw_os_error(libc::EAGAIN).to_string()),
            "the OS's own reason is missing: {why}"
        );
        assert!(why.contains("ask again once fewer are running"), "{why}");
        std::thread::sleep(Duration::from_secs(2));
        assert!(
            !done.exists(),
            "the command ran on after skein gave up reading it"
        );
    }

    /// The deadline ends what the command **started**, and not only the command (SKEIN-912).
    ///
    /// The test above proves the deadline holds, with `sleep` spawned directly — and a directly
    /// spawned `sleep` has no children, so it could never have caught this. `run_bounded`'s callers
    /// do not run leaf programs: they run `sbx`, `curl` and a model CLI, each of which starts work
    /// of its own, and killing the pid this side recorded left that work with `ppid` 1 and nothing
    /// that would ever reap it. A shell that backgrounds a `sleep` is the smallest command with
    /// that shape, and it reproduces under any `/bin/sh` rather than only under a forking one.
    #[test]
    fn a_deadline_ends_what_the_command_started_and_not_only_the_command() {
        let dir = tempdir();
        let pidfile = dir.join("grandchild.pid");
        let script = format!("sleep 30 & echo $! > {}; wait", pidfile.display());

        let began = std::time::Instant::now();
        let running = std::thread::spawn(move || {
            let mut sh = Command::new("sh");
            sh.arg("-c").arg(&script);
            output_with_timeout_why(&mut sh, Duration::from_secs(3))
        });

        // PRESENT first: an absence that was never a presence proves nothing (SKEIN-833). The
        // observation is itself deadlined against the call above, so a box too slow to see the
        // grandchild before the kill fails here and says so, instead of passing the second half
        // against a process that was never there.
        let grandchild = loop {
            if let Some(pid) = probe::pid_in(&pidfile) {
                break pid;
            }
            assert!(
                began.elapsed() < Duration::from_secs(2),
                "the command never wrote the pid of what it started, so nothing below was observed"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        // Waited for rather than read once: the pid is written before the fork has exec'd `sleep`
        // (SKEIN-967), and the wait is inside the same two seconds as the pidfile's.
        assert!(
            probe::became_within(
                grandchild,
                "sleep",
                Duration::from_secs(2).saturating_sub(began.elapsed())
            ),
            "pid {grandchild} was not a running `sleep` before the deadline, so this run proves \
             nothing about what the deadline ends"
        );
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "the grandchild was seen only after the deadline could already have fired"
        );

        let why = running
            .join()
            .expect("the bounded call panicked")
            .expect_err("a 30s sleep cannot finish inside 3s");
        assert!(why.contains("did not finish within 3s"), "{why}");

        assert!(
            probe::gone_within(grandchild, "sleep", Duration::from_secs(2)),
            "the shell was killed and the `sleep 30` it started (pid {grandchild}) outlived it"
        );
    }

    /// A forwarded interrupt reaches **every** bounded child, and not only the first.
    ///
    /// The end-to-end half of this is `tests/interrupt_forwarding.rs`, which drives the real
    /// `skein` under a real `SIGINT`. The CLI runs one bounded child at a time, so that test proves
    /// the table works for ONE entry and says nothing about the rest of it — a single global slot
    /// would pass it, and a single global slot is the design this rules out. Here there are two
    /// children in flight at once and a table with room for exactly two, so the third claim is the
    /// documented overflow as well.
    ///
    /// **Against a table of its own, not [`FORWARD_TO`]**, and that is not a convenience. The real
    /// table is shared by every test in this process, and the first version of this test — which
    /// signalled it — killed the bounded children of the two tests running beside it. What is under
    /// test is the algorithm: distinct slots for distinct children, and a fan-out that reaches all
    /// of them. That `run_bounded` hands it [`FORWARD_TO`] is one line, and the end-to-end test
    /// proves that line for one entry.
    ///
    /// Called as an ordinary function rather than delivered as a signal, for the same reason:
    /// raising a real `SIGINT` here would set `INTERRUPTED` for every other test sharing the
    /// process, after which the next `run_bounded` anywhere in the binary cancels its child and
    /// ends the whole run.
    #[test]
    fn a_forwarded_signal_reaches_every_bounded_child_and_not_only_the_first() {
        use std::os::unix::process::CommandExt as _;
        use std::sync::atomic::AtomicI32;
        let dir = tempdir();
        let mut children = Vec::new();
        let mut pidfiles = Vec::new();
        for n in 0..2 {
            let pidfile = dir.join(format!("grandchild-{n}.pid"));
            let child = Command::new("sh")
                .arg("-c")
                .arg(format!("sleep 30 & echo $! > {}; wait", pidfile.display()))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                // Exactly as `run_bounded` spawns: its own group, which is what the table names.
                .process_group(0)
                .spawn()
                .expect("start a shell that backgrounds work");
            pidfiles.push(pidfile);
            children.push(child);
        }
        let table: [AtomicI32; 2] = std::array::from_fn(|_| AtomicI32::new(0));
        let taken: Vec<Option<usize>> = children
            .iter()
            .map(|child| claim_slot(&table, child.id() as libc::pid_t))
            .collect();
        assert_eq!(
            taken,
            vec![Some(0), Some(1)],
            "two children in flight did not get two slots, so one of them is invisible to the \
             handler however the fan-out below behaves"
        );
        assert_eq!(
            claim_slot(&table, 999_999),
            None,
            "a full table handed out a slot it did not have, which is a child's group overwritten \
             by another child's — the one outcome worse than not forwarding at all"
        );

        // PRESENT first, and both of them (SKEIN-833). An absence of the SECOND grandchild that
        // was never a presence is exactly the vacuous pass a one-slot table would want.
        let began = std::time::Instant::now();
        let grandchildren: Vec<i32> = pidfiles
            .iter()
            .map(|pidfile| loop {
                if let Some(pid) = probe::pid_in(pidfile) {
                    break pid;
                }
                assert!(
                    began.elapsed() < Duration::from_secs(5),
                    "{} was never written, so nothing below was observed",
                    pidfile.display()
                );
                std::thread::sleep(Duration::from_millis(10));
            })
            .collect();
        // Waited for rather than read once: `$!` is written before the fork has exec'd `sleep`, so
        // a single read can find it still named `sh` (SKEIN-967).
        for pid in &grandchildren {
            assert!(
                probe::became_within(*pid, "sleep", Duration::from_secs(5)),
                "pid {pid} was not a running `sleep` before the signal, so this run proves nothing \
                 about what a forwarded interrupt ends"
            );
        }

        assert!(
            signal_groups(&table, libc::SIGKILL),
            "two children were registered and the fan-out reached no group at all"
        );

        for (n, pid) in grandchildren.iter().enumerate() {
            assert!(
                probe::gone_within(*pid, "sleep", Duration::from_secs(2)),
                "child {n} of 2: the `sleep 30` at pid {pid} outlived a signal sent to every \
                 registered group, so a Ctrl-C reaches some bounded children and not others"
            );
        }

        for mut child in children {
            let _ = child.wait();
        }
    }

    #[test]
    fn ages_read_the_way_the_fleet_says_them() {
        assert_eq!(ago(0), "0s ago");
        assert_eq!(ago(59), "59s ago");
        assert_eq!(ago(60), "1m ago");
        assert_eq!(ago(3599), "59m ago");
        assert_eq!(ago(3600), "1h ago");
        assert_eq!(ago(86_399), "23h ago");
        assert_eq!(ago(86_400), "1d ago");
        // A clock that moved backwards must not render "-3s ago" on the board.
        assert_eq!(ago(-5), "0s ago");
    }

    /// A cap is a display concern, so it must not be able to fail — and as a byte slice it could.
    ///
    /// The journal that found this was an ordinary one: long enough to cut, with an `…` where the
    /// cut landed. `&s[s.len() - 4000..]` then aborted the thread doing the cutting rather than the
    /// request that asked, so the whole cockpit lost a worker to one box's punctuation.
    #[test]
    fn a_cap_falls_between_characters_however_wide_they_are() {
        assert_eq!(keep_tail("short", 10), "short");
        assert_eq!(keep_tail("abcdefghij", 4), "…ghij");
        // The head is what goes; `clip` is the same rule from the other end.
        assert_eq!(clip("abcdefghij", 4), "abcd…");
        // Multi-byte, and cut at every offset through it: each one is a byte index the naive slice
        // would have panicked on, and the answer is always a whole character.
        let wide = "…é日本語…ü";
        for max in 0..=wide.chars().count() + 2 {
            let out = keep_tail(wide, max);
            assert!(
                wide.ends_with(out.trim_start_matches('…')),
                "the tail is kept whole at {max}: {out}"
            );
        }
        // The shape that panicked, reproduced: an ellipsis straddling the cut.
        let journal = format!("{}… did: reset onto master", "x".repeat(5000));
        let out = keep_tail(&journal, 4000);
        assert_eq!(
            out.chars().count(),
            4001,
            "the marker plus the cap: {out:.40}"
        );
        assert!(out.ends_with("did: reset onto master"));
    }

    #[test]
    fn valid_name_guards_paths() {
        assert!(valid_name("thing-feature"));
        assert!(valid_name("box_123"));
        for bad in ["", "../etc", "a/b", "a\\b", "..", "x..y", "a\0b"] {
            assert!(!valid_name(bad), "should reject {bad:?}");
        }
        assert!(!valid_name(&"x".repeat(200)));
    }

    /// A box named `.skein` would be created at the path skein keeps its own substrate at, and
    /// then be invisible to everything that tells a box from the substrate.
    ///
    /// The concrete change that makes this fail is removing `!name.starts_with('.')` from
    /// [`valid_name`] — which is exactly the state this repo shipped in for two releases, while
    /// two comments in `fleet/disk.rs` asserted the opposite (SKEIN-742).
    ///
    /// The bite is not the collision on its own. `fleet::live_box_names` drops dotted entries, and
    /// `fleet::substrate_strays` subtracts that list from what is under `.skein` to decide what is
    /// unattributed — so a live box whose name began with a dot would have its own directories
    /// reported to the owner as strays, under a copyable `rm -rf`. The advice would be wrong in
    /// the most expensive direction advice can be wrong.
    ///
    /// `.` and `..` are in here too, because this rule replaced the narrower all-dots one and the
    /// point of the replacement is that it loses nothing.
    #[test]
    fn a_name_that_would_shadow_the_substrate_is_not_a_box_name() {
        for shadow in [".skein", ".mybox", ".", "..", ".."] {
            assert!(
                !valid_name(shadow),
                "{shadow:?} was accepted as a box name. A box created under it sits where the \
                 substrate lives, and every filter that tells the two apart drops it — so it \
                 would not appear in the disk map, and `substrate_strays` would offer the owner \
                 an `rm -rf` for a running box's own build output"
            );
        }
        // A dot that is not leading is ordinary: `slug` produces them from branch names like
        // `v1.2`, so rejecting those would rename real boxes.
        for real in ["a.b", "repo-v1.2", "thing_1.0-x"] {
            assert!(valid_name(real), "{real:?} is a shape `slug` produces");
        }
    }

    /// A box name reaches a shell, so the characters a shell reads must not be in one.
    ///
    /// The first entry is not a hypothetical: fed to the fleet liveness sweep's generated shell,
    /// the old rule let it generate `answered="$answeredx"; id; echo " ";` — a command substitution
    /// that ran. That generator has since been deleted (SKEIN-615), so the proof cannot be re-run
    /// against it; what it established about this allow-list is why the list is here. Every entry
    /// below is a metacharacter of the shell the generated scripts are written in, and the concrete
    /// change that makes this fail is putting the old deny-list back.
    #[test]
    fn a_name_that_a_shell_would_read_as_more_than_a_word_is_refused() {
        for hostile in [
            r#"x"; id; echo ""#, // proven to execute through the sweep shell, since deleted
            "a$(id)b",
            "a`id`b",
            "a;id",
            "a b",
            "a'b",
            "a|b",
            "a&b",
            "a>b",
            "a*b",
            "a~b",
            "-rf", // argv-parses as a flag
            ".",   // `Path::join(".")` is the parent directory
        ] {
            assert!(
                !valid_name(hostile),
                "a shell reads {hostile:?} as more than one word, so it is not a box name"
            );
        }
        // And the class every real name is already in stays accepted, or this fix would have
        // renamed the fleet. These are the shapes a box's key has.
        for real in [
            "gadget-demo-invoice-line-numbering",
            "example-work",
            "PROJ-S8",
            "bridge-one-two-master",
            "box_123",
            "a.b-c_d",
        ] {
            assert!(valid_name(real), "{real:?} is a name skein makes");
        }
    }

    /// **A string becomes a [`Name`] only by passing the check** (SKEIN-537), so a sink that takes
    /// `&Name` cannot be handed a path escape or a shell word. That the field cannot be filled by
    /// hand is the example on [`Name`] that must not compile; this is the other half, that the constructor
    /// refuses what `valid_name` refuses and keeps what it keeps.
    ///
    /// **What would make this fail:** `Name::new` building its value without asking
    /// [`valid_name`], or `valid_name` losing its `..` rule — `x..y` and `../etc` then come back
    /// as names.
    #[test]
    fn a_string_becomes_a_name_only_by_passing_the_check() {
        for bad in [
            "", "../etc", "x..y", "a/b", "-rf", ".skein", "a$(id)b", "a b",
        ] {
            assert_eq!(
                Name::new(bad),
                None,
                "{bad:?} became a Name, so every sink that trusts the type would take it"
            );
        }
        for good in ["skein-update", "web-main", "a.b-c_d"] {
            let name = Name::new(good).expect("a name valid_name accepts");
            assert_eq!(name.as_str(), good, "the check changed the name it passed");
        }
    }

    /// The property the board's tick depends on: however many callers arrive together, the sandbox
    /// is asked once. Check-then-act gave every browser tab its own subprocess, because the answer
    /// was only remembered once the first one returned.
    #[test]
    fn concurrent_callers_ask_the_sandbox_once_between_them() {
        static GATE: Gate<u32> = Gate::new();
        static ASKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        GATE.invalidate();
        ASKS.store(0, std::sync::atomic::Ordering::Relaxed);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    GATE.get(Duration::from_secs(60), || {
                        ASKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        // Long enough that the others are certainly waiting on the lane rather
                        // than having missed each other by luck.
                        std::thread::sleep(Duration::from_millis(50));
                        Some(1)
                    })
                });
            }
        });
        assert_eq!(
            ASKS.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "eight simultaneous callers must cost one subprocess, not eight"
        );
    }

    /// What a caller pays when the sandbox is wedged. Measured against a hung sbx daemon, a board
    /// refresh walked four gates in series and took 31 seconds to hand back the answers it already
    /// had — so the property is that ageing out costs the caller *nothing* once the gate holds one.
    #[test]
    fn an_aged_out_answer_is_served_at_once_and_refreshed_behind_the_caller() {
        static GATE: Gate<u32> = Gate::new();
        static ASKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        use std::sync::atomic::Ordering::Relaxed;
        const HUNG: Duration = Duration::from_millis(300);
        let fresh = Duration::from_millis(20);
        GATE.invalidate();
        ASKS.store(0, Relaxed);

        // Cold: nothing to serve, so this caller does have to wait.
        assert_eq!(GATE.get(fresh, || Some(1)), Some(1));
        assert_eq!(
            ASKS.load(Relaxed),
            0,
            "the cold ask is the one under test next"
        );

        // Now aged out, with the sandbox hung. The caller must not wait on it.
        std::thread::sleep(fresh * 2);
        let began = std::time::Instant::now();
        let answer = GATE.get(fresh, || {
            ASKS.fetch_add(1, Relaxed);
            std::thread::sleep(HUNG);
            Some(2)
        });
        assert_eq!(
            answer,
            Some(1),
            "the remembered answer, not a wait for a new one"
        );
        assert!(
            began.elapsed() < HUNG / 2,
            "a stale gate must not make its caller sit out the timeout: waited {:?}",
            began.elapsed()
        );

        // …and the refresh really did run, so the *next* caller finds a fresh answer.
        std::thread::sleep(HUNG * 2);
        assert_eq!(
            ASKS.load(Relaxed),
            1,
            "exactly one refresh, behind the caller"
        );
        assert_eq!(
            GATE.get(fresh, || Some(3)),
            Some(2),
            "refreshed to the new value"
        );
    }

    /// A failed ask serves the last good answer, and an empty answer is an answer.
    ///
    /// Moved here from the `sbx ls` listing it was written for (SKEIN-1513), because the behaviour
    /// is the gate's and the liveness sweep and the resource figures still lean on it: a failure
    /// must not report the fleet gone, or the board blanks itself on one slow tick.
    #[test]
    fn a_failed_ask_serves_the_last_good_answer_and_an_empty_one_replaces_it() {
        // A minute, so nothing here ages out mid-test: what is under test is which answer the gate
        // hands back, not when it decides to ask again. Every `get` is preceded by an `invalidate`,
        // so nothing carries between cases.
        let long = Duration::from_secs(60);
        static GATE: Gate<Vec<String>> = Gate::new();
        GATE.invalidate();

        assert_eq!(
            GATE.get(long, || Some(vec!["live-box".into()]))
                .unwrap()
                .len(),
            1
        );
        assert!(!GATE.degraded());

        GATE.invalidate();
        assert_eq!(GATE.get(long, || None).unwrap()[0], "live-box");
        assert!(GATE.degraded());

        // An empty answer replaces last-known-good, and what was there does not come back the next
        // time the ask fails.
        GATE.invalidate();
        assert!(GATE.get(long, || Some(vec![])).unwrap().is_empty());
        assert!(!GATE.degraded());
        GATE.invalidate();
        assert!(GATE.get(long, || None).unwrap().is_empty());
        assert!(GATE.degraded());
    }

    /// The exception, and why it is one: `invalidate` means skein has just *changed* the thing being
    /// asked about, so the remembered answer is wrong rather than merely old. Serving it while a
    /// refresh ran behind would show a box as stopped immediately after starting it.
    #[test]
    fn a_gate_skein_has_invalidated_makes_its_caller_wait_for_the_truth() {
        static GATE: Gate<u32> = Gate::new();
        let fresh = Duration::from_millis(20);
        GATE.invalidate();
        assert_eq!(GATE.get(fresh, || Some(1)), Some(1));

        GATE.invalidate();
        assert_eq!(
            GATE.get(fresh, || Some(2)),
            Some(2),
            "an invalidated gate must return what it just asked for, not what it remembered"
        );
    }

    /// The race SKEIN-1883 names: a refresh already running behind a caller when skein invalidates
    /// the gate finishes afterwards. Clearing the clock alone let that refresh re-arm it with the
    /// figure it took before the change, and the next caller, who was meant to wait for the truth,
    /// was handed that figure instead.
    ///
    /// Deterministic rather than timed: the refresh is held inside its closure by a barrier until
    /// the invalidate has happened, and let go only then.
    ///
    /// **What would make this fail:** `ask` storing its answer without comparing the generation it
    /// began under, or `invalidate` not bumping it. The refresh then re-arms the clock with `2`, and
    /// the next caller is handed `2` (remembered, or served stale while it refreshes) instead of
    /// asking for `3`.
    #[test]
    fn a_refresh_begun_before_an_invalidate_does_not_hand_its_figure_to_the_next_caller() {
        use std::sync::{Arc, Barrier};
        static GATE: Gate<u32> = Gate::new();
        let fresh = Duration::from_millis(20);
        GATE.invalidate();
        assert_eq!(GATE.get(fresh, || Some(1)), Some(1));
        std::thread::sleep(fresh * 2);

        // Aged out, so this caller is served `1` and the refresh runs behind it, held open.
        let started = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let (s, r) = (started.clone(), release.clone());
        let served = GATE.get(fresh, move || {
            s.wait();
            r.wait();
            Some(2)
        });
        assert_eq!(served, Some(1), "an aged-out gate serves what it has");
        started.wait();

        // skein changes the thing being asked about while that refresh is still running.
        GATE.invalidate();
        release.wait();

        assert_eq!(
            GATE.get(fresh, || Some(3)),
            Some(3),
            "the next caller after an invalidate was handed the figure a refresh took before it"
        );
    }

    /// **The first ask of all is kept as the last answer though an invalidate overtook it, and is asked
    /// again** (SKEIN-2158): a caller that waits for nothing has a figure from then on, however often
    /// boxes start meanwhile.
    ///
    /// **What would make this fail:** `settle` dropping an answer from before an invalidate when there
    /// is no other, or arming the clock with it.
    #[test]
    fn a_first_answer_overtaken_by_an_invalidate_is_known_and_still_owed() {
        static GATE: Gate<u32> = Gate::new();
        let fresh = Duration::from_secs(600);
        let taken = GATE.get(fresh, || {
            GATE.invalidate();
            Some(1)
        });
        assert_eq!(taken, Some(1));
        assert_eq!(GATE.last_good(), Some(1), "the only answer was dropped");
        assert_eq!(GATE.remembered(fresh), None, "it was called current");
    }

    /// **A refresh that panicked, or was refused a thread, is a failed ask: the old answer is served
    /// as degraded, and the question is asked again** (SKEIN-2080).
    ///
    /// What would make it fail: `refreshing` cleared by the refresh's last line rather than by
    /// [`Held`] (the gate then serves `1` until the server restarts, and calls it current), or
    /// either end not counted as a failure.
    #[test]
    fn a_refresh_that_panicked_or_got_no_thread_is_asked_again() {
        fn poll(what: &str, done: impl Fn() -> bool) {
            let until = std::time::Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(std::time::Instant::now() < until, "{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let fresh = Duration::from_millis(20);
        let aged = || std::thread::sleep(fresh * 5);

        static PANICKED: Gate<u32> = Gate::new();
        assert_eq!(PANICKED.get(fresh, || Some(1)), Some(1));
        aged();
        let served = PANICKED.get(fresh, || panic!("the refresh this test breaks"));
        assert_eq!(served, Some(1));
        poll("a panicked refresh was not said to have failed", || {
            PANICKED.degraded()
        });
        poll("nothing was asked again after a refresh panicked", || {
            PANICKED.get(fresh, || Some(2)) == Some(2)
        });
        assert!(!PANICKED.degraded());

        static REFUSED: Gate<u32> = Gate::new();
        assert_eq!(REFUSED.get(fresh, || Some(1)), Some(1));
        aged();
        REFUSE_THREADS.with(|refuse| refuse.set(true));
        let served = REFUSED.get(fresh, || Some(2));
        REFUSE_THREADS.with(|refuse| refuse.set(false));
        assert_eq!(served, Some(1));
        assert!(
            REFUSED.degraded(),
            "a refresh that never ran was not said to have failed"
        );
        poll("nothing was asked again after a thread was refused", || {
            REFUSED.get(fresh, || Some(3)) == Some(3)
        });
    }

    /// **A flag taken for a piece of work is let go when that work panics**, which is what the
    /// producer of the live board, its gauges, the jobs list and the update check lean on.
    ///
    /// What would make it fail: [`Held`] not clearing its flag when its work panics, `take` handing
    /// out a flag that is held, or a take that is refused letting go of it.
    #[test]
    fn a_held_flag_is_let_go_when_its_work_panics() {
        static OUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let held = Held::take(&OUT).expect("nothing holds it yet");
        assert!(Held::take(&OUT).is_none(), "two pieces of work held it");
        assert!(
            Held::take(&OUT).is_none(),
            "a take that was refused let go of the flag"
        );
        let work = std::thread::spawn(move || {
            let _held = held;
            panic!("the work this test breaks");
        });
        assert!(work.join().is_err());
        assert!(
            Held::take(&OUT).is_some(),
            "the flag stayed set after a panic"
        );
    }

    /// The property that lets a struggling daemon recover: consecutive failures space the attempts
    /// out instead of re-arming at the same interval, and one success puts it straight back.
    #[test]
    fn repeated_failure_asks_less_often_and_success_restores_the_cadence() {
        static GATE: Gate<u32> = Gate::new();
        let gate = &GATE;
        gate.invalidate();
        let fresh = Duration::from_millis(100);
        assert_eq!(gate.interval(fresh), fresh, "healthy: ask at the full rate");

        for expected in [200u64, 400, 800] {
            gate.invalidate();
            gate.get(fresh, || None);
            assert_eq!(gate.interval(fresh), Duration::from_millis(expected));
        }
        // Capped, so a daemon that comes back is still noticed within half a minute.
        for _ in 0..20 {
            gate.invalidate();
            gate.get(fresh, || None);
        }
        assert_eq!(gate.interval(fresh), GATE_MAX_INTERVAL);

        gate.invalidate();
        gate.get(fresh, || Some(7));
        assert_eq!(gate.interval(fresh), fresh);
    }

    #[test]
    fn age_buckets() {
        assert!(sb(&secs_ago(5)).age(chrono::Utc::now()).ends_with("s ago"));
        assert!(sb(&secs_ago(120))
            .age(chrono::Utc::now())
            .ends_with("m ago"));
        assert!(sb(&secs_ago(7200))
            .age(chrono::Utc::now())
            .ends_with("h ago"));
        assert_eq!(sb("nope").age(chrono::Utc::now()), "?");
    }

    /// **A pasted line reads back as the words it was made of**, in every shell here that a person
    /// may paste it into, and a word that needs no quotes has none (SKEIN-463).
    ///
    /// What would make it fail: a character a shell reads something into let through bare, such as
    /// `~`, `=`, `*` or `$`; an empty word written as nothing; or every word quoted again.
    #[test]
    fn a_pasted_line_reads_back_as_its_words_and_quotes_only_what_needs_it() {
        assert_eq!(
            paste_words([
                "create",
                "--name",
                "skein-fleet",
                "-p",
                "7878:7878",
                "/a/b_c.d"
            ]),
            "create --name skein-fleet -p 7878:7878 /a/b_c.d"
        );
        let mut words: Vec<String> = [
            "",
            " ",
            "a b",
            "it's",
            "'",
            "''",
            "\"q\"",
            "$HOME",
            "${HOME}",
            "$(echo no)",
            "`echo no`",
            ";",
            "a;b",
            "&",
            "|",
            "<",
            ">",
            "2>x",
            "(a)",
            "a(b)",
            "{a,b}",
            "~",
            "~root",
            "a:~",
            "a=~",
            "=",
            "=sh",
            "a=b",
            "--name=x",
            "%",
            "%1",
            "*",
            "?",
            "/*",
            "[a-z]",
            "/et[c]",
            "!",
            "!!",
            "a!b",
            "it's!b",
            "^",
            "^a^b",
            "a^b",
            "#",
            "a#b",
            "\\",
            "a\\b",
            "\\n",
            "a\nb",
            "a\n",
            "\t",
            "-",
            "--",
            "-n",
            "@",
            "+",
            ",",
            ".",
            "..",
            ":",
            "if",
            "then",
            "done",
            "time",
            "repeat",
            "é",
            "\u{a0}",
        ]
        .map(String::from)
        .to_vec();
        // Every printable character alone, first, last and in the middle.
        for c in (0x20u8..0x7f).map(char::from) {
            words.extend([
                format!("{c}"),
                format!("{c}a"),
                format!("a{c}"),
                format!("a{c}a"),
            ]);
        }
        let line = format!("printf '%s\\0' {}", paste_words(&words));
        // zsh is not on every machine; `-f` keeps it from reading a person's own files.
        for (shell, args) in [
            ("sh", &["-c"][..]),
            ("bash", &["-c"][..]),
            ("bash", &["-O", "extglob", "-c"][..]),
            ("zsh", &["-f", "-c"][..]),
            ("zsh", &["-f", "-o", "extendedglob", "-c"][..]),
            ("zsh", &["-f", "-o", "magicequalsubst", "-c"][..]),
        ] {
            let out = match std::process::Command::new(shell)
                .args(args)
                .arg(&line)
                .output()
            {
                Err(e) if shell == "zsh" && e.kind() == std::io::ErrorKind::NotFound => continue,
                out => out.unwrap(),
            };
            let mut read: Vec<String> = String::from_utf8(out.stdout)
                .unwrap()
                .split('\0')
                .map(String::from)
                .collect();
            assert_eq!(read.pop().as_deref(), Some(""), "{shell} {args:?}: {line}");
            assert_eq!(read, words, "{shell} {args:?}");
        }
    }

    #[test]
    fn sh_quote_escapes() {
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("x'; rm -rf ~"), "'x'\\''; rm -rf ~'");
    }

    #[test]
    fn shorten_replaces_home() {
        // The home is handed in: pinned in `$HOME` instead, it moved every `~` and `git config
        // --global` of the tests running beside this one, which do not take the lock (SKEIN-1868).
        assert_eq!(
            shorten_under("/home/me/work/x", Some("/home/me")),
            "~/work/x"
        );
        assert_eq!(shorten_under("/other/x", Some("/home/me")), "/other/x");
    }

    #[test]
    fn safe_component_caps_length_but_keeps_extension() {
        let long = format!("{}.mp4", "n".repeat(200));
        let s = safe_component(&long);
        assert_eq!(s.chars().count(), 80);
        assert!(
            s.ends_with(".mp4"),
            "extension tells the agent the type: {s}"
        );
        // a multibyte name must truncate on a char boundary, never panic
        let s = safe_component(&format!("{}.pdf", "é".repeat(120)));
        assert_eq!(s.chars().count(), 80);
        assert!(s.ends_with(".pdf"));
    }

    #[test]
    fn safe_component_keeps_readable_names() {
        // letters of any script survive; only the shell/path-hostile characters collapse to '-'
        assert_eq!(safe_component("née deed.pdf"), "née-deed.pdf");
        assert_eq!(safe_component("契約書.docx"), "契約書.docx");
        assert_eq!(safe_component("a'b\"c;d|e$f*g.txt"), "a-b-c-d-e-f-g.txt");
        assert_eq!(safe_component(".hidden"), "hidden");
    }

    #[test]
    fn pct_decode_recovers_unicode_filenames() {
        assert_eq!(pct_decode("n%C3%A9e%20deed.pdf"), "née deed.pdf");
        assert_eq!(pct_decode("plain.txt"), "plain.txt");
        assert_eq!(pct_decode("100%"), "100%"); // dangling escape left verbatim
        assert_eq!(pct_decode("a%zz"), "a%zz");
    }

    /// **A link a box planted at a temporary name is never written through** (SKEIN-1320).
    ///
    /// A link is planted at the first name the write picks, as [`temp_name`] makes it, the moment it
    /// is picked: the write leaves the link and what it names alone, and takes the next name. What
    /// would make it fail: the temporary opened as `File::create` opens it (the victim is written), or
    /// through a link by any other means.
    #[test]
    fn a_link_at_a_temporary_name_is_never_written_through() {
        let dir = tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep").unwrap();
        let mut picked = Vec::new();
        let path = dir.join("thing.json");
        let wrote = placed_by(&path, dir, b"{\"new\":true}", true, || {
            let name = temp_name();
            if picked.is_empty() {
                std::os::unix::fs::symlink(&victim, dir.join(&name)).unwrap();
            }
            picked.push(name.clone());
            name
        });
        assert_eq!(wrote, Ok(true));
        assert_eq!(picked.len(), 2, "the planted name was not passed over");
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"new\":true}");
        assert!(std::fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_file());
    }

    /// **A failed atomic write leaves nothing behind.** The flush adds ways to fail after the
    /// temporary exists, and a temporary nothing will ever rename into place is litter nothing
    /// will ever clean up either.
    #[test]
    fn a_failed_atomic_write_leaves_no_temp_behind() {
        let dir = tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        let path = dir.join("thing.json");
        write_atomic(&path, dir, b"{\"kept\":true}").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"kept\":true}");

        // The one failure a caller can provoke without a broken disk: a target that cannot be
        // renamed onto, because it is a non-empty directory.
        let occupied = dir.join("occupied");
        std::fs::create_dir_all(occupied.join("child")).unwrap();
        assert!(write_atomic(&occupied, dir, b"x").is_err());
        let leftovers: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".skein.tmp."))
            .collect();
        assert!(
            leftovers.is_empty(),
            "a failed atomic write left its temp file behind: {leftovers:?}"
        );
    }

    /// **A write made once is never replaced: the first writer's bytes stay, and the second is
    /// told `false` and leaves no temp behind** (SKEIN-1564).
    ///
    /// What would make it fail: [`write_once`] renaming over what is there (the second's bytes
    /// win, and it is told it wrote), or its refused temp left in the directory.
    #[test]
    fn a_write_made_once_keeps_the_first_and_tells_the_second() {
        let dir = tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        let path = dir.join("answer.json");
        assert_eq!(write_once(&path, dir, b"first"), Ok(true));
        assert_eq!(write_once(&path, dir, b"second"), Ok(false));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        let names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["answer.json"]);
    }

    /// **"Not there" and "there and unreadable" are different answers.**
    ///
    /// The one distinction `read_to_string(..).ok().and_then(|t| from_str(&t).ok())` destroys, and
    /// the reason it destroys anything: every caller of it is a read-modify-write, so the answer it
    /// gives to the second case is written back over the file it could not read.
    #[test]
    fn a_json_file_that_is_missing_is_not_one_that_is_unreadable() {
        let dir = tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        let path = dir.join("list.json");

        assert_eq!(
            read_json_or_why::<Vec<String>>(&path).unwrap(),
            None,
            "a file nobody has written yet has to be readable as an empty opinion"
        );

        fs::write(&path, b"[\"alpha\"]").unwrap();
        assert_eq!(
            read_json_or_why::<Vec<String>>(&path).unwrap(),
            Some(vec!["alpha".to_string()])
        );

        // The crash artifact, exactly: present, zero-length, unparseable.
        fs::write(&path, b"").unwrap();
        let why = read_json_or_why::<Vec<String>>(&path)
            .expect_err("a zero-length file was read as a list");
        assert!(
            why.contains("list.json"),
            "the reason has to name the file somebody must go and look at: {why}"
        );
    }
}

/// `a`, `a and b`, `a, b and c` — a list a person reads rather than one a machine prints.
pub fn and_list(parts: &[String]) -> String {
    match parts.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

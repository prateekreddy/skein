//! Every lock skein takes on a file, and the one way to take it (SKEIN-1516, SKEIN-966).
//!
//! A [`Lock`] is made only here, so its path is one of the functions below: the lock beside a
//! file under the home, a box's inbox or outbox lock, an install lease, or a repo's own. [`hold`] runs a closure under one, [`hold_within`] gives up after a wait, and [`take`]
//! hands back a guard for a holder that keeps it across many steps ([`take_within`] gives up too). [`try_take`] is the one test
//! of a lock on a file already open: `volume::seal`'s partial files, which lie beside the destination
//! a person named rather than under the home, and a box's root, which its start holds from one
//! program to the next (`fleet::boxstart`). [`update_json`] is the read-change-write
//! of a JSON file under the lock beside it, for the files whose module has no lock of its own.
//! Every lock is `std`'s `File::lock`, an exclusive `flock`; `clippy.toml` refuses the lock methods
//! anywhere but here.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A lock file's path, made only by this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock(PathBuf);

impl Lock {
    /// Where the lock file is, for a sentence and for a test that holds it from outside.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// The lock the row of `path` in [`super::belongs`] names, for box or repo `name`.
fn of(home: &Path, path: &str, name: &str) -> Lock {
    let lock = super::belongs::row(path).and_then(|row| row.lock);
    Lock(home.join(lock.expect("a row with a lock").replace("{}", name)))
}

/// The lock every read-change-write of `config.json` is done under: `.config.lock`.
pub fn config(home: &Path) -> Lock {
    of(home, "home/config.json", "")
}

/// The lock every change to `repos.json` is done under: `.repos.lock`.
pub fn repos(home: &Path) -> Lock {
    of(home, "home/repos.json", "")
}

/// The lock every change to `identities.json` is done under: `.identities.json.lock`, the name
/// [`update_json`] gave it when that took it.
pub fn identities(home: &Path) -> Lock {
    of(home, "home/identities.json", "")
}

/// The lock every change to `versions.json` is done under: `.versions.json.lock`, the name
/// [`update_json`] gave it when that took it.
pub fn versions(home: &Path) -> Lock {
    of(home, "home/versions.json", "")
}

/// The lock every change to `restarts.json` is done under: `.restarts.json.lock`.
pub fn restarts(home: &Path) -> Lock {
    of(home, "home/restarts.json", "")
}

/// The lock every change to `connections.json` is done under: `.connections.json.lock`.
pub fn connections(home: &Path) -> Lock {
    of(home, "home/connections.json", "")
}

/// The lock the agent tokens still to be revoked are changed under: `.tracking-revocations.lock`.
pub fn tracking_revocations(home: &Path) -> Lock {
    of(home, "home/tracking-revocations", "")
}

/// The lock what skein's agents are called at a tracker is changed under: `.tracking-names.lock`.
pub fn tracking_names(home: &Path) -> Lock {
    of(home, "home/tracking-names", "")
}

/// The lock every change to the rules is done under: `rules/.lock`.
pub fn rules(home: &Path) -> Lock {
    of(home, "home/rules/{}.jsonl", "")
}

/// The locks of the home's per-box writers and of every store's settings, where no box can reach
/// them: `locks/`.
///
/// **A box's lock files stay when it is gone.** They are empty, and removing one that somebody waits on
/// would give one lock two holders: the waiter gets the removed file's, and the next to ask makes the
/// file again and gets that one's.
fn per_box(home: &Path) -> PathBuf {
    home.join("locks")
}

/// The lock one box's inbox is written under: `locks/inbox/<name>.lock`.
pub fn inbox(home: &Path, name: &str) -> Lock {
    of(home, "home/boxes/{}/inbox", name)
}

/// The lock one box's outbox is copied under: `locks/outbox/<name>.lock`.
pub fn outbox(home: &Path, name: &str) -> Lock {
    of(home, "home/outbox/{}", name)
}

/// The lock one box is started under, by whichever process starts it: `locks/start/<name>.lock`
/// (`fleet::hold_start`).
pub fn box_start(home: &Path, name: &str) -> Lock {
    of(home, "home/starts/{}.starting", name)
}

/// The lock one box's GitHub tokens are refreshed under: `locks/refresh/<name>.lock`
/// (`gitgate::refresh_tokens`).
pub fn box_tokens(home: &Path, name: &str) -> Lock {
    of(home, "home/boxes/{}/git-tokens", name)
}

/// The lock the boxes of repo `id`, moved here, are started under: `locks/arrival/<id>.lock`
/// (`repos::finish_arrival`).
pub fn arrival(home: &Path, id: &str) -> Lock {
    Lock(per_box(home).join("arrival").join(format!("{id}.lock")))
}

/// The lease one install for one box is held under: `locks/install/<name>/<id>.lock`.
pub fn install_lease(home: &Path, name: &str, id: &str) -> Lock {
    Lock(
        per_box(home)
            .join("install")
            .join(name)
            .join(format!("{id}.lock")),
    )
}

/// The lock a clone of repo `id`'s mirror is made under, beside the mirror and not in it, because
/// a repair deletes the mirror's directory: `repos/<id>/.mirror.lock`.
pub fn repo_mirror(home: &Path, id: &str) -> Lock {
    Lock(super::home::repo(home, id).join(".mirror.lock"))
}

/// The lock a fetch of repo `id`'s mirror is done under: `repos/<id>/.mirror-fetch.lock`.
pub fn repo_mirror_fetch(home: &Path, id: &str) -> Lock {
    Lock(super::home::repo(home, id).join(".mirror-fetch.lock"))
}

/// The lock repo `id`'s master copy is made under, beside it: `repos/<id>/.master.lock`.
pub fn repo_master(home: &Path, id: &str) -> Lock {
    Lock(super::home::repo(home, id).join(".master.lock"))
}

/// The lock an import of repo `id` holds while it runs: `locks/import/<id>.lock`. Not in the
/// import's own directory, which goes when it ends.
pub fn repo_import(home: &Path, id: &str) -> Lock {
    Lock(per_box(home).join("import").join(format!("{id}.lock")))
}

/// The lock this machine's pairing records are changed under: `private/machine/.lock`.
pub fn machine(home: &Path) -> Lock {
    Lock(super::home::machine(home).join(".lock"))
}

/// The lock every repo's memory history is looked at and changed under, given one repo's history
/// directory (`memory-history/<repo>/`): `memory-history/.lock`, one for every repo.
pub fn memory_history(repo_history: &Path) -> Lock {
    Lock(
        repo_history
            .parent()
            .unwrap_or(Path::new("."))
            .join(".lock"),
    )
}

/// The lock repo `id`'s records of its boxes' runs are changed under: `repos/<id>/runs/.lock`.
pub fn runs(home: &Path, id: &str) -> Lock {
    Lock(super::runs::dir(home, id).join(".lock"))
}

/// The lock every repo's store `settings.json` is changed under: `locks/store-settings.lock`, one
/// for all of them. Not beside the file, as [`update_json`] would have it: the store holds what a
/// person or an agent wrote, and only skein takes this.
pub fn store_settings(home: &Path) -> Lock {
    Lock(per_box(home).join("store-settings.lock"))
}

#[allow(clippy::disallowed_methods)]
fn with_lock<T>(lock_path: &Path, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    if let Some(dir) = lock_path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|e| format!("opening {}: {e}", lock_path.display()))?;
    lock.lock()
        .map_err(|e| format!("locking {}: {e}", lock_path.display()))?;
    let out = f();
    // Explicit rather than left to the drop: the unlock has to happen whichever way `f` went, and
    // saying so is cheaper to check than tracing the lifetime of a file handle.
    let _ = lock.unlock();
    out
}

/// [`with_lock`], waiting at most `within` for the lock. `Ok(None)` when it was still held then, and
/// `f` did not run: for a caller that serves many holders of many locks and must not let one held
/// lock stall the rest (`crate::inbox::keep_every_box`).
#[allow(clippy::disallowed_methods)]
fn with_lock_within<T>(
    lock_path: &Path,
    within: Duration,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<Option<T>, String> {
    if let Some(dir) = lock_path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path)
        .map_err(|e| format!("opening {}: {e}", lock_path.display()))?;
    let deadline = std::time::Instant::now() + within;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(_) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(_) => return Ok(None),
        }
    }
    let out = f();
    let _ = lock.unlock();
    out.map(Some)
}

/// The lock file that guards a declared file: beside it, and named for it.
///
/// One function rather than the same `format!` written wherever a lock is taken, because two
/// writers that agree on the FILE and disagree about which lock guards it is the lost update
/// [`with_lock`] exists to prevent, with more moving parts and nothing to see in either diff.
/// [`update_json`] takes this lock (SKEIN-414). Beside the file rather than one lock for the
/// directory, so a write to one file never waits on a write to its neighbour.
fn lock_beside(path: &Path) -> Result<std::path::PathBuf, String> {
    let dir = path.parent().ok_or("no directory to write into")?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("unusable file name")?;
    Ok(dir.join(format!(".{name}.lock")))
}

/// What skein says instead of writing a default over a file it could not read.
///
/// One wording for every caller of [`update_json`], for the reason `repos::unreadable_refusal`
/// gives for its two: the paths differ only in which file is about to be lost, and the sentence a
/// person needs is the same one — what would have been destroyed, and that the file was left alone.
///
/// For [`read_to_change`], and for a file that is not JSON (`tracking`'s revocation queue). A module
/// wanting its own wording writes its own, as `repos` and `tracking` do for their lists — theirs
/// name what is in the file, and a generic sentence cannot.
pub(crate) fn unreadable_refusal(path: &Path, why: &str) -> String {
    format!(
        "not writing over {} — skein cannot read it ({why}). Writing now would replace everything \
         in that file with a default nobody chose. The file is left alone; fix or move it, then \
         try again.",
        path.display()
    )
}

/// That skein cannot read a file of the owner's, for whoever has to mend it: what is wrong, naming
/// the file, and what to do about it. For the lists a page shows, where
/// "none" and "cannot be read" would otherwise look alike.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Unread {
    #[serde(default)]
    pub says: String,
    #[serde(default)]
    pub fix: String,
}

/// What [`update_json_on`] does about a file that is there and will not parse.
enum OnUnreadable {
    /// Refuse the write and say so. The default answer, and what every caller wants unless it can
    /// argue otherwise at the call site.
    Refuse,
    /// Take `T::default()` and write over it. Only for a file whose whole content is disposable —
    /// see [`update_json_lossy`], which is the only way to ask for this.
    TakeTheDefault,
}

/// The JSON file at `path`, read in order to change it: empty when it is not there, and refused in
/// [`unreadable_refusal`]'s words when it is there and cannot be read, a file that will not parse
/// included.
///
/// What [`update_json`] starts from. On its own it is for a caller that must know the write would be
/// refused before it does something that cannot be taken back, such as pairing with another machine.
pub fn read_to_change<T>(path: &Path) -> Result<T, String>
where
    T: serde::de::DeserializeOwned + Default,
{
    crate::util::read_json_or_why::<T>(path)
        .map(Option::unwrap_or_default)
        .map_err(|why| unreadable_refusal(path, &why))
}

/// Read a JSON file, change it, write it back — with an exclusive lock held across all three, and
/// **refusing on a file it could not read**.
///
/// The generic form of [`with_lock`], for the declared files that are lists or maps rather than one
/// struct: grants, the package manifest, stored write credentials. Every one of them is a
/// read-modify-write over a whole collection, so a lost update is a lost *entry*, not a lost field.
///
/// **The refusal is the whole point, and this used to be on the other side of it.** A missing file
/// reads as `T::default()`, which for a collection is the truth — an absent grants file is no
/// grants. An *unreadable* one used to read as `T::default()` too, and that is a different act: the
/// file is still there, still holds every entry somebody put in it, and the write that follows
/// replaces the lot. SKEIN-347 found those three lines behind grants, the package manifest and the
/// attempt leases, with `util::write_atomic` above as the mechanism that manufactured the unparseable
/// file; SKEIN-359 turned the helper itself round, so that a caller added tomorrow inherits the
/// refusal rather than the loss. `config::save_config`, `repos::update_repos` and
/// `tracking::update_connections` refuse in their own words, for their own files, and this is the
/// same refusal.
///
/// A caller for whom the file's contents genuinely are disposable says so at the call, through
/// [`update_json_lossy`].
///
/// The lock file sits beside the target, named for it, so two different files never contend.
pub fn update_json<T, R>(
    path: &Path,
    f: impl FnOnce(&mut T) -> Result<R, String>,
) -> Result<R, String>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Default,
{
    update_json_on(path, &lock_beside(path)?, f, OnUnreadable::Refuse)
}

/// [`update_json`] under `lock` rather than the lock beside the file, for a file in a directory
/// skein keeps no lock files in.
pub fn update_json_under<T, R>(
    path: &Path,
    lock: &Lock,
    f: impl FnOnce(&mut T) -> Result<R, String>,
) -> Result<R, String>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Default,
{
    update_json_on(path, &lock.0, f, OnUnreadable::Refuse)
}

/// [`update_json`], but an unreadable file is taken as `T::default()` and written over.
///
/// **Named, so that choosing it is visible in the diff that chooses it.** Each caller argues it
/// where it calls: `ci`'s last reading of each repo's checks and `gitgate::mint`'s note of what an App
/// was last told, both asked for again at the next pass. Refusing would stop those passes for ever on
/// a file no person ever looks at. Anything whose contents somebody would miss uses [`update_json`]
/// and is told instead.
pub fn update_json_lossy<T, R>(
    path: &Path,
    f: impl FnOnce(&mut T) -> Result<R, String>,
) -> Result<R, String>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Default,
{
    update_json_on(path, &lock_beside(path)?, f, OnUnreadable::TakeTheDefault)
}

fn update_json_on<T, R>(
    path: &Path,
    lock: &Path,
    f: impl FnOnce(&mut T) -> Result<R, String>,
    unreadable: OnUnreadable,
) -> Result<R, String>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Default,
{
    let dir = path
        .parent()
        .ok_or("no directory to write into")?
        .to_path_buf();
    with_lock(lock, || {
        let mut current: T = match (read_to_change(path), &unreadable) {
            (Ok(found), _) => found,
            (Err(refusal), OnUnreadable::Refuse) => return Err(refusal),
            (Err(_), OnUnreadable::TakeTheDefault) => T::default(),
        };
        let out = f(&mut current)?;
        let bytes = serde_json::to_vec_pretty(&current).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        crate::util::write_atomic(path, &dir, &bytes)?;
        Ok(out)
    })
}

/// `f`, with `lock` held from before it starts until it returns, whichever way. Waits as long as
/// the lock is held.
pub fn hold<T>(lock: &Lock, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    with_lock(&lock.0, f)
}

/// [`hold`], waiting at most `within` for the lock: `Ok(None)` when it was still held then, and `f`
/// did not run.
pub fn hold_within<T>(
    lock: &Lock,
    within: Duration,
    f: impl FnOnce() -> Result<T, String>,
) -> Result<Option<T>, String> {
    with_lock_within(&lock.0, within, f)
}

/// A lock held until this is dropped.
#[derive(Debug)]
pub struct Held {
    _file: File,
}

/// Take `lock`, waiting as long as it is held, for a holder that keeps it across several steps;
/// it is let go when the [`Held`] is dropped. Makes the lock's directory.
#[allow(clippy::disallowed_methods)]
pub fn take(lock: &Lock) -> Result<Held, String> {
    let f = open(lock)?;
    f.lock()
        .map_err(|e| format!("locking {}: {e}", lock.0.display()))?;
    Ok(Held { _file: f })
}

/// [`take`], waiting at most `within`: `Ok(None)` when it was still held then.
pub fn take_within(lock: &Lock, within: Duration) -> Result<Option<Held>, String> {
    let f = open(lock)?;
    let until = std::time::Instant::now() + within;
    while !try_take(&f).map_err(|e| format!("locking {}: {e}", lock.0.display()))? {
        if std::time::Instant::now() >= until {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(Some(Held { _file: f }))
}

/// The lock's file, made with its directory when it is not there.
fn open(lock: &Lock) -> Result<File, String> {
    let path = &lock.0;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(|e| format!("opening {}: {e}", path.display()))
}

/// Take the lock on a file already open, without waiting: `Ok(true)` when it is now held through
/// `file`, `Ok(false)` when another holder has it, `Err` on a filesystem that keeps no locks.
#[allow(clippy::disallowed_methods)]
pub fn try_take(file: &File) -> std::io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Each lock is at the name the home has always had.** A renamed one is a lock nobody else
    /// takes: two writers that agree on the file and disagree on its lock are the lost update the
    /// lock exists to prevent.
    ///
    /// What would make it fail: any name here changed, or a lock moved out from under its owner.
    #[test]
    fn each_lock_is_at_its_name() {
        let home = Path::new("/h");
        let at = |l: Lock| l.path().strip_prefix("/h").unwrap().display().to_string();
        let names = [
            (at(config(home)), ".config.lock"),
            (at(repos(home)), ".repos.lock"),
            (at(identities(home)), ".identities.json.lock"),
            (at(connections(home)), ".connections.json.lock"),
            (at(versions(home)), ".versions.json.lock"),
            (at(tracking_revocations(home)), ".tracking-revocations.lock"),
            (at(tracking_names(home)), ".tracking-names.lock"),
            (at(rules(home)), "rules/.lock"),
            (at(inbox(home, "web-main")), "locks/inbox/web-main.lock"),
            (at(outbox(home, "web-main")), "locks/outbox/web-main.lock"),
            (at(box_start(home, "web-main")), "locks/start/web-main.lock"),
            (
                at(box_tokens(home, "web-main")),
                "locks/refresh/web-main.lock",
            ),
            (
                at(install_lease(home, "web-main", "7")),
                "locks/install/web-main/7.lock",
            ),
            (at(repo_mirror(home, "web")), "repos/web/.mirror.lock"),
            (
                at(repo_mirror_fetch(home, "web")),
                "repos/web/.mirror-fetch.lock",
            ),
            (at(repo_master(home, "web")), "repos/web/.master.lock"),
            (at(repo_import(home, "web")), "locks/import/web.lock"),
            (at(machine(home)), "private/machine/.lock"),
            (
                at(memory_history(&super::super::home::repo_memory_history(
                    home, "web",
                ))),
                "memory-history/.lock",
            ),
            (at(runs(home, "web")), "repos/web/runs/.lock"),
            (at(store_settings(home)), "locks/store-settings.lock"),
        ];
        for (got, want) in names {
            assert_eq!(got, want);
        }
    }

    /// **A lock held through [`take`] refuses [`hold_within`] until it is let go, and [`try_take`]
    /// says the same of the file.** `inbox::keep` skips a box whose lock is held on exactly this
    /// answer, and `volume::seal` tells a live run's partial file from a dead one's by it.
    ///
    /// What would make it fail: `take` not taking the lock, or a guard that keeps it after drop;
    /// `hold_within` running `f` while another holds the lock; `try_take` reading held as free.
    #[test]
    fn a_taken_lock_refuses_until_it_is_let_go() {
        let dir = crate::testutil::tempdir();
        let lock = Lock(dir.join("a").join("held.lock"));
        let held = take(&lock).unwrap();
        let other = std::fs::File::open(lock.path()).unwrap();
        assert!(
            !try_take(&other).unwrap(),
            "a held lock was free to try_take"
        );
        assert_eq!(hold_within(&lock, Duration::ZERO, || Ok(1)).unwrap(), None);
        assert!(
            take_within(&lock, Duration::ZERO).unwrap().is_none(),
            "a held lock was free to take_within"
        );
        drop(held);
        assert_eq!(
            hold_within(&lock, Duration::ZERO, || Ok(2)).unwrap(),
            Some(2)
        );
        assert!(take_within(&lock, Duration::ZERO).unwrap().is_some());
        assert!(try_take(&other).unwrap(), "a let-go lock was not free");
        drop(other);
        assert_eq!(hold(&lock, || Ok(3)).unwrap(), 3);
    }

    /// **A JSON file skein cannot read is never written over, and the one caller that wants it to
    /// be says so by name.**
    ///
    /// SKEIN-359, and the inversion at the heart of it: `update_json` used to answer
    /// `T::default()` for a file that was merely unparseable and then write that default back, so a
    /// grants file corrupted by a crash lost every grant in it to the next approval. The default is
    /// still available — `ci`'s last readings are asked for again anyway — but it is now the named,
    /// argued form rather than what a caller gets for not thinking about it.
    ///
    /// Asserted on the BYTES on disk rather than on the returned error, for `repos`' reason: the
    /// error is the nice half, and the half that matters is that the file is still there.
    #[test]
    fn a_json_file_skein_cannot_read_is_refused_by_update_json_and_taken_only_by_the_lossy_form() {
        let dir = crate::testutil::tempdir();
        let dir = dir.as_ref() as &std::path::Path;
        let path = dir.join("list.json");
        let push = |what: &str| {
            let what = what.to_string();
            move |all: &mut Vec<String>| {
                all.push(what);
                Ok(())
            }
        };

        // A first write with no file to read: missing is empty, which is the case that must keep
        // working or nobody can ever write their first entry.
        update_json(&path, push("alpha")).unwrap();

        for corrupt in [&b""[..], &b"[\"alpha\""[..]] {
            std::fs::write(&path, corrupt).unwrap();
            let why = update_json(&path, push("beta"))
                .expect_err("update_json wrote a default over a file it could not read");
            assert!(
                why.contains("cannot read") && why.contains("list.json"),
                "the refusal has to name the file and say it could not be read: {why}"
            );
            assert_eq!(
                std::fs::read(&path).unwrap(),
                corrupt,
                "the unreadable file was replaced by the update"
            );
        }

        // And the lossy form does what its name says, so the choice is visible where it is made.
        update_json_lossy(&path, push("gamma")).unwrap();
        assert_eq!(
            crate::util::read_json_or_why::<Vec<String>>(&path).unwrap(),
            Some(vec!["gamma".to_string()]),
            "the lossy form has to still be able to take the default, or the CI watch stops for ever"
        );
    }

    /// **While [`with_lock`] holds a lock, a second taker is refused; once it returns, the next one
    /// gets it** (SKEIN-966): the second taker is [`with_lock_within`] with no wait, on its own open
    /// of the same file, as another process's would be.
    ///
    /// What would make it fail: `with_lock` not taking the lock, or taking one a second exclusive
    /// taker does not conflict with (the refusal is `Some`); `with_lock_within` taking it whatever
    /// the holder does, or reading a refusal as taken; or the lock outliving `with_lock` (the later
    /// take is `None`).
    #[test]
    fn a_held_lock_refuses_a_second_taker_until_it_is_let_go() {
        let dir = crate::testutil::tempdir();
        let path = dir.join("held.lock");
        let during = with_lock(&path, || {
            with_lock_within(&path, Duration::ZERO, || Ok("taken while held"))
        })
        .expect("the first taker gets the lock");
        assert_eq!(
            during, None,
            "a second taker got the lock while it was held"
        );
        let after = with_lock_within(&path, Duration::ZERO, || Ok("taken after"))
            .expect("the lock file opens");
        assert_eq!(
            after,
            Some("taken after"),
            "the lock was still held after with_lock returned"
        );
    }
}

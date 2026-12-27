//! A repo's bare mirror on the volume: making it, cloning it, fetching it and one pull
//! request's head into it, and reading a repo's files out of it.

use super::*;

/// A repo's **bare mirror** on the volume — `~/.skein/repos/<id>/mirror`.
///
/// The distinction this whole module now turns on: a *mirror* is a remote, and a *checkout* is
/// somebody's working tree. They were the same directory, and the checkout was the one boxes cloned
/// from, which made three separate things true at once and none of them on purpose:
///
///   * a box's clone inherited whatever branch happened to be checked out on the host;
///   * the host's own working tree had to be mounted into the sandbox for a box to clone at all,
///     so every box could read the tree its user works in;
///   * `~/.skein/repos/<id>/work` was a full second checkout on the volume for URL repos — the
///     volume carrying a working tree it never works in.
///
/// Bare, deliberately. A non-bare mirror has a checked-out branch that means nothing and clones
/// inherit, and it would *look* like it solved the gitignored-files problem while solving
/// nothing: a clone of any shape carries tracked files only, so the files that block is for are
/// absent from a mirror however it is made. Such a file reaches a box through the repo's `~/shared`
/// instead, where the person or an agent puts it, which is a different thing from this.
pub fn mirror_path(id: &str) -> PathBuf {
    crate::state::home::repo_mirror(&skein_home(), id)
}

/// Is there a mirror at `path` — a git repository rather than an empty or half-made directory?
///
/// `HEAD` and `objects/` say it is a repository, not that its clone finished: git makes both before
/// it fetches anything. What says that is the name: a mirror is cloned beside its path and renamed
/// to it once it is whole ([`clone_mirror`]). One a clone cut off before SKEIN-2075 left at the path
/// itself is still taken for made; the next fetch brings its branches and [`settle_head`] its HEAD.
pub(super) fn mirror_is_made(path: &Path) -> bool {
    mirror_or_why(path).unwrap_or(false)
}

/// [`mirror_is_made`], with one that is there and cannot be looked at as an `Err`: nothing may be
/// made in its place.
pub(super) fn mirror_or_why(path: &Path) -> Result<bool, String> {
    let look = |part: &str| match fs::metadata(path.join(part)) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{} cannot be read: {e}", path.join(part).display())),
    };
    let (head, objects) = (look("HEAD")?, look("objects")?);
    Ok(head.is_some_and(|m| m.is_file()) && objects.is_some_and(|m| m.is_dir()))
}

/// Make sure this repo has a mirror, cloning one if it has none. Returns its path.
///
/// Cloned from `source`, which [`add_repo`] has already refused unless it is a remote. There used
/// to be a local checkout to copy from instead — cheaper than a trip over the network — and it went
/// with local-path repos; see [`clone_mirror`].
///
/// Idempotent, and the reason it is a function rather than a step in [`add_repo`]: every repo
/// registered before mirrors existed has none, and the alternative to making one on demand is a
/// migration that has to run before anything else works.
pub fn ensure_mirror(repo: &Repo) -> Result<PathBuf, String> {
    ensure_mirror_at_add(repo, None, false, &[])
}

/// [`ensure_mirror`], as the add of a repo runs it: `adding` words a refusal for the add dialog,
/// and `given` is the token the person chose there, pasted or shared, which the clone uses in
/// place of any stored one — see [`fleet_git_at_add`].
///
/// `git_env` is added to the environment of the clone. Production passes nothing; a test passes
/// the git config it owns there, on the one `git` it means, rather than setting it for the whole
/// process, where every other test's `git` would read it too (SKEIN-1865).
pub(super) fn ensure_mirror_at_add(
    repo: &Repo,
    given: Option<(&crate::secret::Secret, &str)>,
    adding: bool,
    git_env: &[(&str, &Path)],
) -> Result<PathBuf, String> {
    let mirror = mirror_path(&repo.id);
    if mirror_is_made(&mirror) {
        return Ok(mirror);
    }
    // **One clone between all callers, or neither of them gets one.**
    //
    // Two readers that both find no mirror both ran `git clone --mirror` into the same directory,
    // and git refuses the second — `fatal: cannot copy .../templates/description: File exists` —
    // so BOTH failed and the repo was left with no mirror at all. That is not a transient: every
    // caller reads `None` as "this repo has nothing to say" rather than "I could not look", so the
    // notes pane offered no modules. Found by `tests/ui/review.mjs`, which read as flaky because a
    // later call, alone, made the mirror and the checks after it passed.
    //
    // The half-made-mirror repair below makes it sharper rather than safer: one caller clears the
    // directory another is mid-clone into.
    //
    // The lock file sits BESIDE the mirror, not in it, because the repair replaces the directory.
    let guard = crate::state::locks::repo_mirror(&skein_home(), &repo.id);
    crate::state::locks::hold(&guard, || {
        clone_mirror(repo, &mirror, given, adding, git_env)
    })
}

/// Can the token chosen at add time reach this repo's remote? For the add of a repo whose mirror
/// is already on disk — one removed and added again keeps its files — where no clone runs, and a
/// token would otherwise be saved without ever having been shown to the remote.
///
/// `git ls-remote`, the cheapest thing that makes the remote ask for a credential and the same
/// wiring the clone uses, so it is refused in the same words. `git_env` as for
/// [`ensure_mirror_at_add`].
pub(super) fn reach_at_add(
    repo: &Repo,
    given: (&crate::secret::Secret, &str),
    git_env: &[(&str, &Path)],
) -> Result<(), String> {
    let from = repo.source.trim();
    let mut command = Command::new("git");
    let auth = fleet_git_at_add(&mut command, repo, Some(given));
    command.envs(git_env.iter().copied());
    command.args(["ls-remote", "--heads", "--", from]);
    let out = bounded_output(&mut command, "git ls-remote", Duration::from_secs(60))?;
    match out.status.success() {
        true => Ok(()),
        false => Err(git_refusal(
            &format!("reaching {from}"),
            &String::from_utf8_lossy(&out.stderr),
            &auth,
        )),
    }
}

/// The clone itself, with the lock in [`ensure_mirror`] already held.
fn clone_mirror(
    repo: &Repo,
    mirror: &Path,
    given: Option<(&crate::secret::Secret, &str)>,
    adding: bool,
    git_env: &[(&str, &Path)],
) -> Result<PathBuf, String> {
    // Asked again under the lock. The caller that held it may have been making exactly this mirror,
    // and cloning over a finished one is the collision this function exists to stop.
    let made = mirror_or_why(mirror).map_err(|why| {
        format!(
            "{}'s mirror could not be used: {why}. It was left as it is, and is read again at the \
             next try. If it stays so, move {} away and skein clones another",
            repo.id,
            mirror.display()
        )
    })?;
    if made {
        return Ok(mirror.to_path_buf());
    }
    // The remote, and only ever the remote: `source` is a URL by construction (see [`add_repo`]).
    //
    // For a repo that lives only on this machine it is the master copy its boxes push to, a path
    // under skein's own home (`master_copy`): cloned over git's transport like any remote, and
    // never run in, since the repo's boxes can write its config.
    let master = match repo.machine_only {
        true => master_copy(repo)?.to_string_lossy().into_owned(),
        false => String::new(),
    };
    let from = match repo.machine_only {
        true => master.as_str(),
        false => repo.source.trim(),
    };
    // Only a record whose `source` was blanked by hand gets here: `add_repo` refuses an empty one,
    // and no page edits it. So the step is that file, and the next read clones (SKEIN-752).
    if from.is_empty() {
        return Err(format!(
            "{} has nothing to mirror from: its record in {} has no address. Put the repository's \
             address back as its `source` there, and the next box start makes the mirror from it",
            repo.id,
            // state-paths: to name the file to the person; `state::repos` reads and writes it
            crate::state::home::repos(&crate::config::skein_home()).display()
        ));
    }
    // Cloned beside its path and renamed there once it is whole, so what is at the path is never a
    // clone cut off part-way (SKEIN-2075). What an earlier try left beside it is removed first:
    // git refuses to clone into a non-empty directory, and nothing in it is anybody's only copy,
    // since it is objects that exist in the remote it was made from. The lock is held, so nobody is
    // writing it. What is at the path itself stays until the new one is whole, since a mirror can
    // read as half-made for a moment and the clone may fail.
    let making = mirror.with_extension("new");
    clear_part_made_mirror(&making)?;
    fs::create_dir_all(mirror.parent().unwrap()).map_err(|e| format!("mkdir: {e}"))?;
    let mut command = Command::new("git");
    // Never a terminal, and the fleet's own credential if it has one (SKEIN-951) — or, when a repo
    // is being added, the token the person chose for it (SKEIN-1231).
    let auth = match adding {
        true => fleet_git_at_add(&mut command, repo, given),
        false => fleet_git(&mut command, repo),
    };
    command.envs(git_env.iter().copied());
    // `--` before the two positionals, so a `source` beginning with `-` is a repository name git
    // cannot find rather than an option git obeys. Belt to `registrable_source`'s braces, and worth
    // saying what it is NOT: with the argv this builds, an injected option was *not* exploitable —
    // it steals the repository positional, `mirror` becomes the repository, and git dies with
    // "repository … does not exist" before the option can act. Checked at git 2.53.0, both
    // `--upload-pack=<cmd>` and `-u<cmd>`. That is one argument order away from being untrue, and
    // the separator costs nothing.
    command.args(["clone", "--mirror", "--progress"]);
    // A master copy is on this disk, where git would link or copy the files under it itself: files
    // the repo's boxes can write, under a mirror they must not be able to change. Asked for over
    // the transport instead, its far side confined as [`fleet_git`] does for a fetch: a clone takes
    // that from its own option and never from the config.
    if repo.machine_only {
        let far = crate::boxgit::far_side(Path::new(from), "upload-pack", &[], false);
        command.args(["--no-local", "--upload-pack", &far]);
    }
    command.arg("--").arg(from).arg(&making);
    let out = transfer(&mut command, "git clone --mirror")?;
    if !out.status.success() {
        let _ = fs::remove_dir_all(&making);
        return Err(git_refusal(
            &format!("mirroring {from}"),
            &String::from_utf8_lossy(&out.stderr),
            &auth,
        ));
    }
    // Point it at where the code really comes from. A URL repo's mirror fetches from the URL; an
    // older path-registered entry's fetches from the directory it was made from, which is the only
    // source such a repo has.
    let origin = match is_git_url(&repo.source) {
        true => repo.source.trim().to_string(),
        false => from.to_string(),
    };
    let mut set = Command::new("git");
    set.arg("-C")
        .arg(&making)
        .args(["remote", "set-url", "origin", &origin]);
    let _ = bounded_output(&mut set, "git remote set-url", Duration::from_secs(10));
    // **Pack it, once, before any box ever clones from it** (SKEIN-406).
    //
    // `from` is usually a working CHECKOUT, and cloning over git's local transport copies that
    // checkout's object store as it stands — loose objects and all. A checkout somebody has been
    // committing in for months carries thousands of them, and every box that clones this mirror
    // then copies every one, across the sandbox boundary, for ever.
    //
    // Measured on this repository (2026-08-26): the mirror arrived at 88 MB — 4,394 loose objects
    // holding 85 MB of it, against 1 MB actually in a pack. One `git gc` took 1.4s and left 6 MB.
    // A clone from it went from 154 ms and 88 MB of `.git` to 36 ms and 6 MB: four times faster,
    // 93% less data, and 82 MB off the volume permanently.
    //
    // **This is the fix instead of `--shared` or `--reference`, and the measurement is why.** On a
    // packed mirror `--shared` saves nothing at all (36 ms either way) while making every box's
    // objects depend on this directory surviving — and `ensure_mirror` replaces it to repair a
    // half-made clone. `--reference … --dissociate` measured 68 ms, nearly twice a plain clone.
    // Neither risk buys anything once the loose objects are gone.
    //
    // Best-effort: a mirror that could not be packed is a slower mirror, not a broken one, and
    // failing the clone over housekeeping would turn a working repo into no repo.
    let mut pack = Command::new("git");
    pack.arg("-C").arg(&making).args(["gc", "--quiet"]);
    let _ = bounded_output(&mut pack, "git gc", Duration::from_secs(300));
    let old = mirror.with_extension("old");
    clear_part_made_mirror(&old)?;
    let had_one = mirror.exists();
    if had_one {
        fs::rename(mirror, &old).map_err(|e| format!("moving the old mirror aside: {e}"))?;
    }
    if let Err(e) = fs::rename(&making, mirror) {
        if had_one {
            let _ = fs::rename(&old, mirror);
        }
        return Err(format!("moving the mirror into place: {e}"));
    }
    // One that will not go is cleared by the next clone.
    let _ = clear_part_made_mirror(&old);
    Ok(mirror.to_path_buf())
}

/// Remove what a clone left at `left`, beside the mirror.
fn clear_part_made_mirror(left: &Path) -> Result<(), String> {
    match fs::remove_dir_all(left) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("clearing {}: {e}", left.display()))
        }
        _ => Ok(()),
    }
}

/// **Make the mirror that came with a moved repo the one skein makes here**: its config is written
/// new, with where `repo` comes from as its origin, and it has no hooks and names no other
/// repository. skein runs git in a mirror, and git does what the repository it is run in says. Kept
/// from the config that came is how the objects and refs are written, without which git cannot read
/// them. No mirror is nothing to do: the first box start clones one.
pub(crate) fn settle_arrived_mirror(repo: &Repo, mirror: &Path) -> Result<(), String> {
    if fs::symlink_metadata(mirror).is_err() {
        return Ok(());
    }
    if let Some(link) = first_link(mirror)? {
        return Err(format!(
            "its mirror has a link in it, {}, and one skein made has none",
            link.display()
        ));
    }
    // state-paths: the git config of a mirror, not the home's settings
    let config = mirror.join("config");
    let came = fs::read_to_string(&config).unwrap_or_default();
    let mut formats = Vec::new();
    crate::boxgit::edit_config(&came, |c| {
        for (key, known) in [
            ("extensions.objectformat", ["sha1", "sha256"]),
            ("extensions.refstorage", ["files", "reftable"]),
        ] {
            let value = c.get(&["--get", key]);
            if known.contains(&value.as_str()) {
                formats.push((key, value));
            }
        }
        false
    });
    let origin = repo_origin_url(repo);
    let version = if formats.is_empty() { "0" } else { "1" };
    let new = crate::boxgit::edit_config("", |c| {
        let mut values = vec![
            ("core.repositoryformatversion", version),
            ("core.filemode", "true"),
            ("core.bare", "true"),
        ];
        values.extend(formats.iter().map(|(key, value)| (*key, value.as_str())));
        if let Some(origin) = &origin {
            values.extend([
                ("remote.origin.url", origin.as_str()),
                ("remote.origin.fetch", "+refs/*:refs/*"),
                ("remote.origin.mirror", "true"),
            ]);
        }
        values.iter().all(|(key, value)| c.set(&[key, value]))
    })
    .ok_or("its mirror's git config could not be written")?;
    for other in [
        "hooks",
        "commondir",
        "config.worktree",
        "objects/info/alternates",
        "objects/info/http-alternates",
    ] {
        let at = mirror.join(other);
        let gone = match fs::symlink_metadata(&at) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(&at),
            Ok(_) => fs::remove_file(&at),
            Err(_) => Ok(()),
        };
        gone.map_err(|e| format!("removing {}: {e}", at.display()))?;
    }
    crate::util::write_atomic(&config, mirror, new.as_bytes())
}

/// The first link under `dir`, however deep.
fn first_link(dir: &Path) -> Result<Option<PathBuf>, String> {
    let failed = |e: std::io::Error| format!("reading {}: {e}", dir.display());
    if fs::symlink_metadata(dir).map_err(failed)?.is_symlink() {
        return Ok(Some(dir.to_path_buf()));
    }
    for entry in fs::read_dir(dir).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let kind = entry.file_type().map_err(failed)?;
        if kind.is_symlink() {
            return Ok(Some(entry.path()));
        }
        if kind.is_dir() {
            if let Some(link) = first_link(&entry.path())? {
                return Ok(Some(link));
            }
        }
    }
    Ok(None)
}

/// Fetch the mirror from its origin, pruning **branches and tags** the origin no longer has.
///
/// `--prune` matters more here than in a checkout: a mirror keeps every branch, so without it a
/// branch deleted upstream a year ago is still offered to every box that clones from this.
///
/// **What prune may reach is the whole of SKEIN-466, and it is spelled out on the command line
/// rather than left to the mirror's config.** A `git clone --mirror` configures `+refs/*:refs/*`,
/// and `git remote update --prune` under that refspec deletes *every* ref the origin lacks — which
/// for a mirror repointed from a checkout at a real remote is `refs/sandboxes/*`, `refs/stash` and
/// `refs/remotes/*`, none of which any origin carries. That is not hypothetical: repointing skein's
/// own mirror on 2026-08-28 deleted four refs, and `refs/stash` (`5c3a2fe`, a WIP from 2026-08-05)
/// was reachable from nothing else. `gc --auto` runs below, so those objects were on a countdown
/// rather than merely unreferenced.
///
/// Refspecs given here decide what prune considers, so the narrow pair keeps the reason `--prune`
/// is here — a branch genuinely deleted upstream still goes, and so does a deleted tag — while a
/// ref outside `refs/heads/` and `refs/tags/` is no longer prune's to delete. Verified against git
/// directly before the change: with these refspecs a deleted branch and a deleted tag are pruned
/// and `refs/sandboxes/x`, `refs/stash` and `refs/remotes/foo/bar` survive; with
/// `remote update --prune` the same three are deleted.
///
/// A repo that lives only on this machine is fetched another way, without prune or force: see
/// `backwards.rs` (SKEIN-1695).
///
/// Errors are returned rather than swallowed, and the callers decide. A box created while the
/// network is down should still be created — from a mirror that is a day old — and says so, with
/// the reason this returns.
pub fn fetch_mirror(repo: &Repo) -> Result<(), String> {
    fetch_mirror_with(repo, &[])
}

/// [`fetch_mirror`], with `git_env` added to the environment of the fetch from a remote (a
/// machine-only repo's fetch from its master copy is not given it). Production passes
/// nothing; a test passes the git config it owns there, rather than setting it for the whole
/// process, where every other test's `git` would read it too (SKEIN-1865).
pub(super) fn fetch_mirror_with(repo: &Repo, git_env: &[(&str, &Path)]) -> Result<(), String> {
    // A repo that lives only on this machine is fetched from its master copy, which its boxes
    // push to (`Repo::machine_only`). Said first when that copy is gone: git's own words for it
    // would be about a path, and nothing can remake it.
    if repo.machine_only {
        master_copy(repo)?;
    }
    if let Some(why) = crate::gitgate::repo_slug(repo).and_then(|s| crate::gitgate::taken(&s)) {
        return Err(why);
    }
    let mirror = ensure_mirror(repo)?;
    // A master copy its boxes can rewrite is fetched without prune and without force, so the
    // mirror keeps a branch's old tip when the master copy moves it backwards, and says so
    // (SKEIN-1695, `backwards.rs`).
    if repo.machine_only {
        fetch_machine_only(repo, &mirror)?;
        settle_head(repo, &mirror);
        pack_after_fetch(&mirror);
        return Ok(());
    }
    let mut command = Command::new("git");
    // Never a terminal, and the fleet's own credential if it has one (SKEIN-951).
    let auth = fleet_git(&mut command, repo);
    command.envs(git_env.iter().copied());
    command.arg("-C").arg(&mirror).args([
        "fetch",
        "--progress",
        "--prune",
        "origin",
        "+refs/heads/*:refs/heads/*",
        "+refs/tags/*:refs/tags/*",
    ]);
    let out = transfer(&mut command, "git fetch --prune")?;
    if !out.status.success() {
        return Err(git_refusal(
            &format!("fetching {}", repo.id),
            &String::from_utf8_lossy(&out.stderr),
            &auth,
        ));
    }
    settle_head(repo, &mirror);
    pack_after_fetch(&mirror);
    Ok(())
}

/// **Point a mirror's HEAD at the remote's default branch when it names no branch here**
/// (SKEIN-2094). git writes HEAD last, so a clone that was cut off left one that names nothing, and
/// a fetch brings branches and never HEAD: the mirror had every branch and still could not be read
/// ([`Tree::open_telling`]). Best-effort, since the branches are here either way.
fn settle_head(repo: &Repo, mirror: &Path) {
    let git = |args: &[&str]| super::backwards::in_mirror(mirror, repo, args);
    if git(&["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok() {
        return;
    }
    let settled = git(&["ls-remote", "--symref", "origin", "HEAD"]).and_then(|said| {
        // `ref: refs/heads/main<TAB>HEAD`; nothing for an empty repository.
        let head = said
            .lines()
            .find_map(|l| l.strip_prefix("ref: ")?.split_once('\t'))
            .map(|(head, _)| head.to_string());
        head.map_or(Ok(String::new()), |head| {
            git(&["symbolic-ref", "HEAD", &head])
        })
    });
    if let Err(why) = settled {
        eprintln!("skein: {}'s mirror names no default branch: {why}", repo.id);
    }
}

/// After a fetch, whichever kind.
fn pack_after_fetch(mirror: &Path) {
    // Keep it packed as it grows (SKEIN-406). `--auto` rather than a plain `gc`: it is a no-op
    // below git's own threshold, so an idle repo pays nothing and a busy one is tidied without
    // skein deciding how often that should be. The one-off cost is at creation, above, where the
    // mirror inherits a checkout's whole loose object store in a single copy.
    //
    // After the fetch and not before, and never in a way that can fail it: what a caller asked for
    // is the new commits, and a repo that could not be packed still has them.
    let mut pack = Command::new("git");
    pack.arg("-C").arg(mirror).args(["gc", "--auto", "--quiet"]);
    let _ = bounded_output(&mut pack, "git gc --auto", Duration::from_secs(120));
}

/// A repo's files, read out of its **mirror** rather than off somebody's disk.
///
/// Three host-side features — the diff, the module notes and CODEOWNERS (the last two gone since
/// SKEIN-1607) — read `repo.source_tree` directly, which is a working checkout: it has a branch somebody chose, edits nobody committed,
/// and in-fleet it is not reachable at all. What they actually want is "this repo, as committed",
/// and that is what a mirror holds.
///
/// `HEAD` is the ref, and it is the right one without asking anybody: a `--mirror` clone takes the
/// origin's `HEAD`, so this is the remote's own default branch rather than whatever the person at
/// the keyboard has checked out.
///
/// Reading through git rather than off disk changes one thing worth saying: uncommitted work is
/// invisible. For a note about what a module *is*, and for the ownership rules a repo has agreed
/// on, that is the answer that was wanted anyway.
pub struct Tree {
    mirror: PathBuf,
}

impl Tree {
    /// The repo's tree, or `None` when it could not be read — with the reason kept only in the
    /// server log.
    ///
    /// A convenience for callers whose behaviour is already absence-shaped: they do less, safely,
    /// whichever of the two `None` means. A caller that must *tell* "this repo has nothing" from
    /// "I could not look" reads [`Tree::open_telling`] instead — those are different sentences on
    /// screen, and only one of them may be cached (SKEIN-117).
    pub fn open(repo: &Repo) -> Option<Tree> {
        Tree::open_telling(repo)
            .map_err(|why| eprintln!("skein: reading {}: {why}", repo.id))
            .ok()
    }

    /// The repo's tree, or the reason it could not be read.
    ///
    /// [`crate::health::Level`]'s register, applied to reading a repo. `Ok` is *checked*: the
    /// mirror answered, so an absence found through it — no CODEOWNERS, no such file, no modules
    /// — is the repo's own answer and may be acted on and remembered. `Err` is *could not be
    /// checked*: nothing about the repo was learned, and the honest response to "I could not
    /// tell" is to say so and wait — render it as "skein could not read this repo", never as
    /// "nothing there", and never store a decision made while blind. `Unknown` may never drive a
    /// doer.
    pub fn open_telling(repo: &Repo) -> Result<Tree, String> {
        let mirror = ensure_mirror(repo)?;
        // A mirror whose HEAD resolves to nothing answers nothing, and every call below would
        // fail one at a time rather than once here. An empty repository and a mirror that did
        // not survive its clone both land in this probe, and neither can support "the repo has
        // no X" — so both read as could-not-read, the direction that widens attention rather
        // than narrowing it.
        let tree = Tree { mirror };
        //
        // Each has its own step (SKEIN-752). An empty one is fetched at every box start, so a first
        // push is all it needs. One a cut-off clone
        // left is whole after a fetch too ([`settle_head`]), and removing it is there for one no
        // fetch mends; nothing in a mirror is anybody's only copy (`clone_mirror` says why).
        if tree.git(&["rev-parse", "--verify", "HEAD"]).is_none() {
            return Err(format!(
                "the mirror at {path} has no readable HEAD — an empty repository, or a mirror that \
                 did not survive its clone. An empty one is read once something is pushed to its \
                 default branch and a box start fetches it; otherwise remove \
                 {path}, and skein clones {id} again the next time it reads it",
                path = tree.mirror.display(),
                id = repo.id,
            ));
        }
        Ok(tree)
    }

    fn git(&self, args: &[&str]) -> Option<String> {
        let mut command = Command::new("git");
        command.arg("-C").arg(&self.mirror).args(args);
        let out = bounded_output(&mut command, "git", Duration::from_secs(30)).ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).to_string())
    }

    /// One file's contents, or `None` if the tree has no such file.
    pub fn read(&self, path: &str) -> Option<String> {
        self.git(&["show", &format!("HEAD:{path}")])
    }

    /// Every file under `prefix` (the whole tree when it is empty), repo-relative.
    pub fn files(&self, prefix: &str) -> Vec<String> {
        let mut args = vec!["ls-tree", "-r", "--name-only", "-z", "HEAD"];
        if !prefix.is_empty() {
            args.push("--");
            args.push(prefix);
        }
        // NUL-separated: a path with a newline in it is legal in git and would otherwise split into
        // two files that do not exist.
        self.git(&args)
            .unwrap_or_default()
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// The directories directly under the tree's root.
    pub fn top_level_dirs(&self) -> Vec<String> {
        self.git(&["ls-tree", "--name-only", "-z", "-d", "HEAD"])
            .unwrap_or_default()
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(|p| p.trim_end_matches('/').to_string())
            .collect()
    }

    /// Is there a directory at this path?
    pub fn is_dir(&self, path: &str) -> bool {
        let path = path.trim_matches('/');
        !path.is_empty()
            && self
                .git(&["ls-tree", "-d", "--name-only", "HEAD", path])
                .map(|out| !out.trim().is_empty())
                .unwrap_or(false)
    }

    /// How many **lines of the tree mention** a symbol.
    ///
    /// Deliberately not "call sites", and the difference is the whole honesty of the number: `git
    /// grep` cannot tell a call from a comment, a string, an unrelated field of the same name, or
    /// the declaration itself. What it can say is how widely the word appears, which is a real
    /// measure of how far a change reaches and is not a claim about calls. docs/decisions/surfaces-are-designed-from-five-jobs.md's mock-up says
    /// "call sites"; this says mentions, because that is what can be derived rather than asserted.
    ///
    /// Whole words only (`-w`) and a fixed string (`-F`), so `check` does not match `checked` and a
    /// symbol containing regex punctuation is not a pattern. Short symbols are refused outright: a
    /// two-character name matches everything and the count would be noise wearing a number.
    ///
    /// `None` means *nothing was counted* — the tree could not be searched, or the symbol was not
    /// worth searching for. It never means zero. A caller must render the two differently: "0
    /// mentions" reads as "nothing uses this", which is the opposite of "we did not look".
    pub fn mentions(&self, symbol: &str) -> Option<usize> {
        let symbol = symbol.trim();
        if symbol.len() < 3 || symbol.chars().any(|c| c.is_whitespace()) {
            return None;
        }
        // Its own invocation rather than `git()`, because here a **failure exit is an answer**:
        // `git grep` exits 1 when it matched nothing, and `git()` reports that as "no output" —
        // indistinguishable from a tree it could not read. Anything above 1 is a real error.
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(&self.mirror)
            .args(["grep", "-I", "-F", "-w", "-c", "-e", symbol, "HEAD"]);
        let out = bounded_output(&mut command, "git grep", Duration::from_secs(30)).ok()?;
        match out.status.code() {
            Some(0) => {}
            Some(1) => return Some(0),
            _ => return None,
        }
        // `HEAD:path/to/file:7` — the count is after the last colon, and a path may contain one.
        Some(
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|l| l.rsplit(':').next()?.trim().parse::<usize>().ok())
                .sum(),
        )
    }

    /// The commit that last touched `path`, or empty when git cannot answer.
    pub fn last_commit(&self, path: &str) -> String {
        self.git(&["log", "-1", "--format=%H", "HEAD", "--", path])
            .unwrap_or_default()
            .trim()
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repos::testkit::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// **A mirror a cut-off clone left is whole after the next fetch** (SKEIN-2094). The fixture is
    /// what a clone killed while it fetched leaves, as git 2.53 leaves it: the remote in the config,
    /// no ref, and a HEAD that names no branch.
    ///
    /// What would make it fail: the fetch leaving HEAD as it was. The branches are there and the
    /// repo still cannot be read: "has no readable HEAD".
    #[test]
    fn a_mirror_a_cut_off_clone_left_is_whole_after_a_fetch() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        no_host_credential(&home, &mut env);
        let upstream = home.join("upstream");
        origin_repo(&upstream);
        git(&upstream, &["branch", "-m", "trunk"]);
        let mirror = mirror_path("web");
        fs::create_dir_all(&mirror).unwrap();
        git(&mirror, &["init", "-q", "--bare"]);
        git(
            &mirror,
            &[
                "remote",
                "add",
                "--mirror=fetch",
                "origin",
                upstream.to_str().unwrap(),
            ],
        );
        fs::write(mirror.join("HEAD"), "ref: refs/heads/.invalid\n").unwrap();
        assert!(mirror_is_made(&mirror), "the fixture is not taken for made");
        let repo = registered("web", &upstream);
        assert!(
            Tree::open_telling(&repo).is_err(),
            "the fixture reads before any fetch, so it proves nothing"
        );

        fetch_mirror(&repo).unwrap();
        let tree = Tree::open_telling(&repo).expect("the fetched mirror cannot be read");
        assert_eq!(tree.read("tracked.txt").as_deref(), Some("in git\n"));
        assert_eq!(git(&mirror, &["symbolic-ref", "HEAD"]), "refs/heads/trunk");
    }

    /// **The mirror a box clones from is PACKED** (SKEIN-406), and that is the whole of why a box
    /// creation stopped copying a repository's history byte by byte.
    ///
    /// A mirror is made with `git clone --mirror` from a working CHECKOUT, over git's local
    /// transport, which copies that checkout's object store exactly as it stands — loose objects
    /// and all. A checkout somebody has been committing in for months carries thousands, and every
    /// box that clones the mirror then copies every one of them across the sandbox boundary.
    ///
    /// Measured on this repository (2026-08-26): the mirror arrived at 88 MB, 4,394 loose objects
    /// holding 85 MB of it against 1 MB in a pack. One `git gc` took 1.4s and left 6 MB, and a
    /// clone from it went from 154 ms / 88 MB to 36 ms / 6 MB.
    ///
    /// The counter-half matters as much: on a packed mirror `--shared` measured 36 ms against a
    /// plain clone's 36 ms — no saving at all, in exchange for every box's objects depending on
    /// this directory, which `ensure_mirror` deletes to repair a half-made clone. So this asserts
    /// the loose objects are gone, NOT that a flag is present.
    #[test]
    fn the_mirror_a_box_clones_from_carries_no_loose_objects() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);

        let checkout = tempdir();
        origin_repo(&checkout);
        // Commits made one at a time, which is how a person makes them and how the loose objects
        // that cost the box its clone accumulate. Committing once would pack nothing and prove
        // nothing.
        for i in 0..12 {
            fs::write(checkout.join(format!("f{i}.txt")), format!("{i}\n")).unwrap();
            git(&checkout, &["add", "-A"]);
            git(&checkout, &["commit", "-m", &format!("c{i}")]);
        }
        assert!(
            loose_objects(&checkout.join(".git")) > 0,
            "the fixture checkout has no loose objects, so it cannot show that the mirror \
             inherited any — the thing under test never happens"
        );

        registered("proj", &checkout);

        let mirror = mirror_path("proj");
        assert_eq!(
            loose_objects(&mirror),
            0,
            "the mirror carries loose objects inherited from the checkout it was made from, so \
             every box that clones it copies each one across the sandbox boundary — measured at \
             85MB of a 88MB mirror on the skein repo itself"
        );
        // And it is still a mirror afterwards: packing must not cost the refs a box clones.
        assert!(
            mirror_is_made(&mirror),
            "packing the mirror left something that is no longer a mirror"
        );
        assert!(
            !git(&mirror, &["rev-parse", "HEAD"]).is_empty(),
            "the packed mirror has no HEAD to clone"
        );
    }

    /// **A clone cut off part-way is not a mirror, and the next try makes a whole one**
    /// (SKEIN-2075). The first `git` makes `HEAD` and `objects/` where it was told to clone, as git
    /// does before it fetches, and keeps a copy of the repo's directory as it is at that moment:
    /// what a kill there leaves. That copy is then put in its place.
    ///
    /// What would make it fail: the clone made at the mirror's own path (what the kill left counts
    /// as made, and the repo's boxes clone a repository with no branch), or an earlier try's
    /// left-over not removed (git refuses to clone over it).
    #[test]
    fn a_clone_cut_off_part_way_is_not_a_mirror() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let checkout = tempdir();
        origin_repo(&checkout);
        let repo = Repo {
            id: "proj".into(),
            source: checkout.to_string_lossy().to_string(),
            ..Default::default()
        };

        let killed = home.join("as-a-kill-leaves-it");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).unwrap();
        crate::testutil::write_executable(
            bin.join("git"),
            format!(
                "#!/bin/sh\nfor into in \"$@\"; do :; done\nmkdir -p \"$into/objects\"\n\
                 echo 'ref: refs/heads/master' > \"$into/HEAD\"\n\
                 cp -R \"$(dirname \"$into\")\" '{}'\nexit 1\n",
                killed.display()
            ),
        );
        let path = env::var("PATH").unwrap_or_default();
        env.set("PATH", format!("{}:{path}", bin.display()));
        ensure_mirror(&repo).expect_err("this git makes no mirror");
        env.set("PATH", path);

        let dir = crate::state::home::repo(&home, "proj");
        fs::remove_dir_all(&dir).unwrap();
        fs::rename(&killed, &dir).unwrap();
        assert!(
            fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .any(|e| mirror_is_made(&e.path())),
            "the clone left nothing, so there is nothing to mistake for a mirror"
        );
        assert!(
            !mirror_is_made(&mirror_path("proj")),
            "a clone cut off part-way counts as the repo's mirror"
        );

        let mirror = ensure_mirror(&repo).expect("the next try makes it");
        assert_eq!(
            git(&mirror, &["rev-parse", "refs/heads/master"]),
            git(&checkout, &["rev-parse", "HEAD"])
        );
        let dirs = fs::read_dir(&dir).unwrap().flatten();
        let dirs: Vec<_> = dirs
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name())
            .collect();
        assert_eq!(dirs, ["mirror"], "the left-over stayed");
    }

    /// How many objects are sitting loose in a git directory, asked of git rather than counted by
    /// walking `objects/` — the layout is git's to change and the question is not.
    fn loose_objects(gitdir: &Path) -> u64 {
        git(gitdir, &["count-objects", "-v"])
            .lines()
            .find_map(|l| l.strip_prefix("count: "))
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or_default()
    }

    /// A registered repo has a mirror, the mirror is bare, and it is what a box clones from.
    ///
    /// Bare is the part worth asserting. A non-bare mirror carries a checked-out branch that every
    /// clone inherits and a working tree that is nobody's — and it would read as the safer choice,
    /// because `$mirror/<path>` would then find tracked files and look like it had solved the
    /// gitignored-files problem it has not touched.
    #[test]
    fn a_repo_is_mirrored_and_the_mirror_is_what_a_box_clones_from() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);

        let checkout = tempdir();
        origin_repo(&checkout);
        let repo = registered("proj", &checkout);

        let mirror = mirror_path("proj");
        assert!(mirror_is_made(&mirror), "no mirror at {}", mirror.display());
        assert!(
            !mirror.join(".git").exists(),
            "the mirror has a working tree, so it is a checkout wearing the name"
        );
        assert_eq!(git(&mirror, &["config", "--get", "core.bare"]), "true");
        assert_eq!(
            crate::fleet::clone_source(&repo),
            mirror.to_string_lossy(),
            "a box must clone from the mirror, not from anybody's checkout"
        );
        // And its origin is where the code really comes from, so a fetch goes to the right place.
        assert_eq!(
            crate::util::resolved(&origin_as_configured(&mirror).unwrap()),
            crate::util::resolved(&checkout.to_string_lossy()),
            "a mirror fetches from the source its repo was registered with"
        );

        // A clone of it carries the tracked file and, by construction, not the gitignored one.
        let clone = tempdir();
        let dst = clone.join("box");
        git(
            &clone,
            &["clone", &mirror.to_string_lossy(), &dst.to_string_lossy()],
        );
        assert_eq!(
            fs::read_to_string(dst.join("tracked.txt")).unwrap(),
            "in git\n"
        );
        assert!(
            !dst.join("secret.env").exists(),
            "a gitignored file cannot come out of a mirror, which is why those files reach a box \
             from the repo's store instead"
        );
    }

    /// Two readers of a repo with no mirror yet get one mirror between them, not neither.
    ///
    /// Two unlocked `git clone --mirror` runs into the same directory have git refuse the second —
    /// `fatal: cannot copy .../templates/description: File exists` — so **both** fail and the repo
    /// is left with nothing, which a caller reads as a repo with nothing in it.
    ///
    /// **What this test can and cannot see.** It asserts the outcome — every caller gets a usable
    /// mirror — because "both failed" IS the bug, and against the unlocked code it fails reliably at
    /// this width. It cannot prove only one clone RAN; a version that happened to serialise would
    /// pass. Counting the clones would mean putting a wrapper `git` on `$PATH`, which is
    /// process-global and would break every sibling test that shells out — the same trap
    /// `a_missing_tool_is_one_fault_and_not_five` records. The re-check under the lock is what makes
    /// the count one, and it is one line above this comment's subject.
    #[test]
    fn two_readers_of_a_new_repo_make_one_mirror_between_them() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);

        let checkout = tempdir();
        origin_repo(&checkout);
        // Registered WITHOUT going through `add_repo`, which would make the mirror as a side effect
        // and leave nothing for the racing readers to do.
        let repo = Repo {
            id: "proj".into(),
            source: checkout.to_string_lossy().to_string(),
            store: home.join("store").to_string_lossy().to_string(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        };
        assert!(
            !mirror_is_made(&mirror_path("proj")),
            "the fixture already has a mirror, so this races nothing"
        );

        let outcomes: Vec<Result<PathBuf, String>> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..8).map(|_| s.spawn(|| ensure_mirror(&repo))).collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });

        let failed: Vec<&String> = outcomes.iter().filter_map(|r| r.as_ref().err()).collect();
        assert!(
            failed.is_empty(),
            "{} of 8 concurrent readers were left with no mirror: {failed:?}",
            failed.len()
        );
        // And what they were handed is a mirror rather than a directory that exists.
        let mirror = mirror_path("proj");
        assert!(mirror_is_made(&mirror), "no mirror at {}", mirror.display());
        assert!(
            Tree::open(&repo).is_some_and(|t| t.read("tracked.txt").is_some()),
            "the mirror every caller got cannot answer for the tree"
        );
    }

    /// A repo that cannot be read says why, distinguishably from a repo with nothing to say.
    ///
    /// `Tree::open` folds both into `None`, which a caller would read as "nothing there" about a
    /// repo skein could not look at (SKEIN-117). The telling form is the seam callers stand on, so what it promises is pinned here: an
    /// unreadable repo is `Err` with a reason, and a readable one whose files are then absent is
    /// `Ok` — an absence found *through* the tree, which is the repo's own answer.
    #[test]
    fn a_repo_that_cannot_be_read_is_told_apart_from_one_with_nothing_to_say() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);

        let checkout = tempdir();
        let repo = Repo {
            id: "proj".into(),
            source: checkout.to_string_lossy().to_string(),
            store: home.join("store").to_string_lossy().to_string(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        };

        // No mirror, and none can be made: could-not-read, with the reason carried out.
        let why = match Tree::open_telling(&repo) {
            Err(why) => why,
            Ok(_) => panic!("a repo with nothing to mirror from was reported as readable"),
        };
        assert!(!why.is_empty(), "could-not-read must say why");
        assert!(
            Tree::open(&repo).is_none(),
            "the convenience form stays absence-shaped"
        );

        // The same repo, now readable: `Ok`, and a file it does not have is an absence found
        // through the tree — the repo's own answer, not a failure to look.
        origin_repo(&checkout);
        // The mirror is what `Tree` reads, so making it is what makes the repo readable — this used
        // to also assign a `source_tree`, back when a checkout was a thing a repo could have.
        crate::repos::ensure_mirror(&repo).unwrap();
        fetch_mirror(&repo).unwrap();
        let tree = Tree::open_telling(&repo).expect("a made mirror must open");
        assert!(tree.read("tracked.txt").is_some());
        assert!(tree.read("no-such-file").is_none());
    }

    /// The mirror advances when it is fetched, and not before.
    ///
    /// A box starts from the mirror, so its freshness is the mirror's: staleness has somewhere with
    /// a name and a command that advances it.
    #[test]
    fn the_mirror_is_as_fresh_as_its_last_fetch() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);

        let checkout = tempdir();
        origin_repo(&checkout);
        let repo = registered("proj", &checkout);
        let mirror = mirror_path("proj");

        git(&checkout, &["branch", "release"]);
        let branches = |()| git(&mirror, &["branch", "--list", "release"]);
        assert_eq!(
            branches(()),
            "",
            "a mirror that had never fetched knew about a branch made after it"
        );
        fetch_mirror(&repo).unwrap();
        assert!(
            branches(()).contains("release"),
            "the fetch did not bring the new branch across"
        );

        // And a mirror deleted underneath skein is remade rather than reported.
        fs::remove_dir_all(&mirror).unwrap();
        assert!(!mirror_is_made(&mirror));
        ensure_mirror(&repo).unwrap();
        assert!(mirror_is_made(&mirror));
    }

    /// A repo registered from a URL gets a mirror and no checkout.
    ///
    /// A working tree on the volume would be one nothing in a box can see: every question skein asks
    /// of the repo the mirror answers, about the committed state rather than about whatever branch
    /// a clone happened to be left on.
    ///
    /// The URL here is a bare repository on disk, because a path ending in `.git` IS a git URL and
    /// git is content to clone one. That is the same code path a `https://` source takes, without
    /// a test that needs the network to pass.
    #[test]
    fn a_repo_added_from_a_url_gets_a_mirror_and_no_checkout() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);

        let elsewhere = tempdir();
        let checkout = elsewhere.join("built-from");
        origin_repo(&checkout);
        let upstream = elsewhere.join("upstream.git");
        git(
            &elsewhere,
            &[
                "clone",
                "--bare",
                "-q",
                &checkout.to_string_lossy(),
                &upstream.to_string_lossy(),
            ],
        );
        assert!(
            is_git_url(&upstream.to_string_lossy()),
            "the fixture is not exercising the URL path"
        );

        let repo = registered("proj", &upstream);

        assert!(
            !crate::state::home::repo(&skein_home(), "proj")
                .join("work")
                .exists(),
            "the volume still carries a working tree skein never works in"
        );
        let mirror = mirror_path("proj");
        assert!(mirror_is_made(&mirror));
        assert_eq!(git(&mirror, &["config", "--get", "core.bare"]), "true");
        assert_eq!(
            crate::fleet::clone_source(&repo),
            mirror.to_string_lossy(),
            "a box must still have somewhere to clone from"
        );
        // The mirror fetches from the URL, and that is also where a box pushes — for a URL repo the
        // two questions have the same answer, which is exactly why they had to be separated for the
        // path-source case below.
        assert_eq!(
            origin_as_configured(&mirror).unwrap(),
            upstream.to_string_lossy()
        );
        assert_eq!(
            repo_origin_url(&repo).unwrap(),
            upstream.to_string_lossy(),
            "a box would push somewhere other than the repository it came from"
        );

        // A commit made upstream reaches the mirror, with no checkout in between.
        git(&checkout, &["checkout", "-q", "-b", "later"]);
        git(
            &elsewhere,
            &[
                "-C",
                &upstream.to_string_lossy(),
                "fetch",
                "-q",
                &checkout.to_string_lossy(),
                "later:later",
            ],
        );
        fetch_mirror(&repo).unwrap();
        assert!(git(&mirror, &["branch", "--list", "later"]).contains("later"));
    }

    /// The two "where does this repo live" questions do not have the same answer for an adopted
    /// repo, and reading one for the other tells a box to push into a path on the host.
    ///
    /// The mirror's `origin` is where the MIRROR fetches from; `repo_origin_url` is where the REPO
    /// lives, and a box pushes to the second. They were told apart because an adopted repo's mirror
    /// fetched from a checkout whose own origin was the remote — three hops. There are no adopted
    /// repos now, and the two are still not the same thing: the mirror is a local directory and the
    /// repo is a URL, so a box that pushed to "where the mirror fetches from" would push into
    /// skein's own copy on the volume and reach nobody.
    #[test]
    fn where_the_mirror_fetches_from_is_not_where_a_box_pushes() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);

        let checkout = tempdir();
        origin_repo(&checkout);
        git(
            &checkout,
            &["remote", "add", "origin", "git@github.com:acme/skein.git"],
        );
        // The mirror is made from the checkout so nothing here touches the network; the repo's own
        // source is the remote, which is what every repo is now.
        registered("skein", &checkout);
        let repo = update_repos(|repos| {
            let r = repos.iter_mut().find(|r| r.id == "skein").unwrap();
            r.source = "git@github.com:acme/skein.git".into();
            Ok(r.clone())
        })
        .unwrap();

        assert_eq!(
            crate::util::resolved(&origin_as_configured(&mirror_path("skein")).unwrap()),
            crate::util::resolved(&checkout.to_string_lossy()),
            "the mirror must fetch from the checkout it was made from"
        );
        assert_eq!(
            repo_origin_url(&repo).unwrap(),
            "git@github.com:acme/skein.git",
            "a box must push to the repository, not into skein's own mirror"
        );
    }

    /// Pruning a mirror drops a branch deleted upstream and **nothing else** (SKEIN-466).
    ///
    /// Both halves are the test. `--prune` is there so a branch deleted upstream a year ago stops
    /// being offered to every box, and under a mirror's `+refs/*:refs/*` it also deleted every ref
    /// no origin carries: `refs/sandboxes/*`, `refs/stash`, `refs/remotes/*`. That happened —
    /// repointing skein's own mirror deleted four refs, one of them a stash reachable from nothing
    /// else — and `gc --auto` runs right after the fetch, so it is a countdown rather than a
    /// dangling ref.
    #[test]
    fn a_mirror_fetch_prunes_a_deleted_branch_and_nothing_else() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);

        let checkout = tempdir();
        origin_repo(&checkout);
        git(&checkout, &["branch", "doomed"]);
        let repo = registered("proj", &checkout);
        let mirror = mirror_path("proj");
        let head = git(&mirror, &["rev-parse", "HEAD"]);

        // The three shapes of ref that live only in a mirror. A ref nobody planted is a ref whose
        // loss cannot be noticed, which is how this went unseen until it cost a stash.
        let kept = ["refs/sandboxes/x", "refs/stash", "refs/remotes/foo/bar"];
        for r in kept {
            git(&mirror, &["update-ref", r, &head]);
        }
        assert!(
            git(&checkout, &["branch", "--list", "doomed"]).contains("doomed"),
            "the branch this test prunes was never there to prune"
        );
        git(&checkout, &["branch", "-D", "doomed"]);

        fetch_mirror(&repo).unwrap();

        assert_eq!(
            git(&mirror, &["branch", "--list", "doomed"]),
            "",
            "a branch deleted upstream is still offered to every box that clones this"
        );
        // Listed rather than resolved one at a time: `rev-parse` on a deleted ref fails, and the
        // failure would be the helper's rather than this assertion's — the sabotage that proves
        // this test can fail has to land on the sentence that explains it.
        let refs = git(
            &mirror,
            &["for-each-ref", "--format=%(refname) %(objectname)"],
        );
        for r in kept {
            assert!(
                refs.lines().any(|l| l == format!("{r} {head}")),
                "{r} exists in no origin, so pruning against one deleted it — and the objects are \
                 then on gc's countdown, not merely unreferenced. What is left:\n{refs}"
            );
        }
    }

    /// SKEIN-752: each way a repo has no tree to read says what to do about it. Fails if either
    /// refusal goes back to the diagnosis alone, or names a file or mirror that is not this repo's.
    #[test]
    fn a_repo_with_no_address_or_a_mirror_with_no_head_says_what_to_do() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        // A record whose `source` was blanked by hand, which is the only way to have one.
        let repo = Repo {
            id: "proj".into(),
            store: home.join("store").to_string_lossy().to_string(),
            ..Default::default()
        };
        assert_eq!(
            ensure_mirror(&repo).unwrap_err(),
            format!(
                "proj has nothing to mirror from: its record in {} has no address. Put the \
                 repository's address back as its `source` there, and the next box start makes \
                 the mirror from it",
                crate::state::home::repos(&home).display()
            )
        );

        // A mirror with `HEAD` and `objects` and no commit, which is what `git init --bare` makes:
        // the shape an empty repository's clone, or a clone killed part-way, leaves.
        let mirror = mirror_path("proj");
        fs::create_dir_all(&mirror).unwrap();
        let made = Command::new("git")
            .args(["init", "--bare", "-q"])
            .arg(&mirror)
            .status()
            .unwrap();
        assert!(
            made.success() && mirror_is_made(&mirror),
            "no bare mirror to read"
        );
        let why = match Tree::open_telling(&repo) {
            Err(why) => why,
            Ok(_) => panic!("a mirror with no commit was read as a tree"),
        };
        assert_eq!(
            why,
            format!(
                "the mirror at {m} has no readable HEAD — an empty repository, or a mirror that did \
                 not survive its clone. An empty one is read once something is pushed to its \
                 default branch and a box start fetches it; otherwise remove {m}, and skein \
                 clones proj again the next time it reads it",
                m = mirror.display()
            )
        );
    }

    /// **A mirror that cannot be read is left as it is, and one that reads as half-made is replaced
    /// only by a whole one** (SKEIN-2174).
    ///
    /// What would make it fail: any error on `HEAD` read as no mirror; or what is at the path removed
    /// before the clone that replaces it has worked.
    #[test]
    fn a_mirror_is_never_removed_for_a_clone_that_may_fail() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        no_host_credential(&home, &mut env);
        let upstream = home.join("upstream");
        origin_repo(&upstream);
        let mut repo = registered("web", &upstream);
        let (mirror, head) = (mirror_path("web"), mirror_path("web").join("HEAD"));

        // A link to itself: there, and an error to look at, whoever asks.
        let was = fs::read_to_string(&head).unwrap();
        fs::remove_file(&head).unwrap();
        std::os::unix::fs::symlink("HEAD", &head).unwrap();
        let why = ensure_mirror(&repo).expect_err("an unreadable mirror was taken for none");
        assert!(why.contains("cannot be read"), "{why}");
        assert!(fs::symlink_metadata(&head).is_ok(), "it was replaced");

        // No HEAD for now, and the remote cannot be reached.
        fs::remove_file(&head).unwrap();
        repo.source = home.join("nowhere").to_string_lossy().into_owned();
        ensure_mirror(&repo).expect_err("there is nothing to clone");
        fs::write(&head, was).unwrap();
        assert!(mirror_is_made(&mirror), "the failed clone took the mirror");

        // And with the remote back, a half-made one is replaced, with nothing left beside it.
        fs::remove_file(&head).unwrap();
        repo.source = upstream.to_string_lossy().into_owned();
        ensure_mirror(&repo).unwrap();
        assert!(!git(&mirror, &["rev-parse", "HEAD"]).is_empty());
        for beside in ["new", "old"] {
            assert!(
                !mirror.with_extension(beside).exists(),
                "mirror.{beside} left"
            );
        }
    }
}
